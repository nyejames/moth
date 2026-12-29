//! Selects a symbolic receiver method's declared contract and replays it during materialisation.
//!
//! Only the template selects a requirement. Replay uses its declaration-relative slots, since
//! different generic parameters may become the same concrete type and implementation names may
//! differ from the requirement's names.

use super::shared::{
    TraitSurfaceMethodOrigin, TraitSurfaceReceiverMethod, method_path_from_evidence,
    requirement_receiver_is_mutable, signature_from_trait_requirement,
};
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::generic_bounds::{BoundEvidenceSelection, evidence_for_type};
use crate::compiler_frontend::ast::generic_functions::construction_facts::BoundMethodSlot;
use crate::compiler_frontend::ast::statements::functions::FunctionParameter;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    calls_data, token_lexical,
};
use crate::compiler_frontend::compiler_messages::{CompilerStage, InvalidReceiverCallReason};
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::{GenericParameterList, TypeEnvironment};
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::traits::definitions::{
    ResolvedTraitDefinition, ResolvedTraitRequirement, TraitMethodRequirement,
};
use crate::compiler_frontend::traits::environment::CoreTraitKind;
use crate::compiler_frontend::traits::ids::TraitId;

fn replayed_bound_method_slot(
    scope_context: &ScopeContext,
    member_span: Option<SourceSpan>,
) -> Option<BoundMethodSlot> {
    scope_context
        .generic_construction
        .as_ref()?
        .retained_bound_method(member_span)
}

pub(in crate::compiler_frontend::ast::field_access) fn replays_bound_method(
    scope_context: &ScopeContext,
    member_span: Option<SourceSpan>,
) -> bool {
    replayed_bound_method_slot(scope_context, member_span).is_some()
}

fn lost_bound_method(message: &'static str) -> InfrastructureFailure {
    InfrastructureFailure::internal(CompilerStage::GenericMaterialisation, message)
}

struct BoundMethodRequirement<'a> {
    trait_definition: &'a ResolvedTraitDefinition,
    requirement: &'a ResolvedTraitRequirement,
    method: &'a TraitMethodRequirement,
}

fn requirement_for_name(
    trait_definition: &ResolvedTraitDefinition,
    name: StringId,
) -> Option<BoundMethodRequirement<'_>> {
    let requirement = trait_definition
        .requirements
        .iter()
        .find(|requirement| requirement.name == name)?;
    Some(BoundMethodRequirement {
        trait_definition,
        requirement,
        method: requirement.method()?,
    })
}

fn replayed_requirement<'a>(
    scope_context: &'a ScopeContext,
    parameters: &GenericParameterList,
    slot: BoundMethodSlot,
    member_name: StringId,
) -> Result<BoundMethodRequirement<'a>, InfrastructureFailure> {
    parameters
        .parameters
        .get(slot.parameter)
        .and_then(|parameter| parameter.limit.traits().get(slot.bound))
        .and_then(|trait_id| scope_context.trait_environment().get(*trait_id))
        .and_then(|definition| requirement_for_name(definition, member_name))
        .ok_or_else(|| lost_bound_method("Checked bound method lost its declared requirement"))
}

/// A concrete builtin replays the template's requirement names, not a builtin naming convention.
pub(in crate::compiler_frontend::ast::field_access) fn replayed_bound_method_parameters<'a>(
    scope_context: &'a ScopeContext,
    type_environment: &TypeEnvironment,
    member_name: StringId,
    member_span: Option<SourceSpan>,
) -> Result<Option<&'a [FunctionParameter]>, InfrastructureFailure> {
    let Some(slot) = replayed_bound_method_slot(scope_context, member_span) else {
        return Ok(None);
    };
    let parameters = scope_context
        .active_generic_type_context()
        .and_then(|active| type_environment.generic_parameters(active.parameter_list_id))
        .ok_or_else(|| lost_bound_method("Checked bound method lost its parameter list"))?;
    let bound = replayed_requirement(scope_context, parameters, slot, member_name)?;
    Ok(Some(&bound.method.parameters))
}

fn select_symbolic_requirement<'a>(
    context: &'a ScopeContext,
    bounds: &[TraitId],
    member_name: StringId,
    member_span: Option<SourceSpan>,
) -> Result<Option<(BoundMethodRequirement<'a>, usize)>, ExpressionParseError> {
    let invalid_call = |reason| {
        calls_data::invalid_receiver_call(reason, None, Some(member_name), None, None, member_span)
    };
    let traits = context.trait_environment();
    let mut selected = None;
    let mut cast_only = false;
    for (bound_slot, trait_id) in bounds.iter().copied().enumerate() {
        if !context.trait_id_is_visible(trait_id) {
            continue;
        }
        let Some(requirement) = traits
            .get(trait_id)
            .and_then(|definition| requirement_for_name(definition, member_name))
        else {
            continue;
        };
        if matches!(
            traits.core_trait_kind(trait_id),
            Some(CoreTraitKind::Castable { .. })
        ) {
            cast_only = true;
            continue;
        }
        if selected.is_some() {
            return Err(
                invalid_call(InvalidReceiverCallReason::AmbiguousGenericBoundMethod).into(),
            );
        }
        selected = Some((requirement, bound_slot));
    }
    if selected.is_none() && cast_only {
        return Err(invalid_call(InvalidReceiverCallReason::CoreCastBoundIsNotCallable).into());
    }
    Ok(selected)
}

/// A retained postfix can know the exact substituted receiver before it has a value for it.
pub(in crate::compiler_frontend::ast::field_access) fn replayed_bound_receiver_type(
    scope_context: &ScopeContext,
    member_span: Option<SourceSpan>,
    type_environment: &TypeEnvironment,
) -> Result<Option<TypeId>, InfrastructureFailure> {
    let Some(slot) = replayed_bound_method_slot(scope_context, member_span) else {
        return Ok(None);
    };
    let receiver = scope_context
        .active_generic_type_context()
        .and_then(|active| {
            let parameter = type_environment
                .generic_parameters(active.parameter_list_id)?
                .parameters
                .get(slot.parameter)?;
            active.substitutions.as_ref()?.get(&parameter.id).copied()
        })
        .ok_or_else(|| lost_bound_method("Checked bound method lost its receiver substitution"))?;
    Ok(Some(receiver))
}

fn selected_method_path(
    scope_context: &ScopeContext,
    type_environment: &TypeEnvironment,
    receiver_type_id: TypeId,
    trait_id: TraitId,
    requirement: &ResolvedTraitRequirement,
) -> Option<PathId> {
    let evidence_environment = scope_context.trait_evidence_environment();
    let BoundEvidenceSelection::Registered(evidence_id) = evidence_for_type(
        receiver_type_id,
        trait_id,
        type_environment,
        scope_context.trait_environment(),
        evidence_environment,
    )?
    else {
        return None;
    };
    method_path_from_evidence(evidence_environment.get(evidence_id)?, requirement)
}

#[allow(
    clippy::too_many_arguments,
    reason = "bound method lookup keeps the call site and mutable type, string and path owners separate"
)]
pub(super) fn lookup_generic_bound_receiver_method(
    scope_context: &ScopeContext,
    receiver_type_id: TypeId,
    member_name: StringId,
    member_span: Option<SourceSpan>,
    type_environment: &mut TypeEnvironment,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<Option<TraitSurfaceReceiverMethod>, ExpressionParseError> {
    let Some(active) = scope_context.active_generic_type_context() else {
        return Ok(None);
    };
    let Some(parameters) = type_environment.generic_parameters(active.parameter_list_id) else {
        return Ok(None);
    };
    let retained = replayed_bound_method_slot(scope_context, member_span);
    let (bound, method_path, origin) = if let Some(slot) = retained {
        let bound = replayed_requirement(scope_context, parameters, slot, member_name)?;
        let method_path = selected_method_path(
            scope_context,
            type_environment,
            receiver_type_id,
            bound.trait_definition.id,
            bound.requirement,
        )
        .ok_or_else(|| lost_bound_method("Checked bound method lost its selected callable"))?;
        (
            bound,
            method_path,
            TraitSurfaceMethodOrigin::ConcreteEvidence,
        )
    } else {
        let Some(TypeDefinition::GenericParameter(parameter)) =
            type_environment.get(receiver_type_id)
        else {
            return Ok(None);
        };
        let Some((parameter_slot, parameter)) = parameters
            .parameters
            .iter()
            .enumerate()
            .find(|(_, candidate)| candidate.id == parameter.id)
        else {
            return Ok(None);
        };
        let Some((bound, bound_slot)) = select_symbolic_requirement(
            scope_context,
            parameter.limit.traits(),
            member_name,
            member_span,
        )?
        else {
            return Ok(None);
        };
        BoundMethodSlot {
            parameter: parameter_slot,
            bound: bound_slot,
        }
        .record(
            scope_context,
            member_span,
            bound.trait_definition.id,
            bound.requirement.id,
        );
        // Only a validation AST uses a symbolic path. Replay names the concrete callable.
        let method_path = path_fork
            .try_intern_child(
                bound.trait_definition.canonical_path,
                bound.requirement.name,
            )
            .ok_or_else(token_lexical::logical_path_capacity)?;
        (
            bound,
            method_path,
            TraitSurfaceMethodOrigin::DeclaredRequirement,
        )
    };
    let signature = signature_from_trait_requirement(
        &method_path,
        bound.trait_definition,
        (bound.method, bound.requirement.span),
        receiver_type_id,
        type_environment,
        string_table,
        path_fork,
    )?;
    Ok(Some(TraitSurfaceReceiverMethod {
        method_path,
        signature,
        receiver_mutable: requirement_receiver_is_mutable(bound.method),
        origin,
    }))
}
