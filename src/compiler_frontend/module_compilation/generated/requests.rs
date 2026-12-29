//! Canonicalising one concrete generic request from requester AST facts.
//!
//! WHAT: projects a deferred generic instantiation into a stable `GeneratedFunctionIdentity`,
//!       installs the substituted callable contract into the requester's AST, and resolves the
//!       stable origins its type arguments and evidence depend on.
//! WHY:  request identity must be stable across modules and builds, so it is built from canonical
//!       type and evidence identities rather than donor-local handles. This is compiler semantics
//!       over compiler state; the build system only ever sees the finished identity.

use crate::compiler_frontend::CompilerFrontend;
use crate::compiler_frontend::ast::generic_bounds::BoundEvidenceSelection;
use crate::compiler_frontend::ast::generic_functions::{
    GenericFunctionInstantiationRequest, GenericFunctionTemplate, ModuleMaterialisationCapture,
    ModuleMaterialisationPreparation, bootstrap_call_summary_from_signature,
    registered_type_projection, substitute_function_signature,
};
use crate::compiler_frontend::ast::type_resolution::intern_resolved_function_signature;
use crate::compiler_frontend::ast::{Ast, AstImportedFunctionContract, can_root_ordered_formal};
use crate::compiler_frontend::builtins::casts::evidence::builtin_cast_proves_core_trait;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalEvidenceIdentity, CanonicalTraitIdentity, CanonicalTypeIdentity,
    CanonicalTypeProjectionContext, CanonicalTypeProjectionSizes, ExportedGenericParameterIdentity,
    GenericParameterOriginResolver, NominalOriginResolver,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::compiler_messages::{
    CapacityResource, CompilerStage, DiagnosticBag, PreparedFailure,
};
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{GenericParameterId, NominalTypeId, TypeId};
use crate::compiler_frontend::execution_constraints::{
    AstGenericMethodSelection, SelectedMethod, SelectedMethodConstraint, SelectedMethodConsumer,
};
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget;
use crate::compiler_frontend::semantic_identity::{
    GeneratedDeclarationIdentity, GeneratedFunctionIdentity, OriginTypeId,
};
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::traits::environment::TraitEnvironment;
use crate::compiler_frontend::traits::evidence::TraitEvidenceEnvironment;

use super::failure_validation::capture_failure;
use super::transaction::{
    GeneratedFunctionTransaction, GeneratedRequestFacts, GeneratedRequestVisit,
    GeneratedSpecializationWork,
};
use rustc_hash::FxHashMap;

struct GeneratedRequestOrigins<'a> {
    capture: &'a ModuleMaterialisationCapture,
    templates: &'a FxHashMap<PathId, GenericFunctionTemplate>,
}

impl GeneratedRequestOrigins<'_> {
    fn projection_sizes<'a>(
        &'a self,
        external_registry: &'a ExternalPackageRegistry,
    ) -> CanonicalTypeProjectionSizes<'a> {
        CanonicalTypeProjectionSizes::new(
            &self.capture.type_environment,
            CanonicalTypeProjectionContext::new(self, self, external_registry),
        )
    }
}

impl NominalOriginResolver for GeneratedRequestOrigins<'_> {
    fn resolve_nominal_origin(
        &self,
        nominal_id: NominalTypeId,
    ) -> Result<OriginTypeId, InfrastructureFailure> {
        let types = &self.capture.type_environment;
        let type_id = types.type_id_for_nominal_id(nominal_id).unwrap_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::ProjectBuildAssembly,
                "Generated request references a nominal type without a local type identity"
            )
        });
        let canonical_identity = types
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

impl GenericParameterOriginResolver for GeneratedRequestOrigins<'_> {
    fn resolve_generic_parameter_origin(
        &self,
        parameter_id: GenericParameterId,
    ) -> Result<ExportedGenericParameterIdentity, InfrastructureFailure> {
        let types = &self.capture.type_environment;
        let type_id = types
            .type_id_for_generic_parameter(parameter_id)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ProjectBuildAssembly,
                    "Generated request references a generic parameter without a local type handle",
                )
            })?;
        if let Some(CanonicalTypeIdentity::GenericParameter(identity)) =
            types.canonical_identity_for_type_id(type_id)
        {
            return Ok(identity.clone());
        }
        for template in self.templates.values() {
            let Some(parameter_list) = types.generic_parameters(template.generic_parameter_list_id)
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
                self.capture.string_table.resolve(parameter.name).to_owned(),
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

#[derive(Debug)]
pub(crate) enum GeneratedRequestProjectionFailure {
    Infrastructure(InfrastructureFailure),
    Capacity(Option<SourceSpan>),
}

impl From<InfrastructureFailure> for GeneratedRequestProjectionFailure {
    fn from(error: InfrastructureFailure) -> Self {
        Self::Infrastructure(error)
    }
}

impl GeneratedRequestProjectionFailure {
    pub(in crate::compiler_frontend::module_compilation) fn prepare(
        self,
        owner: &FrozenIdentityHandle,
        compiler: &mut CompilerFrontend<'_>,
    ) -> PreparedFailure {
        match self {
            Self::Infrastructure(error) => error.into(),
            Self::Capacity(span) => capture_failure(
                token_lexical::compiler_capacity_exceeded(
                    CapacityResource::GeneratedSpecialization,
                    span,
                ),
                &mut DiagnosticBag::new(),
                None,
                Some(owner),
                compiler,
            ),
        }
    }
}

pub(crate) fn install_generated_request_contracts<'a>(
    requests: impl IntoIterator<Item = &'a GenericFunctionInstantiationRequest>,
    materialisation_context: &ModuleMaterialisationCapture,
    templates: &FxHashMap<PathId, GenericFunctionTemplate>,
    external_registry: &ExternalPackageRegistry,
    path_fork: &PathInternerFork,
    module_ast: &mut Ast,
    work: &mut GeneratedSpecializationWork,
) -> Result<Vec<CanonicalGeneratedRequest>, GeneratedRequestProjectionFailure> {
    let origins = GeneratedRequestOrigins {
        capture: materialisation_context,
        templates,
    };
    let mut sizes = origins.projection_sizes(external_registry);
    let requests = requests.into_iter();
    let mut identities = Vec::with_capacity(requests.size_hint().0);
    for request in requests {
        let (identity, template) = canonicalize_generated_request(
            request,
            materialisation_context,
            templates,
            &mut sizes,
            work,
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
            )
            .into());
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

pub(in crate::compiler_frontend::module_compilation) type PendingMethodConstraint =
    SelectedMethodConstraint<AstGenericMethodSelection>;

/// Only the consumer's target needs the AST contract table. The selected generic method
/// keeps its owner-local receiver and path until convergence determines it needs a proof.
pub(in crate::compiler_frontend::module_compilation) fn bind_selected_method_consumers(
    checks: Vec<SelectedMethodConstraint<AstGenericMethodSelection, PathId>>,
    ast: &Ast,
) -> Result<Vec<PendingMethodConstraint>, InfrastructureFailure> {
    checks
        .into_iter()
        .map(|check| {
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
                method: check.method,
                consumer,
                constraint: check.constraint,
                site: check.site,
                trait_source_owner: check.trait_source_owner,
                imported_method_site: check.imported_method_site,
            })
        })
        .collect()
}

/// A live guarantee names the same full instance as an ordinary receiver call.
/// The requester owns the receiver and the ordered, already resolved parameter limits.
pub(super) fn canonicalize_selected_method_constraints(
    checks: Vec<PendingMethodConstraint>,
    requester: Option<&ModuleMaterialisationPreparation>,
    work: &mut GeneratedSpecializationWork,
) -> Result<Vec<SelectedMethodConstraint>, GeneratedRequestProjectionFailure> {
    let mut sizes = None;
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
                    let requester = requester.ok_or_else(missing)?;
                    let (declaration, limits) = requester
                        .generic_declaration_and_limits(selection.path)
                        .ok_or_else(missing)?;
                    let Some(TypeDefinition::GenericInstance(receiver)) =
                        requester.type_environment.get(selection.receiver)
                    else {
                        return Err(missing().into());
                    };
                    if limits.len() != receiver.arguments.len() {
                        return Err(missing().into());
                    }
                    let evidence = limits
                        .zip(receiver.arguments.iter().copied())
                        .flat_map(|(traits, argument)| {
                            traits.iter().map(move |bound| (argument, bound))
                        })
                        .collect();
                    let sizes = sizes.get_or_insert_with(|| {
                        let types = &requester.type_environment;
                        CanonicalTypeProjectionSizes::new(
                            types,
                            registered_type_projection(types, &requester.external_package_registry),
                        )
                    });
                    SelectedMethod::Generic(project_generated_identity(
                        declaration.clone(),
                        &receiver.arguments,
                        evidence,
                        sizes,
                        work,
                        Some(check.site.span),
                    )?)
                }
            };
            Ok(SelectedMethodConstraint {
                method,
                consumer: check.consumer,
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
    source_owner: &FrozenIdentityHandle,
) -> Vec<GeneratedRequestVisit> {
    let calls = requests.iter().map(|request| GeneratedRequestFacts {
        identity: request.identity.clone(),
        display_name: request
            .function_name
            .map(|name| strings.resolve(name).to_owned())
            .unwrap_or_else(|| "<generated>".to_owned()),
        call_span: request.call_span.map(|span| (span, source_owner)),
    });
    transaction.register_requests_with(calls, |id, call_span| GeneratedRequestVisit {
        id,
        call_span,
    })
}

/// Resolve the stable request identity without installing a callable contract.
fn canonicalize_generated_request<'a>(
    request: &GenericFunctionInstantiationRequest,
    materialisation_context: &ModuleMaterialisationCapture,
    templates: &'a FxHashMap<PathId, GenericFunctionTemplate>,
    sizes: &mut CanonicalTypeProjectionSizes<'_>,
    work: &mut GeneratedSpecializationWork,
) -> Result<
    (GeneratedFunctionIdentity, &'a GenericFunctionTemplate),
    GeneratedRequestProjectionFailure,
> {
    let template = templates.get(&request.key.function_path).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::ProjectBuildAssembly,
            "Deferred generic request has no requester-local generic contract",
        )
    })?;
    let declaration_identity = template.declaration_identity.as_ref().ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::ProjectBuildAssembly,
            "Deferred generic request template has no stable declaration identity",
        )
    })?;
    let evidence = generated_request_evidence(
        request,
        &materialisation_context.type_environment,
        &materialisation_context.trait_environment,
        &materialisation_context.trait_evidence_environment,
    )?;
    let identity =
        project_generated_request_key(request, declaration_identity, evidence, sizes, work)?;
    Ok((identity, template))
}

fn project_generated_request_key(
    request: &GenericFunctionInstantiationRequest,
    declaration_identity: &GeneratedDeclarationIdentity,
    evidence: Vec<(TypeId, &CanonicalTraitIdentity)>,
    sizes: &mut CanonicalTypeProjectionSizes<'_>,
    work: &mut GeneratedSpecializationWork,
) -> Result<GeneratedFunctionIdentity, GeneratedRequestProjectionFailure> {
    if let Some(request_identity) = request.declaration_identity.as_ref()
        && request_identity != declaration_identity
    {
        return Err(InfrastructureFailure::internal(
            CompilerStage::ProjectBuildAssembly,
            "Deferred generic request declaration identity disagrees with its template",
        )
        .into());
    }

    project_generated_identity(
        declaration_identity.clone(),
        &request.key.type_arguments,
        evidence,
        sizes,
        work,
        request.call_span,
    )
}

/// Resolve every occurrence of a demanded failure path in its issuing preparation.
pub(super) fn canonicalize_failure_requests(
    rows: &[GenericFunctionInstantiationRequest],
    requester: &ModuleMaterialisationPreparation,
    work: &mut GeneratedSpecializationWork,
) -> Result<GeneratedFunctionIdentity, GeneratedRequestProjectionFailure> {
    let (first, remaining) = rows.split_first().ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::GenericMaterialisation,
            "Generated failure demand has no checked request occurrence",
        )
    })?;
    let types = &requester.type_environment;
    let projection = registered_type_projection(types, &requester.external_package_registry);
    let mut sizes = CanonicalTypeProjectionSizes::new(types, projection);
    let mut canonical_identity = |request: &GenericFunctionInstantiationRequest| {
        let (declaration, _) = requester
            .generic_declaration_and_limits(request.key.function_path)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "Generated failure demand has no requester-local callable contract",
                )
            })?;
        let evidence = generated_request_evidence(
            request,
            types,
            &requester.trait_environment,
            &requester.trait_evidence_environment,
        )?;
        project_generated_request_key(request, declaration, evidence, &mut sizes, work)
    };
    let identity = canonical_identity(first)?;
    for row in remaining {
        if row.key == first.key
            && row.declaration_identity == first.declaration_identity
            && row.evidence == first.evidence
        {
            continue;
        }
        if canonical_identity(row)? != identity {
            return Err(InfrastructureFailure::internal(
                CompilerStage::GenericMaterialisation,
                "Generated failure demand maps one local path to different concrete identities",
            )
            .into());
        }
    }
    Ok(identity)
}

fn project_generated_identity(
    declaration: GeneratedDeclarationIdentity,
    arguments: &[TypeId],
    evidence: Vec<(TypeId, &CanonicalTraitIdentity)>,
    sizes: &mut CanonicalTypeProjectionSizes<'_>,
    work: &mut GeneratedSpecializationWork,
    span: Option<SourceSpan>,
) -> Result<GeneratedFunctionIdentity, GeneratedRequestProjectionFailure> {
    let exhausted = || GeneratedRequestProjectionFailure::Capacity(span);
    let allowance = work.projection_allowance();
    // Reserve one unit for the body and at least one node for each slot before allocating
    // even the size vector. Structural DAG measurement never builds the expanded trees.
    if arguments.len().saturating_add(evidence.len()) >= allowance {
        return Err(exhausted());
    }
    let mut remaining = allowance - 1;
    let mut measure = |id| -> Result<usize, GeneratedRequestProjectionFailure> {
        let nodes = sizes.measure(id, remaining)?.ok_or_else(exhausted)?;
        remaining -= nodes;
        Ok(nodes)
    };
    let type_argument_sizes = arguments
        .iter()
        .copied()
        .map(&mut measure)
        .collect::<Result<_, _>>()?;
    for &(type_id, _) in &evidence {
        measure(type_id)?;
    }

    let type_arguments = arguments
        .iter()
        .map(|&type_id| sizes.project(type_id))
        .collect::<Result<_, _>>()?;
    let evidence = evidence
        .into_iter()
        .map(|(type_id, trait_identity)| {
            Ok::<_, InfrastructureFailure>(CanonicalEvidenceIdentity::new(
                sizes.project(type_id)?,
                trait_identity.clone(),
            ))
        })
        .collect::<Result<_, _>>()?;
    let identity = GeneratedFunctionIdentity::from_projection(
        declaration,
        type_arguments,
        evidence,
        type_argument_sizes,
    );
    work.retain(identity, allowance - remaining)
        .ok_or_else(exhausted)
}

fn generated_request_evidence<'a>(
    request: &GenericFunctionInstantiationRequest,
    types: &TypeEnvironment,
    traits: &'a TraitEnvironment,
    selected_members: &TraitEvidenceEnvironment,
) -> Result<Vec<(TypeId, &'a CanonicalTraitIdentity)>, InfrastructureFailure> {
    let mut canonical_evidence = Vec::with_capacity(request.evidence.len());
    for selection in request.evidence.iter().copied() {
        let (target_type_id, trait_id) = match selection {
            BoundEvidenceSelection::Matched {
                target_type_id,
                trait_id,
            } => {
                if selected_members.lookup(target_type_id, trait_id).is_none() {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "Generated request lost its selected structural members",
                    ));
                }
                (target_type_id, trait_id)
            }
            BoundEvidenceSelection::Registered(evidence_id) => {
                let evidence = selected_members.get(evidence_id).unwrap_or_else(|| {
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
                if !builtin_cast_proves_core_trait(source_type_id, trait_id, types, traits) {
                    crate::compiler_bug!(
                        CompilerStage::ProjectBuildAssembly,
                        "Generated request retained an invalid on-demand builtin cast proof"
                    );
                }
                (source_type_id, trait_id)
            }
        };
        let trait_identity = traits
            .canonical_identity_for_id(trait_id)
            .unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::ProjectBuildAssembly,
                    "Generated request evidence has no stable canonical trait identity"
                )
            });
        canonical_evidence.push((target_type_id, trait_identity));
    }

    Ok(canonical_evidence)
}
