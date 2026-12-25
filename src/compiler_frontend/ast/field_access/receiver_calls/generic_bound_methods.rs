//! Static generic-bound receiver method dispatch.
//!
//! WHAT: discovers generic parameter IDs that could carry trait bounds, looks up
//!       matching requirement candidates, resolves bound evidence, and reports
//!       ambiguity.
//! WHY: generic-bound dispatch is a separate semantic path from concrete source
//!      methods; isolating it keeps the bound-lookup complexity in one place.

use super::shared::{
    TraitSurfaceReceiverMethod, method_path_from_evidence, requirement_receiver_is_mutable,
    signature_from_trait_requirement,
};
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::ast_nodes::{AstNode, NodeKind};
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExpressionOperationView,
};
use crate::compiler_frontend::ast::generic_bounds::{BoundEvidenceSelection, evidence_for_type};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::InvalidReceiverCallReason;
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{GenericParameterId, TypeId};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::traits::definitions::{
    ResolvedTraitDefinition, ResolvedTraitRequirement,
};
use crate::compiler_frontend::traits::evidence::TraitEvidenceDefinition;
use crate::compiler_frontend::traits::ids::TraitId;
use rustc_hash::FxHashSet;

struct GenericBoundRequirementCandidate<'a> {
    trait_definition: &'a ResolvedTraitDefinition,
    requirement: &'a ResolvedTraitRequirement,
}

pub(super) fn generic_parameter_id_for_receiver_type(
    receiver_type_id: TypeId,
    type_environment: &TypeEnvironment,
) -> Option<GenericParameterId> {
    match type_environment.get(receiver_type_id) {
        Some(TypeDefinition::GenericParameter(parameter)) => Some(parameter.id),
        _ => None,
    }
}

fn generic_parameter_ids_for_concrete_receiver(
    receiver_type_id: TypeId,
    scope_context: &ScopeContext,
) -> Vec<GenericParameterId> {
    let Some(active_context) = scope_context.active_generic_type_context() else {
        return Vec::new();
    };
    let Some(substitutions) = active_context.substitutions.as_ref() else {
        return Vec::new();
    };

    substitutions
        .iter()
        .filter_map(|(parameter_id, concrete_type_id)| {
            (*concrete_type_id == receiver_type_id).then_some(*parameter_id)
        })
        .collect()
}

pub(super) fn generic_parameter_id_for_receiver_reference(
    receiver_node: &AstNode,
    expression_builder: &AstExpressionBuilder,
    scope_context: &ScopeContext,
) -> Result<Option<GenericParameterId>, ExpressionParseError> {
    let Some(active_context) = scope_context.active_generic_type_context() else {
        return Ok(None);
    };

    let NodeKind::ExpressionStatement(expression) = &receiver_node.kind else {
        return Ok(None);
    };

    let ExpressionOperationView::Reference(reference_path) =
        expression_builder.view(*expression)?.operation()
    else {
        return Ok(None);
    };

    Ok(active_context
        .source_parameter_by_rebased_path
        .get(&reference_path)
        .copied())
}

fn generic_bound_requirement_candidates<'a>(
    parameter_ids: &[GenericParameterId],
    member_name: StringId,
    scope_context: &'a ScopeContext,
    type_environment: &TypeEnvironment,
) -> Vec<GenericBoundRequirementCandidate<'a>> {
    let mut candidates = Vec::new();
    let mut seen_traits = FxHashSet::default();
    let Some(active_context) = scope_context.active_generic_type_context() else {
        return candidates;
    };

    for parameter_id in parameter_ids {
        let Some(bounds) = active_context.declared_bounds(*parameter_id, type_environment) else {
            continue;
        };

        for trait_id in bounds {
            if !seen_traits.insert(*trait_id) || !scope_context.trait_id_is_visible(*trait_id) {
                continue;
            }

            let Some(trait_definition) = scope_context.trait_environment().get(*trait_id) else {
                continue;
            };

            for requirement in &trait_definition.requirements {
                if requirement.name == member_name {
                    candidates.push(GenericBoundRequirementCandidate {
                        trait_definition,
                        requirement,
                    });
                }
            }
        }
    }

    candidates
}

/// Whether two requirements that one method satisfies also bind a call's arguments identically.
///
/// Conformance already fixes the access and types. Input names are free, and so is what a callback
/// input asks of its closure.
fn reads_calls_alike(
    left: &ResolvedTraitRequirement,
    right: &ResolvedTraitRequirement,
    path_fork: &PathInternerFork,
) -> bool {
    left.parameters.len() == right.parameters.len()
        && left
            .parameters
            .iter()
            .zip(&right.parameters)
            .all(|(left, right)| {
                left.callback.is_none()
                    && right.callback.is_none()
                    && path_fork.component(left.id) == path_fork.component(right.id)
            })
}

fn evidence_for_bound_method<'a>(
    trait_id: TraitId,
    receiver_type_id: TypeId,
    scope_context: &'a ScopeContext,
    type_environment: &TypeEnvironment,
) -> Option<&'a TraitEvidenceDefinition> {
    let evidence_environment = scope_context.trait_evidence_environment();
    match evidence_for_type(
        receiver_type_id,
        trait_id,
        type_environment,
        scope_context.trait_environment(),
        evidence_environment,
    ) {
        Some(BoundEvidenceSelection::Registered(evidence_id)) => {
            evidence_environment.get(evidence_id)
        }
        Some(BoundEvidenceSelection::BuiltinCastProof { .. }) | None => None,
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "bound method lookup keeps the scope, receiver node and type, member identity and span, type environment, and mutable string/path state as separate borrows"
)]
pub(super) fn lookup_generic_bound_receiver_method(
    scope_context: &ScopeContext,
    receiver_node: &AstNode,
    expression_builder: &AstExpressionBuilder,
    receiver_type_id: TypeId,
    member_name: StringId,
    member_span: Option<SourceSpan>,
    type_environment: &mut TypeEnvironment,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<Option<TraitSurfaceReceiverMethod>, ExpressionParseError> {
    let mut parameter_ids = Vec::new();
    let receiver_is_unresolved_generic = if let Some(parameter_id) =
        generic_parameter_id_for_receiver_type(receiver_type_id, type_environment)
    {
        parameter_ids.push(parameter_id);
        true
    } else if let Some(parameter_id) = generic_parameter_id_for_receiver_reference(
        receiver_node,
        expression_builder,
        scope_context,
    )? {
        parameter_ids.push(parameter_id);
        false
    } else {
        parameter_ids.extend(generic_parameter_ids_for_concrete_receiver(
            receiver_type_id,
            scope_context,
        ));
        false
    };

    if parameter_ids.is_empty() {
        return Ok(None);
    }

    let candidates = generic_bound_requirement_candidates(
        &parameter_ids,
        member_name,
        scope_context,
        type_environment,
    );
    let ambiguous = || {
        calls_data::invalid_receiver_call(
            InvalidReceiverCallReason::AmbiguousGenericBoundMethod,
            None,
            Some(member_name),
            None,
            None,
            member_span,
        )
    };
    let (candidate, method_path) = if receiver_is_unresolved_generic {
        let candidate = match candidates.as_slice() {
            [] => return Ok(None),
            [candidate] => candidate,
            _ => return Err(ambiguous().into()),
        };
        // Validation-only generic bodies have no concrete evidence method yet. The synthetic path
        // is discarded with the validation AST nodes; concrete instances reparse the same call and
        // select the evidence method below.
        let method_path = path_fork
            .try_intern_child(
                candidate.trait_definition.canonical_path,
                candidate.requirement.name,
            )
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "path table exhausted while interning synthetic trait method",
                )
            })?;
        (candidate, method_path)
    } else {
        // Two parameters can share one concrete type, whose single method of this name satisfies
        // both bounds. The call follows the requirement's own contract, though, so either bound
        // serves only when both read the call the same way.
        let mut selected: Option<(&GenericBoundRequirementCandidate, PathId)> = None;
        for candidate in &candidates {
            let Some(method_path) = evidence_for_bound_method(
                candidate.trait_definition.id,
                receiver_type_id,
                scope_context,
                type_environment,
            )
            .and_then(|evidence| method_path_from_evidence(evidence, candidate.requirement)) else {
                continue;
            };
            match &selected {
                None => selected = Some((candidate, method_path)),
                Some((first, _))
                    if !reads_calls_alike(first.requirement, candidate.requirement, path_fork) =>
                {
                    return Err(ambiguous().into());
                }
                Some(_) => {}
            }
        }
        let Some(selected) = selected else {
            return Ok(None);
        };
        selected
    };

    let signature = signature_from_trait_requirement(
        &method_path,
        candidate.trait_definition,
        candidate.requirement,
        receiver_type_id,
        type_environment,
        string_table,
        path_fork,
    )?;

    Ok(Some(TraitSurfaceReceiverMethod {
        method_path,
        signature,
        receiver_mutable: requirement_receiver_is_mutable(candidate.requirement),
        origin: if receiver_is_unresolved_generic {
            super::shared::TraitSurfaceMethodOrigin::DeclaredRequirement
        } else {
            super::shared::TraitSurfaceMethodOrigin::ConcreteEvidence
        },
    }))
}
