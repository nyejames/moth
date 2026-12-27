//! Canonicalising one concrete generic request from requester AST facts.
//!
//! WHAT: projects a deferred generic instantiation into a stable `GeneratedFunctionIdentity`,
//!       installs the substituted callable contract into the requester's AST, and resolves the
//!       stable origins its type arguments and evidence depend on.
//! WHY:  request identity must be stable across modules and builds, so it is built from canonical
//!       type and evidence identities rather than donor-local handles. This is compiler semantics
//!       over compiler state; the build system only ever sees the finished identity.

use crate::compiler_frontend::ast::generic_bounds::BoundEvidenceSelection;
use crate::compiler_frontend::ast::generic_functions::{
    GenericFunctionInstantiationRequest, GenericFunctionTemplate, ModuleMaterialisationCapture,
    bootstrap_call_summary_from_signature, registered_type_projection,
    substitute_function_signature,
};
use crate::compiler_frontend::ast::type_resolution::intern_resolved_function_signature;
use crate::compiler_frontend::ast::{Ast, AstImportedFunctionContract, can_root_ordered_formal};
use crate::compiler_frontend::builtins::casts::evidence::builtin_cast_proves_core_trait;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalEvidenceIdentity, CanonicalTypeIdentity, CanonicalTypeProjectionContext,
    ExportedGenericParameterIdentity, GenericParameterOriginResolver, NominalOriginResolver,
    project_type_id_to_canonical_identity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{GenericParameterId, NominalTypeId};
use crate::compiler_frontend::execution_constraints::{
    AstGenericMethodSelection, SelectedMethod, SelectedMethodConstraint, SelectedMethodConsumer,
};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget;
use crate::compiler_frontend::semantic_identity::{GeneratedFunctionIdentity, OriginTypeId};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};

use super::transaction::{GeneratedFunctionTransaction, GeneratedRequestFacts, GeneratedRequestId};
use rustc_hash::FxHashMap;

struct GeneratedRequestNominalOrigins<'a> {
    type_environment: &'a TypeEnvironment,
}

impl NominalOriginResolver for GeneratedRequestNominalOrigins<'_> {
    fn resolve_nominal_origin(
        &self,
        nominal_id: NominalTypeId,
    ) -> Result<OriginTypeId, InfrastructureFailure> {
        let type_id = self
            .type_environment
            .type_id_for_nominal_id(nominal_id)
            .unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "Generated request references a nominal type without a local type identity"
                )
            });
        let canonical_identity = self
            .type_environment
            .canonical_identity_for_type_id(type_id)
            .unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "Generated request nominal type has no canonical identity"
                )
            });
        let CanonicalTypeIdentity::SourceNominal(origin) = canonical_identity else {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "Generated request nominal type has a non-source canonical identity"
            );
        };

        Ok(origin.clone())
    }
}

struct GeneratedRequestGenericParameters<'a> {
    type_environment: &'a TypeEnvironment,
    templates: &'a FxHashMap<PathId, GenericFunctionTemplate>,
    string_table: &'a StringTable,
}

impl GenericParameterOriginResolver for GeneratedRequestGenericParameters<'_> {
    fn resolve_generic_parameter_origin(
        &self,
        parameter_id: GenericParameterId,
    ) -> Result<ExportedGenericParameterIdentity, InfrastructureFailure> {
        let type_id = self
            .type_environment
            .type_id_for_generic_parameter(parameter_id)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ProjectBuildAssembly,
                    "Generated request references a generic parameter without a local type handle",
                )
            })?;
        if let Some(CanonicalTypeIdentity::GenericParameter(identity)) = self
            .type_environment
            .canonical_identity_for_type_id(type_id)
        {
            return Ok(identity.clone());
        }
        for template in self.templates.values() {
            let Some(parameter_list) = self
                .type_environment
                .generic_parameters(template.generic_parameter_list_id)
            else {
                continue;
            };
            let Some((position, parameter)) = parameter_list
                .parameters
                .iter()
                .enumerate()
                .find(|(_, parameter)| parameter.id == parameter_id)
            else {
                continue;
            };
            let owner = template.generic_parameter_owner.clone().ok_or_else(|| {
                InfrastructureFailure::internal(CompilerStage::ProjectBuildAssembly,
                    "Generated request references a private generic parameter across a generated boundary",
                )
            })?;
            return Ok(ExportedGenericParameterIdentity::new(
                owner,
                position as u32,
                self.string_table.resolve(parameter.name).to_owned(),
            ));
        }
        Err(InfrastructureFailure::internal(
            CompilerStage::ProjectBuildAssembly,
            format!(
                "Generated request references generic parameter {parameter_id:?} as TypeId({}) without a stable exported identity",
                type_id.0
            ),
        ))
    }
}

/// One generated request after canonicalisation, ready for the module transaction.
#[derive(Clone)]
pub(crate) struct CanonicalGeneratedRequest {
    pub(crate) identity: GeneratedFunctionIdentity,
    /// Requester-local call target path installed for this request's generated contract.
    ///
    /// Keep this beside the identity so proof-cycle accumulation can join a sidecar's generated
    /// root back to the path requester Never calls target.
    pub(crate) instance_path: PathId,
    pub(crate) function_name: Option<StringId>,
    pub(crate) call_span: Option<SourceSpan>,
}

pub(crate) fn install_generated_request_contracts<'a>(
    requests: impl IntoIterator<Item = &'a GenericFunctionInstantiationRequest>,
    materialisation_context: &ModuleMaterialisationCapture,
    templates: &FxHashMap<PathId, GenericFunctionTemplate>,
    external_registry: &ExternalPackageRegistry,
    path_fork: &PathInternerFork,
    module_ast: &mut Ast,
) -> Result<Vec<CanonicalGeneratedRequest>, InfrastructureFailure> {
    let requests = requests.into_iter();
    let mut identities = Vec::with_capacity(requests.size_hint().0);
    for request in requests {
        let (identity, template) = canonicalize_generated_request(
            request,
            materialisation_context,
            templates,
            external_registry,
        )?;

        // Active occurrences arrive before assertion-only validation occurrences. Shared
        // instances need one contract and one diagnostic request site, but path equality alone
        // cannot discharge a collision: concrete types and selected evidence must also agree.
        if let Some(contract) = module_ast
            .imported_functions_by_local_path
            .get(&request.instance_path)
        {
            if matches!(
                &contract.target,
                SourceFunctionTarget::Generated {
                    identity: installed_identity,
                    local_path,
                } if installed_identity == &identity && *local_path == request.instance_path
            ) {
                continue;
            }
            return Err(InfrastructureFailure::internal(
                CompilerStage::ProjectBuildAssembly,
                "Generated request path collides with another imported or generated callable",
            ));
        }

        let mapping = module_ast
            .type_environment
            .build_parameter_mapping(
                template.generic_parameter_list_id,
                request.key.type_arguments.as_ref(),
            )
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ProjectBuildAssembly,
                    "Deferred generic request does not match its projected parameter list",
                )
            })?;
        let signature = substitute_function_signature(
            &template.signature,
            &mapping,
            &mut module_ast.type_environment,
        );
        let return_contract = signature.return_contract.clone();
        identities.push(CanonicalGeneratedRequest {
            identity: identity.clone(),
            instance_path: request.instance_path,
            function_name: path_fork.component(request.key.function_path),
            call_span: request.call_span,
        });
        let summary = bootstrap_call_summary_from_signature(&signature);
        let function_type_id = (return_contract.ordinary().is_some()
            && signature.parameters.iter().any(|parameter| {
                parameter.value_mode.is_mutable()
                    && can_root_ordered_formal(&module_ast.type_environment, parameter.type_id)
            }))
        .then(|| intern_resolved_function_signature(&signature, &mut module_ast.type_environment));
        let contract = AstImportedFunctionContract {
            target: SourceFunctionTarget::Generated {
                identity,
                local_path: request.instance_path,
            },
            summary,
            ordered_descriptor: None,
            function_type_id,
            return_contract,
        };

        module_ast
            .imported_functions_by_local_path
            .insert(request.instance_path, contract);
    }

    Ok(identities)
}

/// A selected guarantee names the same full instance as an ordinary receiver call.
/// The receiver determines every method parameter. Its bounds were solved when
/// selecting the method; carry those pairs in declared order, just as at a call.
pub(crate) fn canonicalize_selected_method_constraints(
    checks: Vec<SelectedMethodConstraint<AstGenericMethodSelection, PathId>>,
    capture: Option<&ModuleMaterialisationCapture>,
    ast: &Ast,
    external_registry: &ExternalPackageRegistry,
) -> Result<Vec<SelectedMethodConstraint>, InfrastructureFailure> {
    checks
        .into_iter()
        .map(|check| {
            let method = match check.method {
                SelectedMethod::Source(target) => SelectedMethod::Source(target),
                SelectedMethod::FallibleBuiltin(name) => SelectedMethod::FallibleBuiltin(name),
                SelectedMethod::Generic(selection) => {
                    let missing = || {
                        InfrastructureFailure::internal(
                            CompilerStage::GenericMaterialisation,
                            "A selected method lost its receiver, declaration or bound identity",
                        )
                    };
                    let capture = capture.ok_or_else(missing)?;
                    let template = capture
                        .generic_function_templates()
                        .get(&selection.path)
                        .ok_or_else(missing)?;
                    let declaration = template.declaration_identity.clone().ok_or_else(missing)?;
                    let types = &capture.type_environment;
                    let Some(TypeDefinition::GenericInstance(receiver)) =
                        types.get(selection.receiver)
                    else {
                        return Err(missing());
                    };
                    let parameters = types
                        .generic_parameters(template.generic_parameter_list_id)
                        .ok_or_else(missing)?;
                    if parameters.parameters.len() != receiver.arguments.len() {
                        return Err(missing());
                    }
                    let projection = registered_type_projection(types, external_registry);
                    let mut arguments = Vec::with_capacity(receiver.arguments.len());
                    let mut evidence = Vec::new();
                    for (parameter, &argument) in
                        parameters.parameters.iter().zip(&receiver.arguments)
                    {
                        let applied =
                            project_type_id_to_canonical_identity(argument, types, &projection)?;
                        for &bound in &parameter.trait_bounds {
                            let identity = capture
                                .trait_environment
                                .canonical_identity_for_id(bound)
                                .ok_or_else(missing)?;
                            evidence.push(CanonicalEvidenceIdentity::new(
                                applied.clone(),
                                identity.clone(),
                            ));
                        }
                        arguments.push(applied);
                    }
                    SelectedMethod::Generic(GeneratedFunctionIdentity::new(
                        declaration,
                        arguments.into_boxed_slice(),
                        evidence.into_boxed_slice(),
                    ))
                }
            };
            let consumer = match check.consumer {
                Some(SelectedMethodConsumer::Generated(path)) => {
                    let Some(AstImportedFunctionContract {
                        target: SourceFunctionTarget::Generated { identity, .. },
                        ..
                    }) = ast.imported_functions_by_local_path.get(&path)
                    else {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::GenericMaterialisation,
                            "Selected method demand lost its generated consumer",
                        ));
                    };
                    Some(SelectedMethodConsumer::Generated(identity.clone()))
                }
                Some(SelectedMethodConsumer::CatchHandler(scope)) => {
                    Some(SelectedMethodConsumer::CatchHandler(scope))
                }
                None => None,
            };
            Ok(SelectedMethodConstraint {
                method,
                consumer,
                constraint: check.constraint,
                site: check.site,
                trait_source_owner: check.trait_source_owner,
                imported_method_site: check.imported_method_site,
            })
        })
        .collect()
}

pub(in crate::compiler_frontend::module_compilation) fn register_generated_requests(
    transaction: &mut GeneratedFunctionTransaction<'_>,
    requests: &[CanonicalGeneratedRequest],

    strings: &StringTable,
) -> Vec<GeneratedRequestId> {
    let calls = requests.iter().map(|request| GeneratedRequestFacts {
        identity: request.identity.clone(),
        display_name: request
            .function_name
            .map(|name| strings.resolve(name).to_owned())
            .unwrap_or_else(|| "<generated>".to_owned()),
        call_span: request.call_span,
    });
    transaction.register_requests(calls)
}

/// Resolve the stable request identity without installing a callable contract.
pub(super) fn canonicalize_generated_request<'a>(
    request: &GenericFunctionInstantiationRequest,
    materialisation_context: &ModuleMaterialisationCapture,
    templates: &'a FxHashMap<PathId, GenericFunctionTemplate>,
    external_registry: &ExternalPackageRegistry,
) -> Result<(GeneratedFunctionIdentity, &'a GenericFunctionTemplate), InfrastructureFailure> {
    let template = templates.get(&request.key.function_path).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::ProjectBuildAssembly,
            "Deferred generic request has no requester-local generic contract",
        )
    })?;
    let declaration_identity = template.declaration_identity.clone().ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::ProjectBuildAssembly,
            "Deferred generic request template has no stable declaration identity",
        )
    })?;
    if let Some(request_identity) = request.declaration_identity.as_ref()
        && request_identity != &declaration_identity
    {
        return Err(InfrastructureFailure::internal(
            CompilerStage::ProjectBuildAssembly,
            "Deferred generic request declaration identity disagrees with its template",
        ));
    }

    let canonical_type_arguments = {
        let nominal_origins = GeneratedRequestNominalOrigins {
            type_environment: &materialisation_context.type_environment,
        };
        let generic_parameter_origins = GeneratedRequestGenericParameters {
            type_environment: &materialisation_context.type_environment,
            templates,
            string_table: &materialisation_context.string_table,
        };
        let projection_context = CanonicalTypeProjectionContext::new(
            &nominal_origins,
            &generic_parameter_origins,
            external_registry,
        );
        let mut canonical_type_arguments = Vec::with_capacity(request.key.type_arguments.len());
        for type_id in request.key.type_arguments.iter().copied() {
            canonical_type_arguments.push(project_type_id_to_canonical_identity(
                type_id,
                &materialisation_context.type_environment,
                &projection_context,
            )?);
        }
        canonical_type_arguments
    };
    let identity = GeneratedFunctionIdentity::new(
        declaration_identity,
        canonical_type_arguments.into_boxed_slice(),
        canonicalize_generated_request_evidence(
            request,
            materialisation_context,
            external_registry,
        )?,
    );

    Ok((identity, template))
}

fn canonicalize_generated_request_evidence(
    request: &GenericFunctionInstantiationRequest,
    materialisation_context: &ModuleMaterialisationCapture,
    external_registry: &ExternalPackageRegistry,
) -> Result<Box<[CanonicalEvidenceIdentity]>, InfrastructureFailure> {
    if request.evidence.is_empty() {
        return Ok(Box::new([]));
    }

    let nominal_origins = GeneratedRequestNominalOrigins {
        type_environment: &materialisation_context.type_environment,
    };
    let generic_parameter_origins = GeneratedRequestGenericParameters {
        type_environment: &materialisation_context.type_environment,
        templates: materialisation_context.generic_function_templates(),
        string_table: &materialisation_context.string_table,
    };
    let projection_context = CanonicalTypeProjectionContext::new(
        &nominal_origins,
        &generic_parameter_origins,
        external_registry,
    );
    let mut canonical_evidence = Vec::with_capacity(request.evidence.len());
    for selection in request.evidence.iter().copied() {
        let (target_type_id, trait_id) = match selection {
            BoundEvidenceSelection::Matched {
                target_type_id,
                trait_id,
            } => {
                if materialisation_context
                    .trait_evidence_environment
                    .lookup(target_type_id, trait_id)
                    .is_none()
                {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Generated request lost its selected structural members",
                    ));
                }
                (target_type_id, trait_id)
            }
            BoundEvidenceSelection::Registered(evidence_id) => {
                let evidence = materialisation_context
                    .trait_evidence_environment
                    .get(evidence_id)
                    .unwrap_or_else(|| {
                        crate::compiler_bug!(
                            CompilerStage::ProjectBuildAssembly,
                            "Generated request retained a missing requester-local evidence selection"
                        )
                    });
                (evidence.target_type_id, evidence.trait_id)
            }
            BoundEvidenceSelection::BuiltinCastProof {
                source_type_id,
                trait_id,
            } => {
                if !builtin_cast_proves_core_trait(
                    source_type_id,
                    trait_id,
                    &materialisation_context.type_environment,
                    &materialisation_context.trait_environment,
                ) {
                    crate::compiler_bug!(
                        CompilerStage::ProjectBuildAssembly,
                        "Generated request retained an invalid on-demand builtin cast proof"
                    );
                }
                (source_type_id, trait_id)
            }
        };
        let target_type_identity = project_type_id_to_canonical_identity(
            target_type_id,
            &materialisation_context.type_environment,
            &projection_context,
        )?;
        let trait_identity = materialisation_context
            .trait_environment
            .canonical_identity_for_id(trait_id)
            .cloned()
            .unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "Generated request evidence has no stable canonical trait identity"
                )
            });
        canonical_evidence.push(CanonicalEvidenceIdentity::new(
            target_type_identity,
            trait_identity,
        ));
    }

    Ok(canonical_evidence.into_boxed_slice())
}
