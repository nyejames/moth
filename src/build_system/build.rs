//! Core build orchestration for Moth projects.
//!
//! WHAT: the canonical project build flow (`build_project`), the success-only
//!       `ProjectCompilation` aggregate, entry and linked-module assembly, the backend builder
//!       trait and the output records those builders return.
//! WHY: build tools compile once and pass the resulting project to the output subsystem without
//!       reimplementing frontend or backend orchestration.
//!
//! This module aggregates compiler results; it does not produce them. The module artefact lanes,
//! generated sidecars and semantic result values are owned by
//! `compiler_frontend::module_compilation`.
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::timing_scope;

use crate::build_system::BuildProfile;
use crate::build_system::create_project_modules::compiled_boundary::{
    CompiledGraphBoundary, CompiledModuleRef, CompletedSourcePackageRegistry, PackageBoundaryId,
    ProjectFrontendCompilation, compilation_module_views,
};
use crate::build_system::create_project_modules::resource_inputs::ResourceInputRegistry;
use crate::build_system::create_project_modules::{
    FrontendCompilationMode, compile_project_frontend_with_inputs,
};
use crate::build_system::output::{
    BuilderIdentity, CleanupPolicy, OutputOwner, OutputPlan, ValidatedDirectoryOutputSettings,
    ValidatedOutputPlan, WriteMode, WriteOptions, write_project_outputs,
};
use crate::build_system::package_libraries::validate_package_libraries;
use crate::build_system::package_selection::{SelectedSourcePackages, select_source_packages};
use crate::build_system::path_validation::check_if_valid_path;
use crate::build_system::project_config::{
    LoadedProjectConfig, ProjectConfigFailure, ProjectConfigParseServices, load_project_config,
};
use crate::build_system::resource_unions::{
    ResourceOriginUnion, append_entry_module_resources, append_exported_interface_resources,
    append_reachable_resource_uses,
};

use crate::build_system::backend_build_context::BackendBuildContext;
use crate::compiler_frontend::Flag;
use crate::compiler_frontend::build_config::BuildConfigInputSet;
use crate::compiler_frontend::builder_root_slots::BuilderRootSlotName;
use crate::compiler_frontend::compiler_errors::{
    CompilationOutcome, CompilationResult, InfrastructureClass, InfrastructureErrors,
    InfrastructureFailure,
};
use crate::compiler_frontend::compiler_messages::InvalidConfigReason;
use crate::compiler_frontend::compiler_messages::diagnostic_bag::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::{
    BoundaryAccumulator, SuccessfulWarningBoundary,
};
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    project_config, templates,
};
use crate::compiler_frontend::compiler_messages::diagnostics::freeze::InstallMode;
use crate::compiler_frontend::compiler_messages::diagnostics::report::DiagnosticReportSet;
use crate::compiler_frontend::compiler_messages::prepared_batch::PreparedDiagnosticBatch;
use crate::compiler_frontend::compiler_messages::{
    DiagnosticDiscoveryStops, PreparedFailure, ProjectContextEscapeReason,
};
use crate::compiler_frontend::hir::ids::FunctionId;
use crate::compiler_frontend::hir::reachability::{
    HirReachability, collect_reachability_from_function_link_facts,
};
#[cfg(test)]
use crate::compiler_frontend::module_compilation::CompiledModuleArtifact;
use crate::compiler_frontend::module_compilation::artefact::{
    EntryRootMetadata, ResolvedConstFragmentValue,
};
use crate::compiler_frontend::module_compilation::{Module, ModuleExternalImport};
use crate::compiler_frontend::paths::file_references::ResourceSourceId;
use crate::compiler_frontend::public_interface::{
    PublicCustomSemantics, PublicDeclarationRecord, PublicDeclarationSemantics,
    PublicFunctionCategory, PublicSemanticInterface,
};
use crate::compiler_frontend::semantic_identity::{
    GeneratedFunctionIdentity, ModulePrivateExecutableIdentity, ModuleRootRole,
    OriginDeclarationId, OriginFunctionId, OriginTypeId, StableModuleOriginIdentity,
    StablePackageIdentity,
};
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceClass;

use crate::compiler_frontend::source::{
    FrozenIdentityHandle, LocalSpan, SourceDatabase, SourceDatabaseBuilder, SourceId, SourceSpan,
};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::compiler_symbols::CompilerSymbolSet;
use crate::compiler_frontend::symbols::string_interning::StringTable;

use crate::builder_surface::BuilderSurface;
use crate::compiler_frontend::external_packages::{ExternalPackageId, ExternalPackageRegistry};
use crate::projects::settings::{Config, ProjectConfigError};

use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::VecDeque;
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const FILE_MIN_UNIQUE_SYMBOLS_CAPACITY: usize = 32;

fn append_prepared_failure(
    accumulator: &mut BoundaryAccumulator,
    failure: PreparedFailure,
    source_database: Option<Arc<SourceDatabase>>,
) {
    match failure {
        PreparedFailure::Diagnosed(batch) => {
            accumulator.append_prepared(batch, source_database.map(|source| (source, None)))
        }
        PreparedFailure::Infrastructure(errors) => {
            accumulator.append_infrastructure(errors);
        }
    }
}

pub(crate) fn finalize_backend_failure(
    backend_failure: PreparedFailure,
    mut warnings: BoundaryAccumulator,
    project_source_database: Option<Arc<SourceDatabase>>,
) -> Result<DiagnosticReportSet, InfrastructureErrors> {
    warnings.discard_warnings_keep_identity_sources();
    append_prepared_failure(
        &mut warnings,
        backend_failure,
        project_source_database.clone(),
    );
    if let Some(source_database) = project_source_database {
        warnings.set_project_source_database(source_database);
    }
    warnings.finish(InstallMode::Frozen)
}

pub(crate) fn finalize_project_assembly_failure(
    error: ProjectAssemblyError,
    mut warnings: BoundaryAccumulator,
    project_source_database: Option<Arc<SourceDatabase>>,
) -> Result<DiagnosticReportSet, InfrastructureErrors> {
    warnings.discard_successful_warnings();
    let (failure, sources) = error.into_prepared_failure(warnings.string_table_mut());
    append_prepared_failure(
        &mut warnings,
        failure,
        sources.or_else(|| project_source_database.clone()),
    );
    if let Some(project_source_database) = project_source_database {
        warnings.set_project_source_database(project_source_database);
    }
    warnings.finish(InstallMode::Frozen)
}

/// Commit project warning batches and freeze only the successful warning lane.
pub(crate) fn finish_successful_project_warnings<T>(
    warning_owner: &mut BoundaryAccumulator,
    project_source_database: Option<Arc<SourceDatabase>>,
    value: T,
) -> Result<CompilationOutcome<T>, InfrastructureErrors> {
    warning_owner
        .commit_successful_warnings(SuccessfulWarningBoundary::Project, project_source_database);
    warning_owner.finish_successful_warnings(value)
}

// -------------------------
//  Project Aggregation
// -------------------------

/// Success-only frontend payload consumed by project builders.
///
/// WHAT: owns the retained project and source-package graph boundaries, the explicit entry
///       assemblies selected from project-local `@entry.moth` roots, and the generated sidecar
///       lane inside each boundary. It retains immutable compiler module artefacts and their dense
///       `ModuleId` mapping so the published public semantic interface and boundary identity
///       survive into builders and link owners.
/// WHY: project builders need a coherent project boundary with build-owned entry selection. A
///      diagnosed frontend never constructs this value, and backends never infer entries by
///      filtering a flat module vector. Entry selection resolves the project graph's entry roots.
///
/// Frontend configuration values and the synthetic `@project` interface are boundary-local
/// compilation inputs, not retained state on this aggregate. Their semantic fingerprints and
/// project-context provenance remain available at the compiler/interface boundary for reuse.
/// Targeted module or configuration invalidation is not implemented.
pub struct ProjectCompilation {
    /// Retained project graph boundary with its artefact store and generated lane.
    project: CompiledGraphBoundary,
    /// Retained source-package boundaries, each with its own dense identity space.
    source_packages: CompletedSourcePackageRegistry,
    entries: Vec<EntryAssembly>,
    /// Keep the assembly index for named schema lookup, not a second copy of the declarations.
    schema_owners: FxHashMap<StableModuleOriginIdentity, CompiledModuleRef>,
    project_sources: Option<Arc<SourceDatabase>>,
    /// Optional project package-facade assembly selected from the public package surface.
    package_assembly: Option<PackageAssembly>,
    /// Canonical source root the frontend compiled.
    ///
    /// Builders report project-level failures against this exact root. They never re-resolve the
    /// command spelling, which may be a symlink to a different tree.
    source_root: PathBuf,
    source_function_names: Arc<std::collections::HashMap<OriginFunctionId, String>>,
    module_private_function_names:
        Arc<std::collections::HashMap<ModulePrivateExecutableIdentity, String>>,
    /// Project-boundary generated symbol map keyed by identity.
    generated_function_names: Arc<
        std::collections::HashMap<
            crate::compiler_frontend::semantic_identity::GeneratedFunctionIdentity,
            String,
        >,
    >,
    /// Per-package-boundary generated symbol maps keyed by identity.
    ///
    /// Equal generated identities may exist in unrelated boundaries, so each boundary owns its
    /// own name lookup while all names stay globally unique.
    package_generated_function_names: FxHashMap<
        PackageBoundaryId,
        Arc<
            std::collections::HashMap<
                crate::compiler_frontend::semantic_identity::GeneratedFunctionIdentity,
                String,
            >,
        >,
    >,
    /// Every generated symbol name in deterministic assignment order.
    ///
    /// Builders reserve the complete name set once so boundary-local lookup maps can stay
    /// identity-keyed without risking JS identifier collisions between boundaries.
    all_generated_function_names: Arc<Vec<String>>,
    /// Build-only physical resource inputs discovered by Stage 0.
    pub(crate) resource_inputs: ResourceInputRegistry,
}

/// Failure produced while proving a success-only project assembly.
///
/// Facade policy violations are user-authored source failures and retain their typed diagnostic
/// payload. Other assembly failures remain infrastructure errors because their retained boundary
/// facts are inconsistent or unavailable.
#[derive(Debug)]
pub(crate) enum ProjectAssemblyError {
    Diagnostic {
        draft: DiagnosticDraft,
        package_sources: Option<Arc<SourceDatabase>>,
    },
    /// A selected entry leaves required builder destinations unsupplied. The names are interned
    /// when the diagnostic is captured.
    MissingRootSlots {
        slots: Vec<BuilderRootSlotName>,
        entry_source: SourceId,
    },
    Infrastructure(InfrastructureFailure),
}

impl From<InfrastructureFailure> for ProjectAssemblyError {
    fn from(error: InfrastructureFailure) -> Self {
        Self::Infrastructure(error)
    }
}

impl ProjectAssemblyError {
    fn project_context_escape(
        reason: ProjectContextEscapeReason,
        span: Option<crate::compiler_frontend::source::SourceSpan>,
        package_id: Option<PackageBoundaryId>,
        source_packages: &CompletedSourcePackageRegistry,
    ) -> Self {
        let package_sources = match (span, package_id) {
            (Some(_), Some(package_id)) => match source_packages.source_database(package_id) {
                Some(sources) => Some(Arc::clone(sources)),
                None => {
                    return Self::Infrastructure(InfrastructureFailure::internal(
                        CompilerStage::ProjectBuildAssembly,
                        "source package facade diagnostic has no finalized source owner",
                    ));
                }
            },
            _ => None,
        };
        Self::Diagnostic {
            draft: project_config::project_context_escape(reason, span),
            package_sources,
        }
    }

    pub(crate) fn into_prepared_failure(
        self,
        strings: &mut StringTable,
    ) -> (PreparedFailure, Option<Arc<SourceDatabase>>) {
        let (draft, package_sources) = match self {
            Self::Diagnostic {
                draft,
                package_sources,
            } => (draft, package_sources),
            Self::MissingRootSlots {
                slots,
                entry_source,
            } => {
                let slots = slots
                    .iter()
                    .map(|slot| strings.intern(slot.as_str()))
                    .collect();
                (
                    templates::missing_required_builder_root_slots(
                        slots,
                        Some(SourceSpan::new(entry_source, LocalSpan::source_start())),
                    ),
                    None,
                )
            }
            Self::Infrastructure(error) => return (error.into(), None),
        };
        let failure = PreparedDiagnosticBatch::capture_from_root_string_table(
            DiagnosticBag::from(draft),
            strings,
            None,
            || None,
        )
        .map_or_else(PreparedFailure::from, PreparedFailure::Diagnosed);
        (failure, package_sources)
    }
}
/// WHAT: every lookup for an empty package boundary returns the same immutable map instead of
///       allocating a fresh `Arc<HashMap>` per call.
static EMPTY_GENERATED_NAMES: std::sync::LazyLock<
    Arc<std::collections::HashMap<GeneratedFunctionIdentity, String>>,
> = std::sync::LazyLock::new(|| Arc::new(std::collections::HashMap::new()));

impl ProjectCompilation {
    /// Assemble the success-only project compilation from a completed frontend outcome.
    pub(crate) fn from_frontend(
        frontend: ProjectFrontendCompilation,
    ) -> Result<Self, ProjectAssemblyError> {
        let ProjectFrontendCompilation {
            project,
            source_packages,
            resource_inputs,
            transient_batches: _,
            project_source_database,
            source_root,
        } = frontend;
        let mut compilation = Self::from_successful_boundaries(
            project,
            source_packages,
            resource_inputs,
            source_root,
        )?;
        compilation.project_sources = project_source_database;
        Ok(compilation)
    }

    pub(crate) fn from_successful_boundaries(
        project: CompiledGraphBoundary,
        source_packages: CompletedSourcePackageRegistry,
        resource_inputs: ResourceInputRegistry,
        source_root: PathBuf,
    ) -> Result<Self, ProjectAssemblyError> {
        project.require_all_successful()?;
        resource_inputs.validate()?;
        for package in source_packages.iter() {
            package.boundary.require_all_successful()?;
        }
        let module_at = |module_ref: CompiledModuleRef| -> &Module {
            boundary_module_at(&project, &source_packages, module_ref)
                .expect("module refs were validated during construction")
        };

        let owner_maps = build_execution_owner_maps(&project, &source_packages)?;
        let function_owner_by_origin = &owner_maps.function_owner_by_origin;
        let function_owner_by_private_identity = &owner_maps.function_owner_by_private_identity;
        let project_generated_owners = &owner_maps.project_generated_owners;
        let package_generated_owners = &owner_maps.package_generated_owners;
        let module_owner_by_origin = build_module_owner_by_origin(&project, &source_packages)?;
        validate_source_package_facades(
            &project,
            &source_packages,
            &module_owner_by_origin,
            &owner_maps,
        )?;

        let mut sorted_origins = function_owner_by_origin.keys().cloned().collect::<Vec<_>>();
        sorted_origins.sort();
        let source_function_names = Arc::new(
            sorted_origins
                .into_iter()
                .enumerate()
                .map(|(index, origin)| (origin, format!("__moth_src_fn_{index}")))
                .collect(),
        );
        let mut sorted_private_functions = function_owner_by_private_identity
            .iter()
            .map(|(identity, owner)| (identity.clone(), *owner))
            .collect::<Vec<_>>();
        sorted_private_functions
            .sort_by_key(|(_, (module_ref, function_id))| (*module_ref, function_id.0));
        let module_private_function_names = Arc::new(
            sorted_private_functions
                .into_iter()
                .enumerate()
                .map(|(index, (identity, _))| (identity, format!("__moth_private_fn_{index}")))
                .collect(),
        );

        // Generated symbol names stay globally unique (one JS bundle may mix boundaries) while
        // lookup maps stay keyed by identity within one boundary. Names are assigned in stable
        // generated identity order inside each boundary, with the project boundary first and
        // source packages in stable package-prefix order, so sidecar publication reordering can
        // never change a generated symbol.
        let mut generated_function_names =
            std::collections::HashMap::<GeneratedFunctionIdentity, String>::default();
        let mut package_generated_function_names = FxHashMap::<
            PackageBoundaryId,
            Arc<std::collections::HashMap<GeneratedFunctionIdentity, String>>,
        >::default();
        let mut all_generated_function_names = Vec::new();
        let mut assign_generated_names =
            |owners: &FxHashMap<GeneratedFunctionIdentity, (CompiledModuleRef, FunctionId)>,
             names: &mut std::collections::HashMap<GeneratedFunctionIdentity, String>,
             next_index: &mut usize| {
                let mut sorted = owners
                    .iter()
                    .map(|(identity, owner)| (identity.clone(), *owner))
                    .collect::<Vec<_>>();
                sorted.sort_by(|left, right| left.0.cmp(&right.0));
                for (identity, _) in sorted {
                    let name = format!("__moth_generated_fn_{next_index}");
                    *next_index += 1;
                    names.insert(identity, name.clone());
                    all_generated_function_names.push(name);
                }
            };
        let mut next_generated_index = 0usize;
        assign_generated_names(
            project_generated_owners,
            &mut generated_function_names,
            &mut next_generated_index,
        );
        // Sort by the canonical package instance, not its local alias or publication order.
        let mut sorted_packages = package_generated_owners
            .keys()
            .copied()
            .map(|package_id| {
                let prefix = source_packages
                    .package(package_id)?
                    .package_identity
                    .source_package_key();
                Ok((prefix, package_id))
            })
            .collect::<Result<Vec<_>, InfrastructureFailure>>()?;
        sorted_packages.sort();
        for (_, package_id) in sorted_packages {
            let mut names =
                std::collections::HashMap::<GeneratedFunctionIdentity, String>::default();
            assign_generated_names(
                &package_generated_owners[&package_id],
                &mut names,
                &mut next_generated_index,
            );
            package_generated_function_names.insert(package_id, Arc::new(names));
        }
        let generated_function_names = Arc::new(generated_function_names);
        let all_generated_function_names = Arc::new(all_generated_function_names);

        let mut entries = Vec::new();
        let mut has_typed_content = false;

        // Entry selection resolves the project graph's project-local `@entry.moth` identities
        // through the retained dense mapping. Source-package graphs are never queried as entry
        // sources, so a separately compiled dependency entry never activates here.
        for module_id in project.structure.entry_modules() {
            let module = &project
                .modules
                .artifact(*module_id)?
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::ProjectBuildAssembly,
                        format!(
                            "Project graph entry ModuleId {} has no successful artefact",
                            module_id.index()
                        ),
                    )
                })?
                .module;
            let entry_metadata = module.metadata.require_entry("project entry assembly")?;
            has_typed_content = has_typed_content
                || entry_metadata
                    .const_top_level_fragments
                    .iter()
                    .any(|fragment| matches!(fragment.value, ResolvedConstFragmentValue::Typed(_)));
            if !entry_metadata.missing_required_slots.is_empty() {
                return Err(ProjectAssemblyError::MissingRootSlots {
                    slots: entry_metadata.missing_required_slots.clone(),
                    entry_source: entry_metadata.entry_source,
                });
            }

            let start_function = module
                .executable
                .hir
                .require_start_function("entry assembly")?;
            let root_module_ref = CompiledModuleRef::Project(*module_id);
            let mut roots_by_module =
                FxHashMap::<CompiledModuleRef, FxHashSet<FunctionId>>::default();
            roots_by_module
                .entry(root_module_ref)
                .or_default()
                .insert(start_function);
            let mut pending_modules = VecDeque::from([root_module_ref]);
            let mut reachability_by_module = FxHashMap::default();

            while let Some(reachable_module_ref) = pending_modules.pop_front() {
                let mut roots = roots_by_module[&reachable_module_ref]
                    .iter()
                    .copied()
                    .collect::<Vec<_>>();
                roots.sort_by_key(|function_id| function_id.0);
                let reachable_module = module_at(reachable_module_ref);
                let reachability = collect_reachability_from_function_link_facts(
                    &reachable_module.link_facts.functions,
                    &roots,
                )?;

                for origin in &reachability.reachable_cross_module_functions {
                    let Some((provider_module_ref, provider_function_id)) =
                        function_owner_by_origin.get(origin).copied()
                    else {
                        return Err(InfrastructureFailure::internal(CompilerStage::ProjectBuildAssembly, format!(
                            "Entry assembly could not resolve cross-module function origin {origin:?}"
                        ))
                        .into());
                    };
                    if roots_by_module
                        .entry(provider_module_ref)
                        .or_default()
                        .insert(provider_function_id)
                    {
                        pending_modules.push_back(provider_module_ref);
                    }
                }

                for identity in &reachability.reachable_module_private_functions {
                    let Some((provider_module_ref, provider_function_id)) =
                        function_owner_by_private_identity.get(identity).copied()
                    else {
                        return Err(InfrastructureFailure::internal(CompilerStage::ProjectBuildAssembly, format!(
                            "Entry assembly could not resolve module-private function identity {identity:?}"
                        ))
                        .into());
                    };
                    if roots_by_module
                        .entry(provider_module_ref)
                        .or_default()
                        .insert(provider_function_id)
                    {
                        pending_modules.push_back(provider_module_ref);
                    }
                }

                for identity in &reachability.reachable_generated_functions {
                    let Some((generated_module_ref, generated_function_id)) = generated_owner_for(
                        project_generated_owners,
                        package_generated_owners,
                        reachable_module_ref,
                        identity,
                    )
                    .copied() else {
                        return Err(InfrastructureFailure::internal(CompilerStage::ProjectBuildAssembly, format!(
                            "Entry assembly could not resolve generated function identity {identity:?} in its calling boundary"
                        ))
                        .into());
                    };
                    if roots_by_module
                        .entry(generated_module_ref)
                        .or_default()
                        .insert(generated_function_id)
                    {
                        pending_modules.push_back(generated_module_ref);
                    }
                }

                reachability_by_module.insert(reachable_module_ref, reachability);
            }

            let reachability =
                reachability_by_module
                    .remove(&root_module_ref)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::ProjectBuildAssembly,
                            "Entry assembly lost its root module reachability",
                        )
                    })?;
            let mut linked_modules = reachability_by_module
                .into_iter()
                .map(|(module_ref, reachability)| LinkedModuleAssembly {
                    module_ref,
                    reachability,
                })
                .collect::<Vec<_>>();
            linked_modules.sort_by_key(|linked| linked.module_ref);
            let mut resource_union = ResourceOriginUnion::for_entry();
            append_entry_module_resources(&mut resource_union, module, &reachability, None)?;
            for linked in &linked_modules {
                let generated_source_owner = generated_source_owner_for_module_ref(
                    &project,
                    &source_packages,
                    linked.module_ref,
                )?;
                let authored_source_domain = match generated_source_owner {
                    Some(donor) => donor.domain(),
                    None => {
                        boundary_source_domain_for_module_ref(&source_packages, linked.module_ref)
                    }
                };
                append_reachable_resource_uses(
                    &mut resource_union,
                    module_at(linked.module_ref),
                    &linked.reachability,
                    authored_source_domain,
                )?;
            }

            let mut external_imports = Vec::new();
            for (reachable_module, module_reachability) in std::iter::once((module, &reachability))
                .chain(
                    linked_modules
                        .iter()
                        .map(|linked| (module_at(linked.module_ref), &linked.reachability)),
                )
            {
                let reachable_package_ids = collect_reachable_external_package_ids(
                    module_reachability,
                    reachable_module
                        .link_facts
                        .external_package_registry
                        .as_ref(),
                )?;
                external_imports.extend(
                    reachable_module
                        .link_facts
                        .external_import_candidates
                        .iter()
                        .filter(|external_import| {
                            reachable_package_ids.contains(&external_import.package_id)
                        })
                        .cloned(),
                );
            }

            entries.push(EntryAssembly {
                module_ref: root_module_ref,
                reachability,
                resource_union,
                external_imports,
                linked_modules,
            });
        }

        let package_assembly = assemble_project_package(
            &project,
            &source_packages,
            &module_owner_by_origin,
            &owner_maps,
        )?;

        Ok(Self {
            project,
            source_packages,
            entries,
            schema_owners: if has_typed_content {
                module_owner_by_origin
            } else {
                FxHashMap::default()
            },
            project_sources: None,
            package_assembly,
            source_root,
            source_function_names,
            module_private_function_names,
            generated_function_names,
            package_generated_function_names,
            all_generated_function_names,
            resource_inputs,
        })
    }

    /// Iterate every successful module view in deterministic order.
    ///
    /// Project modules (base artefacts then generated sidecars) come first, then each source
    /// package boundary in package order. Builders read only the executable/link/metadata lanes;
    /// the retained boundaries own the immutable interfaces and dense identity mapping.
    #[cfg(test)]
    pub(crate) fn modules(&self) -> impl Iterator<Item = &Module> + '_ {
        self.project.successful_module_views().chain(
            self.source_packages
                .iter()
                .flat_map(|package| package.boundary.successful_module_views()),
        )
    }

    /// Iterate project and source-package facade artefacts in their owning boundary's module
    /// order. Generated sidecars are executable-only and publish no facade.
    #[cfg(test)]
    pub(crate) fn facade_artefacts(
        &self,
    ) -> impl Iterator<Item = (Option<&str>, &CompiledModuleArtifact)> + '_ {
        self.project
            .successful_artefacts_in_module_id_order()
            .map(|artefact| (None, artefact))
            .chain(self.source_packages.iter().flat_map(|package| {
                package
                    .boundary
                    .successful_artefacts_in_module_id_order()
                    .map(|artefact| (Some(package.package_prefix()), artefact))
            }))
    }

    /// Number of successful module views (base artefacts plus generated sidecars).
    #[cfg(test)]
    pub(crate) fn module_count(&self) -> usize {
        self.modules().count()
    }

    /// Number of selected executable entry assemblies.
    ///
    /// A project with only a package surface has no entry, so builders that produce
    /// executable output enforce their own entry requirement.
    pub(crate) fn entry_count(&self) -> usize {
        self.entries.len()
    }

    fn module_at(&self, module_ref: CompiledModuleRef) -> &Module {
        boundary_module_at(&self.project, &self.source_packages, module_ref)
            .expect("module refs were validated during construction")
    }

    /// A type is visible only through a closed public interface. Shared helpers can occur in
    /// either surface, but a root-specific declaration never crosses to its sibling facade.
    pub(crate) fn static_schema(
        &self,
        origin: &OriginTypeId,
    ) -> Option<(&PublicCustomSemantics, Option<&StablePackageIdentity>)> {
        let module = origin.module_origin();
        let owner = *self.schema_owners.get(module)?;
        let artefact = match owner {
            CompiledModuleRef::Project(id) => self.project.modules.artifact(id),
            CompiledModuleRef::SourcePackage {
                package_id,
                module_id,
            } => self
                .source_packages
                .package(package_id)
                .expect("validated package owner")
                .boundary
                .modules
                .artifact(module_id),
            CompiledModuleRef::GeneratedProject(_)
            | CompiledModuleRef::GeneratedSourcePackage { .. } => return None,
        }
        .expect("validated module owner")?;
        let key = OriginDeclarationId::Type(origin.clone());
        [
            artefact.normal_interface.as_ref(),
            artefact.support_interface.as_ref(),
        ]
        .into_iter()
        .flatten()
        .filter(|surface| {
            module.role() == ModuleRootRole::Shared || surface.module_origin == *module
        })
        .find_map(|surface| match &surface.declaration(&key)?.semantics {
            PublicDeclarationSemantics::Custom(schema) => Some((
                schema,
                boundary_source_domain_for_module_ref(&self.source_packages, owner),
            )),
            _ => None,
        })
    }

    /// A source ID belongs to exactly one database. Never retry a missing package site
    /// against a numerically equal project source.
    pub(crate) fn content_sources(
        &self,
        owner: Option<&StablePackageIdentity>,
    ) -> Option<&SourceDatabase> {
        match owner {
            None => self.project_sources.as_deref(),
            Some(package) if Some(package) == self.project.structure.stable_package_identity() => {
                self.project_sources.as_deref()
            }
            Some(package) => self
                .source_packages
                .source_database(self.source_packages.by_identity(package)?)
                .map(Arc::as_ref),
        }
    }

    /// Borrow just the selected roots in assembly order. Static content readers need neither
    /// the linked-module vectors nor the executable name maps in a backend entry view.
    pub(crate) fn entry_metadata(
        &self,
    ) -> impl ExactSizeIterator<Item = &EntryRootMetadata> + DoubleEndedIterator {
        self.entries.iter().map(|entry| {
            self.module_at(entry.module_ref)
                .metadata
                .entry
                .as_ref()
                .unwrap_or_else(|| {
                    crate::compiler_bug!(
                        CompilerStage::ProjectBuildAssembly,
                        "an assembled entry lost its validated root metadata"
                    )
                })
        })
    }

    /// Resolve every entry through this compilation's own module store.
    ///
    /// Returning an owner-bound view prevents an assembly from one compilation being resolved
    /// against another compilation's same-index module.
    pub(crate) fn entries(&self) -> Vec<ProjectEntry<'_>> {
        let mut entries = Vec::with_capacity(self.entries.len());

        for entry in &self.entries {
            let module = self.module_at(entry.module_ref);
            entries.push(ProjectEntry {
                resource_union: &entry.resource_union,
                module,
                source_domain: None,
                reachability: &entry.reachability,
                external_imports: &entry.external_imports,
                linked_modules: entry
                    .linked_modules
                    .iter()
                    .map(|linked| ProjectLinkedModule {
                        module: self.module_at(linked.module_ref),
                        source_domain: boundary_source_domain_for_module_ref(
                            &self.source_packages,
                            linked.module_ref,
                        ),
                        generated_source_owner: generated_source_owner_for_module_ref(
                            &self.project,
                            &self.source_packages,
                            linked.module_ref,
                        )
                        .expect("module refs were validated during construction"),
                        reachability: &linked.reachability,

                        generated_function_names: self
                            .generated_function_names_for(linked.module_ref),
                    })
                    .collect(),
                source_function_names: Arc::clone(&self.source_function_names),
                module_private_function_names: Arc::clone(&self.module_private_function_names),
                generated_function_names: Arc::clone(&self.generated_function_names),
                all_generated_function_names: Arc::clone(&self.all_generated_function_names),
            });
        }

        entries
    }

    /// Move the build-only resource registry into the output-emission owner.
    ///
    /// Entry views borrow the compilation's graph, so emission takes the registry only after
    /// callers finish consuming those views.
    pub(crate) fn take_resource_inputs(&mut self) -> ResourceInputRegistry {
        std::mem::take(&mut self.resource_inputs)
    }

    pub(crate) fn package_assembly(&self) -> Option<&PackageAssembly> {
        self.package_assembly.as_ref()
    }

    /// Canonical source root the frontend compiled.
    ///
    /// Builders report project-level failures against this root instead of resolving the command
    /// spelling again.
    pub(crate) fn source_root(&self) -> &Path {
        &self.source_root
    }

    /// The generated symbol lookup map for one module's owning boundary.
    fn generated_function_names_for(
        &self,
        module_ref: CompiledModuleRef,
    ) -> Arc<std::collections::HashMap<GeneratedFunctionIdentity, String>> {
        match module_ref {
            CompiledModuleRef::Project(_) | CompiledModuleRef::GeneratedProject(_) => {
                Arc::clone(&self.generated_function_names)
            }
            CompiledModuleRef::SourcePackage { package_id, .. }
            | CompiledModuleRef::GeneratedSourcePackage { package_id, .. } => self
                .package_generated_function_names
                .get(&package_id)
                .cloned()
                .unwrap_or_else(|| Arc::clone(&EMPTY_GENERATED_NAMES)),
        }
    }
}
struct ExecutionOwnerMaps {
    function_owner_by_origin: FxHashMap<OriginFunctionId, (CompiledModuleRef, FunctionId)>,
    function_owner_by_private_identity:
        FxHashMap<ModulePrivateExecutableIdentity, (CompiledModuleRef, FunctionId)>,
    project_generated_owners: FxHashMap<GeneratedFunctionIdentity, (CompiledModuleRef, FunctionId)>,
    package_generated_owners: FxHashMap<
        PackageBoundaryId,
        FxHashMap<GeneratedFunctionIdentity, (CompiledModuleRef, FunctionId)>,
    >,
}

fn build_execution_owner_maps(
    project: &CompiledGraphBoundary,
    source_packages: &CompletedSourcePackageRegistry,
) -> Result<ExecutionOwnerMaps, InfrastructureFailure> {
    let module_views = compilation_module_views(project, source_packages)?;
    let mut function_owner_by_origin = FxHashMap::default();
    let mut function_owner_by_private_identity = FxHashMap::default();
    let mut project_generated_owners = FxHashMap::default();
    let mut package_generated_owners = FxHashMap::<
        PackageBoundaryId,
        FxHashMap<GeneratedFunctionIdentity, (CompiledModuleRef, FunctionId)>,
    >::default();

    for (module_ref, module) in module_views {
        for (origin, function_id) in &module.executable.hir.function_ids_by_origin {
            if function_owner_by_origin
                .insert(origin.clone(), (module_ref, *function_id))
                .is_some()
            {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::ProjectBuildAssembly,
                    format!(
                        "Project compilation contains duplicate source function origin {origin:?}"
                    ),
                ));
            }
        }
        for (origin, function_id) in &module.executable.hir.function_ids_by_private_origin {
            if function_owner_by_private_identity
                .insert(origin.clone(), (module_ref, *function_id))
                .is_some()
            {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::ProjectBuildAssembly,
                    format!(
                        "Project compilation contains duplicate private function origin {origin:?}"
                    ),
                ));
            }
        }
        for (identity, function_id) in &module.executable.hir.function_ids_by_generated {
            let owner = (module_ref, *function_id);
            match module_ref {
                CompiledModuleRef::GeneratedProject(_) => {
                    if project_generated_owners
                        .insert(identity.clone(), owner)
                        .is_some()
                    {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::ProjectBuildAssembly,
                            format!(
                                "Project boundary contains duplicate generated function identity {identity:?}"
                            ),
                        ));
                    }
                }
                CompiledModuleRef::GeneratedSourcePackage { package_id, .. } => {
                    if package_generated_owners
                        .entry(package_id)
                        .or_default()
                        .insert(identity.clone(), owner)
                        .is_some()
                    {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::ProjectBuildAssembly,
                            format!(
                                "Source package @{} contains duplicate generated function identity {identity:?}",
                                source_packages.package(package_id)?.package_prefix()
                            ),
                        ));
                    }
                }
                CompiledModuleRef::Project(_) | CompiledModuleRef::SourcePackage { .. } => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::ProjectBuildAssembly,
                        format!(
                            "Base module {module_ref:?} owns generated function identity {identity:?}"
                        ),
                    ));
                }
            }
        }
    }

    Ok(ExecutionOwnerMaps {
        function_owner_by_origin,
        function_owner_by_private_identity,
        project_generated_owners,
        package_generated_owners,
    })
}

fn collect_reachable_external_package_ids(
    reachability: &HirReachability,
    registry: &ExternalPackageRegistry,
) -> Result<FxHashSet<ExternalPackageId>, InfrastructureFailure> {
    let mut package_ids = FxHashSet::default();

    for function_id in &reachability.reachable_external_functions {
        let package_id = registry
            .resolve_function_package_id(*function_id)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ProjectBuildAssembly,
                    format!("Reachable external function {function_id:?} has no owning package"),
                )
            })?;
        package_ids.insert(package_id);
    }

    Ok(package_ids)
}

/// Resolve one dense module reference through the owning boundary's retained store.
///
/// Construction validates every reference, so a missing artefact or sidecar here is a proven
/// internal invariant rather than a user-facing failure.
fn boundary_module_at<'a>(
    project: &'a CompiledGraphBoundary,
    source_packages: &'a CompletedSourcePackageRegistry,
    module_ref: CompiledModuleRef,
) -> Result<&'a Module, InfrastructureFailure> {
    match module_ref {
        CompiledModuleRef::Project(module_id) => Ok(&project
            .modules
            .artifact(module_id)?
            .unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "Project module ref {} references a non-successful slot",
                    module_id.index()
                )
            })
            .module),
        CompiledModuleRef::SourcePackage {
            package_id,
            module_id,
        } => Ok(&source_packages
            .package(package_id)?
            .boundary
            .modules
            .artifact(module_id)?
            .unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "Source-package module ref {} references a non-successful slot",
                    module_id.index()
                )
            })
            .module),
        CompiledModuleRef::GeneratedProject(sidecar_index) => {
            Ok(&project.generated.sidecar_at(sidecar_index)?.module)
        }
        CompiledModuleRef::GeneratedSourcePackage {
            package_id,
            sidecar_index,
        } => Ok(&source_packages
            .package(package_id)?
            .boundary
            .generated
            .sidecar_at(sidecar_index)?
            .module),
    }
}

/// Resolve a published interface for a base module reference.
///
/// Generated sidecars intentionally have no public-interface lane; package selection starts from
/// base export bindings and only reaches sidecars through their paired module/link facts.
fn boundary_interface_at<'a>(
    project: &'a CompiledGraphBoundary,
    source_packages: &'a CompletedSourcePackageRegistry,
    module_ref: CompiledModuleRef,
    surface: ModuleRootRole,
) -> Result<&'a PublicSemanticInterface, InfrastructureFailure> {
    match module_ref {
        CompiledModuleRef::Project(module_id) => project
            .modules
            .interface_for_surface(module_id, surface)?
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ProjectBuildAssembly,
                    format!(
                        "Project module ref {} has no published {surface:?} interface",
                        module_id.index()
                    ),
                )
            }),
        CompiledModuleRef::SourcePackage {
            package_id,
            module_id,
        } => source_packages
            .package(package_id)?
            .boundary
            .modules
            .interface_for_surface(module_id, surface)?
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ProjectBuildAssembly,
                    format!(
                        "Source-package module ref {} has no published {surface:?} interface",
                        module_id.index()
                    ),
                )
            }),
        CompiledModuleRef::GeneratedProject(_)
        | CompiledModuleRef::GeneratedSourcePackage { .. } => Err(InfrastructureFailure::internal(
            CompilerStage::ProjectBuildAssembly,
            format!("Generated module ref {module_ref:?} has no published public interface"),
        )),
    }
}

/// Resolve one generated identity only inside the boundary that made the call.
///
/// WHAT: generated sidecars are owned by their consuming boundary, so a module can address only
///       the generated targets its own boundary materialised.
/// WHY: equal generated identities may exist in unrelated boundaries; identity alone cannot
///       select an owner during entry assembly.
fn generated_owner_for<'a>(
    project_owners: &'a FxHashMap<GeneratedFunctionIdentity, (CompiledModuleRef, FunctionId)>,
    package_owners: &'a FxHashMap<
        PackageBoundaryId,
        FxHashMap<GeneratedFunctionIdentity, (CompiledModuleRef, FunctionId)>,
    >,
    calling_module: CompiledModuleRef,
    identity: &GeneratedFunctionIdentity,
) -> Option<&'a (CompiledModuleRef, FunctionId)> {
    match calling_module {
        CompiledModuleRef::Project(_) | CompiledModuleRef::GeneratedProject(_) => {
            project_owners.get(identity)
        }
        CompiledModuleRef::SourcePackage { package_id, .. }
        | CompiledModuleRef::GeneratedSourcePackage { package_id, .. } => package_owners
            .get(&package_id)
            .and_then(|owners| owners.get(identity)),
    }
}

fn boundary_source_domain_for_module_ref(
    source_packages: &CompletedSourcePackageRegistry,
    module_ref: CompiledModuleRef,
) -> Option<&StablePackageIdentity> {
    match module_ref {
        CompiledModuleRef::Project(_) | CompiledModuleRef::GeneratedProject(_) => None,
        CompiledModuleRef::SourcePackage { package_id, .. }
        | CompiledModuleRef::GeneratedSourcePackage { package_id, .. } => Some(
            &source_packages
                .package(package_id)
                .expect("validated linked module must reference a retained source package")
                .package_identity,
        ),
    }
}

fn generated_source_owner_for_module_ref<'a>(
    project: &'a CompiledGraphBoundary,
    source_packages: &'a CompletedSourcePackageRegistry,
    module_ref: CompiledModuleRef,
) -> Result<Option<&'a FrozenIdentityHandle>, InfrastructureFailure> {
    let sidecar = match module_ref {
        CompiledModuleRef::GeneratedProject(index) => project.generated.sidecar_at(index)?,
        CompiledModuleRef::GeneratedSourcePackage {
            package_id,
            sidecar_index,
        } => source_packages
            .package(package_id)?
            .boundary
            .generated
            .sidecar_at(sidecar_index)?,
        CompiledModuleRef::Project(_) | CompiledModuleRef::SourcePackage { .. } => return Ok(None),
    };
    Ok(Some(sidecar.source_owner()))
}

/// Build-owned activation record for one compiled module's dormant root work.
///
/// The dense module ref is private to the owning `ProjectCompilation`; backends receive only the
/// owner-bound entry view returned by `ProjectCompilation::entries`.
pub(crate) struct EntryAssembly {
    module_ref: CompiledModuleRef,
    reachability: HirReachability,
    resource_union: ResourceOriginUnion,
    external_imports: Vec<ModuleExternalImport>,
    linked_modules: Vec<LinkedModuleAssembly>,
}

pub(crate) struct LinkedModuleAssembly {
    module_ref: CompiledModuleRef,
    reachability: HirReachability,
}

/// Assemble the optional project package facade from its externally visible export surface.
///
/// The facade has no implicit entry. Exported concrete functions and receiver methods seed
/// reachability in their owning base modules; exported constants/defaults select descendant
/// interfaces without making their dormant roots executable. Every generated module reached by
/// those link facts remains paired with the sidecar module that owns its resource table.
fn assemble_project_package(
    project: &CompiledGraphBoundary,
    source_packages: &CompletedSourcePackageRegistry,
    module_owner_by_origin: &FxHashMap<StableModuleOriginIdentity, CompiledModuleRef>,
    execution_owners: &ExecutionOwnerMaps,
) -> Result<Option<PackageAssembly>, ProjectAssemblyError> {
    let Some((facade_module_ref, facade_surface, selected_base_modules, reachability_by_module)) =
        plan_project_package_facade(
            project,
            source_packages,
            module_owner_by_origin,
            execution_owners,
        )?
    else {
        return Ok(None);
    };
    let facade_interface =
        boundary_interface_at(project, source_packages, facade_module_ref, facade_surface)?;

    let facade_module = boundary_module_at(project, source_packages, facade_module_ref)?;
    let facade_reachability = reachability_by_module
        .get(&facade_module_ref)
        .cloned()
        .unwrap_or_default();
    let mut linked_modules = reachability_by_module
        .into_iter()
        .filter(|(module_ref, _)| *module_ref != facade_module_ref)
        .map(|(module_ref, reachability)| LinkedModuleAssembly {
            module_ref,
            reachability,
        })
        .collect::<Vec<_>>();
    linked_modules.sort_by_key(|linked| linked.module_ref);

    let mut selected_modules = selected_base_modules
        .into_iter()
        .filter(|module_ref| *module_ref != facade_module_ref)
        .collect::<Vec<_>>();
    selected_modules.sort();

    let mut resource_union = ResourceOriginUnion::new();
    append_exported_interface_resources(&mut resource_union, facade_interface)?;
    append_reachable_resource_uses(
        &mut resource_union,
        facade_module,
        &facade_reachability,
        None,
    )?;
    for linked in &linked_modules {
        append_reachable_resource_uses(
            &mut resource_union,
            boundary_module_at(project, source_packages, linked.module_ref)?,
            &linked.reachability,
            None,
        )?;
    }

    Ok(Some(PackageAssembly {
        facade_module_ref,
        facade_surface,
        facade_reachability,
        selected_modules,
        linked_modules,
        resource_union,
    }))
}

fn add_package_function_root(
    roots_by_module: &mut FxHashMap<CompiledModuleRef, FxHashSet<FunctionId>>,
    function_owner_by_origin: &FxHashMap<OriginFunctionId, (CompiledModuleRef, FunctionId)>,
    origin: &OriginFunctionId,
    label: &str,
) -> Result<(), InfrastructureFailure> {
    let Some((module_ref, function_id)) = function_owner_by_origin.get(origin).copied() else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::ProjectBuildAssembly,
            format!("{label} could not resolve exported function origin {origin:?}"),
        ));
    };
    roots_by_module
        .entry(module_ref)
        .or_default()
        .insert(function_id);
    Ok(())
}
fn add_package_receiver_method_roots(
    roots_by_module: &mut FxHashMap<CompiledModuleRef, FxHashSet<FunctionId>>,
    function_owner_by_origin: &FxHashMap<OriginFunctionId, (CompiledModuleRef, FunctionId)>,
    declaration: Option<&crate::compiler_frontend::public_interface::PublicDeclarationRecord>,
    label: &str,
) -> Result<(), InfrastructureFailure> {
    let Some(declaration) = declaration else {
        return Ok(());
    };
    let methods = match &declaration.semantics {
        PublicDeclarationSemantics::Custom(custom) => &custom.receiver_methods,
        _ => return Ok(()),
    };
    for method in methods {
        if !method.has_concrete_runtime_body() {
            continue;
        }
        add_package_function_root(
            roots_by_module,
            function_owner_by_origin,
            &method.method_origin,
            label,
        )?;
    }
    Ok(())
}
struct FacadeRootPlan {
    selected_base_modules: FxHashSet<CompiledModuleRef>,
    roots_by_module: FxHashMap<CompiledModuleRef, FxHashSet<FunctionId>>,
}
type FacadeReachabilityByModule = FxHashMap<CompiledModuleRef, HirReachability>;
type SyntheticProjectContextPlan = (
    CompiledModuleRef,
    ModuleRootRole,
    FxHashSet<CompiledModuleRef>,
    FacadeReachabilityByModule,
);

fn plan_facade_roots(
    facade_module_ref: CompiledModuleRef,
    facade_interface: &PublicSemanticInterface,
    module_owner_by_origin: &FxHashMap<StableModuleOriginIdentity, CompiledModuleRef>,
    function_owner_by_origin: &FxHashMap<OriginFunctionId, (CompiledModuleRef, FunctionId)>,
    label: &str,
) -> Result<FacadeRootPlan, InfrastructureFailure> {
    let mut selected_base_modules = FxHashSet::default();
    selected_base_modules.insert(facade_module_ref);
    let mut roots_by_module = FxHashMap::<CompiledModuleRef, FxHashSet<FunctionId>>::default();

    for binding in &facade_interface.export_bindings {
        let module_ref = module_owner_by_origin
            .get(binding.origin().module_origin())
            .copied()
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ProjectBuildAssembly,
                    format!(
                        "{label} export {:?} has no owning compiled module",
                        binding.origin()
                    ),
                )
            })?;
        selected_base_modules.insert(module_ref);

        let declaration = facade_interface.declaration(binding.origin());
        match binding.origin() {
            OriginDeclarationId::Function(origin) => {
                let Some(PublicDeclarationRecord {
                    semantics: PublicDeclarationSemantics::Function(function),
                    ..
                }) = declaration
                else {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::ProjectBuildAssembly,
                        format!(
                            "{label} export {:?} has no published function declaration",
                            binding.origin()
                        ),
                    ));
                };
                // Only a concrete runtime function owns executable work. A generic template is
                // materialised per consumer and a compile-time function has no runtime body, so
                // neither seeds facade reachability.
                if matches!(function.category, PublicFunctionCategory::ConcreteLocal)
                    && function.evaluation.has_runtime_body()
                {
                    add_package_function_root(
                        &mut roots_by_module,
                        function_owner_by_origin,
                        origin,
                        label,
                    )?;
                }
            }
            OriginDeclarationId::Type(_) => {
                add_package_receiver_method_roots(
                    &mut roots_by_module,
                    function_owner_by_origin,
                    declaration,
                    label,
                )?;
            }
            OriginDeclarationId::Constant(_) | OriginDeclarationId::Trait(_) => {}
        }
    }

    // A public nominal declaration can carry receiver methods selected through a signature even
    // when its type name is not itself an exported binding. Those methods are executable facade
    // roots, while unselected descendant-interface exports remain outside the closed surface.
    for declaration in &facade_interface.declarations {
        if matches!(&declaration.origin, OriginDeclarationId::Type(_)) {
            add_package_receiver_method_roots(
                &mut roots_by_module,
                function_owner_by_origin,
                Some(declaration),
                label,
            )?;
        }
    }

    Ok(FacadeRootPlan {
        selected_base_modules,
        roots_by_module,
    })
}
fn plan_project_package_facade(
    project: &CompiledGraphBoundary,
    source_packages: &CompletedSourcePackageRegistry,
    module_owner_by_origin: &FxHashMap<StableModuleOriginIdentity, CompiledModuleRef>,
    execution_owners: &ExecutionOwnerMaps,
) -> Result<Option<SyntheticProjectContextPlan>, ProjectAssemblyError> {
    let Some((facade_module_id, facade_surface)) =
        project.structure.project_package_surface_with_role()
    else {
        return Ok(None);
    };
    let facade_module_ref = CompiledModuleRef::Project(facade_module_id);
    let facade_interface =
        boundary_interface_at(project, source_packages, facade_module_ref, facade_surface)?;
    validate_facade_declaration_provenance(facade_interface, None, source_packages)?;
    let FacadeRootPlan {
        selected_base_modules,
        roots_by_module,
    } = plan_facade_roots(
        facade_module_ref,
        facade_interface,
        module_owner_by_origin,
        &execution_owners.function_owner_by_origin,
        "Project package",
    )?;
    let reachability_by_module = collect_facade_reachability(
        roots_by_module,
        project,
        source_packages,
        execution_owners,
        "Project package",
    )?;

    Ok(Some((
        facade_module_ref,
        facade_surface,
        selected_base_modules,
        reachability_by_module,
    )))
}
fn collect_facade_reachability(
    mut roots_by_module: FxHashMap<CompiledModuleRef, FxHashSet<FunctionId>>,
    project: &CompiledGraphBoundary,
    source_packages: &CompletedSourcePackageRegistry,
    execution_owners: &ExecutionOwnerMaps,
    label: &str,
) -> Result<FacadeReachabilityByModule, ProjectAssemblyError> {
    let mut pending_modules = roots_by_module.keys().copied().collect::<Vec<_>>();
    pending_modules.sort();
    let mut pending_modules = VecDeque::from(pending_modules);
    let mut reachability_by_module = FxHashMap::default();

    while let Some(reachable_module_ref) = pending_modules.pop_front() {
        let mut roots = roots_by_module
            .get(&reachable_module_ref)
            .into_iter()
            .flat_map(|roots| roots.iter().copied())
            .collect::<Vec<_>>();
        roots.sort_by_key(|function_id| function_id.0);
        let reachable_module = boundary_module_at(project, source_packages, reachable_module_ref)?;
        let reachability = collect_reachability_from_function_link_facts(
            &reachable_module.link_facts.functions,
            &roots,
        )?;
        if let Some(offending_function) = reachability.first_project_context_function() {
            let generated_source_package = |owner: Option<&StablePackageIdentity>| {
                if owner == project.structure.stable_package_identity() {
                    return Ok(None);
                }
                owner
                    .and_then(|identity| source_packages.by_identity(identity))
                    .map(Some)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::ProjectBuildAssembly,
                            "generated facade diagnostic has no matching source boundary",
                        )
                    })
            };
            let package_id = match generated_source_owner_for_module_ref(
                project,
                source_packages,
                reachable_module_ref,
            )? {
                Some(donor) => generated_source_package(donor.domain())?,
                None => match reachable_module_ref {
                    CompiledModuleRef::SourcePackage { package_id, .. } => Some(package_id),
                    _ => None,
                },
            };
            return Err(ProjectAssemblyError::project_context_escape(
                ProjectContextEscapeReason::ReachableExecutable,
                offending_function.declaration_span(),
                package_id,
                source_packages,
            ));
        }

        for origin in &reachability.reachable_cross_module_functions {
            let Some((provider_module_ref, provider_function_id)) = execution_owners
                .function_owner_by_origin
                .get(origin)
                .copied()
            else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::ProjectBuildAssembly,
                    format!("{label} could not resolve cross-module function origin {origin:?}"),
                )
                .into());
            };
            if roots_by_module
                .entry(provider_module_ref)
                .or_default()
                .insert(provider_function_id)
            {
                pending_modules.push_back(provider_module_ref);
            }
        }

        for identity in &reachability.reachable_module_private_functions {
            let Some((provider_module_ref, provider_function_id)) = execution_owners
                .function_owner_by_private_identity
                .get(identity)
                .copied()
            else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::ProjectBuildAssembly,
                    format!(
                        "{label} could not resolve module-private function identity {identity:?}"
                    ),
                )
                .into());
            };
            if roots_by_module
                .entry(provider_module_ref)
                .or_default()
                .insert(provider_function_id)
            {
                pending_modules.push_back(provider_module_ref);
            }
        }

        for identity in &reachability.reachable_generated_functions {
            let Some((generated_module_ref, generated_function_id)) = generated_owner_for(
                &execution_owners.project_generated_owners,
                &execution_owners.package_generated_owners,
                reachable_module_ref,
                identity,
            )
            .copied() else {
                return Err(InfrastructureFailure::internal(CompilerStage::ProjectBuildAssembly, format!(
                    "{label} could not resolve generated function identity {identity:?} in its calling boundary"
                ))
                .into());
            };
            if roots_by_module
                .entry(generated_module_ref)
                .or_default()
                .insert(generated_function_id)
            {
                pending_modules.push_back(generated_module_ref);
            }
        }

        reachability_by_module.insert(reachable_module_ref, reachability);
    }

    Ok(reachability_by_module)
}

fn validate_facade_declaration_provenance(
    facade_interface: &PublicSemanticInterface,
    package_id: Option<PackageBoundaryId>,
    source_packages: &CompletedSourcePackageRegistry,
) -> Result<(), ProjectAssemblyError> {
    for declaration in &facade_interface.declarations {
        if declaration
            .synthetic_interface_provenance
            .contains_class(SyntheticInterfaceClass::ProjectContext)
        {
            let span = facade_interface
                .export_bindings
                .iter()
                .find(|binding| binding.origin() == &declaration.origin)
                .and_then(|binding| {
                    facade_interface
                        .export_diagnostic_provenance
                        .iter()
                        .find(|provenance| {
                            provenance.route == *binding.route()
                                && provenance.public_name == binding.public_name()
                        })
                        .and_then(|provenance| provenance.span)
                });
            return Err(ProjectAssemblyError::project_context_escape(
                ProjectContextEscapeReason::ExportedDeclaration,
                span,
                package_id,
                source_packages,
            ));
        }
    }
    Ok(())
}

fn build_module_owner_by_origin(
    project: &CompiledGraphBoundary,
    source_packages: &CompletedSourcePackageRegistry,
) -> Result<FxHashMap<StableModuleOriginIdentity, CompiledModuleRef>, InfrastructureFailure> {
    let mut module_owner_by_origin =
        FxHashMap::<StableModuleOriginIdentity, CompiledModuleRef>::default();
    for node in project.structure.nodes() {
        let module_ref = CompiledModuleRef::Project(node.module_id());
        for origin in [
            Some(node.stable_origin()),
            Some(node.shared_origin()),
            node.surface_origin(ModuleRootRole::Normal),
            node.surface_origin(ModuleRootRole::Support),
        ]
        .into_iter()
        .flatten()
        {
            if module_owner_by_origin
                .insert(origin.clone(), module_ref)
                .is_some_and(|existing| existing != module_ref)
            {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::ProjectBuildAssembly,
                    format!(
                        "Project package assembly found duplicate project module origin {:?}",
                        origin
                    ),
                ));
            }
        }
    }
    for (package_index, package) in source_packages.iter().enumerate() {
        let package_id = PackageBoundaryId::from_index(package_index);
        for node in package.boundary.structure.nodes() {
            let module_ref = CompiledModuleRef::SourcePackage {
                package_id,
                module_id: node.module_id(),
            };
            for origin in [
                Some(node.stable_origin()),
                Some(node.shared_origin()),
                node.surface_origin(ModuleRootRole::Normal),
                node.surface_origin(ModuleRootRole::Support),
            ]
            .into_iter()
            .flatten()
            {
                if module_owner_by_origin
                    .insert(origin.clone(), module_ref)
                    .is_some_and(|existing| existing != module_ref)
                {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::ProjectBuildAssembly,
                        format!(
                            "Project package assembly found duplicate module origin {:?}",
                            origin
                        ),
                    ));
                }
            }
        }
    }
    Ok(module_owner_by_origin)
}
fn validate_source_package_facades(
    project: &CompiledGraphBoundary,
    source_packages: &CompletedSourcePackageRegistry,
    module_owner_by_origin: &FxHashMap<StableModuleOriginIdentity, CompiledModuleRef>,
    execution_owners: &ExecutionOwnerMaps,
) -> Result<(), ProjectAssemblyError> {
    for (package_index, package) in source_packages.iter().enumerate() {
        let package_id = PackageBoundaryId::from_index(package_index);
        let facade_module_ref = CompiledModuleRef::SourcePackage {
            package_id,
            module_id: package.root_module_id,
        };
        let facade_interface = package.root_interface()?;
        let label = format!("Source package @{} facade", package.package_prefix());
        validate_facade_declaration_provenance(
            facade_interface,
            Some(package_id),
            source_packages,
        )?;
        let FacadeRootPlan {
            roots_by_module, ..
        } = plan_facade_roots(
            facade_module_ref,
            facade_interface,
            module_owner_by_origin,
            &execution_owners.function_owner_by_origin,
            &label,
        )?;
        collect_facade_reachability(
            roots_by_module,
            project,
            source_packages,
            execution_owners,
            &label,
        )?;
    }
    Ok(())
}
/// Validate facade declaration provenance and executable reachability before `check` renders.
///
/// `ProjectCompilation` performs this proof while assembling the success-only build payload.
/// `check` keeps its frontend payload instead, so it must run the same facade-only validation
/// without constructing entry or output assemblies.
pub(crate) fn validate_frontend_facade_boundaries(
    frontend: &ProjectFrontendCompilation,
) -> Result<(), ProjectAssemblyError> {
    if frontend.has_diagnosed_or_blocked() {
        return Ok(());
    }

    let owner_maps = build_execution_owner_maps(&frontend.project, &frontend.source_packages)?;
    let module_owner_by_origin =
        build_module_owner_by_origin(&frontend.project, &frontend.source_packages)?;
    validate_source_package_facades(
        &frontend.project,
        &frontend.source_packages,
        &module_owner_by_origin,
        &owner_maps,
    )?;
    let _ = plan_project_package_facade(
        &frontend.project,
        &frontend.source_packages,
        &module_owner_by_origin,
        &owner_maps,
    )?;
    Ok(())
}

/// Build-owned link plan for the optional project package facade.
///
/// The facade has no implicit `start`. Its exported concrete runtime function origins and
/// exported-type receiver methods seed reachability, while exported folded values and selected
/// descendant interfaces contribute metadata-only resources.
/// The assembly owns the facade's role and the selected module roots, and resolves the facade's
/// interface and each module's external package registry through the owning compilation. Those
/// are published compiler facts, so the assembly stores no copy of them.
#[cfg_attr(
    not(test),
    allow(
        dead_code,
        reason = "reserved for the HTML project backend, which will consume this assembly"
    )
)]
pub(crate) struct PackageAssembly {
    facade_module_ref: CompiledModuleRef,
    /// The structural role the facade root published, which resolves its public interface.
    facade_surface: ModuleRootRole,
    facade_reachability: HirReachability,
    selected_modules: Vec<CompiledModuleRef>,
    linked_modules: Vec<LinkedModuleAssembly>,
    resource_union: ResourceOriginUnion,
}
#[cfg_attr(
    not(test),
    allow(
        dead_code,
        reason = "reserved for the HTML project backend, which will consume this API"
    )
)]
impl PackageAssembly {
    pub(crate) fn resource_union(&self) -> &ResourceOriginUnion {
        &self.resource_union
    }

    pub(crate) fn selected_modules(&self) -> &[CompiledModuleRef] {
        &self.selected_modules
    }

    pub(crate) fn linked_modules(&self) -> &[LinkedModuleAssembly] {
        &self.linked_modules
    }

    pub(crate) fn facade_module_ref(&self) -> CompiledModuleRef {
        self.facade_module_ref
    }

    pub(crate) fn facade_reachability(&self) -> &HirReachability {
        &self.facade_reachability
    }

    /// The facade's published public semantic interface.
    ///
    /// WHAT: resolves the interface through the owning compilation so the assembly carries the
    ///       facade reference rather than a copy of its declarations.
    /// WHY: selected host exports resolve against exactly the interface the assembly published.
    pub(crate) fn facade_interface<'a>(
        &self,
        compilation: &'a ProjectCompilation,
    ) -> &'a PublicSemanticInterface {
        // Assembly resolved this interface while selecting the facade roots, so a missing
        // interface would mean the compilation changed between construction and this read.
        boundary_interface_at(
            &compilation.project,
            &compilation.source_packages,
            self.facade_module_ref,
            self.facade_surface,
        )
        .expect("package assembly resolved the facade interface during construction")
    }

    /// The external package registry and reachable external calls of the native requirement set.
    ///
    /// WHAT: roots the assembly's cross-module reachability walk at the selected facade functions
    ///       and yields each reached module with the registry snapshot its own frontend
    ///       compilation retained, in deterministic module order.
    /// WHY: the facade-wide assembly reachability roots every exported function, because the
    ///      package surface is closed over all of them. A native artefact executes only the
    ///      builder's selected exports, so its requirements cover exactly what those reach.
    ///      `collect_facade_reachability` is the one cross-module walk; this call only changes its
    ///      roots. The selection was resolved against this facade, whose assembly already walked a
    ///      superset of these roots and rejected every project-context escape, so the walk cannot
    ///      diagnose a new one. Each module keeps the registry that issued its external IDs; today
    ///      one builder definition's registry is cloned once per compilation, so those snapshots
    ///      assign the same IDs, but the ID space stays with the module that recorded the facts.
    pub(crate) fn selected_export_call_sources<'a>(
        &self,
        compilation: &'a ProjectCompilation,
        roots: &[OriginFunctionId],
    ) -> Result<Vec<(&'a ExternalPackageRegistry, HirReachability)>, InfrastructureFailure> {
        if roots.is_empty() {
            return Ok(Vec::new());
        }
        let project = &compilation.project;
        let source_packages = &compilation.source_packages;
        let execution_owners = build_execution_owner_maps(project, source_packages)?;
        let mut roots_by_module = FxHashMap::default();
        for origin in roots {
            add_package_function_root(
                &mut roots_by_module,
                &execution_owners.function_owner_by_origin,
                origin,
                "Native host requirements",
            )?;
        }
        let reachability_by_module = collect_facade_reachability(
            roots_by_module,
            project,
            source_packages,
            &execution_owners,
            "Native host requirements",
        )
        .map_err(|error| match error {
            ProjectAssemblyError::Infrastructure(error) => error,
            ProjectAssemblyError::Diagnostic { .. }
            | ProjectAssemblyError::MissingRootSlots { .. } => InfrastructureFailure::internal(
                CompilerStage::ProjectBuildAssembly,
                "a selected export reached project-context code that facade assembly accepted",
            ),
        })?;

        let mut reachability_by_module: Vec<_> = reachability_by_module.into_iter().collect();
        reachability_by_module.sort_by_key(|(module_ref, _)| *module_ref);
        Ok(reachability_by_module
            .into_iter()
            .map(|(module_ref, reachability)| {
                (
                    compilation
                        .module_at(module_ref)
                        .link_facts
                        .external_package_registry
                        .as_ref(),
                    reachability,
                )
            })
            .collect())
    }
}

#[derive(Clone)]
pub(crate) struct ProjectLinkedModule<'a> {
    pub(crate) module: &'a Module,
    /// Stable source-package domain of the consuming graph, or `None` for the project graph.
    pub(crate) source_domain: Option<&'a StablePackageIdentity>,
    /// Sidecar spans belong to the declaring domain, even when a different graph owns the code.
    pub(crate) generated_source_owner: Option<&'a FrozenIdentityHandle>,
    pub(crate) reachability: &'a HirReachability,
    /// Generated symbol lookup for the linked module's own boundary.
    pub(crate) generated_function_names: Arc<
        std::collections::HashMap<
            crate::compiler_frontend::semantic_identity::GeneratedFunctionIdentity,
            String,
        >,
    >,
}

impl ProjectLinkedModule<'_> {
    pub(crate) fn authored_source_domain(&self) -> Option<&StablePackageIdentity> {
        self.generated_source_owner
            .map_or(self.source_domain, FrozenIdentityHandle::domain)
    }
}

/// Owner-bound view of one entry assembly and its selected compiled module.
#[derive(Clone)]
pub(crate) struct ProjectEntry<'a> {
    pub(crate) module: &'a Module,
    /// Stable source-package domain for this entry boundary, or `None` for project modules.
    pub(crate) source_domain: Option<&'a StablePackageIdentity>,
    /// Exact stable-origin union consumed by the HTML resource planner.
    pub(crate) resource_union: &'a ResourceOriginUnion,
    pub(crate) reachability: &'a HirReachability,
    pub(crate) external_imports: &'a [ModuleExternalImport],
    pub(crate) linked_modules: Vec<ProjectLinkedModule<'a>>,
    pub(crate) source_function_names: Arc<std::collections::HashMap<OriginFunctionId, String>>,
    pub(crate) module_private_function_names:
        Arc<std::collections::HashMap<ModulePrivateExecutableIdentity, String>>,
    /// Generated symbol lookup for the entry module's project boundary.
    pub(crate) generated_function_names: Arc<
        std::collections::HashMap<
            crate::compiler_frontend::semantic_identity::GeneratedFunctionIdentity,
            String,
        >,
    >,
    /// Every generated symbol name assigned to this compilation, for JS identifier reservation.
    pub(crate) all_generated_function_names: Arc<Vec<String>>,
}

// -------------------------
//  Backend Abstractions
// -------------------------

/// Validates one project's planned outputs without lowering, reading or writing anything.
pub type SiteCheck = fn(
    &ProjectCompilation,
    &Config,
    &mut DiagnosticStringBuilder<'_>,
) -> Result<(), PreparedFailure>;

/// Unified build interface for all project types
pub trait BackendBuilder {
    /// The non-compiler failure owned by the client invoking this backend.
    type Error;

    /// Identify the builder that owns manifests and generated output artifacts.
    #[cfg(not(test))]
    fn builder_identity(&self) -> BuilderIdentity;

    /// Unit-test builders use one synthetic owner so their fixtures cannot claim a production
    /// HTML manifest.
    #[cfg(test)]
    fn builder_identity(&self) -> BuilderIdentity {
        BuilderIdentity::test()
    }

    /// Build the project with the given configuration.
    fn build_backend(
        &self,
        project_compilation: ProjectCompilation,
        config: &Config,
        build_profile: BuildProfile,
        flags: &[Flag],
        context: &mut BackendBuildContext<'_>,
    ) -> Result<Project, BackendInvocationFailure<Self::Error>>;

    /// The output checks this builder can make without choosing a backend.
    ///
    /// `check` runs them over a successful compilation which selects an entry. A builder without
    /// them keeps the frontend's own guarantees.
    fn site_check(&self) -> Option<SiteCheck> {
        None
    }

    /// Validate the project configuration.
    fn validate_project_config(
        &self,
        config: &Config,
        strings: &mut DiagnosticStringBuilder<'_>,
    ) -> Result<(), ProjectConfigError>;

    /// Builder-provided surface.
    ///
    /// WHAT: returns the complete builder surface this builder exposes, including external
    /// platform packages and source-backed package roots.
    /// WHY: backends declare everything the compiler frontend is allowed to see and resolve.
    fn frontend_surface(&self) -> BuilderSurface;
}

/// A backend failure keeps compiler-prepared reports separate from a client-owned build error.
#[derive(Debug)]
pub enum BackendInvocationFailure<E> {
    Prepared(PreparedFailure),
    Builder(E),
}
impl<E> From<PreparedFailure> for BackendInvocationFailure<E> {
    fn from(failure: PreparedFailure) -> Self {
        Self::Prepared(failure)
    }
}

impl<E> From<InfrastructureFailure> for BackendInvocationFailure<E> {
    fn from(failure: InfrastructureFailure) -> Self {
        Self::Prepared(failure.into())
    }
}

/// Build-system entrypoint that owns the selected builtin backend implementation.
///
/// WHAT: stores the sendable builtin backend strategy used by command and dev-server owners.
/// WHY: those owners retain one backend selection across their build lifecycle.
pub struct BuilderSelection {
    pub(crate) backend: Box<dyn BackendBuilder<Error = Infallible> + Send>,
}

impl BuilderSelection {
    pub fn new(backend: impl BackendBuilder<Error = Infallible> + Send + 'static) -> Self {
        Self {
            backend: Box::new(backend),
        }
    }
}

#[derive(Debug)]
pub(crate) enum BootstrapFailure {
    Prepared {
        failure: PreparedFailure,
        string_table: StringTable,
        project_source_builder: Option<Box<SourceDatabaseBuilder>>,
    },
    Diagnosed(DiagnosticReportSet),
    Infrastructure(InfrastructureErrors),
}

impl BootstrapFailure {
    pub(super) fn from_config(
        failure: ProjectConfigFailure,
        source_builder: Option<SourceDatabaseBuilder>,
        string_table: &mut StringTable,
    ) -> Self {
        match failure {
            ProjectConfigFailure::Prepared(failure) => Self::Prepared {
                failure,
                string_table: string_table.take_for_handoff(),
                project_source_builder: source_builder.map(Box::new),
            },
            ProjectConfigFailure::Diagnosed(reports) => Self::Diagnosed(reports),
            ProjectConfigFailure::Infrastructure(errors) => Self::Infrastructure(errors),
        }
    }

    pub(crate) fn into_diagnostic_reports(
        self,
    ) -> Result<DiagnosticReportSet, InfrastructureErrors> {
        match self {
            Self::Prepared {
                failure,
                string_table,
                project_source_builder,
            } => {
                let mut accumulator = BoundaryAccumulator::with_root_string_table(string_table);
                let source_database = match project_source_builder {
                    Some(mut builder) => {
                        let source_result = builder
                            .assemble_finalized_tables()
                            .and_then(|()| (*builder).finish());
                        match source_result {
                            Ok(source_database) => Some(Arc::new(source_database)),
                            Err(error) => {
                                append_prepared_failure(&mut accumulator, failure, None);
                                accumulator.append_infrastructure(error.into());
                                return accumulator.finish(InstallMode::Frozen);
                            }
                        }
                    }
                    None => None,
                };
                append_prepared_failure(&mut accumulator, failure, source_database);
                accumulator.finish(InstallMode::Frozen)
            }
            Self::Diagnosed(reports) => Ok(reports),
            Self::Infrastructure(errors) => Err(errors),
        }
    }
}

impl From<InfrastructureFailure> for BootstrapFailure {
    fn from(error: InfrastructureFailure) -> Self {
        Self::Prepared {
            failure: PreparedFailure::from(error),
            string_table: StringTable::new(),
            project_source_builder: None,
        }
    }
}

pub(crate) struct BuildBootstrap {
    pub(crate) config: Config,
    pub(crate) style_directives: StyleDirectiveRegistry,
    pub(crate) string_table: StringTable,
    pub(crate) frontend_surface: BuilderSurface,
    pub(crate) validated_directory_output_settings: Option<ValidatedDirectoryOutputSettings>,
    pub(crate) selected_packages: SelectedSourcePackages,

    /// The live project source owner, including the finished config-source table.
    ///
    /// Directory builds carry this through bootstrap so project discovery and later source
    /// producers share one exclusive owner. Single-file and config-free callers leave it absent.
    pub(crate) project_source_builder: Option<SourceDatabaseBuilder>,
    /// The typed explicit build inputs this bootstrap was started with.
    ///
    /// WHAT: the `BuildConfigInputSet` the command layer parsed or the programmatic caller
    ///       supplied, carried on the bootstrap state so build, check and dev see one
    ///       set of explicit inputs.
    /// WHY: declaration-owned and project-setting `$config` resolution plus later source-contract
    ///       barriers consume exactly this set; command and programmatic paths own production up
    ///       to here and the compiler config service reads it from here.
    pub(crate) build_config_inputs: BuildConfigInputSet,
}

// -------------------------
//  Output Payload
// -------------------------
#[derive(Clone)]
pub struct OutputFile {
    relative_output_path: PathBuf,
    file_kind: FileKind,
}

#[derive(Clone)]
pub enum FileKind {
    // This signals for the build system to not create this file.
    // Good for error checking / LSPs etc.
    NotBuilt,

    Wasm(Vec<u8>),
    Bytes(Vec<u8>),
    Js(String), // Either just glue code for web or pure JS backend
    Html(String),
    Directory, // So the build system can create empty folders if needed
}

impl OutputFile {
    /// Create an output artifact with an explicit relative path under the chosen output root.
    pub fn new(relative_output_path: PathBuf, file_kind: FileKind) -> Self {
        Self {
            relative_output_path,
            file_kind,
        }
    }

    /// Relative output path including any desired extension.
    pub fn relative_output_path(&self) -> &Path {
        &self.relative_output_path
    }

    pub(crate) fn file_kind(&self) -> &FileKind {
        &self.file_kind
    }
}

/// One resource output whose bytes are materialised by the central output writer.
///
/// WHAT: carries the validated destination and Stage 0 physical source identity without reading
///       the source bytes during backend planning.
/// WHY: output conflict validation must cover resource destinations before any resource IO.
#[derive(Debug, Clone)]
pub(crate) struct DeferredResourceOutput {
    pub(crate) relative_output_path: PathBuf,
    pub(crate) source_id: ResourceSourceId,
}

pub struct Project {
    pub output_files: Vec<OutputFile>,
    /// The HTML pages of authored entries. Development tooling launches the first one.
    pub entry_pages: Vec<PathBuf>,
    /// Builder-owned cleanup contract for manifest tracking and stale artifact removal.
    pub cleanup_policy: CleanupPolicy,
    pub(crate) deferred_resources: Vec<DeferredResourceOutput>,
    pub(crate) resource_inputs: ResourceInputRegistry,
}

/// Unfinalized successful core build product. The command/report owner retains its source
/// database and staged warnings until output writing is complete.
pub struct BuildResult {
    pub project: Project,
    pub config: Config,
    /// Retained until the output/report owner freezes diagnostics.
    pub(crate) source_database: Option<Arc<SourceDatabase>>,
    pub(crate) warning_accumulator: BoundaryAccumulator,
    pub output_owner: OutputOwner,
    pub directory_output_plan: Option<ValidatedOutputPlan>,
}

impl BuildResult {
    /// Freeze command warnings after output writing, or replace them with a late output failure.
    pub(crate) fn finish_output(
        mut self,
        output_result: Result<(), PreparedFailure>,
    ) -> CompilationResult<Self> {
        match output_result {
            Ok(()) => {
                let outcome = finish_successful_project_warnings(
                    &mut self.warning_accumulator,
                    self.source_database.take(),
                    (),
                )?;
                Ok(outcome.map_value(|()| self))
            }
            Err(failure) => {
                finalize_backend_failure(failure, self.warning_accumulator, self.source_database)
                    .map(CompilationOutcome::Diagnosed)
            }
        }
    }
}

// -------------------------
//  Output Publication
// -------------------------

/// What the canonical output-publication sequence produced for one successful build.
pub(crate) enum PublishedBuildOutput {
    /// The writer emitted the batch and the warning lane froze successfully.
    Written {
        outputs: WrittenBuildOutputs,
        warnings: Option<DiagnosticReportSet>,
    },
    /// Output publication failed, so the warning lane froze the failure instead.
    Failed {
        class: OutputFailureClass,
        reports: DiagnosticReportSet,
    },
    /// The writer emitted the batch but freezing its successful warnings failed.
    FinalisationFailed { reports: DiagnosticReportSet },
}

/// How an output-publication failure should be presented to the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutputFailureClass {
    /// The writer reported a user-facing output diagnostic, such as an ownership conflict.
    Diagnosed,
    /// The host could not perform a required filesystem operation.
    Infrastructure,
    /// The output system hit an internal invariant, so this is a toolchain defect.
    CompilerBug,
}

/// The destinations one build published through the central output writer.
pub(crate) struct WrittenBuildOutputs {
    pub(crate) output_root: PathBuf,
    pub(crate) written_paths: Vec<PathBuf>,
    /// Non-fatal output cleanup messages, one rendered line each.
    pub(crate) output_warnings: Vec<String>,
}

/// One step of the output-publication sequence, kept separate because planning failures are
/// infrastructure results while write failures are compiler-prepared reports.
enum OutputWriteStep {
    Plan(InfrastructureFailure),
    Write(PreparedFailure),
}

/// Plan and write one successful build's outputs, then finalise its warning lane.
///
/// WHAT: selects the output plan through `output_plan_builder`, writes the complete batch once
/// through the central writer and freezes compiler warnings with the output outcome.
/// WHY: the CLI and the builder SDK must share one write sequence so output ownership, cleanup
/// and late-write failures cannot drift between them. Command presentation stays with the caller.
pub(crate) fn publish_build_outputs(
    build_result: BuildResult,
    output_plan_builder: impl FnOnce(&mut BuildResult) -> Result<OutputPlan, InfrastructureFailure>,
) -> Result<PublishedBuildOutput, InfrastructureErrors> {
    let mut build_result = build_result;
    let output_result = crate::timed_stage!(
        crate::timing::TimingMetric::BuildOutputTotal,
        (|| {
            let output_plan =
                output_plan_builder(&mut build_result).map_err(OutputWriteStep::Plan)?;
            let output_root = output_plan.output_root().to_path_buf();
            let mut diagnostic_strings =
                DiagnosticStringBuilder::new(build_result.warning_accumulator.string_table_mut());
            let write_summary = write_project_outputs(
                &mut build_result.project,
                &WriteOptions {
                    output_plan,
                    write_mode: WriteMode::AlwaysWrite,
                },
                &mut diagnostic_strings,
            )
            .map_err(OutputWriteStep::Write)?;
            Ok((output_root, write_summary))
        })()
    );

    let (output_root, write_summary) = match output_result {
        Ok(written) => written,
        Err(OutputWriteStep::Plan(failure)) => return Err(failure.into()),
        Err(OutputWriteStep::Write(failure)) => {
            let class = classify_output_failure(&failure);
            return match build_result.finish_output(Err(failure))? {
                CompilationOutcome::Diagnosed(reports) => {
                    Ok(PublishedBuildOutput::Failed { class, reports })
                }
                CompilationOutcome::Success { .. } => crate::compiler_bug!(
                    crate::compiler_frontend::compiler_messages::CompilerStage::Output,
                    "a failed output write unexpectedly finalized a successful build"
                ),
            };
        }
    };

    let outputs = WrittenBuildOutputs {
        output_root,
        written_paths: write_summary.emitted_paths(),
        output_warnings: write_summary.into_warning_messages(),
    };
    match build_result.finish_output(Ok(()))? {
        CompilationOutcome::Success { warnings, .. } => {
            Ok(PublishedBuildOutput::Written { outputs, warnings })
        }
        CompilationOutcome::Diagnosed(reports) => {
            Ok(PublishedBuildOutput::FinalisationFailed { reports })
        }
    }
}

/// Classify a writer failure before its reports are frozen, so callers do not present a
/// filesystem failure as a user output diagnostic.
fn classify_output_failure(failure: &PreparedFailure) -> OutputFailureClass {
    match failure {
        PreparedFailure::Diagnosed(_) => OutputFailureClass::Diagnosed,
        PreparedFailure::Infrastructure(errors) => {
            if errors
                .iter()
                .any(|error| error.kind.class() == InfrastructureClass::CompilerBug)
            {
                OutputFailureClass::CompilerBug
            } else {
                OutputFailureClass::Infrastructure
            }
        }
    }
}

// -------------------------
//  Build Orchestration
// -------------------------

/// Build a Moth project by running path validation, frontend compilation, and backend build.
///
/// This function intentionally does not write output files so callers can decide where artifacts
/// should be emitted.
/// The outer result transports only a builder's own error. The inner compiler result retains
/// the canonical diagnosed, infrastructure and staged-warning ownership contract.
///
/// `discovery_stops` receives why optional diagnostic discovery stopped before every return
/// that drops the owning accumulator. Pass a local slot and ignore it when the caller has no
/// report owner for shortened checking.
pub(crate) fn build_project<E>(
    backend: &dyn BackendBuilder<Error = E>,
    entry_path: &str,
    flags: &[Flag],
    build_config_inputs: &BuildConfigInputSet,
    discovery_stops: &mut DiagnosticDiscoveryStops,
) -> Result<CompilationResult<BuildResult>, E> {
    *discovery_stops = DiagnosticDiscoveryStops::NONE;

    let valid_path = match check_if_valid_path(entry_path) {
        Ok(path) => path,
        Err(error) => return Ok(Err(error.into())),
    };

    let bootstrap = match bootstrap_project_build(backend, valid_path, build_config_inputs, None) {
        Ok(bootstrap) => bootstrap,
        Err(failure) => {
            return Ok(failure
                .into_diagnostic_reports()
                .map(CompilationOutcome::Diagnosed));
        }
    };
    compile_bootstrapped_project(
        backend,
        bootstrap,
        BuildProfile::from_flags(flags),
        flags,
        discovery_stops,
    )
}

/// Consume the validated bootstrap in the ordinary frontend and backend pipeline.
pub(crate) fn compile_bootstrapped_project<E>(
    backend: &dyn BackendBuilder<Error = E>,
    bootstrap: BuildBootstrap,
    build_profile: BuildProfile,
    flags: &[Flag],
    discovery_stops: &mut DiagnosticDiscoveryStops,
) -> Result<CompilationResult<BuildResult>, E> {
    let BuildBootstrap {
        mut config,
        style_directives,
        string_table,
        mut frontend_surface,
        validated_directory_output_settings,
        selected_packages,
        mut project_source_builder,
        build_config_inputs,
    } = bootstrap;

    let mut project_source_files = None;
    let mut warning_accumulator = BoundaryAccumulator::with_root_string_table(string_table);
    let frontend_outcome = match compile_project_frontend_with_inputs(
        &mut config,
        validated_directory_output_settings.as_ref(),
        &style_directives,
        &mut frontend_surface,
        &mut warning_accumulator,
        &mut project_source_files,
        &mut project_source_builder,
        selected_packages,
        &build_config_inputs,
        FrontendCompilationMode::Canonical,
    ) {
        Ok(outcome) => outcome,
        Err(errors) => {
            *discovery_stops = warning_accumulator.discovery_stops();
            return Ok(Err(errors));
        }
    };
    let frontend_compilation = match frontend_outcome {
        CompilationOutcome::Success { value, .. } => value,
        CompilationOutcome::Diagnosed(reports) => {
            *discovery_stops = warning_accumulator.discovery_stops();
            return Ok(Ok(CompilationOutcome::Diagnosed(reports)));
        }
    };
    let project_source_database = frontend_compilation.project_source_database.clone();
    let project_compilation = match ProjectCompilation::from_frontend(frontend_compilation) {
        Ok(project_compilation) => project_compilation,
        Err(error) => {
            *discovery_stops = warning_accumulator.discovery_stops();
            let compiler_result = match finalize_project_assembly_failure(
                error,
                warning_accumulator,
                project_source_database,
            ) {
                Ok(reports) => Ok(CompilationOutcome::Diagnosed(reports)),
                Err(errors) => Err(errors),
            };
            return Ok(compiler_result);
        }
    };

    // --------------------------------------------
    // BUILD PROJECT USING THE APPROPRIATE BUILDER
    // --------------------------------------------
    let project_result = {
        let mut backend_context = BackendBuildContext::new(&mut warning_accumulator);
        crate::timed_stage!(
            crate::timing::TimingMetric::BuildBackendTotal,
            backend.build_backend(
                project_compilation,
                &config,
                build_profile,
                flags,
                &mut backend_context,
            )
        )
    };
    let project = match project_result {
        Ok(project) => project,
        Err(BackendInvocationFailure::Prepared(failure)) => {
            *discovery_stops = warning_accumulator.discovery_stops();
            let compiler_result = match finalize_backend_failure(
                failure,
                warning_accumulator,
                project_source_database,
            ) {
                Ok(reports) => Ok(CompilationOutcome::Diagnosed(reports)),
                Err(errors) => Err(errors),
            };
            return Ok(compiler_result);
        }
        Err(BackendInvocationFailure::Builder(error)) => {
            *discovery_stops = warning_accumulator.discovery_stops();
            warning_accumulator.discard_successful_warnings();
            return Err(error);
        }
    };
    let output_owner = OutputOwner {
        builder: backend.builder_identity(),
        profile: build_profile,
    };
    let directory_output_plan = if config.entry_dir.is_dir() {
        let Some(validated_output_settings) = validated_directory_output_settings else {
            return Ok(Err(InfrastructureFailure::internal(
                CompilerStage::ProjectBuildAssembly,
                "Directory output settings were not available after bootstrap validation.",
            )
            .into()));
        };

        Some(validated_output_settings.select(config.entry_dir.clone(), output_owner.clone()))
    } else {
        None
    };

    // Compiler-owned config handoffs are consumed by the semantic boundary and are not
    // retained in the successful build result.
    config.config_resolution_records.clear();
    config.project_field_config_dependencies.clear();
    *discovery_stops = warning_accumulator.discovery_stops();
    Ok(Ok(CompilationOutcome::Success {
        value: BuildResult {
            project,
            config,
            source_database: project_source_database,
            warning_accumulator,
            output_owner,
            directory_output_plan,
        },
        warnings: None,
    }))
}

type ValidatedConfigObserver<'a> =
    dyn FnMut(&Config, Option<&ValidatedDirectoryOutputSettings>) + 'a;

/// Build the shared Stage 0/bootstrap state used by both CLI builds and the dev server.
///
/// WHAT: reuses the single compiler-owned directive set, loads `@config.moth`, and runs
/// backend-specific config validation into one reusable setup step. No builder supplies
/// directive syntax. The caller's typed build-config inputs are carried onto the bootstrap state
/// unchanged.
/// WHY: directory builds and the dev server must share one bootstrap path so config/output
/// behavior does not drift between "build" and "serve" flows, and explicit inputs must ride
/// the same shared state instead of command-local storage.
/// The dev host observes validated watch facts before exact selection can diagnose. The
/// observer cannot admit source; compilation receives only a fully selected bootstrap.
pub(crate) fn bootstrap_project_build<E>(
    backend: &dyn BackendBuilder<Error = E>,
    entry_path: PathBuf,
    build_config_inputs: &BuildConfigInputSet,
    observe_config: Option<&mut ValidatedConfigObserver<'_>>,
) -> Result<BuildBootstrap, BootstrapFailure> {
    timing_scope!(
        timing_guard_build_bootstrap_total,
        crate::timing::TimingMetric::BuildBootstrapTotal
    );

    let mut config = Config::new(entry_path);

    let mut project_source_builder = config
        .entry_dir
        .is_dir()
        .then(|| SourceDatabaseBuilder::new(SourceDatabase::empty()));

    // Seed the build table with the compiler-owned symbols that per-file frontend tables will
    // also need as a stable prefix once file preparation becomes independent.
    let mut string_table = CompilerSymbolSet::preseeded_table(FILE_MIN_UNIQUE_SYMBOLS_CAPACITY);

    // Compute the builder's frontend surface once so config loading and frontend compilation
    // see the same set of allowed config keys, external packages, and source-backed packages.
    let frontend_surface = backend.frontend_surface();

    let style_directives = StyleDirectiveRegistry::built_ins();
    // WHAT: Load and validate project config before compilation begins (Stage 0).
    // WHY: Backends and serving code both depend on the same validated config surface.
    let config_services = ProjectConfigParseServices {
        style_directives: &style_directives,
        frontend_surface: &frontend_surface,
        build_config_inputs,
    };
    let LoadedProjectConfig {
        outputs: validated_directory_output_settings,
        declarations,
        authored_libraries,
    } = load_project_config(
        &mut config,
        &config_services,
        &mut project_source_builder,
        &mut string_table,
    )
    .map_err(|failure| {
        BootstrapFailure::from_config(failure, project_source_builder.take(), &mut string_table)
    })?;
    // WHAT: Validate backend-specific config requirements before compilation.
    // WHY: Backends should reject unsupported settings before frontend compilation does work.
    let validation_result = {
        let mut diagnostic_strings = DiagnosticStringBuilder::new(&mut string_table);
        backend.validate_project_config(&config, &mut diagnostic_strings)
    };
    if let Err(error) = validation_result {
        let failure = error.into_prepared_failure(&string_table);
        return Err(BootstrapFailure::Prepared {
            failure,
            string_table,
            project_source_builder: project_source_builder.map(Box::new),
        });
    }

    let package_selection_root = if project_source_builder.is_some() {
        let root = std::fs::canonicalize(&config.entry_dir).map_err(|error| {
            InfrastructureFailure::filesystem(
                CompilerStage::ProjectBuildAssembly,
                &config.entry_dir,
                format!("Failed to canonicalize the project root for package selection: {error}"),
            )
        })?;
        let libraries = validate_package_libraries(
            &root,
            authored_libraries.as_deref(),
            config.setting_span("package_libraries"),
            validated_directory_output_settings.as_ref(),
            &mut string_table,
        )
        .map_err(|failure| {
            BootstrapFailure::from_config(
                failure.into(),
                project_source_builder.take(),
                &mut string_table,
            )
        })?;
        if let Some(config_path) = project_source_builder.as_ref().and_then(|owner| {
            owner
                .sources()
                .get(owner.config_source_id()?)?
                .canonical_os_path
                .as_deref()
        }) && libraries
            .iter()
            .any(|library| library.contains_path(config_path))
        {
            let mut diagnostic_strings = DiagnosticStringBuilder::new(&mut string_table);
            let key = diagnostic_strings.intern("package_libraries");
            let value = diagnostic_strings.intern_path(config_path);
            let expected = diagnostic_strings
                .intern("a package library disjoint from the project config source");
            let diagnostic = project_config::invalid_config_reason(
                Some(key),
                InvalidConfigReason::InvalidProjectSettingValue { value, expected },
                config.setting_span("package_libraries"),
            );
            let failure = PreparedDiagnosticBatch::capture_from_root_string_table(
                DiagnosticBag::from(diagnostic),
                &string_table,
                None,
                || None,
            )
            .map_or_else(PreparedFailure::from, PreparedFailure::Diagnosed);
            return Err(BootstrapFailure::from_config(
                failure.into(),
                project_source_builder.take(),
                &mut string_table,
            ));
        }
        config.validated_package_libraries = libraries;
        Some(root)
    } else {
        None
    };
    if let Some(observe) = observe_config {
        observe(&config, validated_directory_output_settings.as_ref());
    }
    let selected_packages = match package_selection_root {
        Some(root) => select_source_packages(
            &root,
            declarations,
            &config.validated_package_libraries,
            &config_services,
            &mut project_source_builder,
            &mut string_table,
        )?,
        None => SelectedSourcePackages::default(),
    };

    Ok(BuildBootstrap {
        config,
        style_directives,
        string_table,
        frontend_surface,
        validated_directory_output_settings,
        selected_packages,
        project_source_builder,
        build_config_inputs: build_config_inputs.clone(),
    })
}

#[cfg(test)]
#[path = "tests/mod.rs"]
mod tests;
