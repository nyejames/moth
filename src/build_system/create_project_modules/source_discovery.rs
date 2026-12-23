//! Stage 0 source traversal, owned-input preparation and shared structural-provider resolution.
//!
//! Both discovery lanes assemble `PreparedSourceInput` values for the compiler. Package sources
//! stay in their own Stage 0 boundaries.
//!
//! - `discovery_traversal` walks the synthetic single-file source closure. Indexed discovery
//!   also calls its structural provider entry point.
//! - `discovery_finalization` registers the completed synthetic closure and publishes its source
//!   owner. `discovery_identity_rebind` rebases retained facts to the final source identities,
//!   and `discovery_missing_source_load` reads content sources absent from the traversal cache.
//! - `discovery_owned_source` prepares indexed sources in project and package boundaries.
//! - `discovery_provider_imports` resolves provider-backed imports in both lanes, and
//!   `provider_sources` stages or registers the provider-owned source for each lane.
//!
//! [`SourceDiscoveryError`] owns the discovery failure handoff.

use crate::builder_surface::external_import_providers::cache::ExternalImportCacheKey;
use crate::builder_surface::external_import_providers::cache::ExternalImportProviderCache;
use crate::builder_surface::external_import_providers::provider::{
    ExternalImportProvider, ExternalImportProviderContext, ExternalImportRequest,
};
use crate::builder_surface::external_import_providers::registry::ExternalImportProviderRegistry;
use crate::builder_surface::external_import_providers::resolution_table::ExternalImportResolutionTable;
use crate::builder_surface::{SourceFileKind, SourceFileKindRegistry};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::{InvalidDependencyClauseReason, PreparedFailure};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::headers::dependency_clause_syntax::RetainedDependencyPath;
use crate::compiler_frontend::headers::dependency_target::{
    CheckedExternalProviderTarget, DependencyTargetKind,
};
use crate::compiler_frontend::headers::parse_file_headers::{
    FileFrontendPrepareFailure, SourcePreparationDelta,
};
use crate::compiler_frontend::instrumentation::{FrontendCounter, add_frontend_counter};
use crate::compiler_frontend::paths::file_references::PreparedFileReferenceClass;
use crate::compiler_frontend::paths::path_resolution::ProjectPathResolver;
use crate::compiler_frontend::paths::path_resolution::ResolvedDependencyFile;
use crate::compiler_frontend::paths::resource_identity::PortableResourcePath;
use crate::compiler_frontend::project_globals::{
    is_project_globals_dependency, is_project_globals_namespace,
};
use crate::compiler_frontend::semantic_identity::{ModuleRootRole, PublicExportRoute};
use crate::compiler_frontend::source::{
    ExtendedSpanBuilder, SourceDatabase, SourceDatabaseBuilder, SourceId, SourceKind,
    SourceRegistrationIndex, SourceSpanBuilders,
};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::lexer::{TokenizeFailure, tokenize};
use crate::compiler_frontend::tokenizer::tokens::TokenizerEntryMode;
use crate::counter_observation;

use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::collections::{BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use super::file_reference_resolution::{
    SingleFileReferenceOutcome, SingleFileReferenceResolver, SingleFileResolvedReference,
};
use super::module_identity::ModuleId;
use super::module_namespace::DirectoryDependencyResolution;
use super::module_namespace::{ModuleNamespaceSet, ResolvedDependency};
use super::prepared_source::{PreparedSourceInput, PreparedSourceKind};
use super::resource_inputs::ResourceInputRegistry;
use super::source_discovery_error::SourceDiscoveryError;
use super::source_loading::{SelectedSourceTextMap, read_source_code};
use super::source_preparation::{
    PreparedDiscoverySource, prepare_discovery_source, prepare_discovery_template_source,
};
use super::source_tree_index::{SourceClassification, SourceRecordIndex, SourceTreeIndex};
#[path = "discovery_finalization.rs"]
mod discovery_finalization;
#[path = "discovery_identity_rebind.rs"]
mod discovery_identity_rebind;
#[path = "discovery_missing_source_load.rs"]
mod discovery_missing_source_load;
#[path = "discovery_owned_source.rs"]
mod discovery_owned_source;
#[path = "discovery_provider_imports.rs"]
mod discovery_provider_imports;
#[path = "discovery_traversal.rs"]
mod discovery_traversal;
#[path = "provider_sources.rs"]
mod provider_sources;

pub(super) use discovery_owned_source::prepare_owned_source_input;
pub(super) use discovery_traversal::resolve_structural_provider_reference;
pub(super) use discovery_traversal::{ReachableTraversalOutcome, discover_reachable_source_files};
#[cfg(test)]
pub(super) use provider_sources::PROVIDER_SOURCE_ID_BASE;
pub(crate) use provider_sources::{BoundaryProviderSources, ProviderOwnedSourceStaging};

/// Minimum batch of uncached content sources loaded with Rayon in synthetic single-file discovery.
pub(super) const STAGE0_PARALLEL_SOURCE_LOAD_MIN_FILES: usize = 8;

/// Mutable external-import state shared across Stage 0 reachable-file discovery.
///
/// WHAT: groups provider metadata, the external package registry, and build-scoped provider
/// cache/table state.
/// WHY: Stage 0 needs to mutate provider results while walking dependencies, but callers should not
/// thread four closely related provider arguments through every discovery function.
pub(crate) struct ExternalImportDiscoveryState<'a> {
    pub(super) external_packages: &'a mut ExternalPackageRegistry,
    pub(super) providers: &'a ExternalImportProviderRegistry,
    pub(super) cache: &'a mut ExternalImportProviderCache,
    pub(super) resolution_table: &'a mut ExternalImportResolutionTable,
}

/// Stage 0 disposition for one retained header-owned provider reference.
pub(super) enum StructuralProviderAction {
    ResolveSource,
    Handled,
}

/// A reachable source file plus the source kind selected by dependency resolution.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct ReachableSourceFile {
    pub(super) path: PathBuf,
    pub(super) kind: SourceFileKind,
}

/// Private source ownership retained across every discovery exit.
struct ReachableSourceInventory {
    root_insert_keys: Vec<StringId>,
    reachable: BTreeSet<ReachableSourceFile>,
    queue: VecDeque<ReachableSourceFile>,
    local_source_cache: FxHashMap<PathBuf, PreparedDiscoverySource>,
    traversal_source_files: SourceDatabase,
    resolved_file_references: Vec<SingleFileResolvedReference>,
    source_package_dependencies: Vec<ResolvedSourcePackageDependency>,
}

struct DiscoveryWalkContext<'a> {
    canonical_entry_path: &'a Path,
    project_path_resolver: &'a ProjectPathResolver,
    style_directives: &'a StyleDirectiveRegistry,
    source_file_kinds: &'a SourceFileKindRegistry,
}

enum DiscoveryWalkOutcome {
    Complete,
    PreparationFailed,
}

struct TraversalFailure {
    error: SourceDiscoveryError,
}

/// Collected reachable inputs for one entry plus the live final source owner.
///
/// WHAT: discovery owns the provisional traversal table, builds the final canonically ordered
///       table, moves every retained snapshot and original builder into its final owner and
///       returns only final-domain `SourceId` inputs.
/// WHY: no later stage should need to join a prepared input or retained source text by path.
pub(super) struct CollectedReachableInputs {
    pub(super) source_files: SourceDatabaseBuilder,
    pub(super) input_files: Vec<PreparedSourceInput>,
    pub(super) resolved_file_references: Vec<SingleFileResolvedReference>,
    pub(super) source_package_dependencies: Vec<ResolvedSourcePackageDependency>,
    /// Keys of the direct root inserts, which may demand a package no clause names.
    pub(super) root_insert_keys: Vec<StringId>,
}
/// Stage 0 boundary error for the single-file tail: the failure plus the finished source
/// database when finalization had already produced one. See `FinalizedDiscoveryFailure`.
#[derive(Debug)]
pub(super) struct CollectReachableInputsError {
    failure: PreparedFailure,
    source_database: Option<Box<SourceDatabase>>,
}
impl CollectReachableInputsError {
    pub(super) fn into_parts(self) -> (PreparedFailure, Option<SourceDatabase>) {
        let Self {
            failure,
            source_database,
        } = self;
        (failure, source_database.map(|database| *database))
    }
}
/// One resolved dependency edge ready for direct insertion into the project module graph.
///
/// WHAT: records that an authored structural provider reference resolved through the
///       boundary-aware namespace from a consumer project module to a provider project module,
///       carrying both `ModuleId` values.
/// WHY: the namespace resolves to boundary-local `ModuleId`s directly, so the graph inserts a
///      provider-before-consumer edge without a path-to-ID mapping step.
#[derive(Clone, Debug)]
pub(crate) struct ResolvedDependencyEdge {
    pub(super) provider_module_id: ModuleId,
    pub(super) provider_surface: ModuleRootRole,
    pub(super) consumer_module_id: ModuleId,
    pub(super) dependency_shell_id: crate::compiler_frontend::symbols::identity::DependencyShellId,
    /// Exact public route beneath the provider facade, absent for its root surface.
    ///
    /// WHY: binding resolves the authored shell against one provider interface and must look up
    ///      the selected leaf under the route the consumer actually named. The route is a Stage 0
    ///      resolution fact, so it travels on the edge rather than being re-derived from a path
    ///      the consumer no longer holds.
    pub(super) route: Option<PublicExportRoute>,
}

/// One authored dependency from a module to a separately compiled source-package facade.
#[derive(Clone, Debug)]
pub(crate) struct ResolvedSourcePackageDependency {
    pub(super) consumer_module_id: ModuleId,
    pub(super) dependency_prefix: String,
    pub(super) dependency_shell_id: crate::compiler_frontend::symbols::identity::DependencyShellId,
    /// The exact public route on the package root facade; `ROOT` selects the package's own surface.
    ///
    /// WHY: the package interface exposes route bindings beside root bindings. Binding must look up
    ///      the selected leaf under the route the consumer named, and the route is a Stage 0
    ///      resolution fact that would otherwise be lost before interface binding.
    pub(super) route: PublicExportRoute,
}

/// Mutable traversal outputs shared by the source-dependency queue helpers.
struct ReachableQueue<'a> {
    reachable: &'a BTreeSet<ReachableSourceFile>,
    queue: &'a mut VecDeque<ReachableSourceFile>,
}
struct MissingSourceFile {
    input_index: usize,
    source_file: ReachableSourceFile,
}

struct LoadedMissingSourceFile {
    input_index: usize,
    source_code: String,
}

struct SourceReadFailure {
    input_index: usize,
    path: PathBuf,
    error: std::io::Error,
}

enum MissingSourceLoadResult {
    Loaded(LoadedMissingSourceFile),
    Failed(SourceReadFailure),
}

fn missing_source_load_input_index(result: &MissingSourceLoadResult) -> usize {
    match result {
        MissingSourceLoadResult::Loaded(loaded) => loaded.input_index,
        MissingSourceLoadResult::Failed(failure) => failure.input_index,
    }
}

// -------------------------
//  Public API
// -------------------------

/// Collect all reachable source files for a given entry point and load their content.
///
/// Failures travel as [`CollectReachableInputsError`]; the final boundary converts the inner
/// [`PreparedFailure`] once and attaches the finished source database when present.
#[allow(
    clippy::too_many_arguments,
    reason = "reachable-input collection keeps the entry path, resolver, directives, and mutable external-import/kind/resource/path/string state as separate borrows"
)]
pub(super) fn collect_reachable_input_files(
    entry_path: &Path,
    namespace_set: &ModuleNamespaceSet,
    project_path_resolver: &ProjectPathResolver,
    style_directives: &StyleDirectiveRegistry,
    external_imports: &mut ExternalImportDiscoveryState<'_>,
    source_file_kinds: &SourceFileKindRegistry,
    resource_inputs: &mut ResourceInputRegistry,
    path_fork: &mut PathInternerFork,
    string_table: &mut StringTable,
) -> Result<CollectedReachableInputs, CollectReachableInputsError> {
    let mut provider_sources = ProviderOwnedSourceStaging::new();
    let discovery = match discover_reachable_source_files(
        entry_path,
        namespace_set,
        project_path_resolver,
        style_directives,
        external_imports,
        &mut provider_sources,
        source_file_kinds,
        resource_inputs,
        path_fork,
        string_table,
    ) {
        Ok(discovery) => discovery,
        Err(SourceDiscoveryError::Finalized(boxed)) => {
            let (failure, source_database) = boxed.into_parts();
            return Err(CollectReachableInputsError {
                failure,
                source_database: Some(Box::new(source_database)),
            });
        }
        Err(other) => {
            let path_table = std::sync::Arc::new(path_fork.shared_table());
            return Err(CollectReachableInputsError {
                failure: other.into_failure(string_table, path_table),
                source_database: None,
            });
        }
    };

    let ReachableTraversalOutcome {
        source_files,
        input_files,
        resolved_file_references,
        source_package_dependencies,
        root_insert_keys,
    } = discovery;
    Ok(CollectedReachableInputs {
        source_files,
        input_files,
        resolved_file_references,
        source_package_dependencies,
        root_insert_keys,
    })
}

#[cfg(test)]
#[path = "tests/source_discovery_tests.rs"]
mod tests;
