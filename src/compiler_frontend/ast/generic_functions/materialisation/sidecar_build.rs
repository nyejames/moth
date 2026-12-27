//! Generated sidecar environment construction, emission and evidence installation.
use super::super::{GenericFunctionInstantiationRequest, GenericFunctionTemplate};
use super::artefact_emit::{
    ModuleMaterialisationContext, SignatureDefaults, StableFunctionMaterialisationContext,
};
use super::nominal_blueprints::{
    intern_generated_canonical_type, intern_materialisation_type_blueprint, stable_type_identity,
};
use super::preparation_freeze::{
    ConversionProbeSurface, ModuleMaterialisationCapture, ModuleMaterialisationPreparation,
    ProbeCallable,
};
use super::stable_types::{
    GeneratedValueMaterialisationServices, MaterialisationNominalSource, StableConversionProbe,
    const_store_error_into_prepared_failure,
};
use super::{GenericMaterialisationPurpose, MaterialisedGenericAst, MaterialisedGenericBody};
use crate::compiler_frontend::ast::generic_bounds::{
    BoundDemand, BoundEvidenceSelection, BoundLookup, applied_receiver_arguments,
    evidence_for_type, select_bound,
};
use crate::compiler_frontend::ast::{
    AstImportedFunctionContract, ReceiverMethodCatalog, ReceiverMethodEntry,
};

use crate::compiler_frontend::ast::module_ast::build_context::AstPhaseContext;
use crate::compiler_frontend::ast::module_ast::emission::AstEmitter;
use crate::compiler_frontend::ast::module_ast::environment::AstModuleEnvironment;
use crate::compiler_frontend::ast::module_ast::finalization::{
    AstFinalizer, MaterialisationContextRetention,
};
use crate::compiler_frontend::ast::receiver_methods::ConversionProbeResolution;
use crate::compiler_frontend::ast::statements::functions::{
    CallbackContract, FunctionParameter, FunctionSignature, MaterialisedFunctionSignature,
};
use crate::compiler_frontend::ast::type_resolution::intern_resolved_function_signature;
use crate::compiler_frontend::builtins::casts::targets::BuiltinCastFallibility;
use crate::compiler_frontend::builtins::casts::traits::{
    builtin_cast_trait_metadata, core_cast_trait_for_target_and_fallibility,
};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalEvidenceIdentity, CanonicalTraitIdentity, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::PreparedFailure;
use crate::compiler_frontend::datatypes::FunctionReturnContract;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::generic_bindings::GenericTypeBindings;
use crate::compiler_frontend::datatypes::generic_parameters::TypeParameterId;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::{CallableEvaluation, ReceiverKey};
use crate::compiler_frontend::execution_constraints::{ConstraintObligations, RequiredConstraints};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget;
use crate::compiler_frontend::module_compilation::ProviderMaterialisationRegistry;
use crate::compiler_frontend::public_call_summary::PublicCallSummary;
use crate::compiler_frontend::public_call_summary::{
    FunctionReturnAliasSummary, PublicCallMutationEffect, PublicCallParameterAccess,
    PublicCallParameterSummary,
};
use crate::compiler_frontend::semantic_identity::{
    GeneratedDeclarationIdentity, GeneratedFunctionIdentity,
};
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};

use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::traits::definitions::{
    ResolvedTraitDefinition, ResolvedTraitRequirement, TraitMethodRequirement,
    TraitReceiverRequirement, TraitRequirementKind,
};
use crate::compiler_frontend::traits::environment::{
    CoreTraitKind, TraitEnvironment, trait_this_name,
};
use crate::compiler_frontend::traits::evidence::TraitEvidenceDefinition;
use crate::compiler_frontend::traits::evidence::environment::{
    SelectedMember, TraitEvidenceKind, TraitRequirementEvidence,
};
use crate::compiler_frontend::traits::evidence::requirement_matching::{
    builtin_member, matches_common_field,
};
use crate::compiler_frontend::traits::ids::{TraitEvidenceId, TraitId};
use rustc_hash::FxHashMap;
use rustc_hash::FxHashSet;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;

impl ModuleMaterialisationCapture {
    pub(crate) fn generic_function_templates(&self) -> &FxHashMap<PathId, GenericFunctionTemplate> {
        &self.generic_function_templates_by_path
    }

    pub(super) fn rebuild_generic_template_identity_index(
        &mut self,
    ) -> Result<(), InfrastructureFailure> {
        self.generic_template_paths_by_identity =
            Self::generic_template_identity_index(&self.generic_function_templates_by_path)?;
        Ok(())
    }

    pub(super) fn generic_template_identity_index(
        templates: &FxHashMap<PathId, GenericFunctionTemplate>,
    ) -> Result<FxHashMap<GeneratedDeclarationIdentity, PathId>, InfrastructureFailure> {
        let mut paths_by_identity = FxHashMap::default();
        for (path, template) in templates {
            if template.body_tokens.is_none() {
                continue;
            }
            let Some(identity) = template.declaration_identity.as_ref() else {
                continue;
            };
            if let Some(previous_path) = paths_by_identity.insert(identity.clone(), *path) {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    format!(
                        "Generic template identity {identity:?} is retained at both {previous_path:?} and {path:?}",
                    ),
                ));
            }
        }
        Ok(paths_by_identity)
    }
}

impl ModuleMaterialisationPreparation {
    #[cfg(test)]
    #[cfg_attr(
        feature = "timers",
        allow(
            clippy::too_many_arguments,
            reason = "one prepared materialisation request keeps requester context, live interner tables, the borrowed provider registry and timing separate"
        )
    )]
    pub(crate) fn materialise_ast(
        &self,
        identity: &GeneratedFunctionIdentity,
        requester_context: &ModuleMaterialisationPreparation,
        requester_call_span: Option<SourceSpan>,
        string_table: &mut StringTable,
        path_fork: &mut PathInternerFork,
        provider_materialisations: &ProviderMaterialisationRegistry,
        #[cfg(feature = "timers")] timing_context: Option<crate::timing::TimingContext>,
    ) -> Result<MaterialisedGenericAst, PreparedFailure> {
        self.materialise_ast_for(
            identity,
            requester_context,
            requester_call_span,
            string_table,
            path_fork,
            provider_materialisations,
            GenericMaterialisationPurpose::Executable,
            #[cfg(feature = "timers")]
            timing_context,
        )
        .map(MaterialisedGenericBody::into_executable)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "A concrete request carries its rule purpose alongside requester identity and materialisation services."
    )]
    pub(crate) fn materialise_ast_for(
        &self,
        identity: &GeneratedFunctionIdentity,
        requester_context: &ModuleMaterialisationPreparation,
        requester_call_span: Option<SourceSpan>,
        string_table: &mut StringTable,
        path_fork: &mut PathInternerFork,
        provider_materialisations: &ProviderMaterialisationRegistry,
        purpose: GenericMaterialisationPurpose,
        #[cfg(feature = "timers")] timing_context: Option<crate::timing::TimingContext>,
    ) -> Result<MaterialisedGenericBody, PreparedFailure> {
        let (declaring_context, template_index) = self
            .declaring_context_for_identity(identity.declaration())
            .ok_or_else(|| {
                PreparedFailure::from(InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Generated request has no retained declaring-module generic template",
                ))
            })?;
        declaring_context.materialise_ast_at_for(
            template_index,
            super::ModuleMaterialisationInput {
                identity,
                requester_context,
                requester_call_span,
                external_package_registry: &self.external_package_registry,
                string_table,
                path_fork,
                style_directives: &self.style_directives,
                provider_materialisations,
                template_const_loop_iteration_limit: self.template_const_loop_iteration_limit,
                #[cfg(feature = "timers")]
                timing_context,
            },
            purpose,
        )
    }
}
/// One generated request with the original stable declaring authority and requester evidence.
pub(super) struct GeneratedSidecarRequest<'a> {
    pub identity: &'a GeneratedFunctionIdentity,
    pub function_path: PathId,
    pub requester_context: &'a ModuleMaterialisationPreparation,
    pub declaring_context: &'a ModuleMaterialisationContext,
    pub requester_call_span: Option<SourceSpan>,
    pub conversion_probes: &'a [StableConversionProbe],
}

/// Emit one generated sidecar after its lane-specific environment has been prepared.
///
/// WHAT: reconstructs generated type arguments and requester evidence, emits the generated
///       request, finalises its AST and carries both source blueprint sets into the result.
/// WHY: all bodies use the same stable reconstruction path, and requester evidence must enter
///       that fresh domain before body emission.
pub(super) fn emit_materialised_sidecar<PrimarySource>(
    mut phase_context: AstPhaseContext<'_>,
    mut environment: AstModuleEnvironment,
    request: GeneratedSidecarRequest<'_>,
    primary_source: &PrimarySource,
    path_fork: &mut crate::compiler_frontend::symbols::path_interner::PathInternerFork,
    string_table: &mut StringTable,
    purpose: GenericMaterialisationPurpose,
) -> Result<MaterialisedGenericBody, PreparedFailure>
where
    PrimarySource: MaterialisationNominalSource,
{
    let GeneratedSidecarRequest {
        identity,
        function_path,
        requester_context,
        declaring_context,
        requester_call_span,
        conversion_probes,
    } = request;
    let type_arguments = identity.type_arguments();
    let nominal_source = (primary_source, requester_context);
    let first_requester_type = environment.type_environment.type_count();
    let mut materialised_type_arguments = Vec::with_capacity(type_arguments.len());
    for canonical_identity in type_arguments {
        let type_id = intern_generated_canonical_type(
            canonical_identity,
            &mut environment.type_environment,
            phase_context.external_package_registry.as_ref(),
            &nominal_source,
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
        materialised_type_arguments.push(type_id);
    }
    if let Some(services) = &mut phase_context.file_value_resolution {
        Rc::make_mut(services).literal_domain = Some(
            crate::compiler_frontend::ast::module_ast::scope_context::LiteralDomain::Generated(
                Rc::new(identity.clone()),
            ),
        );
    }
    let mut value_services = GeneratedValueMaterialisationServices {
        external_registry: phase_context.external_package_registry.as_ref(),
        module_resources: Rc::clone(
            &phase_context
                .file_value_resolution
                .as_ref()
                .ok_or_else(|| {
                    PreparedFailure::from(InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Generated evidence has no file-value services",
                    ))
                })?
                .module_resources,
        ),
        const_values: &mut phase_context.const_values,
        budget_span: requester_call_span,
        budget_owner: Some(requester_context.frozen_identity_handle.clone()),
    };
    install_generated_request_evidence(
        identity,
        requester_context,
        primary_source,
        &mut environment,
        string_table,
        path_fork,
        &mut value_services,
    )?;
    install_generated_conversion_probes(
        conversion_probes,
        &materialised_type_arguments,
        requester_context.probe_surface.as_deref(),
        &nominal_source,
        &mut environment,
        &mut value_services,
        string_table,
        path_fork,
    )?;
    restore_requester_nominal_bounds(
        first_requester_type,
        requester_context,
        &nominal_source,
        &mut environment,
        value_services.external_registry,
        string_table,
        path_fork,
    )?;

    // Only nominals actually reconstructed here have requester spellings to restore. Include
    // types reached through evidence and bound requirements, not the requester's full catalogue.
    for binding in &requester_context.nominal_bindings {
        let Some(type_id) = environment
            .type_environment
            .type_id_for_canonical_identity(&binding.identity)
        else {
            continue;
        };
        environment
            .type_environment
            .register_nominal_path_alias(binding.local_path, type_id)?;
    }

    // Finalization runs after the emitter releases its parsing context, so retain the exact
    // body owner rather than inferring ownership from the declaring or reporting context.
    let body_owner = environment
        .lookups
        .generic_function_templates_by_path
        .get(&function_path)
        .and_then(|template| template.body_tokens.as_ref())
        .and_then(|body| body.frozen_identity_handle())
        .cloned();

    let source_owner = body_owner
        .clone()
        .unwrap_or_else(|| declaring_context.frozen_identity_handle());

    let request = GenericFunctionInstantiationRequest::generated(
        identity.declaration(),
        function_path,
        materialised_type_arguments.into_boxed_slice(),
        path_fork,
        string_table,
        requester_call_span,
    )
    .map_err(|diagnostic| {
        PreparedFailure::capture_diagnosed(
            DiagnosticBag::from(diagnostic),
            string_table.clone(),
            Some(&environment.type_environment),
            None,
        )
    })?;
    let instance_path = request.instance_path;
    #[cfg(feature = "timers")]
    let timing_context = phase_context.timing_context;
    let emitted = {
        crate::timing_scope_attributed!(
            timing_guard_generated_ast_emit,
            crate::timing::TimingMetric::FrontendGeneratedAstEmit,
            timing_context
        );
        AstEmitter::new(
            &mut phase_context,
            &mut environment,
            1,
            path_fork,
            FxHashMap::default(),
        )
        .with_generic_call_site_identity_handle(requester_context.frozen_identity_handle.clone())
        .with_source_doc_publication(false)
        .emit_generated_request(request, string_table)?
    };

    let mut body = {
        crate::timing_scope_attributed!(
            timing_guard_generated_ast_finalise,
            crate::timing::TimingMetric::FrontendGeneratedAstFinalise,
            timing_context
        );
        let finalizer = AstFinalizer::new(phase_context, environment, path_fork);
        match purpose {
            GenericMaterialisationPurpose::Executable => finalizer
                .finalize(
                    emitted,
                    &[],
                    MaterialisationContextRetention::ForDeferredRequests,
                    string_table,
                )
                .map(|build_result| {
                    MaterialisedGenericBody::Executable(MaterialisedGenericAst {
                        build_result,
                        instance_path,
                        source_owner,
                    })
                }),
            GenericMaterialisationPurpose::FailureValidation => finalizer
                .finalize_for_failure_validation(emitted, string_table)
                .map(
                    |(validation, requester)| MaterialisedGenericBody::FailureValidation {
                        validation,
                        requester: requester.map(Box::new),
                        source_owner,
                        instance_path,
                    },
                ),
        }
        .map_err(|mut failure| {
            if let (Some(owner), PreparedFailure::Diagnosed(batch)) = (&body_owner, &mut failure) {
                batch.attach_frozen_identity_handle_if_missing(owner.clone());
            }
            failure
        })?
    };
    let materialisation_context = match &mut body {
        MaterialisedGenericBody::Executable(ast) => {
            ast.build_result.materialisation_context.as_mut()
        }
        MaterialisedGenericBody::FailureValidation { requester, .. } => {
            requester.as_deref_mut().map(|capture| &mut capture.builder)
        }
    };
    // The declaring source owns authored field provenance. Imported or synthetic requester
    // blueprints omit those spans, so donor-first merging keeps source ranges stable.
    if let Some(context) = materialisation_context {
        context
            .inherit_stable_context(declaring_context)
            .map_err(PreparedFailure::from)?;
        context
            .inherit_nominal_blueprints(primary_source)
            .map_err(PreparedFailure::from)?;
        context
            .inherit_nominal_blueprints(requester_context)
            .map_err(PreparedFailure::from)?;
        context.inherit_requester_declaring_contexts(requester_context);
    }

    Ok(body)
}

/// Complete newly reconstructed requester nominals and the types their bound surfaces reach.
fn restore_requester_nominal_bounds<N: MaterialisationNominalSource>(
    mut next_type: usize,
    requester_context: &ModuleMaterialisationPreparation,
    nominal_source: &N,
    environment: &mut AstModuleEnvironment,
    external_registry: &ExternalPackageRegistry,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<(), PreparedFailure> {
    // Installing a bound can intern further nominal types from requirement signatures. Visit
    // those too, without scanning or installing the requester's unrelated trait definitions.
    while next_type < environment.type_environment.type_count() {
        let type_id = TypeId(next_type as u32);
        next_type += 1;
        let Some(TypeDefinition::Custom(definition)) = environment.type_environment.get(type_id)
        else {
            continue;
        };
        if definition.generic_parameters.is_none() {
            continue;
        }
        let Some(blueprint) = environment
            .type_environment
            .canonical_identity_for_type_id(type_id)
            .and_then(|identity| nominal_source.nominal_blueprint(identity))
        else {
            continue;
        };
        if !blueprint.has_parameter_bounds() {
            continue;
        }
        for bound in blueprint
            .generic_parameters
            .iter()
            .flat_map(|parameter| parameter.bounds.iter())
        {
            if environment
                .lookups
                .trait_environment
                .id_for_canonical_identity(bound)
                .is_some()
            {
                continue;
            }
            let requester_trait_id = requester_context
                .trait_environment
                .id_for_canonical_identity(bound)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        format!(
                            "Materialised nominal bound {bound:?} has no requester trait definition"
                        ),
                    )
                })?;
            install_generated_requester_bound_trait(
                bound,
                requester_trait_id,
                requester_context.into(),
                &mut GeneratedTraitDomain::from_environment(environment),
                external_registry,
                nominal_source,
                string_table,
                path_fork,
            )?;
        }
        blueprint.restore_parameter_bounds(
            type_id,
            &mut environment.type_environment,
            &environment.lookups.trait_environment,
        )?;
    }
    Ok(())
}

/// Compare optional limits in a scratch receiver surface. Only the positive pair facts
/// survive: no unrelated name lookup, generated request or callable sees these methods.
#[allow(
    clippy::too_many_arguments,
    reason = "replay needs the concrete slots, both semantic domains and their live materialisation services"
)]
fn install_generated_conversion_probes<N: MaterialisationNominalSource>(
    probes: &[StableConversionProbe],
    arguments: &[TypeId],
    requester_surface: Option<&ConversionProbeSurface>,
    nominal_source: &N,
    environment: &mut AstModuleEnvironment,
    services: &mut GeneratedValueMaterialisationServices<'_>,
    strings: &mut StringTable,
    paths: &mut PathInternerFork,
) -> Result<(), PreparedFailure> {
    if probes.is_empty() {
        return Ok(());
    }
    let mut receivers = ReceiverMethodCatalog::default();
    let mut roots = Vec::new();
    for probe in probes {
        let declaring_match = probe.resolution == ConversionProbeResolution::DeclaringMatch;
        if !declaring_match && requester_surface.is_none() {
            continue;
        }
        let trait_id = environment
            .lookups
            .trait_environment
            .id_for_canonical_identity(&probe.bound)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Retained conversion limit is missing from the declaring context",
                )
            })?;
        let lookups = &environment.lookups;
        let traits = &lookups.trait_environment;
        let definition = traits.get(trait_id).expect("resolved conversion probe");
        if !declaring_match
            && !definition
                .requirements
                .iter()
                .any(|requirement| requirement.method().is_some())
        {
            continue;
        }
        let target = intern_materialisation_type_blueprint(
            &probe.target,
            arguments,
            nominal_source,
            &mut environment.type_environment,
            services.external_registry,
            strings,
            paths,
        )
        .map_err(|error| {
            const_store_error_into_prepared_failure(
                error,
                strings,
                Some(&environment.type_environment),
            )
        })?;
        if declaring_match {
            receivers
                .conversion_probe_matches
                .insert((target, trait_id));
            continue;
        }
        let types = &environment.type_environment;
        if matches!(
            types.receiver_key_for_type_id(target),
            Some(ReceiverKey::Custom(_))
        ) && evidence_for_type(
            target,
            trait_id,
            types,
            &environment.lookups.trait_environment,
            &environment.lookups.trait_evidence_environment,
        )
        .is_none()
        {
            roots.push((target, trait_id));
        }
    }

    if let Some(requester_surface) = requester_surface.filter(|_| !roots.is_empty()) {
        project_requester_conversion_probes(
            &roots,
            requester_surface,
            &mut receivers,
            nominal_source,
            environment,
            services,
            strings,
            paths,
        )?;
    }
    if !receivers.conversion_probe_matches.is_empty() {
        let lookups = Rc::get_mut(&mut environment.lookups)
            .expect("AST environment lookups are uniquely owned before materialisation");
        Rc::make_mut(&mut lookups.receiver_methods)
            .conversion_probe_matches
            .extend(receivers.conversion_probe_matches);
    }
    Ok(())
}

#[allow(
    clippy::too_many_arguments,
    reason = "probe projection borrows the requester surface and generated signature services"
)]
fn project_requester_conversion_probes<N: MaterialisationNominalSource>(
    roots: &[(TypeId, TraitId)],
    requester_surface: &ConversionProbeSurface,
    receivers: &mut ReceiverMethodCatalog,
    nominal_source: &N,
    environment: &AstModuleEnvironment,
    services: &mut GeneratedValueMaterialisationServices<'_>,
    strings: &mut StringTable,
    paths: &mut PathInternerFork,
) -> Result<(), PreparedFailure> {
    // Keep added method-local types and private requester trait definitions out of
    // the authored body's domain. The probe targets above retain their real TypeIds.
    let mut probe_types = None;
    let mut probe_traits = Rc::clone(&environment.lookups.trait_environment);
    let mut visited = FxHashSet::default();
    let mut templates = FxHashMap::default();
    let mut pending = Vec::new();
    let mut root_scan = roots.iter().copied();
    while let Some((target, trait_id)) = pending.pop().or_else(|| root_scan.next()) {
        if !visited.insert((target, trait_id)) {
            continue;
        }
        let Some(receiver @ ReceiverKey::Custom(path)) = environment
            .type_environment
            .receiver_key_for_type_id(target)
        else {
            continue; // Builtin operations and common fields already have local owners.
        };
        let names = conversion_probe_method_names(trait_id, &probe_traits);
        for name in names {
            if receivers.value_carried(&receiver, name).is_none() {
                let candidate = environment
                    .lookups
                    .receiver_methods
                    .value_carried(&receiver, name);
                let entry = if let Some(candidate) = candidate {
                    candidate.clone()
                } else {
                    let types = &environment.type_environment;
                    let identity = types
                        .nominal_id_for_path(&path)
                        .and_then(|id| types.type_id_for_nominal_id(id))
                        .and_then(|id| types.canonical_identity_for_type_id(id));
                    let Some((surface, method)) = identity.and_then(|identity| {
                        std::iter::successors(Some(requester_surface), |surface| {
                            surface.parent.as_deref()
                        })
                        .find_map(|surface| {
                            Some((surface, surface.methods.get(identity)?.get(&name)?))
                        })
                    }) else {
                        continue;
                    };
                    let mut projected = GeneratedTraitDomain {
                        types: probe_types.get_or_insert_with(|| types.fork_for_generated()),
                        traits: &mut probe_traits,
                    };
                    project_conversion_probe_method(
                        &receiver,
                        method,
                        surface,
                        &mut templates,
                        nominal_source,
                        &mut projected,
                        services,
                        strings,
                        paths,
                    )?
                };
                receivers.insert_unique(name, entry);
            }

            let Some(method) = receivers.value_carried(&receiver, name) else {
                continue;
            };
            let Some(template) = templates.get(&method.function_path).or_else(|| {
                environment
                    .lookups
                    .generic_function_templates_by_path
                    .get(&method.function_path)
            }) else {
                continue;
            };
            let types = probe_types
                .as_ref()
                .unwrap_or(&environment.type_environment);
            if let Some(arguments) = applied_receiver_arguments(template, target, types) {
                for (parameter, argument) in arguments {
                    pending.extend(
                        parameter
                            .trait_bounds
                            .iter()
                            .map(|&bound| (argument, bound)),
                    );
                }
            }
        }
    }

    let Some(types) = probe_types.as_ref() else {
        return Ok(());
    };
    let lookups = &environment.lookups;
    let traits = &probe_traits;
    let lookup = BoundLookup::declarations(
        &lookups.trait_evidence_environment,
        receivers,
        paths,
        &lookups.generic_function_templates_by_path,
        None,
    )
    .with_probe_templates(&templates);
    let matches = roots
        .iter()
        .copied()
        .filter(|&(target, trait_id)| {
            let required = traits.get(trait_id).expect("resolved conversion probe");
            select_bound(
                target,
                trait_id,
                types,
                traits,
                lookup,
                strings,
                BoundDemand::Function {
                    name: None,
                    parameter: required.name,
                    span: None,
                },
            )
            .is_ok_and(|selection| selection.is_some())
        })
        .collect::<Vec<_>>();
    receivers.conversion_probe_matches.extend(matches);
    Ok(())
}

fn conversion_probe_method_names(trait_id: TraitId, traits: &TraitEnvironment) -> Vec<StringId> {
    let definition = traits.get(trait_id).expect("resolved conversion probe");
    let mut names = definition
        .requirements
        .iter()
        .filter(|requirement| requirement.method().is_some())
        .map(|requirement| requirement.name)
        .collect::<Vec<_>>();
    if let Some(CoreTraitKind::Castable {
        target,
        fallibility,
    }) = traits.core_trait_kind(trait_id)
    {
        let opposite = match fallibility {
            BuiltinCastFallibility::Infallible => BuiltinCastFallibility::Fallible,
            BuiltinCastFallibility::Fallible => BuiltinCastFallibility::Infallible,
        };
        if let Some(kind) = core_cast_trait_for_target_and_fallibility(target, opposite)
            && let Some(opposite_trait) = traits
                .core_trait_id_for_static_name(builtin_cast_trait_metadata(kind).trait_name)
                .and_then(|id| traits.get(id))
        {
            names.extend(
                opposite_trait
                    .requirements
                    .iter()
                    .map(|requirement| requirement.name),
            );
        }
    }
    names
}

#[allow(
    clippy::too_many_arguments,
    reason = "probe projection borrows the exact selected method's source and the generated signature services"
)]
fn project_conversion_probe_method<N: MaterialisationNominalSource>(
    receiver: &ReceiverKey,
    method: &ProbeCallable,
    surface: &ConversionProbeSurface,
    templates: &mut FxHashMap<PathId, GenericFunctionTemplate>,
    nominal_source: &N,
    generated: &mut GeneratedTraitDomain<'_>,
    services: &mut GeneratedValueMaterialisationServices<'_>,
    strings: &mut StringTable,
    paths: &mut PathInternerFork,
) -> Result<ReceiverMethodEntry, PreparedFailure> {
    let (function_path, signature) = match method {
        ProbeCallable::Concrete { path, signature } => {
            let materialised = signature
                .materialise_with_defaults(
                    path,
                    &mut StableFunctionMaterialisationContext {
                        generic_parameter_type_ids: &[],
                        nominal_source,
                        type_environment: generated.types,
                        const_values: &mut *services.const_values,
                        budget_span: services.budget_span,
                        budget_owner: services.budget_owner.clone(),
                        external_package_registry: services.external_registry,
                        module_resources: Rc::clone(&services.module_resources),
                        path_fork: paths,
                        string_table: strings,
                    },
                    SignatureDefaults::SignatureMatching,
                )
                .map_err(|error| {
                    const_store_error_into_prepared_failure(error, strings, Some(generated.types))
                })?;
            (*path, materialised.signature)
        }
        ProbeCallable::Generic(index) => {
            let contract = &surface.generic_callable_contracts[*index];
            let template = materialise_generated_requester_template(
                contract,
                surface.into(),
                generated,
                services,
                nominal_source,
                strings,
                paths,
                SignatureDefaults::SignatureMatching,
            )?;
            let signature = template.signature.clone();
            let path = template.function_path;
            templates.insert(path, template);
            (path, signature)
        }
    };
    Ok(ReceiverMethodEntry {
        function_path,
        receiver: receiver.clone(),
        source_file: paths.try_parent(function_path).unwrap_or(PathId::ROOT),
        declaration_span: None,
        receiver_mutable: signature
            .parameters
            .first()
            .is_some_and(|parameter| parameter.value_mode.is_mutable()),
        evaluation: CallableEvaluation::Runtime,
        imported_origin: None,
        value_carried: true,
        signature,
    })
}

/// Install the request's applied selections, including limits on selected receiver methods.
fn install_generated_request_evidence<PrimarySource>(
    identity: &GeneratedFunctionIdentity,
    requester_context: &ModuleMaterialisationPreparation,
    primary_source: &PrimarySource,
    environment: &mut AstModuleEnvironment,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    services: &mut super::stable_types::GeneratedValueMaterialisationServices<'_>,
) -> Result<(), PreparedFailure>
where
    PrimarySource: MaterialisationNominalSource,
{
    let external_registry = services.external_registry;
    // Declaring provenance stays authoritative; requester blueprints fill only the identities the
    // declaring source does not retain, exactly as the generated type-argument lane composes them.
    let nominal_source = (primary_source, requester_context);
    // The applied receiver is part of the evidence identity. It determines
    // both the selected row and every nested bound of its receiver template.
    let mut pending = identity.evidence().iter().cloned().collect::<VecDeque<_>>();
    // An unconstrained function can receive a bounded nominal argument. Replaying
    // a wrapper application checks the nested limits too, without importing the
    // requester's receiver catalogue or changing the function instance key.
    for argument in identity.type_arguments() {
        argument.visit(&mut |part| {
            let (nominal, arguments) = match part {
                CanonicalTypeIdentity::GenericInstance { base, arguments } => (
                    CanonicalTypeIdentity::SourceNominal(base.clone()),
                    arguments,
                ),
                CanonicalTypeIdentity::ModulePrivateGenericInstance { base, arguments } => (
                    CanonicalTypeIdentity::ModulePrivateNominal(base.clone()),
                    arguments,
                ),
                _ => return,
            };
            let Some(blueprint) = nominal_source.nominal_blueprint(&nominal) else {
                return;
            };
            for (parameter, argument) in blueprint.generic_parameters.iter().zip(arguments) {
                for bound in &parameter.bounds {
                    let pair = CanonicalEvidenceIdentity::new(argument.clone(), bound.clone());
                    if requester_context.selected_members.contains_key(&pair) {
                        pending.push_back(pair);
                    }
                }
            }
        });
    }
    let mut installed = FxHashSet::default();
    while let Some(evidence_identity) = pending.pop_front() {
        if !installed.insert(evidence_identity.clone()) {
            continue;
        }
        let generated_target_type_id = intern_generated_canonical_type(
            evidence_identity.target_type_identity(),
            &mut environment.type_environment,
            external_registry,
            &nominal_source,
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
        let requester_trait_id = requester_context
            .trait_environment
            .id_for_canonical_identity(evidence_identity.trait_identity())
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Generated evidence trait is absent from the requester context",
                )
            })?;
        let generated_trait_id = install_generated_requester_bound_trait(
            evidence_identity.trait_identity(),
            requester_trait_id,
            requester_context.into(),
            &mut GeneratedTraitDomain::from_environment(environment),
            external_registry,
            &nominal_source,
            string_table,
            path_fork,
        )?;
        let requester_evidence_id =
            if let Some(&id) = requester_context.selected_members.get(&evidence_identity) {
                Some(id)
            } else {
                // Builtin casts have no selected members. Use the same exact registered
                // (including Error) or on-demand scalar proof as the original bound.
                match evidence_for_type(
                    requester_type_id_for_canonical_identity(
                        evidence_identity.target_type_identity(),
                        requester_context,
                    )?,
                    requester_trait_id,
                    &requester_context.type_environment,
                    &requester_context.trait_environment,
                    &requester_context.trait_evidence_environment,
                ) {
                    Some(BoundEvidenceSelection::Registered(id)) => Some(id),
                    Some(BoundEvidenceSelection::BuiltinCastProof { .. }) => None,
                    _ => {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::GenericMaterialisation,
                            "Generated request selected evidence absent from the requester context",
                        )
                        .into());
                    }
                }
            };
        let requester_evidence = match requester_evidence_id {
            Some(evidence_id) => Some(
                requester_context
                    .trait_evidence_environment
                    .get(evidence_id)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::GenericMaterialisation,
                            "Generated requester evidence is missing",
                        )
                    })?,
            ),
            None => None,
        };

        let evidence_kind =
            requester_evidence.map_or(TraitEvidenceKind::Builtin, |evidence| evidence.kind);
        // Template installation mutates the lookup tables, not the immutable trait definitions.
        // Keep that definition owner borrowed independently throughout the requirement loop.
        let generated_trait_environment = Rc::clone(&environment.lookups.trait_environment);
        let generated_trait = generated_trait_environment
            .get(generated_trait_id)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Generated declaring trait is missing",
                )
            })?;
        let requester_trait = if evidence_kind == TraitEvidenceKind::Selected {
            Some(
                requester_context
                    .trait_environment
                    .get(requester_trait_id)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::GenericMaterialisation,
                            "Generated requester trait is missing",
                        )
                    })?,
            )
        } else {
            None
        };

        let (mut requirements, mut imported_contracts) =
            if evidence_kind == TraitEvidenceKind::Selected {
                let requirement_capacity = generated_trait.requirements.len();
                (
                    Vec::with_capacity(requirement_capacity),
                    Vec::with_capacity(requirement_capacity),
                )
            } else {
                (Vec::new(), Vec::new())
            };
        let executable_requirements = if evidence_kind == TraitEvidenceKind::Selected {
            generated_trait.requirements.as_slice()
        } else {
            // Compiler-owned builtin cast evidence proves the bound directly. It deliberately
            // has no source receiver-method mapping because `cast` lowers through builtin cast
            // semantics rather than an evidence method call.
            &[]
        };
        for generated_requirement in executable_requirements {
            let requester_trait = requester_trait.ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Generated requester trait is missing",
                )
            })?;
            let requester_evidence = requester_evidence.ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Generated requester evidence is missing",
                )
            })?;
            let requester_requirement = requester_trait
                .requirements
                .iter()
                .find(|requirement| {
                    requester_context.string_table.resolve(requirement.name)
                        == string_table.resolve(generated_requirement.name)
                })
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Generated evidence could not match a canonical trait requirement",
                    )
                })?;
            let requester_mapping = requester_evidence
                .requirements
                .iter()
                .find(|mapping| mapping.requirement_id == requester_requirement.id)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Generated evidence has no executable target for a trait requirement",
                    )
                })?;
            {
                let target = generated_target_type_id;
                let types = &environment.type_environment;
                let selected = requester_mapping.member;
                let retained = match selected {
                    SelectedMember::CommonField => {
                        matches_common_field(target, generated_requirement, types, path_fork)
                    }
                    SelectedMember::Collection(_) | SelectedMember::Map(_) => {
                        matches!(builtin_member(target, generated_requirement, types, string_table), Some(Ok(op)) if op == selected)
                    }
                    SelectedMember::Source(_) => generated_requirement.method().is_some(),
                };
                if !retained {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Generated receiver lost its selected trait member",
                    )
                    .into());
                }
                requirements.push(TraitRequirementEvidence {
                    requirement_id: generated_requirement.id,
                    member: requester_mapping.member,
                });
            }
            let Some(method_path) = requester_mapping.member.source_path() else {
                continue;
            };

            if let Some(template) = requester_context.generic_callable_for_path(&method_path) {
                // Canonical signatures reconstruct owned folded defaults in the generated domain;
                // requester declaration and expression graphs never cross this boundary.
                install_generated_requester_template(
                    method_path,
                    template,
                    requester_context.into(),
                    environment,
                    services,
                    &nominal_source,
                    string_table,
                    path_fork,
                )?;
                push_generated_template_bound_evidence(
                    &mut pending,
                    method_path,
                    template,
                    generated_target_type_id,
                    requester_context,
                    environment,
                )?;
                let target = match &template.declaration_identity {
                    GeneratedDeclarationIdentity::Public(origin) => {
                        SourceFunctionTarget::Imported {
                            origin: origin.clone(),
                            local_path: method_path,
                        }
                    }
                    GeneratedDeclarationIdentity::ModulePrivate(identity) => {
                        SourceFunctionTarget::ModulePrivate {
                            identity: identity.clone(),
                            local_path: method_path,
                        }
                    }
                };
                imported_contracts.push((
                    method_path,
                    generated_requester_template_contract(method_path, target, environment)?,
                ));
            } else if let Some(source_contract) = requester_context.callable_for_path(&method_path)
            {
                if matches!(
                    &source_contract.target,
                    super::stable_types::StableFunctionTarget::Generated(_)
                ) {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Generated evidence method retained an invalid executable target",
                    )
                    .into());
                }
                imported_contracts.push((
                    method_path,
                    source_contract.materialise_requester_contract(
                        method_path,
                        requester_context.ordered_call_descriptor(&source_contract.target),
                        environment,
                        services,
                        &nominal_source,
                        string_table,
                        path_fork,
                    )?,
                ));
            } else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Generated evidence method has no frozen executable target",
                )
                .into());
            }
        }

        let generated_evidence = TraitEvidenceDefinition {
            id: TraitEvidenceId(0),
            kind: evidence_kind,
            target_type_id: generated_target_type_id,
            trait_id: generated_trait_id,
            requirements,
        };
        let lookups = Rc::get_mut(&mut environment.lookups)
            .expect("AST environment lookups are uniquely owned before materialisation");
        Rc::make_mut(&mut lookups.trait_evidence_environment).insert(generated_evidence);
        for (path, contract) in imported_contracts {
            lookups
                .imported_functions_by_local_path
                .insert(path, contract);
        }
    }

    Ok(())
}

/// Builds an evidence contract from the template already translated into this sidecar's domain.
///
/// The retained requester signature is not a valid source of local slot handles. Reusing the
/// installed template also keeps generic slots tied to its generated parameter list.
fn generated_requester_template_contract(
    method_path: PathId,
    target: SourceFunctionTarget,
    environment: &AstModuleEnvironment,
) -> Result<AstImportedFunctionContract, InfrastructureFailure> {
    let template = environment
        .lookups
        .generic_function_templates_by_path
        .get(&method_path)
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Generated evidence template was not installed",
            )
        })?;
    Ok(AstImportedFunctionContract {
        target,
        summary: bootstrap_call_summary_from_signature(&template.signature),
        ordered_descriptor: None,
        function_type_id: None,
        return_contract: template.signature.return_contract.clone(),
    })
}

/// Restore requester inference contracts from canonical slots and owned folded defaults.
///
/// Retain the resolved receiver alongside the bodyless template. Public methods reuse the
/// nominal's parameter identities, but each callable owns its declaration-specific bound list.
#[allow(
    clippy::too_many_arguments,
    reason = "requester-template installation keeps method identity, stable callable contract and requester domain, mutable target environment and value services, nominal source and mutable string/path tables separate"
)]
fn install_generated_requester_template<N: MaterialisationNominalSource>(
    method_path: PathId,
    template: &super::stable_types::StableGenericCallableContract,
    requester_domain: RequesterTraitDomain<'_>,
    environment: &mut AstModuleEnvironment,
    services: &mut super::stable_types::GeneratedValueMaterialisationServices<'_>,
    nominal_source: &N,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<(), PreparedFailure> {
    if environment
        .lookups
        .generic_function_templates_by_path
        .contains_key(&method_path)
    {
        return Ok(());
    }
    let materialised = materialise_generated_requester_template(
        template,
        requester_domain,
        &mut GeneratedTraitDomain::from_environment(environment),
        services,
        nominal_source,
        string_table,
        path_fork,
        SignatureDefaults::Invocation,
    )?;
    let receiver = if template.receiver.is_some() {
        Some(super::artefact_emit::materialised_receiver_key(
            &materialised.signature,
            &environment.type_environment,
        )?)
    } else {
        None
    };
    let lookups = Rc::get_mut(&mut environment.lookups)
        .expect("AST environment lookups are uniquely owned before materialisation");
    Rc::make_mut(&mut lookups.resolved_function_signatures_by_path).insert(
        method_path,
        crate::compiler_frontend::ast::type_resolution::ResolvedFunctionSignature {
            receiver,
            signature: materialised.signature.clone(),
            evaluation: CallableEvaluation::Runtime,
        },
    );
    lookups
        .generic_function_templates_by_path
        .insert(method_path, materialised);
    Ok(())
}

#[allow(
    clippy::too_many_arguments,
    reason = "signature projection shares callable reconstruction between invocation and conversion matching"
)]
fn materialise_generated_requester_template<N: MaterialisationNominalSource>(
    template: &super::stable_types::StableGenericCallableContract,
    requester_domain: RequesterTraitDomain<'_>,
    generated: &mut GeneratedTraitDomain<'_>,
    services: &mut GeneratedValueMaterialisationServices<'_>,
    nominal_source: &N,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    defaults: SignatureDefaults,
) -> Result<GenericFunctionTemplate, PreparedFailure> {
    let method_path = template.function_path;
    let mut bounds_by_local = FxHashMap::default();
    for (slot, parameter) in template.generic_parameters.iter().enumerate() {
        let mut bounds = Vec::with_capacity(parameter.bounds.len());
        for identity in &parameter.bounds {
            let requester_trait_id = requester_domain
                .traits
                .id_for_canonical_identity(identity)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Generated requester template bound has no canonical requester trait",
                    )
                })?;
            bounds.push(install_generated_requester_bound_trait(
                identity,
                requester_trait_id,
                requester_domain,
                generated,
                services.external_registry,
                nominal_source,
                string_table,
                path_fork,
            )?);
        }
        bounds_by_local.insert(TypeParameterId(slot as u32), bounds);
    }
    let receiver_identity = template.generic_parameter_owner.as_ref()
        .and_then(crate::compiler_frontend::canonical_type_identity::GenericDeclarationOrigin::nominal_type_origin)
        .map(|origin| CanonicalTypeIdentity::SourceNominal(origin.clone()));
    // Public receiver templates share exported parameter identities, not bound contracts.
    // Private receiver methods retain their own substitution handles.
    let (generic_parameter_list_id, canonical_by_local) = if let Some(identity) = &receiver_identity
    {
        let receiver_type = intern_generated_canonical_type(
            identity,
            generated.types,
            services.external_registry,
            nominal_source,
            string_table,
            path_fork,
        )
        .map_err(|error| {
            const_store_error_into_prepared_failure(error, string_table, Some(generated.types))
        })?;
        let list_id = match generated.types.get(receiver_type) {
            Some(TypeDefinition::Custom(definition)) => definition.generic_parameters,
            _ => None,
        }
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Generated requester generic receiver has no nominal parameter list",
            )
        })?;
        let parameters = generated.types.generic_parameters(list_id).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Generated requester generic receiver parameter list is missing",
            )
        })?;
        if parameters.parameters.len() != template.generic_parameters.len() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Generated requester generic receiver parameter count disagrees with its owner",
            )
            .into());
        }
        let registered = generated
            .types
            .register_generic_parameter_contract(
                list_id,
                template
                    .generic_parameters
                    .iter()
                    .enumerate()
                    .map(|(slot, parameter)| {
                        (
                            TypeParameterId(slot as u32),
                            string_table.intern(&parameter.name),
                        )
                    }),
                &bounds_by_local,
            )
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Generated requester template contract disagrees with its parameter owner",
                )
            })?;
        (registered.list_id, registered.canonical_by_local)
    } else {
        let registered = generated.types.register_generic_parameter_list(
            template
                .generic_parameters
                .iter()
                .enumerate()
                .map(|(slot, parameter)| {
                    (
                        TypeParameterId(slot as u32),
                        string_table.intern(&parameter.name),
                    )
                }),
            &bounds_by_local,
        );
        (registered.list_id, registered.canonical_by_local)
    };
    let mut generic_parameter_type_ids = Vec::with_capacity(template.generic_parameters.len());
    for (slot, parameter) in template.generic_parameters.iter().enumerate() {
        let parameter_id = canonical_by_local
            .get(&TypeParameterId(slot as u32))
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Generated requester template registration omitted a parameter",
                )
            })?;
        let type_id = generated
            .types
            .type_id_for_generic_parameter(*parameter_id)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Generated requester template parameter has no type handle",
                )
            })?;
        if let Some(identity) = &parameter.exported_identity {
            generated.types.register_canonical_identity(
                CanonicalTypeIdentity::GenericParameter(identity.clone()),
                type_id,
            )?;
        }
        generic_parameter_type_ids.push(type_id);
    }
    let MaterialisedFunctionSignature { signature, .. } = template
        .signature
        .materialise_with_defaults(
            &method_path,
            &mut StableFunctionMaterialisationContext {
                generic_parameter_type_ids: &generic_parameter_type_ids,
                nominal_source,
                type_environment: generated.types,
                const_values: &mut *services.const_values,
                budget_span: services.budget_span,
                budget_owner: services.budget_owner.clone(),
                external_package_registry: services.external_registry,
                module_resources: Rc::clone(&services.module_resources),
                path_fork,
                string_table,
            },
            defaults,
        )
        .map_err(|error| {
            const_store_error_into_prepared_failure(error, string_table, Some(generated.types))
        })?;
    Ok(GenericFunctionTemplate {
        function_path: method_path,
        source_file: template.source_file,
        declaration_identity: Some(template.declaration_identity.clone()),
        generic_parameter_owner: template.generic_parameter_owner.clone(),
        generic_parameter_list_id,
        signature,
        // This template has no body, so nothing verifies it here. The provider's artefact
        // carries the mode and constraints its materialised body needs.
        fast_math: false,
        required_constraints: ConstraintObligations::default(),
        symbolic_guarantee_dependencies: Default::default(),
        body_tokens: None,
        declaration_span: template.declaration_span,
    })
}

/// Re-interns one requester-local signature slot in the generated sidecar's type domain.
///
/// WHAT: projects the requester `TypeId` to its stable identity, then interns that identity into
///       the generated environment.
/// WHY: the two modules own disjoint module-local `TypeId` spaces even though they share the
///      evidence method's signature, so the stable identity is the only safe bridge.
fn intern_generated_requester_type<N: MaterialisationNominalSource>(
    type_id: TypeId,
    requester_types: &TypeEnvironment,
    type_environment: &mut TypeEnvironment,
    external_registry: &ExternalPackageRegistry,
    nominal_source: &N,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<TypeId, PreparedFailure> {
    let canonical_identity = stable_type_identity(type_id, requester_types, external_registry)?;
    intern_generated_canonical_type(
        &canonical_identity,
        type_environment,
        external_registry,
        nominal_source,
        string_table,
        path_fork,
    )
    .map_err(|error| {
        const_store_error_into_prepared_failure(error, string_table, Some(type_environment))
    })
}

pub(crate) fn bootstrap_call_summary_from_signature(
    signature: &FunctionSignature,
) -> PublicCallSummary {
    let parameters = signature
        .parameters
        .iter()
        .map(|parameter| {
            let access = if parameter.value_mode.is_mutable() {
                PublicCallParameterAccess::Mutable
            } else {
                PublicCallParameterAccess::Shared
            };
            PublicCallParameterSummary {
                access,
                mutation: PublicCallMutationEffect::NoWrite,
            }
        })
        .collect();
    PublicCallSummary {
        parameters,
        return_alias: FunctionReturnAliasSummary::Pending,
        escapes_builtin_failure: false,
        uses_fast_semantics: false,
        may_trap: false,
        may_fail: false,
        may_suspend: false,
    }
}

/// Resolves an evidence target identity against the frozen requester environment.
///
/// WHAT: existing-type lookup only. The requester context is frozen shared semantic context, so
///       seeded builtins resolve through the environment's builtin key map and a `Dec` scale
///       resolves only when the requester already interned that scale.
/// WHY: the requester lookup proves what the requester already has for evidence reuse; new
///      consumer-local types are interned by the mutable generated-side materialisers instead.
fn requester_type_id_for_canonical_identity(
    identity: &CanonicalTypeIdentity,
    requester_context: &ModuleMaterialisationPreparation,
) -> Result<TypeId, InfrastructureFailure> {
    if let Some(type_id) = requester_context
        .type_environment
        .type_id_for_canonical_identity(identity)
    {
        return Ok(type_id);
    }

    match identity {
        CanonicalTypeIdentity::SourceNominal(_) => Err(InfrastructureFailure::internal(
            CompilerStage::GenericMaterialisation,
            "Generated source evidence target has no requester-local canonical type handle",
        )),
        _ => Err(InfrastructureFailure::internal(
            CompilerStage::GenericMaterialisation,
            "Generated evidence target has no requester-local canonical type handle",
        )),
    }
}

/// Solve each selected template's nested bounds only from its exact receiver.
fn push_generated_template_bound_evidence(
    pending: &mut VecDeque<CanonicalEvidenceIdentity>,
    method_path: PathId,
    requester_template: &super::stable_types::StableGenericCallableContract,
    receiver: TypeId,
    requester_context: &ModuleMaterialisationPreparation,
    environment: &AstModuleEnvironment,
) -> Result<(), InfrastructureFailure> {
    let Some(installed_template) = environment
        .lookups
        .generic_function_templates_by_path
        .get(&method_path)
    else {
        return Ok(());
    };
    let Some(receiver_parameter) = installed_template.signature.parameters.first() else {
        return Ok(());
    };

    let mut bindings = GenericTypeBindings::default();
    // A structural mismatch or a conflicting repeated parameter leaves the template unsolved. The
    // body's own nested request then reports the real diagnostic, so nothing is added here.
    if !environment
        .type_environment
        .try_collect_type_parameter_bindings_typeid(
            receiver_parameter.type_id,
            receiver,
            &mut bindings,
        )
        .unwrap_or(false)
    {
        return Ok(());
    }
    let Some(generated_parameters) = environment
        .type_environment
        .generic_parameters(installed_template.generic_parameter_list_id)
    else {
        return Ok(());
    };

    for (requester_parameter, generated_parameter) in requester_template
        .generic_parameters
        .iter()
        .zip(generated_parameters.parameters.iter())
    {
        // Only a parameter the receiver itself determines can be solved here; the body's own
        // inference resolves the rest from its authored arguments and reports any real failure.
        let Some(concrete_argument) = bindings.get(generated_parameter.id) else {
            continue;
        };
        for bound_identity in &requester_parameter.bounds {
            let target = super::nominal_blueprints::stable_type_identity(
                concrete_argument,
                &environment.type_environment,
                &requester_context.external_package_registry,
            )?;
            let identity = CanonicalEvidenceIdentity::new(target, bound_identity.clone());
            pending.push_back(identity);
        }
    }
    Ok(())
}

struct GeneratedTraitDomain<'a> {
    types: &'a mut TypeEnvironment,
    traits: &'a mut Rc<TraitEnvironment>,
}

impl<'a> GeneratedTraitDomain<'a> {
    fn from_environment(environment: &'a mut AstModuleEnvironment) -> Self {
        let lookups = Rc::get_mut(&mut environment.lookups)
            .expect("AST environment lookups are uniquely owned before materialisation");
        Self {
            types: &mut environment.type_environment,
            traits: &mut lookups.trait_environment,
        }
    }
}

#[derive(Clone, Copy)]
struct RequesterTraitDomain<'a> {
    types: &'a TypeEnvironment,
    traits: &'a TraitEnvironment,
    owner: &'a FrozenIdentityHandle,
}

impl<'a> From<&'a ModuleMaterialisationPreparation> for RequesterTraitDomain<'a> {
    fn from(requester: &'a ModuleMaterialisationPreparation) -> Self {
        Self {
            types: &requester.type_environment,
            traits: &requester.trait_environment,
            owner: &requester.frozen_identity_handle,
        }
    }
}

impl<'a> From<&'a ConversionProbeSurface> for RequesterTraitDomain<'a> {
    fn from(surface: &'a ConversionProbeSurface) -> Self {
        Self {
            types: &surface.types,
            traits: &surface.traits,
            owner: &surface.owner,
        }
    }
}

/// Resolve one requester template bound in the generated domain, reconstructing its definition
/// when the declaring context never projected that trait.
///
/// WHAT: returns the generated-domain `TraitId` for a canonical bound identity, installing a
///       definition copied from the requester's own resolved trait when this domain lacks it.
/// WHY: a selected source method's bound traits may be owned by a provider or by the requester
///      rather than by the module whose body is materialised. The generated sidecar still has to
///      resolve those bounds and match their evidence rows, so the bound is preserved through the
///      shared canonical identity instead of failing as an internal error; a trait path the
///      declaring context already bound elsewhere is a genuine conflict and stays one.
#[allow(
    clippy::too_many_arguments,
    reason = "bound trait reconstruction keeps the canonical identity, the requester's resolved trait, and the generated domain's collaborators as separate borrows"
)]
fn install_generated_requester_bound_trait<N: MaterialisationNominalSource>(
    identity: &CanonicalTraitIdentity,
    requester_trait_id: TraitId,
    requester_domain: RequesterTraitDomain<'_>,
    generated: &mut GeneratedTraitDomain<'_>,
    external_registry: &ExternalPackageRegistry,
    nominal_source: &N,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<TraitId, PreparedFailure> {
    if let Some(trait_id) = generated.traits.id_for_canonical_identity(identity) {
        return Ok(trait_id);
    }

    let source = requester_domain
        .traits
        .get(requester_trait_id)
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Generated requester template bound has no resolved trait",
            )
        })?;
    let this_type = generated
        .types
        .register_synthetic_generic_parameter(trait_this_name(string_table));
    let trait_id = generated.traits.next_trait_id();
    let mut next_requirement_id = generated.traits.next_requirement_id();
    let mut requirements = Vec::with_capacity(source.requirements.len());
    let mut bridge = RequesterTraitBridge {
        requester_this_type: source.this_type,
        generated_this_type: this_type,
        requester_types: requester_domain.types,
        type_environment: generated.types,
        external_registry,
        nominal_source,
        string_table,
        path_fork,
    };
    for requirement in &source.requirements {
        let kind = match &requirement.kind {
            TraitRequirementKind::Field(type_id) => {
                TraitRequirementKind::Field(bridge.concrete_type_id(*type_id)?)
            }
            TraitRequirementKind::Method(method) => {
                let receiver = match method.receiver {
                    TraitReceiverRequirement::Immutable { .. } => {
                        TraitReceiverRequirement::Immutable { this_type }
                    }
                    TraitReceiverRequirement::Mutable { .. } => {
                        TraitReceiverRequirement::Mutable { this_type }
                    }
                };
                let FunctionSignature {
                    parameters,
                    return_contract,
                } = bridge.signature(&method.parameters, &method.return_contract)?;
                TraitRequirementKind::Method(TraitMethodRequirement {
                    receiver,
                    parameters,
                    return_contract,
                    constraints: method.constraints,
                    constraint_sites: RequiredConstraints::default(),
                })
            }
        };
        requirements.push(ResolvedTraitRequirement {
            id: next_requirement_id,
            name: requirement.name,
            span: requirement.span,
            kind,
        });
        next_requirement_id.0 += 1;
    }

    let trait_environment = Rc::make_mut(generated.traits);
    for (original, generated) in source.requirements.iter().zip(&requirements) {
        if let Some(sites) = requester_domain
            .traits
            .capture_requirement_sites(original, requester_domain.owner)
        {
            trait_environment.install_requirement_sites(generated.id, sites);
        }
    }
    let definition = ResolvedTraitDefinition {
        id: trait_id,
        name: source.name,
        canonical_path: source.canonical_path,
        source_file: source.source_file,
        this_type,
        requirements,
        declaration_span: source.declaration_span,
        visibility: source.visibility.clone(),
    };
    if trait_environment.insert(definition).is_some() {
        return Err(InfrastructureFailure::internal(
            CompilerStage::GenericMaterialisation,
            "Generated template bound trait path is already registered in the declaring context",
        )
        .into());
    }
    trait_environment.register_canonical_identity(identity.clone(), trait_id)?;
    Ok(trait_id)
}

/// Re-interns a requester trait's requirements for a reconstructed bound.
///
/// WHAT: maps the requester's synthetic `This` handle to the generated domain's own synthetic
///       parameter and projects every other type through the shared requester type bridge.
/// WHY: `This` is a synthetic anonymous parameter with no canonical identity or blueprint, while
///      every other requirement slot must cross the module boundary exactly as template signature
///      slots do. A callback can name `This`, so its contract crosses part by part.
struct RequesterTraitBridge<'a, N> {
    requester_this_type: TypeId,
    generated_this_type: TypeId,
    requester_types: &'a TypeEnvironment,
    type_environment: &'a mut TypeEnvironment,
    external_registry: &'a ExternalPackageRegistry,
    nominal_source: &'a N,
    string_table: &'a mut StringTable,
    path_fork: &'a mut PathInternerFork,
}

impl<N: MaterialisationNominalSource> RequesterTraitBridge<'_, N> {
    fn signature(
        &mut self,
        parameters: &[FunctionParameter],
        return_contract: &FunctionReturnContract,
    ) -> Result<FunctionSignature, PreparedFailure> {
        let mut bridged = Vec::with_capacity(parameters.len());
        for parameter in parameters {
            let (type_id, callback) = match &parameter.callback {
                None => (self.type_id(parameter.type_id)?, None),
                Some(contract) => {
                    let signature = self.signature(
                        &contract.signature.parameters,
                        &contract.signature.return_contract,
                    )?;
                    (
                        intern_resolved_function_signature(&signature, self.type_environment),
                        Some(Arc::new(CallbackContract {
                            signature,
                            constraints: contract.constraints,
                            constraint_sites: RequiredConstraints::default(),
                        })),
                    )
                }
            };
            bridged.push(FunctionParameter {
                id: parameter.id,
                type_id,
                value_mode: parameter.value_mode,
                default: None,
                binding_span: parameter.binding_span,
                callback,
            });
        }
        let return_contract = match return_contract {
            FunctionReturnContract::Returns(returns) => {
                let success = returns
                    .success()
                    .iter()
                    .map(|type_id| self.type_id(*type_id))
                    .collect::<Result<Vec<_>, _>>()?;
                let error = returns
                    .error()
                    .map(|type_id| self.type_id(type_id))
                    .transpose()?;
                FunctionReturnContract::from_slots(success, error)
            }
            FunctionReturnContract::Never => FunctionReturnContract::Never,
        };
        Ok(FunctionSignature {
            parameters: bridged,
            return_contract,
        })
    }

    fn type_id(&mut self, type_id: TypeId) -> Result<TypeId, PreparedFailure> {
        if type_id == self.requester_this_type {
            return Ok(self.generated_this_type);
        }
        self.concrete_type_id(type_id)
    }

    fn concrete_type_id(&mut self, type_id: TypeId) -> Result<TypeId, PreparedFailure> {
        intern_generated_requester_type(
            type_id,
            self.requester_types,
            self.type_environment,
            self.external_registry,
            self.nominal_source,
            self.string_table,
            self.path_fork,
        )
    }
}

#[cfg(test)]
#[path = "../tests/sidecar_build_tests.rs"]
mod sidecar_build_tests;
