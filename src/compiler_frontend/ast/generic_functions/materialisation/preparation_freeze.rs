//! Declaring-module preparation capture and publication freeze.
use super::super::{GenericFunctionBody, GenericFunctionTemplate};
use super::artefact_emit::ModuleMaterialisationContext;
use super::frozen_syntax::{
    SharedDonorIdentity, StableBodyCaptureFacts, StableBodySyntax, StableQualifiedReference,
};
use super::nominal_blueprints::NominalMaterialisationBlueprint;
use super::semantic_closure::{
    StableBodyNames, StableLocalAlias, StableLocalConstant, StableNominalClosure,
    StableSemanticClosure, TemplateNominalRoots, stable_body_symbol_names,
};
use super::sidecar_build::bootstrap_call_summary_from_signature;
use super::stable_types::{
    ConstFunctionArtefact, GenericTemplateArtefact, MaterialisationNominalSource,
    StableCallableBinding, StableConstCallee, StableConversionProbe, StableDeclarationBinding,
    StableFunctionParameter, StableFunctionReturnContract, StableFunctionSignature,
    StableFunctionTarget, StableGenericCallableContract, StableGenericParameter,
    StableImportedConstCallee, StableNominalBinding, StableParameterType, StableReceiverKey,
    StableReceiverMethod, StableReturns,
};
use super::visibility::{
    StableExternalSymbol, StableFileVisibility, StableNamespaceBinding, StableVisibleDeclaration,
};
use crate::compiler_frontend::ast::AstImportedFunctionContract;
use crate::compiler_frontend::ast::ast_nodes::{ChoiceVariant, Declaration};
use crate::compiler_frontend::ast::const_values::store::{
    ConstExecutionMeter, ConstValueId, ConstValueStore,
};
use crate::compiler_frontend::ast::module_ast::environment::{
    AstModuleLookups, RetainedConstCallable,
};
use crate::compiler_frontend::ast::module_ast::scope_context::{
    ConstFunctionExecutables, Stage0ResolutionFacts,
};
use crate::compiler_frontend::ast::receiver_methods::ReceiverMethodCatalog;
use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
use crate::compiler_frontend::ast::type_resolution::{
    ResolvedFunctionSignature, ResolvedTypeAlias,
};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalTraitIdentity, CanonicalTypeIdentity, CanonicalTypeProjectionContext,
    ExportedGenericParameterIdentity, GenericDeclarationOrigin, ModulePrivateNominalIdentity,
    ModulePrivateTraitIdentity, custom_member_route,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::{CompilerStage, PreparedFailure};
use crate::compiler_frontend::datatypes::ReceiverKey;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{
    GenericParameterId, GenericParameterListId, TypeId,
};
use crate::compiler_frontend::datatypes::{CallableEvaluation, FunctionReturnContract};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::folded_value::{
    FoldedValueGenericParameterResolver, FoldedValueProjectionContext, PublicFoldedValue,
    convert_const_value_to_folded_value,
};
use crate::compiler_frontend::headers::binding_environment::{
    HeaderBindingEnvironment, SourceDeclarationTarget, SourceFunctionTarget,
};

use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::paths::path_syntax::PathSyntaxId;
use crate::compiler_frontend::public_call_summary::PublicCallSummary;
use crate::compiler_frontend::public_call_summary::typed::lane::OrderedDescriptor;
use crate::compiler_frontend::public_interface::{
    ConcreteCallSummaryRecord, PublicDeclarationRecord, PublicSemanticInterface,
    reachable_receiver_summary_origins,
};
use crate::compiler_frontend::semantic_identity::{
    GeneratedDeclarationIdentity, ModulePrivateExecutableCategory, ModulePrivateExecutableIdentity,
    ModuleRootRole, OriginDeclarationId, OriginFunctionId, OriginTraitId, OriginTypeCategory,
    OriginTypeId, StableModuleOriginIdentity,
};
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceId, SourceSpan};
use crate::compiler_frontend::source_module_origin::SourceModuleOriginTable;
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};

use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::traits::environment::TraitEnvironment;
use crate::compiler_frontend::traits::evidence::TraitEvidenceEnvironment;
use crate::compiler_frontend::traits::ids::TraitId;

use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::{OnceCell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
/// Construction-only snapshot used to project stable generic inputs before executable lowering.
pub(crate) struct ModuleMaterialisationCapture {
    pub(crate) string_table: StringTable,
    /// Shares one frozen declaring identity across every retained body captured at detach.
    donor_identity_cache: Rc<OnceCell<SharedDonorIdentity>>,
    /// Original declaring facts remain authoritative when generated builds retain nested bodies.
    inherited_stable_context: Option<ModuleMaterialisationContext>,
    inherited_probe_surface: Option<Rc<ConversionProbeSurface>>,
    /// Requester-owned declaring modules remain separate from the generated body's provider.
    retained_declaring_contexts: Vec<Arc<ModuleMaterialisationContext>>,
    pub(crate) module_origin: Option<StableModuleOriginIdentity>,
    /// Flattened declarations keep their own author, not the enclosing executable's.
    synthetic_origins: Option<Arc<SourceModuleOriginTable>>,
    source_roles_by_path: FxHashMap<PathId, (ModuleRootRole, Option<SourceId>)>,
    source_files_by_declaration: FxHashMap<PathId, PathId>,
    pub(crate) public_source_trait_origins:
        Arc<FxHashMap<PathId, crate::compiler_frontend::semantic_identity::OriginTraitId>>,
    pub(crate) stage0_resolution_facts: Option<Arc<Stage0ResolutionFacts>>,
    pub(crate) frozen_identity_handle: FrozenIdentityHandle,
    pub(crate) type_environment: TypeEnvironment,
    pub(crate) binding_environment: Rc<HeaderBindingEnvironment>,
    /// Value-carried receiver methods that generated bodies reach through their receiver values.
    pub(crate) receiver_methods: Rc<ReceiverMethodCatalog>,
    pub(crate) imported_functions_by_local_path: FxHashMap<PathId, AstImportedFunctionContract>,
    // Stable projection borrows the completed lookup owners only until detach consumes capture.
    // Generated builds reconstruct fresh AST tables from the detached canonical facts.
    pub(crate) resolved_struct_fields_by_path: Rc<FxHashMap<PathId, Vec<Declaration>>>,
    pub(crate) choice_variant_shells_by_path: Rc<FxHashMap<PathId, Vec<ChoiceVariant>>>,
    pub(crate) resolved_function_signatures_by_path:
        Rc<FxHashMap<PathId, ResolvedFunctionSignature>>,
    pub(crate) generic_function_templates_by_path: FxHashMap<PathId, GenericFunctionTemplate>,
    /// Const function bodies retained for cross-module compile-time execution.
    ///
    /// WHAT: one canonical source view per locally authored const function body.
    /// WHY: a consuming module reparses this view into its own expression store; retaining the
    ///      canonical owner avoids a second token representation and keeps provider HIR local.
    const_function_executables: ConstFunctionExecutables,
    pub(crate) const_function_bodies_by_path: FxHashMap<PathId, GenericFunctionBody>,
    pub(super) generic_template_paths_by_identity: FxHashMap<GeneratedDeclarationIdentity, PathId>,
    pub(crate) resolved_type_aliases_by_path: Rc<FxHashMap<PathId, ResolvedTypeAlias>>,
    pub(crate) nominal_type_ids_by_path: Rc<FxHashMap<PathId, TypeId>>,
    pub(super) source_nominal_paths: Rc<FxHashSet<PathId>>,
    public_trait_paths: FxHashSet<PathId>,
    pub(super) nominal_blueprints:
        FxHashMap<CanonicalTypeIdentity, NominalMaterialisationBlueprint>,
    pub(crate) trait_environment: Rc<TraitEnvironment>,
    pub(crate) trait_evidence_environment: TraitEvidenceEnvironment,
    pub(crate) external_package_registry: Arc<ExternalPackageRegistry>,
    pub(crate) style_directives: StyleDirectiveRegistry,
    pub(crate) template_const_loop_iteration_limit: usize,
}

/// Accumulates declaring identities and contracts before the expression-free detach boundary.
pub(crate) struct ModuleMaterialisationPreparationBuilder {
    pub(super) context: ModuleMaterialisationCapture,
}

/// Detached generic inputs. No declaration, default expression or AST lookup owner survives here.
#[derive(Clone)]
pub(crate) struct ModuleMaterialisationPreparation {
    pub(super) stable_context: Arc<ModuleMaterialisationContext>,
    retained_declaring_contexts: Vec<Arc<ModuleMaterialisationContext>>,
    pub(super) callable_contracts: Box<[StableCallableBinding]>,
    pub(super) generic_callable_contracts: Rc<[StableGenericCallableContract]>,
    pub(super) probe_surface: Option<Rc<ConversionProbeSurface>>,
    pub(super) nominal_bindings: Box<[StableNominalBinding]>,
    pub(crate) string_table: StringTable,
    pub(crate) frozen_identity_handle: FrozenIdentityHandle,
    pub(crate) type_environment: Rc<TypeEnvironment>,
    pub(crate) trait_environment: Rc<TraitEnvironment>,
    pub(crate) trait_evidence_environment: TraitEvidenceEnvironment,
    pub(crate) external_package_registry: Arc<ExternalPackageRegistry>,
    pub(crate) style_directives: StyleDirectiveRegistry,
    pub(crate) template_const_loop_iteration_limit: usize,
    /// Requester module's aggregate const-work meter.
    ///
    /// Generated sidecars and their nested requests share this handle, while every attempt keeps
    /// its own step counter and every sidecar keeps its own folded-value store.
    pub(crate) const_execution_meter: Rc<RefCell<ConstExecutionMeter>>,
    pub(super) nominal_blueprints:
        FxHashMap<CanonicalTypeIdentity, NominalMaterialisationBlueprint>,
}

/// An expression-free index into the requester's existing callable contracts. Nested
/// replay can ask about the same private value without installing its receiver surface.
pub(super) struct ConversionProbeSurface {
    pub(super) methods: FxHashMap<CanonicalTypeIdentity, FxHashMap<StringId, ProbeCallable>>,
    pub(super) generic_callable_contracts: Rc<[StableGenericCallableContract]>,
    pub(super) types: Rc<TypeEnvironment>,
    pub(super) traits: Rc<TraitEnvironment>,
    pub(super) owner: FrozenIdentityHandle,
    pub(super) parent: Option<Rc<ConversionProbeSurface>>,
}

pub(super) struct ProbeCallable {
    pub(super) source_file: PathId,
    pub(super) target: ProbeCallableTarget,
}

pub(super) enum ProbeCallableTarget {
    Concrete {
        path: PathId,
        signature: Arc<StableFunctionSignature>,
    },
    Generic(usize),
}

/// Summary convergence mutates only stable facts after the executable AST has been released.
pub(crate) struct ModuleMaterialisationPreparedBuilder {
    pub(super) context: ModuleMaterialisationPreparation,
}

/// Declaring-module facts captured together before AST finalisation releases its local owners.
pub(crate) struct ModuleMaterialisationEnvironmentInput<'a> {
    pub(crate) lookups: &'a AstModuleLookups,
    pub(crate) source_files_by_declaration: FxHashMap<PathId, PathId>,
    pub(crate) type_environment: &'a TypeEnvironment,
    pub(crate) public_trait_paths: FxHashSet<PathId>,
    pub(crate) synthetic_origins: Option<Arc<SourceModuleOriginTable>>,
    pub(crate) module_origin: Option<StableModuleOriginIdentity>,
    pub(crate) public_source_trait_origins:
        Arc<FxHashMap<PathId, crate::compiler_frontend::semantic_identity::OriginTraitId>>,
    pub(crate) stage0_resolution_facts: Option<Arc<Stage0ResolutionFacts>>,
    pub(crate) frozen_identity_handle: FrozenIdentityHandle,
    pub(crate) string_table: &'a StringTable,
    pub(crate) template_const_loop_iteration_limit: usize,
}

/// Transient installer roots shared by closure projection and the artefact that consumes it.
struct TemplateDeclarationSelection<'template> {
    template: &'template GenericFunctionTemplate,
    generic_parameters: Box<[StableGenericParameter]>,
    referenced_names: FxHashSet<String>,
    selected_paths: FxHashSet<PathId>,
    declarations: Box<[StableDeclarationBinding]>,
    unnamed_receiver_roots: Box<[OriginTypeId]>,
    receiver_summary_origins: Box<[OriginFunctionId]>,
    private_trait_roots: FxHashSet<CanonicalTraitIdentity>,
    member_calls: FxHashSet<String>,
    /// Receiver paths reached through an authored member call or a checked selection.
    receiver_paths: Vec<PathId>,
    called_paths: FxHashSet<PathId>,
    local_declarations: Box<[PathId]>,
    qualified_references: Vec<(PathSyntaxId, StableQualifiedReference)>,
}

impl ModuleMaterialisationPreparationBuilder {
    pub(crate) fn from_environment(input: ModuleMaterialisationEnvironmentInput<'_>) -> Self {
        Self {
            context: ModuleMaterialisationCapture::from_environment(input),
        }
    }

    pub(super) fn inherit_stable_context(
        &mut self,
        context: &ModuleMaterialisationContext,
    ) -> Result<(), InfrastructureFailure> {
        for artefact in &context.artefacts {
            self.inherit_nominal_blueprints(artefact.as_ref())?;
        }
        self.context.inherited_stable_context = Some(context.clone());
        Ok(())
    }

    pub(super) fn inherit_requester_declaring_contexts(
        &mut self,
        requester: &ModuleMaterialisationPreparation,
    ) {
        self.context
            .inherited_probe_surface
            .clone_from(&requester.probe_surface);
        for context in
            std::iter::once(&requester.stable_context).chain(&requester.retained_declaring_contexts)
        {
            if !self
                .context
                .retained_declaring_contexts
                .iter()
                .any(|retained| Arc::ptr_eq(retained, context))
            {
                self.context
                    .retained_declaring_contexts
                    .push(Arc::clone(context));
            }
        }
    }

    pub(crate) fn context(&self) -> &ModuleMaterialisationCapture {
        &self.context
    }

    pub(crate) fn finish_preparation(
        self,
        const_values: &ConstValueStore,
        resources: &ModuleResourceTable,
        path_fork: &PathInternerFork,
    ) -> Result<ModuleMaterialisationPreparation, PreparedFailure> {
        Ok(self
            .detach(const_values, &[], resources, path_fork)?
            .context)
    }

    pub(crate) fn finalize_generic_template_identity_index(
        &mut self,
    ) -> Result<(), InfrastructureFailure> {
        self.context.rebuild_generic_template_identity_index()
    }

    pub(crate) fn detach(
        self,
        const_values: &ConstValueStore,
        declarations: &[PublicDeclarationRecord],
        resources: &ModuleResourceTable,
        path_fork: &PathInternerFork,
    ) -> Result<ModuleMaterialisationPreparedBuilder, PreparedFailure> {
        self.context
            .detach(const_values, declarations, resources, path_fork)
    }

    pub(crate) fn install_concrete_executable_contracts(
        &mut self,
        const_values: &ConstValueStore,
        module_origin: &crate::compiler_frontend::semantic_identity::StableModuleOriginIdentity,
        public_origins_by_path: &FxHashMap<PathId, OriginFunctionId>,
        public_nominal_origins_by_path: &FxHashMap<PathId, OriginTypeId>,
        resources: &ModuleResourceTable,
        path_fork: &PathInternerFork,
    ) -> Result<Vec<(PathId, ModulePrivateExecutableIdentity)>, InfrastructureFailure> {
        self.context.install_concrete_executable_contracts(
            const_values,
            module_origin,
            public_origins_by_path,
            public_nominal_origins_by_path,
            resources,
            path_fork,
        )
    }

    /// Give another view of this module's types the stable names of its own nominals.
    pub(crate) fn share_nominal_identities(
        &self,
        types: &mut TypeEnvironment,
    ) -> Result<(), InfrastructureFailure> {
        for (_, type_id) in self.context.nominal_base_types() {
            if types.canonical_identity_for_type_id(type_id).is_none()
                && let Some(identity) = self
                    .context
                    .type_environment
                    .canonical_identity_for_type_id(type_id)
            {
                types.register_canonical_identity(identity.clone(), type_id)?;
            }
        }
        Ok(())
    }

    pub(crate) fn generic_function_templates_mut(
        &mut self,
    ) -> &mut FxHashMap<PathId, GenericFunctionTemplate> {
        &mut self.context.generic_function_templates_by_path
    }

    pub(super) fn inherit_nominal_blueprints<N: MaterialisationNominalSource>(
        &mut self,
        source: &N,
    ) -> Result<(), InfrastructureFailure> {
        for (identity, blueprint) in source.nominal_blueprints() {
            if let Some(existing) = self.context.nominal_blueprints.get_mut(identity) {
                if existing != blueprint {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        format!(
                            "Generated materialisation {} disagrees on nominal blueprint {identity:?}",
                            N::SOURCE_LABEL,
                        ),
                    ));
                }
                existing.merge_provenance_from(blueprint);
            } else {
                self.context
                    .nominal_blueprints
                    .insert(identity.clone(), blueprint.clone());
            }
        }
        Ok(())
    }
}

impl ModuleMaterialisationPreparedBuilder {
    pub(crate) fn context(&self) -> &ModuleMaterialisationPreparation {
        &self.context
    }

    pub(crate) fn callables(&self) -> &[StableCallableBinding] {
        &self.context.callable_contracts
    }

    pub(crate) fn update_callable_summary(
        &mut self,
        path: &PathId,
        summary: &PublicCallSummary,
        ordered_descriptor: Option<&Arc<OrderedDescriptor>>,
    ) {
        self.context
            .update_callable_summary(path, summary, ordered_descriptor);
    }

    pub(crate) fn freeze(
        mut self,
        public_interfaces: &[&PublicSemanticInterface],
        public_origins_by_path: &FxHashMap<PathId, OriginFunctionId>,
    ) -> Result<Option<ModuleMaterialisationContext>, InfrastructureFailure> {
        // Public convergence replaces owned facts only. AST/default projection ended at detach.
        let context = Arc::make_mut(&mut self.context.stable_context);
        if context.artefacts.is_empty() && context.const_functions.is_empty() {
            return Ok(None);
        }
        // The registry resolves one published const row per stable origin, so two retained bodies
        // must never share an exported origin. Unexported helper rows keep `origin: None` and stay
        // reachable only through closure edges.
        let mut published_const_origins = FxHashSet::default();
        for row_index in 0..context.const_functions.len() {
            let function = &context.const_functions[row_index];
            let Some(origin) = public_origins_by_path.get(&function.function_path) else {
                continue;
            };
            if !published_const_origins.insert(origin.clone()) {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    format!(
                        "Public const origin {:?} was assigned to more than one retained body",
                        origin
                    ),
                ));
            }
            if function.origin.as_ref() != Some(origin) {
                Arc::make_mut(&mut context.const_functions)[row_index].origin =
                    Some(origin.clone());
            }
        }
        let mut declarations = std::mem::take(&mut context.declaration_closure).into_vec();
        for public_interface in public_interfaces {
            for declaration in &public_interface.declarations {
                if let Some(existing) = declarations
                    .iter_mut()
                    .find(|existing| existing.origin == declaration.origin)
                {
                    *existing = declaration.clone();
                } else {
                    declarations.push(declaration.clone());
                }
            }
        }
        declarations.sort_by(|left, right| left.origin.cmp(&right.origin));
        context.declaration_closure = declarations.into_boxed_slice();
        // Replace bootstrap contracts only for receivers reachable by at least one artefact.
        let mut summaries = std::mem::take(&mut context.concrete_call_summaries).into_vec();
        let detached_count = summaries.len();
        for origin in retained_receiver_summary_origins(&context.artefacts) {
            let Some((interface, record)) = public_interfaces.iter().find_map(|interface| {
                let summaries = &interface.concrete_call_summaries;
                let index = summaries
                    .binary_search_by(|record| record.origin.cmp(origin))
                    .ok()?;
                Some((*interface, &summaries[index]))
            }) else {
                continue;
            };
            match summaries[..detached_count].binary_search_by(|record| record.origin.cmp(origin)) {
                Ok(index) => summaries[index].summary = record.summary.clone(),
                Err(_) => summaries.push(record.clone()),
            }
            let target = StableFunctionTarget::Imported(origin.clone());
            if let Some(descriptor) = interface.ordered_call_descriptor(origin) {
                context
                    .ordered_call_descriptors
                    .insert(target, descriptor.clone());
            } else {
                context.ordered_call_descriptors.remove(&target);
            }
        }
        summaries.sort_unstable_by(|left, right| left.origin.cmp(&right.origin));
        context.concrete_call_summaries = summaries.into_boxed_slice();
        Ok(Some(Arc::unwrap_or_clone(self.context.stable_context)))
    }
}

impl ModuleMaterialisationPreparation {
    /// Generated requests intern into the live boundary domain, so retained requester IDs must
    /// still address an exact prefix after provider rebasing extends that domain.
    pub(super) fn validate_requester_string_prefix(
        &self,
        live_string_table: &StringTable,
    ) -> Result<(), InfrastructureFailure> {
        let requester_len = self.string_table.len();
        let compatible_prefix = live_string_table.len() >= requester_len
            && self.string_table.iter().zip(live_string_table.iter()).all(
                |((requester_id, requester), (boundary_id, boundary))| {
                    requester_id == boundary_id && requester == boundary
                },
            );
        if !compatible_prefix {
            return Err(InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "generated materialisation requester string table is not an exact prefix of the live boundary string table",
            ));
        }
        Ok(())
    }

    /// Select the exact declaring module, not a bodyless callable restored in another module.
    ///
    /// These contexts already use the live request transaction's identity domain. Keeping the
    /// whole owner preserves its source/resource/frozen authority without merging artefacts
    /// under the generated provider's module origin.
    pub(crate) fn declaring_context_for_identity(
        &self,
        identity: &GeneratedDeclarationIdentity,
    ) -> Option<(&ModuleMaterialisationContext, usize)> {
        std::iter::once(&self.stable_context)
            .chain(&self.retained_declaring_contexts)
            .find_map(|context| {
                context.declaration_rows().find_map(|(declaration, index)| {
                    (declaration == identity).then_some((context.as_ref(), index))
                })
            })
    }

    pub(super) fn callable_for_path(&self, path: &PathId) -> Option<&StableCallableBinding> {
        self.callable_contracts
            .iter()
            .find(|contract| &contract.local_path == path)
    }

    pub(super) fn generic_callable_for_path(
        &self,
        path: &PathId,
    ) -> Option<&StableGenericCallableContract> {
        let index = self
            .generic_callable_contracts
            .binary_search_by_key(path, |contract| contract.function_path)
            .ok()?;
        Some(&self.generic_callable_contracts[index])
    }

    /// Resolve a pending generated key using the original requester's callable table.
    pub(crate) fn generic_declaration_and_limits(
        &self,
        path: PathId,
    ) -> Option<(
        &GeneratedDeclarationIdentity,
        impl ExactSizeIterator<Item = &[CanonicalTraitIdentity]>,
    )> {
        let callable = self.generic_callable_for_path(&path)?;
        let limits = callable
            .generic_parameters
            .iter()
            .map(|parameter| parameter.limit.traits());
        Some((&callable.declaration_identity, limits))
    }

    pub(super) fn ordered_call_descriptor(
        &self,
        target: &super::stable_types::StableFunctionTarget,
    ) -> Option<&Arc<OrderedDescriptor>> {
        self.stable_context.ordered_call_descriptors.get(target)
    }

    fn update_callable_summary(
        &mut self,
        path: &PathId,
        summary: &PublicCallSummary,
        ordered_descriptor: Option<&Arc<OrderedDescriptor>>,
    ) {
        let stable_context = Arc::make_mut(&mut self.stable_context);
        for contract in &mut self.callable_contracts {
            if &contract.local_path == path {
                contract.summary = summary.clone();
                if let Some(descriptor) = ordered_descriptor {
                    stable_context
                        .ordered_call_descriptors
                        .insert(contract.target.clone(), descriptor.clone());
                } else {
                    stable_context
                        .ordered_call_descriptors
                        .remove(&contract.target);
                }
                if let StableFunctionTarget::Imported(origin) = &contract.target
                    && let Ok(index) = stable_context
                        .concrete_call_summaries
                        .binary_search_by(|record| record.origin.cmp(origin))
                {
                    stable_context.concrete_call_summaries[index].summary = summary.clone();
                }
            }
        }
        for artefact in &mut stable_context.artefacts {
            if !(artefact
                .callables
                .iter()
                .any(|callable| callable.local_path == *path)
                || artefact
                    .receiver_methods
                    .iter()
                    .any(|method| method.local_path == *path))
            {
                continue;
            }
            let artefact = Arc::make_mut(artefact);
            for callable in &mut artefact.callables {
                if &callable.local_path == path {
                    callable.summary = summary.clone();
                }
            }
            for method in &mut artefact.receiver_methods {
                if &method.local_path == path {
                    method.summary = Some(summary.clone());
                }
            }
        }
        // Private evidence rows keep a copy of the callable they dispatch to, so refresh it with
        // the other summary owners; a stale copy would hide return aliases from consumers that
        // install the evidence.
        stable_context
            .semantic_closure
            .update_callable_summary(path, summary);
    }
}

fn retained_receiver_summary_origins(
    artefacts: &[Arc<GenericTemplateArtefact>],
) -> FxHashSet<&OriginFunctionId> {
    artefacts
        .iter()
        .flat_map(|artefact| &artefact.receiver_summary_origins)
        .collect()
}

impl ModuleMaterialisationCapture {
    pub(super) fn frozen_method_site(
        &self,
        path: PathId,
    ) -> Option<(SourceSpan, FrozenIdentityHandle)> {
        self.receiver_methods
            .imported_method_site(path)
            .or_else(|| {
                let span = self
                    .receiver_methods
                    .by_function_path
                    .get(&path)?
                    .declaration_span?;
                Some((span, self.frozen_identity_handle.clone()))
            })
    }

    /// Freeze the declaring string domain once for the stable bodies captured at detach.
    pub(super) fn donor_identity(&self) -> &SharedDonorIdentity {
        self.donor_identity_cache
            .get_or_init(|| SharedDonorIdentity::freeze(&self.string_table))
    }

    fn detach(
        mut self,
        const_values: &ConstValueStore,
        declarations: &[PublicDeclarationRecord],
        resources: &ModuleResourceTable,
        path_fork: &PathInternerFork,
    ) -> Result<ModuleMaterialisationPreparedBuilder, PreparedFailure> {
        self.rebuild_generic_template_identity_index()?;
        let inherited_declarations = self
            .inherited_stable_context
            .iter()
            .flat_map(|context| context.artefacts.iter())
            .map(|artefact| &artefact.declaration_identity)
            .collect::<FxHashSet<_>>();
        let mut templates = self
            .generic_function_templates_by_path
            .values()
            .filter(|template| template.body_tokens.is_some())
            .filter(|template| {
                !template
                    .declaration_identity
                    .as_ref()
                    .is_some_and(|identity| inherited_declarations.contains(identity))
            })
            .collect::<Vec<_>>();
        templates.sort_by(|left, right| left.declaration_identity.cmp(&right.declaration_identity));
        let template_selections = if templates.is_empty() {
            Vec::new()
        } else {
            let public_declarations = declarations
                .iter()
                .map(|record| (&record.origin, record))
                .collect::<FxHashMap<_, _>>();
            templates
                .into_iter()
                .map(|template| {
                    self.template_declaration_selection(
                        const_values,
                        template,
                        &public_declarations,
                        path_fork,
                    )
                })
                .collect::<Result<Vec<_>, InfrastructureFailure>>()?
        };
        let retained_local_paths = template_selections
            .iter()
            .flat_map(|selection| selection.local_declarations.iter().copied())
            .collect();
        let retained_evidence = {
            let template_evidence = self.receiver_methods.template_evidence.borrow();
            template_selections
                .iter()
                .filter_map(|selection| {
                    template_evidence.get(&selection.template.generic_parameter_list_id)
                })
                .flat_map(|pairs| pairs.iter().copied())
                .collect()
        };

        let mut declaration_closure = self
            .inherited_stable_context
            .as_ref()
            .map(|context| context.declaration_closure.to_vec())
            .unwrap_or_default();
        declaration_closure.extend(
            self.binding_environment
                .imported_declarations_by_origin
                .values()
                .cloned(),
        );
        declaration_closure.extend(declarations.iter().cloned());
        declaration_closure.sort_by(|left, right| left.origin.cmp(&right.origin));
        declaration_closure.dedup_by(|left, right| left.origin == right.origin);
        let mut ordered_call_descriptors = FxHashMap::default();
        ordered_call_descriptors.extend(
            self.binding_environment
                .imported_ordered_descriptors
                .iter()
                .map(|(origin, descriptor)| {
                    (
                        StableFunctionTarget::Imported(origin.clone()),
                        descriptor.clone(),
                    )
                }),
        );
        if let Some(context) = &self.inherited_stable_context {
            ordered_call_descriptors.extend(
                context
                    .ordered_call_descriptors
                    .iter()
                    .map(|(target, descriptor)| (target.clone(), descriptor.clone())),
            );
        }
        for contract in self.imported_functions_by_local_path.values() {
            if let Some(descriptor) = &contract.ordered_descriptor
                && let Some(target) = StableFunctionTarget::capture(&contract.target)
            {
                ordered_call_descriptors
                    .entry(target)
                    .or_insert_with(|| descriptor.clone());
            }
        }
        // Private evidence rows carry their method's concrete binding, so the closure reads this
        // table. It is captured once here and reused by the callable detach below.
        let all_callable_paths = self
            .imported_functions_by_local_path
            .keys()
            .copied()
            .collect();
        let callable_contracts =
            self.stable_callable_bindings(const_values, &all_callable_paths, resources, path_fork)?;
        let semantic_closure = if let Some(declaring) = &self.inherited_stable_context {
            // Generated bodies instantiate retained declarations. Their new evidence belongs to
            // the requester preparation below, not to the original artefacts' declaring closure.
            // Those artefacts have no blueprints for the new requester's concrete types.
            declaring.semantic_closure.clone()
        } else if self.generic_function_templates_by_path.is_empty() {
            // An empty source module can still supply requester and bodyless callable contracts.
            StableSemanticClosure::default()
        } else {
            self.stable_semantic_closure(
                const_values,
                &retained_local_paths,
                &retained_evidence,
                &callable_contracts,
                resources,
                path_fork,
            )?
        };

        let (const_functions, const_path_table, const_source_string_table) =
            if let Some(declaring) = &self.inherited_stable_context {
                // Generated declarations instantiate retained templates and author no new const
                // bodies. Their private method row indexes stay in the original issuing domain.
                (
                    Arc::clone(&declaring.const_functions),
                    declaring.const_path_table.clone(),
                    declaring.const_source_string_table.clone(),
                )
            } else {
                let rows = self.freeze_const_functions(const_values, resources, path_fork)?;
                let has_rows = !rows.is_empty();
                (
                    Arc::<[_]>::from(rows),
                    has_rows.then(|| Arc::new(path_fork.snapshot_table())),
                    has_rows.then(|| Arc::new(self.string_table.freeze_snapshot())),
                )
            };
        let mut artefacts = template_selections
            .into_iter()
            .map(|selection| {
                self.freeze_template(
                    const_values,
                    selection,
                    &const_functions,
                    &semantic_closure,
                    resources,
                    path_fork,
                )
                .map(Arc::new)
            })
            .collect::<Result<Vec<_>, PreparedFailure>>()?;
        if let Some(context) = &self.inherited_stable_context {
            artefacts.extend(context.artefacts.iter().cloned());
        }
        artefacts.sort_by(|left, right| left.declaration_identity.cmp(&right.declaration_identity));
        let concrete_call_summaries =
            self.stable_receiver_summaries(&artefacts, &callable_contracts);
        let mut generic_callable_contracts = self
            .generic_function_templates_by_path
            .values()
            .map(|template| {
                let parameter_slots = self.generic_parameter_slots(template)?;
                let receiver = self
                    .resolved_function_signatures_by_path
                    .get(&template.function_path)
                    .and_then(|resolved| resolved.receiver.as_ref())
                    .map(|receiver| StableReceiverKey::capture(receiver, &self.string_table))
                    .transpose()?;
                Ok(StableGenericCallableContract {
                    declaration_identity: template.declaration_identity.clone().ok_or_else(
                        || {
                            InfrastructureFailure::internal(
                                CompilerStage::GenericMaterialisation,
                                "Generic callable contract has no stable identity",
                            )
                        },
                    )?,
                    generic_parameter_owner: template.generic_parameter_owner.clone(),
                    receiver,
                    function_path: template.function_path,
                    source_file: template.source_file,
                    declaration_span: template.declaration_span,
                    signature: self.stable_function_signature(
                        const_values,
                        &template.signature,
                        &parameter_slots,
                        resources,
                        path_fork,
                    )?,
                    generic_parameters: self.stable_generic_parameters(template)?,
                })
            })
            .collect::<Result<Box<[_]>, InfrastructureFailure>>()?;
        generic_callable_contracts.sort_unstable_by_key(|template| template.function_path);
        let nominal_bindings = self.stable_nominal_bindings(&self.nominal_blueprints);
        let mut probe_methods = FxHashMap::<_, FxHashMap<_, _>>::default();
        for ((receiver, name), entries) in &self.receiver_methods.by_receiver_and_name {
            let ReceiverKey::Custom(path) = receiver else {
                continue;
            };
            let Some(method) = entries.iter().find(|method| {
                method.value_carried
                    && self
                        .receiver_methods
                        .authored_access
                        .allows_ambient_probe(method, *name)
            }) else {
                continue;
            };
            if !method.evaluation.has_runtime_body() {
                continue;
            }
            let Some(identity) = self
                .type_environment
                .nominal_id_for_path(path)
                .and_then(|id| self.type_environment.type_id_for_nominal_id(id))
                .and_then(|type_id| {
                    self.type_environment
                        .canonical_identity_for_type_id(type_id)
                })
            else {
                continue;
            };
            let path = method.function_path;
            let target = if let Ok(index) =
                generic_callable_contracts.binary_search_by_key(&path, |row| row.function_path)
            {
                ProbeCallableTarget::Generic(index)
            } else if let Ok(index) =
                callable_contracts.binary_search_by_key(&path, |row| row.local_path)
            {
                ProbeCallableTarget::Concrete {
                    path,
                    signature: Arc::clone(&callable_contracts[index].signature),
                }
            } else {
                continue;
            };
            probe_methods.entry(identity.clone()).or_default().insert(
                *name,
                ProbeCallable {
                    source_file: method.source_file,
                    target,
                },
            );
        }
        let type_environment = Rc::new(self.type_environment);
        let generic_callable_contracts = Rc::from(generic_callable_contracts);
        let probe_surface = if probe_methods.is_empty() {
            self.inherited_probe_surface
        } else {
            Some(Rc::new(ConversionProbeSurface {
                methods: probe_methods,
                generic_callable_contracts: Rc::clone(&generic_callable_contracts),
                types: Rc::clone(&type_environment),
                traits: Rc::clone(&self.trait_environment),
                owner: self.frozen_identity_handle.clone(),
                parent: self.inherited_probe_surface,
            }))
        };
        let stable_context = ModuleMaterialisationContext {
            declaration_closure: declaration_closure.into_boxed_slice(),
            concrete_call_summaries,
            ordered_call_descriptors,
            semantic_closure,
            artefacts: artefacts.into_boxed_slice(),
            const_functions,
            module_origin: self.module_origin.clone(),
            frozen_identity_handle: self.frozen_identity_handle.clone(),
            path_table: None,
            source_string_table: None,
            const_path_table,
            const_source_string_table,
        };
        Ok(ModuleMaterialisationPreparedBuilder {
            context: ModuleMaterialisationPreparation {
                stable_context: Arc::new(stable_context),
                retained_declaring_contexts: self.retained_declaring_contexts,
                string_table: self.string_table,
                callable_contracts,
                generic_callable_contracts,
                probe_surface,
                nominal_bindings,
                frozen_identity_handle: self.frozen_identity_handle,
                type_environment,
                trait_environment: self.trait_environment,
                trait_evidence_environment: self.trait_evidence_environment,
                external_package_registry: self.external_package_registry,
                style_directives: self.style_directives,
                template_const_loop_iteration_limit: self.template_const_loop_iteration_limit,
                const_execution_meter: const_values.execution_meter(),
                nominal_blueprints: self.nominal_blueprints,
            },
        })
    }

    /// Retain every locally authored const function body as one stable publication row.
    ///
    /// WHAT: captures source syntax, the stable signature, the body's file visibility and the
    ///       selected declaration/callable closure for each const body in Stage 3 order.
    /// WHY: a consumer module reparses these retained bodies through its own expression store.
    ///      Only stable semantic facts cross the boundary, never provider `ExprId` or HIR state.
    fn freeze_const_functions(
        &self,
        const_values: &ConstValueStore,
        resources: &ModuleResourceTable,
        path_fork: &PathInternerFork,
    ) -> Result<Box<[ConstFunctionArtefact]>, PreparedFailure> {
        let mut bodies = self
            .const_function_bodies_by_path
            .keys()
            .copied()
            .collect::<Vec<_>>();
        bodies.sort();
        let mut artefacts = Vec::with_capacity(bodies.len());
        for function_path in bodies {
            if let Some(artefact) =
                self.freeze_const_function_row(function_path, const_values, resources, path_fork)?
            {
                artefacts.push(artefact);
            }
        }
        Ok(artefacts.into_boxed_slice())
    }

    /// Capture one retained const body, or `None` when the path carries no const evaluation row.
    fn freeze_const_function_row(
        &self,
        function_path: PathId,
        const_values: &ConstValueStore,
        resources: &ModuleResourceTable,
        path_fork: &PathInternerFork,
    ) -> Result<Option<ConstFunctionArtefact>, PreparedFailure> {
        let Some(resolved) = self
            .resolved_function_signatures_by_path
            .get(&function_path)
        else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Retained const function body has no resolved signature",
            )
            .into());
        };
        if resolved.evaluation != CallableEvaluation::Const {
            return Ok(None);
        }
        let body = &self.const_function_bodies_by_path[&function_path];
        let source_file = self.authored_callable_source(function_path)?;
        let capture_string_table =
            body.capture_string_table(self.donor_identity().strings().as_ref());
        let StableBodyNames {
            symbols: referenced_names,
            member_calls,
            ..
        } = stable_body_symbol_names(body, capture_string_table, false)?;
        let receiver_paths = self.receiver_paths_for_member_calls(source_file, &member_calls);
        let mut selected_paths = self.selected_visible_paths(
            &source_file,
            &referenced_names,
            &receiver_paths,
            path_fork,
            None,
        )?;
        let qualified_references =
            self.stable_qualified_references_for_body(body, &mut selected_paths, None)?;
        let signature = self.stable_function_signature(
            const_values,
            &resolved.signature,
            &FxHashMap::default(),
            resources,
            path_fork,
        )?;
        let visibility = self.stable_file_visibility(&source_file, &referenced_names)?;
        let executables = self.const_function_executables.borrow();
        let executable = executables.get(&function_path).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Retained const function has no prepared executable",
            )
        })?;
        // Declaration-time calls have already folded out of the executable. They are
        // materialisation dependencies, not additional executable recursion edges.
        let mut seen = FxHashSet::default();
        let mut callees = Vec::new();
        for &local_path in executable
            .callees
            .iter()
            .chain(&executable.declaration_callees)
        {
            if !seen.insert(local_path) {
                continue;
            }
            let imported = if self.const_function_bodies_by_path.contains_key(&local_path) {
                None
            } else {
                let receiver = self.receiver_methods.by_function_path.get(&local_path);
                let origin = receiver
                    .and_then(|method| method.imported_origin.as_ref())
                    .or_else(|| {
                        match self.binding_environment.imported_declarations_by_local_path.get(&local_path) {
                            Some(OriginDeclarationId::Function(origin)) => Some(origin),
                            _ => None,
                        }
                    })
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::GenericMaterialisation,
                            format!("Resolved const callee {local_path:?} has neither a local body nor an imported origin"),
                        )
                    })?;
                Some(StableImportedConstCallee {
                    origin: origin.clone(),
                    receiver_binding: receiver.map(|method| method.source_file),
                })
            };
            callees.push(StableConstCallee {
                local_path,
                imported,
            });
        }
        let constants =
            self.stable_selected_constants(const_values, &selected_paths, resources, path_fork)?;
        let aliases = self.stable_selected_aliases(&selected_paths)?;
        let nominal_blueprints = self
            .stable_nominal_blueprints(
                const_values,
                &selected_paths,
                std::iter::once(&signature),
                None,
                resources,
                path_fork,
            )?
            .blueprints;
        let nominals = self.stable_nominal_bindings(&nominal_blueprints);
        let content_value_at_path = |logical_path: &PathId| {
            self.stable_content_value_for_capture(const_values, logical_path, resources, path_fork)
        };
        let stage0_resolution_facts = body
            .resolution_facts()
            .map(Arc::as_ref)
            .or(self.stage0_resolution_facts.as_deref());
        let frozen_identity_handle = body
            .frozen_identity_handle()
            .cloned()
            .unwrap_or_else(|| self.frozen_identity_handle.clone());
        let body = StableBodySyntax::capture(
            body,
            source_file,
            path_fork,
            Some(self.donor_identity()),
            StableBodyCaptureFacts {
                qualified_references,
                stage0_resolution_facts,
                frozen_identity_handle,
            },
            &content_value_at_path,
        )?;
        let author = self
            .module_origin
            .as_ref()
            .map(|origin| {
                self.callable_surface_origin(origin, source_file)
                    .map(Arc::new)
            })
            .transpose()?;
        Ok(Some(ConstFunctionArtefact {
            origin: None,
            author,
            function_path,
            source_file,
            preparation_order: executable.preparation_order,
            has_receiver: resolved.receiver.is_some(),
            body,
            signature,
            visibility,
            constants,
            aliases,
            callees: callees.into_boxed_slice(),
            nominals,
            nominal_blueprints,
        }))
    }

    fn stable_content_value_for_capture(
        &self,
        const_values: &ConstValueStore,
        logical_path: &PathId,
        resources: &ModuleResourceTable,
        path_fork: &PathInternerFork,
    ) -> Result<PublicFoldedValue, PreparedFailure> {
        let content_path =
            self.content_constant_path_for_capture(const_values, logical_path, path_fork)?;
        Ok(self.stable_folded_value_at_path(const_values, &content_path, resources, path_fork)?)
    }

    /// Retain the selected module constants a const body can name.
    ///
    /// WHAT: selected constants can be authored locally or imported, so the retained body names
    ///       the provider-local binding path for both forms.
    /// WHY: the consumer reparses the body against its own const store and must bind every
    ///      provider-local constant path the body can reference.
    fn stable_selected_constants(
        &self,
        const_values: &ConstValueStore,
        selected_paths: &FxHashSet<PathId>,
        resources: &ModuleResourceTable,
        path_fork: &PathInternerFork,
    ) -> Result<Box<[StableLocalConstant]>, InfrastructureFailure> {
        let mut constants = Vec::new();
        for row in const_values.iter_module_constant_views() {
            if !selected_paths.contains(row.path) {
                continue;
            }
            let type_identity = self.stable_type_identity(row.metadata.type_id)?;
            let (value, sites) =
                self.stable_sited_value(const_values, row.id, resources, path_fork)?;
            constants.push(StableLocalConstant {
                sites,
                local_path: *row.path,
                type_identity,
                value,
                span: row.metadata.span,
            });
        }
        constants.sort_by_key(|constant| constant.local_path);
        Ok(constants.into_boxed_slice())
    }

    /// Retain the selected type aliases a const body can name.
    fn stable_selected_aliases(
        &self,
        selected_paths: &FxHashSet<PathId>,
    ) -> Result<Box<[StableLocalAlias]>, InfrastructureFailure> {
        let mut aliases = selected_paths
            .iter()
            .filter_map(|path| {
                let alias = self.resolved_type_aliases_by_path.get(path)?;
                Some(
                    self.stable_alias_target_identity(path, alias)
                        .map(|target_type_identity| StableLocalAlias {
                            local_path: *path,
                            target_type_identity,
                            declaration_span: alias.declaration_span,
                        }),
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        aliases.sort_by_key(|alias| alias.local_path);
        Ok(aliases.into_boxed_slice())
    }

    fn stable_receiver_summaries(
        &self,
        artefacts: &[Arc<GenericTemplateArtefact>],
        callable_contracts: &[StableCallableBinding],
    ) -> Box<[ConcreteCallSummaryRecord]> {
        let retained_origins = retained_receiver_summary_origins(artefacts);
        let mut retained = Vec::with_capacity(retained_origins.len());
        let mut pending_local_origins = FxHashSet::default();
        for origin in retained_origins {
            let summary = self
                .inherited_stable_context
                .as_ref()
                .and_then(|context| context.receiver_summary(origin))
                .or_else(|| {
                    self.binding_environment
                        .imported_call_summaries_by_origin
                        .get(origin)
                });
            if let Some(summary) = summary {
                retained.push(ConcreteCallSummaryRecord {
                    origin: origin.clone(),
                    summary: summary.clone(),
                });
            } else {
                pending_local_origins.insert(origin);
            }
        }

        // Public methods defined here have a resolved local contract before the facade publishes.
        if !pending_local_origins.is_empty() {
            for contract in callable_contracts {
                if let StableFunctionTarget::Imported(origin) = &contract.target
                    && pending_local_origins.remove(origin)
                {
                    retained.push(ConcreteCallSummaryRecord {
                        origin: origin.clone(),
                        summary: contract.summary.clone(),
                    });
                }
            }
        }
        retained.sort_unstable_by(|left, right| left.origin.cmp(&right.origin));
        retained.into_boxed_slice()
    }

    fn freeze_template(
        &self,
        const_values: &ConstValueStore,
        selection: TemplateDeclarationSelection<'_>,
        const_rows: &[ConstFunctionArtefact],
        semantic_closure: &StableSemanticClosure,
        resources: &ModuleResourceTable,
        path_fork: &PathInternerFork,
    ) -> Result<GenericTemplateArtefact, PreparedFailure> {
        let TemplateDeclarationSelection {
            template,
            generic_parameters,
            referenced_names,
            selected_paths,
            unnamed_receiver_roots,
            receiver_summary_origins,
            private_trait_roots,
            member_calls,
            receiver_paths,
            called_paths,
            declarations,
            local_declarations,
            qualified_references,
        } = selection;
        // Share one lazily frozen declaring-domain owner across every artefact in this freeze.
        let donor_identity = self.donor_identity();
        let declaration_identity = template.declaration_identity.clone().ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Retained generic template has no stable declaration identity",
            )
        })?;
        let body = template.body_tokens.as_ref().ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Retained generic template has no body syntax",
            )
        })?;
        let generic_parameter_owner = template.generic_parameter_owner.clone();
        let receiver = self
            .resolved_function_signatures_by_path
            .get(&template.function_path)
            .and_then(|resolved| resolved.receiver.as_ref())
            .map(|receiver| StableReceiverKey::capture(receiver, &self.string_table))
            .transpose()?;
        let parameter_slots = self.generic_parameter_slots(template)?;
        let mut conversion_probes = Vec::new();
        if let Some(probes) = self
            .receiver_methods
            .template_conversion_probes
            .borrow()
            .get(&template.generic_parameter_list_id)
        {
            let mut probes = probes.iter().copied().collect::<Vec<_>>();
            probes.sort_unstable();
            for (target, bound, resolution) in probes {
                let identity = self
                    .trait_environment
                    .canonical_identity_for_id(bound)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::GenericMaterialisation,
                            "A retained conversion limit has no canonical trait identity",
                        )
                    })?;
                let target = self.materialisation_type_blueprint(target, &parameter_slots)?;
                conversion_probes.push(StableConversionProbe {
                    target,
                    bound: identity.clone(),
                    resolution,
                });
            }
        }
        let signature = self.stable_function_signature(
            const_values,
            &template.signature,
            &parameter_slots,
            resources,
            path_fork,
        )?;
        let visibility = self.stable_file_visibility(&template.source_file, &referenced_names)?;
        let mut receiver_methods = Vec::new();
        for local_path in receiver_paths {
            if let Some(method) = self.stable_receiver_method(
                local_path,
                template.source_file,
                const_values,
                resources,
                path_fork,
            )? {
                receiver_methods.push(method);
            }
        }
        // A generic receiver becomes nominal only at instantiation, so retain method candidates
        // for authored member calls. Free calls have already been resolved during selection.
        let mut const_callable_rows = Vec::new();
        for path in &selected_paths {
            let Some(resolved) = self.resolved_function_signatures_by_path.get(path) else {
                continue;
            };
            if resolved.evaluation != CallableEvaluation::Const {
                continue;
            }
            let Some(name) = path_fork.component(*path) else {
                continue;
            };
            let name = self.string_table.resolve(name);
            if resolved.receiver.is_some() {
                if !member_calls.contains(name) {
                    continue;
                }
            } else if !called_paths.contains(path) {
                continue;
            }
            // Imported functions use the provider registry, not this declaring context.
            if self
                .binding_environment
                .imported_declarations_by_local_path
                .contains_key(path)
                || self
                    .receiver_methods
                    .by_function_path
                    .get(path)
                    .is_some_and(|method| method.imported_origin.is_some())
            {
                continue;
            }
            let index = const_rows.binary_search_by_key(path, |row| row.function_path).map_err(|_| {
                InfrastructureFailure::internal(CompilerStage::GenericMaterialisation,
                    format!("Declaring template selected const callable {path:?} without a retained body"))
            })?;
            const_callable_rows.push(RetainedConstCallable {
                local_path: *path,
                source_file: const_rows[index].source_file,
                row_index: index,
            });
        }
        const_callable_rows.sort_unstable_by_key(|callable| callable.local_path);
        let callable_paths = selected_paths
            .iter()
            .copied()
            .filter(|path| {
                self.resolved_function_signatures_by_path
                    .get(path)
                    .is_some_and(|resolved| resolved.receiver.is_none())
            })
            .collect();
        let callables =
            self.stable_callable_bindings(const_values, &callable_paths, resources, path_fork)?;
        // Retained contracts can mention nominals never named in the generic body's syntax.
        let retained_signatures = std::iter::once(&signature)
            .chain(callables.iter().map(|callable| callable.signature.as_ref()))
            .chain(receiver_methods.iter().map(|method| &method.signature));
        let evidence_rows =
            self.template_evidence_rows(template.generic_parameter_list_id, semantic_closure)?;
        let StableNominalClosure {
            blueprints: nominal_blueprints,
            private_trait_rows,
        } = self.stable_nominal_blueprints(
            const_values,
            &selected_paths,
            retained_signatures,
            Some(TemplateNominalRoots {
                semantic_closure,
                evidence_rows: &evidence_rows,
                conversion_probes: &conversion_probes,
                private_traits: private_trait_roots,
            }),
            resources,
            path_fork,
        )?;
        // Keep every already-resolved spelling of the retained nominals, not just body-visible
        // names. Imported canonical paths must survive nested sidecars and global publication.
        let nominals = self.stable_nominal_bindings(&nominal_blueprints);
        let content_value_at_path = |logical_path: &PathId| {
            self.stable_content_value_for_capture(const_values, logical_path, resources, path_fork)
        };
        let stage0_resolution_facts = body
            .resolution_facts()
            .map(std::sync::Arc::as_ref)
            .or(self.stage0_resolution_facts.as_deref());
        let frozen_identity_handle = body
            .frozen_identity_handle()
            .cloned()
            .unwrap_or_else(|| self.frozen_identity_handle.clone());

        let closes_failure_boundary = matches!(
            &declaration_identity,
            GeneratedDeclarationIdentity::Public(_)
        ) || self
            .receiver_methods
            .by_function_path
            .get(&template.function_path)
            .is_some_and(|entry| {
                path_fork
                    .try_component(template.function_path)
                    .is_some_and(|name| {
                        self.receiver_methods
                            .authored_access
                            .is_selected(&entry.receiver, name)
                    })
            });
        Ok(GenericTemplateArtefact {
            closes_failure_boundary,
            declaration_identity,
            generic_parameter_owner,
            receiver,
            function_path: template.function_path,
            source_file: template.source_file,
            declaration_span: template.declaration_span,
            fast_math: template.fast_math,
            required_constraints: template.required_constraints,
            body: StableBodySyntax::capture(
                body,
                template.source_file,
                path_fork,
                Some(donor_identity),
                StableBodyCaptureFacts {
                    qualified_references,
                    stage0_resolution_facts,
                    frozen_identity_handle,
                },
                &content_value_at_path,
            )?,
            signature,
            generic_parameters,
            conversion_probes: conversion_probes.into_boxed_slice(),
            visibility,
            receiver_methods: receiver_methods.into_boxed_slice(),
            declarations,
            unnamed_receiver_roots,
            receiver_summary_origins,
            local_declarations,
            private_trait_rows,
            evidence_rows,
            const_callable_rows: const_callable_rows.into_boxed_slice(),
            callables,
            nominals,
            nominal_blueprints,
        })
    }

    /// Retain every qualified-reference target authored in one generic body.
    ///
    /// WHAT: scans the body's canonical token owner for path rows that binding resolved as
    ///       expression-qualified occurrences, records their targets, and adds each selected
    ///       declaration path to `selected_paths`.
    /// WHY: a qualified occurrence installs no local name, so name-based visibility selection
    ///      never captures its declaration. The declaration must still cross the freeze boundary
    ///      for generated lowering to find it in the declaration table.
    fn stable_qualified_references_for_body(
        &self,
        body: &GenericFunctionBody,
        selected_paths: &mut FxHashSet<PathId>,
        mut calls: Option<(&FxHashSet<PathSyntaxId>, &mut FxHashSet<PathId>)>,
    ) -> Result<Vec<(PathSyntaxId, StableQualifiedReference)>, InfrastructureFailure> {
        let donor_file_id = body.donor_source_id();
        let (source_tokens, token_range, token_sequence) = body.canonical_view();
        let mut cursor = crate::compiler_frontend::ast::generic_functions::templates::body_cursor(
            source_tokens,
            token_range,
            token_sequence,
            "qualified-reference capture",
        )?;
        let mut references = Vec::new();
        // Each authored path token owns its own path-syntax row, and the body cursor yields
        // tokens in source order, so rows arrive once and already sorted.
        while let Some(token) = cursor.advance() {
            if let Some(path_syntax) = token.path_syntax_id()
                && let Some(resolved) = self
                    .binding_environment
                    .qualified_reference_target(donor_file_id, path_syntax)
            {
                if let Some(path) = resolved.target.declaration_path() {
                    selected_paths.insert(path);
                    if let Some((qualified_calls, called_paths)) = calls.as_mut()
                        && qualified_calls.contains(&path_syntax)
                    {
                        called_paths.insert(path);
                    }
                }
                let stable = resolved.try_map_external_symbol(|symbol_id| {
                    self.external_package_registry
                        .canonical_symbol_identity(*symbol_id)
                        .ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::GenericMaterialisation,
                                "Materialisation qualified external binding has no canonical identity",
                            )
                        })
                })?;
                references.push((path_syntax, stable));
            }
            if token.is_eof() {
                break;
            }
        }
        Ok(references)
    }

    fn template_declaration_selection<'template>(
        &self,
        const_values: &ConstValueStore,
        template: &'template GenericFunctionTemplate,
        public_declarations: &FxHashMap<&OriginDeclarationId, &PublicDeclarationRecord>,
        path_fork: &PathInternerFork,
    ) -> Result<TemplateDeclarationSelection<'template>, InfrastructureFailure> {
        let body = template.body_tokens.as_ref().ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Retained generic template has no body syntax",
            )
        })?;
        let generic_parameters = self.stable_generic_parameters(template)?;
        let capture_string_table =
            body.capture_string_table(self.donor_identity().strings().as_ref());
        let mut names = stable_body_symbol_names(body, capture_string_table, true)?;
        let mut referenced_names = std::mem::take(&mut names.symbols);
        self.retain_generic_bound_trait_names(
            &template.source_file,
            &generic_parameters,
            &mut referenced_names,
        )?;
        let mut called_paths = FxHashSet::default();
        let mut receiver_paths =
            self.receiver_paths_for_member_calls(template.source_file, &names.member_calls);
        let selection_before_bounds = self.selected_visible_paths(
            &template.source_file,
            &referenced_names,
            &receiver_paths,
            path_fork,
            Some((&names, &mut called_paths)),
        )?;
        let names_before_bounds = referenced_names.len();
        self.retain_selected_bound_trait_names(
            &template.source_file,
            &selection_before_bounds,
            &mut referenced_names,
        )?;
        // Retained names only grow, so an unchanged count means the selection above still holds.
        // Bound spellings can select more paths, so only then is the selection rebuilt.
        let mut selected_paths = if referenced_names.len() == names_before_bounds {
            selection_before_bounds
        } else {
            self.selected_visible_paths(
                &template.source_file,
                &referenced_names,
                &receiver_paths,
                path_fork,
                None,
            )?
        };
        // Qualified references install no local name, so name-based visibility selection missed
        // their declarations. Retain the targets and add their paths before local declarations
        // and the semantic closure decide what crosses the materialisation boundary.
        let qualified_references = self.stable_qualified_references_for_body(
            body,
            &mut selected_paths,
            Some((&names.qualified_calls, &mut called_paths)),
        )?;
        let mut unnamed_receiver_roots = Vec::new();
        if let Some(paths) = self
            .receiver_methods
            .template_methods
            .borrow()
            .get(&template.generic_parameter_list_id)
        {
            for &path in paths {
                if selected_paths.insert(path) {
                    receiver_paths.push(path);
                }
                if let Some(parent) = path_fork.try_parent(path)
                    && matches!(
                        self.binding_environment
                            .imported_declarations_by_local_path
                            .get(&parent),
                        Some(OriginDeclarationId::Type(_))
                    )
                {
                    selected_paths.insert(parent);
                } else if let Some(receiver_origin) = self
                    .receiver_methods
                    .by_function_path
                    .get(&path)
                    .and_then(|method| method.imported_origin.as_ref())
                    .and_then(OriginFunctionId::receiver)
                {
                    // A field can carry the receiver without any named binding. Replay the
                    // provider's selected surface by origin, including ordinary receiver calls.
                    unnamed_receiver_roots.push(receiver_origin.clone());
                }
            }
            receiver_paths.sort_unstable();
        }
        let local_declarations =
            self.stable_local_declaration_bindings(const_values, &selected_paths);
        let declarations = self.stable_declaration_bindings(&selected_paths, public_declarations);
        unnamed_receiver_roots.sort_unstable();
        unnamed_receiver_roots.dedup();

        let mut roots = declarations
            .iter()
            .map(|binding| binding.origin.clone())
            .chain(
                unnamed_receiver_roots
                    .iter()
                    .cloned()
                    .map(OriginDeclarationId::Type),
            )
            .collect::<Vec<_>>();
        let mut private_trait_roots = FxHashSet::default();
        for path in selected_paths
            .iter()
            .chain(std::iter::once(&template.function_path))
        {
            let traits = self
                .declared_trait_bounds(path)?
                .chain(self.trait_environment.id_for_path(path));
            for trait_id in traits {
                match self.trait_environment.canonical_identity_for_id(trait_id) {
                    Some(CanonicalTraitIdentity::Source(origin)) => {
                        roots.push(OriginDeclarationId::Trait(origin.clone()));
                    }
                    Some(identity @ CanonicalTraitIdentity::ModulePrivate(_)) => {
                        private_trait_roots.insert(identity.clone());
                    }
                    _ => {}
                }
            }
        }
        let receiver_summary_origins = reachable_receiver_summary_origins(roots, |origin| {
            self.binding_environment
                .imported_declarations_by_origin
                .get(origin)
                .or_else(|| public_declarations.get(origin).copied())
        });
        Ok(TemplateDeclarationSelection {
            declarations,
            unnamed_receiver_roots: unnamed_receiver_roots.into_boxed_slice(),
            receiver_summary_origins,
            private_trait_roots,
            member_calls: names.member_calls,
            receiver_paths,
            called_paths,
            template,
            generic_parameters,
            referenced_names,
            selected_paths,
            local_declarations,
            qualified_references,
        })
    }

    fn stable_generic_parameters(
        &self,
        template: &GenericFunctionTemplate,
    ) -> Result<Box<[StableGenericParameter]>, InfrastructureFailure> {
        let parameters = self
            .type_environment
            .generic_parameters(template.generic_parameter_list_id)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Retained generic template references a missing parameter list",
                )
            })?;
        parameters
            .parameters
            .iter()
            .enumerate()
            .map(|(slot, parameter)| {
                let name = self.string_table.resolve(parameter.name).to_owned();
                let exported_identity = match template.declaration_identity.as_ref() {
                    Some(GeneratedDeclarationIdentity::Public(_)) => Some(
                        ExportedGenericParameterIdentity::new(
                            template
                                .generic_parameter_owner
                                .clone()
                                .ok_or_else(|| {
                                    InfrastructureFailure::internal(CompilerStage::GenericMaterialisation,
                                        "Public retained generic template has no explicit generic-parameter owner",
                                    )
                                })?,
                            slot as u32,
                            name.clone(),
                        ),
                    ),
                    Some(GeneratedDeclarationIdentity::ModulePrivate(_)) => None,
                    None => {
                        return Err(InfrastructureFailure::internal(CompilerStage::GenericMaterialisation,
                            "Retained generic template has no declaration identity",
                        ));
                    }
                };
                let limit = parameter.limit.try_map_trait(|trait_id| {
                    self.trait_environment
                        .canonical_identity_for_id(*trait_id)
                        .cloned()
                        .ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::GenericMaterialisation,
                                "Retained generic parameter limit has no stable trait identity",
                            )
                        })
                })?;
                Ok(StableGenericParameter {
                    name,
                    exported_identity,
                    limit,
                })
            })
            .collect()
    }

    pub(super) fn stable_sited_value(
        &self,
        const_values: &ConstValueStore,
        value_id: ConstValueId,
        resources: &ModuleResourceTable,
        path_fork: &PathInternerFork,
    ) -> Result<
        (
            PublicFoldedValue,
            crate::compiler_frontend::folded_value::FoldedSites,
        ),
        InfrastructureFailure,
    > {
        let generic_parameter_origins = FoldedValueGenericParameterResolver;
        let projection_context = CanonicalTypeProjectionContext::new(
            &self.type_environment,
            &generic_parameter_origins,
            &self.external_package_registry,
        );
        let folded_value_context = FoldedValueProjectionContext {
            type_environment: &self.type_environment,
            string_table: &self.string_table,
            projection_context: &projection_context,
            resources: Some(resources),
            path_fork,
        };
        let (value, mut sites) = crate::compiler_frontend::folded_value::project_sited_value(
            const_values,
            value_id,
            &folded_value_context,
        )?;
        // Frozen defaults can be installed independently of their original declaration.
        if let Some(owner) = self
            .frozen_identity_handle
            .domain()
            .or_else(|| self.module_origin.as_ref().map(|origin| origin.package()))
        {
            let mut shared = self.frozen_identity_handle.shared_domain().cloned();
            for site in sites.iter_sites_mut() {
                site.owner.get_or_insert_with(|| {
                    Arc::clone(shared.get_or_insert_with(|| Arc::new(owner.clone())))
                });
            }
        }
        Ok((value, sites))
    }

    pub(super) fn stable_default(
        &self,
        const_values: &ConstValueStore,
        id: Option<ConstValueId>,
        resources: &ModuleResourceTable,
        path_fork: &PathInternerFork,
    ) -> Result<
        (
            Option<PublicFoldedValue>,
            crate::compiler_frontend::folded_value::FoldedSites,
        ),
        InfrastructureFailure,
    > {
        let Some(id) = id else {
            return Ok((None, Default::default()));
        };
        let (value, sites) = self.stable_sited_value(const_values, id, resources, path_fork)?;
        Ok((Some(value), sites))
    }
    pub(super) fn content_constant_path_for_capture(
        &self,
        const_values: &ConstValueStore,
        logical_path: &PathId,
        path_fork: &PathInternerFork,
    ) -> Result<PathId, InfrastructureFailure> {
        const_values
            .module_constant_paths()
            .find(|path| {
                let candidate = **path;
                path_fork.try_parent(candidate) == Some(*logical_path)
                    && path_fork
                        .component(candidate)
                        .map(|name| self.string_table.resolve(name) == "content")
                        .unwrap_or(false)
            })
            .copied()
            .ok_or_else(|| {
                let mut scratch = Vec::new();
                let rendered =
                    path_fork.render_portable(*logical_path, &self.string_table, &mut scratch);
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    format!(
                        "synthetic content constant for {} was not present before generic capture",
                        rendered
                    ),
                )
            })
    }
    pub(super) fn stable_folded_value_at_path(
        &self,
        const_values: &ConstValueStore,
        path: &PathId,
        resources: &ModuleResourceTable,
        path_fork: &PathInternerFork,
    ) -> Result<PublicFoldedValue, InfrastructureFailure> {
        let value_id = const_values.value_for_path(path).ok_or_else(|| {
            let mut scratch = Vec::new();
            let rendered = path_fork.render_portable(*path, &self.string_table, &mut scratch);
            InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                format!(
                    "Retained module constant at {} has no stable folded store value",
                    rendered
                ),
            )
        })?;
        const_values.metadata(value_id).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Retained module constant has no store metadata",
            )
        })?;
        let generic_parameter_origins = FoldedValueGenericParameterResolver;
        let projection_context = CanonicalTypeProjectionContext::new(
            &self.type_environment,
            &generic_parameter_origins,
            &self.external_package_registry,
        );
        let folded_value_context = FoldedValueProjectionContext {
            type_environment: &self.type_environment,
            string_table: &self.string_table,
            projection_context: &projection_context,
            resources: Some(resources),
            path_fork,
        };
        convert_const_value_to_folded_value(const_values, value_id, &folded_value_context)
    }

    /// Retains the declaration-file spellings that make non-core generic bounds visible.
    ///
    /// Bound-provided receiver dispatch checks ordinary file visibility even after the bound has
    /// been resolved to a canonical trait identity. Bound names live in the declaration header,
    /// outside the retained body token slice, so body-name filtering alone would silently hide
    /// them in the fresh generated environment.
    fn retain_generic_bound_trait_names(
        &self,
        source_file: &PathId,
        parameters: &[StableGenericParameter],
        referenced_names: &mut FxHashSet<String>,
    ) -> Result<(), InfrastructureFailure> {
        for parameter in parameters {
            for bound in parameter.limit.traits() {
                if matches!(bound, CanonicalTraitIdentity::Core(_)) {
                    continue;
                }

                let trait_id = self
                    .trait_environment
                    .id_for_canonical_identity(bound)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::GenericMaterialisation,
                            "Retained generic bound has no declaring-module trait definition",
                        )
                    })?;
                if !self.retain_visible_trait_spellings(source_file, trait_id, referenced_names)? {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Retained generic bound is not visible in its declaration file",
                    ));
                }
            }
        }

        Ok(())
    }

    /// Retains the trait spellings that generic declarations selected for the body need in the
    /// body's file. Generic callees and generic nominal constructors are both covered.
    ///
    /// Bound-provided dispatch checks name visibility in the body's file, and bound names sit in
    /// the declaration header, outside the retained body tokens. So each spelling that the
    /// declaring file gives a selected bound's trait is retained here. Referenced names
    /// over-approximate the uses: a shadowing local, or a field with the same name, can select a
    /// declaration the body never uses. Such a declaration's bound may have no spelling in its
    /// declaring file, and rejecting it would fail a body for a declaration it does not call, so
    /// such bounds are skipped, not rejected. A call that satisfies a bound does not check names,
    /// so only bound-provided dispatch needs the spelling in the body's file.
    ///
    /// `selected_paths` is the selection taken before these spellings are added. Bound spellings
    /// name traits, which carry no generic bounds of their own, so one reselection by the caller
    /// is enough.
    fn retain_selected_bound_trait_names(
        &self,
        source_file: &PathId,
        selected_paths: &FxHashSet<PathId>,
        referenced_names: &mut FxHashSet<String>,
    ) -> Result<(), InfrastructureFailure> {
        for path in selected_paths {
            for trait_id in self.declared_trait_bounds(path)? {
                // An unnamed bound is skipped on purpose; see the doc comment above.
                self.retain_visible_trait_spellings(source_file, trait_id, referenced_names)?;
            }
        }

        Ok(())
    }

    /// Bounds declared by the generic function or nominal at `path`. Other paths have none.
    fn declared_trait_bounds(
        &self,
        path: &PathId,
    ) -> Result<impl Iterator<Item = TraitId> + '_, InfrastructureFailure> {
        let parameter_list_id = self
            .generic_function_templates_by_path
            .get(path)
            .map(|callee| callee.generic_parameter_list_id)
            .or_else(|| {
                let type_id = self.nominal_type_ids_by_path.get(path)?;
                self.type_environment
                    .generic_parameter_list_id_for_type(*type_id)
            });
        let parameters = parameter_list_id
            .map(|parameter_list_id| {
                self.type_environment
                    .generic_parameters(parameter_list_id)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::GenericMaterialisation,
                            "Retained generic declaration references a missing parameter list",
                        )
                    })
            })
            .transpose()?;
        Ok(parameters
            .into_iter()
            .flat_map(|list| &list.parameters)
            .flat_map(|parameter| parameter.limit.traits().iter().copied()))
    }

    /// Inserts each spelling the declaring file gives `trait_id`. Reports whether there was one.
    fn retain_visible_trait_spellings(
        &self,
        source_file: &PathId,
        trait_id: TraitId,
        referenced_names: &mut FxHashSet<String>,
    ) -> Result<bool, InfrastructureFailure> {
        let visibility = self.binding_environment.visibility_for(source_file)?;
        let mut retained_visible_name = false;
        for (visible_name, target) in &visibility.visible_trait_names {
            if self
                .trait_environment
                .has_path(trait_id, target.local_path())
            {
                referenced_names.insert(self.string_table.resolve(*visible_name).to_owned());
                retained_visible_name = true;
            }
        }
        Ok(retained_visible_name)
    }

    fn generic_parameter_slots(
        &self,
        template: &GenericFunctionTemplate,
    ) -> Result<FxHashMap<GenericParameterId, usize>, InfrastructureFailure> {
        let parameters = self
            .type_environment
            .generic_parameters(template.generic_parameter_list_id)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Retained generic template references a missing parameter list",
                )
            })?;
        Ok(parameters
            .parameters
            .iter()
            .enumerate()
            .map(|(slot, parameter)| (parameter.id, slot))
            .collect())
    }

    pub(super) fn stable_function_signature(
        &self,
        const_values: &ConstValueStore,
        signature: &FunctionSignature,
        parameter_slots: &FxHashMap<GenericParameterId, usize>,
        resources: &ModuleResourceTable,
        path_fork: &PathInternerFork,
    ) -> Result<StableFunctionSignature, InfrastructureFailure> {
        let paths = path_fork;
        let parameters = signature
            .parameters
            .iter()
            .map(|parameter| {
                let name = paths.component(parameter.id).ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Materialisation function parameter has no defining name",
                    )
                })?;
                let (folded_default, default_sites) =
                    self.stable_default(const_values, parameter.default, resources, path_fork)?;
                Ok(StableFunctionParameter {
                    name: self.string_table.resolve(name).to_owned(),
                    value_mode: parameter.value_mode,
                    folded_default,
                    default_sites,
                    parameter_type: match &parameter.callback {
                        Some(contract) => StableParameterType::Callback {
                            signature: Box::new(self.stable_function_signature(
                                const_values,
                                &contract.signature,
                                parameter_slots,
                                resources,
                                path_fork,
                            )?),
                            constraints: contract.constraints,
                            constraint_sites: contract.constraint_sites,
                        },
                        None => {
                            StableParameterType::Value(self.materialisation_type_blueprint(
                                parameter.type_id,
                                parameter_slots,
                            )?)
                        }
                    },
                    span: parameter.binding_span,
                })
            })
            .collect::<Result<Box<[_]>, InfrastructureFailure>>()?;
        let return_contract = match &signature.return_contract {
            FunctionReturnContract::Returns(returns) => {
                StableFunctionReturnContract::Returns(StableReturns {
                    success: returns
                        .success()
                        .iter()
                        .map(|&type_id| {
                            self.materialisation_type_blueprint(type_id, parameter_slots)
                        })
                        .collect::<Result<Box<[_]>, InfrastructureFailure>>()?,
                    error: returns
                        .error()
                        .map(|type_id| {
                            self.materialisation_type_blueprint(type_id, parameter_slots)
                        })
                        .transpose()?,
                })
            }
            FunctionReturnContract::Never => StableFunctionReturnContract::Never,
        };
        Ok(StableFunctionSignature {
            parameters,
            return_contract,
        })
    }

    fn stable_file_visibility(
        &self,
        source_file: &PathId,
        referenced_names: &FxHashSet<String>,
    ) -> Result<StableFileVisibility, InfrastructureFailure> {
        let visibility = self.binding_environment.visibility_for(source_file)?;
        let capture_declarations = |bindings: &FxHashMap<StringId, SourceDeclarationTarget>| {
            bindings
                .iter()
                .filter_map(|(name, target)| {
                    let visible_name = self.string_table.resolve(*name);
                    referenced_names
                        .contains(visible_name)
                        .then(|| StableVisibleDeclaration {
                            visible_name: visible_name.to_owned(),
                            local_path: *target.local_path(),
                            origin: match target {
                                SourceDeclarationTarget::Local(_) => None,
                                SourceDeclarationTarget::Imported { origin, .. } => {
                                    Some(origin.clone())
                                }
                            },
                        })
                })
                .collect::<Vec<_>>()
                .into_boxed_slice()
        };
        let mut external_symbols = Vec::new();
        for (name, symbol_id) in &visibility.visible_external_symbols {
            let visible_name = self.string_table.resolve(*name);
            if !referenced_names.contains(visible_name) {
                continue;
            }
            let identity = self
                .external_package_registry
                .canonical_symbol_identity(*symbol_id)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Materialisation external binding has no canonical identity",
                    )
                })?;
            external_symbols.push(StableExternalSymbol {
                visible_name: visible_name.to_owned(),
                identity,
            });
        }
        let mut namespace_records = visibility
            .visible_namespace_records
            .iter()
            .filter(|(name, _)| referenced_names.contains(self.string_table.resolve(**name)))
            .map(|(name, record)| {
                Ok(StableNamespaceBinding {
                    visible_name: self.string_table.resolve(*name).to_owned(),
                    record: StableFileVisibility::capture_namespace_record(
                        record,
                        &self.external_package_registry,
                        &self.string_table,
                    )?,
                })
            })
            .collect::<Result<Vec<_>, InfrastructureFailure>>()?;
        namespace_records.sort_by(|left, right| left.visible_name.cmp(&right.visible_name));
        Ok(StableFileVisibility {
            source_names: capture_declarations(&visibility.visible_source_names),
            type_alias_names: capture_declarations(&visibility.visible_type_alias_names),
            trait_names: capture_declarations(&visibility.visible_trait_names),
            external_symbols: external_symbols.into_boxed_slice(),
            namespace_records: namespace_records.into_boxed_slice(),
        })
    }

    /// Retain the checked callable without granting evidence paths new lookup rights.
    fn stable_receiver_method(
        &self,
        local_path: PathId,
        source_file: PathId,
        const_values: &ConstValueStore,
        resources: &ModuleResourceTable,
        path_fork: &PathInternerFork,
    ) -> Result<Option<StableReceiverMethod>, InfrastructureFailure> {
        let method = self.receiver_methods.by_function_path.get(&local_path);
        let target = self.stable_target_for_local_path(&local_path).or_else(|| {
            // Imported const methods have a stable origin but no runtime executable summary.
            method?
                .imported_origin
                .clone()
                .map(StableFunctionTarget::Imported)
        });
        let Some(target) = target else {
            // Locally authored const bodies retain their own exact closure rows.
            return Ok(None);
        };
        let method = method.ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Selected receiver method has no catalogue entry for its source",
            )
        })?;
        let value_carried = method.value_carried
            && path_fork.component(local_path).is_some_and(|name| {
                self.receiver_methods
                    .allows_method_from(method, name, Some(source_file))
            });
        let resolved = self
            .resolved_function_signatures_by_path
            .get(&local_path)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Receiver method has no resolved function signature",
                )
            })?;
        let receiver = resolved
            .receiver
            .as_ref()
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Receiver method has no receiver signature",
                )
            })
            .and_then(|receiver| StableReceiverKey::capture(receiver, &self.string_table))?;
        let generic_template = self.generic_function_templates_by_path.get(&local_path);
        let parameter_slots = generic_template
            .map(|template| self.generic_parameter_slots(template))
            .transpose()?
            .unwrap_or_default();
        let generic_parameters = generic_template
            .map(|template| self.stable_generic_parameters(template))
            .transpose()?
            .unwrap_or_default();
        Ok(Some(StableReceiverMethod {
            declaration: self.frozen_method_site(local_path),
            evaluation: resolved.evaluation,
            value_carried,
            local_path,
            source_file: method.source_file,
            target,
            receiver,
            signature: self.stable_function_signature(
                const_values,
                &resolved.signature,
                &parameter_slots,
                resources,
                path_fork,
            )?,
            summary: self
                .imported_functions_by_local_path
                .get(&local_path)
                .map(|contract| contract.summary.clone()),
            generic_parameters,
        }))
    }

    /// Freeze stable targets for every concrete executable visible to generated bodies.
    ///
    /// Public functions retain their interface identity. Concrete local helpers receive a
    /// distinct artefact-scoped identity and are projected as imported contracts when a generic
    /// body is materialised in an independent sidecar.
    fn install_concrete_executable_contracts(
        &mut self,
        const_values: &ConstValueStore,
        module_origin: &crate::compiler_frontend::semantic_identity::StableModuleOriginIdentity,
        public_origins_by_path: &FxHashMap<PathId, OriginFunctionId>,
        public_nominal_origins_by_path: &FxHashMap<PathId, OriginTypeId>,
        resources: &ModuleResourceTable,
        path_fork: &PathInternerFork,
    ) -> Result<Vec<(PathId, ModulePrivateExecutableIdentity)>, InfrastructureFailure> {
        self.install_private_semantic_identities(
            module_origin,
            public_nominal_origins_by_path,
            path_fork,
        )?;
        self.install_nominal_blueprints(const_values, resources, path_fork)?;
        let generic_paths = self
            .generic_function_templates_by_path
            .keys()
            .cloned()
            .collect::<Vec<_>>();

        for path in generic_paths {
            let expected_identity = if let Some(origin) = public_origins_by_path.get(&path) {
                GeneratedDeclarationIdentity::Public(origin.clone())
            } else if let Some(existing_identity) = self
                .generic_function_templates_by_path
                .get(&path)
                .and_then(|template| template.declaration_identity.clone())
            {
                existing_identity
            } else {
                let resolved = self
                    .resolved_function_signatures_by_path
                    .get(&path)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::GenericMaterialisation,
                            "Local generic template has no resolved function signature",
                        )
                    })?;
                GeneratedDeclarationIdentity::ModulePrivate(self.private_executable_identity(
                    module_origin,
                    &path,
                    self.generic_function_templates_by_path[&path].source_file,
                    resolved,
                    ModulePrivateExecutableCategory::GenericFunction,
                    path_fork,
                )?)
            };

            let resolved = self
                .resolved_function_signatures_by_path
                .get(&path)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Generic template has no resolved function signature",
                    )
                })?;
            let existing_owner = self
                .generic_function_templates_by_path
                .get(&path)
                .and_then(|template| template.generic_parameter_owner.clone());
            let generic_parameter_owner = match resolved.receiver.as_ref() {
                Some(ReceiverKey::Custom(receiver_path)) => public_nominal_origins_by_path
                    .get(receiver_path)
                    .cloned()
                    .map(GenericDeclarationOrigin::nominal_type)
                    .transpose()?
                    .or(existing_owner),
                Some(ReceiverKey::External(_) | ReceiverKey::BuiltinScalar(_)) => {
                    if public_origins_by_path.contains_key(&path) {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::GenericMaterialisation,
                            "Public generic receiver template has a non-source receiver owner",
                        ));
                    }
                    existing_owner
                }
                None => public_origins_by_path
                    .get(&path)
                    .map(|origin| GenericDeclarationOrigin::free_function(origin.clone()))
                    .transpose()?
                    .or(existing_owner),
            };

            let template = self
                .generic_function_templates_by_path
                .get_mut(&path)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Generic template disappeared while installing declaration identity",
                    )
                })?;
            if let Some(existing_identity) = template.declaration_identity.as_ref()
                && existing_identity != &expected_identity
            {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Generic template declaration identity disagrees with its callable origin",
                ));
            }
            if matches!(&expected_identity, GeneratedDeclarationIdentity::Public(_))
                && generic_parameter_owner.is_none()
            {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Public generic template has no explicit generic-parameter owner",
                ));
            }
            if let (Some(existing), Some(expected)) = (
                template.generic_parameter_owner.as_ref(),
                generic_parameter_owner.as_ref(),
            ) && existing != expected
            {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Generic template generic-parameter owner disagrees with its callable origin",
                ));
            }
            template.declaration_identity = Some(expected_identity);
            template.generic_parameter_owner = generic_parameter_owner;
            let owner_for_identity = template.generic_parameter_owner.clone();
            let generic_parameter_list_id = template.generic_parameter_list_id;
            let receiver = resolved.receiver.clone();
            let is_public = matches!(
                template.declaration_identity,
                Some(GeneratedDeclarationIdentity::Public(_))
            );
            if is_public && let Some(owner) = owner_for_identity {
                self.register_exported_generic_parameter_identities(
                    generic_parameter_list_id,
                    &owner,
                    receiver.as_ref(),
                )?;
            }
        }

        let signatures = self
            .resolved_function_signatures_by_path
            .iter()
            .map(|(path, resolved)| (*path, resolved.clone()))
            .collect::<Vec<_>>();
        let mut private_executables = Vec::new();

        for (path, resolved) in signatures {
            if resolved.evaluation == CallableEvaluation::Const
                || self.imported_functions_by_local_path.contains_key(&path)
                || self.generic_function_templates_by_path.contains_key(&path)
            {
                continue;
            }

            let target = if let Some(origin) = public_origins_by_path.get(&path) {
                SourceFunctionTarget::Imported {
                    origin: origin.clone(),
                    local_path: path,
                }
            } else {
                let category = if resolved.receiver.is_some() {
                    ModulePrivateExecutableCategory::ReceiverMethod
                } else {
                    ModulePrivateExecutableCategory::FreeFunction
                };
                let identity = self.private_executable_identity(
                    module_origin,
                    &path,
                    self.authored_callable_source(path)?,
                    &resolved,
                    category,
                    path_fork,
                )?;
                private_executables.push((path, identity.clone()));
                SourceFunctionTarget::ModulePrivate {
                    identity,
                    local_path: path,
                }
            };

            self.imported_functions_by_local_path.insert(
                path,
                AstImportedFunctionContract {
                    target,
                    summary: bootstrap_call_summary_from_signature(&resolved.signature),
                    ordered_descriptor: None,
                    // This capture-only row freezes `resolved.signature` across domains;
                    // defining HIR takes its ABI from the declared parameter locals.
                    function_type_id: None,
                    return_contract: resolved.signature.return_contract.clone(),
                },
            );
        }

        Ok(private_executables)
    }

    fn register_exported_generic_parameter_identities(
        &mut self,
        template_parameter_list_id: GenericParameterListId,
        owner: &GenericDeclarationOrigin,
        receiver: Option<&ReceiverKey>,
    ) -> Result<(), InfrastructureFailure> {
        let generic_parameter_list_id = if owner.nominal_type_origin().is_some() {
            let receiver_path = match receiver {
                Some(ReceiverKey::Custom(path)) => path,
                Some(ReceiverKey::External(_) | ReceiverKey::BuiltinScalar(_)) | None => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Nominal generic-parameter owner has no source receiver path",
                    ));
                }
            };
            let receiver_type_id = self
                .nominal_type_ids_by_path
                .get(receiver_path)
                .copied()
                .or_else(|| {
                    self.type_environment
                        .nominal_id_for_path(receiver_path)
                        .and_then(|nominal_id| {
                            self.type_environment.type_id_for_nominal_id(nominal_id)
                        })
                })
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Public generic receiver owner has no local nominal type handle",
                    )
                })?;
            match self.type_environment.get(receiver_type_id) {
                Some(TypeDefinition::Custom(definition)) => definition.generic_parameters,
                _ => None,
            }
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Public generic receiver owner has no generic parameter list",
                )
            })?
        } else {
            template_parameter_list_id
        };
        let parameters = self
            .type_environment
            .generic_parameters(generic_parameter_list_id)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Public generic template references a missing parameter list",
                )
            })?
            .parameters
            .iter()
            .enumerate()
            .map(|(position, parameter)| {
                (
                    position as u32,
                    parameter.id,
                    self.string_table.resolve(parameter.name).to_owned(),
                )
            })
            .collect::<Vec<_>>();
        for (position, parameter_id, authored_name) in parameters {
            let type_id = self
                .type_environment
                .type_id_for_generic_parameter(parameter_id)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Public generic template parameter has no local type handle",
                    )
                })?;
            self.type_environment.register_canonical_identity(
                CanonicalTypeIdentity::GenericParameter(ExportedGenericParameterIdentity::new(
                    owner.clone(),
                    position,
                    authored_name,
                )),
                type_id,
            )?;
        }
        Ok(())
    }

    /// Each nominal's own type. An inline member of a generic type is recorded under an open
    /// instance of itself instead.
    fn nominal_base_types(&self) -> impl Iterator<Item = (PathId, TypeId)> + '_ {
        self.nominal_type_ids_by_path.iter().map(|(path, type_id)| {
            let base_type = self
                .type_environment
                .nominal_id_for_path(path)
                .and_then(|nominal| self.type_environment.type_id_for_nominal_id(nominal))
                .unwrap_or(*type_id);
            (*path, base_type)
        })
    }

    fn install_private_semantic_identities(
        &mut self,
        module_origin: &crate::compiler_frontend::semantic_identity::StableModuleOriginIdentity,
        public_nominal_origins_by_path: &FxHashMap<PathId, OriginTypeId>,
        path_fork: &PathInternerFork,
    ) -> Result<(), InfrastructureFailure> {
        let nominal_types = self.nominal_base_types().collect::<Vec<_>>();
        for &(path, type_id) in &nominal_types {
            if self
                .type_environment
                .canonical_identity_for_type_id(type_id)
                .is_some()
            {
                continue;
            }
            if let Some(origin) = public_nominal_origins_by_path.get(&path) {
                self.type_environment.register_canonical_identity(
                    CanonicalTypeIdentity::SourceNominal(origin.clone()),
                    type_id,
                )?;
                continue;
            }
            if !self.source_nominal_paths.contains(&path) {
                continue;
            }
            let category = match self.type_environment.get(type_id) {
                Some(TypeDefinition::Custom(_)) => OriginTypeCategory::Custom,
                _ => continue,
            };
            let defining_path = {
                let mut scratch = Vec::new();
                path_fork.render_portable(path, &self.string_table, &mut scratch)
            };
            let identity = ModulePrivateNominalIdentity::new(
                self.surface_origin_for_path(module_origin, &path, path_fork),
                defining_path,
                category,
            );
            self.type_environment.register_canonical_identity(
                CanonicalTypeIdentity::ModulePrivateNominal(identity.clone()),
                type_id,
            )?;
        }

        // Hidden descendants have no source binding; inherit the root origin and member route.
        for &(_, type_id) in &nominal_types {
            if self
                .type_environment
                .canonical_identity_for_type_id(type_id)
                .is_some()
            {
                continue;
            }
            let Some(TypeDefinition::Custom(custom)) = self.type_environment.get(type_id) else {
                continue;
            };
            let Some((root, route)) = custom_member_route(
                custom.id,
                &self.type_environment,
                path_fork,
                &self.string_table,
            ) else {
                continue;
            };
            let Some(root_type) = self.type_environment.type_id_for_nominal_id(root) else {
                continue;
            };
            let Some(root_identity) = self
                .type_environment
                .canonical_identity_for_type_id(root_type)
            else {
                continue;
            };
            let identity = match root_identity {
                CanonicalTypeIdentity::SourceNominal(origin) => {
                    CanonicalTypeIdentity::SourceNominal(
                        route.into_iter().fold(origin.clone(), |origin, segment| {
                            origin.with_member(segment)
                        }),
                    )
                }
                CanonicalTypeIdentity::ModulePrivateNominal(origin) => {
                    CanonicalTypeIdentity::ModulePrivateNominal(
                        route.into_iter().fold(origin.clone(), |origin, segment| {
                            origin.with_member(segment)
                        }),
                    )
                }
                _ => continue,
            };
            self.type_environment
                .register_canonical_identity(identity, type_id)?;
        }

        // The origin index includes reached child facades. Their bounds keep the public
        // identity used by representation projection even without a binding on this facade.
        let local_trait_identities = self
            .trait_environment
            .definitions()
            .filter(|definition| {
                self.trait_environment
                    .canonical_identity_for_id(definition.id)
                    .is_none()
            })
            .map(|definition| {
                let path = definition.canonical_path;
                let identity = if self.public_trait_paths.contains(&path) {
                    let origin = self
                        .public_source_trait_origins
                        .get(&path)
                        .cloned()
                        .unwrap_or_else(|| {
                            let author =
                                self.surface_origin_for_path(module_origin, &path, path_fork);
                            let name = self.string_table.resolve(definition.name);
                            OriginTraitId::new(author, name.to_owned())
                        });
                    CanonicalTraitIdentity::Source(origin)
                } else {
                    let author = self.surface_origin_for_path(module_origin, &path, path_fork);
                    let mut scratch = Vec::new();
                    let defining_path =
                        path_fork.render_portable(path, &self.string_table, &mut scratch);
                    CanonicalTraitIdentity::ModulePrivate(ModulePrivateTraitIdentity::new(
                        author,
                        defining_path,
                    ))
                };
                (definition.id, identity)
            })
            .collect::<Vec<_>>();
        if !local_trait_identities.is_empty() {
            let traits = Rc::make_mut(&mut self.trait_environment);
            for (trait_id, identity) in local_trait_identities {
                traits.register_canonical_identity(identity, trait_id)?;
            }
        }

        Ok(())
    }

    /// Keep the nominal and trait origin policy, including module fallback for a missing role.
    /// Hidden nominal descendants inherit their root's identity instead of using this lookup.
    fn surface_origin_for_path(
        &self,
        module_origin: &StableModuleOriginIdentity,
        declaration_path: &PathId,
        path_fork: &PathInternerFork,
    ) -> StableModuleOriginIdentity {
        let source_path = path_fork
            .try_parent(*declaration_path)
            .unwrap_or(PathId::ROOT);
        self.surface_origin_for_source(module_origin, source_path)
            .unwrap_or_else(|| module_origin.clone())
    }

    fn authored_callable_source(
        &self,
        function_path: PathId,
    ) -> Result<PathId, InfrastructureFailure> {
        self.source_files_by_declaration
            .get(&function_path)
            .copied()
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    format!("Local callable {function_path:?} has no recorded source file"),
                )
            })
    }

    fn callable_surface_origin(
        &self,
        module_origin: &StableModuleOriginIdentity,
        source_file: PathId,
    ) -> Result<StableModuleOriginIdentity, InfrastructureFailure> {
        self.surface_origin_for_source(module_origin, source_file)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    format!("Local callable source {source_file:?} has no recorded surface role"),
                )
            })
    }

    fn surface_origin_for_source(
        &self,
        module_origin: &StableModuleOriginIdentity,
        source_file: PathId,
    ) -> Option<StableModuleOriginIdentity> {
        let &(role, source) = self.source_roles_by_path.get(&source_file)?;
        if let (Some(origins), Some(source)) = (&self.synthetic_origins, source) {
            let origin = origins
                .origin_for(source)
                .expect("prepared source belongs to the synthetic source table")
                .expect("each synthetic source has an origin");
            return Some(origin.with_role(role));
        }
        Some(module_origin.with_role(role))
    }

    fn private_executable_identity(
        &self,
        module_origin: &crate::compiler_frontend::semantic_identity::StableModuleOriginIdentity,
        path: &PathId,
        source_file: PathId,
        resolved: &ResolvedFunctionSignature,
        category: ModulePrivateExecutableCategory,
        path_fork: &PathInternerFork,
    ) -> Result<ModulePrivateExecutableIdentity, InfrastructureFailure> {
        let origin = self.callable_surface_origin(module_origin, source_file)?;
        let mut scratch = Vec::new();
        let receiver_path = match resolved.receiver.as_ref() {
            Some(ReceiverKey::Custom(receiver)) => {
                Some(path_fork.render_portable(*receiver, &self.string_table, &mut scratch))
            }
            Some(ReceiverKey::External(_) | ReceiverKey::BuiltinScalar(_)) => {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Module-private source receiver method has a non-source receiver",
                ));
            }
            None => None,
        };
        let name = path_fork
            .component(*path)
            .map(|name| self.string_table.resolve(name).to_owned())
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Module-private executable path has no defining name",
                )
            })?;
        let declaring_source =
            path_fork.render_portable(source_file, &self.string_table, &mut scratch);

        Ok(ModulePrivateExecutableIdentity::new(
            origin,
            declaring_source,
            category,
            name,
            receiver_path,
        ))
    }

    fn from_environment(input: ModuleMaterialisationEnvironmentInput<'_>) -> Self {
        let ModuleMaterialisationEnvironmentInput {
            lookups,
            source_files_by_declaration,
            type_environment,
            public_trait_paths,
            module_origin,
            synthetic_origins,
            public_source_trait_origins,
            stage0_resolution_facts,
            frozen_identity_handle,
            string_table,
            template_const_loop_iteration_limit,
        } = input;

        Self {
            string_table: string_table.clone_preserving_inherited_prefix(),
            donor_identity_cache: Rc::new(OnceCell::new()),
            inherited_stable_context: None,
            inherited_probe_surface: None,
            retained_declaring_contexts: Vec::new(),
            module_origin,
            source_roles_by_path: lookups
                .module_symbols
                .file_roles_by_source
                .iter()
                .map(|(path, role)| {
                    let surface = if role.is_export_capable() {
                        role.consumer_surface().expect("export-capable facade")
                    } else {
                        ModuleRootRole::Shared
                    };
                    let source = synthetic_origins
                        .as_ref()
                        .map(|_| lookups.module_symbols.source_ids_by_source[path]);
                    (*path, (surface, source))
                })
                .collect(),
            source_files_by_declaration,
            synthetic_origins,
            public_source_trait_origins,
            stage0_resolution_facts,
            frozen_identity_handle,
            type_environment: type_environment.fork_for_generated(),
            binding_environment: Rc::clone(&lookups.binding_environment),
            receiver_methods: Rc::clone(&lookups.receiver_methods),
            imported_functions_by_local_path: lookups.imported_functions_by_local_path.clone(),
            // Completed immutable tables keep the environment's existing `Rc` owner.
            resolved_struct_fields_by_path: Rc::clone(&lookups.resolved_struct_fields_by_path),
            choice_variant_shells_by_path: Rc::clone(&lookups.choice_variant_shells_by_path),
            resolved_function_signatures_by_path: Rc::clone(
                &lookups.resolved_function_signatures_by_path,
            ),
            generic_function_templates_by_path: lookups.generic_function_templates_by_path.clone(),
            const_function_executables: Rc::clone(&lookups.const_function_executables),
            const_function_bodies_by_path: lookups.const_function_body_tokens.clone(),
            generic_template_paths_by_identity: FxHashMap::default(),
            resolved_type_aliases_by_path: Rc::clone(&lookups.resolved_type_aliases_by_path),
            nominal_type_ids_by_path: Rc::clone(&lookups.nominal_type_ids_by_path),
            source_nominal_paths: Rc::clone(&lookups.source_nominal_paths),
            public_trait_paths,
            nominal_blueprints: FxHashMap::default(),
            // Trait identities may fork this owner during preparation; evidence mutates per request.
            trait_environment: Rc::clone(&lookups.trait_environment),
            trait_evidence_environment: {
                let mut evidence = (*lookups.trait_evidence_environment).clone();
                for selected in lookups.receiver_methods.demanded.borrow().selections() {
                    evidence.insert(selected.clone());
                }
                evidence
            },
            external_package_registry: Arc::clone(&lookups.external_package_registry),
            style_directives: lookups.style_directives.clone(),
            template_const_loop_iteration_limit,
        }
    }
}
