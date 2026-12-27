//! Shared helpers for receiver-call dispatch submodules.
//!
//! WHAT: result-type construction, pending typed producer completion, trait-requirement signature
//!       lowering and declaration-building utilities shared by receiver dispatch paths.
//! WHY: explicit propagation stays at the postfix owner, while pending receiver calls expose success
//!      types until whole-expression catch completion chooses their error delivery.

use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, OwnedExpr,
};
use crate::compiler_frontend::ast::expressions::expression_types::FallibleExpressionHandling;
use crate::compiler_frontend::ast::generic_functions::substitute_signature_types;
use crate::compiler_frontend::ast::statements::fallible_handling::{
    call_success_is_optional, non_fallible_handler_reason,
    token_stream_starts_typed_propagation_suffix,
};
use crate::compiler_frontend::ast::statements::functions::{FunctionParameter, FunctionSignature};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, token_lexical,
};
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::traits::definitions::{
    ResolvedTraitDefinition, ResolvedTraitRequirement, TraitMethodRequirement,
    TraitReceiverRequirement,
};
use crate::compiler_frontend::traits::evidence::TraitEvidenceDefinition;
use crate::compiler_frontend::value_mode::ValueMode;
use rustc_hash::FxHashMap;
pub(in crate::compiler_frontend::ast::field_access) struct TraitSurfaceReceiverMethod {
    pub(super) method_path: PathId,
    pub(super) signature: FunctionSignature,
    pub(super) receiver_mutable: bool,
    pub(super) origin: TraitSurfaceMethodOrigin,
}

/// A dormant requirement has only its declared contract; concrete evidence owns a source body.
pub(super) enum TraitSurfaceMethodOrigin {
    DeclaredRequirement,
    ConcreteEvidence,
}

pub(super) fn receiver_result_type_ids_for_call(
    success_return_type_ids: Vec<TypeId>,
    token_stream: &mut AstCursor<'_>,
    type_interner: &mut AstTypeInterner<'_>,
) -> Result<Vec<TypeId>, ExpressionParseError> {
    if token_stream.current_tag() == TokenTag::BANG {
        let operand_is_optional = call_success_is_optional(
            success_return_type_ids.as_slice(),
            type_interner.environment(),
        );
        return Err(choices_control_flow::invalid_fallible_handling(
            non_fallible_handler_reason(token_stream.current_tag(), operand_is_optional),
            Some(token_stream.current_span()),
        )
        .into());
    }

    Ok(success_return_type_ids)
}

/// Retains typed receiver producers until the whole selected expression completes.
pub(in crate::compiler_frontend::ast::field_access) fn finish_pending_receiver_call_expression(
    expression: OwnedExpr,
    builtin_name: StringId,
    token_stream: &AstCursor<'_>,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
) -> Result<OwnedExpr, ExpressionParseError> {
    if token_stream_starts_typed_propagation_suffix(token_stream) {
        return Ok(expression);
    }
    recover_pending_producer(expression, builtin_name, type_interner, expression_builder)
}

/// Exposes a pending producer's success slots while preserving its typed error fact.
pub(in crate::compiler_frontend::ast::field_access) fn recover_pending_producer(
    expression: OwnedExpr,
    builtin_name: StringId,
    _type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
) -> Result<OwnedExpr, ExpressionParseError> {
    let (error_type_id, span, pending_facts) = {
        let view = expression_builder.view_owned(expression)?;
        (
            view.error_type(),
            view.span(),
            view.failure_facts().cloned(),
        )
    };
    let Some(error_type_id) = error_type_id else {
        return Ok(expression);
    };
    let mut expression =
        expression_builder.handled_result(expression, FallibleExpressionHandling::Recover, span)?;
    if let Some(facts) = pending_facts {
        expression = expression_builder.with_failure_facts(expression, facts)?;
    }
    Ok(expression_builder.with_typed_error_producer(
        expression,
        error_type_id,
        Some(builtin_name),
    )?)
}

pub(super) fn requirement_receiver_is_mutable(requirement: &TraitMethodRequirement) -> bool {
    matches!(
        requirement.receiver,
        TraitReceiverRequirement::Mutable { .. }
    )
}

pub(super) fn method_path_from_evidence(
    evidence: &TraitEvidenceDefinition,
    requirement: &ResolvedTraitRequirement,
) -> Option<PathId> {
    evidence
        .requirements
        .iter()
        .find(|requirement_evidence| requirement_evidence.requirement_id == requirement.id)
        .and_then(|mapping| mapping.member.source_path())
}

pub(super) fn signature_from_trait_requirement(
    method_path: &PathId,
    trait_definition: &ResolvedTraitDefinition,
    (requirement, requirement_span): (&TraitMethodRequirement, Option<SourceSpan>),
    receiver_type_id: TypeId,
    type_environment: &mut TypeEnvironment,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<FunctionSignature, ExpressionParseError> {
    let Some(TypeDefinition::GenericParameter(this_parameter)) =
        type_environment.get(trait_definition.this_type)
    else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "A trait's `This` type is not a generic parameter.",
        )
        .into());
    };
    let receiver_for_this: FxHashMap<_, _> =
        FxHashMap::from_iter([(this_parameter.id, receiver_type_id)]);
    let receiver_mutable = requirement_receiver_is_mutable(requirement);
    let receiver_mode = if receiver_mutable {
        ValueMode::MutableReference
    } else {
        ValueMode::ImmutableReference
    };
    let mut parameters = Vec::with_capacity(requirement.parameters.len() + 1);
    let receiver_name = path_fork
        .try_intern_child(*method_path, string_table.intern("__trait_bound_receiver"))
        .ok_or_else(token_lexical::logical_path_capacity)?;
    parameters.push(FunctionParameter {
        id: receiver_name,
        type_id: receiver_type_id,
        value_mode: receiver_mode,
        default: None,
        // The receiver has no authored name, so point at the requirement.
        binding_span: requirement_span,
        callback: None,
    });
    parameters.extend(requirement.parameters.iter().cloned());

    let mut signature = FunctionSignature {
        parameters,
        return_contract: requirement.return_contract.clone(),
    };
    substitute_signature_types(&mut signature, &receiver_for_this, type_environment);
    Ok(signature)
}
