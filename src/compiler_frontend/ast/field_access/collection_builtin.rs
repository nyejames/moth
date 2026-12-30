//! Collection builtin receiver-member parsing.
//!
//! WHAT: resolves collection members against the receiver shape and the call's scalar evidence.
//! WHY: collection builtin policy should stay separate from user field/method dispatch.

use super::MemberStepContext;
use super::ParsedBuiltinMemberCall;
use super::PostfixResult;
use super::builtin_call_args::{
    BuiltinCallSite, builtin_argument_expectations, builtin_result_type_ids, concrete_shape_type,
    intern_concrete_shape, resolve_builtin_member_arguments,
};
use super::parse_chain::expression_from_postfix_node;
use super::receiver_access::{
    ReceiverAccessDiagnostic, ReceiverAccessRequirement, validate_receiver_access,
};
use super::receiver_calls::{
    finish_pending_receiver_call_expression, replayed_bound_method_contract,
};
use super::retained_postfix::{RetainedBuiltinKind, RetainedBuiltinStep, retained_builtin_operand};
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::ast_nodes::{AstNode, NodeKind};
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::call_arguments::{
    ParsedCallArguments, parse_call_arguments_typed_with_numeric_retention,
};
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, OwnedExpr,
};
use crate::compiler_frontend::ast::numeric_construction::DeferredCallHandling;
use crate::compiler_frontend::ast::numeric_known_shape::{KnownShape, KnownShapeId};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::builtins::error_type::resolve_builtin_error_type_typed;
use crate::compiler_frontend::builtins::member_rules::BuiltinArgumentSlots;
use crate::compiler_frontend::builtins::{CollectionBuiltinOp, is_byte_encoding_scalar};
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::{
    InvalidAssignmentTargetReason, InvalidBuiltinCallReason,
};
use crate::compiler_frontend::datatypes::ids::{TypeId, builtin_type_ids};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use moth_lexical::numeric::fixed_scalar::FixedScalar;

/// One collection builtin member's argument slots and success slot.
///
/// WHAT: the argument slots the shared argument owner validates against and the success slot an
///       authored `!` propagates, both as construction shapes, plus the declared error.
/// WHY: a retained receiver can hold an open numeric element, so the slots stay shapes until
///      body-root completion materialises them; the completed and retained lanes resolve the same
///      member through this one rule.
pub(super) struct CollectionBuiltinMemberRule {
    /// A missing shape within a slot means the value supplies its own encoding type.
    pub(super) expected_argument_shapes: BuiltinArgumentSlots<Option<KnownShapeId>>,
    /// The separate success slot an authored `!` propagates. `None` when the operation
    /// produces no value.
    pub(super) success_shape: Option<KnownShapeId>,
    /// The separate declared error channel an authored `!` propagates; `None` if infallible.
    pub(super) error_return_type_id: Option<TypeId>,
}

/// One resolved collection builtin member, independent of where its receiver value comes from.
pub(super) struct CollectionBuiltinMember {
    pub(super) op: CollectionBuiltinOp,
    pub(super) rule: CollectionBuiltinMemberRule,
}

impl CollectionBuiltinMember {
    pub(super) fn read_assignment_error(
        &self,
        name: StringId,
        member_span: Option<SourceSpan>,
        operator: SourceSpan,
    ) -> Option<DiagnosticDraft> {
        match self.op {
            CollectionBuiltinOp::Get => Some(names_declarations::invalid_assignment_target(
                InvalidAssignmentTargetReason::CollectionGetTargetNotWritable,
                None,
                None,
                None,
                Some(operator),
            )),
            CollectionBuiltinOp::ByteGet(_) => Some(calls_data::invalid_builtin_call(
                InvalidBuiltinCallReason::ByteReadNotWritable,
                Some(name),
                member_span,
            )),
            _ => None,
        }
    }

    /// A read can use the enclosing result only after the argument list proves that this
    /// is the terminal operation. A structural replay already has its checked return type.
    pub(super) fn resolve_read_result(
        &mut self,
        expected: Option<PostfixResult>,
        name: StringId,
        span: Option<SourceSpan>,
        scope: &ScopeContext,
        types: &AstTypeInterner<'_>,
    ) -> Result<(), ExpressionParseError> {
        if !matches!(self.op, CollectionBuiltinOp::ByteGet(_)) || self.rule.success_shape.is_some()
        {
            return Ok(());
        }
        match expected {
            Some(PostfixResult::Known(scalar)) => {
                self.rule.success_shape = Some(byte_read_shape(scalar, name, span, scope, types)?);
                Ok(())
            }
            Some(PostfixResult::WaitingArgument) => Ok(()),
            None => Err(missing_byte_read_type(name, span)),
        }
    }
}

pub(super) fn missing_byte_read_type(
    name: StringId,
    span: Option<SourceSpan>,
) -> ExpressionParseError {
    calls_data::invalid_builtin_call(
        InvalidBuiltinCallReason::ByteReadTypeRequired,
        Some(name),
        span,
    )
    .into()
}

pub(super) fn byte_read_shape(
    scalar: TypeId,
    name: StringId,
    span: Option<SourceSpan>,
    scope: &ScopeContext,
    types: &AstTypeInterner<'_>,
) -> Result<KnownShapeId, ExpressionParseError> {
    if !is_byte_encoding_scalar(scalar, types.environment()) {
        return Err(calls_data::invalid_builtin_call(
            InvalidBuiltinCallReason::InvalidByteScalar,
            Some(name),
            span,
        )
        .into());
    }
    intern_concrete_shape(scope, scalar)
}

/// The receiver a collection builtin resolves against.
///
/// WHAT: a completed receiver is resolved by its canonical type; a retained receiver is resolved
///       by its construction shape, whose element may still be an open numeric leaf.
/// WHY: one resolver owns the per-operation rule for both lanes, so no lane resolves a member
///      through a placeholder type.
pub(super) enum CollectionBuiltinReceiver {
    Concrete(TypeId),
    Shape(KnownShapeId),
}

/// Resolve one collection builtin member against a receiver without consuming any tokens.
///
/// WHAT: classifies the receiver, resolves the authored member name and computes the operation's
///       argument slots and success slot. Non-collection receivers resolve to `None` and intern
///       nothing.
/// WHY: a retained chain has no receiver value, so it resolves the exact member the completed
///      chain would, then parses the same argument syntax through the shared owner.
pub(super) fn resolve_collection_builtin_member(
    receiver: CollectionBuiltinReceiver,
    member_name: StringId,
    member_span: Option<SourceSpan>,
    scope_context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    string_table: &mut StringTable,
) -> Result<Option<CollectionBuiltinMember>, ExpressionParseError> {
    let receiver_shape = match receiver {
        CollectionBuiltinReceiver::Concrete(type_id) => KnownShape::Concrete {
            type_id,
            span: None,
        },
        CollectionBuiltinReceiver::Shape(shape) => scope_context.numeric_state().shape(shape),
    };
    let (element_shape, fixed_capacity) = match receiver_shape {
        KnownShape::Collection {
            element,
            fixed_capacity,
        } => (element, fixed_capacity),
        KnownShape::Concrete { type_id, .. } => {
            let Some(collection_shape) = type_interner.environment().collection_shape(type_id)
            else {
                return Ok(None);
            };
            let element_shape =
                intern_concrete_shape(scope_context, collection_shape.element_type)?;
            (element_shape, collection_shape.fixed_capacity)
        }
        KnownShape::Numeric(_)
        | KnownShape::Map { .. }
        | KnownShape::Optional { .. }
        | KnownShape::DeclaredSubstitution { .. }
        | KnownShape::WaitingError => return Ok(None),
    };

    let Some(op) =
        CollectionBuiltinOp::from_source_name(string_table.resolve(member_name), fixed_capacity)
    else {
        return Ok(None);
    };

    let int_shape = intern_concrete_shape(
        scope_context,
        builtin_type_ids::fixed_scalar(FixedScalar::I32),
    )?;

    let value_shape = if op.is_byte_encoding() {
        if !concrete_shape_type(scope_context, element_shape)
            .is_some_and(|element| op.accepts_element_type(element))
        {
            return Err(calls_data::invalid_builtin_call(
                InvalidBuiltinCallReason::ByteReceiverRequired,
                Some(member_name),
                member_span,
            )
            .into());
        }
        // Direct calls receive no width from the element. A bound call is different:
        // the template was checked against a concrete structural signature.
        replayed_bound_method_contract(
            scope_context,
            type_interner.environment(),
            member_name,
            member_span,
        )?
        .and_then(|method| method.byte_encoding_scalar(op))
        .map(|scalar| intern_concrete_shape(scope_context, scalar))
        .transpose()?
    } else {
        Some(element_shape)
    };
    let semantic_rule = op.rule(value_shape, Some(int_shape));
    let error_return_type_id = if semantic_rule.fallible {
        Some(resolve_builtin_error_type_typed(scope_context, member_span, string_table)?.type_id)
    } else {
        None
    };
    let rule = CollectionBuiltinMemberRule {
        expected_argument_shapes: semantic_rule.arguments,
        success_shape: semantic_rule.success.flatten(),
        error_return_type_id,
    };

    Ok(Some(CollectionBuiltinMember { op, rule }))
}

/// Parse one collection builtin member step on a completed receiver node.
///
/// WHAT: validates receiver access, parses the operation's arguments through the shared argument
///       owner and either builds the builtin call or keeps the member as one retained step.
/// WHY: the operation, the receiver shape and the result slots are already resolved when an
///      argument turns out to still hold a numeric origin, so the member step must travel with the
///      retained argument and resume through this same constructor instead of ending the chain.
pub(super) fn parse_collection_builtin_member_typed(
    token_stream: &mut AstCursor<'_>,
    context: MemberStepContext<'_>,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<Option<ParsedBuiltinMemberCall>, ExpressionParseError> {
    let MemberStepContext {
        receiver_node,
        receiver_type_id,
        member_name,
        member_span,
        receiver_access_mode,
        authored_marker_span,
        scope_context,
        ..
    } = context;

    let Some(mut member) = resolve_collection_builtin_member(
        CollectionBuiltinReceiver::Concrete(receiver_type_id),
        member_name,
        member_span,
        scope_context,
        type_interner,
        string_table,
    )?
    else {
        return Ok(None);
    };

    if token_stream.peek_next_tag() != Some(TokenTag::OPEN_PARENTHESIS) {
        return Err(calls_data::invalid_builtin_call(
            InvalidBuiltinCallReason::MissingParentheses,
            Some(member_name),
            member_span,
        )
        .into());
    }

    let mutating_receiver_required = member.op.requires_mutable_receiver();

    validate_receiver_access(
        receiver_node,
        expression_builder,
        path_fork,
        receiver_access_mode,
        member_span,
        authored_marker_span,
        ReceiverAccessRequirement {
            requires_mutable: mutating_receiver_required,
            diagnostic: ReceiverAccessDiagnostic::CollectionBuiltin {
                method_name: member_name,
            },
        },
    )?;

    token_stream.advance();

    let (mut expectations, argument_syntax) = builtin_argument_expectations(
        scope_context,
        type_interner.environment(),
        path_fork,
        member_name,
        member_span,
        member.rule.expected_argument_shapes,
    )?;
    let parsed_arguments = parse_call_arguments_typed_with_numeric_retention(
        token_stream,
        scope_context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        &expectations,
        argument_syntax,
        path_fork,
    )?;

    // The completed lane validates the parsed arguments through the same shared owner the
    // retained lane resumes at completion, so no lane skips the operation's arity, access-mode or
    // type-compatibility contract, and the validation keeps its authored order before the
    // assignment-target guard below.
    let parsed_arguments = match parsed_arguments {
        ParsedCallArguments::Ready(arguments) => {
            ParsedCallArguments::Ready(resolve_builtin_member_arguments(
                BuiltinCallSite {
                    member_name: member.op.source_name(),
                    member_span,
                },
                arguments,
                &mut expectations,
                scope_context,
                type_interner,
                expression_builder,
                const_values,
                string_table,
                path_fork,
            )?)
        }
        retained => retained,
    };

    if token_stream.current_tag().is_assignment_operator()
        && let Some(error) =
            member.read_assignment_error(member_name, member_span, token_stream.current_span())
    {
        return Err(error.into());
    }

    if matches!(member.op, CollectionBuiltinOp::ByteGet(_)) {
        member.resolve_read_result(
            context
                .result_receiver
                .and_then(|receiver| receiver.at_boundary(token_stream)),
            member_name,
            member_span,
            scope_context,
            type_interner,
        )?;
    }
    let waiting_read =
        matches!(member.op, CollectionBuiltinOp::ByteGet(_)) && member.rule.success_shape.is_none();
    let arguments = match parsed_arguments {
        ParsedCallArguments::Ready(arguments) if !waiting_read => arguments,
        // Keep the parsed operand and its access/handling even when only its result is waiting.
        arguments => {
            return Ok(Some(ParsedBuiltinMemberCall::RetainedOperand(
                retained_builtin_operand(
                    expression_from_postfix_node(receiver_node)?,
                    RetainedBuiltinStep {
                        kind: RetainedBuiltinKind::Collection(member.op),
                        member_name,
                        member_span,
                        arguments: arguments.map_values(OwnedExpr::id),
                        argument_expectations: expectations,
                        success_shape: member.rule.success_shape,
                        error_return_type_id: member.rule.error_return_type_id,
                        authored_handling: DeferredCallHandling::Unhandled,
                    },
                    expression_builder,
                )?,
            )));
        }
    };

    let receiver_expression = expression_from_postfix_node(receiver_node)?;
    let result_type_ids =
        builtin_result_type_ids(member.rule.success_shape, scope_context, type_interner)?;
    let builtin_expression = expression_builder.collection_builtin_call_with_typed_arguments(
        expression_builder.own(receiver_expression),
        member.op,
        arguments,
        result_type_ids,
        member_span,
    )?;
    let builtin_expression = match member.rule.error_return_type_id {
        Some(error_type) => expression_builder.with_typed_error_producer(
            builtin_expression,
            error_type,
            Some(member_name),
        )?,
        None => builtin_expression,
    };
    let builtin_expression = finish_pending_receiver_call_expression(
        builtin_expression,
        member_name,
        token_stream,
        type_interner,
        expression_builder,
    )?;

    Ok(Some(ParsedBuiltinMemberCall::Completed(AstNode {
        kind: NodeKind::ExpressionStatement(builtin_expression.id()),
        scope: scope_context.scope.to_owned(),
        span: member_span,
    })))
}
