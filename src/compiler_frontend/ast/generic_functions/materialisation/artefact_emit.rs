//! Frozen artefact reconstruction and generated sidecar input emission.
use super::super::GenericFunctionTemplate;
#[cfg(test)]
use super::MaterialisedGenericAst;
use super::alias_projection;
use super::frozen_syntax::MaterialisedBody;
use super::nominal_blueprints::{
    intern_generated_canonical_type, intern_materialisation_type_blueprint,
    materialised_nominal_declaration, materialised_struct_fields, materialised_variant_shells,
};
use super::semantic_closure::{StableSemanticClosure, install_private_semantic_closure};
use super::sidecar_build::{GeneratedSidecarRequest, emit_materialised_sidecar};
use super::stable_types::{
    ConstFunctionArtefact, GeneratedFoldedValueMaterialiser, GeneratedValueMaterialisationServices,
    GenericTemplateArtefact, MaterialisationNominalSource, StableFunctionReturnContract,
    StableFunctionSignature, StableFunctionTarget, StableParameterType,
    const_store_error_into_prepared_failure, generated_file_value_resolution_services,
};
use super::{GenericMaterialisationPurpose, MaterialisedGenericBody, ModuleMaterialisationInput};
use crate::builder_surface::PackageOrigin;
use crate::compiler_frontend::arena::FrontendArenaCapacityEstimate;
use crate::compiler_frontend::ast::AstBuildContext;
use crate::compiler_frontend::ast::AstImportedFunctionContract;
use crate::compiler_frontend::ast::AstImportedStructDefinition;
use crate::compiler_frontend::ast::ast_nodes::{Declaration, DeclarationShell, DeclarationValue};
use crate::compiler_frontend::ast::const_values::store::ConstValueStoreError;
use crate::compiler_frontend::ast::module_ast::build_context::AstPhaseContext;
use crate::compiler_frontend::ast::module_ast::environment::builder::import_projection::values::{
    ImportedRootMetadata, import_folded_value,
};
use crate::compiler_frontend::ast::module_ast::environment::{
    AstEnvironmentInput, AstModuleEnvironment, AstModuleEnvironmentBuilder, AstModuleLookups,
};
use crate::compiler_frontend::ast::module_ast::scope_context::ReceiverMethodEntry;
use crate::compiler_frontend::ast::statements::functions::{
    CallbackContract, FunctionParameter, FunctionSignature, MaterialisedFunctionSignature,
};
use crate::compiler_frontend::ast::type_resolution::{
    ResolvedFunctionSignature, intern_resolved_function_signature,
};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalTypeIdentity, GenericDeclarationOrigin,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CapacityResource;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::PreparedFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::ReceiverKey;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::generic_parameters::TypeParameterId;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::{CallableReturnShape, FunctionReturnContract};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::headers::binding_environment::{
    HeaderBindingEnvironment, ImportedFunctionContract, SourceFunctionTarget,
};
use crate::compiler_frontend::headers::module_symbols::{GenericDeclarationKind, ModuleSymbols};
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::public_call_summary::PublicCallSummary;
use crate::compiler_frontend::public_call_summary::typed::lane::OrderedDescriptor;
use crate::compiler_frontend::public_interface::{
    ConcreteCallSummaryRecord, PublicDeclarationRecord,
};
#[cfg(test)]
use crate::compiler_frontend::semantic_identity::ModulePrivateExecutableIdentity;
use crate::compiler_frontend::semantic_identity::{
    GeneratedDeclarationIdentity, GeneratedFunctionIdentity, ModuleRootRole, OriginFunctionId,
    StableModuleOriginIdentity,
};
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::{
    PathId, PathIdRemap, PathInternerFork, PathTable,
};
use crate::compiler_frontend::symbols::string_interning::{
    FrozenStringTable, StringTable, StringTableResolver,
};
use crate::compiler_frontend::value_mode::ValueMode;
use rustc_hash::FxHashMap;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
#[cfg(test)]
#[path = "artefact_emit/test_support.rs"]
mod test_support;
///
/// The context is deliberately a compact list rather than a donor-module snapshot. It owns one
/// module-wide stable semantic closure and one retained body per template. Modules without
/// retained bodies publish no context.
#[derive(Clone)]
pub(crate) struct ModuleMaterialisationContext {
    pub(super) declaration_closure: Box<[PublicDeclarationRecord]>,
    /// Union of the artefacts' projected concrete receiver summaries, sorted by origin.
    pub(super) concrete_call_summaries: Box<[ConcreteCallSummaryRecord]>,
    pub(super) ordered_call_descriptors: FxHashMap<StableFunctionTarget, Arc<OrderedDescriptor>>,
    pub(super) semantic_closure: StableSemanticClosure,
    pub(super) artefacts: Box<[GenericTemplateArtefact]>,
    /// Retained const function bodies published for cross-module compile-time execution.
    ///
    /// Sorted by `function_path`; exported rows carry their public origin and private helpers
    /// carry `None`. A consumer materialises only the rows reachable from the entries it
    /// requests, and reuses them once per provider identity.
    pub(super) const_functions: Arc<[ConstFunctionArtefact]>,
    pub(super) module_origin: Option<StableModuleOriginIdentity>,
    pub(super) frozen_identity_handle: FrozenIdentityHandle,
    /// The complete path table that issued this context's retained `PathId`s.
    ///
    /// A published provider can be consumed by a different project/package boundary. Keeping the
    /// issuing table here lets the requester re-intern those paths into its own live fork instead
    /// of assuming that equal numeric IDs name equal paths.
    pub(super) path_table: Option<Arc<PathTable>>,
    /// The string table whose IDs are stored in `path_table`.
    ///
    /// Path components use the provider boundary's `StringId` domain. Retaining that resolver with
    /// the path table prevents a requester boundary from interpreting the same numeric IDs as its
    /// own strings while rebasing a published context.
    pub(super) source_string_table: Option<Arc<FrozenStringTable>>,
    /// Issuing path/string pair for retained const rows, independent of the generic pair.
    pub(super) const_path_table: Option<Arc<PathTable>>,
    pub(super) const_source_string_table: Option<Arc<FrozenStringTable>>,
}

type RetainedIdentityArcs<'a> = Option<(&'a Arc<PathTable>, &'a Arc<FrozenStringTable>)>;

/// Pair one context's retained issuing tables, rejecting a half-installed pair.
///
/// WHY: publication installs both halves together, so one half alone means the context was
///      mutated after publication and every retained path would resolve in the wrong string
///      domain. An incomplete pair is an internal invariant break, never a user input error.
fn complete_identity_arcs<'a>(
    path_table: &'a Option<Arc<PathTable>>,
    source_string_table: &'a Option<Arc<FrozenStringTable>>,
    incomplete_pair_message: &'static str,
) -> Result<RetainedIdentityArcs<'a>, InfrastructureFailure> {
    match (path_table, source_string_table) {
        (Some(path_table), Some(source_strings)) => Ok(Some((path_table, source_strings))),
        (None, None) => Ok(None),
        _ => Err(InfrastructureFailure::internal(
            CompilerStage::GenericMaterialisation,
            incomplete_pair_message,
        )),
    }
}

/// Stable spelling of one package origin inside a synthetic materialisation mount.
fn package_origin_domain_component(origin: PackageOrigin) -> &'static str {
    match origin {
        PackageOrigin::Core => "core",
        PackageOrigin::Builder => "builder",
        PackageOrigin::ProjectLocal => "project_local",
        PackageOrigin::Dependency => "dependency",
    }
}

/// Stable spelling of one module-root role inside a synthetic materialisation mount.
fn module_role_domain_component(role: ModuleRootRole) -> &'static str {
    match role {
        ModuleRootRole::Normal => "normal",
        ModuleRootRole::Support => "support",
        ModuleRootRole::Entry => "entry",
        ModuleRootRole::Shared => "shared",
        ModuleRootRole::SyntheticProjectContext => "project_context",
    }
}

/// Intern the disjoint consumer-domain mount for one declaring module's const closure.
///
/// WHAT: builds a synthetic component chain from the stable module origin, then interns it in the
///       requester's path fork.
/// WHY: two registered packages can spell the same authored declaration path. Mounting their
///      whole retained closures under stable per-module subtrees keeps executable rows disjoint in
///      the requester without changing any stable origin identity.
fn intern_const_domain_mount(
    origin: &StableModuleOriginIdentity,
    path_fork: &mut PathInternerFork,
    strings: &mut StringTable,
) -> Option<PathId> {
    // Authored paths are component sequences. A NUL-bearing component cannot be produced by
    // source parsing or a filesystem name, so this root namespace can never alias an authored
    // module or declaration path.
    const CONST_DOMAIN_ROOT: &str = "\0@const-materialisation";
    let package = origin.package();
    let mut components = Vec::with_capacity(8);
    components.push(strings.intern(CONST_DOMAIN_ROOT));
    components.push(strings.intern(package_origin_domain_component(package.origin())));
    let package_key = package.source_package_key();
    for component in package_key.split('/').filter(|part| !part.is_empty()) {
        components.push(strings.intern(component));
    }
    components.push(strings.intern(module_role_domain_component(origin.role())));
    for component in origin
        .logical_module_path()
        .split('/')
        .filter(|part| !part.is_empty())
    {
        components.push(strings.intern(component));
    }
    path_fork.try_intern_components(&components)
}

impl ModuleMaterialisationContext {
    pub(crate) fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        self.semantic_closure.remap_path_ids(remap);
        for artefact in &mut self.artefacts {
            artefact.remap_path_ids(remap);
        }
        // Const rows retain paths in their own issuing domain. Publication remaps surrounding
        // module facts, but these rows rebase only when a consumer materialises them.
        if self.const_path_table.is_none() || self.const_source_string_table.is_none() {
            for function in Arc::make_mut(&mut self.const_functions) {
                function.remap_path_ids(remap);
            }
        }
    }

    pub(super) fn receiver_summary(&self, origin: &OriginFunctionId) -> Option<&PublicCallSummary> {
        let index = self
            .concrete_call_summaries
            .binary_search_by(|record| record.origin.cmp(origin))
            .ok()?;
        Some(&self.concrete_call_summaries[index].summary)
    }

    pub(crate) fn frozen_identity_handle(&self) -> FrozenIdentityHandle {
        self.frozen_identity_handle.clone()
    }

    /// Iterate every published template with its exact dense row index.
    ///
    /// WHAT: lets the boundary publication index point at one exact template row instead of
    ///       re-searching all artefacts at materialisation time.
    /// WHY: generated materialisation is request-driven; a direct row index keeps lookup
    ///      proportional to one identity and detects duplicates inside one context.
    pub(crate) fn declaration_rows(
        &self,
    ) -> impl Iterator<Item = (&GeneratedDeclarationIdentity, usize)> + '_ {
        self.artefacts
            .iter()
            .enumerate()
            .map(|(index, artefact)| (&artefact.declaration_identity, index))
    }

    /// Iterate every published const function row with its exact dense row index.
    pub(crate) fn const_function_rows(
        &self,
    ) -> impl Iterator<Item = (&OriginFunctionId, usize)> + '_ {
        self.const_functions
            .iter()
            .enumerate()
            .filter_map(|(index, function)| function.origin.as_ref().map(|origin| (origin, index)))
    }

    /// Borrow the complete published const function closure.
    pub(crate) fn published_const_functions(&self) -> &[ConstFunctionArtefact] {
        &self.const_functions
    }

    /// Observe the frozen private contract without rebuilding the declaring environment.
    #[cfg(test)]
    pub(crate) fn private_callable_summary(
        &self,
        identity: &ModulePrivateExecutableIdentity,
    ) -> Option<&PublicCallSummary> {
        self.artefacts
            .iter()
            .flat_map(|artefact| artefact.callables.iter())
            .find_map(|callable| match &callable.target {
                StableFunctionTarget::ModulePrivate(private) if private == identity => {
                    Some(&callable.summary)
                }
                _ => None,
            })
    }

    #[cfg(test)]
    pub(crate) fn private_callable_descriptor(
        &self,
        identity: &ModulePrivateExecutableIdentity,
    ) -> Option<&Arc<OrderedDescriptor>> {
        self.ordered_call_descriptors
            .get(&StableFunctionTarget::ModulePrivate(identity.clone()))
    }

    /// Materialise the exact template row selected by the boundary publication index.
    #[cfg(test)]
    pub(crate) fn materialise_ast_at<'a>(
        &self,
        template_index: usize,
        input: ModuleMaterialisationInput<'a>,
    ) -> Result<MaterialisedGenericAst, PreparedFailure> {
        self.materialise_ast_at_for(
            template_index,
            input,
            GenericMaterialisationPurpose::Executable,
        )
        .map(MaterialisedGenericBody::into_executable)
    }

    pub(crate) fn materialise_ast_at_for(
        &self,
        template_index: usize,
        input: ModuleMaterialisationInput<'_>,
        purpose: GenericMaterialisationPurpose,
    ) -> Result<MaterialisedGenericBody, PreparedFailure> {
        let artefact = self.artefacts.get(template_index).ok_or_else(|| {
            PreparedFailure::from(InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                format!("Published materialisation context has no template row {template_index}"),
            ))
        })?;
        check_materialisation_row_identity(artefact, input.identity)
            .map_err(PreparedFailure::from)?;
        artefact.materialise_ast(self, input, purpose)
    }

    /// Attach the complete identity tables that issued this context's retained identities.
    pub(crate) fn install_identity_tables(
        &mut self,
        path_table: Arc<PathTable>,
        source_string_table: Arc<FrozenStringTable>,
    ) {
        self.path_table = Some(path_table);
        self.source_string_table = Some(source_string_table);
    }

    /// Return the retained issuing identity pair, when this context owns one.
    pub(crate) fn retained_identity_tables(
        &self,
    ) -> Result<Option<(&PathTable, &FrozenStringTable)>, InfrastructureFailure> {
        complete_identity_arcs(
            &self.path_table,
            &self.source_string_table,
            "published materialisation context has an incomplete identity table pair",
        )
        .map(|pair| {
            pair.map(|(path_table, source_strings)| (path_table.as_ref(), source_strings.as_ref()))
        })
    }

    /// Retained identity pair that issued the published const rows.
    pub(super) fn const_identity_arcs(
        &self,
    ) -> Result<RetainedIdentityArcs<'_>, InfrastructureFailure> {
        complete_identity_arcs(
            &self.const_path_table,
            &self.const_source_string_table,
            "published const identity table pair is incomplete",
        )
    }

    /// Rebase only the selected retained const rows into a requester's path/string domain.
    ///
    /// WHAT: clones the rows named by `row_indices`, mounts exactly the source paths they
    ///       reference below a synthetic subtree owned by the declaring module, then remaps them
    ///       in the requested order.
    /// WHY:  reachability is decided from the published row index before any row copy. A provider
    ///       can retain thousands of unrelated const bodies, and copying the whole module context
    ///       for one import would make a cold consumer import proportional to the provider.
    pub(crate) fn rebased_const_closure_for_requester(
        &self,
        row_indices: &[usize],
        path_fork: &mut PathInternerFork,
        destination_strings: &mut StringTable,
    ) -> Result<Option<Box<[ConstFunctionArtefact]>>, InfrastructureFailure> {
        let Some((path_table, source_strings)) = self.const_identity_arcs()? else {
            return Ok(None);
        };
        let mut rows = row_indices
            .iter()
            .map(|index| {
                self.const_functions
                    .get(*index)
                    .cloned()
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::GenericMaterialisation,
                            format!(
                                "Published const closure selected row {index} outside its retained const rows"
                            ),
                        )
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        // Record exactly the source paths these rows reference. The issuing table can contain
        // mounts inherited from earlier imports, and re-interning all of them would repeat each
        // predecessor's domain in every consumer.
        let probe = PathIdRemap::recording();
        for row in &mut rows {
            row.remap_path_ids(&probe);
        }
        let mut required_paths = probe.take_recorded();
        required_paths.sort_unstable();
        required_paths.dedup();
        // Spelling alone gives independent package boundaries the same consumer path for an
        // equally spelled declaration. The const lane keys executables and declarations by that
        // path, so mount the selected retained closure under its stable module origin before
        // remapping. Stable origins still travel unchanged on every row.
        let mount = match self.module_origin.as_ref() {
            Some(origin) => Some(
                intern_const_domain_mount(origin, path_fork, destination_strings).ok_or_else(
                    || {
                        InfrastructureFailure::internal(
                            CompilerStage::GenericMaterialisation,
                            "published const domain mount could not be interned",
                        )
                    },
                )?,
            ),
            None => None,
        };
        let path_remap = match mount {
            Some(mount) => path_fork.remap_selected_table_from_strings_below(
                mount,
                &required_paths,
                path_table,
                source_strings.as_ref(),
                destination_strings,
            ),
            None => path_fork.remap_table_from_strings(
                path_table,
                source_strings.as_ref(),
                destination_strings,
            ),
        }
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "published const identity tables could not be re-interned",
            )
        })?;
        #[cfg(feature = "data_layout_memory_probe")]
        crate::compiler_frontend::instrumentation::record_requester_remap(&path_remap);
        #[cfg(test)]
        super::const_materialisation::reuse_probe::record_selected_rows(&rows);
        for row in &mut rows {
            row.remap_path_ids(&path_remap);
        }
        Ok(Some(rows.into_boxed_slice()))
    }

    /// Record the probe-only ownership that this retained context will carry to the render tail.
    ///
    /// The scan is pointer keyed in the ledger, so cloning context or owner `Arc`s does not
    /// present as another allocation. Body-owned donor identity pairs are included because a
    /// same-boundary context may intentionally have no context-level identity pair.
    #[cfg(feature = "data_layout_memory_probe")]
    pub(crate) fn record_memory_ledger(&self) {
        crate::compiler_frontend::instrumentation::record_donor_identity_tables(
            self.path_table.as_deref(),
            self.source_string_table.as_deref(),
        );
        for artefact in &self.artefacts {
            crate::compiler_frontend::instrumentation::record_donor_identity_tables(
                artefact.body.source_path_table.as_deref(),
                artefact.body.source_string_table.as_deref(),
            );
            crate::compiler_frontend::instrumentation::observe_generic_source_tokens(
                &artefact.body.source_owner.source_tokens,
            );
        }
    }

    /// Rebase a published provider context into the requester's path/string identity domain using
    /// the tables that issued the retained provider paths.
    pub(crate) fn rebased_for_requester(
        &self,
        path_fork: &mut PathInternerFork,
        destination_strings: &mut StringTable,
    ) -> Result<Self, InfrastructureFailure> {
        let Some((path_table, source_strings)) = self.retained_identity_tables()? else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "published materialisation context cannot rebase without an issuing identity table pair",
            ));
        };
        self.rebased_for_requester_with(path_table, source_strings, path_fork, destination_strings)
    }

    /// Rebase a published context with an explicitly supplied source identity pair.
    ///
    /// Same-boundary providers are published before later requester forks are compiled, so their
    /// context has no retained snapshot. The build boundary supplies its current path/string pair
    /// for that transient rebase instead of making every provider retain a growing table clone.
    pub(crate) fn rebased_for_requester_with(
        &self,
        path_table: &PathTable,
        source_strings: &impl StringTableResolver,
        path_fork: &mut PathInternerFork,
        destination_strings: &mut StringTable,
    ) -> Result<Self, InfrastructureFailure> {
        let path_remap = path_fork
            .remap_table_from_strings(path_table, source_strings, destination_strings)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "published materialisation context path table could not be re-interned",
                )
            })?;
        #[cfg(feature = "data_layout_memory_probe")]
        crate::compiler_frontend::instrumentation::record_requester_remap(&path_remap);
        let mut rebased = self.clone();
        rebased.remap_path_ids(&path_remap);
        Ok(rebased)
    }
}

/// Verify that one indexed template row belongs to the requested generated identity.
///
/// WHAT: a stale but in-range row must fail as an internal invariant error instead of
///       materialising the wrong generic declaration.
/// WHY: the boundary publication index is exact by contract; identity disagreement means the
///      index or the retained artefact lane is corrupt.
pub(super) fn check_materialisation_row_identity(
    artefact: &GenericTemplateArtefact,
    identity: &GeneratedFunctionIdentity,
) -> Result<(), InfrastructureFailure> {
    if artefact.declaration_identity != *identity.declaration() {
        return Err(InfrastructureFailure::internal(
            CompilerStage::GenericMaterialisation,
            format!(
                "Published materialisation row holds declaration identity {:?} but request {:?} selected it",
                artefact.declaration_identity,
                identity.declaration()
            ),
        ));
    }
    Ok(())
}

impl GenericTemplateArtefact {
    fn materialise_ast<'a>(
        &self,
        context: &ModuleMaterialisationContext,
        input: ModuleMaterialisationInput<'a>,
        purpose: GenericMaterialisationPurpose,
    ) -> Result<MaterialisedGenericBody, PreparedFailure> {
        let ModuleMaterialisationInput {
            identity,
            requester_context,
            requester_call_span,
            string_table,
            path_fork,
            external_package_registry,
            style_directives,
            provider_materialisations,
            template_const_loop_iteration_limit,
            #[cfg(feature = "timers")]
            timing_context,
        } = input;
        requester_context
            .validate_requester_string_prefix(string_table)
            .map_err(PreparedFailure::from)?;
        let source_file = self.source_file;
        let function_path = self.function_path;
        let entry_dir = path_fork.parent(source_file).unwrap_or(PathId::ROOT);
        let materialised_body = self
            .body
            .materialise(source_file, path_fork)
            .map_err(PreparedFailure::from)?;
        let module_resources = Rc::new(RefCell::new(ModuleResourceTable::new()));
        let file_value_resolution = generated_file_value_resolution_services(
            Rc::clone(&module_resources),
            context.module_origin.clone(),
            Arc::clone(&materialised_body.resolution_facts),
            Arc::clone(&materialised_body.qualified_reference_targets),
        );
        let build_context = AstBuildContext {
            external_package_registry: Arc::clone(external_package_registry),
            style_directives,
            string_table,
            path_fork,
            entry_dir,
            synthesizes_entry_start: false,
            file_value_resolution: Some(file_value_resolution),
            config_resolution: None,
            build_config_values: Arc::new(Default::default()),
            builder_root_slots: None,
            provider_materialisations: Some(provider_materialisations),
            template_const_loop_iteration_limit,
            const_execution_limits: requester_context.const_execution_meter.borrow().limits,
            capacity_estimate: FrontendArenaCapacityEstimate::default(),
            #[cfg(feature = "timers")]
            timing_context,
            #[cfg(feature = "timers")]
            timing_metric_family: crate::compiler_frontend::ast::AstTimingMetricFamily::Generated,
        };
        let (mut phase_context, string_table_ref, path_fork_ref) =
            AstPhaseContext::from_build_context_with_execution_meter(
                build_context,
                Arc::new(Default::default()),
                Rc::clone(&requester_context.const_execution_meter),
            )?;
        crate::timing_scope_attributed!(
            timing_guard_generated_ast_total,
            crate::timing::TimingMetric::FrontendGeneratedAstTotal,
            timing_context
        );
        let mut binding_environment = self
            .materialise_binding_environment(
                context,
                &materialised_body,
                &source_file,
                external_package_registry,
                path_fork_ref,
                string_table_ref,
            )
            .map_err(PreparedFailure::from)?;
        binding_environment.imported_projection_request_span = requester_call_span;
        binding_environment.imported_projection_request_owner =
            Some(requester_context.frozen_identity_handle.clone());
        let mut module_symbols = ModuleSymbols::empty();
        module_symbols.compiler_owned_declarations =
            crate::compiler_frontend::builtins::record_types::declare_builtin_records(
                &mut module_symbols,
                path_fork_ref,
                string_table_ref,
            );
        let mut environment = AstModuleEnvironmentBuilder::new(&mut phase_context, path_fork_ref)
            .build(
            &[],
            AstEnvironmentInput {
                module_symbols,
                declaring_const_callables: Some((context, &self.const_callable_rows)),
                binding_environment,
                source_token_owners: FxHashMap::default(),
            },
            string_table_ref,
        )?;
        let mut value_services = GeneratedValueMaterialisationServices {
            external_registry: external_package_registry,
            module_resources: Rc::clone(&module_resources),
            const_values: &mut phase_context.const_values,
            budget_span: requester_call_span,
            budget_owner: Some(requester_context.frozen_identity_handle.clone()),
        };
        self.install_closed_environment(
            context,
            &mut environment,
            &mut value_services,
            string_table_ref,
            path_fork_ref,
            Some(materialised_body),
        )?;

        emit_materialised_sidecar(
            phase_context,
            environment,
            GeneratedSidecarRequest {
                identity,
                function_path,
                requester_context,
                declaring_context: context,
                requester_call_span,
                conversion_probes: &self.conversion_probes,
            },
            self,
            path_fork_ref,
            string_table_ref,
            purpose,
        )
    }

    fn materialise_binding_environment(
        &self,
        context: &ModuleMaterialisationContext,
        materialised_body: &super::frozen_syntax::MaterialisedBody,
        source_file: &PathId,
        external_package_registry: &ExternalPackageRegistry,
        path_fork: &mut crate::compiler_frontend::symbols::path_interner::PathInternerFork,
        string_table: &mut StringTable,
    ) -> Result<HeaderBindingEnvironment, InfrastructureFailure> {
        let mut environment = HeaderBindingEnvironment::default();
        environment.file_visibility_by_source.insert(
            *source_file,
            Arc::new(self.visibility.materialise(
                external_package_registry,
                path_fork,
                string_table,
            )?),
        );
        // Qualified-reference targets are semantic facts, not donor syntax. Share the exact map
        // the materialised body and its value services use, so generated AST lowering consumes
        // the declaration the authored path selected without copying it or re-resolving a name.
        environment.qualified_reference_targets =
            Arc::clone(&materialised_body.qualified_reference_targets);
        for binding in &self.declarations {
            let local_path = binding.local_path;
            environment
                .imported_declarations_by_local_path
                .insert(local_path, binding.origin.clone());
        }
        environment.retained_nominal_projection_roots = self.unnamed_receiver_roots.clone();
        for record in &context.declaration_closure {
            environment
                .imported_declarations_by_origin
                .insert(record.origin.clone(), record.clone());
        }
        for origin in &self.receiver_summary_origins {
            let Some(summary) = context.receiver_summary(origin) else {
                // Same-module preparation can precede publication of the concrete summary.
                continue;
            };
            environment
                .imported_call_summaries_by_origin
                .insert(origin.clone(), summary.clone());
            if let Some(descriptor) = context
                .ordered_call_descriptors
                .get(&StableFunctionTarget::Imported(origin.clone()))
            {
                environment
                    .imported_ordered_descriptors
                    .insert(origin.clone(), descriptor.clone());
            }
        }
        for callable in &self.callables {
            let local_path = callable.local_path;
            let target = callable.target.materialise(local_path);
            let SourceFunctionTarget::Imported { origin, .. } = &target else {
                // Generated and module-private callables materialise through the generated
                // function lanes; only imported provider callables enter the header contract
                // tables.
                continue;
            };
            environment
                .imported_call_summaries_by_origin
                .insert(origin.clone(), callable.summary.clone());
            if let Some(descriptor) = context.ordered_call_descriptors.get(&callable.target) {
                environment
                    .imported_ordered_descriptors
                    .insert(origin.clone(), descriptor.clone());
            }
            environment
                .imported_functions_by_local_path
                .insert(local_path, ImportedFunctionContract { target });
        }
        Ok(environment)
    }
    fn install_closed_environment(
        &self,
        context: &ModuleMaterialisationContext,
        environment: &mut AstModuleEnvironment,
        services: &mut GeneratedValueMaterialisationServices<'_>,
        string_table: &mut StringTable,
        path_fork: &mut crate::compiler_frontend::symbols::path_interner::PathInternerFork,
        mut materialised_self_body: Option<MaterialisedBody>,
    ) -> Result<(), PreparedFailure> {
        let external_package_registry = services.external_registry;
        let module_resources = Rc::clone(&services.module_resources);
        for nominal in &self.nominals {
            let type_id = intern_generated_canonical_type(
                &nominal.identity,
                &mut environment.type_environment,
                external_package_registry,
                self,
                string_table,
                path_fork,
            )
            .map_err(|error| {
                const_store_error_into_prepared_failure(
                    error,
                    string_table,
                    Some(&environment.type_environment),
                )
            })?;
            let local_path = nominal.local_path;
            environment
                .type_environment
                .register_nominal_path_alias(local_path, type_id)?;
            let generated_nominal_path = environment
                .type_environment
                .nominal_path(type_id)
                .cloned()
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Materialised nominal binding has no generated environment path",
                    )
                })?;
            let generic_kind = if environment
                .type_environment
                .generic_parameter_list_id_for_type(type_id)
                .is_some()
            {
                Some(match environment.type_environment.get(type_id) {
                    Some(TypeDefinition::Custom(_)) => GenericDeclarationKind::Custom,
                    _ => {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::GenericMaterialisation,
                            "Materialised generic nominal has no Custom Type definition",
                        )
                        .into());
                    }
                })
            } else {
                None
            };
            let lookups = Rc::get_mut(&mut environment.lookups)
                .expect("AST environment lookups are uniquely owned before materialisation");
            Rc::make_mut(&mut lookups.nominal_type_ids_by_path).insert(local_path, type_id);
            Rc::make_mut(&mut lookups.source_nominal_paths).insert(local_path);
            if let Some(kind) = generic_kind {
                let declarations = Rc::make_mut(&mut lookups.generic_declarations_by_path);
                declarations
                    .entry(local_path)
                    .or_insert_with(|| kind.clone());
                declarations.entry(generated_nominal_path).or_insert(kind);
            }
            if lookups.declaration_table.get_by_path(&local_path).is_none() {
                append_materialised_declaration(
                    lookups,
                    materialised_nominal_declaration(
                        local_path,
                        type_id,
                        &environment.type_environment,
                    )?,
                    path_fork,
                )?;
            }
        }

        // Restore every blueprint by identity, independently of source-visible bindings.
        // Hidden descendants also need their defaults when constructed through an enclosing field.
        let mut identities = self.nominal_blueprints.keys().collect::<Vec<_>>();
        identities.sort();
        for &identity in &identities {
            let type_id = intern_generated_canonical_type(
                identity,
                &mut environment.type_environment,
                services.external_registry,
                self,
                string_table,
                path_fork,
            )
            .map_err(|error| {
                const_store_error_into_prepared_failure(
                    error,
                    string_table,
                    Some(&environment.type_environment),
                )
            })?;
            self.restore_materialised_nominal_members(
                identity,
                type_id,
                environment,
                services,
                string_table,
                path_fork,
            )?;
        }

        // Private traits are part of the declaration environment needed to resolve bounds on
        // nested retained templates. Install them after nominal shells exist, but before any
        // nested signature or bound reconstruction consumes the generated trait table.
        // Evidence rows also install the methods they name, so calls through them resolve.
        install_private_semantic_closure(
            self,
            context,
            environment,
            services,
            string_table,
            path_fork,
        )?;
        for identity in identities {
            let blueprint = &self.nominal_blueprints[identity];
            if !blueprint.has_parameter_bounds() {
                continue;
            }
            let type_id = environment
                .type_environment
                .type_id_for_canonical_identity(identity)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Materialised nominal bound owner is missing after shell installation",
                    )
                })?;
            blueprint.restore_parameter_bounds(
                type_id,
                &mut environment.type_environment,
                &environment.lookups.trait_environment,
            )?;
        }

        for callable in &self.callables {
            if self
                .declarations
                .iter()
                .any(|declaration| declaration.local_path == callable.local_path)
            {
                continue;
            }
            callable.install_requester_callable(
                context.ordered_call_descriptors.get(&callable.target),
                environment,
                services,
                self,
                string_table,
                path_fork,
            )?;
        }

        for local_path_components in &self.local_declarations {
            let local_path = *local_path_components;
            if let Some(constant) = context
                .semantic_closure
                .constants
                .iter()
                .find(|constant| constant.local_path == *local_path_components)
            {
                let type_id = intern_generated_canonical_type(
                    &constant.type_identity,
                    &mut environment.type_environment,
                    external_package_registry,
                    self,
                    string_table,
                    path_fork,
                )
                .map_err(|error| {
                    const_store_error_into_prepared_failure(
                        error,
                        string_table,
                        Some(&environment.type_environment),
                    )
                })?;
                let span = constant.span;
                // The const callable closure may already have installed this exact donor binding.
                // Reuse its value so shared allocations and the path's single binding stay intact.
                let value_id =
                    if let Some(value_id) = services.const_values.value_for_path(&local_path) {
                        value_id
                    } else {
                        let mut materialiser = GeneratedFoldedValueMaterialiser {
                            type_environment: &mut environment.type_environment,
                            external_registry: external_package_registry,
                            nominal_source: self,
                            module_resources: Rc::clone(&module_resources),
                            path_fork,
                        };
                        let value_id = import_folded_value(
                            &mut materialiser,
                            &constant.value,
                            type_id,
                            services.const_values,
                            string_table,
                            ImportedRootMetadata::new(
                                services.budget_span,
                                services.budget_owner.as_ref(),
                                span,
                            )
                            .with_sites(&constant.sites, None),
                        )
                        .map_err(|error| {
                            const_store_error_into_prepared_failure(
                                error,
                                string_table,
                                Some(&environment.type_environment),
                            )
                        })?;
                        services
                            .const_values
                            .bind_module_constant(local_path, value_id)
                            .map_err(|error| {
                                const_store_error_into_prepared_failure(
                                    error,
                                    string_table,
                                    Some(&environment.type_environment),
                                )
                            })?;
                        value_id
                    };
                let declaration = Declaration {
                    id: local_path,
                    type_id,
                    type_syntax: None,
                    value_mode: ValueMode::ImmutableReference,
                    value: DeclarationValue::Default(value_id),
                    binding_span: span,
                    config_contract: None,
                };
                let lookups = Rc::get_mut(&mut environment.lookups)
                    .expect("AST environment lookups are uniquely owned before materialisation");
                let declaration_id = match lookups
                    .declaration_table
                    .declaration_id_by_path(&local_path)
                {
                    Some(declaration_id) => declaration_id,
                    None => {
                        append_materialised_declaration(lookups, declaration.clone(), path_fork)?
                    }
                };
                Rc::make_mut(&mut lookups.resolved_module_constants).insert(declaration_id);
                continue;
            }
            if alias_projection::restore_generated_local_alias(
                self,
                context,
                environment,
                local_path,
                *local_path_components,
                external_package_registry,
                path_fork,
                string_table,
            )? {
                continue;
            }
        }

        for (path, _) in &self.const_callable_rows {
            let lookups = Rc::get_mut(&mut environment.lookups)
                .expect("AST environment lookups are uniquely owned before materialisation");
            let resolved = lookups
                .resolved_function_signatures_by_path
                .get(path)
                .cloned()
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Captured const method has no restored signature",
                    )
                })?;
            if resolved.receiver.is_none() {
                continue;
            }
            let receiver =
                materialised_receiver_key(&resolved.signature, &environment.type_environment)?;
            register_materialised_receiver_method(
                lookups,
                *path,
                receiver,
                resolved.signature,
                path_fork,
                true,
                resolved.evaluation,
            )?;
        }

        for method in &self.visibility.receiver_methods {
            // A nested generic can expose a conversion conflict for the first time
            // during replay. Keep both original sites even if the method body is dormant.
            if let Some((span, owner)) = &method.declaration {
                let lookups = Rc::get_mut(&mut environment.lookups)
                    .expect("AST lookups are unique before materialisation");
                Rc::make_mut(&mut lookups.receiver_methods)
                    .imported_method_sites
                    .insert(method.local_path, (*span, owner.clone()));
            }
            // Const methods have already been restored through retained rows or nominal imports.
            if method.evaluation == CallableEvaluation::Const {
                continue;
            }
            let method_path = method.local_path;
            if context
                .artefacts
                .iter()
                .any(|nested| nested.function_path == method_path)
            {
                continue;
            }
            if !method.generic_parameters.is_empty() {
                // Imported generic receiver methods are reprojected from their imported nominal
                // declaration. A locally-owned generic receiver method must have a retained
                // artefact, so leaving this path unresolved would hide a broken closure.
                if matches!(method.target, StableFunctionTarget::Imported(_)) {
                    continue;
                }
                return Err(InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Generic receiver method has no retained materialisation artefact",
                )
                .into());
            }
            let MaterialisedFunctionSignature {
                signature,
                function_type_id,
            } = method
                .signature
                .materialise(
                    &method_path,
                    &mut StableFunctionMaterialisationContext {
                        generic_parameter_type_ids: &[],
                        nominal_source: self,
                        type_environment: &mut environment.type_environment,
                        const_values: &mut *services.const_values,
                        budget_span: services.budget_span,
                        budget_owner: services.budget_owner.clone(),
                        path_fork,
                        external_package_registry,
                        module_resources: Rc::clone(&module_resources),
                        string_table,
                    },
                )
                .map_err(|error| {
                    const_store_error_into_prepared_failure(
                        error,
                        string_table,
                        Some(&environment.type_environment),
                    )
                })?;
            let receiver = materialised_receiver_key(&signature, &environment.type_environment)
                .or_else(|_| {
                    Ok::<ReceiverKey, InfrastructureFailure>(
                        method.receiver.materialise(string_table),
                    )
                })?;
            let declaration = Declaration {
                id: method_path,
                type_id: function_type_id,
                type_syntax: None,
                value_mode: ValueMode::ImmutableReference,
                value: DeclarationValue::Shell(DeclarationShell::Function {
                    receiver: Some(receiver.clone()),
                }),
                binding_span: None,
                config_contract: None,
            };
            let lookups = Rc::get_mut(&mut environment.lookups)
                .expect("AST environment lookups are uniquely owned before materialisation");
            if lookups
                .declaration_table
                .get_by_path(&method_path)
                .is_none()
            {
                append_materialised_declaration(lookups, declaration, path_fork)?;
            }
            Rc::make_mut(&mut lookups.resolved_function_signatures_by_path).insert(
                method_path,
                ResolvedFunctionSignature {
                    receiver: Some(receiver.clone()),
                    signature: signature.clone(),
                    evaluation: CallableEvaluation::Runtime,
                },
            );
            // WHY: the import projection can already hold this imported concrete method by path,
            // and the catalog rejects a second entry for one path. The declaration, signature,
            // and contract installs around this call are idempotent, so only the catalog entry is
            // skipped.
            let projected = matches!(method.target, StableFunctionTarget::Imported(_))
                && lookups
                    .receiver_methods
                    .by_function_path
                    .contains_key(&method_path);
            if !projected {
                register_materialised_receiver_method(
                    lookups,
                    method_path,
                    receiver,
                    signature.clone(),
                    path_fork,
                    true,
                    CallableEvaluation::Runtime,
                )?;
            }
            lookups.imported_functions_by_local_path.insert(
                method_path,
                AstImportedFunctionContract {
                    target: method.target.materialise(method_path),
                    summary: method.summary.clone().ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::GenericMaterialisation,
                            "Concrete receiver method has no retained call summary",
                        )
                    })?,
                    ordered_descriptor: context
                        .ordered_call_descriptors
                        .get(&method.target)
                        .cloned(),
                    function_type_id: Some(function_type_id),
                    return_contract: signature.return_contract.clone(),
                },
            );
        }

        let mut selected_paths = self.visibility.materialised_selected_paths();
        // A qualified call installs no name in the file's visibility.
        selected_paths.extend(
            self.body
                .qualified_references
                .iter()
                .filter_map(|(_, reference)| reference.target.declaration_path()),
        );
        for nested in &context.artefacts {
            let nested_path = nested.function_path;
            if nested.declaration_identity != self.declaration_identity
                && !selected_paths.contains(&nested_path)
            {
                continue;
            }
            let mut resolved_bounds_by_local = FxHashMap::default();
            for (slot, parameter) in nested.generic_parameters.iter().enumerate() {
                let bounds = parameter
                    .bounds
                    .iter()
                    .map(|identity| {
                        environment
                            .lookups
                            .trait_environment
                            .id_for_canonical_identity(identity)
                            .ok_or_else(|| {
                                InfrastructureFailure::internal(
                                    CompilerStage::GenericMaterialisation,
                                    "Materialised generic bound is absent from its trait closure",
                                )
                            })
                    })
                    .collect::<Result<Vec<_>, InfrastructureFailure>>()?;
                resolved_bounds_by_local.insert(TypeParameterId(slot as u32), bounds);
            }
            // Public receiver methods and public free functions share the parameter identities
            // their declaration already interned in this environment. The materialised contract
            // keeps this template's own names and bounds in a separate list over those parameters.
            let shared_parameter_owner = if let Some(nominal_origin) = nested
                .generic_parameter_owner
                .as_ref()
                .and_then(GenericDeclarationOrigin::nominal_type_origin)
            {
                let nominal_identity = CanonicalTypeIdentity::SourceNominal(nominal_origin.clone());
                let nominal_type_id = intern_generated_canonical_type(
                    &nominal_identity,
                    &mut environment.type_environment,
                    external_package_registry,
                    self,
                    string_table,
                    path_fork,
                )
                .map_err(|error| {
                    const_store_error_into_prepared_failure(
                        error,
                        string_table,
                        Some(&environment.type_environment),
                    )
                })?;
                let nominal_parameter_list_id =
                    match environment.type_environment.get(nominal_type_id) {
                        Some(TypeDefinition::Custom(definition)) => definition.generic_parameters,
                        _ => {
                            return Err(InfrastructureFailure::internal(
                                CompilerStage::GenericMaterialisation,
                                "Generic receiver template owner is not a nominal type",
                            )
                            .into());
                        }
                    }
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::GenericMaterialisation,
                            "Generic receiver template owner has no generic parameter list",
                        )
                    })?;
                Some(nominal_parameter_list_id)
            } else {
                // WHY: the import projection registers a public free function's parameter list and
                // exported identities before the closure reinstalls its body. A fresh list here
                // would give those canonical identities a second TypeId in this environment.
                environment
                    .lookups
                    .generic_function_templates_by_path
                    .get(&nested_path)
                    .filter(|template| {
                        template.declaration_identity.as_ref() == Some(&nested.declaration_identity)
                    })
                    .map(|template| template.generic_parameter_list_id)
            };
            let (generic_parameter_list_id, generic_parameter_type_ids) =
                if let Some(owner_list_id) = shared_parameter_owner {
                    let generic_parameter_type_ids = environment
                        .type_environment
                        .generic_parameters(owner_list_id)
                        .ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::GenericMaterialisation,
                                "Shared generic parameter owner has a missing parameter list",
                            )
                        })?
                        .parameters
                        .iter()
                        .map(|parameter| {
                            environment
                            .type_environment
                            .type_id_for_generic_parameter(parameter.id)
                            .ok_or_else(|| {
                                InfrastructureFailure::internal(
                                    CompilerStage::GenericMaterialisation,
                                    "Shared generic parameter owner parameter has no type handle",
                                )
                            })
                        })
                        .collect::<Result<Vec<_>, InfrastructureFailure>>()?;
                    if generic_parameter_type_ids.len() != nested.generic_parameters.len() {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::GenericMaterialisation,
                            "Generic template parameter count disagrees with its shared owner",
                        )
                        .into());
                    }
                    for (parameter, type_id) in nested
                        .generic_parameters
                        .iter()
                        .zip(&generic_parameter_type_ids)
                    {
                        if let Some(exported_identity) = parameter.exported_identity.as_ref() {
                            let expected_identity =
                                CanonicalTypeIdentity::GenericParameter(exported_identity.clone());
                            environment
                                .type_environment
                                .register_canonical_identity(expected_identity, *type_id)?;
                        }
                    }
                    let registration = environment
                        .type_environment
                        .register_generic_parameter_contract(
                            owner_list_id,
                            nested.generic_parameters.iter().enumerate().map(
                                |(slot, parameter)| {
                                    (
                                        TypeParameterId(slot as u32),
                                        string_table.intern(&parameter.name),
                                    )
                                },
                            ),
                            &resolved_bounds_by_local,
                        )
                        .ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::GenericMaterialisation,
                                "Materialised generic contract disagrees with its parameter owner",
                            )
                        })?;
                    (registration.list_id, generic_parameter_type_ids)
                } else {
                    // Declarations without a shared owner keep their own declaration-local parameters,
                    // even when a receiver aligns with a nominal's slots. Reusing the nominal list would
                    // lose method parameter names and overwrite another declaration's bounds.
                    let registration = environment
                        .type_environment
                        .register_generic_parameter_list(
                            nested.generic_parameters.iter().enumerate().map(
                                |(slot, parameter)| {
                                    (
                                        TypeParameterId(slot as u32),
                                        string_table.intern(&parameter.name),
                                    )
                                },
                            ),
                            &resolved_bounds_by_local,
                        );
                    let generic_parameter_type_ids = (0..nested.generic_parameters.len())
                        .map(|slot| {
                            let parameter_id = registration
                                .canonical_by_local
                                .get(&TypeParameterId(slot as u32))
                                .copied()
                                .ok_or_else(|| {
                                    InfrastructureFailure::internal(
                                        CompilerStage::GenericMaterialisation,
                                        "Materialised generic template omitted a parameter slot",
                                    )
                                })?;
                            environment
                            .type_environment
                            .type_id_for_generic_parameter(parameter_id)
                            .ok_or_else(|| {
                                InfrastructureFailure::internal(
                                    CompilerStage::GenericMaterialisation,
                                    "Materialised generic template parameter has no type handle",
                                )
                            })
                        })
                        .collect::<Result<Vec<_>, InfrastructureFailure>>()?;
                    for (slot, parameter) in nested.generic_parameters.iter().enumerate() {
                        let local_id = TypeParameterId(slot as u32);
                        let parameter_id = registration
                            .canonical_by_local
                            .get(&local_id)
                            .copied()
                            .ok_or_else(|| {
                                InfrastructureFailure::internal(
                                    CompilerStage::GenericMaterialisation,
                                    "Materialised generic template omitted a stable parameter slot",
                                )
                            })?;
                        let parameter_type_id = environment
                            .type_environment
                            .type_id_for_generic_parameter(parameter_id)
                            .ok_or_else(|| {
                                InfrastructureFailure::internal(
                                    CompilerStage::GenericMaterialisation,
                                    "Materialised generic template parameter has no type identity",
                                )
                            })?;
                        if let Some(exported_identity) = &parameter.exported_identity {
                            environment.type_environment.register_canonical_identity(
                                CanonicalTypeIdentity::GenericParameter(exported_identity.clone()),
                                parameter_type_id,
                            )?;
                        }
                    }
                    (registration.list_id, generic_parameter_type_ids)
                };
            let MaterialisedFunctionSignature {
                signature,
                function_type_id,
                ..
            } = nested
                .signature
                .materialise(
                    &nested_path,
                    &mut StableFunctionMaterialisationContext {
                        generic_parameter_type_ids: &generic_parameter_type_ids,
                        nominal_source: nested,
                        type_environment: &mut environment.type_environment,
                        const_values: &mut *services.const_values,
                        budget_span: services.budget_span,
                        budget_owner: services.budget_owner.clone(),
                        path_fork,
                        external_package_registry,
                        module_resources: Rc::clone(&module_resources),
                        string_table,
                    },
                )
                .map_err(|error| {
                    const_store_error_into_prepared_failure(
                        error,
                        string_table,
                        Some(&environment.type_environment),
                    )
                })?;
            let receiver = if nested.receiver.is_some() {
                Some(materialised_receiver_key(
                    &signature,
                    &environment.type_environment,
                )?)
            } else {
                None
            };
            let source_file = nested.source_file;
            let body = if nested.declaration_identity == self.declaration_identity {
                materialised_self_body
                    .take()
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(CompilerStage::GenericMaterialisation,
                            "generated materialisation consumed its root generic body more than once",
                        )
                    })?
                    .into_generic_body()?
            } else {
                nested
                    .body
                    .materialise(source_file, path_fork)?
                    .into_generic_body()?
            };
            let template = GenericFunctionTemplate {
                function_path: nested_path,
                source_file,
                declaration_identity: Some(nested.declaration_identity.clone()),
                generic_parameter_owner: nested.generic_parameter_owner.clone(),
                generic_parameter_list_id,
                signature: signature.clone(),
                fast_math: nested.fast_math,
                required_constraints: nested.required_constraints,
                symbolic_guarantee_dependencies: Default::default(),
                body_tokens: Some(body),
                declaration_span: nested.declaration_span,
            };
            let lookups = Rc::get_mut(&mut environment.lookups)
                .expect("AST environment lookups are uniquely owned before materialisation");
            lookups
                .generic_function_templates_by_path
                .insert(nested_path, template);
            Rc::make_mut(&mut lookups.resolved_function_signatures_by_path).insert(
                nested_path,
                ResolvedFunctionSignature {
                    receiver: receiver.clone(),
                    signature: signature.clone(),
                    evaluation: CallableEvaluation::Runtime,
                },
            );
            if let Some(receiver) = receiver.clone() {
                // WHY: a nested method is value-carried only when this materialisation captured it
                // through a receiver value. Every other nested method stays reachable by path alone,
                // so a provider-private method cannot widen value lookup in the consumer.
                let value_carried = self
                    .visibility
                    .receiver_methods
                    .iter()
                    .any(|method| method.local_path == nested_path);
                // The nominal projection can already own the catalog entry. Its canonical
                // public origin stays intact while the retained body replaces the stub above.
                let projected = lookups
                    .receiver_methods
                    .by_function_path
                    .get(&nested_path)
                    .is_some_and(|method| {
                        matches!(&nested.declaration_identity, GeneratedDeclarationIdentity::Public(origin)
                            if method.imported_origin.as_ref() == Some(origin))
                    });
                if !projected {
                    register_materialised_receiver_method(
                        lookups,
                        nested_path,
                        receiver,
                        signature.clone(),
                        path_fork,
                        value_carried,
                        CallableEvaluation::Runtime,
                    )?;
                }
            }
            if lookups
                .declaration_table
                .get_by_path(&nested_path)
                .is_none()
            {
                append_materialised_declaration(
                    lookups,
                    Declaration {
                        id: nested_path,
                        type_id: function_type_id,
                        type_syntax: None,
                        value_mode: ValueMode::ImmutableReference,
                        value: DeclarationValue::Shell(DeclarationShell::Function { receiver }),
                        binding_span: None,
                        config_contract: None,
                    },
                    path_fork,
                )?;
            }
        }
        if materialised_self_body.is_some() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "generated materialisation did not install its root generic body",
            )
            .into());
        }
        // Callable signatures can intern private result/member types that were never spelled in
        // this body's source visibility. Publish their canonical HIR shells only after signatures
        // are restored; do not register source aliases or make these declarations name-visible.
        self.publish_materialised_nominal_shells(environment, services, string_table, path_fork)?;
        for nested in &context.artefacts {
            if nested.declaration_identity != self.declaration_identity {
                nested.publish_materialised_nominal_shells(
                    environment,
                    services,
                    string_table,
                    path_fork,
                )?;
            }
        }
        Ok(())
    }

    /// Restore member views without installing a source-visible binding.
    fn restore_materialised_nominal_members(
        &self,
        identity: &CanonicalTypeIdentity,
        type_id: TypeId,
        environment: &mut AstModuleEnvironment,
        services: &mut GeneratedValueMaterialisationServices<'_>,
        string_table: &mut StringTable,
        path_fork: &mut PathInternerFork,
    ) -> Result<(), PreparedFailure> {
        let Some(blueprint) = self.nominal_blueprints.get(identity) else {
            return Ok(());
        };
        let Some(nominal_path) = environment.type_environment.nominal_path(type_id).copied() else {
            return Ok(());
        };
        let lookups = Rc::get_mut(&mut environment.lookups)
            .expect("AST environment lookups are uniquely owned before materialisation");
        if !lookups
            .resolved_struct_fields_by_path
            .contains_key(&nominal_path)
            && let Some(fields) = materialised_struct_fields(
                type_id,
                &mut environment.type_environment,
                blueprint,
                self,
                services,
                string_table,
                path_fork,
            )
            .map_err(|error| {
                const_store_error_into_prepared_failure(
                    error,
                    string_table,
                    Some(&environment.type_environment),
                )
            })?
        {
            Rc::make_mut(&mut lookups.resolved_struct_fields_by_path).insert(nominal_path, fields);
        }
        if !blueprint.definition.variants.is_empty()
            && !lookups
                .choice_variant_shells_by_path
                .contains_key(&nominal_path)
        {
            let variants = materialised_variant_shells(
                type_id,
                &mut environment.type_environment,
                blueprint,
                self,
                services,
                string_table,
                path_fork,
            )
            .map_err(|error| {
                const_store_error_into_prepared_failure(
                    error,
                    string_table,
                    Some(&environment.type_environment),
                )
            })?;
            Rc::make_mut(&mut lookups.choice_variant_shells_by_path).insert(nominal_path, variants);
        }
        Ok(())
    }

    fn publish_materialised_nominal_shells(
        &self,
        environment: &mut AstModuleEnvironment,
        services: &mut GeneratedValueMaterialisationServices<'_>,
        string_table: &mut StringTable,
        path_fork: &mut crate::compiler_frontend::symbols::path_interner::PathInternerFork,
    ) -> Result<(), PreparedFailure> {
        for identity in self
            .nominals
            .iter()
            .map(|nominal| &nominal.identity)
            .chain(self.nominal_blueprints.keys())
        {
            let Some(type_id) = environment
                .type_environment
                .type_id_for_canonical_identity(identity)
            else {
                continue;
            };
            let Some(TypeDefinition::Custom(definition)) =
                environment.type_environment.get(type_id)
            else {
                continue;
            };
            let nominal_path = definition.path;
            let has_variants = definition.has_variants();
            self.restore_materialised_nominal_members(
                identity,
                type_id,
                environment,
                services,
                string_table,
                path_fork,
            )?;
            // Generic constructors need their defaults even when their signature was interned
            // late. Their concrete instances, not the generic declaration, supply HIR shells.
            if environment
                .type_environment
                .generic_parameter_list_id_for_type(type_id)
                .is_some()
            {
                continue;
            }
            if has_variants {
                if !environment
                    .lookups
                    .imported_choice_definitions
                    .iter()
                    .any(|definition| definition.nominal_path == nominal_path)
                {
                    Rc::get_mut(&mut environment.lookups)
                        .expect("AST environment lookups are uniquely owned before materialisation")
                        .imported_choice_definitions
                        .push(crate::compiler_frontend::ast::AstChoiceDefinition { nominal_path });
                }
                continue;
            }
            if environment
                .lookups
                .imported_struct_definitions
                .iter()
                .any(|definition| definition.nominal_path == nominal_path)
            {
                continue;
            }
            Rc::get_mut(&mut environment.lookups)
                .expect("AST environment lookups are uniquely owned before materialisation")
                .imported_struct_definitions
                .push(AstImportedStructDefinition { nominal_path });
        }
        Ok(())
    }
}

pub(super) fn materialised_receiver_key(
    signature: &FunctionSignature,
    type_environment: &TypeEnvironment,
) -> Result<ReceiverKey, InfrastructureFailure> {
    let receiver_type_id = signature
        .parameters
        .first()
        .map(|parameter| parameter.type_id)
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Receiver method has no receiver parameter",
            )
        })?;
    type_environment
        .receiver_key_for_type_id(receiver_type_id)
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Receiver method parameter does not resolve to a nominal receiver",
            )
        })
}

/// Installs a materialised receiver method so generic bodies can dispatch it by function path.
///
/// WHAT: `value_carried` decides whether a value of `receiver` also reaches the method. Callers
/// pass true only for a method the materialised body captured, by name or through a value; every
/// captured method was value-carried where the body was declared.
/// WHY: a materialised body may call provider-private methods that no receiver value carries.
/// Admitting those to value-carried lookup would make them callable from any file holding such
/// a value.
fn register_materialised_receiver_method(
    lookups: &mut AstModuleLookups,
    function_path: PathId,
    receiver: ReceiverKey,
    signature: FunctionSignature,
    path_fork: &crate::compiler_frontend::symbols::path_interner::PathInternerFork,
    value_carried: bool,
    evaluation: CallableEvaluation,
) -> Result<(), InfrastructureFailure> {
    let method_name = path_fork.component(function_path).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::GenericMaterialisation,
            "Materialised receiver method path has no final method-name component",
        )
    })?;
    let entry = ReceiverMethodEntry {
        function_path,
        evaluation,
        imported_origin: None,
        receiver,
        source_file: path_fork.parent(function_path).unwrap_or(PathId::ROOT),
        declaration_span: None,
        receiver_mutable: signature
            .parameters
            .first()
            .is_some_and(|parameter| parameter.value_mode.is_mutable()),
        value_carried,
        signature,
    };
    if !Rc::make_mut(&mut lookups.receiver_methods).insert_unique(method_name, entry) {
        return Err(InfrastructureFailure::internal(
            CompilerStage::GenericMaterialisation,
            "Materialised receiver method path was registered more than once",
        ));
    }
    Ok(())
}

pub(super) fn append_materialised_declaration(
    lookups: &mut AstModuleLookups,
    declaration: Declaration,
    path_fork: &crate::compiler_frontend::symbols::path_interner::PathInternerFork,
) -> Result<
    crate::compiler_frontend::ast::module_ast::environment::DeclarationId,
    InfrastructureFailure,
> {
    let path = declaration.id;
    Rc::get_mut(&mut lookups.declaration_table)
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "AST declaration table was shared during generated materialisation",
            )
        })?
        .append_for_construction(declaration, path_fork)
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                format!("Materialised declaration path {path:?} was registered more than once",),
            )
        })
}

pub(super) struct StableFunctionMaterialisationContext<'a, N: MaterialisationNominalSource> {
    pub(super) generic_parameter_type_ids: &'a [TypeId],
    pub(super) nominal_source: &'a N,
    pub(super) type_environment: &'a mut TypeEnvironment,
    pub(super) const_values:
        &'a mut crate::compiler_frontend::ast::const_values::store::ConstValueStore,
    pub(super) external_package_registry: &'a ExternalPackageRegistry,
    pub(super) module_resources: Rc<RefCell<ModuleResourceTable>>,
    pub(super) path_fork:
        &'a mut crate::compiler_frontend::symbols::path_interner::PathInternerFork,
    pub(super) string_table: &'a mut StringTable,
    pub(super) budget_span: Option<SourceSpan>,
    pub(super) budget_owner: Option<FrozenIdentityHandle>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SignatureDefaults {
    Invocation,
    /// The structural matcher compares types, access and guarantees, not default values.
    SignatureMatching,
}

impl StableFunctionSignature {
    pub(super) fn materialise<N: MaterialisationNominalSource>(
        &self,
        function_path: &PathId,
        context: &mut StableFunctionMaterialisationContext<'_, N>,
    ) -> Result<MaterialisedFunctionSignature, ConstValueStoreError> {
        self.materialise_with_defaults(function_path, context, SignatureDefaults::Invocation)
    }

    pub(super) fn materialise_with_defaults<N: MaterialisationNominalSource>(
        &self,
        function_path: &PathId,
        context: &mut StableFunctionMaterialisationContext<'_, N>,
        defaults: SignatureDefaults,
    ) -> Result<MaterialisedFunctionSignature, ConstValueStoreError> {
        let mut parameters = Vec::with_capacity(self.parameters.len());
        for parameter in &self.parameters {
            let name = context.string_table.intern(&parameter.name);
            let parameter_path = context
                .path_fork
                .try_intern_child(*function_path, name)
                .ok_or_else(|| {
                    token_lexical::compiler_capacity_exceeded(
                        CapacityResource::PathNodes,
                        parameter.span,
                    )
                })?;
            let mut callback = None;
            let type_id = match &parameter.parameter_type {
                StableParameterType::Value(blueprint) => intern_materialisation_type_blueprint(
                    blueprint,
                    context.generic_parameter_type_ids,
                    context.nominal_source,
                    context.type_environment,
                    context.external_package_registry,
                    context.string_table,
                    context.path_fork,
                )?,
                StableParameterType::Callback {
                    signature,
                    constraints,
                    constraint_sites,
                } => {
                    let materialised =
                        signature.materialise_with_defaults(&parameter_path, context, defaults)?;
                    callback = Some(Arc::new(CallbackContract {
                        signature: materialised.signature,
                        constraints: *constraints,
                        constraint_sites: *constraint_sites,
                    }));
                    materialised.function_type_id
                }
            };
            let parameter_span = parameter.span;
            let default = if defaults == SignatureDefaults::Invocation
                && let Some(default) = parameter.folded_default.as_ref()
            {
                let mut materialiser = GeneratedFoldedValueMaterialiser {
                    type_environment: &mut *context.type_environment,
                    external_registry: context.external_package_registry,
                    nominal_source: context.nominal_source,
                    module_resources: Rc::clone(&context.module_resources),
                    path_fork: context.path_fork,
                };
                let value_id = import_folded_value(
                    &mut materialiser,
                    default,
                    type_id,
                    context.const_values,
                    context.string_table,
                    ImportedRootMetadata::new(
                        context.budget_span,
                        context.budget_owner.as_ref(),
                        parameter_span,
                    )
                    .with_sites(&parameter.default_sites, None),
                )?;
                Some(value_id)
            } else {
                None
            };
            parameters.push(FunctionParameter {
                id: parameter_path,
                type_id,
                value_mode: parameter.value_mode,
                default,
                binding_span: parameter_span,
                callback,
            });
        }
        let return_contract = match &self.return_contract {
            StableFunctionReturnContract::Returns(returns) => {
                let success_type_ids = returns
                    .success
                    .iter()
                    .map(|returned| {
                        intern_materialisation_type_blueprint(
                            returned,
                            context.generic_parameter_type_ids,
                            context.nominal_source,
                            context.type_environment,
                            context.external_package_registry,
                            context.string_table,
                            context.path_fork,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let error_return = returns
                    .error
                    .as_ref()
                    .map(|error| {
                        intern_materialisation_type_blueprint(
                            error,
                            context.generic_parameter_type_ids,
                            context.nominal_source,
                            context.type_environment,
                            context.external_package_registry,
                            context.string_table,
                            context.path_fork,
                        )
                    })
                    .transpose()?;
                FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                    success_type_ids,
                    error_return,
                ))
            }
            StableFunctionReturnContract::Never => FunctionReturnContract::Never,
        };
        let signature = FunctionSignature {
            parameters,
            return_contract,
        };
        let function_type_id =
            intern_resolved_function_signature(&signature, context.type_environment);
        Ok(MaterialisedFunctionSignature {
            signature,
            function_type_id,
        })
    }
}

impl super::stable_types::StableCallableBinding {
    /// Reconstruct one concrete callable's canonical signature, including folded defaults.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn materialise_requester_contract<N: MaterialisationNominalSource>(
        &self,
        local_path: PathId,
        ordered_descriptor: Option<&Arc<OrderedDescriptor>>,
        environment: &mut AstModuleEnvironment,
        services: &mut GeneratedValueMaterialisationServices<'_>,
        nominal_source: &N,
        string_table: &mut StringTable,
        path_fork: &mut crate::compiler_frontend::symbols::path_interner::PathInternerFork,
    ) -> Result<AstImportedFunctionContract, PreparedFailure> {
        let MaterialisedFunctionSignature {
            signature,
            function_type_id,
        } = self
            .signature
            .materialise(
                &local_path,
                &mut StableFunctionMaterialisationContext {
                    generic_parameter_type_ids: &[],
                    nominal_source,
                    type_environment: &mut environment.type_environment,
                    const_values: &mut *services.const_values,
                    budget_span: services.budget_span,
                    budget_owner: services.budget_owner.clone(),
                    external_package_registry: services.external_registry,
                    module_resources: Rc::clone(&services.module_resources),
                    path_fork,
                    string_table,
                },
            )
            .map_err(|error| {
                const_store_error_into_prepared_failure(
                    error,
                    string_table,
                    Some(&environment.type_environment),
                )
            })?;
        let lookups = Rc::get_mut(&mut environment.lookups)
            .expect("AST environment lookups are uniquely owned before materialisation");
        if lookups.declaration_table.get_by_path(&local_path).is_none() {
            append_materialised_declaration(
                lookups,
                Declaration {
                    id: local_path,
                    type_id: function_type_id,
                    type_syntax: None,
                    value_mode: ValueMode::ImmutableReference,
                    value: DeclarationValue::Shell(DeclarationShell::Function { receiver: None }),
                    binding_span: None,
                    config_contract: None,
                },
                path_fork,
            )?;
        }
        let contract_returns = signature.return_contract.clone();
        Rc::make_mut(&mut lookups.resolved_function_signatures_by_path).insert(
            local_path,
            ResolvedFunctionSignature {
                receiver: None,
                signature,
                evaluation: CallableEvaluation::Runtime,
            },
        );
        Ok(AstImportedFunctionContract {
            target: self.target.materialise(local_path),
            summary: self.summary.clone(),
            ordered_descriptor: ordered_descriptor.cloned(),
            function_type_id: Some(function_type_id),
            return_contract: contract_returns,
        })
    }

    /// Materialise this callable into a generated environment and register its contract as
    /// imported. The artefact callable loop and private evidence both install through here.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn install_requester_callable<N: MaterialisationNominalSource>(
        &self,
        ordered_descriptor: Option<&Arc<OrderedDescriptor>>,
        environment: &mut AstModuleEnvironment,
        services: &mut GeneratedValueMaterialisationServices<'_>,
        nominal_source: &N,
        string_table: &mut StringTable,
        path_fork: &mut crate::compiler_frontend::symbols::path_interner::PathInternerFork,
    ) -> Result<(), PreparedFailure> {
        let contract = self.materialise_requester_contract(
            self.local_path,
            ordered_descriptor,
            environment,
            services,
            nominal_source,
            string_table,
            path_fork,
        )?;
        Rc::get_mut(&mut environment.lookups)
            .expect("AST environment lookups are uniquely owned before materialisation")
            .imported_functions_by_local_path
            .insert(self.local_path, contract);
        Ok(())
    }
}
