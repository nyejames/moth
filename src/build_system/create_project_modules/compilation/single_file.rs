//! Single-file frontend compilation internals.
//!
//! The parent module retains the command-facing entry contracts; this child owns the synthetic
//! module discovery, preparation and semantic compilation pipeline.

use crate::compiler_frontend::paths::module_roots::ModuleRootTable;
use crate::{timing_scope, timing_scope_attributed};

#[cfg(feature = "boracle")]
use crate::compiler_frontend::module_compilation::BoracleModuleInput;
#[cfg(feature = "boracle")]
use crate::compiler_frontend::module_compilation::ModuleCompilationContext;
#[cfg(feature = "boracle")]
use crate::compiler_frontend::module_compilation::compile_module_for_boracle;

use crate::builder_surface::BuilderSurface;
use crate::builder_surface::external_import_providers::resolution_table::ExternalImportSourceOwner;
use crate::compiler_frontend::build_config::BuildConfigInputSet;
use crate::compiler_frontend::compiler_errors::{
    CompilationOutcome, CompilationResult, InfrastructureFailure,
};
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::{
    BoundaryAccumulator, SuccessfulWarningBoundary, SuccessfulWarningSink,
};
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{imports, token_lexical};
use crate::compiler_frontend::compiler_messages::prepared_batch::PreparedDiagnosticBatch;
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, PreparedFailure, SourceSpanCapacityResource,
};
use crate::compiler_frontend::paths::file_references::{
    PreparedFileReferenceClass, ResolvedFileReference, ResolvedFileReferenceOutcome,
    ResolvedFileReferenceTable, ResolvedFileReferenceTarget,
};
use crate::compiler_frontend::paths::path_resolution::ProjectPathResolver;
use crate::compiler_frontend::semantic_identity::{
    ModuleRootRole, StableModuleOriginIdentity, StablePackageIdentity,
};
use crate::compiler_frontend::source::SourceDatabase;
use crate::compiler_frontend::source_packages::root_file::{
    file_name_is_config_file, file_name_is_invalid_module_root_marker,
    module_root_role_for_file_name,
};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::{PathInternError, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;

use crate::projects::settings::{Config, LANGUAGE_SOURCE_EXTENSION};

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::super::FrontendCompilationMode;
use super::super::compiled_boundary::{
    CompiledGraphBoundary, ProjectDiagnosticBudget, ProjectFrontendCompilation,
};
use super::super::config_boundary;
use super::super::file_reference_resolution::{
    SingleFileReferenceOutcome, SingleFileResolvedReference,
};
use super::super::generated_store::BoundaryGeneratedFunctionStore;
use super::super::module_artifact_store::ModuleArtifactStore;
use super::super::module_identity::ModuleId;
use super::super::module_inventory::ModuleCompilationJob;
use super::super::module_namespace::ModuleNamespaceSet;
use super::super::module_preparation::{
    ModulePreparationContext, record_module_input_counters, source_is_moth_template,
};
use super::super::prepared_module::PreparedModule;
use super::super::project_module_graph::ProjectModuleGraph;
use super::super::project_structure_diagnostics::{
    config_file_selected_as_entry_error, invalid_module_root_file_name_error,
    non_utf8_filesystem_name_error,
};
use super::super::resource_inputs::ResourceInputRegistry;
use super::super::source_discovery;
use super::super::source_package_discovery::build_source_package_boundary_indexes;
use super::super::source_tree_index::SourceTreeIndex;
use super::{
    BoundaryPremergeFailure, append_boundary_finish_failure, canonical,
    compile_source_package_inventories, discover_source_package_inventories,
    finalize_source_package_inventories, premerge_failure_to_reports,
    prepare_source_package_check_only_jobs,
};

#[allow(
    clippy::too_many_arguments,
    reason = "single-file compilation keeps configuration, directives, mutable builder/string/source owners, extension, build-config inputs and mode separate"
)]
pub(crate) fn compile_single_file_frontend_with_inputs(
    config: &Config,
    style_directives: &StyleDirectiveRegistry,
    builder_surface: &mut BuilderSurface,
    extension: &OsStr,
    warning_owner: &mut BoundaryAccumulator,
    project_source_files: &mut Option<Arc<SourceDatabase>>,
    build_config_inputs: &BuildConfigInputSet,
    mode: FrontendCompilationMode,
) -> CompilationResult<ProjectFrontendCompilation> {
    let result = {
        let (string_table, mut warning_sink) = warning_owner.compiler_parts_mut();
        compile_single_file_frontend_with_target(
            config,
            style_directives,
            builder_surface,
            extension,
            string_table,
            project_source_files,
            build_config_inputs,
            mode,
            Some(&mut warning_sink),
            SingleFileFrontendTarget::Normal,
        )
    };
    let result = match result {
        Ok(result) => result,
        Err(failure) => {
            return match premerge_failure_to_reports(
                failure,
                warning_owner,
                project_source_files.take(),
            ) {
                Ok(reports) => Ok(CompilationOutcome::Diagnosed(reports)),
                Err(errors) => Err(errors),
            };
        }
    };

    match result {
        SingleFileFrontendResult::Project(compilation) => {
            (*compilation).into_compilation_result(warning_owner, project_source_files.take(), None)
        }
        #[cfg(feature = "boracle")]
        SingleFileFrontendResult::Boracle(_) => crate::compiler_bug!(
            crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly,
            "normal single-file compilation unexpectedly returned a Boracle payload"
        ),
    }
}
#[cfg(feature = "boracle")]
pub(crate) fn compile_single_file_boracle_frontend(
    config: &Config,
    style_directives: &StyleDirectiveRegistry,
    builder_surface: &mut BuilderSurface,
    extension: &OsStr,
    string_table: &mut StringTable,
) -> CompilationResult<BoracleModuleInput> {
    let root_string_table = std::mem::replace(string_table, StringTable::empty_unallocated());
    let mut warning_owner = BoundaryAccumulator::with_root_string_table(root_string_table);
    let mut project_source_files = None;
    let result = {
        let (string_table, mut warning_sink) = warning_owner.compiler_parts_mut();
        compile_single_file_frontend_with_target(
            config,
            style_directives,
            builder_surface,
            extension,
            string_table,
            &mut project_source_files,
            &BuildConfigInputSet::new(),
            FrontendCompilationMode::Canonical,
            Some(&mut warning_sink),
            SingleFileFrontendTarget::Boracle,
        )
    };

    let outcome = match result {
        Err(failure) => match premerge_failure_to_reports(
            failure,
            &mut warning_owner,
            project_source_files.take(),
        ) {
            Ok(reports) => Ok(CompilationOutcome::Diagnosed(reports)),
            Err(errors) => Err(errors),
        },
        Ok(SingleFileFrontendResult::Boracle(input)) => {
            warning_owner.commit_successful_warnings(
                SuccessfulWarningBoundary::Project,
                project_source_files.take(),
            );
            warning_owner.finish_successful_warnings(*input)
        }
        Ok(SingleFileFrontendResult::Project(compilation)) => {
            if !compilation.has_diagnosed_or_blocked() {
                crate::compiler_bug!(
                    crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly,
                    "Boracle source compilation unexpectedly returned a clean project payload"
                );
            }
            (*compilation).into_compilation_result(
                &mut warning_owner,
                project_source_files.take(),
                None,
            )
            .map(|outcome| match outcome {
                CompilationOutcome::Success { .. } => crate::compiler_bug!(
                    crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly,
                    "Boracle source compilation unexpectedly returned a clean project outcome"
                ),
                CompilationOutcome::Diagnosed(reports) => {
                    CompilationOutcome::Diagnosed(reports)
                }
            })
        }
    };
    if matches!(&outcome, Ok(CompilationOutcome::Success { .. })) {
        *string_table = warning_owner.into_root_string_table();
    }
    outcome
}
enum SingleFileFrontendResult {
    Project(Box<ProjectFrontendCompilation>),
    #[cfg(feature = "boracle")]
    Boracle(Box<BoracleModuleInput>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SingleFileFrontendTarget {
    Normal,
    #[cfg(feature = "boracle")]
    Boracle,
}

#[allow(
    clippy::too_many_arguments,
    reason = "single-file target compilation keeps configuration, directives, mutable builder/string/source owners, extension, build-config inputs, mode, optional warning sink and target selector separate"
)]
fn compile_single_file_frontend_with_target(
    config: &Config,
    style_directives: &StyleDirectiveRegistry,
    builder_surface: &mut BuilderSurface,
    extension: &OsStr,
    string_table: &mut StringTable,
    project_source_files: &mut Option<Arc<SourceDatabase>>,
    build_config_inputs: &BuildConfigInputSet,
    // Only the synthetic consumer has no unselected sources. Packages retain ordinary Check policy.
    mode: FrontendCompilationMode,
    mut warning_sink: Option<&mut SuccessfulWarningSink<'_>>,
    target: SingleFileFrontendTarget,
) -> Result<SingleFileFrontendResult, BoundaryPremergeFailure> {
    let mut resource_inputs = ResourceInputRegistry::new();
    let mut discovery_path_fork = PathInternerFork::empty();
    // 1. Verify standard Moth file extension.
    //
    // A non-UTF-8 extension is an unrepresentable filesystem input. Reject it before
    // any lossy conversion can collapse it into the empty extension.
    let extension_text = match extension.to_str() {
        Some(text) => text,
        None => {
            return Err(InfrastructureFailure::filesystem(
                crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly,
                &config.entry_dir,
                "Entry file extension is not valid UTF-8".to_owned(),
            )
            .into());
        }
    };
    if extension_text != LANGUAGE_SOURCE_EXTENSION {
        let interned_path = match discovery_path_fork
            .try_intern_filesystem_path(&config.entry_dir, string_table)
        {
            Ok(path) => path,
            Err(PathInternError::NonUtf8(non_utf8)) => {
                return Err(BoundaryPremergeFailure::from(
                    non_utf8_filesystem_name_error(&non_utf8.path, "single-file entry path"),
                ));
            }
            Err(PathInternError::TableFull) => {
                // Authored exhaustion of the compact path table: the typed capacity diagnostic
                // travels without a path snapshot, because the exhausted table owns no further
                // PathId to render.
                return Err(
                    PreparedFailure::Diagnosed(PreparedDiagnosticBatch::capture_from_bag(
                        DiagnosticBag::from(token_lexical::source_span_capacity(
                            0,
                            u32::MAX,
                            SourceSpanCapacityResource::LogicalPath,
                            None,
                        )),
                        string_table.take_for_handoff(),
                        None,
                        None,
                    ))
                    .into(),
                );
            }
            Err(PathInternError::BaseMismatch { .. }) => {
                return Err(PreparedFailure::Infrastructure(InfrastructureFailure::internal(crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly, "logical path merge base is not a structural prefix of the destination table").into()).into());
            }
        };
        let mut diagnostic_strings = DiagnosticStringBuilder::new(string_table);
        let extension = diagnostic_strings.intern(extension_text);
        let diagnostic = imports::invalid_source_file_entry(interned_path, extension, None);

        // Move the local string table and path identity into the diagnosed lane. Discovery aborts
        // before a source database exists, so the path snapshot must travel with the diagnostic.
        let batch = PreparedDiagnosticBatch::capture_with_required_paths(
            DiagnosticBag::from(diagnostic),
            string_table.take_for_handoff(),
            None,
            || Some(Arc::new(discovery_path_fork.shared_table())),
        )?;
        return Err(PreparedFailure::Diagnosed(batch).into());
    }

    timing_scope!(
        timing_guard_stage0_single_file_total,
        crate::timing::TimingMetric::Stage0SingleFileTotal
    );

    // 2. Resolve canonical entry path.
    let entry_path = match fs::canonicalize(&config.entry_dir) {
        Ok(path) => path,
        Err(error) => {
            return Err(InfrastructureFailure::filesystem(
                crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly,
                &config.entry_dir,
                format!("Failed to resolve entry file path: {error}"),
            )
            .into());
        }
    };
    let source_root = entry_path
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);

    // 3. Initialize dependency-path resolution.
    // Build one independent source-package boundary index per registered package. The traversal
    // owns direct root discovery and sibling collision checks, so the resolver view is derived
    // from indexed facts and no separate package-root or package-tree scan remains.
    let source_package_indexes = build_source_package_boundary_indexes(
        &builder_surface.source_packages,
        None,
        &builder_surface.source_file_kinds,
        &builder_surface.external_import_providers,
        string_table,
    )?;
    let prepared_source_package_roots = source_package_indexes.prepared_source_package_roots();
    let entry_file_name = utf8_entry_file_name(&entry_path)?;

    let authored_entry_file_name = utf8_entry_file_name(&config.entry_dir)?;

    // The selected file shares the closed root vocabulary with directory discovery. An invalid
    // `@*.moth`, `+*.moth` or `#*.moth` spelling is rejected here rather than routed to a page
    // output or treated as an ordinary source file. The build-only config source is rejected too:
    // single-file selection has no config consumer, so it must never become a synthetic entry.
    // Check the authored selection first, then the canonical target, so a symlink cannot hide a
    // reserved source behind an ordinary name.
    let selected_directory = entry_path.parent().unwrap_or_else(|| Path::new("."));
    for selected_file_name in [authored_entry_file_name, entry_file_name] {
        if file_name_is_invalid_module_root_marker(selected_file_name) {
            return Err(BoundaryPremergeFailure::from(
                invalid_module_root_file_name_error(
                    selected_directory,
                    selected_file_name,
                    string_table,
                ),
            ));
        }
        if file_name_is_config_file(selected_file_name) {
            return Err(BoundaryPremergeFailure::from(
                config_file_selected_as_entry_error(
                    selected_directory,
                    selected_file_name,
                    string_table,
                ),
            ));
        }
    }

    let bounded_index = SourceTreeIndex::bounded_single_file_index(
        &entry_path,
        config,
        &builder_surface.source_packages,
        &builder_surface.source_file_kinds,
        &builder_surface.external_import_providers,
        string_table,
    )?;
    // Synthetic single-file selection may name a support or entry root directly, and its reached
    // root roles need every present root surface. Deriving the normal-only table would silently
    // drop the selected file's own module.
    let module_roots = bounded_index
        .as_ref()
        .map(|index| index.module_identities().derive_compilation_root_table())
        .unwrap_or_else(ModuleRootTable::empty);
    // Preparation needs the same bounded root inventory to classify every module root this
    // synthetic unit reaches. The resolver owns that table, so borrow it back instead of
    // keeping a second snapshot.
    let project_path_resolver = ProjectPathResolver::new_with_module_roots(
        source_root.clone(),
        source_root.clone(),
        prepared_source_package_roots,
        &builder_surface.source_file_kinds,
        module_roots,
    );
    let mut namespace_set = ModuleNamespaceSet::for_single_file(
        source_package_indexes,
        &builder_surface.binding_packages,
        &project_path_resolver,
        bounded_index.as_ref(),
        string_table,
    )?;
    // 4. Discover all transitively reachable files.
    // Register the synthetic main-project boundary before its inventory so the human summary can
    // attribute reachable discovery and module compilation as accumulated boundary work.
    #[cfg(feature = "timers")]
    let timing_boundary = crate::timing::register_timing_boundary(
        crate::timing::TimingBoundaryKind::MainProject,
        || config.project_name.clone(),
    );
    timing_scope_attributed!(
        timing_guard_build_boundary_inventory,
        crate::timing::TimingMetric::BoundaryInventory,
        Some(crate::timing::TimingContext::for_boundary(timing_boundary)),
    );
    let collection_result = {
        let mut external_imports = source_discovery::ExternalImportDiscoveryState {
            external_packages: &mut builder_surface.binding_packages,
            providers: &builder_surface.external_import_providers,
            cache: &mut builder_surface.external_import_cache,
            resolution_table: &mut builder_surface.external_dependency_resolution_table,
        };
        source_discovery::collect_reachable_input_files(
            &entry_path,
            &namespace_set,
            &project_path_resolver,
            style_directives,
            &mut external_imports,
            &builder_surface.source_file_kinds,
            &mut resource_inputs,
            &mut discovery_path_fork,
            string_table,
        )
    };
    let collected = match collection_result {
        Ok(collected) => collected,
        Err(error) => {
            let (failure, source_database) = error.into_parts();
            if let Some(source_database) = source_database {
                *project_source_files = Some(Arc::new(source_database));
            }
            return Err(failure.into());
        }
    };
    let source_package_dependencies = collected.source_package_dependencies;
    let demands_root_receiver = collected.root_insert_keys.iter().any(|key| {
        builder_surface
            .builder_root_slots()
            .receives_export(string_table.resolve(*key))
    });
    let mut source_owner = collected.source_files;
    let input_files = collected.input_files;
    let input_source_ids: Vec<_> = input_files.iter().map(|input| input.source_id()).collect();
    let resolved_file_references = collected.resolved_file_references;
    #[cfg(feature = "timers")]
    timing_guard_build_boundary_inventory.finish();
    // Split the discovery builder once: preparation and semantic compilation borrow the
    // immutable database beside the retained span builders, and the builder stays the exclusive
    // owner that finalizes every table after the last span producer returns.
    let mut path_interner = source_owner.sources_mut().fork_path_builder();
    let (source_files, mut source_spans) = source_owner.split();
    // Every stage after the split runs inside one scoped pipeline. Its early returns funnel
    // through the single finalization tail below, so a diagnosed or infrastructure failure can
    // never drop the builder with live span owners or an unfinalized table.
    let result = (|| -> Result<SingleFileFrontendResult, BoundaryPremergeFailure> {
        // Stage 0 indexed package roots above for namespace and collision checks. The shared
        // inventory path materialises every registered source package when entered, so skip it
        // only when the consumer retained no source-package edges, demands no root receiver and
        // has no Moth template needing the compiler-standard prelude providers. Every builder
        // registers those fixed Core roots, so a template input always requires the package lane.
        let requires_source_package_inventories = !source_package_dependencies.is_empty()
            || demands_root_receiver
            || input_files
                .iter()
                .any(|input| source_is_moth_template(source_files, input.source_id()));
        let source_package_inventories = {
            if requires_source_package_inventories {
                let mut external_imports = source_discovery::ExternalImportDiscoveryState {
                    external_packages: &mut builder_surface.binding_packages,
                    providers: &builder_surface.external_import_providers,
                    cache: &mut builder_surface.external_import_cache,
                    resolution_table: &mut builder_surface.external_dependency_resolution_table,
                };
                let mut inventories = discover_source_package_inventories(
                    config,
                    &mut namespace_set,
                    &project_path_resolver,
                    style_directives,
                    &mut external_imports,
                    &mut resource_inputs,
                    string_table,
                    mode,
                )?;
                if mode.includes_check_only() {
                    prepare_source_package_check_only_jobs(
                        &mut inventories,
                        &namespace_set,
                        style_directives,
                        &mut external_imports,
                        string_table,
                    )?;
                }
                finalize_source_package_inventories(&mut inventories)?;
                inventories
            } else {
                Vec::new()
            }
        };

        // Share the effective external package registry only after Stage 0 has finished every
        // provider-discovery operation that mutates it.
        let external_packages = Arc::new(builder_surface.binding_packages.clone());
        // A synthetic single-file request still schedules source-package work and its own module,
        // so it owns the same command-level project budget as a directory request.
        let mut project_budget = ProjectDiagnosticBudget::from_config(config);
        let (completed_source_packages, transient_batches) = compile_source_package_inventories(
            config,
            style_directives,
            builder_surface,
            &external_packages,
            source_package_inventories,
            &mut project_budget,
            &mut resource_inputs,
            string_table,
            warning_sink.as_deref_mut(),
        )?;

        let string_table_fork = string_table.fork_for_module();
        let (local_table, base_len) = string_table_fork.into_parts();
        let path_fork = path_interner.fork_source().fork_for_module();
        let path_base_len = path_fork.base_len();

        timing_scope_attributed!(
            timing_guard_boundary_compile,
            crate::timing::TimingMetric::BoundaryCompile,
            Some(crate::timing::TimingContext::for_boundary(timing_boundary)),
        );

        // Record module-input counters before preparation so the frontend module total can be
        // attributed even when preparation fails. A source-load failure is replayed here from the
        // final database rather than being replaced with a fabricated zero byte length.
        let source_byte_count = record_module_input_counters(&input_files, source_files)?;

        // Register the single synthetic module with its portable logical identity and source facts.
        // The empty path is this mode's fixed entry-root logical spelling, matching the origin
        // constructed below.
        #[cfg(feature = "timers")]
        let timing_module_key = crate::timing::register_timing_module(
            timing_boundary,
            0,
            "",
            input_files.len() as u64,
            source_byte_count as u64,
        );
        #[cfg(feature = "timers")]
        let timing_module_context =
            Some(crate::timing::TimingContext::for_module(timing_module_key));

        // Single-file compilation is a separate synthetic-module mode. An ordinary selected file
        // is explicitly selected as that unit's executable output, so it takes the `Entry` role.
        // A selected canonical root keeps its authored API-facade role instead: exports remain
        // legal, root runtime is rejected, and no executable entry is synthesised. The empty
        // logical path is the selected-root spelling and is always valid, so construction failure
        // is a proven internal invariant surfaced as a typed `InfrastructureFailure` rather than a
        // panic.
        let origin_role =
            module_root_role_for_file_name(entry_file_name).unwrap_or(ModuleRootRole::Entry);
        let stable_origin = StableModuleOriginIdentity::from_relative_logical_path(
            StablePackageIdentity::project_local(&config.project_name),
            Path::new(""),
            origin_role,
        )?;
        // The synthetic unit always has exactly one module slot. Declare it before preparation so
        // a command whose project threshold was already met by source-package work refuses its
        // admission at boundary entry instead of preparing a module it could never compile.
        let graph = ProjectModuleGraph::from_standalone_roots(vec![(
            stable_origin.clone(),
            entry_path.clone(),
        )]);
        let module_id = ModuleId::from_index(0);
        if project_budget.is_exhausted() {
            // The package diagnostics upstream stay retained. The unvisited slot is proven by the
            // cutoff record and the command's stop flag; it never reports success or diagnosis.
            let scheduling_cutoff = Some(canonical::refuse_scheduling_admission(
                &project_budget,
                warning_sink.as_deref_mut(),
            ));
            let boundary = CompiledGraphBoundary {
                structure: graph,
                modules: ModuleArtifactStore::new(1),
                generated: BoundaryGeneratedFunctionStore::default(),
                diagnosed: Vec::new(),
                blocked: Vec::new(),
                scheduling_cutoff,
            };
            return ProjectFrontendCompilation::new(
                boundary,
                completed_source_packages,
                resource_inputs,
                transient_batches,
                source_root.clone(),
            )
            .map(|compilation| SingleFileFrontendResult::Project(Box::new(compilation)))
            .map_err(BoundaryPremergeFailure::from);
        }

        let preparation_context = ModulePreparationContext {
            source_files,
            style_directives,
            module_error_allowance: config.frontend_options().max_errors_per_module,
        };

        #[cfg(test)]
        let graph_stable_origin = stable_origin.clone();
        #[cfg(feature = "timers")]
        let prepare_result = preparation_context.prepare_module(
            stable_origin,
            input_files,
            &mut source_spans,
            &entry_path,
            project_path_resolver.prepared_module_roots(),
            local_table,
            path_fork,
            source_byte_count,
            timing_module_context,
        );
        #[cfg(not(feature = "timers"))]
        let prepare_result = preparation_context.prepare_module(
            stable_origin,
            input_files,
            &mut source_spans,
            &entry_path,
            project_path_resolver.prepared_module_roots(),
            local_table,
            path_fork,
            source_byte_count,
        );
        let mut prepared = prepare_result?;
        attach_single_file_resolved_references(
            &mut prepared,
            source_files,
            resolved_file_references,
        )?;

        let source_facts =
            config_boundary::source_contract_facts_from_prepared(&prepared, string_table, base_len);
        let effective_project_fields =
            config_boundary::effective_project_fields(config, string_table)?;
        let direct_project_facts = config_boundary::input_contract_facts(&effective_project_fields);
        let project_globals = config_boundary::build_project_globals_interface(
            config,
            None,
            &effective_project_fields,
        )?;
        let fallback_span = None;
        let build_config_values = config_boundary::resolve_boundary_build_config(
            &source_facts,
            &[],
            &direct_project_facts,
            build_config_inputs,
            builder_surface.config_globals(),
            fallback_span,
            string_table,
        )?;
        let boundary_context = canonical::BoundaryCompilationContext::new(
            config,
            &project_path_resolver,
            Arc::clone(source_files),
            style_directives,
            &external_packages,
            builder_surface,
            ExternalImportSourceOwner::MainProject,
            &completed_source_packages,
            build_config_values,
            source_facts,
            build_config_inputs.clone(),
            builder_surface.config_globals().clone(),
            direct_project_facts,
            project_globals.as_ref(),
        );
        #[cfg(feature = "boracle")]
        if target == SingleFileFrontendTarget::Boracle
            && !completed_source_packages.has_diagnosed_or_blocked()
            && !transient_batches
                .iter()
                .any(|transient| transient.batch.has_errors())
        {
            let modules = ModuleArtifactStore::new(1);
            let generated_store = BoundaryGeneratedFunctionStore::default();
            let provider_materialisations =
                super::seed_completed_package_materialisations(&completed_source_packages);
            let provider_binding_index = super::build_provider_binding_index(&[]);
            let package_binding_index = super::build_source_package_dependency_index(
                &provider_binding_index,
                &source_package_dependencies,
            );
            let module_context = canonical::DirectoryModuleCompileContext::new(
                &boundary_context,
                &modules,
                &provider_materialisations,
                &[],
                &provider_binding_index,
                &source_package_dependencies,
                &package_binding_index,
                string_table,
            );
            let source_provider_dependencies = module_context
                .build_source_provider_dependencies(module_id, &prepared, None, None)?;
            let compile_context = ModuleCompilationContext {
                options: config.frontend_options(),
                project_path_resolver: Some(&project_path_resolver),
                source_files,
                style_directives,
                global_string_table: Some(string_table),
                global_path_table: Some(path_interner.paths()),
                external_packages: Arc::clone(&external_packages),
                build_config_values: boundary_context.build_config_values(),
                external_dependency_resolution_table: &builder_surface
                    .external_dependency_resolution_table,
                external_import_source_owner: ExternalImportSourceOwner::MainProject,
                source_provider_dependencies: &source_provider_dependencies,
                provider_materialisations: &provider_materialisations,
                builder_runtime_packages: &builder_surface.builder_runtime_packages,
                builder_root_slots: Some(builder_surface.builder_root_slots()),
            };
            let boracle_result = compile_module_for_boracle(
                &compile_context,
                prepared.semantic,
                generated_store.known_generated(),
                #[cfg(feature = "timers")]
                timing_module_context,
            );
            // The diagnosed consumer can carry a provider-owned primary or label while no route
            // collision ever ran. Register every completed package domain before the premerge
            // report freezes so those named handles resolve in the package source database.
            return boracle_result
                .map(|input| SingleFileFrontendResult::Boracle(Box::new(input)))
                .map_err(|failure| {
                    BoundaryPremergeFailure::from(failure)
                        .with_completed_package_donors(&completed_source_packages)
                });
        }
        #[cfg(not(feature = "boracle"))]
        let _ = target;
        let job = ModuleCompilationJob {
            module_id,
            #[cfg(test)]
            stable_origin: graph_stable_origin,
            string_table_base_len: base_len,
            path_base_len,
            prepared,
            #[cfg(feature = "timers")]
            timing_module_key,
        };
        // The same readiness and publication owner handles package failures and binds their
        // immutable facades, while the synthetic graph still contains exactly one consumer.
        let (boundary, project_batches) = canonical::compile_module_waves_in_premerge_lane(
            boundary_context,
            graph,
            vec![vec![job]],
            Vec::new(),
            &[],
            &source_package_dependencies,
            &mut resource_inputs,
            string_table,
            &mut path_interner,
            &mut project_budget,
            warning_sink,
            SuccessfulWarningBoundary::Project,
        )?;
        debug_assert!(
            project_batches.is_empty(),
            "synthetic consumer has no check-only sources"
        );
        ProjectFrontendCompilation::new(
            boundary,
            completed_source_packages,
            resource_inputs,
            transient_batches,
            source_root.clone(),
        )
        .map(|compilation| SingleFileFrontendResult::Project(Box::new(compilation)))
        .map_err(BoundaryPremergeFailure::from)
    })();
    let source_finish_result = input_source_ids.iter().copied().try_for_each(|source_id| {
        if source_owner.is_source_finalized(source_id)? {
            Ok(())
        } else {
            source_owner.finish_source(source_id)
        }
    });
    let result = match (result, source_finish_result) {
        (result, Ok(())) => result,
        (Ok(_), Err(finish_error)) => {
            Err(PreparedFailure::Infrastructure(finish_error.into()).into())
        }
        (Err(failure), Err(finish_error)) => {
            Err(append_boundary_finish_failure(failure, finish_error))
        }
    };
    // Finalize the source owner beside the semantic result. A finished source keeps
    // current attachment behavior; a failed finish keeps the semantic failure
    // authoritative and chains the finish failure beside it instead of replacing it.
    // A successful result with a failed finish surfaces only the finish error.
    source_owner.sources_mut().adopt_path_builder(path_interner);
    let finish_outcome = source_owner
        .assemble_finalized_tables()
        .and_then(|()| source_owner.finish());
    let (result, finalized) = match (result, finish_outcome) {
        (result, Ok(finished)) => (result, Arc::new(finished)),
        (Ok(_), Err(finish_error)) => {
            return Err(PreparedFailure::Infrastructure(finish_error.into()).into());
        }
        (Err(failure), Err(finish_error)) => {
            return Err(append_boundary_finish_failure(failure, finish_error));
        }
    };
    *project_source_files = Some(finalized);
    match result {
        Ok(SingleFileFrontendResult::Project(compilation)) => {
            Ok(SingleFileFrontendResult::Project(compilation))
        }
        #[cfg(feature = "boracle")]
        Ok(SingleFileFrontendResult::Boracle(input)) => {
            Ok(SingleFileFrontendResult::Boracle(input))
        }
        Err(failure) => Err(failure),
    }
}

/// Return `path`'s UTF-8 final file name, or the structure diagnostic for a non-UTF-8 name.
///
/// Single-file selection checks both the authored name and the canonical target name, so both
/// lookups share one failure path and the same diagnostic label.
fn utf8_entry_file_name(path: &Path) -> Result<&str, BoundaryPremergeFailure> {
    path.file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            BoundaryPremergeFailure::from(non_utf8_filesystem_name_error(
                path,
                "single-file entry name",
            ))
        })
}

/// Rebind synthetic Stage 0 file-reference rows to the boundary's source identities.
///
/// Synthetic discovery resolves paths before the complete source closure is known, so it retains
/// canonical target paths and joins them here against the database discovery finalized once that
/// closure was known. This helper performs that one identity join and publishes the same resolved
/// table consumed by directory modules; it does not probe the filesystem or reinterpret path
/// syntax.
fn attach_single_file_resolved_references(
    prepared: &mut PreparedModule,
    source_files: &SourceDatabase,
    references: Vec<SingleFileResolvedReference>,
) -> Result<(), InfrastructureFailure> {
    let mut resolved_table = ResolvedFileReferenceTable::new();

    for reference in references {
        let source_file = source_files
            .get_by_canonical_path(&reference.source_path)
            .map(|identity| identity.id)
            .ok_or_else(|| {
                InfrastructureFailure::internal(crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly, format!(
                    "synthetic file-reference owner {:?} is absent from the boundary source database",
                    reference.source_path
                ))
            })?;

        let outcome = match reference.outcome {
            SingleFileReferenceOutcome::NoPhysicalTarget => {
                ResolvedFileReferenceOutcome::NoPhysicalTarget
            }
            SingleFileReferenceOutcome::Diagnostic(diagnostic) => {
                ResolvedFileReferenceOutcome::Diagnostic(diagnostic)
            }
            SingleFileReferenceOutcome::Resource {
                source,
                owner_relative_path,
            } => {
                ResolvedFileReferenceOutcome::Target(ResolvedFileReferenceTarget::ResourceSource {
                    source,
                    owner_relative_path,
                })
            }
            SingleFileReferenceOutcome::Source { canonical } => {
                let target_file = source_files
                    .get_by_canonical_path(&canonical)
                    .map(|identity| identity.id)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly, format!(
                            "synthetic file-reference target {:?} is absent from the boundary source database",
                            canonical
                        ))
                    })?;
                if reference.class != PreparedFileReferenceClass::ContentSource {
                    return Err(InfrastructureFailure::internal(crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly, "synthetic physical file-reference outcome has an incompatible class"));
                }
                ResolvedFileReferenceOutcome::Target(ResolvedFileReferenceTarget::ContentSource {
                    source: target_file,
                })
            }
            SingleFileReferenceOutcome::IdentifiedSourceKind => {
                if reference.class != PreparedFileReferenceClass::SourceKindNoFileValue {
                    return Err(InfrastructureFailure::internal(crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly, "synthetic identified-source outcome has an incompatible class"));
                }
                ResolvedFileReferenceOutcome::Target(
                    ResolvedFileReferenceTarget::IdentifiedSourceKind,
                )
            }
        };

        resolved_table.push(ResolvedFileReference {
            source_file,
            path_syntax: reference.path_syntax,
            class: reference.class,
            outcome,
        })?;
    }

    prepared.semantic.resolved_file_references = resolved_table;
    Ok(())
}
