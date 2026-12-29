//! Closed semantic inputs selected for one retained generic materialisation.

use super::artefact_emit::ModuleMaterialisationContext;
use super::nominal_blueprints::{
    MaterialisationTypeBlueprint, NominalMaterialisationBlueprint, intern_generated_canonical_type,
    intern_materialisation_type_blueprint,
};
use super::preparation_freeze::ModuleMaterialisationCapture;
use super::stable_types::{
    GeneratedValueMaterialisationServices, GenericTemplateArtefact, MaterialisationNominalSource,
    StableCallableBinding, StableConversionProbe, StableDeclarationBinding,
    StableFunctionSignature, StableFunctionTarget, StableNominalBinding, StableParameterType,
    const_store_error_into_prepared_failure,
};
use super::visibility::collect_namespace_source_paths;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::generic_functions::GenericFunctionBody;
use crate::compiler_frontend::ast::module_ast::environment::AstModuleEnvironment;
use crate::compiler_frontend::ast::statements::functions::{
    CallbackContract, FunctionParameter, FunctionSignature,
};
use crate::compiler_frontend::ast::type_resolution::intern_resolved_function_signature;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalEvidenceIdentity, CanonicalTraitIdentity, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::{CompilerStage, PreparedFailure};
use crate::compiler_frontend::datatypes::FunctionReturnContract;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{GenericParameterListId, TypeId};
use crate::compiler_frontend::execution_constraints::{ConstraintSet, RequiredConstraints};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::folded_value::PublicFoldedValue;
use crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget;
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::paths::path_syntax::PathSyntaxId;
use crate::compiler_frontend::public_call_summary::PublicCallSummary;
use crate::compiler_frontend::public_interface::PublicDeclarationRecord;
use crate::compiler_frontend::semantic_identity::{
    GeneratedDeclarationIdentity, OriginDeclarationId,
};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathIdRemap, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{FrozenStringTable, StringTable};
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::traits::definitions::{
    ResolvedTraitDefinition, ResolvedTraitRequirement, TraitMethodRequirement,
    TraitReceiverRequirement, TraitRequirementKind, TraitVisibility,
};
use crate::compiler_frontend::traits::environment::{TraitRequirementSites, trait_this_name};
use crate::compiler_frontend::traits::evidence::TraitEvidenceDefinition;
use crate::compiler_frontend::traits::evidence::environment::{
    SelectedMember, TraitEvidenceKind, TraitRequirementEvidence,
};
use crate::compiler_frontend::traits::ids::{TraitEvidenceId, TraitId};
use crate::compiler_frontend::value_mode::ValueMode;
use rustc_hash::{FxHashMap, FxHashSet};
use std::rc::Rc;
use std::sync::Arc;
/// Module-owned facts needed to reconstruct private declarations referenced by retained bodies.
///
/// Public/imported declarations continue to use the published declaration closure retained by
/// [`ModuleMaterialisationContext`]. Private constants and aliases have no cross-module origin,
/// so they are retained once here as stable values and selected by each artefact's local-path list.
#[derive(Clone, Default)]
pub(super) struct StableSemanticClosure {
    pub(super) constants: Box<[StableLocalConstant]>,
    pub(super) aliases: Box<[StableLocalAlias]>,
    traits: Box<[StablePrivateTrait]>,
    evidence: Box<[StablePrivateEvidence]>,
}
impl StableSemanticClosure {
    pub(super) fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        for constant in &mut self.constants {
            constant.local_path = remap.get(constant.local_path);
        }
        for alias in &mut self.aliases {
            alias.local_path = remap.get(alias.local_path);
        }
        for trait_definition in &mut self.traits {
            trait_definition.remap_path_ids(remap);
        }
        for evidence in &mut self.evidence {
            evidence.remap_path_ids(remap);
        }
    }

    /// Private evidence rows carry their own copy of the callable they dispatch to, because a
    /// consumer installs them without the provider's preparation. Convergence widens summaries
    /// after those copies are made, so every widening must refresh them too: a stale bootstrap
    /// summary would hide return aliases from the consumer.
    pub(super) fn update_callable_summary(&mut self, path: &PathId, summary: &PublicCallSummary) {
        for callable in self
            .evidence
            .iter_mut()
            .flat_map(|evidence| evidence.requirements.iter_mut())
            .filter_map(|requirement| requirement.callable.as_mut())
            .filter(|callable| &callable.local_path == path)
        {
            callable.summary = summary.clone();
        }
    }
}

pub(super) struct StableNominalClosure {
    pub(super) blueprints: FxHashMap<CanonicalTypeIdentity, NominalMaterialisationBlueprint>,
    pub(super) private_trait_rows: Box<[usize]>,
}

pub(super) struct TemplateNominalRoots<'a> {
    pub(super) semantic_closure: &'a StableSemanticClosure,
    pub(super) evidence_rows: &'a [usize],
    pub(super) conversion_probes: &'a [StableConversionProbe],
    pub(super) private_traits: FxHashSet<CanonicalTraitIdentity>,
}

#[derive(Clone)]
pub(super) struct StableLocalConstant {
    pub(super) sites: crate::compiler_frontend::folded_value::FoldedSites,
    pub(super) local_path: PathId,
    pub(super) type_identity: CanonicalTypeIdentity,
    pub(super) value: PublicFoldedValue,
    pub(super) span: Option<crate::compiler_frontend::source::SourceSpan>,
}

#[derive(Clone)]
pub(super) struct StableLocalAlias {
    pub(super) local_path: PathId,
    pub(super) target_type_identity: CanonicalTypeIdentity,
    pub(super) declaration_span: Option<crate::compiler_frontend::source::SourceSpan>,
}

#[derive(Clone)]
struct StablePrivateTrait {
    identity: CanonicalTraitIdentity,
    name: String,
    canonical_path: PathId,
    source_file: PathId,
    declaration_span: Option<crate::compiler_frontend::source::SourceSpan>,
    requirements: Box<[StablePrivateTraitRequirement]>,
}

#[derive(Clone)]
struct StablePrivateTraitRequirement {
    name: String,
    kind: StablePrivateTraitRequirementKind,
    span: Option<crate::compiler_frontend::source::SourceSpan>,
    sites: Option<TraitRequirementSites>,
}

#[derive(Clone)]
enum StablePrivateTraitRequirementKind {
    Field(CanonicalTypeIdentity),
    Method {
        receiver_mutable: bool,
        signature: StableTraitSignature,
        constraints: ConstraintSet,
    },
}

/// Frozen parameters and return contract of a private trait method or one of its callback inputs.
#[derive(Clone)]
struct StableTraitSignature {
    parameters: Box<[StablePrivateTraitParameter]>,
    return_contract: StableTraitReturnContract,
}

/// Frozen whole return contract of a private trait method.
///
/// WHAT: either the ordinary success/error blueprints or a declared Never contract.
/// WHY: trait requirements are matched exactly against implementing methods, so the frozen
///      contract must preserve the Never variant instead of collapsing it into no-value slots.
#[derive(Clone)]
enum StableTraitReturnContract {
    Returns(StableTraitReturns),
    Never,
}

impl StableTraitReturnContract {
    fn ordinary(&self) -> Option<&StableTraitReturns> {
        match self {
            Self::Returns(returns) => Some(returns),
            Self::Never => None,
        }
    }
}

/// Frozen ordinary success and error blueprints inside one private trait requirement contract.
///
/// WHAT: the ordered success blueprints and the independent error blueprint. Stored locally
/// because the slot type is a trait-blueprint resolver, not a shared `TypeId`.
#[derive(Clone)]
struct StableTraitReturns {
    success: Box<[StableTraitTypeBlueprint]>,
    error: Option<StableTraitTypeBlueprint>,
}

#[derive(Clone)]
struct StablePrivateTraitParameter {
    name: PathId,
    value_mode: ValueMode,
    parameter_type: StableTraitParameterType,
    span: Option<crate::compiler_frontend::source::SourceSpan>,
}

#[derive(Clone)]
enum StableTraitParameterType {
    Value(StableTraitTypeBlueprint),
    Callback {
        signature: StableTraitSignature,
        constraints: ConstraintSet,
    },
}

#[derive(Clone)]
enum StableTraitTypeBlueprint {
    This,
    Type(Box<MaterialisationTypeBlueprint>),
}

#[derive(Clone)]
struct StablePrivateEvidence {
    identity: CanonicalEvidenceIdentity,
    requirements: Box<[StablePrivateEvidenceRequirement]>,
}

#[derive(Clone)]
struct StablePrivateEvidenceRequirement {
    requirement_name: String,
    member: SelectedMember,
    method_site: Option<(
        crate::compiler_frontend::source::SourceSpan,
        crate::compiler_frontend::source::FrozenIdentityHandle,
    )>,
    /// Concrete source binding, so each environment that installs this row can call it.
    /// `None` for generic templates, which keep their own lane.
    callable: Option<StableCallableBinding>,
}
impl StablePrivateTrait {
    fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        self.canonical_path = remap.get(self.canonical_path);
        self.source_file = remap.get(self.source_file);
        for requirement in &mut self.requirements {
            if let StablePrivateTraitRequirementKind::Method { signature, .. } =
                &mut requirement.kind
            {
                signature.remap_path_ids(remap);
            }
        }
    }
}

impl StableTraitSignature {
    fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        for parameter in &mut self.parameters {
            parameter.name = remap.get(parameter.name);
            if let StableTraitParameterType::Callback { signature, .. } =
                &mut parameter.parameter_type
            {
                signature.remap_path_ids(remap);
            }
        }
    }

    fn collect_nominal_identities(&self, identities: &mut FxHashSet<CanonicalTypeIdentity>) {
        for parameter in &self.parameters {
            match &parameter.parameter_type {
                StableTraitParameterType::Value(value) => {
                    value.collect_nominal_identities(identities)
                }
                StableTraitParameterType::Callback { signature, .. } => {
                    signature.collect_nominal_identities(identities)
                }
            }
        }
        if let Some(returns) = self.return_contract.ordinary() {
            for returned in returns.success.iter().chain(returns.error.iter()) {
                returned.collect_nominal_identities(identities);
            }
        }
    }
}

impl StableTraitTypeBlueprint {
    fn collect_nominal_identities(&self, identities: &mut FxHashSet<CanonicalTypeIdentity>) {
        if let Self::Type(blueprint) = self {
            blueprint.collect_nominal_identities(identities);
        }
    }
}

impl StablePrivateEvidence {
    fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        for requirement in &mut self.requirements {
            if let SelectedMember::Source(path) = &mut requirement.member {
                *path = remap.get(*path);
            }
            if let Some(callable) = &mut requirement.callable {
                callable.remap_path_ids(remap);
            }
        }
    }
}

impl StableFunctionSignature {
    fn collect_nominal_identities(&self, identities: &mut FxHashSet<CanonicalTypeIdentity>) {
        for parameter in &self.parameters {
            match &parameter.parameter_type {
                StableParameterType::Value(blueprint) => {
                    blueprint.collect_nominal_identities(identities)
                }
                StableParameterType::Callback { signature, .. } => {
                    signature.collect_nominal_identities(identities)
                }
            }
            if let Some(default) = &parameter.folded_default {
                default.visit_type_identities(&mut |identity| {
                    collect_reachable_nominal_identities(identity, identities);
                });
            }
        }
        if let Some(returns) = self.return_contract.ordinary() {
            for returned in &returns.success {
                returned.collect_nominal_identities(identities);
            }
            if let Some(error_return) = &returns.error {
                error_return.collect_nominal_identities(identities);
            }
        }
    }
}

/// Authored symbols selected by retained body visibility. Call occurrences additionally select
/// private const executables for a template that has not yet been instantiated.
#[derive(Default)]
pub(super) struct StableBodyNames {
    pub(super) symbols: FxHashSet<String>,
    pub(super) free_calls: FxHashSet<String>,
    pub(super) member_calls: FxHashSet<String>,
    pub(super) namespace_calls: FxHashMap<String, FxHashSet<String>>,
    pub(super) qualified_calls: FxHashSet<PathSyntaxId>,
}

pub(super) fn stable_body_symbol_names(
    body: &GenericFunctionBody,
    string_table: &FrozenStringTable,
    collect_calls: bool,
) -> Result<StableBodyNames, InfrastructureFailure> {
    let (source_owner, token_range, token_sequence) = body.canonical_view();
    let mut cursor = crate::compiler_frontend::ast::generic_functions::templates::body_cursor(
        source_owner,
        token_range,
        token_sequence,
        "generic body symbol closure",
    )?;
    let mut names = StableBodyNames::default();
    let mut previous = None;
    let mut previous_path = None;
    let mut previous_symbol = None;
    let mut dotted_receiver = None;
    while let Some(token) = cursor.advance() {
        let is_eof = token.is_eof();
        if token.tag() == TokenTag::SYMBOL
            && let Some(symbol) = token.string_id()
        {
            let name = string_table.resolve(symbol);
            if previous == Some(TokenTag::DOT) {
                if cursor
                    .current()
                    .is_some_and(|next| next.tag() == TokenTag::OPEN_PARENTHESIS)
                {
                    names.member_calls.insert(name.to_owned());
                    if collect_calls && let Some(receiver) = dotted_receiver {
                        names
                            .namespace_calls
                            .entry(string_table.resolve(receiver).to_owned())
                            .or_default()
                            .insert(name.to_owned());
                    }
                }
            } else if previous == Some(TokenTag::PATH) {
                if cursor
                    .current()
                    .is_some_and(|next| next.tag() == TokenTag::OPEN_PARENTHESIS)
                    && collect_calls
                    && let Some(path) = previous_path
                {
                    names.qualified_calls.insert(path);
                }
                names.symbols.insert(name.to_owned());
            } else {
                if collect_calls
                    && cursor
                        .current()
                        .is_some_and(|next| next.tag() == TokenTag::OPEN_PARENTHESIS)
                {
                    names.free_calls.insert(name.to_owned());
                }
                names.symbols.insert(name.to_owned());
            }
        }
        dotted_receiver = if token.tag() == TokenTag::DOT {
            previous_symbol
        } else {
            None
        };
        previous = Some(token.tag());
        previous_path = token.path_syntax_id();
        previous_symbol = token
            .string_id()
            .filter(|_| token.tag() == TokenTag::SYMBOL);
        if is_eof {
            break;
        }
    }
    Ok(names)
}

/// Collect every nominal identity one canonical type reaches, including generic-instance bases.
///
/// WHY: `CanonicalTypeIdentity::visit` yields an instance and its arguments, but reconstructing
/// `Box of I32` inside a generated sidecar also needs the blueprint of `Box` itself. Blueprint
/// type trees already record that base explicitly; canonical identities carry it on the instance.
pub(super) fn collect_reachable_nominal_identities(
    identity: &CanonicalTypeIdentity,
    identities: &mut FxHashSet<CanonicalTypeIdentity>,
) {
    identity.visit(&mut |nested| {
        identities.insert(nested.clone());

        match nested {
            CanonicalTypeIdentity::GenericInstance { base, .. } => {
                identities.insert(CanonicalTypeIdentity::SourceNominal(base.clone()));
            }
            CanonicalTypeIdentity::ModulePrivateGenericInstance { base, .. } => {
                identities.insert(CanonicalTypeIdentity::ModulePrivateNominal(base.clone()));
            }
            _ => {}
        }
    });
}
pub(super) fn install_private_semantic_closure(
    nominal_source: &GenericTemplateArtefact,
    context: &ModuleMaterialisationContext,
    environment: &mut AstModuleEnvironment,
    services: &mut GeneratedValueMaterialisationServices<'_>,
    string_table: &mut StringTable,
    path_fork: &mut crate::compiler_frontend::symbols::path_interner::PathInternerFork,
) -> Result<(), PreparedFailure> {
    let external_package_registry = services.external_registry;
    for &row in &nominal_source.private_trait_rows {
        let stable_trait = &context.semantic_closure.traits[row];
        if environment
            .lookups
            .trait_environment
            .id_for_canonical_identity(&stable_trait.identity)
            .is_some()
        {
            continue;
        }
        let this_type = environment
            .type_environment
            .register_synthetic_generic_parameter(trait_this_name(string_table));
        let trait_id = environment.lookups.trait_environment.next_trait_id();
        let mut next_requirement_id = environment.lookups.trait_environment.next_requirement_id();
        let mut requirements = Vec::with_capacity(stable_trait.requirements.len());
        for stable_requirement in &stable_trait.requirements {
            let kind = match &stable_requirement.kind {
                StablePrivateTraitRequirementKind::Field(identity) => {
                    let type_id = intern_generated_canonical_type(
                        identity,
                        &mut environment.type_environment,
                        external_package_registry,
                        nominal_source,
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
                    TraitRequirementKind::Field(type_id)
                }
                StablePrivateTraitRequirementKind::Method {
                    receiver_mutable,
                    signature,
                    constraints,
                } => {
                    let receiver = if *receiver_mutable {
                        TraitReceiverRequirement::Mutable { this_type }
                    } else {
                        TraitReceiverRequirement::Immutable { this_type }
                    };
                    let FunctionSignature {
                        parameters,
                        return_contract,
                    } = intern_stable_trait_signature(
                        signature,
                        this_type,
                        nominal_source,
                        &mut environment.type_environment,
                        external_package_registry,
                        string_table,
                        path_fork,
                    )?;
                    TraitRequirementKind::Method(TraitMethodRequirement {
                        receiver,
                        parameters,
                        return_contract,
                        constraints: *constraints,
                        constraint_sites: RequiredConstraints::default(),
                    })
                }
            };
            requirements.push(ResolvedTraitRequirement {
                id: next_requirement_id,
                name: string_table.intern(&stable_requirement.name),
                span: stable_requirement.span,
                kind,
            });
            next_requirement_id.0 += 1;
        }
        let canonical_path = stable_trait.canonical_path;
        let source_file = stable_trait.source_file;
        let definition = ResolvedTraitDefinition {
            id: trait_id,
            name: string_table.intern(&stable_trait.name),
            canonical_path,
            source_file,
            this_type,
            requirements,
            declaration_span: stable_trait.declaration_span,
            visibility: TraitVisibility::Source { exported: false },
        };
        let lookups = Rc::get_mut(&mut environment.lookups)
            .expect("AST environment lookups are uniquely owned before materialisation");
        let trait_environment = Rc::make_mut(&mut lookups.trait_environment);
        for (stable, generated) in stable_trait
            .requirements
            .iter()
            .zip(&definition.requirements)
        {
            if let Some(sites) = &stable.sites {
                trait_environment.install_requirement_sites(generated.id, sites.clone());
            }
        }
        if trait_environment.insert(definition).is_some() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Private materialisation trait path was registered more than once",
            )
            .into());
        }
        trait_environment.register_path(canonical_path, trait_id)?;
        trait_environment.register_canonical_identity(stable_trait.identity.clone(), trait_id)?;
    }

    for &row in &nominal_source.evidence_rows {
        let stable_evidence = &context.semantic_closure.evidence[row];
        let target_type_id = intern_generated_canonical_type(
            stable_evidence.identity.target_type_identity(),
            &mut environment.type_environment,
            external_package_registry,
            nominal_source,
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
        let trait_id = environment
            .lookups
            .trait_environment
            .id_for_canonical_identity(stable_evidence.identity.trait_identity())
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Private materialisation evidence trait was not reconstructed",
                )
            })?;
        if environment
            .lookups
            .trait_evidence_environment
            .lookup(target_type_id, trait_id)
            .is_some()
        {
            continue;
        }
        let trait_definition = environment
            .lookups
            .trait_environment
            .get(trait_id)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Private materialisation evidence has no reconstructed trait definition",
                )
            })?;
        let requirements = stable_evidence
            .requirements
            .iter()
            .map(|requirement| {
                let trait_requirement = trait_definition
                    .requirements
                    .iter()
                    .find(|candidate| {
                        string_table.resolve(candidate.name) == requirement.requirement_name
                    })
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::GenericMaterialisation,
                            "Private materialisation evidence requirement is absent from its trait",
                        )
                    })?;
                Ok(TraitRequirementEvidence {
                    requirement_id: trait_requirement.id,
                    member: requirement.member,
                })
            })
            .collect::<Result<Vec<_>, InfrastructureFailure>>()?;
        // A private evidence row names a concrete method, which this generated environment needs
        // to call through the row. Several rows can name one method, so a path already present
        // is skipped.
        for requirement in &stable_evidence.requirements {
            if let Some((span, owner)) = &requirement.method_site
                && let Some(path) = requirement.member.source_path()
            {
                let lookups = Rc::get_mut(&mut environment.lookups)
                    .expect("AST lookups are unique during materialisation");
                Rc::make_mut(&mut lookups.receiver_methods)
                    .imported_method_sites
                    .insert(path, (*span, owner.clone()));
            }
            let Some(callable) = &requirement.callable else {
                continue;
            };
            if environment
                .lookups
                .imported_functions_by_local_path
                .contains_key(&callable.local_path)
            {
                continue;
            }
            callable.install_requester_callable(
                context.ordered_call_descriptors.get(&callable.target),
                environment,
                services,
                nominal_source,
                string_table,
                path_fork,
            )?;
        }
        let definition = TraitEvidenceDefinition {
            id: TraitEvidenceId(0),
            kind: TraitEvidenceKind::Selected,
            target_type_id,
            trait_id,

            requirements,
        };
        let lookups = Rc::get_mut(&mut environment.lookups)
            .expect("AST environment lookups are uniquely owned before materialisation");
        Rc::make_mut(&mut lookups.trait_evidence_environment).insert(definition);
    }
    Ok(())
}

fn intern_stable_trait_signature(
    stable: &StableTraitSignature,
    this_type: TypeId,
    nominal_source: &impl MaterialisationNominalSource,
    type_environment: &mut TypeEnvironment,
    external_package_registry: &ExternalPackageRegistry,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<FunctionSignature, PreparedFailure> {
    let mut parameters = Vec::with_capacity(stable.parameters.len());
    for parameter in &stable.parameters {
        let (type_id, callback) = match &parameter.parameter_type {
            StableTraitParameterType::Value(value) => (
                intern_stable_trait_type(
                    value,
                    this_type,
                    nominal_source,
                    type_environment,
                    external_package_registry,
                    string_table,
                    path_fork,
                )?,
                None,
            ),
            StableTraitParameterType::Callback {
                signature,
                constraints,
            } => {
                let signature = intern_stable_trait_signature(
                    signature,
                    this_type,
                    nominal_source,
                    type_environment,
                    external_package_registry,
                    string_table,
                    path_fork,
                )?;
                (
                    intern_resolved_function_signature(&signature, type_environment),
                    Some(Arc::new(CallbackContract {
                        signature,
                        constraints: *constraints,
                        constraint_sites: RequiredConstraints::default(),
                    })),
                )
            }
        };
        parameters.push(FunctionParameter {
            id: parameter.name,
            type_id,
            value_mode: parameter.value_mode,
            default: None,
            binding_span: parameter.span,
            callback,
        });
    }
    let return_contract = match &stable.return_contract {
        StableTraitReturnContract::Returns(returns) => {
            let mut intern = |returned| {
                intern_stable_trait_type(
                    returned,
                    this_type,
                    nominal_source,
                    type_environment,
                    external_package_registry,
                    string_table,
                    path_fork,
                )
            };
            FunctionReturnContract::from_slots(
                returns
                    .success
                    .iter()
                    .map(&mut intern)
                    .collect::<Result<Vec<_>, _>>()?,
                returns.error.as_ref().map(intern).transpose()?,
            )
        }
        StableTraitReturnContract::Never => FunctionReturnContract::Never,
    };
    Ok(FunctionSignature {
        parameters,
        return_contract,
    })
}

fn intern_stable_trait_type(
    blueprint: &StableTraitTypeBlueprint,
    this_type: TypeId,
    nominal_source: &impl MaterialisationNominalSource,
    type_environment: &mut TypeEnvironment,
    external_package_registry: &ExternalPackageRegistry,
    string_table: &mut StringTable,
    path_fork: &mut crate::compiler_frontend::symbols::path_interner::PathInternerFork,
) -> Result<TypeId, PreparedFailure> {
    match blueprint {
        StableTraitTypeBlueprint::This => Ok(this_type),
        StableTraitTypeBlueprint::Type(blueprint) => intern_materialisation_type_blueprint(
            blueprint,
            &[this_type],
            nominal_source,
            type_environment,
            external_package_registry,
            string_table,
            path_fork,
        )
        .map_err(|error| {
            const_store_error_into_prepared_failure(error, string_table, Some(type_environment))
        }),
    }
}
impl ModuleMaterialisationCapture {
    /// Capture the union of local declarations that retained artefacts actually install.
    ///
    /// Folded values inline sibling constant values rather than retaining constant-path edges.
    /// Nominal dependencies still use the existing blueprint closure. Evidence is shared only
    /// among the templates that demanded it, never seeded from the whole-module proof cache.
    pub(super) fn stable_semantic_closure(
        &self,
        const_values: &ConstValueStore,
        retained_local_paths: &FxHashSet<PathId>,
        retained_evidence: &FxHashSet<(TypeId, TraitId)>,
        callable_contracts: &[StableCallableBinding],
        resources: &ModuleResourceTable,
        path_fork: &PathInternerFork,
    ) -> Result<StableSemanticClosure, InfrastructureFailure> {
        let mut constants = Vec::new();
        for row in const_values.iter_module_constant_views() {
            let path = *row.path;
            let metadata = row.metadata;
            if !retained_local_paths.contains(&path)
                || self
                    .binding_environment
                    .imported_declarations_by_local_path
                    .contains_key(&path)
            {
                continue;
            }
            let type_identity = self.stable_type_identity(metadata.type_id)?;
            let (value, sites) =
                self.stable_sited_value(const_values, row.id, resources, path_fork)?;
            constants.push(StableLocalConstant {
                sites,
                local_path: path,
                type_identity,
                value,
                span: metadata.span,
            });
        }
        constants.sort_by_key(|row| row.local_path);

        let mut aliases = self
            .resolved_type_aliases_by_path
            .iter()
            .filter(|(path, _)| {
                retained_local_paths.contains(*path)
                    && !self
                        .binding_environment
                        .imported_declarations_by_local_path
                        .contains_key(*path)
            })
            .map(|(path, alias)| {
                let target_type_identity = self.stable_alias_target_identity(path, alias)?;
                Ok(StableLocalAlias {
                    local_path: *path,
                    target_type_identity,
                    declaration_span: alias.declaration_span,
                })
            })
            .collect::<Result<Vec<_>, InfrastructureFailure>>()?;
        aliases.sort_by_key(|row| row.local_path);

        let traits = self.stable_private_traits()?;
        let evidence = self.stable_private_evidence(retained_evidence, callable_contracts)?;

        Ok(StableSemanticClosure {
            constants: constants.into_boxed_slice(),
            aliases: aliases.into_boxed_slice(),
            traits,
            evidence,
        })
    }
    fn stable_private_traits(&self) -> Result<Box<[StablePrivateTrait]>, InfrastructureFailure> {
        let mut traits = Vec::new();
        for definition in self.trait_environment.definitions() {
            let Some(identity) = self
                .trait_environment
                .canonical_identity_for_id(definition.id)
                .cloned()
            else {
                continue;
            };
            if !matches!(identity, CanonicalTraitIdentity::ModulePrivate(_)) {
                continue;
            }
            let requirements = definition
                .requirements
                .iter()
                .map(|requirement| {
                    let kind = match &requirement.kind {
                        TraitRequirementKind::Field(type_id) => {
                            let identity = self.stable_type_identity(*type_id)?;
                            StablePrivateTraitRequirementKind::Field(identity)
                        }
                        TraitRequirementKind::Method(method) => {
                            let signature = self.stable_trait_signature(
                                &method.parameters,
                                &method.return_contract,
                                definition.this_type,
                            )?;
                            StablePrivateTraitRequirementKind::Method {
                                receiver_mutable: matches!(
                                    method.receiver,
                                    TraitReceiverRequirement::Mutable { .. }
                                ),
                                signature,
                                constraints: method.constraints,
                            }
                        }
                    };
                    Ok(StablePrivateTraitRequirement {
                        name: self.string_table.resolve(requirement.name).to_owned(),
                        kind,
                        span: requirement.span,
                        sites: self
                            .trait_environment
                            .capture_requirement_sites(requirement, &self.frozen_identity_handle),
                    })
                })
                .collect::<Result<Box<[_]>, InfrastructureFailure>>()?;
            traits.push(StablePrivateTrait {
                identity,
                name: self.string_table.resolve(definition.name).to_owned(),
                canonical_path: definition.canonical_path,
                source_file: definition.source_file,
                declaration_span: definition.declaration_span,
                requirements,
            });
        }
        traits.sort_by(|left, right| left.identity.cmp(&right.identity));
        Ok(traits.into_boxed_slice())
    }

    fn stable_private_evidence(
        &self,
        retained_evidence: &FxHashSet<(TypeId, TraitId)>,
        callable_contracts: &[StableCallableBinding],
    ) -> Result<Box<[StablePrivateEvidence]>, InfrastructureFailure> {
        let mut evidence = Vec::with_capacity(retained_evidence.len());
        for &(target, trait_id) in retained_evidence {
            let definition = self
                .trait_evidence_environment
                .lookup(target, trait_id)
                .and_then(|id| self.trait_evidence_environment.get(id))
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Retained template evidence selection was not captured",
                    )
                })?;
            let identity = self.stable_evidence_identity(target, trait_id)?;
            let trait_definition =
                self.trait_environment
                    .get(definition.trait_id)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::GenericMaterialisation,
                            "Private materialisation evidence has no trait definition",
                        )
                    })?;
            let requirements = definition
                .requirements
                .iter()
                .map(|requirement| {
                    let trait_requirement = trait_definition
                        .requirements
                        .iter()
                        .find(|candidate| candidate.id == requirement.requirement_id)
                        .ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::GenericMaterialisation,
                                "Private materialisation evidence has no trait requirement",
                            )
                        })?;
                    Ok(StablePrivateEvidenceRequirement {
                        requirement_name: self
                            .string_table
                            .resolve(trait_requirement.name)
                            .to_owned(),
                        member: requirement.member,
                        method_site: requirement
                            .member
                            .source_path()
                            .and_then(|path| self.frozen_method_site(path)),
                        // Generic templates travel separately from concrete bindings.
                        callable: requirement.member.source_path().and_then(|path| {
                            callable_contracts
                                .binary_search_by_key(&path, |binding| binding.local_path)
                                .ok()
                                .map(|index| callable_contracts[index].clone())
                        }),
                    })
                })
                .collect::<Result<Box<[_]>, InfrastructureFailure>>()?;
            evidence.push(StablePrivateEvidence {
                identity,
                requirements,
            });
        }
        evidence.sort_unstable_by(|left, right| left.identity.cmp(&right.identity));
        Ok(evidence.into_boxed_slice())
    }

    fn stable_evidence_identity(
        &self,
        target: TypeId,
        trait_id: TraitId,
    ) -> Result<CanonicalEvidenceIdentity, InfrastructureFailure> {
        let trait_identity = self
            .trait_environment
            .canonical_identity_for_id(trait_id)
            .cloned()
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Retained template evidence has no canonical trait identity",
                )
            })?;
        Ok(CanonicalEvidenceIdentity::new(
            self.stable_type_identity(target)?,
            trait_identity,
        ))
    }

    pub(super) fn template_evidence_rows(
        &self,
        owner: GenericParameterListId,
        closure: &StableSemanticClosure,
    ) -> Result<Box<[usize]>, InfrastructureFailure> {
        let selections = self.receiver_methods.template_evidence.borrow();
        let mut rows = Vec::new();
        for &(target, trait_id) in selections.get(&owner).into_iter().flatten() {
            let identity = self.stable_evidence_identity(target, trait_id)?;
            let row = closure
                .evidence
                .binary_search_by(|row| row.identity.cmp(&identity))
                .map_err(|_| {
                    InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Retained template evidence has no declaring closure row",
                    )
                })?;
            rows.push(row);
        }
        rows.sort_unstable();
        Ok(rows.into_boxed_slice())
    }

    fn stable_trait_signature(
        &self,
        parameters: &[FunctionParameter],
        return_contract: &FunctionReturnContract,
        this_type: TypeId,
    ) -> Result<StableTraitSignature, InfrastructureFailure> {
        let parameters = parameters
            .iter()
            .map(|parameter| {
                let parameter_type = match &parameter.callback {
                    Some(contract) => StableTraitParameterType::Callback {
                        signature: self.stable_trait_signature(
                            &contract.signature.parameters,
                            &contract.signature.return_contract,
                            this_type,
                        )?,
                        constraints: contract.constraints,
                    },
                    None => StableTraitParameterType::Value(
                        self.stable_trait_type(parameter.type_id, this_type)?,
                    ),
                };
                Ok(StablePrivateTraitParameter {
                    name: parameter.id,
                    value_mode: parameter.value_mode,
                    parameter_type,
                    span: parameter.binding_span,
                })
            })
            .collect::<Result<Box<[_]>, InfrastructureFailure>>()?;
        let return_contract = match return_contract {
            FunctionReturnContract::Returns(returns) => {
                StableTraitReturnContract::Returns(StableTraitReturns {
                    success: returns
                        .success()
                        .iter()
                        .map(|type_id| self.stable_trait_type(*type_id, this_type))
                        .collect::<Result<Box<[_]>, InfrastructureFailure>>()?,
                    error: returns
                        .error()
                        .map(|type_id| self.stable_trait_type(type_id, this_type))
                        .transpose()?,
                })
            }
            FunctionReturnContract::Never => StableTraitReturnContract::Never,
        };
        Ok(StableTraitSignature {
            parameters,
            return_contract,
        })
    }

    fn stable_trait_type(
        &self,
        type_id: TypeId,
        this_type: TypeId,
    ) -> Result<StableTraitTypeBlueprint, InfrastructureFailure> {
        if type_id == this_type {
            Ok(StableTraitTypeBlueprint::This)
        } else {
            let this_parameter_id = match self.type_environment.get(this_type) {
                Some(TypeDefinition::GenericParameter(parameter)) => parameter.id,
                _ => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Private trait receiver is not represented by a generic parameter",
                    ));
                }
            };
            let parameter_slots = FxHashMap::from_iter([(this_parameter_id, 0)]);
            Ok(StableTraitTypeBlueprint::Type(Box::new(
                self.materialisation_type_blueprint(type_id, &parameter_slots)?,
            )))
        }
    }

    pub(super) fn stable_local_declaration_bindings(
        &self,
        const_values: &ConstValueStore,
        selected_paths: &FxHashSet<PathId>,
    ) -> Box<[PathId]> {
        let mut paths = selected_paths
            .iter()
            .filter(|path| {
                (const_values.value_for_path(path).is_some()
                    && !self
                        .binding_environment
                        .imported_declarations_by_local_path
                        .contains_key(*path))
                    || (self.resolved_type_aliases_by_path.contains_key(*path)
                        && !self
                            .binding_environment
                            .imported_declarations_by_local_path
                            .contains_key(*path))
            })
            .copied()
            .collect::<Vec<_>>();
        paths.sort();
        paths.into_boxed_slice()
    }
    pub(super) fn selected_visible_paths(
        &self,
        source_file: &PathId,
        referenced_names: &FxHashSet<String>,
        member_calls: &FxHashSet<String>,
        path_fork: &PathInternerFork,
        calls: Option<(&StableBodyNames, &mut FxHashSet<PathId>)>,
    ) -> Result<FxHashSet<PathId>, InfrastructureFailure> {
        let visibility = self.binding_environment.visibility_for(source_file)?;
        let mut calls = calls;
        let mut selected = FxHashSet::default();
        for (name, target) in &visibility.visible_source_names {
            let name = self.string_table.resolve(*name);
            if referenced_names.contains(name) {
                selected.insert(*target.local_path());
            }
            if let Some((names, called_paths)) = calls.as_mut()
                && names.free_calls.contains(name)
            {
                called_paths.insert(*target.local_path());
            }
        }
        selected.extend(
            visibility
                .visible_type_alias_names
                .iter()
                .chain(visibility.visible_trait_names.iter())
                .filter(|(name, _)| referenced_names.contains(self.string_table.resolve(**name)))
                .map(|(_, target)| *target.local_path()),
        );
        for (name, methods) in &visibility.visible_receiver_methods {
            let name = self.string_table.resolve(*name);
            if referenced_names.contains(name) || member_calls.contains(name) {
                selected.extend(methods.iter().map(|method| *method.target.local_path()));
            }
        }
        // WHY: a value-carried method reaches the body through its receiver value, so a referenced
        // name selects it whether or not the name is visible in the body's file.
        selected.extend(self.value_carried_paths_for_names(referenced_names, member_calls));
        for (name, record) in &visibility.visible_namespace_records {
            let namespace = self.string_table.resolve(*name);
            if referenced_names.contains(namespace) {
                let namespace_calls = calls.as_mut().and_then(|(names, called_paths)| {
                    names
                        .namespace_calls
                        .get(namespace)
                        .map(|members| (members, &self.string_table, &mut **called_paths))
                });
                collect_namespace_source_paths(record, &mut selected, namespace_calls);
            }
        }
        // WHY: an imported receiver method is projected under the authored binding path of its
        // nominal (`child(nominal binding, method name)`). A body that reaches the method must
        // therefore also capture that nominal binding; otherwise the restored body projects the
        // nominal at its deterministic path and the captured method path would not resolve.
        let nominal_paths = selected
            .iter()
            .filter(|path| {
                self.resolved_function_signatures_by_path
                    .get(*path)
                    .is_some_and(|resolved| resolved.receiver.is_some())
            })
            .filter_map(|path| path_fork.try_parent(*path))
            .filter(|parent| {
                self.binding_environment
                    .imported_declarations_by_local_path
                    .get(parent)
                    .is_some_and(|origin| matches!(origin, OriginDeclarationId::Type(_)))
            })
            .collect::<Vec<_>>();
        selected.extend(nominal_paths);
        Ok(selected)
    }

    /// Function paths of the value-carried receiver methods that a body's referenced names select.
    ///
    /// WHAT: a referenced name selects each value-carried method with that name, whether or not the
    /// name is visible in the body's file.
    /// WHY: a value-carried method reaches a body through its receiver value, so file visibility
    /// must not decide whether it is captured.
    pub(super) fn value_carried_paths_for_names(
        &self,
        referenced_names: &FxHashSet<String>,
        member_calls: &FxHashSet<String>,
    ) -> Vec<PathId> {
        self.receiver_methods.value_carried_paths_named(|name| {
            let name = self.string_table.resolve(name);
            referenced_names.contains(name) || member_calls.contains(name)
        })
    }

    /// Stable target of a function reached through a visible name or a value-carried method.
    ///
    /// WHAT: a source target that carries its own identity wins; otherwise the path decides.
    /// WHY: a visible-name entry already carries its target, while a value-carried entry is known
    /// only by its path.
    pub(super) fn stable_target_for_path(
        &self,
        target: &SourceFunctionTarget,
    ) -> Option<StableFunctionTarget> {
        StableFunctionTarget::capture(target)
            .or_else(|| self.stable_target_for_local_path(target.local_path()))
    }

    /// Stable target of the function at one canonical path.
    ///
    /// WHAT: a retained executable contract wins; otherwise a generic template resolves through its
    /// declaration identity.
    /// WHY: the contract owns the identity of every concrete executable, including same-module
    /// methods, so it is consulted before the template.
    pub(super) fn stable_target_for_local_path(
        &self,
        local_path: &PathId,
    ) -> Option<StableFunctionTarget> {
        if let Some(stable) = self
            .imported_functions_by_local_path
            .get(local_path)
            .and_then(|contract| StableFunctionTarget::capture(&contract.target))
        {
            return Some(stable);
        }
        self.generic_function_templates_by_path
            .get(local_path)
            .and_then(|template| match template.declaration_identity.as_ref()? {
                GeneratedDeclarationIdentity::Public(origin) => {
                    Some(StableFunctionTarget::Imported(origin.clone()))
                }
                GeneratedDeclarationIdentity::ModulePrivate(identity) => {
                    Some(StableFunctionTarget::ModulePrivate(identity.clone()))
                }
            })
    }

    pub(super) fn stable_declaration_bindings(
        &self,
        selected_paths: &FxHashSet<PathId>,
        declarations: &FxHashMap<&OriginDeclarationId, &PublicDeclarationRecord>,
    ) -> Box<[StableDeclarationBinding]> {
        let mut bindings = Vec::new();
        for path in selected_paths {
            if let Some(origin) = self
                .binding_environment
                .imported_declarations_by_local_path
                .get(path)
                && self
                    .binding_environment
                    .imported_declarations_by_origin
                    .contains_key(origin)
            {
                bindings.push(StableDeclarationBinding {
                    local_path: *path,
                    origin: origin.clone(),
                });
                continue;
            }
            let origin = self.public_origin_for_path(path);
            if let Some(origin) = origin
                && declarations.contains_key(&origin)
            {
                bindings.push(StableDeclarationBinding {
                    local_path: *path,
                    origin,
                });
            }
        }
        bindings.sort_by_key(|binding| binding.local_path);
        bindings.into_boxed_slice()
    }

    fn public_origin_for_path(&self, path: &PathId) -> Option<OriginDeclarationId> {
        if let Some(template) = self.generic_function_templates_by_path.get(path)
            && let Some(GeneratedDeclarationIdentity::Public(origin)) =
                template.declaration_identity.as_ref()
        {
            return Some(OriginDeclarationId::Function(origin.clone()));
        }
        if let Some(contract) = self.imported_functions_by_local_path.get(path)
            && let SourceFunctionTarget::Imported { origin, .. } = &contract.target
        {
            return Some(OriginDeclarationId::Function(origin.clone()));
        }
        if let Some(type_id) = self.nominal_type_ids_by_path.get(path)
            && let Some(CanonicalTypeIdentity::SourceNominal(origin)) = self
                .type_environment
                .canonical_identity_for_type_id(*type_id)
        {
            return Some(OriginDeclarationId::Type(origin.clone()));
        }
        if let Some(trait_id) = self.trait_environment.id_for_path(path)
            && let Some(CanonicalTraitIdentity::Source(origin)) =
                self.trait_environment.canonical_identity_for_id(trait_id)
        {
            return Some(OriginDeclarationId::Trait(origin.clone()));
        }
        None
    }

    pub(super) fn stable_callable_bindings(
        &self,
        const_values: &ConstValueStore,
        selected_paths: &FxHashSet<PathId>,
        resources: &ModuleResourceTable,
        path_fork: &PathInternerFork,
    ) -> Result<Box<[StableCallableBinding]>, InfrastructureFailure> {
        let mut callables = Vec::new();
        for path in selected_paths {
            if self.generic_function_templates_by_path.contains_key(path) {
                continue;
            }
            let Some(contract) = self.imported_functions_by_local_path.get(path) else {
                continue;
            };
            let Some(target) = StableFunctionTarget::capture(&contract.target) else {
                continue;
            };
            let Some(resolved) = self.resolved_function_signatures_by_path.get(path) else {
                continue;
            };
            callables.push(StableCallableBinding {
                local_path: *path,
                target,
                signature: std::sync::Arc::new(self.stable_function_signature(
                    const_values,
                    &resolved.signature,
                    &FxHashMap::default(),
                    resources,
                    path_fork,
                )?),
                summary: contract.summary.clone(),
            });
        }
        callables.sort_by_key(|binding| binding.local_path);
        Ok(callables.into_boxed_slice())
    }
    /// Collect the nominal blueprints one template's generated sidecar can need.
    ///
    /// WHAT: gathers every canonical identity the artefact reaches (retained callable and receiver
    /// signatures and defaults, selected nominals, selected constants and their folded values,
    /// selected alias targets, private traits and retained evidence) and keeps each blueprint.
    /// WHY: this is the single owner of blueprint closure collection. Every canonical identity
    /// source runs through [`collect_reachable_nominal_identities`], because a concrete
    /// `Box of I32` identity also needs the `Box` blueprint and canonical identities carry that
    /// base on the instance rather than as a nested identity.
    pub(super) fn stable_nominal_blueprints<'a>(
        &self,
        const_values: &ConstValueStore,
        selected_paths: &FxHashSet<PathId>,
        signatures: impl IntoIterator<Item = &'a StableFunctionSignature>,
        template_roots: Option<TemplateNominalRoots<'_>>,
        resources: &ModuleResourceTable,
        path_fork: &PathInternerFork,
    ) -> Result<StableNominalClosure, InfrastructureFailure> {
        let mut identities = FxHashSet::default();
        for signature in signatures {
            signature.collect_nominal_identities(&mut identities);
        }
        for path in selected_paths {
            if let Some(type_id) = self.nominal_type_ids_by_path.get(path)
                && let Some(identity) = self
                    .type_environment
                    .canonical_identity_for_type_id(*type_id)
            {
                collect_reachable_nominal_identities(identity, &mut identities);
            }
            if let Some(value_id) = const_values.value_for_path(path) {
                if let Some(metadata) = const_values.metadata(value_id)
                    && let Ok(identity) = self.stable_type_identity(metadata.type_id)
                {
                    collect_reachable_nominal_identities(&identity, &mut identities);
                }
                if let Ok(value) =
                    self.stable_folded_value_at_path(const_values, path, resources, path_fork)
                {
                    value.visit_type_identities(&mut |identity| {
                        collect_reachable_nominal_identities(identity, &mut identities);
                    });
                }
            }
            if let Some(alias) = self.resolved_type_aliases_by_path.get(path) {
                // Local generic alias rows already have their canonical targets. Const rows and
                // imported aliases do not use that shared alias closure.
                let retained = template_roots.as_ref().and_then(|roots| {
                    let aliases = &roots.semantic_closure.aliases;
                    let row = aliases
                        .binary_search_by_key(path, |row| row.local_path)
                        .ok()?;
                    Some(&aliases[row].target_type_identity)
                });
                if let Some(identity) = retained {
                    collect_reachable_nominal_identities(identity, &mut identities);
                } else if let Ok(identity) = self.stable_alias_target_identity(path, alias) {
                    collect_reachable_nominal_identities(&identity, &mut identities);
                }
            }
        }

        let semantic_closure = template_roots.as_ref().map(|roots| roots.semantic_closure);
        let mut private_traits = FxHashSet::default();
        if let Some(roots) = template_roots {
            private_traits = roots.private_traits;
            for probe in roots.conversion_probes {
                probe.target.collect_nominal_identities(&mut identities);
                if let identity @ CanonicalTraitIdentity::ModulePrivate(_) = &probe.bound {
                    private_traits.insert(identity.clone());
                }
            }
            for &row in roots.evidence_rows {
                let evidence = &roots.semantic_closure.evidence[row];
                if let identity @ CanonicalTraitIdentity::ModulePrivate(_) =
                    evidence.identity.trait_identity()
                {
                    private_traits.insert(identity.clone());
                }
                collect_reachable_nominal_identities(
                    evidence.identity.target_type_identity(),
                    &mut identities,
                );
                for callable in evidence
                    .requirements
                    .iter()
                    .filter_map(|row| row.callable.as_ref())
                {
                    callable
                        .signature
                        .collect_nominal_identities(&mut identities);
                }
            }
        }
        self.close_nominal_dependencies(identities, private_traits, semantic_closure)
    }

    /// Follow nominal members, defaults and bounds together: a private trait field can refer to
    /// a nominal that introduces further bounds, and neither edge implies body-wide reachability.
    fn close_nominal_dependencies(
        &self,
        mut identities: FxHashSet<CanonicalTypeIdentity>,
        mut private_traits: FxHashSet<CanonicalTraitIdentity>,
        semantic_closure: Option<&StableSemanticClosure>,
    ) -> Result<StableNominalClosure, InfrastructureFailure> {
        let mut blueprints = FxHashMap::default();
        let mut discovered = FxHashSet::default();
        let mut private_trait_rows = FxHashSet::default();
        let trait_definitions = semantic_closure.map_or(&[][..], |closure| closure.traits.as_ref());
        while !identities.is_empty() || !private_traits.is_empty() {
            for identity in private_traits.drain() {
                let row = trait_definitions
                    .binary_search_by(|row| row.identity.cmp(&identity))
                    .map_err(|_| {
                        InfrastructureFailure::internal(
                            CompilerStage::GenericMaterialisation,
                            "Retained template trait has no declaring closure row",
                        )
                    })?;
                if !private_trait_rows.insert(row) {
                    continue;
                }
                for requirement in &trait_definitions[row].requirements {
                    match &requirement.kind {
                        StablePrivateTraitRequirementKind::Field(identity) => {
                            collect_reachable_nominal_identities(identity, &mut identities);
                        }
                        StablePrivateTraitRequirementKind::Method { signature, .. } => {
                            signature.collect_nominal_identities(&mut identities);
                        }
                    }
                }
            }

            for identity in identities.drain() {
                if blueprints.contains_key(&identity) {
                    continue;
                }
                let Some(blueprint) = self.nominal_blueprints.get(&identity) else {
                    continue;
                };
                if semantic_closure.is_some() {
                    private_traits.extend(
                        blueprint
                            .generic_parameters
                            .iter()
                            .flat_map(|parameter| parameter.limit.traits())
                            .filter(|bound| {
                                matches!(bound, CanonicalTraitIdentity::ModulePrivate(_))
                            })
                            .cloned(),
                    );
                }
                for field in blueprint.definition.fields.iter().chain(
                    blueprint
                        .definition
                        .variants
                        .iter()
                        .flat_map(|variant| variant.payload_fields.iter()),
                ) {
                    field.field_type.collect_nominal_identities(&mut discovered);
                    if let Some(default) = &field.folded_default {
                        default.visit_type_identities(&mut |identity| {
                            collect_reachable_nominal_identities(identity, &mut discovered);
                        });
                    }
                }
                blueprints.insert(identity, blueprint.clone());
            }
            std::mem::swap(&mut identities, &mut discovered);
        }

        let mut private_trait_rows = private_trait_rows.into_iter().collect::<Vec<_>>();
        private_trait_rows.sort_unstable();
        Ok(StableNominalClosure {
            blueprints,
            private_trait_rows: private_trait_rows.into_boxed_slice(),
        })
    }

    /// Capture all existing lookup aliases for the retained canonical nominal closure.
    ///
    /// Visibility selects semantic dependencies, not the complete alias index. Signature-only
    /// imports and inherited canonical paths still belong to the generated publication domain.
    pub(super) fn stable_nominal_bindings(
        &self,
        blueprints: &FxHashMap<CanonicalTypeIdentity, NominalMaterialisationBlueprint>,
    ) -> Box<[StableNominalBinding]> {
        let mut bindings = self
            .type_environment
            .nominal_path_bindings()
            .filter_map(|(path, type_id)| {
                // Hidden children and literal sites travel as blueprints, never source bindings.
                if self.type_environment.is_anonymous_custom_type(type_id) {
                    return None;
                }
                let identity = self
                    .type_environment
                    .canonical_identity_for_type_id(type_id)?;
                blueprints
                    .contains_key(identity)
                    .then(|| StableNominalBinding {
                        local_path: path,
                        identity: identity.clone(),
                    })
            })
            .collect::<Vec<_>>();
        bindings.sort_by_key(|binding| binding.local_path);
        bindings.dedup_by_key(|binding| binding.local_path);
        bindings.into_boxed_slice()
    }
}
