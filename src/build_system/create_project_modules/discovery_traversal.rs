//! Reachable-source traversal for the synthetic single-file Stage 0 lane.
//!
//! `discover_reachable_source_files` walks the synthetic source closure with one queue. It
//! canonicalizes and prepares reachable sources and follows their retained references.
//! Indexed project and package discovery reuse the provider decision through
//! `resolve_structural_provider_reference` and resolve local dependencies through their indexes.
use super::super::file_reference_resolution::SyntheticBoundaries;
use super::super::project_structure_diagnostics::reserved_package_namespace_root_claim_diagnostic;
use super::discovery_finalization::finalize_reachable_files;
use super::discovery_provider_imports::{
    ProviderBackedImportRequest, resolve_provider_backed_import,
    resolve_provider_target_via_filesystem, unsupported_builder_package_error,
    unsupported_external_extension_error,
};
use super::*;
use crate::builder_surface::external_import_providers::provider_sources::ProviderSourceRegistrar;
use crate::builder_surface::external_import_providers::resolution_table::ExternalImportSourceOwner;
use crate::builder_surface::package_metadata::{
    PackageSetMembership, reserved_package_namespace_claim_root,
};
use crate::compiler_frontend::compiler_messages::DependencyClauseKind;
use crate::compiler_frontend::compiler_messages::SourceSpanCapacityResource;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    imports, project_config, token_lexical,
};
use crate::compiler_frontend::paths::path_normalization::{
    is_relative_dependency_path, join_and_normalize_path,
};
use crate::compiler_frontend::semantic_identity::{ModuleRootRole, PublicExportRoute};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::source_packages::root_file::dependency_path_references_config_file;
use crate::compiler_frontend::symbols::path_interner::{
    NonUtf8PathComponent, PathId, PathInternerFork,
};
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
/// Resolve provider-backed and binding-backed dependency classes before indexed source resolution.
///
/// Directory module scheduling calls this with provider references retained by header syntax.
#[allow(
    clippy::too_many_arguments,
    reason = "structural provider resolution keeps the retained path, clause kind, declaring file, resolver, and mutable path/external-import/resolution/string state as separate borrows"
)]
pub(crate) fn resolve_structural_provider_reference(
    provider: &RetainedDependencyPath,
    clause_kind: DependencyClauseKind,
    canonical_file: &Path,
    project_path_resolver: &ProjectPathResolver,
    path_fork: &mut PathInternerFork,
    provider_sources: &mut dyn ProviderSourceRegistrar,
    external_imports: &mut ExternalImportDiscoveryState<'_>,
    directory_dependency_resolution: DirectoryDependencyResolution<'_>,
    string_table: &mut StringTable,
) -> Result<StructuralProviderAction, SourceDiscoveryError> {
    match handle_provider_capable_dependency(
        ProviderCapableDependencyInput {
            dependency_path: provider.path,
            dependency_span: Some(provider.span),
            clause_kind,
            target: &provider.target,
            provider_target: provider.provider_target.as_ref(),
            canonical_file,
            project_path_resolver,
            path_fork,
            scope: DependencyScope::Directory(directory_dependency_resolution),
            string_table,
        },
        provider_sources,
        external_imports,
    )? {
        DependencyPolicyAction::QueueLocal => Ok(StructuralProviderAction::ResolveSource),
        DependencyPolicyAction::Skip => Ok(StructuralProviderAction::Handled),
    }
}
// -------------------------
//  Reachable Discovery
// -------------------------

/// Provider decision for a retained dependency path.
enum DependencyPolicyAction {
    /// The provider decision handles the dependency without local source resolution.
    Skip,
    /// The caller continues with local source resolution.
    QueueLocal,
}

/// Synthetic discovery can encounter a config link in a later source. Keep the
/// original imports until all probes have settled, without re-resolving paths.
struct SyntheticImports<'a, 'b> {
    external_imports: &'a mut ExternalImportDiscoveryState<'b>,
    helpers: Vec<(PathBuf, PathId, SourceSpan)>,
    providers: Vec<PendingProvider>,
}

struct PendingProvider {
    consumer: PathBuf,
    target: PathBuf,
    import_path: PathId,
    span: Option<SourceSpan>,
    prefix_path: PathId,
    raw_prefix: String,
    provider: std::sync::Arc<dyn ExternalImportProvider>,
    /// Retain diagnostics in authored order until this provider has had the
    /// opportunity to supply a virtual package. No later provider can satisfy them.
    pending_bindings: Vec<(Option<PathId>, DiagnosticDraft)>,
}

enum DependencyScope<'a, 'resources> {
    Directory(DirectoryDependencyResolution<'a>),
    Synthetic(
        &'a mut SingleFileReferenceResolver<'resources>,
        &'a mut Vec<PendingProvider>,
    ),
}

struct ProviderCapableDependencyInput<'a, 'resources> {
    dependency_path: PathId,
    dependency_span: Option<SourceSpan>,
    clause_kind: DependencyClauseKind,
    target: &'a DependencyTargetKind,
    provider_target: Option<&'a CheckedExternalProviderTarget>,
    canonical_file: &'a Path,
    project_path_resolver: &'a ProjectPathResolver,
    path_fork: &'a mut PathInternerFork,
    scope: DependencyScope<'a, 'resources>,
    string_table: &'a mut StringTable,
}

/// Register, read and prepare one reached source into the traversal cache.
///
/// Registration precedes the read so a failed read can name the source's logical path.
#[allow(
    clippy::too_many_arguments,
    reason = "scanning keeps the source, directives, resolver, entry path, and mutable database/text/path/cache/string state as separate borrows"
)]
fn scan_and_cache_local_source(
    source_file: &ReachableSourceFile,
    style_directives: &StyleDirectiveRegistry,
    project_path_resolver: &ProjectPathResolver,
    entry_file_path: &Path,
    source_files: &mut SourceDatabase,
    source_texts: &mut SelectedSourceTextMap,
    path_fork: &mut PathInternerFork,
    local_source_cache: &mut FxHashMap<PathBuf, SourcePreparationDelta>,
    string_table: &mut StringTable,
) -> Result<(), SourceDiscoveryError> {
    let canonical_file = &source_file.path;
    if local_source_cache.contains_key(canonical_file) {
        return Ok(());
    }

    let source_id = source_files.insert(
        canonical_file.to_path_buf(),
        SourceKind::Compiler(source_file.kind),
        entry_file_path,
        Some(project_path_resolver),
        string_table,
    )?;
    let source = read_registered_source(
        canonical_file,
        source_id,
        source_files,
        source_texts,
        path_fork,
    )?;
    add_frontend_counter(FrontendCounter::Stage0SourceBytesLoaded, source.len());
    let prepared = prepare_discovery_source(
        source_id,
        source_file.kind,
        &source,
        style_directives,
        project_path_resolver,
        entry_file_path,
        source_files,
        path_fork,
        string_table,
    )?;
    local_source_cache.insert(canonical_file.to_path_buf(), prepared);
    Ok(())
}

/// BFS over the synthetic single-file compilation's dependency clauses.
///
/// WHAT: follows each Moth file's declared dependencies, resolves them to canonical typed source
///       files and finalizes the complete source closure before returning its prepared inputs.
/// WHY: directory projects use indexed header-owned discovery; this filesystem traversal exists
///      only for a file invoked directly as one synthetic module.
///
/// The traversal-local source database is consumed before this value is constructed. Every source
/// ID in the returned inputs and database therefore belongs to the final logical-order domain,
/// while the returned owner remains live for semantic span producers.
pub(crate) struct ReachableTraversalOutcome {
    pub(super) source_files: SourceDatabaseBuilder,
    pub(super) input_files: Vec<PreparedSourceInput>,
    pub(super) resolved_file_references: Vec<SingleFileResolvedReference>,
    pub(super) source_package_dependencies: Vec<ResolvedSourcePackageDependency>,
    pub(super) root_insert_keys: Vec<StringId>,
    pub(super) reached_module_directories: BTreeSet<PathBuf>,
}

#[allow(
    clippy::too_many_arguments,
    reason = "reachable traversal keeps entry paths, namespace, resolver, directives and source-kind registry, mutable dependency policy and resource registry and mutable string/path tables separate"
)]
fn traverse_reachable_source_files(
    entry_paths: &[PathBuf],
    namespace_set: &ModuleNamespaceSet,
    project_path_resolver: &ProjectPathResolver,
    style_directives: &StyleDirectiveRegistry,
    imports: &mut SyntheticImports<'_, '_>,
    provider_sources: &mut ProviderOwnedSourceStaging,
    source_file_kinds: &SourceFileKindRegistry,
    resource_inputs: &mut ResourceInputRegistry,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<ReachableTraversalOutcome, SourceDiscoveryError> {
    let canonical_entry_path = fs::canonicalize(&entry_paths[0]).map_err(|error| {
        InfrastructureFailure::filesystem(
            crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly,
            &entry_paths[0],
            format!("Failed to canonicalize entry file path: {error}"),
        )
    })?;
    let root_directory = canonical_entry_path.parent().ok_or_else(|| {
        InfrastructureFailure::internal(
            crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly,
            "canonical synthetic entry path has no containing module root",
        )
    })?;
    let mut file_reference_resolver = SingleFileReferenceResolver::new(
        root_directory.to_path_buf(),
        source_file_kinds,
        resource_inputs,
    );
    file_reference_resolver.protect_moth_entry(canonical_entry_path.clone());
    file_reference_resolver.retain_linked_targets(namespace_set.linked_targets.clone());
    let context = DiscoveryWalkContext {
        canonical_entry_path: &canonical_entry_path,
        project_path_resolver,
        style_directives,
    };
    let mut inventory = ReachableSourceInventory {
        reachable: BTreeSet::new(),
        queue: entry_paths
            .iter()
            .map(|path| ReachableSourceFile {
                path: path.clone(),
                kind: SourceFileKind::Moth,
            })
            .collect(),
        local_source_cache: FxHashMap::default(),
        traversal_source_files: SourceDatabase::empty(),
        resolved_file_references: Vec::new(),
        source_package_dependencies: Vec::new(),
        root_insert_keys: Vec::new(),
    };

    // The walk only borrows source ownership, so every terminal path reaches this barrier.
    let outcome = walk_reachable_sources(
        &mut inventory,
        namespace_set,
        &context,
        imports,
        provider_sources,
        &mut file_reference_resolver,
        path_fork,
        string_table,
    );
    let mut reached_module_directories = BTreeSet::new();
    let failure = match outcome {
        Ok(DiscoveryWalkOutcome::Complete) => {
            file_reference_resolver
                .validate_entry(&canonical_entry_path, string_table)
                .map_err(SourceDiscoveryError::Premerge)?;
            // An ordinary selection has no root index. Reuse the module cuts already probed
            // for its reached helpers, without importing the marker files themselves.
            if project_path_resolver.module_roots().next().is_none() {
                for source in &inventory.reachable {
                    if source.kind == SourceFileKind::Moth
                        && let Some(directory) = file_reference_resolver
                            .boundaries
                            .probed_module_directory(&source.path, root_directory)
                        && !reached_module_directories.contains(directory)
                    {
                        reached_module_directories.insert(directory.to_path_buf());
                    }
                }
            }
            None
        }
        Ok(DiscoveryWalkOutcome::PreparationFailed) => None,
        Err(error) => Some(TraversalFailure { error }),
    };
    let ReachableSourceInventory {
        mut reachable,
        queue,
        local_source_cache,
        traversal_source_files,
        mut resolved_file_references,
        mut source_package_dependencies,
        root_insert_keys,
        ..
    } = inventory;
    reachable.extend(queue);
    drop(traversal_source_files);
    let (source_files, input_files) = finalize_reachable_files(
        reachable.into_iter().collect(),
        local_source_cache,
        file_reference_resolver.into_source_texts(),
        &canonical_entry_path,
        project_path_resolver,
        string_table,
        path_fork,
        provider_sources,
        imports.external_imports.resolution_table,
        failure,
        &mut resolved_file_references,
        &mut source_package_dependencies,
    )?;
    Ok(ReachableTraversalOutcome {
        source_files,
        input_files,
        resolved_file_references,
        source_package_dependencies,
        root_insert_keys,
        reached_module_directories,
    })
}

#[allow(
    clippy::too_many_arguments,
    reason = "the walk keeps its shared context separate from each independently borrowed mutable owner: inventory, dependency policy, provider-source staging, reference resolver and path/string tables"
)]
fn walk_reachable_sources(
    inventory: &mut ReachableSourceInventory,
    namespace_set: &ModuleNamespaceSet,
    context: &DiscoveryWalkContext<'_>,
    imports: &mut SyntheticImports<'_, '_>,
    provider_sources: &mut ProviderOwnedSourceStaging,
    file_reference_resolver: &mut SingleFileReferenceResolver<'_>,
    path_fork: &mut PathInternerFork,
    string_table: &mut StringTable,
) -> Result<DiscoveryWalkOutcome, SourceDiscoveryError> {
    let ReachableSourceInventory {
        reachable,
        queue,
        local_source_cache,
        traversal_source_files,
        resolved_file_references,
        source_package_dependencies,
        root_insert_keys,
    } = inventory;
    let DiscoveryWalkContext {
        canonical_entry_path,
        project_path_resolver,
        style_directives,
    } = *context;
    #[cfg(all(feature = "timers", feature = "benchmark_counters"))]
    let mut dependency_clauses_scanned: usize = 0;
    while let Some(next_file) = queue.pop_front() {
        let canonical_file = fs::canonicalize(&next_file.path).map_err(|error| {
            InfrastructureFailure::filesystem(
                crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly,
                &next_file.path,
                format!("Failed to canonicalize module file path: {error}"),
            )
        })?;
        let reachable_file = ReachableSourceFile {
            path: canonical_file.clone(),
            kind: next_file.kind,
        };
        if !reachable.insert(reachable_file.clone()) {
            continue;
        }
        if next_file.kind != SourceFileKind::Moth {
            file_reference_resolver.admit_content(&canonical_file);
        }

        scan_and_cache_local_source(
            &reachable_file,
            style_directives,
            project_path_resolver,
            canonical_entry_path,
            traversal_source_files,
            file_reference_resolver.source_texts(),
            path_fork,
            local_source_cache,
            string_table,
        )?;

        let prepared = &local_source_cache
            .get(&canonical_file)
            .expect("scanned source remains owned by traversal")
            .result;
        let Ok(prepared) = prepared else {
            return Ok(DiscoveryWalkOutcome::PreparationFailed);
        };
        root_insert_keys.extend(
            prepared
                .top_level_const_fragments
                .iter()
                .filter_map(|fragment| Some(fragment.root_insert?.name)),
        );
        #[cfg(all(feature = "timers", feature = "benchmark_counters"))]
        {
            dependency_clauses_scanned += prepared.file_dependency_clauses.len();
        }

        // Resolve the source's retained file paths before provider dispatch: a sibling
        // path can expose a config link to a would-be provider source. Keep dependency
        // queue order unchanged.
        let selected = file_reference_resolver
            .select_source(
                prepared.path_syntax.table(),
                prepared.structural_file_references.references(),
                string_table,
                path_fork,
            )
            .map_err(SourceDiscoveryError::from)?;
        {
            // Clauses and expression-qualified occurrences share the same synthetic provider
            // closure: a per-file resolution cache keys on the retained path and clause kind so a
            // repeated provider cannot repeat provider invocation or filesystem work, while one
            // path used by different clause kinds keeps each policy outcome distinct.
            let mut reachable_queue = ReachableQueue { reachable, queue };
            let mut resolved_by_path = FxHashMap::default();
            let mut context = ReachableDependencyContext {
                imports,
                file_reference_resolver,
                provider_sources,
                namespace_set,
                canonical_file: &canonical_file,
                project_path_resolver,
            };
            for (dependency, clause_kind) in prepared.authored_dependencies() {
                let result = process_reachable_authored_dependency(
                    &mut context,
                    dependency,
                    clause_kind,
                    string_table,
                    path_fork,
                    &mut reachable_queue,
                    source_package_dependencies,
                    &mut resolved_by_path,
                )
                .map_err(|error| with_provider_dependency_error(error, Some(dependency.span)));
                match result {
                    Ok(()) => {}
                    Err(SourceDiscoveryError::Diagnostic(diagnostic))
                        if let Some(pending) = context.imports.providers.last_mut() =>
                    {
                        // A later diagnostic must not overtake a queued provider. Only
                        // provisional filesystem failures can be superseded by a package.
                        pending.pending_bindings.push((None, diagnostic));
                        resolved_by_path.insert(
                            (dependency.path, clause_kind),
                            SyntheticDependencyResolution::Skipped,
                        );
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        if let Some(claims) = file_reference_resolver.new_config_claims() {
            for (path, import, span) in &imports.helpers {
                if claims.configs.contains_key(path) {
                    return Err(
                        imports::cross_module_import_not_exported(*import, Some(*span)).into(),
                    );
                }
            }
            for pending in &imports.providers {
                if claims.configs.contains_key(&pending.target) {
                    return Err(imports::cross_module_import_not_exported(
                        pending.import_path,
                        pending.span,
                    )
                    .into());
                }
            }
        }
        for resolved in file_reference_resolver.load_source(&canonical_file, selected)? {
            for content in resolved.outcome.content() {
                let content_file = ReachableSourceFile {
                    path: content.path.clone(),
                    kind: content.kind,
                };
                if !reachable.contains(&content_file) {
                    queue.push_back(content_file);
                }
            }
            resolved_file_references.push(resolved);
        }
        let withdrawn = file_reference_resolver.close_selections(resolved_file_references);
        if !withdrawn.is_empty() {
            queue.retain(|file| {
                file.kind == SourceFileKind::Moth || !withdrawn.contains(&file.path)
            });
        }
    }

    // An external provider can read and register the source, so do not call it
    // until the complete synthetic closure permits that target.
    for pending in imports.providers.drain(..) {
        let request = ProviderBackedImportRequest {
            consumer_canonical_path: &pending.consumer,
            source_owner: ExternalImportSourceOwner::MainProject,
            import_path: pending.import_path,
            source_span: pending.span,
            prefix_path: pending.prefix_path,
            raw_prefix: &pending.raw_prefix,
            provider: &pending.provider,
            project_path_resolver,
            package_set_membership: PackageSetMembership::Ordinary,
            path_fork,
            provider_sources,
        };
        resolve_provider_backed_import(
            request,
            pending.target,
            imports.external_imports,
            string_table,
        )
        .map_err(|error| with_provider_dependency_error(error, pending.span))?;
        for (path, diagnostic) in pending.pending_bindings {
            if !path.is_some_and(|path| {
                imports
                    .external_imports
                    .external_packages
                    .is_virtual_package_dependency(path, path_fork, string_table)
            }) {
                return Err(SourceDiscoveryError::Diagnostic(diagnostic));
            }
            add_frontend_counter(FrontendCounter::ResolvedSourcePackageClauseCount, 1);
        }
        counter_observation!("stage0.reachable_discovery.provider_imports", 1.0);
        add_frontend_counter(FrontendCounter::ResolvedProviderClauseCount, 1);
    }

    // Record concise counters for the completed traversal. Counters are only
    // recorded when `benchmark_counters` is active, and reach stdout only when
    // `MOTH_COUNTERS=summary` requests it.
    counter_observation!(
        "stage0.reachable_discovery.reachable_files",
        reachable.len() as f64,
    );
    counter_observation!(
        "stage0.reachable_discovery.dependency_clauses_scanned",
        dependency_clauses_scanned as f64,
    );

    Ok(DiscoveryWalkOutcome::Complete)
}

/// BFS over dependency clauses starting from `entry_point`, preserving source kind.
///
/// WHAT: follows each Moth file's declared dependencies, resolves them to canonical typed source
/// files and returns the completed final source identity domain with prepared inputs.
/// WHY: source kind belongs to Stage 0 input discovery. Supported content assets can be loaded and
/// carried forward without being treated as Moth module roots.
#[allow(
    clippy::too_many_arguments,
    reason = "reachable traversal keeps the entry point, resolver, directives, and mutable external-import/kind/resource/path/string state as separate borrows"
)]
pub(crate) fn discover_reachable_source_files(
    entry_point: &Path,
    namespace_set: &ModuleNamespaceSet,
    project_path_resolver: &ProjectPathResolver,
    style_directives: &StyleDirectiveRegistry,
    external_imports: &mut ExternalImportDiscoveryState<'_>,
    provider_sources: &mut ProviderOwnedSourceStaging,
    source_file_kinds: &SourceFileKindRegistry,
    resource_inputs: &mut ResourceInputRegistry,
    path_fork: &mut PathInternerFork,
    string_table: &mut StringTable,
) -> Result<ReachableTraversalOutcome, SourceDiscoveryError> {
    let mut imports = SyntheticImports {
        external_imports,
        providers: Vec::new(),
        helpers: Vec::new(),
    };

    traverse_reachable_source_files(
        &[entry_point.to_path_buf()],
        namespace_set,
        project_path_resolver,
        style_directives,
        &mut imports,
        provider_sources,
        source_file_kinds,
        resource_inputs,
        string_table,
        path_fork,
    )
}

/// Cached provider, package or filesystem decision for a retained path and clause kind.
///
/// Reuse avoids provider invocation and filesystem resolution when another occurrence in the
/// same file needs that decision.
#[derive(Clone)]
enum SyntheticDependencyResolution {
    Skipped,
    Queued,
    PackageSurface {
        consumer_module_id: ModuleId,
        dependency_prefix: String,
        route: PublicExportRoute,
    },
    HandledPackage,
}

/// Borrowed services shared by every authored dependency of one reachable source.
struct ReachableDependencyContext<'a, 'state, 'external, 'resources> {
    file_reference_resolver: &'a mut SingleFileReferenceResolver<'resources>,
    imports: &'a mut SyntheticImports<'state, 'external>,
    provider_sources: &'a mut ProviderOwnedSourceStaging,
    namespace_set: &'a ModuleNamespaceSet,
    canonical_file: &'a Path,
    project_path_resolver: &'a ProjectPathResolver,
}

/// Resolve one authored synthetic dependency (clause or qualified occurrence) exactly once.
///
/// WHAT: runs the provider policy, the local binding-package collision check and filesystem source
///       resolution for one retained provider path, then applies the cached outcome to this
///       authored shell.
/// WHY: direct selections inside clauses and expression-qualified occurrences must reach the same
///       synthetic source/provider/package closure and the same error lane. Only the caller's
///       authored path span distinguishes their diagnostics.
#[allow(
    clippy::too_many_arguments,
    reason = "synthetic dependency resolution keeps the shared walk services, the authored provider path and kind, and the mutable tables/accumulators separate"
)]
fn process_reachable_authored_dependency(
    context: &mut ReachableDependencyContext<'_, '_, '_, '_>,
    provider: &RetainedDependencyPath,
    clause_kind: DependencyClauseKind,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    reachable_queue: &mut ReachableQueue<'_>,
    source_package_dependencies: &mut Vec<ResolvedSourcePackageDependency>,
    resolved_by_path: &mut FxHashMap<(PathId, DependencyClauseKind), SyntheticDependencyResolution>,
) -> Result<(), SourceDiscoveryError> {
    let resolution_key = (provider.path, clause_kind);
    let resolution = match resolved_by_path.get(&resolution_key) {
        Some(resolution) => resolution.clone(),
        None => {
            let action = handle_provider_capable_dependency(
                ProviderCapableDependencyInput {
                    dependency_path: provider.path,
                    dependency_span: Some(provider.span),
                    clause_kind,
                    target: &provider.target,
                    provider_target: provider.provider_target.as_ref(),
                    canonical_file: context.canonical_file,
                    project_path_resolver: context.project_path_resolver,
                    path_fork,
                    scope: DependencyScope::Synthetic(
                        context.file_reference_resolver,
                        &mut context.imports.providers,
                    ),
                    string_table,
                },
                context.provider_sources,
                context.imports.external_imports,
            )?;

            // Virtual binding packages also need local collision checks before their policy
            // skips filesystem discovery. Explicit-extension providers retain their own owner.
            let resolution = if matches!(provider.target, DependencyTargetKind::Source)
                && let Some(package) = context
                    .namespace_set
                    .resolve_single_file_package_dependency(
                        provider,
                        context.canonical_file,
                        context.project_path_resolver,
                        string_table,
                        path_fork,
                    )? {
                match package {
                    ResolvedDependency::SourcePackageSurface {
                        consumer_module_id,
                        dependency_prefix,
                        route,
                        ..
                    } => SyntheticDependencyResolution::PackageSurface {
                        consumer_module_id,
                        dependency_prefix,
                        route,
                    },
                    _ => SyntheticDependencyResolution::HandledPackage,
                }
            } else {
                match action {
                    DependencyPolicyAction::Skip => SyntheticDependencyResolution::Skipped,
                    DependencyPolicyAction::QueueLocal => {
                        let resolved = match resolve_via_filesystem(
                            provider,
                            &mut context.file_reference_resolver.boundaries,
                            context.canonical_file,
                            path_fork,
                            context.project_path_resolver,
                            string_table,
                        ) {
                            Ok(file) => file,
                            Err(SourceDiscoveryError::Diagnostic(diagnostic))
                                if let Some(pending) = context.imports.providers.last_mut() =>
                            {
                                pending.pending_bindings.push((
                                    Some(provider.path),
                                    with_provider_dependency_span(diagnostic, Some(provider.span)),
                                ));
                                resolved_by_path
                                    .insert(resolution_key, SyntheticDependencyResolution::Skipped);
                                return Ok(());
                            }
                            Err(error) => return Err(error),
                        };
                        if !reachable_queue.reachable.contains(&resolved) {
                            context.imports.helpers.push((
                                resolved.path.clone(),
                                provider.path,
                                provider.span,
                            ));
                            reachable_queue.queue.push_back(resolved);
                        }
                        SyntheticDependencyResolution::Queued
                    }
                }
            };
            resolved_by_path.insert(resolution_key, resolution.clone());
            resolution
        }
    };

    match resolution {
        SyntheticDependencyResolution::Skipped | SyntheticDependencyResolution::HandledPackage => {}
        SyntheticDependencyResolution::PackageSurface {
            consumer_module_id,
            dependency_prefix,
            route,
        } => {
            source_package_dependencies.push(ResolvedSourcePackageDependency {
                consumer_module_id,
                dependency_prefix,
                dependency_shell_id: provider.dependency_shell_id,
                route,
            });
            add_frontend_counter(FrontendCounter::ResolvedSourcePackageClauseCount, 1);
        }
        SyntheticDependencyResolution::Queued => {
            add_frontend_counter(FrontendCounter::ResolvedSourcePackageClauseCount, 1);
        }
    }

    Ok(())
}

/// The reserved package namespace root claimed by one authored source import, if any.
///
/// WHAT: reads the dependency path's first component and returns its authored spelling when it
/// names `core` or `builder`, ignoring ASCII case.
/// WHY: synthetic discovery resolves imports against the entry root's filesystem, so it must
/// apply the reserved-root rule that indexed namespaces already apply to their entries. Only
/// source imports reach this predicate; provider-owned asset paths stay outside the import
/// namespace and keep their own owner.
fn reserved_dependency_claim_root(
    dependency_path: PathId,
    path_fork: &PathInternerFork,
    string_table: &StringTable,
) -> Option<String> {
    let mut scratch = Vec::new();
    let first_component = *path_fork
        .resolve_components(dependency_path, &mut scratch)
        .first()?;
    reserved_package_namespace_claim_root(string_table.resolve(first_component)).map(str::to_owned)
}

/// Resolve an ordinary synthetic source dependency through its retained module roots and
/// the filesystem. A local claim under a reserved root is a provisional diagnostic,
/// never a queue candidate: a pending provider may still register that package.
fn resolve_via_filesystem(
    provider: &RetainedDependencyPath,
    boundaries: &mut SyntheticBoundaries,
    canonical_file: &Path,
    path_fork: &mut PathInternerFork,
    project_path_resolver: &ProjectPathResolver,
    string_table: &mut StringTable,
) -> Result<ReachableSourceFile, SourceDiscoveryError> {
    let reserved_claim = match provider.target {
        DependencyTargetKind::Source => {
            reserved_dependency_claim_root(provider.path, path_fork, string_table)
        }
        _ => None,
    };
    let relative = is_relative_dependency_path(provider.path, path_fork, string_table);
    let root = project_path_resolver.entry_root();
    let resolved = if relative {
        let authored = join_and_normalize_path(
            canonical_file.parent().unwrap_or(root),
            provider.path,
            path_fork,
            string_table,
        );
        if boundaries.is_raw_source(&authored, root)? {
            return Err(imports::cross_module_import_not_exported(
                provider.path,
                Some(provider.span),
            )
            .into());
        }
        project_path_resolver
            .resolve_dependency_to_source_file(
                provider.path,
                path_fork,
                canonical_file,
                string_table,
            )
            .map_err(SourceDiscoveryError::from)?
    } else {
        match resolve_module_root_bare_dependency(
            provider.path,
            reserved_claim.is_some(),
            boundaries,
            path_fork,
            canonical_file,
            project_path_resolver,
            string_table,
        )? {
            Some(resolved) => resolved,
            None => project_path_resolver
                .resolve_dependency_to_source_file(
                    provider.path,
                    path_fork,
                    canonical_file,
                    string_table,
                )
                .map_err(SourceDiscoveryError::from)?,
        }
    };

    if boundaries.is_raw_source(&resolved, root)? {
        return Err(
            imports::cross_module_import_not_exported(provider.path, Some(provider.span)).into(),
        );
    }
    if let Some(root) = reserved_claim {
        return Err(SourceDiscoveryError::Diagnostic(
            reserved_package_namespace_root_claim_diagnostic(&root, &resolved, string_table),
        ));
    }
    Ok(resolved_source_file(&resolved, SourceFileKind::Moth))
}

/// Resolve a bare dependency from the retained module-root topology before entry-root lookup.
///
/// WHAT: maps a module path to its prepared normal public surface, or resolves a bare dependency
///      from the declaring file's owning module root.
/// WHY: synthetic discovery has no indexed namespace, but it must still implement the same
///      module-root-relative source contract as directory discovery without allowing an entry-root
///      namesake to shadow the declaring module's source. A dependency target is importable only
///      through the normal facade: an entry-only child publishes no surface, and the preparation
///      anchor (normal, then support, then entry) carries no import authority.
fn resolve_module_root_bare_dependency(
    provider: PathId,
    reserved_claim: bool,
    boundaries: &mut SyntheticBoundaries,
    path_fork: &mut PathInternerFork,
    canonical_file: &Path,
    project_path_resolver: &ProjectPathResolver,
    string_table: &mut StringTable,
) -> Result<Option<PathBuf>, SourceDiscoveryError> {
    let Some(first_component) = path_fork.component(provider) else {
        return Ok(None);
    };
    let first_segment = string_table.resolve(first_component);
    if matches!(first_segment, "." | "..") {
        return Ok(None);
    }

    let module_root = project_path_resolver.module_root_for_file(canonical_file);
    let module_root = module_root
        .as_deref()
        .unwrap_or(project_path_resolver.entry_root());
    let root_candidate = join_and_normalize_path(module_root, provider, &*path_fork, string_table);
    if let Some(child) = project_path_resolver
        .prepared_module_roots()
        .visible_child(module_root, &root_candidate)
    {
        if child != root_candidate
            && dependency_path_references_config_file(provider, path_fork, string_table)
        {
            return Err(imports::direct_special_file_import(provider, None).into());
        }
        if let Some(surface) = project_path_resolver
            .module_root_file_for_directory_surface(child, ModuleRootRole::Normal)
        {
            return Ok(Some(surface));
        }
        // An entry-only child cannot supply a dependency. For a reserved
        // namespace claim, still resolve the offending file for the diagnostic.
        if !reserved_claim {
            return Err(imports::missing_import_target(provider, None).into());
        }
    }

    // A normal facade below a raw directory has its own semantic identity. Only an
    // ordinary helper lookup inherits the parent directory's resource ownership.
    if boundaries.is_raw_source(&root_candidate, project_path_resolver.entry_root())? {
        return Err(imports::cross_module_import_not_exported(provider, None).into());
    }

    if module_root == project_path_resolver.entry_root() {
        return Ok(None);
    }

    let module_prefix = module_root
        .strip_prefix(project_path_resolver.entry_root())
        .ok()
        .ok_or_else(|| {
            SourceDiscoveryError::from(InfrastructureFailure::internal(
                crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly,
                format!(
                    "Owning module root '{}' is outside entry root '{}'",
                    portable_path_text(module_root),
                    portable_path_text(project_path_resolver.entry_root())
                ),
            ))
        })?;
    let module_prefix = path_fork
        .try_intern_filesystem_path(module_prefix, string_table)
        .map_err(|error| match error {
            crate::compiler_frontend::symbols::path_interner::PathInternError::NonUtf8(
                NonUtf8PathComponent { path },
            ) => SourceDiscoveryError::from(InfrastructureFailure::filesystem(crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly, &path, format!(
                "Owning module path {path:?} contains a non-UTF-8 component; Moth identity requires UTF-8 paths."
            ))),
            crate::compiler_frontend::symbols::path_interner::PathInternError::TableFull => {
                SourceDiscoveryError::Diagnostic(token_lexical::source_span_capacity(
                    0,
                    u32::MAX,
                    SourceSpanCapacityResource::LogicalPath,
                    None,
                ))
            }
            crate::compiler_frontend::symbols::path_interner::PathInternError::BaseMismatch {
                ..
            } => SourceDiscoveryError::Infrastructure(InfrastructureFailure::internal(crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly, "logical path merge base is not a structural prefix of the destination table")),
        })?;
    let mut scratch = Vec::new();
    let module_local_provider = path_fork
        .try_join(module_prefix, provider, &mut scratch)
        .ok_or_else(|| {
            SourceDiscoveryError::Diagnostic(token_lexical::source_span_capacity(
                0,
                u32::MAX,
                SourceSpanCapacityResource::LogicalPath,
                None,
            ))
        })?;

    project_path_resolver
        .resolve_dependency_to_source_file(
            module_local_provider,
            &*path_fork,
            canonical_file,
            string_table,
        )
        .map(Some)
        .map_err(SourceDiscoveryError::from)
}
fn handle_provider_capable_dependency(
    input: ProviderCapableDependencyInput<'_, '_>,
    provider_sources: &mut dyn ProviderSourceRegistrar,
    external_imports: &mut ExternalImportDiscoveryState<'_>,
) -> Result<DependencyPolicyAction, SourceDiscoveryError> {
    let ProviderCapableDependencyInput {
        dependency_path,
        dependency_span,
        clause_kind,
        target,
        provider_target,
        canonical_file,
        project_path_resolver,
        path_fork,
        scope,
        string_table,
    } = input;
    let directory_dependency_resolution = match &scope {
        DependencyScope::Directory(directory) => Some(*directory),
        DependencyScope::Synthetic(..) => None,
    };

    // Rebind the directory resolution onto this caller-owned discovery fork so every namespace
    // lookup and provider target resolution sees PathIds from the same domain the provider will
    // intern diagnostic paths into.
    let resolution = directory_dependency_resolution.map(|r| r.with_path_fork(&*path_fork));
    // A directory boundary owns its provider sources. Synthetic traversal has no directory
    // index; its filesystem lane resolves only the selected synthetic unit, and package-owned
    // provider files compile through their own package boundary resolution.
    let package_set_membership = resolution
        .map(|resolution| resolution.source_tree_index().package_set_membership())
        .unwrap_or(PackageSetMembership::Ordinary);

    // The synthetic provider belongs to the owning directory boundary. Only an application
    // or an exact source package with its own config publishes it.
    if is_project_globals_namespace(dependency_path, path_fork, string_table) {
        let allows_project_globals = resolution
            .as_ref()
            .is_some_and(|resolution| resolution.allows_project_globals());
        if is_project_globals_dependency(dependency_path, path_fork, string_table)
            && allows_project_globals
        {
            return Ok(DependencyPolicyAction::Skip);
        }
        return Err(project_config::invalid_dependency_clause(
            clause_kind,
            InvalidDependencyClauseReason::ProjectGlobalsPathReserved,
            dependency_span,
        )
        .into());
    }

    // Skip virtual package dependencies — AST resolution handles those.
    if external_imports
        .external_packages
        .is_virtual_package_dependency(dependency_path, path_fork, string_table)
    {
        if resolution.as_ref().is_some_and(|resolution| {
            resolution.has_binding_package_dependency(dependency_path, string_table)
        }) {
            return Ok(DependencyPolicyAction::QueueLocal);
        }
        // Extensionless binding-package clauses bind through the external package registry.
        add_frontend_counter(FrontendCounter::ResolvedSourcePackageClauseCount, 1);
        return Ok(DependencyPolicyAction::Skip);
    }

    // Check for unsupported builder-specific core packages.
    if let Some(package_path) = external_imports
        .external_packages
        .unsupported_known_package_dependency(dependency_path, path_fork, string_table)
    {
        return Err(SourceDiscoveryError::from(
            unsupported_builder_package_error(
                package_path,
                dependency_span,
                &mut DiagnosticStringBuilder::new(string_table),
            ),
        ));
    }
    if matches!(target, DependencyTargetKind::ExternalProvider { .. }) {
        let checked = provider_target.ok_or_else(|| {
            SourceDiscoveryError::Infrastructure(InfrastructureFailure::internal(
                crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly,
                "retained provider classification is missing its checked target fact",
            ))
        })?;
        let prefix_path = checked.prefix_path_id();
        let extension = checked
            .extension_spelling(string_table)
            .map_err(SourceDiscoveryError::from)?
            .to_owned();
        if let Some(provider) = external_imports.providers.find_by_extension(&extension) {
            let request = ProviderBackedImportRequest {
                consumer_canonical_path: canonical_file,
                source_owner: match directory_dependency_resolution.as_ref() {
                    Some(directory) if !directory.is_project_boundary() => {
                        ExternalImportSourceOwner::RegisteredPackage(
                            directory.source_tree_index().stable_package_identity(),
                        )
                    }
                    _ => ExternalImportSourceOwner::MainProject,
                },
                import_path: dependency_path,
                source_span: dependency_span,
                prefix_path,
                raw_prefix: checked.raw_prefix(),
                provider,
                project_path_resolver,
                package_set_membership,
                path_fork,
                provider_sources,
            };
            let target = match scope {
                DependencyScope::Directory(directory) => directory
                    .with_path_fork(request.path_fork)
                    .resolve_provider_target(
                        prefix_path,
                        canonical_file,
                        dependency_span,
                        string_table,
                    )?,
                DependencyScope::Synthetic(file_reference_resolver, providers) => {
                    let target = resolve_provider_target_via_filesystem(
                        &request,
                        file_reference_resolver,
                        string_table,
                    )?;
                    providers.push(PendingProvider {
                        consumer: canonical_file.to_owned(),
                        target,
                        import_path: dependency_path,
                        span: dependency_span,
                        prefix_path,
                        raw_prefix: checked.raw_prefix().to_owned(),
                        provider: std::sync::Arc::clone(provider),
                        pending_bindings: Vec::new(),
                    });
                    return Ok(DependencyPolicyAction::Skip);
                }
            };
            resolve_provider_backed_import(request, target, external_imports, string_table)
                .map_err(|error| with_provider_dependency_error(error, dependency_span))?;
            counter_observation!("stage0.reachable_discovery.provider_imports", 1.0);
            // Explicit-extension registered-provider clauses bind through the provider registry.
            add_frontend_counter(FrontendCounter::ResolvedProviderClauseCount, 1);
            return Ok(DependencyPolicyAction::Skip);
        }

        // No provider registered for this extension — report unsupported extension.
        return Err(SourceDiscoveryError::from(
            unsupported_external_extension_error(
                dependency_path,
                &extension,
                dependency_span,
                &mut DiagnosticStringBuilder::new(string_table),
            ),
        ));
    }

    Ok(DependencyPolicyAction::QueueLocal)
}

/// Attach the retained provider clause's exact authored span to a direct user diagnostic.
///
/// Provider resolution can also return infrastructure failures or a message set owned by the
/// provider itself. Those lanes retain their existing ownership and source context; only the
/// direct diagnostic produced at this dependency boundary is attributed to the clause span.
fn with_provider_dependency_span(
    mut diagnostic: DiagnosticDraft,
    source_span: Option<SourceSpan>,
) -> DiagnosticDraft {
    diagnostic.set_primary_span(source_span);
    diagnostic
}

fn with_provider_dependency_error(
    error: SourceDiscoveryError,
    source_span: Option<SourceSpan>,
) -> SourceDiscoveryError {
    match error {
        SourceDiscoveryError::Diagnostic(mut diagnostic) => {
            diagnostic = with_provider_dependency_span(diagnostic, source_span);
            SourceDiscoveryError::Diagnostic(diagnostic)
        }
        other => other,
    }
}
fn resolved_source_file(path: &Path, kind: SourceFileKind) -> ReachableSourceFile {
    ReachableSourceFile {
        path: path.to_path_buf(),
        kind,
    }
}
