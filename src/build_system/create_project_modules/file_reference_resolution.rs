//! Stage 0 physical resolution for graph-active file references.
//!
//! WHAT: resolves prepared, non-dependency file-reference rows from the consuming module root,
//! validates filesystem and module ownership, and publishes one compiler-facing outcome per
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
use crate::compiler_frontend::paths::file_selection::{
    FileSelection, FileView, FileViewSet, wildcard_extension,
};
use crate::compiler_frontend::paths::path_normalization::path_has_hidden_component_below;
use crate::compiler_frontend::paths::path_syntax::{PathSyntaxId, PathSyntaxTable};
use crate::compiler_frontend::paths::resource_identity::PortableResourcePath;
use crate::compiler_frontend::source::{SourceDatabase, SourceId, SourceSpan};
use crate::compiler_frontend::source_packages::root_file::file_name_is_module_root_file;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::projects::settings::CONFIG_FILE_NAME;

use rustc_hash::{FxHashMap, FxHashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::module_identity::ModuleId;
use super::resource_inputs::ResourceInputRegistry;
use super::source_loading::SelectedSourceTextMap;
use super::source_tree_index::{
    SourceClassification, SourceOwnership, SourceRecordIndex, SourceTreeIndex,
};

/// The compiler source kind named by a recognised physical source filename.
///
/// WHAT: looks at the canonical file's extension only; alias spellings never participate.
/// WHY: the single-file resolver has no source-tree index, so the file that owns the bytes must
///      decide Moth-versus-content while active-builder support remains a registry concern.
fn physical_source_kind(canonical: &Path) -> Option<SourceFileKind> {
    canonical
        .extension()
        .and_then(|extension| extension.to_str())
        .and_then(SourceFileKind::from_extension)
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
#[derive(Clone, Copy, PartialEq, Eq)]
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
}

/// Admission rules of the module or synthetic root that declares a path.
///
/// Both scopes share one walk from authored path to loaded files. Each scope decides which
/// canonical targets it owns and where prepared content is recorded.
trait FileScope {
    type Content;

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

    /// Register and read the requested values of one admitted file.
    fn load(
        &mut self,
        authored: &AuthoredFile,
        owner_relative_path: PortableResourcePath,
        canonical: &Path,
        kind: Option<SourceFileKind>,
    ) -> Result<ResolvedFileMember<Self::Content>, SelectionError>;
}

/// Settle one authored path as an ordinary outcome.
fn resolve_selection<Scope: FileScope>(
    scope: &mut Scope,
    authored: AuthoredFile,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<ResolvedFileReferenceOutcome<Scope::Content>, InfrastructureFailure> {
    match select_files(scope, authored, string_table, path_fork) {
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
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<Vec<ResolvedFileMember<Scope::Content>>, SelectionError> {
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

    let pattern = components
        .split_last()
        .and_then(|(name, parents)| Some((wildcard_extension(name)?, parents)));
    let Some((extension, parents)) = pattern else {
        let candidate = join_components(scope.root_directory(), &components);
        return select_file(scope, &authored, &candidate, &components, string_table)
            .map(|member| vec![member]);
    };

    // A kind mistake belongs to the pattern, so it is reported even when nothing matches.
    authored.content_kind(extension, scope.supported_kinds(), string_table)?;
    let parent = AuthoredFile {
        path: path_fork.parent(authored.path).unwrap_or(PathId::ROOT),
        ..authored
    };
    let directory = join_components(scope.root_directory(), parents);
    let canonical_directory = scope.locate(
        &parent,
        &directory,
        parents,
        PathTarget::Directory,
        string_table,
    )?;
    let names = scope
        .resource_inputs()
        .directory_files(&canonical_directory)?;
    let mut members = Vec::new();
    let mut folded_names = FxHashSet::default();
    for name in names.iter().filter(|name| {
        Path::new(name)
            .extension()
            .is_some_and(|own| own == extension)
    }) {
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
/// An alias cannot expose a Moth source through any value, or prepare content under a name of
/// another kind. Both checks run before the target is registered or read.
fn select_file<Scope: FileScope>(
    scope: &mut Scope,
    authored: &AuthoredFile,
    candidate: &Path,
    spelled: &[String],
    string_table: &mut StringTable,
) -> Result<ResolvedFileMember<Scope::Content>, SelectionError> {
    let canonical = scope.locate(authored, candidate, spelled, PathTarget::File, string_table)?;
    let canonical_kind = scope.canonical_kind(&canonical);
    if canonical_kind == Some(SourceFileKind::Moth) {
        return Err(ResolvedFileReferenceFailure::MothTargetHasNoValue {
            span: authored.span,
        }
        .into());
    }
    let extension = candidate
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default();
    let kind = authored.content_kind(extension, scope.supported_kinds(), string_table)?;
    if kind.is_some() && canonical_kind != kind {
        return Err(authored.invalid(InvalidCompileTimePathReason::ContentKindMismatch));
    }
    let owner_relative_path = owner_relative_path(candidate, scope.root_directory())?;
    scope.load(authored, owner_relative_path, &canonical, kind)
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
    /// Text a source database already retained for this file.
    retained_text: Option<Arc<str>>,
    /// Whether that database already holds an outcome for this file, including a failed read.
    text_is_settled: bool,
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
        resource = Some(
            resource_inputs
                .register_source_with_membership(target.canonical.to_path_buf(), target.membership),
        );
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
    // A failed content read stays in the text map. Preparation reports it against the source.
    if content.is_some() && known.is_none() && !target.text_is_settled {
        if let Some(read) = resource_inputs.snapshot_for_path(target.canonical) {
            texts.retain_snapshot(target.text_key, read);
        } else if texts.load(target.text_key).is_ok()
            && let Some(text) = texts.snapshot(target.text_key)
        {
            resource_inputs.share_snapshot(target.canonical, FileSnapshot::Text(Arc::clone(text)));
        }
    }

    Ok(ResolvedFileMember {
        owner_relative_path: target.owner_relative_path,
        content,
        resource: resource.filter(|_| views.contains(FileView::Url)),
        snapshot,
    })
}

/// The logical name a file keeps under its declaring module.
fn owner_relative_path(
    candidate: &Path,
    root_directory: &Path,
) -> Result<PortableResourcePath, InfrastructureFailure> {
    let relative_path = candidate.strip_prefix(root_directory).map_err(|_| {
        InfrastructureFailure::internal(
            CompilerStage::ProjectBuildAssembly,
            "file reference escaped its consumer module root after component validation",
        )
    })?;
    PortableResourcePath::from_relative_logical_path(relative_path)
}

#[derive(Clone, Debug)]
enum PhysicalResolution {
    File(PathBuf),
    Directory(PathBuf),
    Missing {
        watch_path: PathBuf,
        canonical_ancestor: Option<PathBuf>,
        missing_directory_prefix: Option<PathBuf>,
    },
    Invalid(PhysicalInvalidReason),
}

#[derive(Clone, Debug)]
enum PhysicalInvalidReason {
    CaseMismatch { provided: String, expected: String },
    EscapesSymlink,
    TargetNotRegular,
    ReservedConfigFile,
    PackageLibraryPath,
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
        // `.moth` values, including `@config.moth`, are never physical targets: AST owns their
        // `MothFileHasNoValue` rejection. A directory with the same name is ordinary topology;
        // only a canonical file alias to the exact name is rejected by physical resolution.
        let outcome = match reference.class {
            PreparedFileReferenceClass::SiteRoot
            | PreparedFileReferenceClass::GeneratedLink
            | PreparedFileReferenceClass::Extensionless => {
                ResolvedFileReferenceOutcome::NoPhysicalTarget
            }
            PreparedFileReferenceClass::SourceKindNoFileValue => {
                ResolvedFileReferenceOutcome::IdentifiedSourceKind
            }
            PreparedFileReferenceClass::File(selection)
            | PreparedFileReferenceClass::Files(selection) => {
                let previous_content = discovered_content_sources.len();
                let mut scope = ModuleFileScope {
                    source_tree_index: self.source_tree_index,
                    resource_inputs: self.resource_inputs,
                    settled: &mut self.settled,
                    consumer_module_id,
                    source_files,
                    source_texts: selected_source_texts,
                    discovered_content_sources,
                };
                let outcome = resolve_selection(
                    &mut scope,
                    AuthoredFile {
                        selection,
                        path: authored_path,
                        span: reference.span,
                    },
                    string_table,
                    path_fork,
                )?;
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
    source_files: &'r SourceDatabase,
    source_texts: &'r mut SelectedSourceTextMap,
    discovered_content_sources: &'r mut Vec<SourceRecordIndex>,
}

impl FileScope for ModuleFileScope<'_> {
    type Content = SourceId;

    fn root_directory(&self) -> &Path {
        self.source_tree_index
            .module_identities()
            .record(self.consumer_module_id)
            .root_directory()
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

        if enters_package_library(candidate) {
            return Err(authored.invalid(InvalidCompileTimePathReason::PackageLibraryPath));
        }
        if target
            .container(candidate)
            .is_some_and(|directory| self.escapes_module_boundary(directory))
        {
            return Err(authored.invalid(InvalidCompileTimePathReason::EscapesModuleBoundary));
        }
        let resolution = resolve_physical_target_cached(
            self.settled,
            index
                .module_identities()
                .record(self.consumer_module_id)
                .root_directory(),
            candidate,
            spelled,
            package_libraries,
            || Ok(entry_root.to_path_buf()),
        )?;
        let canonical = match (resolution, target) {
            (PhysicalResolution::File(canonical), PathTarget::File)
            | (PhysicalResolution::Directory(canonical), PathTarget::Directory) => canonical,
            (PhysicalResolution::File(_), PathTarget::Directory) => {
                return Err(authored.invalid(InvalidCompileTimePathReason::TargetNotDirectory));
            }
            (PhysicalResolution::Directory(_), PathTarget::File) => {
                return Err(authored.invalid(InvalidCompileTimePathReason::TargetIsDirectory));
            }
            (
                PhysicalResolution::Missing {
                    watch_path,
                    canonical_ancestor,
                    missing_directory_prefix,
                },
                _,
            ) => {
                if [
                    Some(&watch_path),
                    missing_directory_prefix.as_ref(),
                    canonical_ancestor.as_ref(),
                ]
                .into_iter()
                .flatten()
                .any(|path| enters_package_library(path))
                {
                    return Err(authored.invalid(InvalidCompileTimePathReason::PackageLibraryPath));
                }
                if canonical_ancestor
                    .as_deref()
                    .is_some_and(|ancestor| self.escapes_module_boundary(ancestor))
                {
                    return Err(
                        authored.invalid(InvalidCompileTimePathReason::EscapesModuleBoundary)
                    );
                }
                // A missing target behind a visible alias can still resolve under a hidden
                // subtree. Diagnose it before recording a watch so excluded content gains no
                // watcher edge.
                if [
                    target.container(&watch_path),
                    canonical_ancestor.as_deref(),
                    missing_directory_prefix.as_deref(),
                ]
                .into_iter()
                .flatten()
                .any(|path| path_has_hidden_component_below(path, entry_root))
                {
                    return Err(authored.invalid(InvalidCompileTimePathReason::HiddenPath));
                }
                self.resource_inputs.record_missing_target_watch(watch_path);
                return Err(authored.invalid(InvalidCompileTimePathReason::MissingTarget));
            }
            (PhysicalResolution::Invalid(reason), _) => {
                return Err(authored.invalid(invalid_reason(
                    reason,
                    &mut DiagnosticStringBuilder::new(string_table),
                )));
            }
        };

        // The bootstrap config source is build-only even when an authored alias resolves to its
        // canonical path under an ordinary-looking sibling name. Exclude that one source identity
        // before source admission; the SourceTreeIndex never contains it as an ordinary row.
        if index.config_source_path(self.source_files) == Some(canonical.as_path()) {
            return Err(authored.invalid(InvalidCompileTimePathReason::ReservedConfigFile));
        }

        if enters_package_library(&canonical) {
            return Err(authored.invalid(InvalidCompileTimePathReason::PackageLibraryPath));
        }

        // Canonical directory ancestry catches a visible symlink alias whose physical target lies
        // inside an excluded `_` subtree. A file's own name is not a directory component.
        let owner = target.container(&canonical);
        if owner.is_some_and(|directory| path_has_hidden_component_below(directory, entry_root)) {
            return Err(authored.invalid(InvalidCompileTimePathReason::HiddenPath));
        }

        let owner = owner.unwrap_or(entry_root);
        if index.is_registered_package_path(owner)
            || index
                .module_identities()
                .nearest_module_for_directory(owner)
                != Some(self.consumer_module_id)
        {
            return Err(authored.invalid(InvalidCompileTimePathReason::EscapesModuleBoundary));
        }
        Ok(canonical)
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

    fn load(
        &mut self,
        authored: &AuthoredFile,
        owner_relative_path: PortableResourcePath,
        canonical: &Path,
        kind: Option<SourceFileKind>,
    ) -> Result<ResolvedFileMember, SelectionError> {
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
        // Module resources inherit their boundary's registration provenance: a file authored in a
        // compiler-shipped package belongs to the installed set, while a project or custom package
        // resource stays ordinary.
        load_selected_file(
            authored,
            content,
            SelectedTarget {
                owner_relative_path,
                canonical,
                text_key: canonical,
                membership: self.source_tree_index.package_set_membership(),
                retained_text: registered
                    .and_then(|source| self.source_files.retained_snapshot(source.id))
                    .cloned(),
                text_is_settled: registered
                    .is_some_and(|source| !self.source_files.is_source_pending(source.id)),
            },
            self.resource_inputs,
            self.source_texts,
        )
    }
}

impl ModuleFileScope<'_> {
    /// Whether a directory belongs to another module or package. Unowned directories stay open.
    fn escapes_module_boundary(&self, directory: &Path) -> bool {
        self.source_tree_index.is_registered_package_path(directory)
            || self
                .source_tree_index
                .module_identities()
                .nearest_module_for_directory(directory)
                .is_some_and(|module_id| module_id != self.consumer_module_id)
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

fn resolve_physical_target_cached(
    settled: &mut FxHashMap<(PathBuf, PathBuf), PhysicalResolution>,
    root_directory: &Path,
    candidate: &Path,
    authored_components: &[String],
    package_libraries: &[ValidatedPackageLibrary],
    containment_root: impl FnOnce() -> Result<PathBuf, InfrastructureFailure>,
) -> Result<PhysicalResolution, InfrastructureFailure> {
    let key = (root_directory.to_path_buf(), candidate.to_path_buf());
    if let Some(resolution) = settled.get(&key) {
        return Ok(resolution.clone());
    }

    let resolution =
        match lexical_case_check(root_directory, authored_components, package_libraries)? {
            Some(reason) => PhysicalResolution::Invalid(reason),
            None => resolve_physical_target(candidate, &containment_root()?)?,
        };

    settled.insert(key, resolution.clone());
    Ok(resolution)
}

/// Settle an authored physical candidate against its filesystem containment root.
fn resolve_physical_target(
    candidate: &Path,
    containment_root: &Path,
) -> Result<PhysicalResolution, InfrastructureFailure> {
    Ok(match fs::canonicalize(candidate) {
        Ok(canonical) => {
            if !canonical.starts_with(containment_root) {
                PhysicalResolution::Invalid(PhysicalInvalidReason::EscapesSymlink)
            } else {
                let metadata = fs::metadata(&canonical).map_err(|error| {
                    InfrastructureFailure::filesystem(
                        CompilerStage::ProjectBuildAssembly,
                        &canonical,
                        format!("Failed to inspect file-value target: {error}"),
                    )
                })?;
                if metadata.is_dir() {
                    PhysicalResolution::Directory(canonical)
                } else if !metadata.is_file() {
                    PhysicalResolution::Invalid(PhysicalInvalidReason::TargetNotRegular)
                } else if path_names_reserved_config_file(&canonical) {
                    // An authored extension can alias the build-only config file through a
                    // symlink. The canonical name decides the reservation, so neither source
                    // nor resource dispatch may observe the target.
                    PhysicalResolution::Invalid(PhysicalInvalidReason::ReservedConfigFile)
                } else {
                    PhysicalResolution::File(canonical)
                }
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let missing = resolve_missing_target_evidence(candidate)?;
            if missing.non_directory_ancestor {
                PhysicalResolution::Invalid(PhysicalInvalidReason::TargetNotRegular)
            } else if missing
                .canonical_ancestor
                .as_deref()
                .is_some_and(|ancestor| !ancestor.starts_with(containment_root))
            {
                PhysicalResolution::Invalid(PhysicalInvalidReason::EscapesSymlink)
            } else if missing.missing_directory_prefix.is_none()
                && path_names_reserved_config_file(&missing.watch_path)
            {
                // A dangling alias whose terminal physical spelling is the config file stays
                // reserved; it must not publish a watch interest either.
                PhysicalResolution::Invalid(PhysicalInvalidReason::ReservedConfigFile)
            } else {
                PhysicalResolution::Missing {
                    watch_path: missing.watch_path,
                    canonical_ancestor: missing.canonical_ancestor,
                    missing_directory_prefix: missing.missing_directory_prefix,
                }
            }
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

struct MissingTargetEvidence {
    watch_path: PathBuf,
    canonical_ancestor: Option<PathBuf>,
    non_directory_ancestor: bool,
    /// The first missing component when further components follow it. This is a missing directory
    /// prefix and must still participate in hidden-ancestry checks.
    missing_directory_prefix: Option<PathBuf>,
}

/// Resolve a missing target component by component, following dangling symlinks lexically so
/// ownership and containment are settled before a watch is published. Symlink target components
/// are spliced ahead of the remaining path and only then interpreted, preserving `link/..`
/// semantics. The evidence is retained in the physical cache for repeated occurrences.
fn resolve_missing_target_evidence(
    candidate: &Path,
) -> Result<MissingTargetEvidence, InfrastructureFailure> {
    const MAX_SYMLINK_FOLLOWS: usize = 40;

    let mut pending = candidate.to_path_buf();
    let mut seen_paths = FxHashSet::default();
    seen_paths.insert(pending.clone());
    let mut symlinks_followed = 0;

    loop {
        let mut current = PathBuf::new();
        let mut components = pending.components().peekable();
        let mut replaced_symlink = None;

        while let Some(component) = components.next() {
            use std::path::Component;

            match component {
                Component::Prefix(prefix) => current.push(prefix.as_os_str()),
                Component::RootDir => current.push(component.as_os_str()),
                Component::CurDir => {}
                Component::ParentDir => {
                    current.pop();
                }
                Component::Normal(name) => {
                    let next = current.join(name);
                    match fs::symlink_metadata(&next) {
                        Ok(metadata) if metadata.file_type().is_symlink() => {
                            let target = fs::read_link(&next).map_err(|error| {
                                InfrastructureFailure::filesystem(crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly, &next, format!(
                                    "Failed to read dangling file-value symlink target: {error}"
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
                        Ok(_) => current.push(name),
                        Err(error)
                            if matches!(
                                error.kind(),
                                ErrorKind::NotFound | ErrorKind::NotADirectory
                            ) =>
                        {
                            // `next` is missing. If further components follow, the missing path
                            // continues through directory components that do not exist yet. Keep
                            // those directory spellings (excluding the terminal file name) so a
                            // hidden component later in a dangling alias target is still found.
                            let remaining_components = components.clone().collect::<Vec<_>>();
                            let missing_directory_prefix = if remaining_components.is_empty() {
                                None
                            } else {
                                let mut prefix = next.clone();
                                for component in remaining_components
                                    .iter()
                                    .take(remaining_components.len().saturating_sub(1))
                                {
                                    match component {
                                        std::path::Component::Normal(name) => prefix.push(name),
                                        std::path::Component::ParentDir => {
                                            prefix.pop();
                                        }
                                        std::path::Component::CurDir
                                        | std::path::Component::RootDir
                                        | std::path::Component::Prefix(_) => {}
                                    }
                                }
                                Some(prefix)
                            };
                            let canonical_ancestor = canonicalize_existing_path(&current)?;
                            let missing_directory_prefix = missing_directory_prefix.map(|prefix| {
                                match (&canonical_ancestor, prefix.strip_prefix(&current)) {
                                    (Some(ancestor), Ok(suffix)) => ancestor.join(suffix),
                                    _ => prefix,
                                }
                            });
                            return Ok(MissingTargetEvidence {
                                watch_path: next,
                                non_directory_ancestor: fs::symlink_metadata(&current)
                                    .map(|metadata| !metadata.is_dir())
                                    .unwrap_or(false),
                                canonical_ancestor,
                                missing_directory_prefix,
                            });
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

        return Ok(MissingTargetEvidence {
            watch_path: pending.clone(),
            canonical_ancestor: canonicalize_existing_path(&pending)?,
            non_directory_ancestor: false,
            missing_directory_prefix: None,
        });
    }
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

/// Whether a physical path names the build-only config file.
///
/// Only the exact final filename is reserved. A directory with the same name follows ordinary
/// rules, and a file such as `@Config.moth` stays an ordinary invalid marker spelling handled by
/// discovery.
fn path_names_reserved_config_file(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name == CONFIG_FILE_NAME)
}

/// Check spelling along the authored path without listing any package library through an alias.
fn lexical_case_check(
    root_directory: &Path,
    components: &[String],
    package_libraries: &[ValidatedPackageLibrary],
) -> Result<Option<PhysicalInvalidReason>, InfrastructureFailure> {
    let mut current = root_directory.to_path_buf();
    'components: for component in components {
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
                if !package_libraries.is_empty() {
                    let file_type = entry.file_type().map_err(|error| {
                        InfrastructureFailure::filesystem(
                            CompilerStage::ProjectBuildAssembly,
                            &current,
                            format!("Failed to inspect file-value path component: {error}"),
                        )
                    })?;
                    // Keep the physical parent for following components so an alias to a
                    // library ancestor cannot hide the boundary.
                    if file_type.is_symlink()
                        && let Some(canonical) = canonicalize_existing_path(&current)?
                    {
                        current = canonical;
                    }
                    if package_libraries
                        .iter()
                        .any(|library| library.contains_path(&current))
                    {
                        return Ok(Some(PhysicalInvalidReason::PackageLibraryPath));
                    }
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
    strings: &mut DiagnosticStringBuilder<'_>,
) -> InvalidCompileTimePathReason {
    match reason {
        PhysicalInvalidReason::CaseMismatch { provided, expected } => {
            InvalidCompileTimePathReason::CaseMismatch {
                provided: strings.intern(&provided),
                expected: strings.intern(&expected),
            }
        }
        PhysicalInvalidReason::EscapesSymlink => InvalidCompileTimePathReason::EscapesSymlink,
        PhysicalInvalidReason::TargetNotRegular => InvalidCompileTimePathReason::TargetNotRegular,
        PhysicalInvalidReason::ReservedConfigFile => {
            InvalidCompileTimePathReason::ReservedConfigFile
        }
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
/// Only non-final components are proven directories: a final `_helper.moth` is an ordinary source
/// file and a final `.moth` is a source-kind value owned by AST. The check stays lexical so
/// resolution rejects the path before an unindexed target reaches the source index or an excluded
/// subtree gains a resource record or missing-target watch.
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
/// paths to its deterministic `SourceId`s. Module-boundary legality for file values is detected
/// lazily: every directory between a target and the synthetic root is probed with one `read_dir`
/// for a child module root file, with the probe verdict cached per directory.
pub(crate) struct SingleFileReferenceResolver<'a> {
    root_directory: PathBuf,
    physical_root: Option<PathBuf>,
    boundary_cache: FxHashMap<PathBuf, bool>,
    source_file_kinds: &'a SourceFileKindRegistry,
    resource_inputs: &'a mut ResourceInputRegistry,
    /// Text of the whole closure. A synthetic boundary has no source database while it is open.
    source_texts: SelectedSourceTextMap,
    /// The canonical Moth entry, which can be a link to a file with another extension.
    moth_entry: Option<PathBuf>,
    supplied_entry: Option<PathBuf>,
    settled: FxHashMap<(PathBuf, PathBuf), PhysicalResolution>,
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
            boundary_cache: FxHashMap::default(),
            source_file_kinds,
            resource_inputs,
            source_texts: SelectedSourceTextMap::default(),
            moth_entry: None,
            supplied_entry: None,
            settled: FxHashMap::default(),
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

    pub(crate) fn into_source_texts(self) -> SelectedSourceTextMap {
        self.source_texts
    }

    /// The native root established for physical references, if one has been needed.
    #[cfg(test)]
    pub(crate) fn physical_root(&self) -> Option<&Path> {
        self.physical_root.as_deref()
    }

    pub(crate) fn resolve(
        &mut self,
        source_path: &Path,
        path_syntax: &PathSyntaxTable,
        reference: &PreparedFileReference,
        string_table: &mut StringTable,
        path_fork: &mut PathInternerFork,
    ) -> Result<SingleFileResolvedReference, InfrastructureFailure> {
        let authored_path = path_syntax
            .try_path_for_token(reference.path_syntax, reference.span)?
            .root;
        let outcome = match reference.class {
            PreparedFileReferenceClass::SiteRoot
            | PreparedFileReferenceClass::GeneratedLink
            | PreparedFileReferenceClass::Extensionless => {
                ResolvedFileReferenceOutcome::NoPhysicalTarget
            }
            PreparedFileReferenceClass::SourceKindNoFileValue => {
                ResolvedFileReferenceOutcome::IdentifiedSourceKind
            }
            PreparedFileReferenceClass::File(selection)
            | PreparedFileReferenceClass::Files(selection) => resolve_selection(
                self,
                AuthoredFile {
                    selection,
                    path: authored_path,
                    span: reference.span,
                },
                string_table,
                path_fork,
            )?,
        };
        Ok(SingleFileResolvedReference {
            source_path: source_path.to_path_buf(),
            path_syntax: reference.path_syntax,
            class: reference.class,
            outcome,
        })
    }
}

impl FileScope for SingleFileReferenceResolver<'_> {
    type Content = ContentInput;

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
        if let Some(directory) = target.container(candidate)
            && Self::chain_escapes_module_boundary(
                &mut self.boundary_cache,
                directory,
                &self.root_directory,
            )?
        {
            return Err(authored.invalid(InvalidCompileTimePathReason::EscapesModuleBoundary));
        }

        // Resolve the physical root only after lexical checks, and retain it for this resolver.
        // Authored paths continue to use the lexical root; canonical paths use the physical one.
        let resolution = resolve_physical_target_cached(
            &mut self.settled,
            &self.root_directory,
            candidate,
            spelled,
            &[],
            || {
                if let Some(root) = &self.physical_root {
                    return Ok(root.clone());
                }
                // An empty lexical parent means the current directory, never an unrestricted
                // prefix for canonical physical paths.
                let root_to_canonicalize = if self.root_directory.as_os_str().is_empty() {
                    Path::new(".")
                } else {
                    &self.root_directory
                };
                let root = match fs::canonicalize(root_to_canonicalize) {
                    Ok(root) => root,
                    Err(error)
                        if matches!(
                            error.kind(),
                            ErrorKind::NotFound | ErrorKind::NotADirectory
                        ) =>
                    {
                        root_to_canonicalize.to_path_buf()
                    }
                    Err(error) => {
                        return Err(InfrastructureFailure::filesystem(
                            CompilerStage::ProjectBuildAssembly,
                            &self.root_directory,
                            format!("Failed to resolve file-value root: {error}"),
                        ));
                    }
                };
                self.physical_root = Some(root.clone());
                Ok(root)
            },
        )?;
        let physical_root = self
            .physical_root
            .as_deref()
            .unwrap_or(&self.root_directory);
        let canonical = match (resolution, target) {
            (PhysicalResolution::File(canonical), PathTarget::File)
            | (PhysicalResolution::Directory(canonical), PathTarget::Directory) => canonical,
            (PhysicalResolution::File(_), PathTarget::Directory) => {
                return Err(authored.invalid(InvalidCompileTimePathReason::TargetNotDirectory));
            }
            (PhysicalResolution::Directory(_), PathTarget::File) => {
                return Err(authored.invalid(InvalidCompileTimePathReason::TargetIsDirectory));
            }
            (
                PhysicalResolution::Missing {
                    watch_path,
                    canonical_ancestor,
                    missing_directory_prefix,
                },
                _,
            ) => {
                if let Some(ancestor) = canonical_ancestor.as_deref()
                    && Self::chain_escapes_module_boundary(
                        &mut self.boundary_cache,
                        ancestor,
                        physical_root,
                    )?
                {
                    return Err(
                        authored.invalid(InvalidCompileTimePathReason::EscapesModuleBoundary)
                    );
                }
                let is_hidden = target.container(&watch_path).is_some_and(|directory| {
                    path_has_hidden_component_below(directory, &self.root_directory)
                }) || canonical_ancestor.as_deref().is_some_and(|ancestor| {
                    path_has_hidden_component_below(ancestor, physical_root)
                }) || missing_directory_prefix.as_deref().is_some_and(|prefix| {
                    path_has_hidden_component_below(prefix, physical_root)
                        || path_has_hidden_component_below(prefix, &self.root_directory)
                });
                if is_hidden {
                    return Err(authored.invalid(InvalidCompileTimePathReason::HiddenPath));
                }
                self.resource_inputs.record_missing_target_watch(watch_path);
                return Err(authored.invalid(InvalidCompileTimePathReason::MissingTarget));
            }
            (PhysicalResolution::Invalid(reason), _) => {
                return Err(authored.invalid(invalid_reason(
                    reason,
                    &mut DiagnosticStringBuilder::new(string_table),
                )));
            }
        };

        let owner = target.container(&canonical).unwrap_or(physical_root);
        if path_has_hidden_component_below(owner, physical_root) {
            return Err(authored.invalid(InvalidCompileTimePathReason::HiddenPath));
        }
        if Self::chain_escapes_module_boundary(&mut self.boundary_cache, owner, physical_root)? {
            return Err(authored.invalid(InvalidCompileTimePathReason::EscapesModuleBoundary));
        }
        Ok(canonical)
    }

    fn canonical_kind(&self, canonical: &Path) -> Option<SourceFileKind> {
        if self.moth_entry.as_deref() == Some(canonical) {
            Some(SourceFileKind::Moth)
        } else {
            physical_source_kind(canonical)
        }
    }

    fn load(
        &mut self,
        authored: &AuthoredFile,
        owner_relative_path: PortableResourcePath,
        canonical: &Path,
        kind: Option<SourceFileKind>,
    ) -> Result<ResolvedFileMember<ContentInput>, SelectionError> {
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
            authored,
            kind.map(|kind| ContentInput {
                path: text_key.to_path_buf(),
                kind,
            }),
            SelectedTarget {
                owner_relative_path,
                canonical,
                text_key,
                membership: PackageSetMembership::Ordinary,
                retained_text: None,
                text_is_settled: false,
            },
            self.resource_inputs,
            &mut self.source_texts,
        )
    }
}

impl SingleFileReferenceResolver<'_> {
    /// Walk the directory chain from `path` up to (and excluding) the synthetic module root and
    /// report whether any directory on that chain is the root of another normal or support module.
    /// Each probe is one `read_dir` cached per directory, so repeated occurrences never re-read.
    fn chain_escapes_module_boundary(
        boundary_cache: &mut FxHashMap<PathBuf, bool>,
        path: &Path,
        root: &Path,
    ) -> Result<bool, InfrastructureFailure> {
        for directory in path.ancestors() {
            if directory == root {
                break;
            }
            if !directory.starts_with(root) {
                break;
            }
            if Self::directory_is_module_root_boundary(boundary_cache, directory)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Report whether `directory` directly holds a module root file, caching the `read_dir`
    /// verdict. Missing and non-directory paths are not boundaries; other read failures are
    /// infrastructure errors.
    fn directory_is_module_root_boundary(
        boundary_cache: &mut FxHashMap<PathBuf, bool>,
        directory: &Path,
    ) -> Result<bool, InfrastructureFailure> {
        if let Some(is_boundary) = boundary_cache.get(directory) {
            return Ok(*is_boundary);
        }
        let is_boundary = match fs::read_dir(directory) {
            Ok(entries) => {
                let mut is_boundary = false;
                for entry in entries {
                    let entry = entry.map_err(|error| {
                        InfrastructureFailure::filesystem(crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly, directory, format!("Failed to read module boundary directory entry: {error}"))
                    })?;
                    let entry_path = entry.path();
                    if entry_path.is_file()
                        && entry_path
                            .file_name()
                            .and_then(|name| name.to_str())
                            .is_some_and(file_name_is_module_root_file)
                    {
                        is_boundary = true;
                        break;
                    }
                }
                is_boundary
            }
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
            {
                false
            }
            Err(error) => {
                return Err(InfrastructureFailure::filesystem(crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly, directory, format!("Failed to inspect module boundary directory: {error}")));
            }
        };
        boundary_cache.insert(directory.to_path_buf(), is_boundary);
        Ok(is_boundary)
    }
}
