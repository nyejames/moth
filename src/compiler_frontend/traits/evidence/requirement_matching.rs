//! Trait requirement signature compatibility and method lookup.
//!
//! WHAT: Matches trait requirement signatures against actual same-file receiver methods,
//!       performing parameter and return count/mode/type validation, mutability checks,
//!       and direct `This` type substitution. Records the guarantees each selected method owes.
//! WHY: Assures that a type conformant to a trait actually implements all trait requirements
//!      correctly at the binary/type level.

use super::diagnostics::{invalid_conformance, requirement_and_method_labels, requirement_label};
use super::environment::TraitRequirementEvidence;
use super::target_resolution::ConformanceTarget;
use super::validation::ConformanceConstraints;
use crate::compiler_frontend::ast::statements::functions::CallbackMismatchKind;
use crate::compiler_frontend::ast::{ReceiverMethodCatalog, ReceiverMethodEntry};
use crate::compiler_frontend::compiler_messages::InvalidTraitConformanceReason;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringId;
use crate::compiler_frontend::traits::definitions::{
    ResolvedTraitDefinition, ResolvedTraitRequirement, TraitReceiverRequirement,
};

/// Result for the connected trait-requirement matching family.
///
/// Requirement lookup and signature validation keep diagnosed failures as drafts
/// through the evidence-validation boundary.
type RequirementValidationResult<T = ()> = Result<T, DiagnosticDraft>;

pub(super) struct ImplementationMethod<'a> {
    pub(super) entry: &'a ReceiverMethodEntry,
    pub(super) receiver_type_id: TypeId,
}

pub(super) struct RequirementValidationContext<'a> {
    pub(super) receiver_methods: &'a ReceiverMethodCatalog,
    pub(super) type_environment: &'a TypeEnvironment,
    pub(super) target_name: StringId,
    pub(super) trait_name: StringId,
    pub(super) conformance_span: Option<SourceSpan>,
    /// The trait's name in the conformance, where a guarantee it adds is reported.
    pub(super) trait_span: SourceSpan,
    pub(super) conformance_constraints: &'a mut ConformanceConstraints,
}

pub(super) fn validate_requirements(
    trait_definition: &ResolvedTraitDefinition,
    target: &ConformanceTarget,
    conformance_source_file: &PathId,
    context: &mut RequirementValidationContext<'_>,
) -> RequirementValidationResult<Vec<TraitRequirementEvidence>> {
    let mut requirement_methods = Vec::with_capacity(trait_definition.requirements.len());

    for requirement in &trait_definition.requirements {
        let method = find_same_file_method(
            context.receiver_methods,
            target,
            requirement.name,
            conformance_source_file,
            context.type_environment,
        )
        .ok_or_else(|| {
            invalid_conformance(
                context.target_name,
                Some(context.trait_name),
                InvalidTraitConformanceReason::MissingMethod {
                    requirement_name: requirement.name,
                },
                context.conformance_span,
                requirement_label(requirement),
            )
        })?;

        validate_requirement_signature(requirement, trait_definition.this_type, &method, context)?;

        // Conformances run in source order, so the first to add a guarantee keeps its site.
        for constraint in requirement.constraints.iter() {
            context
                .conformance_constraints
                .entry(method.entry.function_path)
                .or_default()
                .require_from_conformance(
                    constraint,
                    context.trait_span,
                    requirement.constraint_sites.span(constraint),
                );
        }

        requirement_methods.push(TraitRequirementEvidence {
            requirement_id: requirement.id,
            method_path: method.entry.function_path,
        });
    }

    Ok(requirement_methods)
}

fn find_same_file_method<'a>(
    receiver_methods: &'a ReceiverMethodCatalog,
    target: &ConformanceTarget,
    method_name: StringId,
    conformance_source_file: &PathId,
    type_environment: &TypeEnvironment,
) -> Option<ImplementationMethod<'a>> {
    let entries = receiver_methods
        .by_receiver_and_name
        .get(&(target.receiver_key.clone(), method_name))?;

    for entry in entries {
        if entry.source_file != *conformance_source_file || !entry.evaluation.has_runtime_body() {
            continue;
        }

        let Some(receiver_parameter) = entry.signature.parameters.first() else {
            continue;
        };
        let receiver_type_id = receiver_parameter.type_id;
        if receiver_type_matches_target(receiver_type_id, target, type_environment) {
            return Some(ImplementationMethod {
                entry,
                receiver_type_id,
            });
        }
    }

    None
}

fn receiver_type_matches_target(
    receiver_type_id: TypeId,
    target: &ConformanceTarget,
    type_environment: &TypeEnvironment,
) -> bool {
    if receiver_type_id == target.type_id {
        return true;
    }

    if !target.is_generic_constructor {
        return false;
    }

    let Some(TypeDefinition::GenericInstance(instance)) = type_environment.get(receiver_type_id)
    else {
        return false;
    };
    type_environment
        .nominal_path_by_id(instance.base)
        .is_some_and(|base_path| target.path.as_ref().is_some_and(|path| base_path == path))
}

fn validate_requirement_signature(
    requirement: &ResolvedTraitRequirement,
    trait_this_type: TypeId,
    method: &ImplementationMethod<'_>,
    context: &mut RequirementValidationContext<'_>,
) -> RequirementValidationResult {
    let required_receiver_mutable = match requirement.receiver {
        TraitReceiverRequirement::Immutable { .. } => false,
        TraitReceiverRequirement::Mutable { .. } => true,
    };

    if required_receiver_mutable != method.entry.receiver_mutable {
        return Err(invalid_conformance(
            context.target_name,
            Some(context.trait_name),
            InvalidTraitConformanceReason::ReceiverMutabilityMismatch {
                requirement_name: requirement.name,
            },
            context.conformance_span,
            requirement_and_method_labels(requirement, method.entry),
        ));
    }

    validate_parameters(requirement, trait_this_type, method, context)?;

    validate_returns(requirement, trait_this_type, method, context)
}

fn validate_parameters(
    requirement: &ResolvedTraitRequirement,
    trait_this_type: TypeId,
    method: &ImplementationMethod<'_>,
    context: &mut RequirementValidationContext<'_>,
) -> RequirementValidationResult {
    let method_parameters = method
        .entry
        .signature
        .parameters
        .iter()
        .skip(1)
        .collect::<Vec<_>>();
    if requirement.parameters.len() != method_parameters.len() {
        return Err(invalid_conformance(
            context.target_name,
            Some(context.trait_name),
            InvalidTraitConformanceReason::ParameterCountMismatch {
                requirement_name: requirement.name,
                expected: requirement.parameters.len(),
                found: method_parameters.len(),
            },
            context.conformance_span,
            requirement_and_method_labels(requirement, method.entry),
        ));
    }

    for (index, (required, actual)) in requirement
        .parameters
        .iter()
        .zip(method_parameters.iter())
        .enumerate()
    {
        if required.value_mode != actual.value_mode {
            return Err(invalid_conformance(
                context.target_name,
                Some(context.trait_name),
                InvalidTraitConformanceReason::ParameterModeMismatch {
                    requirement_name: requirement.name,
                    parameter_index: index + 1,
                },
                context.conformance_span,
                requirement_and_method_labels(requirement, method.entry),
            ));
        }

        if !type_satisfies_requirement(
            required.type_id,
            trait_this_type,
            method.receiver_type_id,
            actual.type_id,
            context.type_environment,
        ) {
            let expected_type =
                replace_trait_this(required.type_id, trait_this_type, method.receiver_type_id);
            return Err(invalid_conformance(
                context.target_name,
                Some(context.trait_name),
                InvalidTraitConformanceReason::ParameterTypeMismatch {
                    requirement_name: requirement.name,
                    parameter_index: index + 1,
                    expected_type,
                    found_type: actual.type_id,
                },
                context.conformance_span,
                requirement_and_method_labels(requirement, method.entry),
            ));
        }

        // A caller builds its callback against the requirement, so the method must accept it.
        if let (Some(promised), Some(needed)) = (&required.callback, &actual.callback)
            && let Some(mismatch) = promised.mismatch_with(needed)
        {
            let requirement_name = requirement.name;
            let parameter_index = index + 1;
            let reason = match mismatch.kind {
                CallbackMismatchKind::Access => {
                    InvalidTraitConformanceReason::CallbackAccessMismatch {
                        requirement_name,
                        parameter_index,
                    }
                }
                CallbackMismatchKind::Guarantee(_) => {
                    InvalidTraitConformanceReason::CallbackGuaranteeMismatch {
                        requirement_name,
                        parameter_index,
                    }
                }
            };
            return Err(invalid_conformance(
                context.target_name,
                Some(context.trait_name),
                reason,
                context.conformance_span,
                requirement_and_method_labels(requirement, method.entry),
            ));
        }
    }

    Ok(())
}

fn validate_returns(
    requirement: &ResolvedTraitRequirement,
    trait_this_type: TypeId,
    method: &ImplementationMethod<'_>,
    context: &mut RequirementValidationContext<'_>,
) -> RequirementValidationResult {
    let requirement_contract = &requirement.return_contract;
    let method_contract = &method.entry.signature.return_contract;
    let (requirement_returns, method_returns) =
        match (requirement_contract.ordinary(), method_contract.ordinary()) {
            (Some(requirement_returns), Some(method_returns)) => {
                (requirement_returns, method_returns)
            }
            (None, None) => return Ok(()),
            _ => {
                return Err(invalid_conformance(
                    context.target_name,
                    Some(context.trait_name),
                    InvalidTraitConformanceReason::ReturnContractMismatch {
                        requirement_name: requirement.name,
                    },
                    context.conformance_span,
                    requirement_and_method_labels(requirement, method.entry),
                ));
            }
        };
    let requirement_success = requirement_returns.success();
    let method_success = method_returns.success();
    let requirement_slot_count =
        requirement_success.len() + usize::from(requirement_returns.is_fallible());
    let method_slot_count = method_success.len() + usize::from(method_returns.is_fallible());
    if requirement_slot_count != method_slot_count {
        return Err(invalid_conformance(
            context.target_name,
            Some(context.trait_name),
            InvalidTraitConformanceReason::ReturnCountMismatch {
                requirement_name: requirement.name,
                expected: requirement_slot_count,
                found: method_slot_count,
            },
            context.conformance_span,
            requirement_and_method_labels(requirement, method.entry),
        ));
    }

    for (index, (required, actual)) in requirement_success.iter().zip(method_success).enumerate() {
        let expected_type = replace_trait_this(*required, trait_this_type, method.receiver_type_id);
        if expected_type != *actual {
            return Err(invalid_conformance(
                context.target_name,
                Some(context.trait_name),
                InvalidTraitConformanceReason::ReturnTypeMismatch {
                    requirement_name: requirement.name,
                    return_index: index + 1,
                    expected_type,
                    found_type: *actual,
                },
                context.conformance_span,
                requirement_and_method_labels(requirement, method.entry),
            ));
        }
    }

    // Counts are equal, so differing fallibility means one side has an extra success slot; report
    // the channel at the first position past the shorter success prefix.
    if requirement_returns.is_fallible() != method_returns.is_fallible() {
        return Err(invalid_conformance(
            context.target_name,
            Some(context.trait_name),
            InvalidTraitConformanceReason::ReturnChannelMismatch {
                requirement_name: requirement.name,
                return_index: requirement_success.len().min(method_success.len()) + 1,
            },
            context.conformance_span,
            requirement_and_method_labels(requirement, method.entry),
        ));
    }

    if let (Some(required), Some(actual)) = (requirement_returns.error(), method_returns.error()) {
        let expected_type = replace_trait_this(required, trait_this_type, method.receiver_type_id);
        if expected_type != actual {
            return Err(invalid_conformance(
                context.target_name,
                Some(context.trait_name),
                InvalidTraitConformanceReason::ReturnTypeMismatch {
                    requirement_name: requirement.name,
                    return_index: requirement_success.len() + 1,
                    expected_type,
                    found_type: actual,
                },
                context.conformance_span,
                requirement_and_method_labels(requirement, method.entry),
            ));
        }
    }

    Ok(())
}

/// Compare types with `This` standing for the receiver, including inside a callback.
///
/// WHY: the environment is read-only here, so a callback's type can't be rebuilt with the receiver
///      in place of `This`. Callbacks are the only compound types a requirement can put it in.
fn type_satisfies_requirement(
    required: TypeId,
    trait_this_type: TypeId,
    receiver_type_id: TypeId,
    actual: TypeId,
    type_environment: &TypeEnvironment,
) -> bool {
    if replace_trait_this(required, trait_this_type, receiver_type_id) == actual {
        return true;
    }
    let (Some(TypeDefinition::Function(required)), Some(TypeDefinition::Function(actual))) =
        (type_environment.get(required), type_environment.get(actual))
    else {
        return false;
    };
    let satisfies = |required: TypeId, actual: TypeId| {
        type_satisfies_requirement(
            required,
            trait_this_type,
            receiver_type_id,
            actual,
            type_environment,
        )
    };
    let all_satisfy = |required: &[TypeId], actual: &[TypeId]| {
        required.len() == actual.len()
            && required
                .iter()
                .zip(actual)
                .all(|(required, actual)| satisfies(*required, *actual))
    };
    required.parameters.len() == actual.parameters.len()
        && required
            .parameters
            .iter()
            .zip(&actual.parameters)
            .all(|(required, actual)| satisfies(required.type_id, actual.type_id))
        && match (
            required.return_contract.ordinary(),
            actual.return_contract.ordinary(),
        ) {
            (Some(required), Some(actual)) => {
                all_satisfy(required.success(), actual.success())
                    && match (required.error(), actual.error()) {
                        (None, None) => true,
                        (Some(required), Some(actual)) => satisfies(required, actual),
                        _ => false,
                    }
            }
            (None, None) => true,
            _ => false,
        }
}

fn replace_trait_this(
    type_id: TypeId,
    trait_this_type: TypeId,
    receiver_type_id: TypeId,
) -> TypeId {
    if type_id == trait_this_type {
        receiver_type_id
    } else {
        type_id
    }
}
