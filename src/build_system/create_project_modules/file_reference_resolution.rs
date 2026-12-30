//! Stage 0 physical resolution for graph-active file references.
//!
//! WHAT: resolves prepared file-reference rows under the authorised local or shared root,
//! validates filesystem ownership, and publishes one compiler-facing outcome per
//! authored occurrence. Site-root and extensionless rows remain explicit no-target facts because
//! they have no Stage 0 physical target.
//! WHY: preparation owns shallow classification and AST owns value semantics. This build-system
//! owner is the only physical resolver for directory paths, so later stages receive settled
//! targets and cannot rediscover the filesystem. It reads a payload only when a selection asks for
//! content, text or bytes, and it never parses expressions.

use crate::build_system::package_libraries::ValidatedPackageLibrary;
use crate::builder_surface::package_metadata::PackageSetMembership;
use crate::builder_surface::{SourceFileKind, SourceFileKindRegistry};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::InvalidCompileTimePathReason;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::paths::const_paths::is_portable_component;
use crate::compiler_frontend::paths::file_references::{
    FileSnapshot, PreparedFileReference, PreparedFileReferenceClass, ResolvedFileMember,
    ResolvedFileReference, ResolvedFileReferenceFailure, ResolvedFileReferenceOutcome,
};
use crate::compiler_frontend::paths::file_selection::{FileSelection, FileView, FileViewSet};
use crate::compiler_frontend::paths::path_normalization::path_has_hidden_component_below;
use crate::compiler_frontend::paths::path_resolution::ProjectPathResolver;
use crate::compiler_frontend::paths::path_syntax::{PathSyntaxId, PathSyntaxTable};
use crate::compiler_frontend::paths::resource_identity::{
    PortableResourcePath, StableResourceOwnerId,
};
use crate::compiler_frontend::semantic_identity::ModuleRootRole;
use crate::compiler_frontend::source::{SourceDatabase, SourceSpan};
use crate::compiler_frontend::source_packages::root_file::{
    ENTRY_ROOT_FILE_NAME, NORMAL_ROOT_FILE_NAME, RESOURCE_ROOT_FILE_NAME, SUPPORT_ROOT_FILE_NAME,
    file_name_is_module_root_file,
};
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
use crate::projects::settings::CONFIG_FILE_NAME;

use rustc_hash::{FxHashMap, FxHashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::module_identity::ModuleId;
use super::resource_inputs::{
    DirectoryObservation, FileLookup, ResourceInputRegistry, ScopedResourceGrant,
};
use super::source_loading::SelectedSourceTextMap;
use super::source_tree_index::{
    LinkedSourceTargets, SourceClassification, SourceOwnership, SourceRecordIndex, SourceTreeIndex,
    is_tool_directory,
};

/// The compiler source kind named by a recognised physical source filename.
///
/// WHAT: looks at the canonical file's extension only; alias spellings never participate.
/// WHY: the single-file resolver has no source-tree index, so the file that owns the bytes must
///      decide Moth-versus-content while active-builder support remains a registry concern.
fn physical_source_kind(canonical: &Path) -> Option<SourceFileKind> {
    SourceFileKind::from_extension(path_extension(canonical))
}

/// One directory-boundary physical file-reference resolver.
///
/// The source-tree index supplies module ownership and source classification; the resource
/// registry supplies the build-only physical source identity. The settled cache is scoped to one
/// module inventory and stores only physical outcomes, never semantic origins or bytes.
pub(crate) struct FileReferenceResolver<'a> {
    source_tree_index: &'a SourceTreeIndex,
    resource_inputs: &'a mut ResourceInputRegistry,
    settled: FxHashMap<(PathBuf, PathBuf), PhysicalResolution>,
}

/// One authored file path and the values it requests.
#[derive(Clone, Copy)]
struct AuthoredFile {
    selection: FileSelection,
    path: PathId,
    span: SourceSpan,
}

/// Why an authored path selected nothing.
enum SelectionError {
    Authored(ResolvedFileReferenceFailure),
    Infrastructure(InfrastructureFailure),
}

impl From<ResolvedFileReferenceFailure> for SelectionError {
    fn from(failure: ResolvedFileReferenceFailure) -> Self {
        Self::Authored(failure)
    }
}

impl From<InfrastructureFailure> for SelectionError {
    fn from(failure: InfrastructureFailure) -> Self {
        Self::Infrastructure(failure)
    }
}

impl AuthoredFile {
    fn invalid(&self, reason: InvalidCompileTimePathReason) -> SelectionError {
        SelectionError::Authored(ResolvedFileReferenceFailure::InvalidCompileTimePath {
            path: self.path,
            reason,
            span: self.span,
        })
    }

    fn moth_has_no_value(&self) -> SelectionError {
        ResolvedFileReferenceFailure::MothTargetHasNoValue { span: self.span }.into()
    }

    /// The source kind to prepare for a name with `extension` when content was requested.
    fn content_kind(
        &self,
        extension: &str,
        supported: &SourceFileKindRegistry,
        string_table: &mut StringTable,
    ) -> Result<Option<SourceFileKind>, SelectionError> {
        if !self.selection.views().contains(FileView::Content) {
            return Ok(None);
        }
        match supported.kind_for_extension(extension) {
            Some(kind) => Ok(Some(kind)),
            None => Err(ResolvedFileReferenceFailure::UnsupportedSourceFileKind {
                path: self.path,
                extension: DiagnosticStringBuilder::new(string_table).intern(extension),
                span: self.span,
            }
            .into()),
        }
    }
}

/// What the path being located has to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PathTarget {
    File,
    Directory,
}

impl PathTarget {
    /// The directory that decides who owns a path.
    fn container(self, path: &Path) -> Option<&Path> {
        match self {
            Self::File => path.parent(),
            Self::Directory => Some(path),
        }
    }

    fn for_reference(class: PreparedFileReferenceClass) -> Self {
        if matches!(class, PreparedFileReferenceClass::Files(_)) {
            Self::Directory
        } else {
            Self::File
        }
    }

    fn require(self, actual: Self, authored: &AuthoredFile) -> Result<(), SelectionError> {
        match (self, actual) {
            (Self::File, Self::Directory) => {
                Err(authored.invalid(InvalidCompileTimePathReason::TargetIsDirectory))
            }
            (Self::Directory, Self::File) => {
                Err(authored.invalid(InvalidCompileTimePathReason::TargetNotDirectory))
            }
            _ => Ok(()),
        }
    }
}

/// The privileges selected for this authored occurrence, independent of cached physical facts.
#[derive(Clone, Copy)]
enum FileAccess {
    Local,
    SharedRaw,
    SharedProtected,
}

impl FileAccess {
    fn check_request(
        self,
        authored: &AuthoredFile,
        extension: &str,
        file_name: Option<&Path>,
    ) -> Result<(), SelectionError> {
        // A local `@config.moth` spelling keeps the ordinary .moth denial without a probe.
        if let Some(reason) = file_name.and_then(reserved_file_reason)
            && (!matches!(self, Self::Local)
                || matches!(reason, InvalidCompileTimePathReason::ReservedResourceMarker))
        {
            return Err(authored.invalid(reason));
        }
        if !matches!(self, Self::Local) && authored.selection.views().contains(FileView::Content) {
            return Err(authored.invalid(InvalidCompileTimePathReason::SharedResourceContent));
        }
        self.check_source_kind(authored, SourceFileKind::from_extension(extension))
    }

    fn check_source_kind(
        self,
        authored: &AuthoredFile,
        kind: Option<SourceFileKind>,
    ) -> Result<(), SelectionError> {
        match (self, kind) {
            (Self::Local, Some(SourceFileKind::Moth)) => Err(authored.moth_has_no_value()),
            (Self::SharedProtected, Some(_)) => {
                Err(authored.invalid(InvalidCompileTimePathReason::ProtectedResourceSource))
            }
            _ => Ok(()),
        }
    }
}

/// Admission rules of the module or synthetic root that declares a path.
///
/// Both scopes share one walk from authored path to loaded files. Each scope decides which
/// canonical targets it owns and where prepared content is recorded.
trait FileScope {
    type Member;

    /// Select the owner before looking up a target. Synthetic scopes have no published names.
    fn select_owner<'a>(
        &mut self,
        components: &'a [String],
        _strings: &mut StringTable,
    ) -> Result<&'a [String], InvalidCompileTimePathReason> {
        Ok(components)
    }

    fn access(&self) -> FileAccess {
        FileAccess::Local
    }

    /// The directory every authored path starts from.
    fn root_directory(&self) -> &Path;

    /// The content kinds the active builder prepares.
    fn supported_kinds(&self) -> &SourceFileKindRegistry;

    fn resource_inputs(&mut self) -> &mut ResourceInputRegistry;

    /// Find the canonical target of `candidate` and prove this scope owns it.
    ///
    /// `spelled` holds the components whose exact spelling is still unproven.
    fn locate(
        &mut self,
        authored: &AuthoredFile,
        candidate: &Path,
        spelled: &[String],
        target: PathTarget,
        string_table: &mut StringTable,
    ) -> Result<PathBuf, SelectionError>;

    /// The kind of an owned physical file, whatever name reached it.
    fn canonical_kind(&self, canonical: &Path) -> Option<SourceFileKind>;

    /// An indexed owner may load immediately. A synthetic owner must first finish
    /// the containing producer's boundary probes, including reverse config links.
    fn admit(
        &mut self,
        authored: &AuthoredFile,
        owner_relative_path: PortableResourcePath,
        canonical: PathBuf,
        kind: Option<SourceFileKind>,
    ) -> Result<Self::Member, SelectionError>;
}

/// Settle one authored path as an ordinary outcome.
fn selection_outcome<Content>(
    result: Result<Vec<ResolvedFileMember<Content>>, SelectionError>,
) -> Result<ResolvedFileReferenceOutcome<Content>, InfrastructureFailure> {
    match result {
        Ok(members) => Ok(ResolvedFileReferenceOutcome::Files(members)),
        Err(SelectionError::Authored(failure)) => {
            Ok(ResolvedFileReferenceOutcome::Diagnostic(failure))
        }
        Err(SelectionError::Infrastructure(failure)) => Err(failure),
    }
}

/// Load every file an authored path names, in value order.
fn select_files<Scope: FileScope>(
    scope: &mut Scope,
    authored: AuthoredFile,
    target: PathTarget,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<Vec<Scope::Member>, SelectionError> {
    let mut components_scratch = Vec::new();
    let components = path_fork
        .resolve_components(authored.path, &mut components_scratch)
        .iter()
        .map(|component| string_table.resolve(*component).to_owned())
        .collect::<Vec<_>>();
    if let Some(failure) = invalid_components_failure(&components, authored.path, authored.span) {
        return Err(failure.into());
    }
    if let Some(reason) = authored_directory_exclusion(&components) {
        return Err(authored.invalid(reason));
    }

    let components = scope
        .select_owner(&components, string_table)
        .map_err(|reason| authored.invalid(reason))?;
    let Some((name, parents)) = components.split_last() else {
        return Err(ResolvedFileReferenceFailure::InvalidComponent {
            span: authored.span,
        }
        .into());
    };
    let name = Path::new(name);
    let extension = path_extension(name);
    let access = scope.access();
    if target == PathTarget::File {
        access.check_request(&authored, extension, Some(name))?;
        let candidate = join_components(scope.root_directory(), components);
        return select_file(scope, &authored, &candidate, components, string_table)
            .map(|member| vec![member]);
    }

    // Check the request, not the matches: an empty collection cannot grant source access.
    access.check_request(&authored, extension, None)?;
    authored.content_kind(extension, scope.supported_kinds(), string_table)?;
    let parent = AuthoredFile {
        path: path_fork.parent(authored.path).unwrap_or(PathId::ROOT),
        ..authored
    };
    let directory = join_components(scope.root_directory(), parents);
    let listing = scope
        .locate(
            &parent,
            &directory,
            parents,
            PathTarget::Directory,
            string_table,
        )
        .and_then(|canonical| {
            let names = scope.resource_inputs().directory_files(&canonical)?;
            Ok((canonical, names))
        });
    // Keep the authored interest even if resolution failed. A poll also needs to know
    // which directory the worker actually saw, before a later edit can change it back.
    scope
        .resource_inputs()
        .record_lookup(|| FileLookup::Matches {
            directory: directory.clone(),
            extension: extension.to_owned(),
            observation: match &listing {
                Ok((canonical, names)) => Some(DirectoryObservation::Listed {
                    canonical: canonical.clone(),
                    names: Arc::clone(names),
                }),
                Err(SelectionError::Authored(
                    ResolvedFileReferenceFailure::InvalidCompileTimePath {
                        reason:
                            InvalidCompileTimePathReason::MissingTarget
                            | InvalidCompileTimePathReason::TargetNotDirectory
                            | InvalidCompileTimePathReason::TargetNotRegular,
                        ..
                    },
                )) => Some(DirectoryObservation::NoDirectory),
                Err(_) => None,
            },
        });
    let (_, names) = listing?;
    let mut members = Vec::new();
    let mut folded_names = FxHashSet::default();
    for name in names.iter() {
        let path = Path::new(name);
        if !matches_file_pattern(path, extension) {
            continue;
        }
        let text = name.to_string_lossy();
        let member = AuthoredFile {
            path: path_fork
                .try_intern_child(parent.path, string_table.intern(&text))
                .ok_or_else(path_capacity_failure)?,
            ..authored
        };
        if name
            .to_str()
            .is_none_or(|name| !is_portable_component(name))
            || !folded_names.insert(text.to_lowercase())
        {
            return Err(member.invalid(InvalidCompileTimePathReason::UnportableFileName));
        }
        // The listing already proved the spelling of the name and its parents.
        let candidate = directory.join(name);
        members.push(select_file(scope, &member, &candidate, &[], string_table)?);
    }
    Ok(members)
}

/// Admit one file, check its kind and load the requested values.
///
/// The authored name already passed the request gate. Recheck the kind of the actual file before
/// registering or reading it, since aliases need not keep an extension.
fn select_file<Scope: FileScope>(
    scope: &mut Scope,
    authored: &AuthoredFile,
    candidate: &Path,
    spelled: &[String],
    string_table: &mut StringTable,
) -> Result<Scope::Member, SelectionError> {
    scope
        .resource_inputs()
        .record_lookup(|| FileLookup::File(candidate.to_path_buf()));
    let canonical = scope.locate(authored, candidate, spelled, PathTarget::File, string_table)?;
    let canonical_kind = scope.canonical_kind(&canonical);
    scope.access().check_source_kind(authored, canonical_kind)?;
    let kind = authored.content_kind(
        path_extension(candidate),
        scope.supported_kinds(),
        string_table,
    )?;
    if kind.is_some() && canonical_kind != kind {
        return Err(authored.invalid(InvalidCompileTimePathReason::ContentKindMismatch));
    }
    let owner_relative_path = owner_relative_path(candidate, scope.root_directory())?;
    scope.admit(authored, owner_relative_path, canonical, kind)
}

fn path_capacity_failure() -> InfrastructureFailure {
    InfrastructureFailure::internal(
        CompilerStage::ProjectBuildAssembly,
        "selected file path exceeded the path table capacity",
    )
}

/// One canonical target that passed scope and kind checks.
struct SelectedTarget<'a> {
    owner_relative_path: PortableResourcePath,
    canonical: &'a Path,
    /// The path that owns this file's text. It differs from `canonical` only for a document whose
    /// text was supplied by the caller.
    text_key: &'a Path,
    membership: PackageSetMembership,
    scoped_grant: Option<ScopedResourceGrant<'a>>,
    /// Text a source database already retained for this file.
    retained_text: Option<Arc<str>>,
    /// Indexed content already has a source slot. Synthetic content is admitted only
    /// when the complete selection succeeds and its producer reaches the queue.
    prepare_content: bool,
}

/// Register and read exactly the inputs one selection needs.
///
/// Content, text, bytes and a published URL of one file all share the first version read, so each
/// owner that already holds the text supplies it to the other.
fn load_selected_file<Content>(
    authored: &AuthoredFile,
    content: Option<Content>,
    target: SelectedTarget<'_>,
    resource_inputs: &mut ResourceInputRegistry,
    texts: &mut SelectedSourceTextMap,
) -> Result<ResolvedFileMember<Content>, SelectionError> {
    let views = authored.selection.views();
    let known = target
        .retained_text
        .or_else(|| texts.snapshot(target.text_key).cloned());

    let mut resource = None;
    if views != FileViewSet::single(FileView::Content) {
        let source = resource_inputs
            .register_source_with_membership(target.canonical.to_path_buf(), target.membership);
        if let Some(grant) = target.scoped_grant {
            resource_inputs.retain_scoped_read(
                source,
                grant,
                Path::new(target.owner_relative_path.as_str()),
            );
        }
        resource = Some(source);
        if let Some(text) = &known {
            resource_inputs.share_snapshot(target.canonical, FileSnapshot::Text(Arc::clone(text)));
        }
    }
    let mut snapshot = None;
    if (views.contains(FileView::Utf8) || views.contains(FileView::Bytes))
        && let Some(source) = resource
    {
        let read = resource_inputs.read_snapshot(source)?;
        if views.contains(FileView::Utf8) && read.text().is_none() {
            return Err(authored.invalid(InvalidCompileTimePathReason::InvalidUtf8));
        }
        snapshot = Some(read);
    }
    if content.is_some() && known.is_none() && target.prepare_content {
        select_content_text(target.canonical, resource_inputs, texts);
    }

    Ok(ResolvedFileMember {
        owner_relative_path: target.owner_relative_path,
        content,
        resource: resource.filter(|_| views.contains(FileView::Url)),
        scoped_owner: None,
        snapshot,
    })
}

/// A failed read stays in the text map for the preparing source to report.
fn select_content_text(
    canonical: &Path,
    inputs: &mut ResourceInputRegistry,
    texts: &mut SelectedSourceTextMap,
) {
    if let Some(read) = inputs.snapshot_for_path(canonical) {
        texts.retain_snapshot(canonical, read);
    } else if let Ok(text) = texts.load(canonical) {
        inputs.share_snapshot(canonical, FileSnapshot::Text(Arc::clone(text)));
    }
}

fn owner_relative_path(
    candidate: &Path,
    root_directory: &Path,
) -> Result<PortableResourcePath, InfrastructureFailure> {
    let relative_path = candidate.strip_prefix(root_directory).map_err(|_| {
        InfrastructureFailure::internal(
            CompilerStage::ProjectBuildAssembly,
            "file reference escaped its selected owner after component validation",
        )
    })?;
    PortableResourcePath::from_relative_logical_path(relative_path)
}

#[derive(Clone, Debug)]
enum PhysicalResolution {
    Existing {
        canonical: PathBuf,
        kind: PathTarget,
    },
    Missing(MissingTarget),
    Invalid(PhysicalInvalidReason),
}

#[derive(Clone, Debug)]
enum PhysicalInvalidReason {
    CaseMismatch { provided: String, expected: String },
    EscapesSymlink,
    EscapesModuleBoundary,
    TargetNotRegular,
    HiddenPath,
    ExcludedDirectory,
    PackageLibraryPath,
    Reserved(InvalidCompileTimePathReason),
}

impl<'a> FileReferenceResolver<'a> {
    pub(crate) fn new(
        source_tree_index: &'a SourceTreeIndex,
        resource_inputs: &'a mut ResourceInputRegistry,
    ) -> Self {
        Self {
            source_tree_index,
            resource_inputs,
            settled: FxHashMap::default(),
        }
    }

    /// A retargeted link can disappear from the namespace. Keep watching its authored
    /// name even when the indexed lookup fails, never a path outside this module.
    pub(super) fn record_provider_lookup(&self, consumer: ModuleId, prefix: &str) {
        if prefix.split('/').any(|part| part == "..") {
            return;
        }
        self.resource_inputs.record_lookup(|| {
            let root = self
                .source_tree_index
                .module_identities()
                .record(consumer)
                .root_directory();
            FileLookup::File(root.join(prefix))
        });
    }

    /// Resolve one graph-active occurrence from its consumer's module root.
    ///
    /// User-authored resolution failures become retained diagnostic outcomes. Missing targets
    /// also register a build-only watch interest. A disagreement between the source index and a
    /// canonical target is an infrastructure invariant failure and returns `InfrastructureFailure`.
    #[allow(
        clippy::too_many_arguments,
        reason = "resolution keeps mutable resolver, consumer module identity, path syntax, the reference, source database, selected texts, mutable string/discovered-source state and shared path fork as separate inputs"
    )]
    pub(crate) fn resolve(
        &mut self,
        consumer_module_id: ModuleId,
        consumer_role: ModuleRootRole,
        path_syntax: &PathSyntaxTable,
        reference: &PreparedFileReference,
        source_files: &SourceDatabase,
        selected_source_texts: &mut SelectedSourceTextMap,
        string_table: &mut StringTable,
        path_fork: &mut PathInternerFork,
        discovered_content_sources: &mut Vec<SourceRecordIndex>,
    ) -> Result<ResolvedFileReference, InfrastructureFailure> {
        let authored_path = path_syntax
            .try_path_for_token(reference.path_syntax, reference.span)?
            .root;
        let outcome = match reference.class {
            PreparedFileReferenceClass::SiteRoot
            | PreparedFileReferenceClass::GeneratedLink
            | PreparedFileReferenceClass::Extensionless => {
                ResolvedFileReferenceOutcome::NoPhysicalTarget
            }
            PreparedFileReferenceClass::File(selection)
            | PreparedFileReferenceClass::Files(selection) => {
                let previous_content = discovered_content_sources.len();
                let mut scope = ModuleFileScope {
                    source_tree_index: self.source_tree_index,
                    resource_inputs: self.resource_inputs,
                    settled: &mut self.settled,
                    consumer_module_id,
                    consumer_role,
                    selected_root: None,
                    source_files,
                    source_texts: selected_source_texts,
                    discovered_content_sources,
                };
                let outcome = selection_outcome(select_files(
                    &mut scope,
                    AuthoredFile {
                        selection,
                        path: authored_path,
                        span: reference.span,
                    },
                    PathTarget::for_reference(reference.class),
                    string_table,
                    path_fork,
                ))?;
                if matches!(outcome, ResolvedFileReferenceOutcome::Diagnostic(_)) {
                    discovered_content_sources.truncate(previous_content);
                }
                outcome
            }
        };
        Ok(ResolvedFileReference {
            source_file: reference.source_file,
            path_syntax: reference.path_syntax,
            class: reference.class,
            outcome,
        })
    }
}

/// One module's view of the directory boundary while a single occurrence resolves.
struct ModuleFileScope<'r> {
    source_tree_index: &'r SourceTreeIndex,
    resource_inputs: &'r mut ResourceInputRegistry,
    settled: &'r mut FxHashMap<(PathBuf, PathBuf), PhysicalResolution>,
    consumer_module_id: ModuleId,
    consumer_role: ModuleRootRole,
    selected_root: Option<ScopedRoot<'r>>,
    source_files: &'r SourceDatabase,
    source_texts: &'r mut SelectedSourceTextMap,
    discovered_content_sources: &'r mut Vec<SourceRecordIndex>,
}

/// Authorization for one scoped request. Its owner is allocated only if a URL needs it.
struct ScopedRoot<'r> {
    directory: &'r Path,
    access: FileAccess,
    url_owner: Option<Arc<StableResourceOwnerId>>,
}

impl FileScope for ModuleFileScope<'_> {
    type Member = ResolvedFileMember;

    fn select_owner<'a>(
        &mut self,
        components: &'a [String],
        strings: &mut StringTable,
    ) -> Result<&'a [String], InvalidCompileTimePathReason> {
        let [name, _, ..] = components else {
            return Ok(components);
        };
        let index = self.source_tree_index;
        let Some(root) = index
            .visible_resource_roots_named(name, self.consumer_module_id)
            .next()
        else {
            return Ok(components);
        };
        if !super::project_module_graph::resource_root_is_visible_for_role(
            index.module_identities(),
            &root.directory,
            self.consumer_module_id,
            self.consumer_role,
        ) {
            return Err(InvalidCompileTimePathReason::EscapesModuleBoundary);
        }

        let key = root
            .directory
            .file_name()
            .and_then(|key| key.to_str())
            .expect("the scoped basename index only contains UTF-8 names");
        if key != name {
            let mut facts = DiagnosticStringBuilder::new(strings);
            return Err(InvalidCompileTimePathReason::CaseMismatch {
                provided: facts.intern(name),
                expected: facts.intern(key),
            });
        }
        self.selected_root = Some(ScopedRoot {
            directory: &root.directory,
            access: if root.protects_sources {
                FileAccess::SharedProtected
            } else {
                FileAccess::SharedRaw
            },
            url_owner: None,
        });
        Ok(&components[1..])
    }

    fn access(&self) -> FileAccess {
        self.selected_root
            .as_ref()
            .map_or(FileAccess::Local, |root| root.access)
    }

    fn root_directory(&self) -> &Path {
        match &self.selected_root {
            Some(root) => root.directory,
            None => self
                .source_tree_index
                .module_identities()
                .record(self.consumer_module_id)
                .root_directory(),
        }
    }

    fn supported_kinds(&self) -> &SourceFileKindRegistry {
        self.source_tree_index.source_file_kinds()
    }

    fn resource_inputs(&mut self) -> &mut ResourceInputRegistry {
        self.resource_inputs
    }

    fn locate(
        &mut self,
        authored: &AuthoredFile,
        candidate: &Path,
        spelled: &[String],
        target: PathTarget,
        string_table: &mut StringTable,
    ) -> Result<PathBuf, SelectionError> {
        let index = self.source_tree_index;
        let entry_root = index.entry_root();
        let package_libraries = index.package_libraries();
        let enters_package_library = |path: &Path| {
            package_libraries
                .iter()
                .any(|library| library.contains_path(path))
        };
        let scoped = self.selected_root.as_ref().map(|root| root.directory);
        let local = index
            .module_identities()
            .record(self.consumer_module_id)
            .root_directory();
        let consumer = self.consumer_module_id;
        let directory_rejection =
            |directory: &Path| module_directory_rejection(index, directory, consumer, scoped);
        if enters_package_library(candidate) {
            return Err(authored.invalid(InvalidCompileTimePathReason::PackageLibraryPath));
        }
        if let Some(reason) = target.container(candidate).and_then(directory_rejection) {
            return Err(authored.invalid(invalid_reason(reason, string_table)));
        }
        if target == PathTarget::File {
            self.require_non_reserved_file(authored, candidate)?;
        }

        match resolve_physical_target_cached(
            self.settled,
            scoped.unwrap_or(local),
            candidate,
            spelled,
            package_libraries,
            |directory| {
                Ok(if enters_package_library(directory) {
                    Some(PhysicalInvalidReason::PackageLibraryPath)
                } else {
                    directory_rejection(directory)
                })
            },
            entry_root,
        )? {
            PhysicalResolution::Existing { canonical, kind } => {
                if enters_package_library(&canonical) {
                    return Err(authored.invalid(InvalidCompileTimePathReason::PackageLibraryPath));
                }
                if let Some(reason) = kind.container(&canonical).and_then(directory_rejection) {
                    return Err(authored.invalid(invalid_reason(reason, string_table)));
                }
                if kind == PathTarget::File {
                    self.require_non_reserved_file(authored, &canonical)?;
                }
                target.require(kind, authored)?;
                Ok(canonical)
            }
            PhysicalResolution::Missing(missing) => {
                if enters_package_library(missing.path())
                    || missing.directories(target).any(enters_package_library)
                {
                    return Err(authored.invalid(InvalidCompileTimePathReason::PackageLibraryPath));
                }
                if let Some(reason) = missing.directories(target).find_map(directory_rejection) {
                    return Err(authored.invalid(invalid_reason(reason, string_table)));
                }
                if target == PathTarget::File {
                    self.require_non_reserved_file(authored, missing.path())?;
                    self.access()
                        .check_source_kind(authored, self.canonical_kind(missing.path()))?;
                }
                self.resource_inputs
                    .record_missing_target_watch(missing.watch_path);
                Err(authored.invalid(InvalidCompileTimePathReason::MissingTarget))
            }
            PhysicalResolution::Invalid(reason) => {
                Err(authored.invalid(invalid_reason(reason, string_table)))
            }
        }
    }

    /// The index knows a module root surface as Moth source even when a link gives it another
    /// physical extension. Every other indexed kind is the physical file's own.
    fn canonical_kind(&self, canonical: &Path) -> Option<SourceFileKind> {
        self.source_tree_index
            .source_index_for_canonical_path(canonical)
            .and_then(
                |index| match self.source_tree_index.source(index).classification() {
                    SourceClassification::CompilerSemantic(kind) => Some(*kind),
                    _ => None,
                },
            )
            .or_else(|| physical_source_kind(canonical))
    }

    fn admit(
        &mut self,
        authored: &AuthoredFile,
        owner_relative_path: PortableResourcePath,
        canonical: PathBuf,
        kind: Option<SourceFileKind>,
    ) -> Result<Self::Member, SelectionError> {
        let canonical = canonical.as_path();
        let registered = self.source_files.get_by_canonical_path(canonical);
        let content = if kind.is_some() {
            let Some(source_index) = self
                .source_tree_index
                .source_index_for_canonical_path(canonical)
            else {
                return Err(authored.invalid(InvalidCompileTimePathReason::ExcludedDirectory));
            };
            self.require_owned_content(source_index)?;
            self.discovered_content_sources.push(source_index);
            Some(registered.map(|source| source.id).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ProjectBuildAssembly,
                    "indexed content target is absent from the module SourceDatabase",
                )
            })?)
        } else {
            None
        };
        let scoped_grant = self.selected_root.as_ref().map(|root| {
            let owner = self
                .source_tree_index
                .resource_normal_ancestor(root.directory)
                .expect("scoped visibility was granted by a normal ancestor");
            ScopedResourceGrant {
                root: root.directory,
                build_root: self.source_tree_index.entry_root(),
                normal_ancestor: owner.root_directory(),
                normal_roots: [owner.normal_root_file(), owner.entry_root_file()],
            }
        });
        // Module resources inherit their boundary's registration provenance: a file authored in a
        // compiler-shipped package belongs to the installed set, while a project or custom package
        // resource stays ordinary.
        let mut member = load_selected_file(
            authored,
            content,
            SelectedTarget {
                owner_relative_path,
                canonical,
                text_key: canonical,
                membership: self.source_tree_index.package_set_membership(),
                scoped_grant,
                retained_text: registered
                    .and_then(|source| self.source_files.retained_snapshot(source.id))
                    .cloned(),
                prepare_content: registered
                    .is_some_and(|source| self.source_files.is_source_pending(source.id)),
            },
            self.resource_inputs,
            self.source_texts,
        )?;
        if member.resource.is_some()
            && let Some(root) = &mut self.selected_root
        {
            if root.url_owner.is_none() {
                root.url_owner = Some(Arc::new(
                    self.source_tree_index.resource_owner(root.directory)?,
                ));
            }
            member.scoped_owner = root.url_owner.clone();
        }
        Ok(member)
    }
}

impl ModuleFileScope<'_> {
    fn require_non_reserved_file(
        &self,
        authored: &AuthoredFile,
        canonical: &Path,
    ) -> Result<(), SelectionError> {
        if let Some(reason) = reserved_file_reason(canonical) {
            return Err(authored.invalid(reason));
        }
        if self
            .source_tree_index
            .is_reserved_resource_target(canonical)
            || self.source_tree_index.config_source_path(self.source_files) == Some(canonical)
        {
            return Err(authored.invalid(InvalidCompileTimePathReason::ReservedConfigFile));
        }
        Ok(())
    }

    /// Check that an indexed content source agrees with the ownership `locate` proved.
    fn require_owned_content(
        &self,
        source_index: SourceRecordIndex,
    ) -> Result<(), InfrastructureFailure> {
        let record = self.source_tree_index.source(source_index);
        let mismatch = |problem: &str| {
            InfrastructureFailure::internal(
                CompilerStage::ProjectBuildAssembly,
                format!(
                    "canonical source target {:?} {problem}",
                    record.canonical_path()
                ),
            )
        };
        if record.ownership() != SourceOwnership::Owned(self.consumer_module_id) {
            return Err(mismatch("disagrees with indexed ownership facts"));
        }
        if !matches!(
            record.classification(),
            SourceClassification::CompilerSemantic(_)
        ) {
            return Err(mismatch("is not compiler semantic"));
        }
        Ok(())
    }
}

/// Check both authored and canonical ancestry without a second source-tree scan.
fn module_directory_rejection(
    index: &SourceTreeIndex,
    directory: &Path,
    consumer: ModuleId,
    scoped_root: Option<&Path>,
) -> Option<PhysicalInvalidReason> {
    let entry_root = index.entry_root();
    if !directory.starts_with(entry_root) {
        return Some(PhysicalInvalidReason::EscapesSymlink);
    }
    if path_has_hidden_component_below(directory, entry_root) {
        return Some(PhysicalInvalidReason::HiddenPath);
    }
    // Discovery skips such as node_modules do not revoke a module's ordinary raw
    // asset reads. They never grant a shared path or admit an unindexed Content file.
    if scoped_root.is_some() && index.directory_is_excluded(directory) {
        return Some(PhysicalInvalidReason::ExcludedDirectory);
    }
    let owns_directory = match scoped_root {
        Some(root) => index.owns_resource_directory(root, directory),
        None => {
            !index.is_registered_package_path(directory)
                && !index.crosses_resource_root(directory, consumer)
                && index
                    .module_identities()
                    .nearest_module_for_directory(directory)
                    == Some(consumer)
        }
    };
    (!owns_directory).then_some(PhysicalInvalidReason::EscapesModuleBoundary)
}

fn resolve_physical_target_cached(
    settled: &mut FxHashMap<(PathBuf, PathBuf), PhysicalResolution>,
    root_directory: &Path,
    candidate: &Path,
    authored_components: &[String],
    package_libraries: &[ValidatedPackageLibrary],
    mut directory_rejection: impl FnMut(
        &Path,
    )
        -> Result<Option<PhysicalInvalidReason>, InfrastructureFailure>,
    containment_root: &Path,
) -> Result<PhysicalResolution, InfrastructureFailure> {
    let key = (root_directory.to_path_buf(), candidate.to_path_buf());
    if let Some(resolution) = settled.get(&key) {
        return Ok(resolution.clone());
    }

    let resolution = match lexical_case_check(
        root_directory,
        authored_components.iter().map(String::as_str),
        package_libraries,
        &mut directory_rejection,
        containment_root,
    )? {
        Some(reason) => PhysicalResolution::Invalid(reason),
        None => resolve_physical_target(candidate, containment_root, &mut directory_rejection)?,
    };

    settled.insert(key, resolution.clone());
    Ok(resolution)
}

/// Settle an authored physical candidate against its filesystem containment root.
fn resolve_physical_target(
    candidate: &Path,
    containment_root: &Path,
    reject: &mut impl FnMut(&Path) -> Result<Option<PhysicalInvalidReason>, InfrastructureFailure>,
) -> Result<PhysicalResolution, InfrastructureFailure> {
    Ok(match fs::canonicalize(candidate) {
        Ok(canonical) => {
            if !canonical.starts_with(containment_root) {
                PhysicalResolution::Invalid(PhysicalInvalidReason::EscapesSymlink)
            } else {
                let inspect_error = |error: std::io::Error| {
                    InfrastructureFailure::filesystem(
                        CompilerStage::ProjectBuildAssembly,
                        candidate,
                        format!("Failed to inspect file-value target: {error}"),
                    )
                };
                let mut metadata = fs::symlink_metadata(candidate).map_err(inspect_error)?;
                if metadata.is_symlink() {
                    if let Some(result) = walk_file_links(candidate, containment_root, reject)? {
                        return Ok(result);
                    }
                    metadata = fs::metadata(&canonical).map_err(inspect_error)?;
                }
                let kind = if metadata.is_dir() {
                    PathTarget::Directory
                } else if metadata.is_file() {
                    PathTarget::File
                } else {
                    return Ok(PhysicalResolution::Invalid(
                        PhysicalInvalidReason::TargetNotRegular,
                    ));
                };
                PhysicalResolution::Existing { canonical, kind }
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            // The file can appear between the failed lookup and the bounded walk. Keep
            // the observed miss so the next rebuild rechecks it rather than granting it.
            walk_file_links(candidate, containment_root, reject)?.unwrap_or_else(|| {
                PhysicalResolution::Missing(MissingTarget {
                    canonical_ancestor: None,
                    watch_path: candidate.to_owned(),
                    unresolved_target: None,
                })
            })
        }
        Err(error) if error.kind() == ErrorKind::NotADirectory => {
            PhysicalResolution::Invalid(PhysicalInvalidReason::TargetNotRegular)
        }
        Err(error) => {
            return Err(InfrastructureFailure::filesystem(
                crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly,
                candidate,
                format!("Failed to resolve file-value target: {error}"),
            ));
        }
    })
}

#[derive(Clone, Debug)]
struct MissingTarget {
    watch_path: PathBuf,
    canonical_ancestor: Option<PathBuf>,
    /// The resolved spelling when the watch is on a missing ancestor, not on the target itself.
    unresolved_target: Option<PathBuf>,
}

impl MissingTarget {
    fn path(&self) -> &Path {
        self.unresolved_target
            .as_deref()
            .unwrap_or(&self.watch_path)
    }

    fn directories(&self, target: PathTarget) -> impl Iterator<Item = &Path> {
        let container = target.container(self.path());
        [
            self.canonical_ancestor
                .as_deref()
                .filter(|ancestor| Some(*ancestor) != container),
            self.unresolved_target
                .as_ref()
                .map(|_| self.watch_path.as_path()),
            container,
        ]
        .into_iter()
        .flatten()
    }
}

/// Canonicalization erases intermediate owners. Check each link before following it,
/// sharing the same component walk for live aliases and missing watch evidence. Only
/// a chain wholly inside the owner may return to normal physical admission.
fn walk_file_links(
    candidate: &Path,
    containment_root: &Path,
    reject: &mut impl FnMut(&Path) -> Result<Option<PhysicalInvalidReason>, InfrastructureFailure>,
) -> Result<Option<PhysicalResolution>, InfrastructureFailure> {
    const MAX_SYMLINK_FOLLOWS: usize = 40;

    let mut pending = candidate.to_path_buf();
    let mut seen_paths = FxHashSet::default();
    seen_paths.insert(pending.clone());
    let mut symlinks_followed = 0;

    loop {
        let Ok(relative) = pending.strip_prefix(containment_root) else {
            return Ok(Some(PhysicalResolution::Invalid(
                PhysicalInvalidReason::EscapesSymlink,
            )));
        };
        let mut current = containment_root.to_owned();
        let mut components = relative.components().peekable();
        let mut replaced_symlink = None;

        while let Some(component) = components.next() {
            use std::path::Component;

            match component {
                Component::Prefix(prefix) => current.push(prefix.as_os_str()),
                Component::RootDir => current.push(component.as_os_str()),
                Component::CurDir => {}
                Component::ParentDir => {
                    if let Some(reason) = reject(&current)? {
                        return Ok(Some(PhysicalResolution::Invalid(reason)));
                    }
                    if current == containment_root {
                        return Ok(Some(PhysicalResolution::Invalid(
                            PhysicalInvalidReason::EscapesSymlink,
                        )));
                    }
                    current.pop();
                }
                Component::Normal(name) => {
                    let next = current.join(name);
                    match fs::symlink_metadata(&next) {
                        Ok(metadata) if metadata.file_type().is_symlink() => {
                            if let Some(reason) = reject(&current)? {
                                return Ok(Some(PhysicalResolution::Invalid(reason)));
                            }
                            if components.peek().is_none()
                                && let Some(reason) = reserved_file_reason(&next)
                                && !next.is_dir()
                            {
                                return Ok(Some(PhysicalResolution::Invalid(
                                    PhysicalInvalidReason::Reserved(reason),
                                )));
                            }
                            let target = fs::read_link(&next).map_err(|error| {
                                InfrastructureFailure::filesystem(crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly, &next, format!(
                                    "Failed to read file-value symlink target: {error}"
                                ))
                            })?;
                            let mut replacement = if target.is_absolute() {
                                target
                            } else {
                                next.parent().unwrap_or_else(|| Path::new("")).join(target)
                            };
                            for remaining in components {
                                replacement.push(remaining.as_os_str());
                            }
                            symlinks_followed += 1;
                            if symlinks_followed > MAX_SYMLINK_FOLLOWS
                                || !seen_paths.insert(replacement.clone())
                            {
                                return Err(InfrastructureFailure::filesystem(crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly, &next, "File-value symlink chain contains a cycle or exceeds the supported depth"));
                            }
                            replaced_symlink = Some(replacement);
                            break;
                        }
                        // Windows can report NotFound below a regular file. Check the
                        // owner before reporting a blocker reached through an alias.
                        Ok(metadata) if !metadata.is_dir() && components.peek().is_some() => {
                            let mut denial = reject(&current)?;
                            // A link can spell a library with different case. Library
                            // exclusion takes priority over other directory denials.
                            if symlinks_followed != 0
                                && !matches!(
                                    denial,
                                    Some(PhysicalInvalidReason::PackageLibraryPath)
                                )
                                && let Some(parent) = canonicalize_existing_path(&current)?
                                && parent != current
                            {
                                let physical = reject(&parent)?;
                                if denial.is_none()
                                    || matches!(
                                        physical,
                                        Some(PhysicalInvalidReason::PackageLibraryPath)
                                    )
                                {
                                    denial = physical;
                                }
                            }
                            return Ok(Some(PhysicalResolution::Invalid(
                                denial.unwrap_or(PhysicalInvalidReason::TargetNotRegular),
                            )));
                        }
                        Ok(_) => current.push(name),
                        Err(error) if error.kind() == ErrorKind::NotADirectory => {
                            return Ok(Some(PhysicalResolution::Invalid(
                                PhysicalInvalidReason::TargetNotRegular,
                            )));
                        }
                        Err(error) if error.kind() == ErrorKind::NotFound => {
                            // Watch the first missing component, but retain the final spelling
                            // for directory ownership and terminal marker/source checks.
                            let canonical_ancestor = canonicalize_existing_path(&current)?;
                            let watch_path = match canonical_ancestor.as_deref() {
                                Some(ancestor) if ancestor != current => ancestor.join(name),
                                _ => next,
                            };
                            let unresolved_target = if components.peek().is_some() {
                                let mut path = watch_path.clone();
                                for component in components {
                                    match component {
                                        Component::Normal(name) => path.push(name),
                                        Component::ParentDir => {
                                            path.pop();
                                        }
                                        Component::CurDir
                                        | Component::RootDir
                                        | Component::Prefix(_) => {}
                                    }
                                }
                                Some(path)
                            } else {
                                None
                            };
                            return Ok(Some(PhysicalResolution::Missing(MissingTarget {
                                watch_path,
                                canonical_ancestor,
                                unresolved_target,
                            })));
                        }
                        Err(error) => {
                            return Err(InfrastructureFailure::filesystem(crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly, &next, format!(
                                "Failed to inspect missing file-value path component: {error}"
                            )));
                        }
                    }
                }
            }
        }

        if let Some(replacement) = replaced_symlink {
            pending = replacement;
            continue;
        }

        return Ok(None);
    }
}

/// Revisit the intermediate directories of an admitted alias before reading fresh bytes.
/// Only a complete walk inside the scoped root can still authorize a read.
pub(super) fn scoped_file_link_chain_is_intact(
    alias: &Path,
    root: &Path,
    mut validate_directory: impl FnMut(&Path) -> Result<(), InfrastructureFailure>,
) -> Result<bool, InfrastructureFailure> {
    let outcome = walk_file_links(alias, root, &mut |directory| {
        if path_has_hidden_component_below(directory, root) {
            return Ok(Some(PhysicalInvalidReason::HiddenPath));
        }
        validate_directory(directory)?;
        Ok(None)
    })?;
    Ok(outcome.is_none())
}

/// Canonicalize a listed path or a proven prefix, retaining disappearance as missing evidence.
fn canonicalize_existing_path(
    existing_path: &Path,
) -> Result<Option<PathBuf>, InfrastructureFailure> {
    match fs::canonicalize(existing_path) {
        Ok(path) => Ok(Some(path)),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(None)
        }
        Err(error) => Err(InfrastructureFailure::filesystem(
            crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly,
            existing_path,
            format!("Failed to resolve file-value path: {error}"),
        )),
    }
}

/// Join validated authored components without normalizing away their lexical spelling.
fn join_components(root: &Path, components: &[String]) -> PathBuf {
    let mut candidate = root.to_path_buf();
    for component in components {
        candidate.push(component);
    }
    candidate
}

fn path_extension(path: &Path) -> &str {
    path.extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
}

/// The worker and a polling host must count the same direct children.
pub(crate) fn matches_file_pattern(path: &Path, extension: &str) -> bool {
    path.extension().is_some_and(|own| own == extension) && reserved_file_reason(path).is_none()
}

/// Only the exact file spellings are reserved. Directories of the same name are ordinary
/// topology, and wrong-case spellings are handled by structural discovery or strict lookup.
fn reserved_file_reason(path: &Path) -> Option<InvalidCompileTimePathReason> {
    let name = path.file_name()?;
    if name == RESOURCE_ROOT_FILE_NAME {
        Some(InvalidCompileTimePathReason::ReservedResourceMarker)
    } else if name == CONFIG_FILE_NAME {
        Some(InvalidCompileTimePathReason::ReservedConfigFile)
    } else {
        None
    }
}

/// Check each resolved directory prefix before inspecting the spelling of a private child.
fn lexical_case_check<'a>(
    root_directory: &Path,
    components: impl ExactSizeIterator<Item = &'a str>,
    package_libraries: &[ValidatedPackageLibrary],
    directory_rejection: &mut impl FnMut(
        &Path,
    )
        -> Result<Option<PhysicalInvalidReason>, InfrastructureFailure>,
    containment_root: &Path,
) -> Result<Option<PhysicalInvalidReason>, InfrastructureFailure> {
    let mut current = root_directory.to_path_buf();
    let component_count = components.len();
    'components: for (position, component) in components.enumerate() {
        let entries = match fs::read_dir(&current) {
            Ok(entries) => entries,
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
            {
                return Ok(None);
            }
            Err(error) => {
                return Err(InfrastructureFailure::filesystem(crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly, &current, format!("Failed to inspect file-value path casing: {error}")));
            }
        };

        let folded_component = component.to_lowercase();
        let mut case_insensitive_matches = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| {
                InfrastructureFailure::filesystem(crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly, &current, format!("Failed to inspect file-value directory entry: {error}"))
            })?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if name == component {
                current.push(component);
                let is_prefix = position + 1 < component_count;
                if is_prefix {
                    let file_type = entry.file_type().map_err(|error| {
                        InfrastructureFailure::filesystem(
                            CompilerStage::ProjectBuildAssembly,
                            &current,
                            format!("Failed to inspect file-value path component: {error}"),
                        )
                    })?;
                    // Keep the physical parent for following components so an alias to a
                    // library ancestor cannot hide the boundary.
                    if file_type.is_symlink() {
                        if let Some(PhysicalResolution::Invalid(reason)) =
                            walk_file_links(&current, containment_root, directory_rejection)?
                        {
                            return Ok(Some(reason));
                        }
                        if let Some(canonical) = canonicalize_existing_path(&current)? {
                            current = canonical;
                        }
                    }
                    if let Some(reason) = directory_rejection(&current)? {
                        return Ok(Some(reason));
                    }
                } else if package_libraries
                    .iter()
                    .any(|library| library.contains_path(&current))
                {
                    return Ok(Some(PhysicalInvalidReason::PackageLibraryPath));
                }
                continue 'components;
            }
            if name.to_lowercase() == folded_component {
                case_insensitive_matches.push(name.to_owned());
            }
        }

        if let Some(expected) = stable_case_mismatch(component, &mut case_insensitive_matches) {
            return Ok(Some(PhysicalInvalidReason::CaseMismatch {
                provided: component.to_owned(),
                expected,
            }));
        }
        // Physical resolution distinguishes a missing component from other IO errors.
        current.push(component);
    }

    Ok(None)
}

/// Select deterministic evidence for a strict-spelling mismatch.
///
/// Filesystems may expose more than one spelling that compares equal under Unicode lowercasing.
/// The diagnostic model has no ambiguity variant, so stable lexical ordering keeps the retained
/// evidence reproducible without allowing directory iteration order to leak into diagnostics.
pub(super) fn stable_case_mismatch(component: &str, matches: &mut Vec<String>) -> Option<String> {
    let folded_component = component.to_lowercase();
    matches.retain(|candidate| candidate.to_lowercase() == folded_component);
    matches.sort_unstable();
    matches.drain(..).next()
}

fn invalid_reason(
    reason: PhysicalInvalidReason,
    string_table: &mut StringTable,
) -> InvalidCompileTimePathReason {
    match reason {
        PhysicalInvalidReason::CaseMismatch { provided, expected } => {
            let mut strings = DiagnosticStringBuilder::new(string_table);
            InvalidCompileTimePathReason::CaseMismatch {
                provided: strings.intern(&provided),
                expected: strings.intern(&expected),
            }
        }
        PhysicalInvalidReason::EscapesSymlink => InvalidCompileTimePathReason::EscapesSymlink,
        PhysicalInvalidReason::EscapesModuleBoundary => {
            InvalidCompileTimePathReason::EscapesModuleBoundary
        }
        PhysicalInvalidReason::TargetNotRegular => InvalidCompileTimePathReason::TargetNotRegular,
        PhysicalInvalidReason::Reserved(reason) => reason,
        PhysicalInvalidReason::HiddenPath => InvalidCompileTimePathReason::HiddenPath,
        PhysicalInvalidReason::ExcludedDirectory => InvalidCompileTimePathReason::ExcludedDirectory,
        PhysicalInvalidReason::PackageLibraryPath => {
            InvalidCompileTimePathReason::PackageLibraryPath
        }
    }
}

/// Reject authored components that can never be a physical path under the module root.
///
/// Leading `@` is deliberately absent here: it is a parser concern — unquoted `@@` is already
/// rejected by the parser, and quoted `"@logo.svg"` is a legal filesystem component.
fn invalid_components_failure(
    components: &[String],
    authored_path: PathId,
    span: SourceSpan,
) -> Option<ResolvedFileReferenceFailure> {
    for component in components {
        if component == "." {
            return Some(ResolvedFileReferenceFailure::InvalidCompileTimePath {
                path: authored_path,
                reason: InvalidCompileTimePathReason::CurrentDirectorySegment,
                span,
            });
        }
        if component == ".." {
            return Some(ResolvedFileReferenceFailure::InvalidCompileTimePath {
                path: authored_path,
                reason: InvalidCompileTimePathReason::ParentDirectorySegment,
                span,
            });
        }
        let path = Path::new(component);
        if path.is_absolute() {
            return Some(ResolvedFileReferenceFailure::InvalidComponent { span });
        }
    }

    None
}

/// Report the source-tree exclusion an authored path's directory prefix enters.
///
/// A final `_helper.moth` is a file name, not a hidden directory. Check authored
/// directories before an excluded subtree can gain a resource record or watch.
fn authored_directory_exclusion(components: &[String]) -> Option<InvalidCompileTimePathReason> {
    let (_, directories) = components.split_last()?;
    if directories
        .iter()
        .any(|component| component.starts_with('_'))
    {
        return Some(InvalidCompileTimePathReason::HiddenPath);
    }

    None
}

/// Content selected by a single-file closure, named by the path that owns its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ContentInput {
    pub(crate) path: PathBuf,
    pub(crate) kind: SourceFileKind,
}

/// A Stage 0 outcome retained while synthetic single-file discovery is still assembling its
/// source closure. The final `SourceId` values are assigned only after that closure is complete.
#[derive(Clone, Debug)]
pub(crate) struct SingleFileResolvedReference {
    authored_path: PathId,
    span: SourceSpan,
    pub(crate) source_path: PathBuf,
    pub(crate) path_syntax: PathSyntaxId,
    pub(crate) class: PreparedFileReferenceClass,
    pub(crate) outcome: ResolvedFileReferenceOutcome<ContentInput>,
}

impl SingleFileResolvedReference {
    /// Join this occurrence to the identities of its completed source closure.
    pub(crate) fn into_final_identity(
        self,
        source_files: &SourceDatabase,
    ) -> Result<ResolvedFileReference, InfrastructureFailure> {
        let source_id = |path: &Path| {
            source_files
                .get_by_canonical_path(path)
                .map(|source| source.id)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::ProjectBuildAssembly,
                        format!("file-reference source {path:?} is absent from its source closure"),
                    )
                })
        };
        Ok(ResolvedFileReference {
            source_file: source_id(&self.source_path)?,
            path_syntax: self.path_syntax,
            class: self.class,
            outcome: self
                .outcome
                .try_map_content(|content| source_id(&content.path))?,
        })
    }
}

/// Physical resolver for synthetic single-file discovery.
///
/// It shares the exact same lexical validation, canonical containment and settled cache as the
/// directory resolver. The synthetic mode has no indexed `ModuleId`, so source ownership is
/// represented by its containing directory and the final module preparation maps canonical source
/// paths to its deterministic `SourceId`s. Boundary checks use retained directory cuts where
/// available and cache lazy probes for unindexed paths.
pub(crate) struct SingleFileReferenceResolver<'a> {
    root_directory: PathBuf,
    physical_root: Option<PathBuf>,
    pub(super) boundaries: SyntheticBoundaries,
    source_file_kinds: &'a SourceFileKindRegistry,
    resource_inputs: &'a mut ResourceInputRegistry,
    /// Text of the whole closure. A synthetic boundary has no source database while it is open.
    source_texts: SelectedSourceTextMap,
    /// The canonical Moth entry, which can be a link to a file with another extension.
    moth_entry: Option<PathBuf>,
    supplied_entry: Option<PathBuf>,
    settled: FxHashMap<(PathBuf, PathBuf), PhysicalResolution>,
    /// Config claims grow monotonically as synthetic discovery enters new directories.
    closed_config_count: usize,
}

impl<'a> SingleFileReferenceResolver<'a> {
    pub(crate) fn new(
        root_directory: PathBuf,
        source_file_kinds: &'a SourceFileKindRegistry,
        resource_inputs: &'a mut ResourceInputRegistry,
    ) -> Self {
        Self {
            root_directory,
            physical_root: None,
            boundaries: SyntheticBoundaries::default(),
            source_file_kinds,
            resource_inputs,
            source_texts: SelectedSourceTextMap::default(),
            moth_entry: None,
            supplied_entry: None,
            settled: FxHashMap::default(),
            closed_config_count: 0,
        }
    }

    /// Refuse every value of the entry the caller compiles as Moth source.
    pub(crate) fn protect_moth_entry(&mut self, canonical_path: PathBuf) {
        self.moth_entry = Some(canonical_path);
    }

    /// Use caller-supplied text for the entry document under every value and lookup.
    ///
    /// Only the direct template service, which is itself test-only, supplies an entry.
    #[cfg(test)]
    pub(crate) fn supply_entry_text(&mut self, path: PathBuf, text: String) {
        self.source_texts
            .retain_snapshot(&path, &FileSnapshot::Text(text.into()));
        self.supplied_entry = Some(path);
    }

    pub(crate) fn source_texts(&mut self) -> &mut SelectedSourceTextMap {
        &mut self.source_texts
    }

    /// A rejected collection queues no members. Wait for the queue before taking
    /// ownership of a read so only admitted sources need database slots.
    pub(crate) fn admit_content(&mut self, canonical: &Path) {
        select_content_text(canonical, self.resource_inputs, &mut self.source_texts);
    }

    pub(crate) fn retain_linked_targets(&mut self, targets: Option<Arc<LinkedSourceTargets>>) {
        self.boundaries.linked_targets = targets;
    }

    pub(crate) fn validate_entry(
        &self,
        path: &Path,
        strings: &mut StringTable,
    ) -> Result<(), crate::compiler_frontend::compiler_messages::PreparedFailure> {
        if let Some(targets) = &self.boundaries.linked_targets {
            targets.validate_config_target(path, strings)?;
        }
        Ok(())
    }

    pub(super) fn new_config_claims(&self) -> Option<&LinkedSourceTargets> {
        self.boundaries
            .linked_targets
            .as_deref()
            .filter(|targets| targets.configs.len() != self.closed_config_count)
    }

    /// A later dependency can expose a config link to an earlier file. Close the
    /// whole selection before preparing another queued member. Withdraw only paths
    /// that no other admitted occurrence still needs.
    pub(crate) fn close_selections(
        &mut self,
        references: &mut [SingleFileResolvedReference],
    ) -> FxHashSet<PathBuf> {
        let mut withdrawn = FxHashSet::default();
        let Some(protected) = self.new_config_claims() else {
            return withdrawn;
        };
        let count = protected.configs.len();
        let reserved: FxHashSet<_> = self
            .settled
            .iter()
            .filter_map(|((root, candidate), resolution)| {
                if let PhysicalResolution::Existing {
                    canonical,
                    kind: PathTarget::File,
                } = resolution
                    && protected.configs.contains_key(canonical)
                {
                    return candidate.strip_prefix(root).ok();
                }
                None
            })
            .collect();
        self.closed_config_count = count;
        if reserved.is_empty() {
            return withdrawn;
        }
        for reference in references.iter_mut() {
            if let ResolvedFileReferenceOutcome::Files(members) = &mut reference.outcome
                && members
                    .iter()
                    .any(|member| reserved.contains(Path::new(member.owner_relative_path.as_str())))
            {
                withdrawn.extend(
                    members
                        .iter_mut()
                        .filter_map(|member| member.content.take().map(|content| content.path)),
                );
                reference.outcome = ResolvedFileReferenceOutcome::Diagnostic(
                    ResolvedFileReferenceFailure::InvalidCompileTimePath {
                        path: reference.authored_path,
                        span: reference.span,
                        reason: InvalidCompileTimePathReason::ReservedConfigFile,
                    },
                );
            }
        }
        if !withdrawn.is_empty() {
            for input in references
                .iter()
                .flat_map(|reference| reference.outcome.content())
            {
                withdrawn.remove(&input.path);
            }
        }
        withdrawn
    }

    pub(crate) fn into_source_texts(self) -> SelectedSourceTextMap {
        self.source_texts
    }

    /// The native root established for physical references, if one has been needed.
    #[cfg(test)]
    pub(crate) fn physical_root(&self) -> Option<&Path> {
        self.physical_root.as_deref()
    }

    /// Settle physical claims for this source before reading any member or queuing
    /// any Content. A later path may be the first to encounter a linked config.
    pub(crate) fn select_source<'r>(
        &mut self,
        path_syntax: &PathSyntaxTable,
        references: &'r [PreparedFileReference],
        string_table: &mut StringTable,
        path_fork: &mut PathInternerFork,
    ) -> Result<Vec<PendingSelection<'r>>, InfrastructureFailure> {
        let mut pending = Vec::with_capacity(references.len());
        for reference in references {
            let path = path_syntax
                .try_path_for_token(reference.path_syntax, reference.span)?
                .root;
            let members = match reference.class {
                PreparedFileReferenceClass::File(selection)
                | PreparedFileReferenceClass::Files(selection) => {
                    let authored = AuthoredFile {
                        selection,
                        path,
                        span: reference.span,
                    };
                    match select_files(
                        self,
                        authored,
                        PathTarget::for_reference(reference.class),
                        string_table,
                        path_fork,
                    ) {
                        Ok(files) => Some(Ok(files)),
                        Err(SelectionError::Authored(failure)) => Some(Err(failure)),
                        Err(SelectionError::Infrastructure(error)) => return Err(error),
                    }
                }
                PreparedFileReferenceClass::SiteRoot
                | PreparedFileReferenceClass::GeneratedLink
                | PreparedFileReferenceClass::Extensionless => None,
            };
            pending.push(PendingSelection {
                reference,
                authored_path: path,
                members,
            });
        }
        Ok(pending)
    }

    /// Dependency probes can add config claims after file selection, but before any
    /// member is loaded. Never queue a partial collection across that boundary.
    pub(crate) fn load_source(
        &mut self,
        source_path: &Path,
        pending: Vec<PendingSelection<'_>>,
    ) -> Result<Vec<SingleFileResolvedReference>, InfrastructureFailure> {
        pending
            .into_iter()
            .map(
                |PendingSelection {
                     reference,
                     authored_path,
                     members,
                 }| {
                    let outcome = match members {
                        None => ResolvedFileReferenceOutcome::NoPhysicalTarget,
                        Some(Err(failure)) => ResolvedFileReferenceOutcome::Diagnostic(failure),
                        Some(Ok(files)) => selection_outcome(self.load_selection(files))?,
                    };
                    Ok(SingleFileResolvedReference {
                        authored_path,
                        span: reference.span,
                        source_path: source_path.to_path_buf(),
                        path_syntax: reference.path_syntax,
                        class: reference.class,
                        outcome,
                    })
                },
            )
            .collect()
    }

    fn load_selection(
        &mut self,
        files: Vec<SyntheticFile>,
    ) -> Result<Vec<ResolvedFileMember<ContentInput>>, SelectionError> {
        if let Some(targets) = &self.boundaries.linked_targets
            && let Some(file) = files
                .iter()
                .find(|file| targets.configs.contains_key(&file.canonical))
        {
            return Err(file
                .authored
                .invalid(InvalidCompileTimePathReason::ReservedConfigFile));
        }
        files.into_iter().map(|file| self.load(file)).collect()
    }
}

pub(crate) struct PendingSelection<'r> {
    reference: &'r PreparedFileReference,
    authored_path: PathId,
    members: Option<Result<Vec<SyntheticFile>, ResolvedFileReferenceFailure>>,
}

struct SyntheticFile {
    authored: AuthoredFile,
    owner_relative_path: PortableResourcePath,
    canonical: PathBuf,
    kind: Option<SourceFileKind>,
}

impl FileScope for SingleFileReferenceResolver<'_> {
    type Member = SyntheticFile;

    fn root_directory(&self) -> &Path {
        &self.root_directory
    }

    fn supported_kinds(&self) -> &SourceFileKindRegistry {
        self.source_file_kinds
    }

    fn resource_inputs(&mut self) -> &mut ResourceInputRegistry {
        self.resource_inputs
    }

    fn locate(
        &mut self,
        authored: &AuthoredFile,
        candidate: &Path,
        spelled: &[String],
        target: PathTarget,
        string_table: &mut StringTable,
    ) -> Result<PathBuf, SelectionError> {
        // Authored paths keep their lexical names for metadata, but the physical walk and
        // synthetic boundary probes must use the same root spelling.
        if self.physical_root.is_none() {
            let root = if self.root_directory.as_os_str().is_empty() {
                Path::new(".")
            } else {
                &self.root_directory
            };
            let physical_root =
                canonicalize_existing_path(root)?.unwrap_or_else(|| root.to_path_buf());
            self.boundaries.protect_root_links(&physical_root)?;
            self.physical_root = Some(physical_root);
        }
        let physical_root = self
            .physical_root
            .as_deref()
            .unwrap_or(&self.root_directory);
        let rebased;
        let candidate = if physical_root == self.root_directory {
            candidate
        } else {
            let relative = candidate.strip_prefix(&self.root_directory).map_err(|_| {
                InfrastructureFailure::internal(
                    CompilerStage::ProjectBuildAssembly,
                    "file reference escaped its synthetic lexical root after component validation",
                )
            })?;
            rebased = physical_root.join(relative);
            &rebased
        };
        // The final directory of a pattern is not a prefix in the case walk.
        if let Some(directory) = target.container(candidate)
            && let Some(reason) = synthetic_exclusion(directory, physical_root)
        {
            return Err(authored.invalid(invalid_reason(reason, string_table)));
        }
        if target == PathTarget::File
            && let Some(reason) = self.boundaries.reserved_file_reason(candidate)
        {
            return Err(authored.invalid(reason));
        }
        let mut directory_rejection = |directory: &Path| {
            synthetic_directory_rejection(&mut self.boundaries, directory, physical_root)
        };
        match resolve_physical_target_cached(
            &mut self.settled,
            physical_root,
            candidate,
            spelled,
            &[],
            &mut directory_rejection,
            physical_root,
        )? {
            PhysicalResolution::Existing { canonical, kind } => {
                if let Some(directory) = kind.container(&canonical)
                    && let Some(reason) = directory_rejection(directory)?
                {
                    return Err(authored.invalid(invalid_reason(reason, string_table)));
                }
                if kind == PathTarget::File
                    && let Some(reason) = self.boundaries.reserved_file_reason(&canonical)
                {
                    return Err(authored.invalid(reason));
                }
                target.require(kind, authored)?;
                Ok(canonical)
            }
            PhysicalResolution::Missing(missing) => {
                for directory in missing.directories(target) {
                    if let Some(reason) = directory_rejection(directory)? {
                        return Err(authored.invalid(invalid_reason(reason, string_table)));
                    }
                }
                if target == PathTarget::File {
                    if let Some(reason) = self.boundaries.reserved_file_reason(missing.path()) {
                        return Err(authored.invalid(reason));
                    }
                    self.access()
                        .check_source_kind(authored, self.canonical_kind(missing.path()))?;
                }
                self.resource_inputs
                    .record_missing_target_watch(missing.watch_path);
                Err(authored.invalid(InvalidCompileTimePathReason::MissingTarget))
            }
            PhysicalResolution::Invalid(reason) => {
                Err(authored.invalid(invalid_reason(reason, string_table)))
            }
        }
    }

    fn canonical_kind(&self, canonical: &Path) -> Option<SourceFileKind> {
        if self.moth_entry.as_deref() == Some(canonical)
            || self
                .boundaries
                .linked_targets
                .as_ref()
                .is_some_and(|targets| targets.semantic.contains(canonical))
        {
            Some(SourceFileKind::Moth)
        } else {
            physical_source_kind(canonical)
        }
    }

    fn admit(
        &mut self,
        authored: &AuthoredFile,
        owner_relative_path: PortableResourcePath,
        canonical: PathBuf,
        kind: Option<SourceFileKind>,
    ) -> Result<Self::Member, SelectionError> {
        Ok(SyntheticFile {
            authored: *authored,
            owner_relative_path,
            canonical,
            kind,
        })
    }
}

impl SingleFileReferenceResolver<'_> {
    fn load(
        &mut self,
        file: SyntheticFile,
    ) -> Result<ResolvedFileMember<ContentInput>, SelectionError> {
        let SyntheticFile {
            authored,
            owner_relative_path,
            canonical,
            kind,
        } = file;
        let canonical = canonical.as_path();
        let physical_root = self
            .physical_root
            .as_deref()
            .unwrap_or(&self.root_directory);
        // A reference to the supplied entry's own name reads the supplied text.
        let text_key = match &self.supplied_entry {
            Some(entry)
                if entry
                    .file_name()
                    .is_some_and(|name| canonical == physical_root.join(name)) =>
            {
                entry
            }
            _ => canonical,
        };
        load_selected_file(
            &authored,
            kind.map(|kind| ContentInput {
                path: text_key.to_path_buf(),
                kind,
            }),
            SelectedTarget {
                owner_relative_path,
                canonical,
                text_key,
                membership: PackageSetMembership::Ordinary,
                scoped_grant: None,
                retained_text: None,
                prepare_content: false,
            },
            self.resource_inputs,
            &mut self.source_texts,
        )
    }
}

/// Check filesystem exclusions before asking the synthetic boundary cache to probe a directory.
fn synthetic_directory_rejection(
    boundaries: &mut SyntheticBoundaries,
    directory: &Path,
    root: &Path,
) -> Result<Option<PhysicalInvalidReason>, InfrastructureFailure> {
    if let Some(reason) = synthetic_exclusion(directory, root) {
        return Ok(Some(reason));
    }
    Ok(boundaries
        .escapes_module(directory, root)?
        .then_some(PhysicalInvalidReason::EscapesModuleBoundary))
}

fn synthetic_exclusion(directory: &Path, root: &Path) -> Option<PhysicalInvalidReason> {
    if !directory.starts_with(root) {
        return Some(PhysicalInvalidReason::EscapesSymlink);
    }
    if path_has_hidden_component_below(directory, root) {
        return Some(PhysicalInvalidReason::HiddenPath);
    }
    if directory
        .ancestors()
        .take_while(|directory| *directory != root)
        .any(is_tool_directory)
    {
        return Some(PhysicalInvalidReason::ExcludedDirectory);
    }
    None
}

fn provider_target_denial(reason: PhysicalInvalidReason) -> SyntheticProviderTarget {
    match reason {
        PhysicalInvalidReason::EscapesModuleBoundary
        | PhysicalInvalidReason::Reserved(_)
        | PhysicalInvalidReason::PackageLibraryPath => SyntheticProviderTarget::OutsideOwner,
        PhysicalInvalidReason::EscapesSymlink => SyntheticProviderTarget::EscapingLink,
        PhysicalInvalidReason::CaseMismatch { .. }
        | PhysicalInvalidReason::TargetNotRegular
        | PhysicalInvalidReason::HiddenPath
        | PhysicalInvalidReason::ExcludedDirectory => SyntheticProviderTarget::Missing,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DirectoryBoundary {
    Ordinary,
    Semantic,
    Resource,
}

pub(super) enum SyntheticProviderTarget {
    Owned(PathBuf),
    Missing,
    OutsideOwner,
    EscapingLink,
}

/// One bounded probe cache shared by synthetic dependencies, providers and file values.
#[derive(Default)]
pub(super) struct SyntheticBoundaries {
    directories: FxHashMap<PathBuf, DirectoryBoundary>,
    /// Indexed ownership and reverse links, extended only by probes this walk needs.
    pub(super) linked_targets: Option<Arc<LinkedSourceTargets>>,
}

impl SingleFileReferenceResolver<'_> {
    /// Check both the authored path and the destination before admitting a provider's bytes.
    pub(super) fn resolve_provider_target<'a>(
        &mut self,
        resolver: &ProjectPathResolver,
        module_root: &Path,
        declaring_file: &Path,
        candidate: &Path,
        components: impl ExactSizeIterator<Item = &'a str>,
    ) -> Result<SyntheticProviderTarget, InfrastructureFailure> {
        // An atomic retarget can make the alias ineligible for ordinary watch interest.
        // Retain its authored spelling even if the new target fails admission.
        self.resource_inputs
            .record_lookup(|| FileLookup::File(candidate.to_path_buf()));

        let entry_root = resolver.entry_root();
        let mut reject = |directory: &Path| {
            // Registered package boundaries take precedence over project module ownership,
            // including when the indexed project directory itself was not a semantic cut.
            if resolver
                .source_package_for_file(directory)
                .is_some_and(|(_, root)| root != entry_root && root.starts_with(entry_root))
            {
                return Ok(Some(PhysicalInvalidReason::EscapesModuleBoundary));
            }
            synthetic_directory_rejection(&mut self.boundaries, directory, module_root)
        };
        // The spelling can contain a skipped directory that disappears during the symlink walk.
        // Check it without probing boundary markers until the walk has verified each prefix.
        if let Some(parent) = candidate.parent()
            && let Some(reason) = synthetic_exclusion(parent, module_root)
        {
            return Ok(provider_target_denial(reason));
        }
        if let Some(reason) =
            lexical_case_check(module_root, components, &[], &mut reject, module_root)?
        {
            return Ok(provider_target_denial(reason));
        }
        let canonical = match fs::canonicalize(candidate) {
            Ok(canonical) => canonical,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Ok(SyntheticProviderTarget::Missing);
            }
            Err(error) => {
                return Err(InfrastructureFailure::filesystem(
                    CompilerStage::ProjectBuildAssembly,
                    declaring_file,
                    format!(
                        "Failed to canonicalize external import prefix '{}': {error}",
                        portable_path_text(candidate)
                    ),
                ));
            }
        };
        if !canonical.starts_with(module_root) {
            return Ok(SyntheticProviderTarget::EscapingLink);
        }
        // Intermediate aliases may leave and re-enter the owner even when the two
        // endpoint directories are both visible.
        if canonical != candidate
            && let Some(denial) = walk_file_links(candidate, module_root, &mut reject)?
        {
            return Ok(match denial {
                PhysicalResolution::Invalid(reason) => provider_target_denial(reason),
                _ => SyntheticProviderTarget::Missing,
            });
        }
        if let Some(parent) = canonical.parent()
            && let Some(reason) = reject(parent)?
        {
            return Ok(provider_target_denial(reason));
        }
        if self.boundaries.reserved_file_reason(&canonical).is_some()
            || self
                .boundaries
                .linked_targets
                .as_ref()
                .is_some_and(|targets| targets.semantic.contains(&canonical))
        {
            return Ok(SyntheticProviderTarget::OutsideOwner);
        }

        // A symlink cannot make a compiler source or a file of another kind provider-owned.
        if canonical.extension() != candidate.extension()
            || physical_source_kind(&canonical).is_some()
        {
            return Ok(SyntheticProviderTarget::Missing);
        }
        let metadata = fs::metadata(&canonical).map_err(|error| {
            InfrastructureFailure::filesystem(
                CompilerStage::SourceLoading,
                &canonical,
                format!("Failed to inspect provider dependency: {error}"),
            )
        })?;
        if !metadata.is_file() {
            return Ok(SyntheticProviderTarget::Missing);
        }
        Ok(SyntheticProviderTarget::Owned(canonical))
    }
}

impl SyntheticBoundaries {
    /// A synthetic owner does not index sibling sources. Only the four possible
    /// source/config links at the selected root can disguise private bytes there.
    pub(super) fn protect_root_links(&mut self, root: &Path) -> Result<(), InfrastructureFailure> {
        for name in [
            CONFIG_FILE_NAME,
            ENTRY_ROOT_FILE_NAME,
            NORMAL_ROOT_FILE_NAME,
            SUPPORT_ROOT_FILE_NAME,
        ] {
            let path = root.join(name);
            match fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.is_symlink() => {
                    if name == CONFIG_FILE_NAME {
                        self.protect_linked_config(&path)?;
                    } else if let Some(canonical) = canonicalize_existing_path(&path)? {
                        let targets = self.linked_targets.get_or_insert_with(Arc::default);
                        if !targets.semantic.contains(&canonical) {
                            Arc::make_mut(targets).semantic.insert(canonical);
                        }
                    }
                }
                Ok(_) => {}
                Err(error)
                    if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
                Err(error) => {
                    return Err(InfrastructureFailure::filesystem(
                        CompilerStage::ProjectBuildAssembly,
                        &path,
                        format!("Failed to inspect a synthetic root: {error}"),
                    ));
                }
            }
        }
        Ok(())
    }

    fn protect_linked_config(&mut self, path: &Path) -> Result<(), InfrastructureFailure> {
        if let Some(canonical) = canonicalize_existing_path(path)? {
            let targets = self.linked_targets.get_or_insert_with(Arc::default);
            if !targets.configs.contains_key(&canonical) {
                Arc::make_mut(targets)
                    .configs
                    .insert(canonical, path.to_path_buf());
            }
        }
        Ok(())
    }

    fn reserved_file_reason(&self, path: &Path) -> Option<InvalidCompileTimePathReason> {
        reserved_file_reason(path).or_else(|| {
            self.linked_targets
                .as_ref()
                .is_some_and(|targets| targets.configs.contains_key(path))
                .then_some(InvalidCompileTimePathReason::ReservedConfigFile)
        })
    }
    pub(super) fn escapes_module(
        &mut self,
        directory: &Path,
        root: &Path,
    ) -> Result<bool, InfrastructureFailure> {
        Ok(self.nearest_boundary(directory, root)? != DirectoryBoundary::Ordinary)
    }

    /// Semantic roots restore ordinary source ownership even beside a marker.
    pub(super) fn is_raw_source(
        &mut self,
        source: &Path,
        root: &Path,
    ) -> Result<bool, InfrastructureFailure> {
        // A directory named @config.moth can have a normal facade. Its spelling
        // belongs to dependency resolution; linked targets are protected below.
        if source
            .file_name()
            .is_some_and(|name| name == RESOURCE_ROOT_FILE_NAME)
        {
            return Ok(true);
        }
        let Some(parent) = source.parent() else {
            return Ok(false);
        };
        Ok(
            self.nearest_boundary(parent, root)? == DirectoryBoundary::Resource
                || self
                    .linked_targets
                    .as_ref()
                    .is_some_and(|targets| targets.configs.contains_key(source)),
        )
    }

    /// The retained semantic cut of a reached canonical helper, without probing other inputs.
    ///
    /// Source dependency resolution has already checked this ancestry through `is_raw_source`.
    /// The standalone root itself stays implicit, and an alias's listed path supplies no owner.
    pub(super) fn probed_module_directory<'a>(
        &self,
        source: &'a Path,
        root: &Path,
    ) -> Option<&'a Path> {
        for directory in source
            .ancestors()
            .skip(1)
            .take_while(|directory| *directory != root && directory.starts_with(root))
        {
            match self.directories.get(directory)? {
                DirectoryBoundary::Ordinary => {}
                DirectoryBoundary::Semantic => return Some(directory),
                DirectoryBoundary::Resource => return None,
            }
        }
        None
    }

    fn nearest_boundary(
        &mut self,
        path: &Path,
        root: &Path,
    ) -> Result<DirectoryBoundary, InfrastructureFailure> {
        for directory in path
            .ancestors()
            .take_while(|directory| *directory != root && directory.starts_with(root))
        {
            // Indexed cuts are local to the canonical directory. Keep the request's root
            // exclusive even when it is a document's parent inside that indexed tree.
            let boundary = if let Some(boundary) = self.directories.get(directory) {
                *boundary
            } else if let Some(ownership) = self
                .linked_targets
                .as_ref()
                .and_then(|targets| targets.directory_ownership(directory))
            {
                if ownership.has_unsettled_config_alias {
                    self.protect_linked_config(&directory.join(CONFIG_FILE_NAME))?;
                    self.directories
                        .insert(directory.to_path_buf(), ownership.boundary);
                }
                ownership.boundary
            } else if let Some(physical) = canonicalize_existing_path(directory)?
                && physical != directory
                && physical.starts_with(root)
            {
                // Check canonical ancestry before a second link can lead back out of it.
                let boundary = self.nearest_boundary(&physical, root)?;
                self.directories.insert(directory.to_path_buf(), boundary);
                boundary
            } else {
                let boundary = self.directory_boundary(directory)?;
                self.directories.insert(directory.to_path_buf(), boundary);
                boundary
            };
            if boundary != DirectoryBoundary::Ordinary {
                return Ok(boundary);
            }
        }
        Ok(DirectoryBoundary::Ordinary)
    }

    fn directory_boundary(
        &mut self,
        directory: &Path,
    ) -> Result<DirectoryBoundary, InfrastructureFailure> {
        let boundary = match fs::read_dir(directory) {
            Ok(entries) => {
                let mut boundary = DirectoryBoundary::Ordinary;
                for entry in entries {
                    let entry = entry.map_err(|error| {
                        InfrastructureFailure::filesystem(crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly, directory, format!("Failed to read module boundary directory entry: {error}"))
                    })?;
                    let name = entry.file_name();
                    if name == CONFIG_FILE_NAME {
                        let kind = entry.file_type().map_err(|error| {
                            InfrastructureFailure::filesystem(
                                CompilerStage::ProjectBuildAssembly,
                                &entry.path(),
                                format!(
                                    "Failed to inspect the reserved synthetic config path: {error}"
                                ),
                            )
                        })?;
                        if kind.is_symlink() {
                            self.protect_linked_config(&entry.path())?;
                        }
                        continue;
                    }
                    if boundary == DirectoryBoundary::Semantic {
                        continue;
                    }
                    if name == RESOURCE_ROOT_FILE_NAME {
                        boundary = DirectoryBoundary::Resource;
                    } else if name.to_str().is_some_and(file_name_is_module_root_file)
                        && entry.path().is_file()
                    {
                        boundary = DirectoryBoundary::Semantic;
                    }
                }
                boundary
            }
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
            {
                DirectoryBoundary::Ordinary
            }
            Err(error) => {
                return Err(InfrastructureFailure::filesystem(crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly, directory, format!("Failed to inspect module boundary directory: {error}")));
            }
        };
        Ok(boundary)
    }
}
