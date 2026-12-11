//! Stage 0 physical resolution for graph-active file references.
//!
//! WHAT: resolves prepared, non-dependency file-reference rows from the consuming module root,
//! validates filesystem and module ownership, and publishes one compiler-facing outcome per
//! authored occurrence. Site-root and extensionless rows remain explicit no-target facts because
//! they have no Stage 0 physical target.
//! WHY: preparation owns shallow classification and AST owns value semantics. This build-system
//! owner is the only physical resolver for directory paths, so later stages receive settled
//! targets and cannot rediscover the filesystem. It never parses expressions or reads bytes.

use crate::build_system::package_libraries::ValidatedPackageLibrary;
use crate::builder_surface::{SourceFileKind, SourceFileKindRegistry};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::InvalidCompileTimePathReason;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::paths::file_references::{
    PreparedFileReference, PreparedFileReferenceClass, ResolvedFileReference,
    ResolvedFileReferenceFailure, ResolvedFileReferenceOutcome, ResolvedFileReferenceTarget,
    ResourceSourceId,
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

use super::module_identity::ModuleId;
use super::resource_inputs::ResourceInputRegistry;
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
    settled: FxHashMap<(PathBuf, PathBuf, PreparedFileReferenceClass), PhysicalResolution>,
}

#[derive(Clone, Debug)]
enum PhysicalResolution {
    Target(PathBuf),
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
    TargetIsDirectory,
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
        reason = "resolution keeps mutable resolver, consumer module identity, path syntax, the reference, source database, mutable string/discovered-source state and shared path fork as separate inputs"
    )]
    pub(crate) fn resolve(
        &mut self,
        consumer_module_id: ModuleId,
        path_syntax: &PathSyntaxTable,
        reference: &PreparedFileReference,
        source_files: &SourceDatabase,
        string_table: &mut StringTable,
        path_fork: &PathInternerFork,
        discovered_content_sources: &mut Vec<SourceRecordIndex>,
    ) -> Result<ResolvedFileReference, InfrastructureFailure> {
        let source_file = reference.source_file;
        let authored_path = path_syntax
            .try_path_for_token(reference.path_syntax, reference.span)?
            .root;

        // `.moth` values, including `@config.moth`, are never physical targets: AST owns their
        // `MothFileHasNoValue` rejection. A directory with the same name is ordinary topology;
        // only a canonical file alias to the exact name is rejected by physical resolution.
        match reference.class {
            PreparedFileReferenceClass::SiteRoot | PreparedFileReferenceClass::Extensionless => {
                return Ok(ResolvedFileReference {
                    source_file,
                    path_syntax: reference.path_syntax,
                    class: reference.class,
                    outcome: ResolvedFileReferenceOutcome::NoPhysicalTarget,
                });
            }
            PreparedFileReferenceClass::SourceKindNoFileValue => {
                return Ok(ResolvedFileReference {
                    source_file,
                    path_syntax: reference.path_syntax,
                    class: reference.class,
                    outcome: ResolvedFileReferenceOutcome::Target(
                        ResolvedFileReferenceTarget::IdentifiedSourceKind,
                    ),
                });
            }
            PreparedFileReferenceClass::ContentSource
            | PreparedFileReferenceClass::ResourceFile => {}
        }

        let root_directory = self
            .source_tree_index
            .module_identities()
            .record(consumer_module_id)
            .root_directory()
            .to_path_buf();
        let mut authored_components_scratch = Vec::new();
        let authored_components = path_fork
            .resolve_components(authored_path, &mut authored_components_scratch)
            .iter()
            .map(|component| string_table.resolve(*component).to_owned())
            .collect::<Vec<_>>();

        if let Some(failure) =
            invalid_components_failure(&authored_components, authored_path, reference.span)
        {
            return Ok(ResolvedFileReference {
                source_file,
                path_syntax: reference.path_syntax,
                class: reference.class,
                outcome: ResolvedFileReferenceOutcome::Diagnostic(failure),
            });
        }

        if let Some(reason) = authored_directory_exclusion(&authored_components) {
            return Ok(self.diagnostic_outcome(source_file, reference, authored_path, reason));
        }

        let package_libraries = self.source_tree_index.package_libraries();
        let enters_package_library = |path: &Path| {
            package_libraries
                .iter()
                .any(|library| library.contains_path(path))
        };

        let candidate = join_components(&root_directory, &authored_components);
        let lexical_failure = if enters_package_library(&candidate) {
            Some(InvalidCompileTimePathReason::PackageLibraryPath)
        } else if self.lexically_escapes_module_boundary(consumer_module_id, &candidate) {
            Some(InvalidCompileTimePathReason::EscapesModuleBoundary)
        } else {
            None
        };
        if let Some(reason) = lexical_failure {
            return Ok(self.diagnostic_outcome(source_file, reference, authored_path, reason));
        }
        let resolution = resolve_physical_target_cached(
            &mut self.settled,
            &root_directory,
            &candidate,
            &authored_components,
            reference.class,
            package_libraries,
            || Ok(self.source_tree_index.entry_root().to_path_buf()),
        )?;
        let canonical = match resolution {
            PhysicalResolution::Target(canonical) => canonical,
            PhysicalResolution::Missing {
                watch_path,
                canonical_ancestor,
                missing_directory_prefix,
            } => {
                let missing_boundary_failure = if enters_package_library(&watch_path)
                    || missing_directory_prefix
                        .as_deref()
                        .is_some_and(enters_package_library)
                    || canonical_ancestor
                        .as_deref()
                        .is_some_and(enters_package_library)
                {
                    Some(InvalidCompileTimePathReason::PackageLibraryPath)
                } else if canonical_ancestor.as_deref().is_some_and(|ancestor| {
                    self.directory_escapes_module_boundary(consumer_module_id, ancestor)
                }) {
                    Some(InvalidCompileTimePathReason::EscapesModuleBoundary)
                } else {
                    None
                };
                if let Some(reason) = missing_boundary_failure {
                    return Ok(self.diagnostic_outcome(
                        source_file,
                        reference,
                        authored_path,
                        reason,
                    ));
                }
                // A missing target behind a visible alias can still resolve under a hidden
                // subtree. Diagnose it before recording a watch so excluded content gains no
                // watcher edge.
                let hidden_missing_target =
                    watch_path.parent().is_some_and(|parent| {
                        path_has_hidden_component_below(parent, self.source_tree_index.entry_root())
                    }) || canonical_ancestor.as_deref().is_some_and(|ancestor| {
                        path_has_hidden_component_below(
                            ancestor,
                            self.source_tree_index.entry_root(),
                        )
                    }) || missing_directory_prefix.as_deref().is_some_and(|prefix| {
                        path_has_hidden_component_below(prefix, self.source_tree_index.entry_root())
                    });
                if hidden_missing_target {
                    return Ok(self.diagnostic_outcome(
                        source_file,
                        reference,
                        authored_path,
                        InvalidCompileTimePathReason::HiddenPath,
                    ));
                }
                self.resource_inputs.record_missing_target_watch(watch_path);
                return Ok(self.diagnostic_outcome(
                    source_file,
                    reference,
                    authored_path,
                    InvalidCompileTimePathReason::MissingTarget,
                ));
            }
            PhysicalResolution::Invalid(reason) => {
                return Ok(self.diagnostic_outcome(
                    source_file,
                    reference,
                    authored_path,
                    invalid_reason(reason, &mut DiagnosticStringBuilder::new(string_table)),
                ));
            }
        };

        // The bootstrap config source is build-only even when an authored alias resolves to its
        // canonical path under an ordinary-looking sibling name. Exclude that one source identity
        // before source admission; the SourceTreeIndex never contains it as an ordinary row.
        if self.source_tree_index.config_source_path(source_files) == Some(canonical.as_path()) {
            return Ok(self.diagnostic_outcome(
                source_file,
                reference,
                authored_path,
                invalid_reason(
                    PhysicalInvalidReason::ReservedConfigFile,
                    &mut DiagnosticStringBuilder::new(string_table),
                ),
            ));
        }

        if enters_package_library(&canonical) {
            return Ok(self.diagnostic_outcome(
                source_file,
                reference,
                authored_path,
                InvalidCompileTimePathReason::PackageLibraryPath,
            ));
        }

        // Canonical directory ancestry catches a visible symlink alias whose physical target lies
        // inside an excluded `_` subtree. The terminal file name is not a directory component.
        if canonical.parent().is_some_and(|parent| {
            path_has_hidden_component_below(parent, self.source_tree_index.entry_root())
        }) {
            return Ok(self.diagnostic_outcome(
                source_file,
                reference,
                authored_path,
                InvalidCompileTimePathReason::HiddenPath,
            ));
        }

        let target_parent = canonical.parent().unwrap_or(&root_directory);
        if self
            .source_tree_index
            .is_registered_package_path(target_parent)
            || self
                .source_tree_index
                .module_identities()
                .nearest_module_for_directory(target_parent)
                != Some(consumer_module_id)
        {
            return Ok(self.diagnostic_outcome(
                source_file,
                reference,
                authored_path,
                InvalidCompileTimePathReason::EscapesModuleBoundary,
            ));
        }

        let outcome = match reference.class {
            PreparedFileReferenceClass::ContentSource => {
                let target_source_index = self
                    .source_tree_index
                    .source_index_for_canonical_path(&canonical)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly, format!(
                            "canonical content target {:?} is absent from SourceTreeIndex",
                            canonical
                        ))
                    })?;
                let target_record = self.source_tree_index.source(target_source_index);
                // The source index retains the canonical physical entry's classification when
                // visible spellings disagree, so a content-spelled alias cannot disguise a Moth
                // source. A Moth target has no `content` file value and must never be published
                // as a content target or enter the content worklist.
                if matches!(
                    target_record.classification(),
                    SourceClassification::CompilerSemantic(SourceFileKind::Moth)
                ) {
                    return Ok(ResolvedFileReference {
                        source_file,
                        path_syntax: reference.path_syntax,
                        class: reference.class,
                        outcome: ResolvedFileReferenceOutcome::Diagnostic(
                            ResolvedFileReferenceFailure::MothTargetHasNoValue {
                                span: reference.span,
                            },
                        ),
                    });
                }
                // A provider-owned physical entry is recognised source kind beside compiler
                // semantic content. It supplies imports and runtime assets, so a content-spelled
                // alias must report that typed rejection here instead of reaching the index
                // invariant for a non-compiler-semantic target.
                if matches!(
                    target_record.classification(),
                    SourceClassification::ProviderOwned(_)
                ) {
                    return Ok(self.diagnostic_outcome(
                        source_file,
                        reference,
                        authored_path,
                        InvalidCompileTimePathReason::ProviderOwnedContentTarget,
                    ));
                }
                if !target_record.supported() {
                    let extension = canonical
                        .extension()
                        .and_then(|extension| extension.to_str())
                        .unwrap_or_default();
                    let mut diagnostic_strings = DiagnosticStringBuilder::new(string_table);
                    return Ok(ResolvedFileReference {
                        source_file,
                        path_syntax: reference.path_syntax,
                        class: reference.class,
                        outcome: ResolvedFileReferenceOutcome::Diagnostic(
                            ResolvedFileReferenceFailure::UnsupportedSourceFileKind {
                                path: authored_path,
                                extension: diagnostic_strings.intern(extension),
                                span: reference.span,
                            },
                        ),
                    });
                }
                let target_source_index = self.indexed_source(consumer_module_id, &canonical)?;
                discovered_content_sources.push(target_source_index);
                // `indexed_source` already proved this canonical path is compiler semantic, so
                // only the identity is still missing here.
                let target_file_id = source_files
                    .get_by_canonical_path(&canonical)
                    .map(|identity| identity.id)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly, "indexed content target is absent from the module SourceDatabase")
                    })?;
                ResolvedFileReferenceOutcome::Target(ResolvedFileReferenceTarget::ContentSource {
                    source: target_file_id,
                })
            }
            PreparedFileReferenceClass::ResourceFile => {
                let relative_path = candidate.strip_prefix(&root_directory).map_err(|_| {
                    InfrastructureFailure::internal(crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly, "resource candidate escaped its consumer module root after component validation")
                })?;
                let owner_relative_path =
                    PortableResourcePath::from_relative_logical_path(relative_path)?;
                // Module resources inherit their boundary's registration provenance: a file
                // authored in a compiler-shipped package belongs to the installed set, while a
                // project or custom package resource stays ordinary.
                let resource_source = self.resource_inputs.register_source_with_membership(
                    canonical.clone(),
                    self.source_tree_index.package_set_membership(),
                );
                ResolvedFileReferenceOutcome::Target(ResolvedFileReferenceTarget::ResourceSource {
                    source: resource_source,
                    owner_relative_path,
                })
            }
            PreparedFileReferenceClass::SiteRoot
            | PreparedFileReferenceClass::Extensionless
            | PreparedFileReferenceClass::SourceKindNoFileValue => {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "non-physical file-reference class reached physical resolution"
                )
            }
        };

        Ok(ResolvedFileReference {
            source_file,
            path_syntax: reference.path_syntax,
            class: reference.class,
            outcome,
        })
    }

    fn lexically_escapes_module_boundary(
        &self,
        consumer_module_id: ModuleId,
        candidate: &Path,
    ) -> bool {
        let Some(parent) = candidate.parent() else {
            return false;
        };
        self.directory_escapes_module_boundary(consumer_module_id, parent)
    }

    fn directory_escapes_module_boundary(
        &self,
        consumer_module_id: ModuleId,
        directory: &Path,
    ) -> bool {
        self.source_tree_index.is_registered_package_path(directory)
            || self
                .source_tree_index
                .module_identities()
                .nearest_module_for_directory(directory)
                .is_some_and(|module_id| module_id != consumer_module_id)
    }
    fn indexed_source(
        &self,
        consumer_module_id: ModuleId,
        canonical: &Path,
    ) -> Result<SourceRecordIndex, InfrastructureFailure> {
        let source_index = self
            .source_tree_index
            .source_index_for_canonical_path(canonical)
            .ok_or_else(|| {
                InfrastructureFailure::internal(crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly, format!(
                    "canonical source target {:?} is absent from SourceTreeIndex",
                    canonical
                ))
            })?;
        let record = self.source_tree_index.source(source_index);
        if record.ownership() != SourceOwnership::Owned(consumer_module_id) {
            return Err(InfrastructureFailure::internal(
                crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly,
                format!(
                    "canonical source target {:?} disagrees with indexed ownership facts",
                    canonical
                ),
            ));
        }
        if !record.supported() {
            return Err(InfrastructureFailure::internal(
                crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly,
                format!(
                    "unsupported source target {:?} must be diagnosed before indexed_source",
                    canonical
                ),
            ));
        }

        // Kind is not compared here: this tree record is the same one whose classification the
        // source database registered, so a comparison would check that value against itself.
        let SourceClassification::CompilerSemantic(_) = record.classification() else {
            return Err(InfrastructureFailure::internal(
                crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly,
                format!(
                    "canonical source target {:?} is not compiler semantic",
                    canonical
                ),
            ));
        };

        Ok(source_index)
    }

    fn diagnostic_outcome(
        &self,
        source_file: SourceId,
        reference: &PreparedFileReference,
        authored_path: PathId,
        reason: InvalidCompileTimePathReason,
    ) -> ResolvedFileReference {
        ResolvedFileReference {
            source_file,
            path_syntax: reference.path_syntax,
            class: reference.class,
            outcome: ResolvedFileReferenceOutcome::Diagnostic(
                ResolvedFileReferenceFailure::InvalidCompileTimePath {
                    path: authored_path,
                    reason,
                    span: reference.span,
                },
            ),
        }
    }
}

fn resolve_physical_target_cached(
    settled: &mut FxHashMap<(PathBuf, PathBuf, PreparedFileReferenceClass), PhysicalResolution>,
    root_directory: &Path,
    candidate: &Path,
    authored_components: &[String],
    class: PreparedFileReferenceClass,
    package_libraries: &[ValidatedPackageLibrary],
    containment_root: impl FnOnce() -> Result<PathBuf, InfrastructureFailure>,
) -> Result<PhysicalResolution, InfrastructureFailure> {
    let key = (root_directory.to_path_buf(), candidate.to_path_buf(), class);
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
                    PhysicalResolution::Invalid(PhysicalInvalidReason::TargetIsDirectory)
                } else if !metadata.is_file() {
                    PhysicalResolution::Invalid(PhysicalInvalidReason::TargetNotRegular)
                } else if path_names_reserved_config_file(&canonical) {
                    // An authored extension can alias the build-only config file through a
                    // symlink. The canonical name decides the reservation, so neither source
                    // nor resource dispatch may observe the target.
                    PhysicalResolution::Invalid(PhysicalInvalidReason::ReservedConfigFile)
                } else {
                    PhysicalResolution::Target(canonical)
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
        PhysicalInvalidReason::TargetIsDirectory => InvalidCompileTimePathReason::TargetIsDirectory,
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

/// One retained invalid-path failure for a synthesized single-file reference.
fn invalid_path_outcome(
    authored_path: PathId,
    reason: InvalidCompileTimePathReason,
    reference: &PreparedFileReference,
) -> SingleFileReferenceOutcome {
    SingleFileReferenceOutcome::Diagnostic(ResolvedFileReferenceFailure::InvalidCompileTimePath {
        path: authored_path,
        reason,
        span: reference.span,
    })
}

/// A Stage 0 outcome retained while synthetic single-file discovery is still assembling its
/// source closure. The final `SourceId` values are assigned only after that closure is complete.
#[derive(Clone, Debug)]
pub(crate) struct SingleFileResolvedReference {
    pub(crate) source_path: PathBuf,
    pub(crate) path_syntax: PathSyntaxId,
    pub(crate) class: PreparedFileReferenceClass,
    pub(crate) outcome: SingleFileReferenceOutcome,
}

#[derive(Clone, Debug)]
pub(crate) enum SingleFileReferenceOutcome {
    NoPhysicalTarget,
    Source {
        canonical: PathBuf,
    },
    IdentifiedSourceKind,
    Resource {
        source: ResourceSourceId,
        owner_relative_path: PortableResourcePath,
    },
    Diagnostic(ResolvedFileReferenceFailure),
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
    settled: FxHashMap<(PathBuf, PathBuf, PreparedFileReferenceClass), PhysicalResolution>,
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
            settled: FxHashMap::default(),
        }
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
        path_fork: &PathInternerFork,
    ) -> Result<SingleFileResolvedReference, InfrastructureFailure> {
        let authored_path = path_syntax
            .try_path_for_token(reference.path_syntax, reference.span)?
            .root;
        let result = SingleFileResolvedReference {
            source_path: source_path.to_path_buf(),
            path_syntax: reference.path_syntax,
            class: reference.class,
            outcome: SingleFileReferenceOutcome::NoPhysicalTarget,
        };

        // The build-only config spelling is `SourceKindNoFileValue` like any other `.moth` value;
        // AST owns that rejection (`MothFileHasNoValue`). A directory with the same name follows
        // ordinary topology; only a canonical file alias to the exact name is rejected by physical
        // resolution.
        match reference.class {
            PreparedFileReferenceClass::SiteRoot | PreparedFileReferenceClass::Extensionless => {
                return Ok(result);
            }
            PreparedFileReferenceClass::SourceKindNoFileValue => {
                return Ok(SingleFileResolvedReference {
                    outcome: SingleFileReferenceOutcome::IdentifiedSourceKind,
                    ..result
                });
            }
            PreparedFileReferenceClass::ContentSource
            | PreparedFileReferenceClass::ResourceFile => {}
        }

        let mut authored_components_scratch = Vec::new();
        let authored_components = path_fork
            .resolve_components(authored_path, &mut authored_components_scratch)
            .iter()
            .map(|component| string_table.resolve(*component).to_owned())
            .collect::<Vec<_>>();
        if let Some(failure) =
            invalid_components_failure(&authored_components, authored_path, reference.span)
        {
            return Ok(SingleFileResolvedReference {
                outcome: SingleFileReferenceOutcome::Diagnostic(failure),
                ..result
            });
        }

        if let Some(reason) = authored_directory_exclusion(&authored_components) {
            return Ok(SingleFileResolvedReference {
                outcome: invalid_path_outcome(authored_path, reason, reference),
                ..result
            });
        }

        let candidate = join_components(&self.root_directory, &authored_components);
        let lexically_escapes = match candidate.parent() {
            Some(parent) => Self::chain_escapes_module_boundary(
                &mut self.boundary_cache,
                parent,
                &self.root_directory,
            )?,
            None => false,
        };
        if lexically_escapes {
            return Ok(SingleFileResolvedReference {
                outcome: invalid_path_outcome(
                    authored_path,
                    InvalidCompileTimePathReason::EscapesModuleBoundary,
                    reference,
                ),
                ..result
            });
        }

        // Resolve the physical root only after lexical checks, and retain it for this resolver.
        // Authored paths continue to use the lexical root; canonical paths use the physical one.
        let resolution = resolve_physical_target_cached(
            &mut self.settled,
            &self.root_directory,
            &candidate,
            &authored_components,
            reference.class,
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
        let canonical = match resolution {
            PhysicalResolution::Target(canonical) => canonical,
            PhysicalResolution::Missing {
                watch_path,
                canonical_ancestor,
                missing_directory_prefix,
            } => {
                let escapes = match canonical_ancestor.as_deref() {
                    Some(ancestor) => Self::chain_escapes_module_boundary(
                        &mut self.boundary_cache,
                        ancestor,
                        physical_root,
                    )?,
                    None => false,
                };
                if escapes {
                    return Ok(SingleFileResolvedReference {
                        outcome: invalid_path_outcome(
                            authored_path,
                            InvalidCompileTimePathReason::EscapesModuleBoundary,
                            reference,
                        ),
                        ..result
                    });
                }
                let hidden_missing_target =
                    watch_path.parent().is_some_and(|parent| {
                        path_has_hidden_component_below(parent, &self.root_directory)
                    }) || canonical_ancestor.as_deref().is_some_and(|ancestor| {
                        path_has_hidden_component_below(ancestor, physical_root)
                    }) || missing_directory_prefix.as_deref().is_some_and(|prefix| {
                        path_has_hidden_component_below(prefix, physical_root)
                            || path_has_hidden_component_below(prefix, &self.root_directory)
                    });
                if hidden_missing_target {
                    return Ok(SingleFileResolvedReference {
                        outcome: invalid_path_outcome(
                            authored_path,
                            InvalidCompileTimePathReason::HiddenPath,
                            reference,
                        ),
                        ..result
                    });
                }
                self.resource_inputs.record_missing_target_watch(watch_path);
                return Ok(SingleFileResolvedReference {
                    outcome: invalid_path_outcome(
                        authored_path,
                        InvalidCompileTimePathReason::MissingTarget,
                        reference,
                    ),
                    ..result
                });
            }
            PhysicalResolution::Invalid(reason) => {
                return Ok(SingleFileResolvedReference {
                    outcome: invalid_path_outcome(
                        authored_path,
                        invalid_reason(reason, &mut DiagnosticStringBuilder::new(string_table)),
                        reference,
                    ),
                    ..result
                });
            }
        };

        if canonical
            .parent()
            .is_some_and(|parent| path_has_hidden_component_below(parent, physical_root))
        {
            return Ok(SingleFileResolvedReference {
                outcome: invalid_path_outcome(
                    authored_path,
                    InvalidCompileTimePathReason::HiddenPath,
                    reference,
                ),
                ..result
            });
        }

        if Self::chain_escapes_module_boundary(
            &mut self.boundary_cache,
            canonical.parent().unwrap_or(physical_root),
            physical_root,
        )? {
            return Ok(SingleFileResolvedReference {
                outcome: invalid_path_outcome(
                    authored_path,
                    InvalidCompileTimePathReason::EscapesModuleBoundary,
                    reference,
                ),
                ..result
            });
        }

        if matches!(reference.class, PreparedFileReferenceClass::ContentSource) {
            if physical_source_kind(&canonical) == Some(SourceFileKind::Moth) {
                return Ok(SingleFileResolvedReference {
                    outcome: SingleFileReferenceOutcome::Diagnostic(
                        ResolvedFileReferenceFailure::MothTargetHasNoValue {
                            span: reference.span,
                        },
                    ),
                    ..result
                });
            }
            let extension = canonical
                .extension()
                .and_then(|extension| extension.to_str())
                .unwrap_or_default();
            if self
                .source_file_kinds
                .kind_for_extension(extension)
                .is_none()
            {
                let mut diagnostic_strings = DiagnosticStringBuilder::new(string_table);
                return Ok(SingleFileResolvedReference {
                    outcome: SingleFileReferenceOutcome::Diagnostic(
                        ResolvedFileReferenceFailure::UnsupportedSourceFileKind {
                            path: authored_path,
                            extension: diagnostic_strings.intern(extension),
                            span: reference.span,
                        },
                    ),
                    ..result
                });
            }
            return Ok(SingleFileResolvedReference {
                outcome: SingleFileReferenceOutcome::Source { canonical },
                ..result
            });
        }

        let owner_relative_path = candidate.strip_prefix(&self.root_directory).map_err(|_| {
            InfrastructureFailure::internal(
                crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly,
                "single-file resource candidate escaped its module root after validation",
            )
        })?;
        let owner_relative_path =
            PortableResourcePath::from_relative_logical_path(owner_relative_path)?;
        let source = self.resource_inputs.register_source(canonical);
        Ok(SingleFileResolvedReference {
            outcome: SingleFileReferenceOutcome::Resource {
                source,
                owner_relative_path,
            },
            ..result
        })
    }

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
