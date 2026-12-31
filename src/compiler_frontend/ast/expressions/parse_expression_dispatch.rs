//! Expression token dispatch helpers.
//!
//! WHAT: routes one token at a time through expression-position parsing.
//! WHY: keeps delimiter/grammar ownership explicit while specialized helpers own detailed token families.

use super::anonymous_const_record::parse_parenthesized_anonymous_const_record_expression;
use super::call_arguments::{ParenthesizedExpressionKind, classify_parenthesized_expression};
use super::call_validation::CallDiagnosticName;
use super::constructor_views::ParsedConstructorExpression;
use super::custom_type_constructor::{
    CustomConstructorInput, CustomConstructorSyntax, parse_custom_constructor,
};
use super::error::ExpressionParseError;
use super::eval_expression::evaluate_expression;
use super::expression_kind::Operator;
use super::expression_rpn::{ExpressionRpnItem, trailing_operand_start};
use super::expression_store::CastFacts;
use super::expression_store::{AstExpressionBuilder, OwnedExpr};
use super::expression_types::{CastHandling, ResolvedCastEvidence};
use super::option_propagation::parse_option_propagation_suffix_for_expression;
use super::parse_expression::{
    create_expression_until, create_expression_with_trailing_newline_policy,
};
use super::parse_expression_identifiers::parse_identifier_or_call;
use super::parse_expression_input::{
    ExpressionParseInput, ExpressionParseResources, NumericFragmentRetention, OrderedLiteralContext,
};
use super::parse_expression_literals::{
    LiteralParseState, parse_literal_expression, typed_suffix_follows,
};
use super::parse_expression_places::{
    ParsedCopyPlace, copied_place_from_chain, parse_copy_place_expression,
    parse_mutable_receiver_expression,
};
use super::parse_expression_qualified_references::try_parse_qualified_reference_primary;
use super::parse_expression_templates::parse_template_expression;
use crate::compiler_frontend::ast::const_eval::{
    ExplicitConstantPayload, explicit_constant_operand,
};
use crate::compiler_frontend::ast::const_values::ConstValueStore;
use crate::compiler_frontend::ast::directive_wait::DirectiveFrame;
use crate::compiler_frontend::ast::file_value_resolution::{
    authored_generated_link, generated_link_has_computed_key,
};
use crate::compiler_frontend::ast::generic_functions::{
    GenericCallExpectedContext, WaitingElementContext,
};
use crate::compiler_frontend::builtins::casts::targets::{
    BuiltinCastFallibility, BuiltinCastPolicyId,
};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::type_mismatch;
use crate::compiler_frontend::datatypes::environment::CopyRestriction;
use crate::compiler_frontend::datatypes::ids::{TypeId, builtin_type_ids};
use crate::compiler_frontend::paths::path_syntax::PathSyntaxId;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;

use crate::ast_log;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::field_access::{
    ParsedPostfixExpression, PostfixChainAccess, ReceiverAccessMode, RetainedOperandInput,
    RetainedPostfixResultReceiver, StoredTemplateUse, grouped_evaluation_expected,
    parse_postfix_chain_expression, project_explicit_const_record_field,
    resume_retained_operand_member_access, retain_operand_call_propagation,
    retain_operand_handling_suffix, retain_pending_operand_member_access,
};
use crate::compiler_frontend::ast::file_value_resolution::resolve_file_value;
use crate::compiler_frontend::ast::numeric_construction::{
    DeferredExpression, DeferredExpressionSuffix, NumericBindingId,
    items_contain_unresolvable_numeric,
};
use crate::compiler_frontend::ast::statements::collections::{
    BracketLiteral, WaitingFieldLiteral, bracket_supplies_ordered_contribution,
    classify_value_bracket, parse_bracket_literal,
};
use crate::compiler_frontend::ast::statements::fallible_handling::{
    CastCatchSite, compatible_expression_error_type, fallible_catch_allowed_in_context,
    parse_cast_catch_handling_suffix, parse_fallible_handling_suffix_for_expression,
    resume_catch_expression,
};
use crate::compiler_frontend::ast::templates::pending_declarations::HeadDeclarations;
use crate::compiler_frontend::ast::templates::template_head_parser::TemplateHeadLookup;
use crate::compiler_frontend::ast::templates::tir::{
    BodyReceiverEvidence, TemplateReceivingEvidence, body_receiver_evidence,
    collection_receiver_output, head_opens_own_receiver,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::{ContextKind, ScopeContext};
use crate::compiler_frontend::builtins::casts::resolution::{
    CastResolutionInput, resolve_cast_expression,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::trait_keyword_diagnostics::{
    reserved_trait_keyword_error, reserved_trait_keyword_or_dispatch_mismatch_for_tag,
};
use crate::compiler_frontend::compiler_messages::{
    AstCapacityResource, DiagnosticToken, InvalidBuiltinCallReason, InvalidCastReason,
    InvalidControlFlowStatementReason, InvalidCopyTargetReason, InvalidExpressionReason,
    InvalidFallibleHandlingReason, OperatorOperandPosition, TypeMismatchContext,
};
use crate::compiler_frontend::declaration_syntax::type_syntax::builtin_scalar_type_name_for_tag;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::identifier_policy;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::syntax_errors::expression_position::{
    c_family_operator_mistake_at, check_expression_common_mistake, misplaced_spread_error,
};
use crate::compiler_frontend::tokenizer::line_scanning::tag_continues_into_next_line;
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::type_coercion::parse_context::{
    CastDestination, CastTargetContext, ExpectedType, cast_destination_for_context,
};
use crate::compiler_frontend::utilities::token_scan::NestingDepth;
use crate::compiler_frontend::value_mode::ValueMode;

pub(super) enum ExpressionTokenStep {
    Continue,
    Advance,
    /// The current token closes the innermost group. The caller pops that group's frame.
    CloseGroup,
    Break,
    Return(OwnedExpr),
}

/// One open parenthesised group in the flat expression stream.
///
/// WHAT: records where the group's `GroupOpen` marker sits and the parent's inference state. The
///       close restores that state in place, so no group needs its own copy of the stream.
pub(super) struct GroupFrame {
    /// Index of the `GroupOpen` marker. The group's items start one slot after it.
    pub(super) open_index: usize,
    pub(super) opening_span: SourceSpan,
    pub(super) parent_expected_type: ExpectedType,
    pub(super) parent_cast_target_context: CastTargetContext,
    pub(super) parent_next_number_negative: bool,
    pub(super) parent_stored_template_use: StoredTemplateUse,
    /// Set when a closed child group in this frame holds a construction-only numeric item. Each
    /// child close records it here, so this group's own close never rescans nested interiors.
    pub(super) child_unresolvable: bool,
}

impl GroupFrame {
    pub(super) fn item_start(&self) -> usize {
        self.open_index + 1
    }
}

pub(super) struct ExpressionDispatchState<'a> {
    pub(super) expected_type: &'a mut ExpectedType,
    pub(super) cast_target_context: &'a mut CastTargetContext,
    pub(super) construction_receiver: Option<TypeId>,
    pub(super) head_construction:
        Option<&'a crate::compiler_frontend::ast::templates::tir::TemplateConstructionContext>,
    pub(super) ordered_literal_receiver: Option<OrderedLiteralContext>,
    pub(super) structural_insert: Option<(
        crate::compiler_frontend::ast::templates::tir::StructuralInsertOperand,
        Option<&'a crate::compiler_frontend::ast::templates::tir::SlotIntakeCursor>,
    )>,
    pub(super) value_mode: &'a ValueMode,
    pub(super) consume_closing_parenthesis: bool,
    pub(super) allow_boundary_catch: bool,
    pub(super) generic_call_expected_context: GenericCallExpectedContext<'a>,
    pub(super) expression: &'a mut Vec<ExpressionRpnItem>,
    pub(super) next_number_negative: &'a mut bool,
    pub(super) numeric_retention: NumericFragmentRetention,
    pub(super) group_frames: &'a mut Vec<GroupFrame>,
    pub(super) expression_builder: &'a mut AstExpressionBuilder,
    pub(super) const_values: &'a mut ConstValueStore,
    pub(super) stored_template_use: StoredTemplateUse,
    /// Semantic context for a final-result type mismatch at this expression boundary.
    pub(super) mismatch_context: TypeMismatchContext,
    /// Whether this parse stops before a second operand instead of reporting a missing operator.
    pub(super) stop_at_adjacent_operand: bool,
}

impl ExpressionDispatchState<'_> {
    /// Whether the parser is inside a parenthesised group.
    pub(super) fn in_group(&self) -> bool {
        !self.group_frames.is_empty()
    }
}

/// Items of the innermost group, or the whole fragment at the root. These take the two fields
/// rather than the whole state, so a caller can hold a disjoint mutable borrow of the builder.
fn frame_items<'a>(
    expression: &'a [ExpressionRpnItem],
    group_frames: &[GroupFrame],
) -> &'a [ExpressionRpnItem] {
    let start = group_frames.last().map_or(0, GroupFrame::item_start);
    expression.get(start..).unwrap_or_default()
}

/// Whether the innermost group, or the fragment at the root, has no items yet.
fn frame_is_empty(expression: &[ExpressionRpnItem], group_frames: &[GroupFrame]) -> bool {
    frame_items(expression, group_frames).is_empty()
}

pub(super) struct ExpressionOperandInput<'a> {
    pub(super) result_context: GenericCallExpectedContext<'a>,
    pub(super) operand: OwnedExpr,
    pub(super) wrapper_span: Option<SourceSpan>,
    pub(super) stored_template_use: StoredTemplateUse,
}

/// Reports adjacent operands at the second expression without guessing the missing operator.
fn reject_adjacent_operand(
    expression: &[ExpressionRpnItem],
    second_expression_span: Option<SourceSpan>,
) -> Result<(), ExpressionParseError> {
    let previous_is_operand = expression
        .last()
        .is_some_and(ExpressionRpnItem::is_operand_shape);

    if previous_is_operand {
        return Err(token_lexical::invalid_expression(
            InvalidExpressionReason::ExpectedOperatorBeforeExpression,
            second_expression_span,
        )
        .into());
    }

    Ok(())
}

fn unexpected_token_at_current(
    token_stream: &AstCursor,
    fallback: TokenTag,
    string_table: &mut StringTable,
) -> Result<DiagnosticDraft, ExpressionParseError> {
    let span = Some(token_stream.current_span());

    let structural_keyword_misuse = match token_stream.current_tag() {
        TokenTag::FROM => Some(InvalidExpressionReason::FromOutsideTemplateHead),
        TokenTag::IN => Some(InvalidExpressionReason::InOutsideTemplateHead),
        _ => None,
    };
    if let Some(reason) = structural_keyword_misuse {
        return Ok(token_lexical::invalid_expression(reason, span));
    }

    // The tokenizer only emits a spaced binary minus after a reserved word in assignment name
    // position; every other reserved-word name before a spaced minus is diagnosed lexically. So
    // this shape is the author's attempted name, and the reserved word explains it better than
    // the later operator. An earlier `by = a` declaration keeps its own first diagnostic because
    // tokenization no longer stops here.
    if token_stream.peek_next_tag() == Some(TokenTag::SUBTRACT)
        && let Some(diagnostic) = identifier_policy::reject_reserved_word_token(
            token_stream.current_tag(),
            span,
            string_table,
        )
    {
        return Ok(diagnostic);
    }

    let found = token_stream
        .current_diagnostic_token(string_table)
        .map_err(|error| {
            InfrastructureFailure::malformed_token_projection(
                "expression unexpected-token diagnostic",
                error,
            )
        })?;
    Ok(match found {
        Some(found) => token_lexical::unexpected_token_from_tag(found, span),
        None => token_lexical::unexpected_token_from_tag(
            DiagnosticToken::from_static_tag(fallback),
            span,
        ),
    })
}

/// A postfix or operator inside or outside transparent groups consumes an
/// independent operand. The result receiver cannot type that operand.
fn bracket_ends_expression(token_stream: &AstCursor<'_>, close: usize, groups: usize) -> bool {
    let (after, complete) = token_stream.after_transparent_groups(close + 1, groups);
    complete && direct_operand_boundary(token_stream, after).is_some()
}

fn waiting_field_ends_argument(token_stream: &AstCursor<'_>, end: usize, groups: usize) -> bool {
    let (after, complete) = token_stream.after_transparent_groups(end, groups);
    complete
        && token_stream
            .token_ref_at(token_stream.after_newlines(after))
            .is_some_and(|token| {
                matches!(token.tag(), TokenTag::COMMA | TokenTag::CLOSE_PARENTHESIS)
            })
}

/// Classifies the token after an operand that may receive the expression's result expectation.
fn direct_operand_boundary(token_stream: &AstCursor<'_>, after: usize) -> Option<TokenTag> {
    let next = token_stream.after_newlines(after);
    let tag = token_stream
        .token_ref_at(next)
        .map_or(TokenTag::EOF, |token| token.tag());
    // Preserve a closing delimiter through layout, including a final map value's `]`.
    if next != after
        && !matches!(tag, TokenTag::CLOSE_PARENTHESIS | TokenTag::TEMPLATE_CLOSE)
        && !next_line_continues_expression(token_stream, next)
    {
        return Some(TokenTag::NEWLINE);
    }

    (!typed_suffix_follows(token_stream, next - token_stream.position())
        && !tag.is_binary_expression_operator())
    .then_some(tag)
}

/// A leading generic call supplies the receiving site only through transparent groups and
/// handling suffixes. Lookahead does not consume them: the operand parser owns their validation.
pub(crate) fn generic_call_receiver_boundary(
    token_stream: &AstCursor<'_>,
    mut enclosing_groups: usize,
    mut can_propagate: bool,
) -> Option<(TokenTag, bool)> {
    let mut position = token_stream.position();
    let mut propagates_option = false;
    loop {
        if enclosing_groups != 0 {
            position = token_stream.after_newlines(position);
        }
        if can_propagate
            && token_stream.token_ref_at(position).map(|token| token.tag()) == Some(TokenTag::BANG)
        {
            can_propagate = false;
            position += 1;
        }
        if !propagates_option
            && token_stream.token_ref_at(position).map(|token| token.tag())
                == Some(TokenTag::QUESTION_MARK)
        {
            propagates_option = true;
            can_propagate = false;
            position += 1;
        }

        if enclosing_groups == 0 {
            return direct_operand_boundary(token_stream, position)
                .map(|tag| (tag, propagates_option));
        }
        let (after, complete) = token_stream.after_transparent_groups(position, 1);
        if !complete {
            return None;
        }
        position = after;
        enclosing_groups -= 1;
    }
}

// A group passes its receiving hint inward only if the result isn't used as a postfix base.
fn bracket_has_typed_suffix(
    token_stream: &AstCursor<'_>,
    bracket_close: usize,
    group_depth: usize,
) -> bool {
    let (after, _) = token_stream.after_transparent_groups(bracket_close + 1, group_depth);
    typed_suffix_follows(token_stream, after - token_stream.position())
}

/// Rejects an operand that follows a completed value template.
///
/// WHAT: a template operand ends the expression, so an adjacent operand or template is a second
///       value with a missing operator, unless that adjacent template is itself malformed.
/// WHY: the adjacent template is parsed once so its own diagnostic wins; a successful parse
///      proves a second value operand and reports the missing operator at its opener.
fn reject_operand_after_value_template(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    state: &mut ExpressionDispatchState<'_>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<(), ExpressionParseError> {
    if token_stream.current_tag() == TokenTag::VARIADIC {
        return Err(misplaced_spread_error(token_stream).into());
    }
    // A directive operand owns one value. Its boundary names the extra operand itself, so this
    // shared check stays silent and leaves the token for that parser.
    if state.stop_at_adjacent_operand {
        return Ok(());
    }

    let second_operand_start = Some(token_stream.current_span());

    let starts_bracket = token_stream.current_tag() == TokenTag::TEMPLATE_HEAD;
    if starts_bracket
        && let head = classify_value_bracket(
            token_stream,
            string_table,
            TemplateHeadLookup {
                context,
                expression_builder: state.expression_builder,
                const_values: state.const_values,
                path_fork,
                environment: type_interner.environment(),
            },
        )?
        && head.uses_template_construction()
    {
        parse_template_expression(
            token_stream,
            context,
            type_interner,
            state.expression_builder,
            state.const_values,
            state.consume_closing_parenthesis,
            state.value_mode,
            TemplateReceivingEvidence {
                classified_head: Some((&head).into()),
                ..TemplateReceivingEvidence::from_parse_hints(
                    state
                        .construction_receiver
                        .map_or(*state.expected_type, ExpectedType::Known),
                    *state.cast_target_context,
                    type_interner.environment(),
                )
            },
            string_table,
            path_fork,
        )?;
    }

    if token_stream.current_tag().is_operand_start() || starts_bracket {
        return Err(token_lexical::invalid_expression(
            InvalidExpressionReason::ExpectedOperatorBeforeExpression,
            second_operand_start,
        )
        .into());
    }

    Ok(())
}

#[allow(
    clippy::too_many_arguments,
    reason = "suffix dispatch keeps the token stream, scope, mutable interner/string/rpn/path state, catch policy, and the postfix expression as separate borrows"
)]
fn push_expression_after_suffixes(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    expression: &mut Vec<ExpressionRpnItem>,
    allow_boundary_catch: bool,
    expression_after_postfix: OwnedExpr,
    path_fork: &mut PathInternerFork,
) -> Result<(), ExpressionParseError> {
    // ----------------------------
    //  Common mistake: `!=`
    // ----------------------------
    // Detect `!=` (Bang + Assign) before treating `!` as a result-handling suffix. The recogniser
    // also proves both tokens are adjacent in the source, so a spaced `! =` falls through to the
    // suffix rules below.
    if token_stream.position() < token_stream.length()
        && token_stream.current_tag() == TokenTag::BANG
        && let Some(error) = c_family_operator_mistake_at(token_stream, token_stream.position())
    {
        return Err(error.into());
    }

    // ----------------------------
    //  Fallible handling suffix
    // ----------------------------
    let expression_after_fallible = if token_stream.position() < token_stream.length()
        && (token_stream.current_tag() == TokenTag::BANG
            || (token_stream.current_tag() == TokenTag::SYMBOL
                && token_stream.peek_next_tag() == Some(TokenTag::BANG)))
    {
        let value_required = !expression_builder
            .view_owned(expression_after_postfix)?
            .success_types()
            .is_empty();
        parse_fallible_handling_suffix_for_expression(
            token_stream,
            context,
            type_interner,
            expression_builder,
            const_values,
            expression_after_postfix,
            value_required,
            allow_boundary_catch
                && expression.is_empty()
                && fallible_catch_allowed_in_context(context),
            string_table,
            path_fork,
        )?
    } else {
        expression_after_postfix
    };

    // ----------------------------
    //  Option propagation suffix
    // ----------------------------
    let expression_after_option_propagation = if token_stream.position() < token_stream.length()
        && token_stream.current_tag() == TokenTag::QUESTION_MARK
    {
        parse_option_propagation_suffix_for_expression(
            token_stream,
            context,
            type_interner,
            expression_builder,
            expression_after_fallible,
        )?
    } else {
        expression_after_fallible
    };

    expression.push(ExpressionRpnItem::Operand(
        expression_after_option_propagation.id(),
    ));
    Ok(())
}

#[allow(
    clippy::too_many_arguments,
    reason = "operand dispatch keeps the token stream, scope, mutable interner/string/rpn/path state, catch policy, and the operand expression as separate borrows"
)]
pub(super) fn push_expression_operand(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    expression: &mut Vec<ExpressionRpnItem>,
    allow_boundary_catch: bool,
    result_context: GenericCallExpectedContext<'_>,
    operand: OwnedExpr,
    path_fork: &mut PathInternerFork,
) -> Result<(), ExpressionParseError> {
    let wrapper_span = expression_builder.view_owned(operand)?.span();
    push_expression_operand_with_span(
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        expression,
        allow_boundary_catch,
        ExpressionOperandInput {
            result_context,
            operand,
            wrapper_span,
            stored_template_use: StoredTemplateUse::ORDINARY,
        },
        path_fork,
    )
}
/// Push an expression operand while preserving a distinct wrapper span for suffix parsing.
///
/// WHAT: keeps postfix/fallible/option handling on the existing dispatch path without requiring
/// callers to construct `NodeKind::ExpressionStatement` themselves.
/// WHY: constant references may carry declaration-origin expression spans, but diagnostics
/// for suffixes and const-record misuse should still point at the source use site.
#[allow(
    clippy::too_many_arguments,
    reason = "operand dispatch keeps the token stream, scope, mutable interner/string/rpn/path state, catch policy, and the spanned operand input as separate borrows"
)]
pub(super) fn push_expression_operand_with_span(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    expression: &mut Vec<ExpressionRpnItem>,
    allow_boundary_catch: bool,
    operand_input: ExpressionOperandInput<'_>,
    path_fork: &mut PathInternerFork,
) -> Result<(), ExpressionParseError> {
    expression_builder.view_owned(operand_input.operand)?;
    let expression_after_postfix = if token_stream.position() < token_stream.length()
        && token_stream.current_tag() == TokenTag::DOT
    {
        parse_postfix_chain_expression(
            token_stream,
            operand_input.operand,
            operand_input.wrapper_span,
            PostfixChainAccess::shared()
                .with_result(operand_input.result_context, expression.len()),
            allow_boundary_catch,
            operand_input.stored_template_use,
            context,
            type_interner,
            expression_builder,
            const_values,
            string_table,
            path_fork,
        )?
    } else {
        ParsedPostfixExpression::Value(operand_input.operand)
    };

    push_parsed_postfix_operand(
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        expression,
        allow_boundary_catch,
        expression_after_postfix,
        path_fork,
    )
}

#[allow(
    clippy::too_many_arguments,
    reason = "a resumed postfix chain rejoins the ordinary operand and suffix path"
)]
fn push_parsed_postfix_operand(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    expression: &mut Vec<ExpressionRpnItem>,
    allow_boundary_catch: bool,
    expression_after_postfix: ParsedPostfixExpression,
    path_fork: &mut PathInternerFork,
) -> Result<(), ExpressionParseError> {
    // A retained receiver call takes its authored operand position as one pending item; the
    // enclosing fragment either completes where it was parsed (when its own receiving boundary
    // can) or defers to the body root with this item in place, so the call resumes exactly once.
    let expression_after_postfix = match expression_after_postfix {
        ParsedPostfixExpression::Value(value) => value,
        // A Never method call has no value: it occupies one operand position so the statement
        // owner can lift it into `NeverCall`, while every value owner rejects it at evaluation.
        ParsedPostfixExpression::Terminating(never_call) => {
            expression.push(ExpressionRpnItem::NeverCall(never_call));
            return Ok(());
        }
        ParsedPostfixExpression::RetainedOperand(item) => {
            expression.push(item);
            return Ok(());
        }
    };

    push_expression_after_suffixes(
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        expression,
        allow_boundary_catch,
        expression_after_postfix,
        path_fork,
    )
}

/// Pushes a unary operator item onto the expression stack when the current token
/// is `Negative` or `Not`. Returns `true` when an operator was consumed.
fn parse_unary_operator(
    token_stream: &AstCursor,
    _context: &ScopeContext,
    expression: &mut Vec<ExpressionRpnItem>,
    next_number_negative: &mut bool,
) -> bool {
    match token_stream.current_tag() {
        TokenTag::NEGATIVE => {
            if token_stream.peek_next_tag() == Some(TokenTag::NUMERIC_LITERAL) {
                *next_number_negative = true;
            } else {
                push_operator_item(
                    expression,
                    Some(token_stream.current_span()),
                    Operator::Negate,
                );
            }
            true
        }
        TokenTag::NOT => {
            push_operator_item(expression, Some(token_stream.current_span()), Operator::Not);
            true
        }
        _ => false,
    }
}

/// Pushes one authored operator item onto the expression stack.
///
/// WHAT: records whether an operand directly precedes the operator in its expression frame.
/// WHY: operators are pushed in authored order, before shunting-yard ordering loses the
///      difference between `1 +` and `(* 1)`. Expression result typing reports the operand side
///      the author omitted from this fact, not from the postfix pop order.
fn push_operator_item(
    expression: &mut Vec<ExpressionRpnItem>,
    span: Option<SourceSpan>,
    operator: Operator,
) {
    let preceded_by_operand = expression
        .last()
        .is_some_and(ExpressionRpnItem::is_operand_shape);
    expression.push(ExpressionRpnItem::Operator {
        operator,
        span,
        preceded_by_operand,
    });
}

/// Convenience for the common match arm that pushes a binary operator and advances.
fn advance_with_operator(
    expression: &mut Vec<ExpressionRpnItem>,
    token_stream: &AstCursor,
    operator: Operator,
) -> ExpressionTokenStep {
    let span = Some(token_stream.current_span());
    push_operator_item(expression, span, operator);
    ExpressionTokenStep::Advance
}

pub(super) fn dispatch_expression_token(
    token: TokenTag,
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    state: &mut ExpressionDispatchState<'_>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<ExpressionTokenStep, ExpressionParseError> {
    if let Some(DirectiveFrame::RetainedPostfix(frame)) =
        context.directive_frame_if(|frame| matches!(frame, DirectiveFrame::RetainedPostfix(_)))
    {
        resume_retained_operand_member_access(
            token_stream,
            state.expression,
            *frame,
            Some(RetainedPostfixResultReceiver {
                expected_context: state.generic_call_expected_context,
                enclosing_groups: state.group_frames.len(),
            }),
            context,
            type_interner,
            state.expression_builder,
            state.const_values,
            string_table,
            path_fork,
        )?;
        return Ok(ExpressionTokenStep::Continue);
    }
    if let Some(DirectiveFrame::Postfix {
        position,
        receiver,
        span,
        access,
        usage,
    }) = context.directive_frame_if(|frame| matches!(frame, DirectiveFrame::Postfix { .. }))
    {
        token_stream.set_position(position)?;
        let operand = state.expression_builder.own(receiver);
        let mutable_receiver = access.mode == ReceiverAccessMode::Mutable;
        let postfix = parse_postfix_chain_expression(
            token_stream,
            operand,
            span,
            access,
            state.allow_boundary_catch,
            usage,
            context,
            type_interner,
            state.expression_builder,
            state.const_values,
            string_table,
            path_fork,
        )?;
        if mutable_receiver && let ParsedPostfixExpression::Terminating(never_call) = &postfix {
            return Err(never_call.used_as_value_diagnostic().into());
        }
        push_parsed_postfix_operand(
            token_stream,
            context,
            type_interner,
            state.expression_builder,
            state.const_values,
            string_table,
            state.expression,
            state.allow_boundary_catch,
            postfix,
            path_fork,
        )?;
        return Ok(ExpressionTokenStep::Continue);
    }
    // Reject definite adjacency before semantic name, call or constructor parsing.
    if token.is_operand_start() && token != TokenTag::TEMPLATE_HEAD {
        reject_adjacent_operand(state.expression, Some(token_stream.current_span()))?;
    }

    if token == TokenTag::DOUBLE_COLON {
        reject_adjacent_operand(state.expression, Some(token_stream.current_span()))?;
        let receiver = custom_receiver(state, type_interner).ok_or_else(||
            choices_control_flow::invalid_choice_variant(
                crate::compiler_frontend::compiler_messages::InvalidChoiceVariantReason::UnreceivedVariant,
                None, None, vec![], Some(token_stream.current_span()),
            ))?;
        return dispatch_received_constructor(
            token_stream,
            context,
            type_interner,
            state,
            string_table,
            path_fork,
            receiver,
        );
    }
    // Opening a group only pushes a marker and a frame, so it never recurses.
    if token == TokenTag::OPEN_PARENTHESIS {
        return dispatch_parenthesized_expression(
            token_stream,
            context,
            type_interner,
            state,
            string_table,
            path_fork,
        );
    }

    dispatch_non_group_expression_token(
        token,
        token_stream,
        context,
        type_interner,
        state,
        string_table,
        path_fork,
    )
}

#[inline(never)]
fn dispatch_non_group_expression_token(
    token: TokenTag,
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    state: &mut ExpressionDispatchState<'_>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<ExpressionTokenStep, ExpressionParseError> {
    let expression_builder = &mut *state.expression_builder;
    let const_values = &mut *state.const_values;
    // This state machine is intentionally flat: each token either appends one AST node, advances
    // past a nested parse, or signals the caller that the surrounding grammar owns the delimiter.
    if token.is_binary_expression_operator() {
        let operator = match token {
            TokenTag::ADD => Operator::Add,
            TokenTag::SUBTRACT => Operator::Subtract,
            TokenTag::MULTIPLY => Operator::Multiply,
            TokenTag::DIVIDE => Operator::Divide,
            TokenTag::INT_DIVIDE => Operator::IntDivide,
            TokenTag::EXPONENT => Operator::Exponent,
            TokenTag::MODULUS => Operator::Modulus,
            TokenTag::LESS_THAN => Operator::LessThan,
            TokenTag::LESS_THAN_OR_EQUAL => Operator::LessThanOrEqual,
            TokenTag::GREATER_THAN => Operator::GreaterThan,
            TokenTag::GREATER_THAN_OR_EQUAL => Operator::GreaterThanOrEqual,
            TokenTag::AND => Operator::And,
            TokenTag::OR => Operator::Or,
            TokenTag::EXCLUSIVE_RANGE => Operator::Range,
            TokenTag::IS if token_stream.peek_next_tag() == Some(TokenTag::NOT) => {
                token_stream.advance();
                Operator::NotEqual
            }
            TokenTag::IS => Operator::Equality,
            _ => {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    format!("binary expression token {token:?} has no operation mapping"),
                )
                .into());
            }
        };
        return Ok(advance_with_operator(
            state.expression,
            token_stream,
            operator,
        ));
    }

    match token {
        // Recovery selects the completed ordinary expression, never the last primary.
        TokenTag::CATCH => {
            if !state.allow_boundary_catch || !fallible_catch_allowed_in_context(context) {
                return Err(choices_control_flow::invalid_fallible_handling(
                    InvalidFallibleHandlingReason::CatchOutsideBoundary,
                    Some(token_stream.current_span()),
                )
                .into());
            }
            if frame_is_empty(state.expression, state.group_frames) {
                return Err(unexpected_token_at_current(token_stream, token, string_table)?.into());
            }
            Ok(ExpressionTokenStep::Break)
        }

        TokenTag::CHANNEL_RECEIVE | TokenTag::CHANNEL_SEND
            if token == TokenTag::CHANNEL_RECEIVE
                || !frame_is_empty(state.expression, state.group_frames) =>
        {
            Err(
                crate::compiler_frontend::ast::statements::channels::channel_operation(
                    token_stream,
                    false,
                ),
            )
        }
        TokenTag::OPEN_CURLY if !frame_is_empty(state.expression, state.group_frames) => {
            Ok(ExpressionTokenStep::Break)
        }
        TokenTag::CLOSE_CURLY
        | TokenTag::CASE
        | TokenTag::WHEN
        | TokenTag::COMMA
        | TokenTag::EOF
        | TokenTag::TEMPLATE_CLOSE
        | TokenTag::ARROW
        | TokenTag::START_TEMPLATE_BODY
        | TokenTag::COLON
        | TokenTag::ELSE
        | TokenTag::END => dispatch_delimiter_token(token, token_stream, state, string_table),

        TokenTag::CLOSE_PARENTHESIS => {
            dispatch_close_parenthesis(token, token_stream, state, string_table)
        }

        tag if tag.is_builtin_scalar_type_name() => {
            if token_stream.peek_next_tag() == Some(TokenTag::OPEN_PARENTHESIS) {
                let cast_name = builtin_scalar_type_name_for_tag(token)
                    .map(|spelling| string_table.intern(spelling));
                return Err(calls_data::invalid_builtin_call(
                    InvalidBuiltinCallReason::ScalarTypeCalledAsFunction,
                    cast_name,
                    Some(token_stream.current_span()),
                )
                .into());
            }

            if let Some(error) = check_expression_common_mistake(
                token_stream,
                frame_is_empty(state.expression, state.group_frames),
            ) {
                return Err(error.into());
            }

            Err(unexpected_token_at_current(token_stream, token, string_table)?.into())
        }

        TokenTag::NEWLINE => Ok(dispatch_newline(token_stream, state)),

        TokenTag::SYMBOL | TokenTag::THIS => {
            let receiver = constructor_receiver(state);
            parse_identifier_or_call(
                token_stream,
                context,
                type_interner,
                state.expression_builder,
                state.const_values,
                state.expression,
                state.allow_boundary_catch,
                state.generic_call_expected_context,
                receiver,
                state.stored_template_use,
                string_table,
                path_fork,
            )?;
            Ok(ExpressionTokenStep::Continue)
        }

        TokenTag::MUTABLE => {
            parse_mutable_receiver_expression(
                token_stream,
                context,
                type_interner,
                expression_builder,
                const_values,
                state.expression,
                state.allow_boundary_catch,
                RetainedPostfixResultReceiver {
                    expected_context: state.generic_call_expected_context,
                    enclosing_groups: state.group_frames.len(),
                },
                string_table,
                path_fork,
            )?;
            Ok(ExpressionTokenStep::Continue)
        }

        TokenTag::NUMERIC_LITERAL
        | TokenTag::STRING_SLICE_LITERAL
        | TokenTag::BOOL_LITERAL
        | TokenTag::CHAR_LITERAL
        | TokenTag::NONE_LITERAL => {
            let mut literal_expected;
            let expected_type = if token_stream.current_tag() == TokenTag::NONE_LITERAL
                && let Some(OrderedLiteralContext::Ready(receiver)) = state.ordered_literal_receiver
                && let Some(type_id) = receiver.optional_literal_target(type_interner.environment())
            {
                // `none` needs an optional receiver; the entire operand may still splice.
                literal_expected = ExpectedType::Known(type_id);
                &mut literal_expected
            } else {
                &mut *state.expected_type
            };
            if matches!(
                token,
                TokenTag::NONE_LITERAL | TokenTag::STRING_SLICE_LITERAL
            ) && matches!(
                state.generic_call_expected_context,
                GenericCallExpectedContext::WaitingField(_)
            ) && state.expression.len() == state.group_frames.len()
                && waiting_field_ends_argument(
                    token_stream,
                    token_stream.position() + 1,
                    state.group_frames.len(),
                )
            {
                state
                    .expression
                    .push(ExpressionRpnItem::PendingNumericExpression {
                        expression: Box::new(DeferredExpression::WaitingFieldLiteral(
                            if token == TokenTag::NONE_LITERAL {
                                WaitingFieldLiteral::Absent
                            } else {
                                WaitingFieldLiteral::Quoted(
                                    super::parse_expression_literals::quoted_text(
                                        token_stream,
                                        string_table,
                                    )?,
                                )
                            },
                        )),
                        span: Some(token_stream.current_span()),
                    });
                return Ok(ExpressionTokenStep::Advance);
            }
            let mut literal_state = LiteralParseState {
                expected_type,
                construction_receiver: state.construction_receiver,
                value_mode: state.value_mode,
                expression: state.expression,
                next_number_negative: state.next_number_negative,
                allow_boundary_catch: state.allow_boundary_catch,
            };
            parse_literal_expression(
                token_stream,
                context,
                type_interner,
                expression_builder,
                const_values,
                &mut literal_state,
                string_table,
                path_fork,
            )?;
            Ok(ExpressionTokenStep::Continue)
        }

        TokenTag::PATH => {
            let path_span = Some(token_stream.current_span());
            let path_syntax = token_stream
                .current()
                .and_then(|token| token.path_syntax_id())
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "path token had no payload",
                    )
                })?;
            token_stream.current_path_syntax()?.ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "path token had no validated syntax row",
                )
            })?;
            // A prepared expression-qualified occurrence consumes its path and selected symbol
            // here. Every other value-position path keeps the ordinary file-value lane.
            let receiver = constructor_receiver(state);
            let expression_builder = &mut *state.expression_builder;
            let const_values = &mut *state.const_values;
            if try_parse_qualified_reference_primary(
                path_syntax,
                token_stream,
                context,
                type_interner,
                expression_builder,
                const_values,
                state.expression,
                state.allow_boundary_catch,
                state.generic_call_expected_context,
                receiver,
                state.stored_template_use,
                string_table,
                path_fork,
            )? {
                return Ok(ExpressionTokenStep::Continue);
            }
            if generated_link_has_computed_key(token_stream, path_syntax)? {
                let link = parse_computed_generated_link(
                    path_syntax,
                    token_stream,
                    context,
                    type_interner,
                    expression_builder,
                    const_values,
                    state.value_mode,
                    string_table,
                    path_fork,
                )?;
                push_expression_operand_with_span(
                    token_stream,
                    context,
                    type_interner,
                    expression_builder,
                    const_values,
                    string_table,
                    state.expression,
                    state.allow_boundary_catch,
                    ExpressionOperandInput {
                        stored_template_use: state.stored_template_use,
                        result_context: state.generic_call_expected_context,
                        operand: link,
                        wrapper_span: path_span,
                    },
                    path_fork,
                )?;
                return Ok(ExpressionTokenStep::Continue);
            }
            let operand = resolve_file_value(
                path_syntax,
                token_stream,
                context,
                type_interner.environment_mut_for_derived_types(),
                expression_builder,
                const_values,
                state.value_mode,
                state.stored_template_use,
                string_table,
                path_fork,
            )?;
            token_stream.advance();
            push_expression_operand_with_span(
                token_stream,
                context,
                type_interner,
                expression_builder,
                const_values,
                string_table,
                state.expression,
                state.allow_boundary_catch,
                ExpressionOperandInput {
                    stored_template_use: state.stored_template_use,
                    result_context: state.generic_call_expected_context,
                    operand,
                    wrapper_span: path_span,
                },
                path_fork,
            )?;
            Ok(ExpressionTokenStep::Continue)
        }

        TokenTag::TEMPLATE_HEAD => {
            let head = classify_value_bracket(
                token_stream,
                string_table,
                TemplateHeadLookup {
                    context,
                    expression_builder,
                    const_values,
                    path_fork,
                    environment: type_interner.environment(),
                },
            )?;
            let opening = Some(token_stream.current_span());
            // Only a whole slot head receives the empty body-slot rule. An
            // inner literal still needs a peer or annotation to choose its rank.
            let (ordered, empty_slot) = match (
                state
                    .ordered_literal_receiver
                    .filter(OrderedLiteralContext::accepts_bracket),
                head.closing_position,
            ) {
                (Some(OrderedLiteralContext::Ready(receiver)), Some(close))
                    if head.is_empty
                        && head.map_arrow.is_none()
                        && state
                            .stored_template_use
                            .at_operand_boundary(token_stream, close + 1)
                            == StoredTemplateUse::TEMPLATE_HEAD =>
                {
                    (
                        None,
                        Some(receiver.empty_collection_target(type_interner.environment())),
                    )
                }
                (Some(receiver), Some(close))
                    if bracket_supplies_ordered_contribution(token_stream, close) =>
                {
                    (Some(receiver), None)
                }
                _ => (None, None),
            };
            if !head.uses_template_construction() {
                reject_adjacent_operand(state.expression, opening)?;
                // Only group markers may precede the literal. Keep its construction
                // hint local so the argument's numeric and cast contexts stay separate.
                let groups = state.group_frames.len();
                let mut expected = ExpectedType::Infer;
                if let Some(receiver) = empty_slot {
                    expected = ExpectedType::Known(receiver);
                } else if state.expression.len() == groups
                    && let Some(receiver) = state
                        .construction_receiver
                        .or(state.expected_type.known_type_id())
                    && let Some(close) = head.closing_position
                    && bracket_ends_expression(token_stream, close, groups)
                {
                    expected = ExpectedType::Known(receiver);
                }
                // Only the whole field literal can receive the application when its call wakes.
                let waiting_field = if let GenericCallExpectedContext::WaitingField(field) =
                    state.generic_call_expected_context
                    && expected == ExpectedType::Infer
                    && ordered.is_none()
                    && state.expression.len() == groups
                    && head.closing_position.is_some_and(|close| {
                        waiting_field_ends_argument(token_stream, close + 1, groups)
                    }) {
                    expected = ExpectedType::Known(field);
                    true
                } else {
                    false
                };
                let literal = parse_bracket_literal(
                    ExpressionParseResources {
                        token_stream,
                        scope_context: context,
                        type_interner,
                        expression_builder,
                        const_values,
                        expected_type: &mut expected,
                        cast_target_context: state.cast_target_context,
                        value_mode: state.value_mode,
                        string_table,
                        path_fork,
                    },
                    &head,
                    state.mismatch_context,
                    state.numeric_retention,
                    ordered,
                    waiting_field,
                )?;
                token_stream.advance();
                let expression = match literal {
                    BracketLiteral::Ready(value) => {
                        push_expression_operand_with_span(
                            token_stream,
                            context,
                            type_interner,
                            expression_builder,
                            const_values,
                            string_table,
                            state.expression,
                            state.allow_boundary_catch,
                            ExpressionOperandInput {
                                operand: value,
                                wrapper_span: opening,
                                stored_template_use: state.stored_template_use,
                                result_context: state.generic_call_expected_context,
                            },
                            path_fork,
                        )?;
                        return Ok(ExpressionTokenStep::Continue);
                    }
                    BracketLiteral::Retained(expression) => expression,
                    BracketLiteral::Incomplete(literal) if waiting_field => {
                        DeferredExpression::WaitingFieldLiteral(WaitingFieldLiteral::Bracket(
                            Box::new(literal),
                        ))
                    }
                    BracketLiteral::Incomplete(literal) => {
                        literal.into_ordered_splice(state.mismatch_context, *state.value_mode)?
                    }
                };
                state
                    .expression
                    .push(ExpressionRpnItem::PendingNumericExpression {
                        expression: Box::new(expression),
                        span: opening,
                    });
                return Ok(ExpressionTokenStep::Continue);
            }

            let spread = head.head_spread.is_some();
            let is_postfix_base = spread
                && head.closing_position.is_some_and(|close| {
                    bracket_has_typed_suffix(token_stream, close, state.group_frames.len())
                });
            let ordered_spread_receiver = if spread { ordered } else { None };
            let head_construction = state.head_construction.filter(|_| {
                state.structural_insert.is_some()
                    || head.closing_position.is_some_and(|close| {
                        state
                            .stored_template_use
                            .at_operand_boundary(token_stream, close + 1)
                            == StoredTemplateUse::TEMPLATE_HEAD
                    })
            });
            let ordered_head = head_construction
                .filter(|head| state.structural_insert.is_none() && head.slot_intake().is_none());
            let head_output = ordered_head
                .and_then(|head| head.output())
                .filter(|output| output.is_ordered());
            let lookup = TemplateHeadLookup {
                context,
                expression_builder,
                const_values,
                path_fork,
                environment: type_interner.environment(),
            };
            let head_hint = ordered_head
                .and_then(|head| head.output_hint())
                .filter(|output| output.is_ordered());
            let owns_ordered_operand_output = if ordered.is_none() && head_hint.is_none() {
                false
            } else if let Some(body_start) = head.body_start {
                head_opens_own_receiver(
                    token_stream,
                    token_stream.position(),
                    body_start - 1,
                    string_table,
                    lookup,
                )?
            } else {
                head.applies_wrapper
            };
            let independent =
                is_postfix_base || ordered_spread_receiver.is_some() || owns_ordered_operand_output;
            // A routed argument and an application of a pending head own
            // their own receiver. Neither can borrow this operand draft.
            let inline_receiver = if !independent
                && let Some(output) = head_hint
                && let Some(member) =
                    collection_receiver_output(*state.expected_type, lookup.environment)
                && let (Some(start), Some(close)) = (head.body_start, head.closing_position)
                && let Some(evidence) = body_receiver_evidence(token_stream, start, close)?
            {
                Some((output, member, evidence))
            } else {
                None
            };
            let receiving_hints = if independent {
                // An application establishes its own output before store or splice.
                TemplateReceivingEvidence::infer()
            } else if let Some((output, member, evidence)) = inline_receiver {
                match evidence {
                    BodyReceiverEvidence::Direct => TemplateReceivingEvidence::known(
                        output
                            .unbounded(type_interner.environment_mut_for_derived_types())
                            .result_type(),
                    ),
                    BodyReceiverEvidence::Conditional => TemplateReceivingEvidence {
                        pending_member: Some(member),
                        ..TemplateReceivingEvidence::infer()
                    },
                }
            } else {
                TemplateReceivingEvidence::from_parse_hints(
                    state
                        .construction_receiver
                        .map_or(*state.expected_type, ExpectedType::Known),
                    *state.cast_target_context,
                    type_interner.environment(),
                )
            };
            let receiving = TemplateReceivingEvidence {
                classified_head: Some((&head).into()),
                annotated_constant_body: head.body_colon.is_some()
                    && head.closing_position.is_some_and(|close| {
                        state
                            .stored_template_use
                            .is_annotated_initializer_operand(token_stream, close + 1)
                    }),
                retain_inferred_output: true,
                enclosing_output: if receiving_hints.pending_member.is_some() {
                    head_hint
                } else {
                    head_output
                },
                head_declarations: head_construction.and_then(|head| {
                    if state.structural_insert.is_some() {
                        head.child_declarations()
                    } else {
                        HeadDeclarations::for_head(head)
                    }
                }),
                ordered_spread_receiver,
                slot_intake: state
                    .structural_insert
                    .and_then(|(_, cursor)| cursor.cloned()),
                structural_insert: state.structural_insert.map(|(insert, _)| insert),
                ..receiving_hints
            };
            // An active group owns `)` and closes before the enclosing suffix is dispatched.
            let ordinary_operand = spread || !state.group_frames.is_empty();
            let parsed_template = parse_template_expression(
                token_stream,
                context,
                type_interner,
                expression_builder,
                const_values,
                !ordinary_operand && state.consume_closing_parenthesis,
                state.value_mode,
                receiving,
                string_table,
                path_fork,
            );
            if let Ok(expression) = &parsed_template {
                state
                    .stored_template_use
                    .at_completed_operand(token_stream)
                    .validate_expression(
                        expression.id(),
                        context,
                        expression_builder,
                        const_values,
                        opening,
                    )?;
            }
            let parsed_template = match parsed_template {
                result @ (Ok(_) | Err(ExpressionParseError::NumericDeferral(_))) => result,
                Err(error) => return Err(error),
            };
            reject_adjacent_operand(state.expression, opening)?;
            let continues = ordinary_operand
                || token_stream.current_tag() == TokenTag::CATCH
                || token_stream.current_tag() == TokenTag::BANG
                    && matches!(
                        &parsed_template,
                        Err(ExpressionParseError::NumericDeferral(_))
                    );
            if !continues {
                reject_operand_after_value_template(
                    token_stream,
                    context,
                    type_interner,
                    state,
                    string_table,
                    path_fork,
                )?;
                return Ok(ExpressionTokenStep::Return(parsed_template?));
            }
            if inline_receiver.is_some() {
                // A complete grouped or spread wrapper takes the expression
                // path. The enclosing head checks it, not the member coercion.
                let root = state
                    .group_frames
                    .first_mut()
                    .map_or(&mut *state.expected_type, |group| {
                        &mut group.parent_expected_type
                    });
                *root = ExpectedType::Infer;
            }
            let template_expression = match parsed_template {
                Err(ExpressionParseError::NumericDeferral(deferred)) => {
                    state.expression.extend(deferred.items);
                    return Ok(ExpressionTokenStep::Continue);
                }
                result => result?,
            };
            push_expression_operand_with_span(
                token_stream,
                context,
                type_interner,
                expression_builder,
                const_values,
                string_table,
                state.expression,
                state.allow_boundary_catch,
                ExpressionOperandInput {
                    operand: template_expression,
                    wrapper_span: opening,
                    stored_template_use: state.stored_template_use,
                    result_context: state.generic_call_expected_context,
                },
                path_fork,
            )?;
            Ok(ExpressionTokenStep::Continue)
        }

        TokenTag::COPY => {
            let copy_span = Some(token_stream.current_span());
            let resumed = context
                .directive_frame_if(|frame| matches!(frame, DirectiveFrame::CopyPlace { .. }));
            token_stream.advance();

            let parsed_place = if let Some(DirectiveFrame::CopyPlace {
                receiver,
                receiver_span,
            }) = resumed
            {
                let parsed = match parse_postfix_chain_expression(
                    token_stream,
                    expression_builder.own(receiver),
                    receiver_span,
                    PostfixChainAccess::copy_place(),
                    false,
                    StoredTemplateUse::ORDINARY,
                    context,
                    type_interner,
                    expression_builder,
                    const_values,
                    string_table,
                    path_fork,
                ) {
                    Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                        wait.frames.push(DirectiveFrame::CopyPlace {
                            receiver,
                            receiver_span,
                        });
                        return Err(ExpressionParseError::DirectiveOperand(wait));
                    }
                    result => result?,
                };
                copied_place_from_chain(parsed, expression_builder)?
            } else {
                parse_copy_place_expression(
                    token_stream,
                    context,
                    type_interner,
                    expression_builder,
                    const_values,
                    string_table,
                    path_fork,
                )?
            };
            match parsed_place {
                ParsedCopyPlace::Ready { place, type_id } => {
                    if let Err(restriction) =
                        type_interner.environment().check_explicit_copy(type_id)
                    {
                        let reason = match restriction {
                            CopyRestriction::MissingCopyGuarantee => {
                                InvalidCopyTargetReason::GenericCopyNotGuaranteed
                            }
                            CopyRestriction::NonCopyableType => {
                                InvalidCopyTargetReason::NonCopyableType
                            }
                        };
                        return Err(calls_data::invalid_copy_target(reason, copy_span).into());
                    }
                    let copy_expression = expression_builder.copy_with_type_id(
                        place,
                        type_id,
                        copy_span,
                        *state.value_mode,
                    )?;

                    // Project before lowering so unselected compile-time fields stay folded.
                    let copy_expression = match project_explicit_const_record_field(
                        copy_expression,
                        context,
                        path_fork,
                        expression_builder,
                        const_values,
                    )? {
                        Some(projected) => {
                            let mut input = expression_builder
                                .view_owned(projected)?
                                .to_completed_input(expression_builder)?;
                            let authored = expression_builder.view_owned(copy_expression)?;
                            input.span = authored.span();
                            input.value_mode = authored.value_mode();
                            expression_builder.commit_replacement(input)?
                        }
                        None => copy_expression,
                    };

                    state
                        .expression
                        .push(ExpressionRpnItem::Operand(copy_expression.id()));
                }

                ParsedCopyPlace::PendingNumeric { binding, span } => {
                    // Retain the authored `copy` of a pending numeric binding: body completion
                    // builds the value copy once the binding's single static type is selected.
                    push_pending_numeric_binding(context, state.expression, binding, span, true)?;
                }
            }

            Ok(ExpressionTokenStep::Continue)
        }

        TokenTag::IF => Err(choices_control_flow::invalid_control_flow_statement(
            InvalidControlFlowStatementReason::ValueBlockOutsideReceiver,
            Some(token_stream.current_span()),
        )
        .into()),

        TokenTag::ASSERT => Err(calls_data::invalid_builtin_call(
            InvalidBuiltinCallReason::ExpressionPositionNotAllowed,
            Some(string_table.intern("assert")),
            Some(token_stream.current_span()),
        )
        .into()),

        TokenTag::MUST | TokenTag::TRAIT_THIS => {
            let keyword = reserved_trait_keyword_or_dispatch_mismatch_for_tag(
                token_stream.current_tag(),
                CompilerStage::AstConstruction,
                "expression parsing",
            )?;

            Err(reserved_trait_keyword_error(keyword, Some(token_stream.current_span())).into())
        }

        TokenTag::CAST => parse_cast_expression(
            token,
            token_stream,
            context,
            type_interner,
            state,
            string_table,
            path_fork,
        ),

        // `not` is prefix-only. Accepting it after an operand would let postfix ordering negate
        // the value before it, and header capture relies on `not` always needing an operand.
        TokenTag::NOT
            if state
                .expression
                .last()
                .is_some_and(ExpressionRpnItem::is_operand_shape) =>
        {
            Err(token_lexical::invalid_expression(
                InvalidExpressionReason::NotAfterOperand,
                Some(token_stream.current_span()),
            )
            .into())
        }

        TokenTag::NEGATIVE | TokenTag::NOT => {
            let _ = parse_unary_operator(
                token_stream,
                context,
                state.expression,
                state.next_number_negative,
            );
            Ok(ExpressionTokenStep::Advance)
        }

        TokenTag::WILDCARD => {
            Err(unexpected_token_at_current(token_stream, token, string_table)?.into())
        }

        TokenTag::TYPE_PARAMETER_BRACKET => {
            // A complete operand precedes `|`: there is no binary `|` operator. Runtime
            // `||` is the C-family `or` mistake.
            if state
                .expression
                .last()
                .is_some_and(ExpressionRpnItem::is_operand_shape)
            {
                if !context.kind.is_constant_context()
                    && let Some(error) = check_expression_common_mistake(
                        token_stream,
                        frame_is_empty(state.expression, state.group_frames),
                    )
                {
                    return Err(error.into());
                }
                return Ok(ExpressionTokenStep::Break);
            }

            if let Some(error) = check_expression_common_mistake(
                token_stream,
                frame_is_empty(state.expression, state.group_frames),
            ) {
                return Err(error.into());
            }

            Err(unexpected_token_at_current(token_stream, token, string_table)?.into())
        }

        TokenTag::VARIADIC => Err(misplaced_spread_error(token_stream).into()),

        TokenTag::ADD_ASSIGN => {
            Err(unexpected_token_at_current(token_stream, token, string_table)?.into())
        }

        _ => {
            // A fragment that must defer to the body root keeps its authored continuation: an
            // authored `!`/`?` on a retained operand stays at its operand position (the suffix
            // cannot apply before the value exists, while the enclosing expression must keep
            // collecting its authored operators), and member access resolves against known
            // receiver structure or records its delayed scalar-member occurrence. Any other
            // continuation stops the fragment and the entry that raises the deferral records it.
            if items_contain_unresolvable_numeric(frame_items(state.expression, state.group_frames))
            {
                match token {
                    TokenTag::BANG
                        if token_stream.peek_next_tag() != Some(TokenTag::ASSIGN)
                            && last_item_is_retained_numeric_operand(frame_items(
                                state.expression,
                                state.group_frames,
                            ))? =>
                    {
                        // A `!` whose operand is exactly one retained call belongs to that call's
                        // declared failure: the shared fragment entry validates and consumes it
                        // against the call's own signature facts, and the call's completion builds
                        // the propagated value once, so the authored operators after the operand
                        // keep their positions instead of needing a carrier-typed value here.
                        if retain_operand_call_propagation(
                            token_stream,
                            &mut state.expression[..],
                            context,
                            type_interner,
                            expression_builder,
                            const_values,
                            string_table,
                            path_fork,
                            state.allow_boundary_catch,
                        )? {
                            return Ok(ExpressionTokenStep::Continue);
                        }
                        let span = Some(token_stream.current_span());
                        token_stream.advance();
                        retain_operand_handling_suffix(
                            state.expression,
                            DeferredExpressionSuffix::Propagate { span },
                            *state.expected_type,
                            state.value_mode,
                            expression_builder,
                        )?;
                        return Ok(ExpressionTokenStep::Continue);
                    }
                    TokenTag::QUESTION_MARK
                        if last_item_is_retained_numeric_operand(frame_items(
                            state.expression,
                            state.group_frames,
                        ))? =>
                    {
                        // `?` immediately followed by an authored catch is the completed path's
                        // recovery-conflict mistake; the suffix itself applies through the shared
                        // option-propagation constructor once the operand resolves.
                        if token_stream.peek_next_tag() == Some(TokenTag::CATCH) {
                            let conflict_span =
                                token_stream.span_at(token_stream.position().saturating_add(1));
                            return Err(choices_control_flow::invalid_fallible_handling(
                                InvalidFallibleHandlingReason::OptionPropagationCatchConflict,
                                conflict_span,
                            )
                            .into());
                        }
                        let span = Some(token_stream.current_span());
                        token_stream.advance();
                        retain_operand_handling_suffix(
                            state.expression,
                            DeferredExpressionSuffix::OptionalPropagate { span },
                            ExpectedType::Infer,
                            state.value_mode,
                            expression_builder,
                        )?;
                        return Ok(ExpressionTokenStep::Continue);
                    }
                    TokenTag::BANG if token_stream.peek_next_tag() != Some(TokenTag::ASSIGN) => {
                        return Ok(ExpressionTokenStep::Break);
                    }
                    TokenTag::QUESTION_MARK => return Ok(ExpressionTokenStep::Break),
                    TokenTag::DOT
                        if last_item_is_retained_numeric_operand(frame_items(
                            state.expression,
                            state.group_frames,
                        ))? =>
                    {
                        retain_pending_operand_member_access(
                            token_stream,
                            state.expression,
                            RetainedOperandInput {
                                chain_access: PostfixChainAccess::shared(),
                                value_mode: state.value_mode,
                                result_receiver: Some(RetainedPostfixResultReceiver {
                                    expected_context: state.generic_call_expected_context,
                                    enclosing_groups: state.group_frames.len(),
                                }),
                            },
                            context,
                            type_interner,
                            expression_builder,
                            const_values,
                            string_table,
                            path_fork,
                        )?;
                        return Ok(ExpressionTokenStep::Continue);
                    }
                    _ => {}
                }
            }

            if let Some(error) = check_expression_common_mistake(
                token_stream,
                frame_is_empty(state.expression, state.group_frames),
            ) {
                return Err(error.into());
            }

            Err(unexpected_token_at_current(token_stream, token, string_table)?.into())
        }
    }
}

// A group opens with one `GroupOpen` marker and a frame that saves the parent's inference state.
// Its items stay in the flat stream until the matching `)` closes the frame.
fn dispatch_parenthesized_expression(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    state: &mut ExpressionDispatchState<'_>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<ExpressionTokenStep, ExpressionParseError> {
    let parenthesized_kind = classify_parenthesized_expression(token_stream);
    if let ParenthesizedExpressionKind::DoubledEquals { operator_start } = parenthesized_kind {
        let diagnostic =
            c_family_operator_mistake_at(token_stream, operator_start).unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::AstConstruction,
                    "doubled-equals classification did not produce its operator diagnostic",
                )
            });
        return Err(diagnostic.into());
    }
    if !matches!(parenthesized_kind, ParenthesizedExpressionKind::Group) {
        return dispatch_parenthesized_record(
            token_stream,
            context,
            type_interner,
            state,
            string_table,
            path_fork,
        );
    }

    // A group is not a receiving boundary. Its items see the parent's expected type, with a
    // numeric literal widened to `Infer`, and the parent's state returns when the frame closes.
    state.group_frames.push(GroupFrame {
        open_index: state.expression.len(),
        opening_span: token_stream.current_span(),
        parent_expected_type: *state.expected_type,
        parent_cast_target_context: std::mem::replace(
            state.cast_target_context,
            CastTargetContext::None,
        ),
        parent_next_number_negative: std::mem::replace(state.next_number_negative, false),
        parent_stored_template_use: state.stored_template_use,
        child_unresolvable: false,
    });
    state
        .expression
        .push(ExpressionRpnItem::GroupOpen { anchor_span: None });
    *state.expected_type = grouped_evaluation_expected(*state.expected_type);
    Ok(ExpressionTokenStep::Advance)
}

/// Parse `@family::(key)` as a cast of its key.
///
/// The cast gives a computed key the folding rules of every other constant, including keys which
/// depend on the bindings of a compile-time loop or function.
#[allow(
    clippy::too_many_arguments,
    reason = "the path syntax and value mode are extra inputs beside the parser borrows"
)]
#[inline(never)]
fn parse_computed_generated_link(
    path_syntax: PathSyntaxId,
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    value_mode: &ValueMode,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<OwnedExpr, ExpressionParseError> {
    let services = context
        .shared
        .file_value_resolution
        .as_ref()
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "generated link reached AST without value services",
            )
        })?;
    let link = authored_generated_link(path_syntax, token_stream, services)?;
    let family = string_table.get_or_intern(link.family);
    let string = builtin_type_ids::STRING;
    token_stream.advance();
    token_stream.advance();
    let key = create_expression_with_trailing_newline_policy(
        ExpressionParseInput::without_boundary_catch(
            ExpressionParseResources {
                token_stream,
                scope_context: context,
                type_interner,
                expression_builder,
                const_values,
                expected_type: &mut ExpectedType::Known(string),
                cast_target_context: &mut CastTargetContext::None,
                value_mode: &ValueMode::ImmutableOwned,
                string_table,
                path_fork,
            },
            true,
        ),
    )?;
    let (key_type, key_span) = {
        let key = expression_builder.view_owned(key)?;
        (key.value_type_id()?, key.span())
    };
    if key_type != string {
        return Err(type_mismatch(string, key_type, TypeMismatchContext::General, key_span).into());
    }
    let cast = CastFacts {
        source_type_id: string,
        target_type_id: string,
        requires_optional_wrap_after_cast: false,
        evidence: ResolvedCastEvidence::Builtin {
            policy: BuiltinCastPolicyId::StringToGeneratedLink(family),
        },
        fallibility: BuiltinCastFallibility::Infallible,
        handling: CastHandling::Implicit,
        span: link.span,
    };
    // A runtime body reads an explicit constant as its value, as an operator operand does.
    let key = explicit_constant_operand(
        key,
        ExplicitConstantPayload::Text,
        context,
        path_fork,
        expression_builder,
        const_values,
    )?
    .unwrap_or(key);
    let cast = expression_builder.cast(key, cast, string)?;
    Ok(evaluate_expression(
        context,
        vec![ExpressionRpnItem::Operand(cast.id())],
        type_interner,
        expression_builder,
        const_values,
        &mut ExpectedType::Infer,
        TypeMismatchContext::General,
        value_mode,
        string_table,
        path_fork,
    )?)
}

/// A constructor can use the destination of the complete operand only. A
/// multi-return contract cannot select a nominal application by name.
fn constructor_receiver(state: &ExpressionDispatchState<'_>) -> Option<TypeId> {
    if state.expression.len() != state.group_frames.len() {
        return None;
    }
    state
        .construction_receiver
        .or(state.expected_type.known_type_id())
        // A nominal constructor is one stored element, never a sequence splice.
        .or(match state.ordered_literal_receiver {
            Some(OrderedLiteralContext::Ready(receiver)) => Some(receiver.store),
            _ => None,
        })
        .or(match state.generic_call_expected_context {
            GenericCallExpectedContext::ImmediateResult([receiver]) => Some(*receiver),
            GenericCallExpectedContext::ArgumentResult(receiver) => Some(receiver),
            _ => None,
        })
}

/// Only the expression's receiving boundary contributes a target. Earlier operands,
/// sibling branches and later uses cannot introduce an anonymous type.
fn custom_receiver(
    state: &ExpressionDispatchState<'_>,
    types: &AstTypeInterner<'_>,
) -> Option<CustomConstructorInput> {
    // The field declaration can identify a choice or an anonymous child
    // even when the enclosing application is still unknown. It cannot
    // supply a concrete application to a named constructor or generic call.
    let (target, waiting_field) = match state.generic_call_expected_context {
        GenericCallExpectedContext::WaitingField(field)
        | GenericCallExpectedContext::WaitingElement(
            WaitingElementContext::Stored(Some(field))
            | WaitingElementContext::MapValue(Some(field)),
        ) if state.expression.len() == state.group_frames.len() => (field, true),
        _ => (constructor_receiver(state)?, false),
    };
    let env = types.environment();
    let type_id = env.option_inner_type(target).unwrap_or(target);
    let nominal_path = env.custom_type_for(type_id)?.path;
    Some(CustomConstructorInput {
        type_id,
        nominal_path,
        diagnostic_name: CallDiagnosticName::Borrowed("anonymous field"),
        value_mode: ValueMode::ImmutableOwned,
        syntax: CustomConstructorSyntax::ContextualVariant,
        enclosing_groups: state.group_frames.len(),
        waiting_field,
    })
}

#[inline(never)]
fn dispatch_received_constructor(
    stream: &mut AstCursor,
    context: &ScopeContext,
    types: &mut AstTypeInterner<'_>,
    state: &mut ExpressionDispatchState<'_>,
    strings: &mut StringTable,
    paths: &mut PathInternerFork,
    input: CustomConstructorInput,
) -> Result<ExpressionTokenStep, ExpressionParseError> {
    let wrapper_span = Some(stream.current_span());
    match parse_custom_constructor(
        stream,
        input,
        context,
        types,
        state.expression_builder,
        state.const_values,
        paths,
        strings,
    )? {
        ParsedConstructorExpression::Value(operand) => push_expression_operand_with_span(
            stream,
            context,
            types,
            state.expression_builder,
            state.const_values,
            strings,
            state.expression,
            state.allow_boundary_catch,
            ExpressionOperandInput {
                operand,
                wrapper_span,
                stored_template_use: state.stored_template_use,
                result_context: state.generic_call_expected_context,
            },
            paths,
        )?,
        ParsedConstructorExpression::RetainedOperand(item) => state.expression.push(item),
    }
    Ok(ExpressionTokenStep::Continue)
}

#[inline(never)]
fn dispatch_parenthesized_record(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    state: &mut ExpressionDispatchState<'_>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<ExpressionTokenStep, ExpressionParseError> {
    if let Some(mut input) = custom_receiver(state, type_interner)
        && type_interner
            .environment()
            .is_anonymous_custom_type(input.type_id)
    {
        input.syntax = CustomConstructorSyntax::Anonymous;
        return dispatch_received_constructor(
            token_stream,
            context,
            type_interner,
            state,
            string_table,
            path_fork,
            input,
        );
    }
    let expression_builder = &mut *state.expression_builder;
    let const_values = &mut *state.const_values;
    let group_span = Some(token_stream.current_span());
    if !context.kind.is_constant_context() {
        return Err(names_declarations::missing_anonymous_receiver(group_span).into());
    }

    let record = parse_parenthesized_anonymous_const_record_expression(
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    )?;
    let stored_template_use = state.stored_template_use.at_completed_operand(token_stream);
    stored_template_use.validate_expression(
        record.id(),
        context,
        expression_builder,
        const_values,
        group_span,
    )?;
    push_expression_operand_with_span(
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        state.expression,
        state.allow_boundary_catch,
        ExpressionOperandInput {
            stored_template_use: state.stored_template_use,
            result_context: state.generic_call_expected_context,
            operand: record,
            wrapper_span: group_span,
        },
        path_fork,
    )?;
    Ok(ExpressionTokenStep::Continue)
}

/// Closes the innermost group at its `)`, at a break that ends the group, or at a value-template
/// return that stands for the whole group.
///
/// WHAT: a deferred group keeps its items in the flat stream between its markers. Its anchor span
///       is written into the `GroupOpen` and mirrored on the `GroupClose`. Any other group is
///       split off the stream, evaluated now, and replaced by one operand. Either way the parent's
///       inference state returns.
/// WHY: the close reads only its direct items. A nested group is jumped over through its
///      `open_distance`, and its unresolved flag was carried up by its own close, so each item
///      is read by one close only.
#[allow(
    clippy::too_many_arguments,
    reason = "the close needs the cursor, scope, type and string state, plus the early value and root policy"
)]
pub(super) fn close_innermost_group(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    state: &mut ExpressionDispatchState<'_>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    early_value: Option<OwnedExpr>,
    root_allow_boundary_catch: bool,
) -> Result<(), ExpressionParseError> {
    let Some(frame) = state.group_frames.pop() else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "grouped expression closed without an open group frame",
        )
        .into());
    };
    let mut group_expected_type = *state.expected_type;
    *state.expected_type = frame.parent_expected_type;
    *state.cast_target_context = frame.parent_cast_target_context;
    *state.next_number_negative = frame.parent_next_number_negative;
    // A group nested inside another group never keeps a boundary catch, because the enclosing
    // group already has none. Only a group that closes at the root takes the root's policy.
    let parent_allow_boundary_catch = root_allow_boundary_catch && !state.in_group();
    let item_start = frame.item_start();

    if let Some(value) = early_value {
        // A value-template return stands for the whole group and has already consumed the group's
        // `)`. The partial items are dropped and the returned value replaces the group.
        state.expression.truncate(frame.open_index);
        push_expression_operand_with_span(
            token_stream,
            context,
            type_interner,
            &mut *state.expression_builder,
            &mut *state.const_values,
            string_table,
            state.expression,
            parent_allow_boundary_catch,
            ExpressionOperandInput {
                stored_template_use: frame.parent_stored_template_use,
                result_context: state.generic_call_expected_context,
                operand: value,
                wrapper_span: Some(frame.opening_span),
            },
            path_fork,
        )?;
        return Ok(());
    }

    // Nested unresolved items were recorded by their own closes, so only direct items are read.
    let facts = group_content_facts(state.expression, item_start)?;
    let subtree_unresolvable = facts.unresolvable || frame.child_unresolvable;
    if let Some(parent) = state.group_frames.last_mut() {
        parent.child_unresolvable |= subtree_unresolvable;
    }
    // Typed suffixes need a completed operand. Plain `catch` is not one: dispatch stops the whole
    // outer fragment and its receiving owner completes recovery after evaluation. Well-formed groups
    // defer so receivers and decimal/unsigned peers reach their leaves. Malformed groups evaluate
    // eagerly so the diagnostic stays anchored at the group's own operator.
    //
    // A group whose own items contain construction-only numeric items can never be evaluated at
    // parse time, so it defers even when a typed suffix follows or its shape is malformed.
    let deferred = (!typed_suffix_follows(token_stream, 0) && facts.has_balanced_operands())
        || subtree_unresolvable;
    if deferred {
        let anchor_index = facts.first_operand.unwrap_or(item_start);
        let anchor_span = match state.expression.get(anchor_index) {
            Some(item) => item.source_span(&*state.expression_builder)?,
            None => {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "No nodes found in expression. This should never happen.",
                )
                .into());
            }
        };
        let close_index = state.expression.len();
        let open_distance = group_open_distance(close_index, frame.open_index, anchor_span)?;
        state.expression[frame.open_index] = ExpressionRpnItem::GroupOpen { anchor_span };
        state.expression.push(ExpressionRpnItem::GroupClose {
            open_distance,
            anchor_span,
        });
        return Ok(());
    }

    if token_stream
        .token_ref_at(token_stream.after_newlines(token_stream.position()))
        .is_some_and(|token| matches!(token.tag(), TokenTag::DOT | TokenTag::QUESTION_MARK))
    {
        // Postfix selection and option propagation receive the completed group,
        // not a group coerced to the destination of the postfix result.
        group_expected_type = ExpectedType::Infer;
    }

    let content = state.expression.split_off(item_start);
    state.expression.truncate(frame.open_index);
    let value = evaluate_expression(
        context,
        content,
        type_interner,
        &mut *state.expression_builder,
        &mut *state.const_values,
        &mut group_expected_type,
        state.mismatch_context,
        state.value_mode,
        string_table,
        path_fork,
    )?;
    push_expression_operand_with_span(
        token_stream,
        context,
        type_interner,
        &mut *state.expression_builder,
        &mut *state.const_values,
        string_table,
        state.expression,
        parent_allow_boundary_catch,
        ExpressionOperandInput {
            stored_template_use: frame.parent_stored_template_use,
            result_context: state.generic_call_expected_context,
            operand: value,
            wrapper_span: Some(frame.opening_span),
        },
        path_fork,
    )?;
    Ok(())
}

/// Encode a marker distance, distinguishing exhausted capacity from an invalid stream.
fn group_open_distance(
    close_index: usize,
    open_index: usize,
    span: Option<SourceSpan>,
) -> Result<u32, ExpressionParseError> {
    let distance = close_index
        .checked_sub(open_index)
        .filter(|distance| *distance > 0)
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "grouped expression close does not follow its open marker",
            )
        })?;
    u32::try_from(distance).map_err(|_| {
        token_lexical::compiler_capacity_exceeded(AstCapacityResource::GroupDistances, span).into()
    })
}

/// True when the last item is an operand whose construction only body completion can finish.
///
/// WHAT: pending bindings, casts and calls are always retained, and a group is retained when its
///       own nodes contain unresolvable numeric items.
/// WHY: a member step on such a receiver cannot resolve before the body root selects its type, so
///      the ordinary member diagnostic replaces a field, method or trait search against a type
///      that does not exist yet. Literal-only operands keep their existing diagnostics.
fn last_item_is_retained_numeric_operand(
    items: &[ExpressionRpnItem],
) -> Result<bool, InfrastructureFailure> {
    Ok(match items.last() {
        Some(ExpressionRpnItem::PendingNumericBinding { .. })
        | Some(ExpressionRpnItem::PendingNumericCast { .. })
        | Some(ExpressionRpnItem::PendingNumericCall { .. })
        | Some(ExpressionRpnItem::PendingNumericExpression { .. }) => true,

        // A closed group keeps its items in the flat stream, so its own items run from the
        // `GroupOpen` marker through the `GroupClose`.
        Some(ExpressionRpnItem::GroupClose { .. }) => trailing_operand_start(items)?
            .is_some_and(|start| items_contain_unresolvable_numeric(&items[start..])),

        _ => false,
    })
}

/// Push one pending numeric binding reference as a construction-only operand item.
///
/// WHAT: reads the binding's authored value mode from its own live construction domain and
///       pushes the `PendingNumericBinding` item that body completion replaces with the
///       canonical operand.
/// WHY: a pending binding has no declaration, `TypeId` or default, so every reference position
///      (a plain read and a `copy` place) must retain the authored shape instead of fabricating
///      a value. `None` from the domain-checked lookup is a broken compiler invariant, never an
///      immutable binding.
pub(super) fn push_pending_numeric_binding(
    context: &ScopeContext,
    expression: &mut Vec<ExpressionRpnItem>,
    binding: NumericBindingId,
    span: Option<SourceSpan>,
    is_copy: bool,
) -> Result<(), ExpressionParseError> {
    let value_mode = context.pending_numeric_value_mode(binding).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "a pending numeric binding reference had no live row in its own construction domain",
        )
    })?;

    expression.push(ExpressionRpnItem::PendingNumericBinding {
        binding,
        span,
        value_mode,
        is_copy,
    });

    Ok(())
}

fn dispatch_delimiter_token(
    token_tag: TokenTag,
    token_stream: &mut AstCursor,
    state: &mut ExpressionDispatchState<'_>,
    string_table: &mut StringTable,
) -> Result<ExpressionTokenStep, ExpressionParseError> {
    if matches!(
        token_tag,
        TokenTag::COMMA
            | TokenTag::ARROW
            | TokenTag::TEMPLATE_CLOSE
            | TokenTag::CASE
            | TokenTag::WHEN
            | TokenTag::START_TEMPLATE_BODY
            | TokenTag::COLON
            | TokenTag::ELSE
    ) && frame_is_empty(state.expression, state.group_frames)
    {
        return Err(unexpected_token_at_current(token_stream, token_tag, string_table)?.into());
    }

    if state.consume_closing_parenthesis {
        return Err(token_lexical::missing_closing_delimiter(
            string_table.intern(")"),
            Some(token_stream.current_span()),
        )
        .into());
    }

    // Breaking on a delimiter before any operand enters the root fragment leaves
    // expression ordering with zero nodes. Reject the authored delimiter here.
    if frame_is_empty(state.expression, state.group_frames) {
        return Err(unexpected_token_at_current(token_stream, token_tag, string_table)?.into());
    }

    Ok(ExpressionTokenStep::Break)
}

// -------------------------------
//  Close parenthesis
// -------------------------------
fn dispatch_close_parenthesis(
    token: TokenTag,
    token_stream: &mut AstCursor,
    state: &mut ExpressionDispatchState<'_>,
    string_table: &mut StringTable,
) -> Result<ExpressionTokenStep, ExpressionParseError> {
    if state.consume_closing_parenthesis {
        token_stream.advance();
    }

    // Inside a group the `)` closes its innermost frame. The loop performs the close, so the group
    // becomes one operand of its parent, which then continues from the next token.
    if state.in_group() {
        if frame_is_empty(state.expression, state.group_frames) {
            return Err(unexpected_token_at_current(token_stream, token, string_table)?.into());
        }
        return Ok(ExpressionTokenStep::CloseGroup);
    }

    if state.expression.is_empty() {
        return Err(unexpected_token_at_current(token_stream, token, string_table)?.into());
    }

    Ok(ExpressionTokenStep::Break)
}

// -------------------------------
//  Newline
// -------------------------------

/// Whether the expression continues past the newline at the cursor.
///
/// WHAT: the single owner of the logical-line continuation rule.
/// WHY: newline dispatch and the cast-operand `catch` lookahead must agree on where an
///      ordinary expression ends. A lookahead that ignored continuation would stop on a
///      legal multiline operand (`x +\n y`, `x\n + y`), and a lookahead that ignored the
///      boundary would adopt a `catch` from a later statement.
///
/// PRECONDITION: the cursor is positioned on the newline being tested, and `previous_tag` is
///      the tag of the token immediately before it.
fn newline_continues_expression(
    token_stream: &AstCursor,
    previous_tag: TokenTag,
    consume_closing_parenthesis: bool,
) -> bool {
    // An incomplete expression carries its own continuation, and inside a consumed
    // parenthesis list newlines never end the expression at all.
    if consume_closing_parenthesis || tag_continues_into_next_line(previous_tag) {
        return true;
    }

    // Only a leading continuation token can join the next logical line.
    let next_index = token_stream.after_newlines(token_stream.position());
    next_line_continues_expression(token_stream, next_index)
}

fn next_line_continues_expression(token_stream: &AstCursor<'_>, next_index: usize) -> bool {
    token_stream
        .token_ref_at(next_index)
        .is_some_and(|token| token.tag().continues_expression())
}

fn dispatch_newline(
    token_stream: &mut AstCursor,
    state: &mut ExpressionDispatchState<'_>,
) -> ExpressionTokenStep {
    let previous_tag = token_stream
        .previous()
        .map(|token| token.tag())
        .unwrap_or(TokenTag::NEWLINE);
    if newline_continues_expression(
        token_stream,
        previous_tag,
        state.consume_closing_parenthesis,
    ) {
        token_stream.skip_newlines();
        return ExpressionTokenStep::Continue;
    }

    ast_log!("Breaking out of expression with newline");
    ExpressionTokenStep::Break
}

/// Parses an explicit `cast` or `cast ... catch { ... }` expression at a typed boundary.
///
/// WHAT: validates that `cast` starts the expression and that the boundary supplied a target
///      destination, parses the operand and any handling suffix, resolves evidence when the
///      target and source are ready, and otherwise retains the cast as one construction-only
///      operand for body completion.
/// WHY: cast is a prefix keyword whose meaning depends on the receiver type, so it is handled
///      directly by the dispatcher rather than the general operator or call machinery.
fn parse_cast_expression(
    token: TokenTag,
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    state: &mut ExpressionDispatchState<'_>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<ExpressionTokenStep, ExpressionParseError> {
    let expression_builder = &mut *state.expression_builder;
    let const_values = &mut *state.const_values;
    // `cast` is only valid as the leading token of an expression at an explicit boundary.
    if !frame_is_empty(state.expression, state.group_frames) {
        return Err(unexpected_token_at_current(token_stream, token, string_table)?.into());
    }

    if let Some(recovered) = resume_catch_expression(
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    )? {
        state
            .expression
            .push(ExpressionRpnItem::Operand(recovered.id()));
        return Ok(ExpressionTokenStep::Continue);
    }

    let cast_span = Some(token_stream.current_span());
    let destination = cast_destination_for_context(*state.cast_target_context, cast_span)?;
    token_stream.advance();

    // A bang immediately after the cast keyword is rejected. It remains an ordinary token so the
    // diagnostic can point to the exact byte instead of silently changing meaning.
    if token_stream.current_tag() == TokenTag::BANG {
        return Err(calls_data::invalid_cast(
            InvalidCastReason::CastPropagationRemoved,
            None,
            None,
            Some(token_stream.current_span()),
        )
        .into());
    }

    // Parse the operand without inheriting the cast target, so nested `cast` is rejected
    // and literals resolve to their natural type rather than the boundary target.
    let mut operand_expected_type = ExpectedType::Infer;
    let operand_result = parse_cast_operand_expression(
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        &mut operand_expected_type,
        state.value_mode,
        state.consume_closing_parenthesis,
        string_table,
        path_fork,
    );
    // Recovery ownership belongs to the authored suffix, even when source typing is retained.
    let has_catch = token_stream.current_tag() == TokenTag::CATCH;
    let handling = if has_catch {
        CastHandling::Recover
    } else {
        CastHandling::Implicit
    };
    let (operand, target_type_id, target, requires_optional_wrap_after_cast) =
        match (destination, operand_result) {
            (
                CastDestination::Concrete {
                    target_type_id,
                    target,
                    requires_optional_wrap_after_cast,
                },
                Ok(operand),
            ) => (
                operand,
                target_type_id,
                target,
                requires_optional_wrap_after_cast,
            ),
            (_, source) => {
                // Keep one cast operand whether the source, the ordered entry, or both
                // still need completion. The destination never reaches the source.
                let source = match source {
                    Ok(operand) => vec![ExpressionRpnItem::Operand(operand.id())],
                    Err(error) => {
                        error
                            .take_numeric_deferral("the source of an authored `cast`")?
                            .items
                    }
                };
                state
                    .expression
                    .push(ExpressionRpnItem::PendingNumericCast {
                        destination,
                        handling,
                        source,
                        span: cast_span,
                    });
                return Ok(ExpressionTokenStep::Continue);
            }
        };

    let mut cast_expression = resolve_cast_expression(CastResolutionInput {
        source: operand,
        target_type_id,
        target,
        requires_optional_wrap_after_cast,
        handling,
        scope_context: context,
        type_interner: &mut *type_interner,
        expression_builder: &mut *expression_builder,
        string_table: &mut *string_table,
        path_fork: &mut *path_fork,
        span: cast_span,
    })?;

    if has_catch {
        let error_type_id = compatible_expression_error_type(
            &mut cast_expression,
            expression_builder,
            context,
            type_interner.environment(),
            string_table,
            Some(token_stream.current_span()),
        )?;
        let value_required_span = expression_builder.view_owned(cast_expression)?.span();
        cast_expression = parse_cast_catch_handling_suffix(
            token_stream,
            context,
            type_interner,
            expression_builder,
            const_values,
            CastCatchSite {
                success_type_id: target_type_id,
                error_type_id,
                value_required_span,
                // Explicit constant/default receivers retain cast recovery; const evaluation
                // owns whether the handler's value-producing shape can actually fold.
                allow_boundary_catch: state.allow_boundary_catch
                    && (fallible_catch_allowed_in_context(context)
                        || matches!(
                            context.kind,
                            ContextKind::Constant | ContextKind::ConstantHeader
                        )),
            },
            cast_expression,
            string_table,
            path_fork,
        )?;
    }

    state
        .expression
        .push(ExpressionRpnItem::Operand(cast_expression.id()));

    Ok(ExpressionTokenStep::Continue)
}

#[allow(
    clippy::too_many_arguments,
    reason = "cast operand parsing keeps the token stream, scope, mutable interner/expected-type/string/path state, value mode, and parenthesis policy as separate borrows"
)]
fn parse_cast_operand_expression(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    expected_type: &mut ExpectedType,
    value_mode: &ValueMode,
    consume_closing_parenthesis: bool,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<OwnedExpr, ExpressionParseError> {
    // The pre-scan walks the live cursor and restores the entry position:
    // indexed reads re-scan segment prefixes on every step.
    let resume = token_stream.position();
    let mut depth = NestingDepth::default();
    let mut catch_is_cast_suffix = false;
    let mut has_operand_token = false;
    while !token_stream.is_at_end() {
        let tag = token_stream.current_tag();
        if depth.is_top_level() {
            if tag == TokenTag::CATCH {
                catch_is_cast_suffix = true;
                break;
            }

            // A closer whose opener sits outside this operand ends the cast's own window: the
            // enclosing call-argument list, group or literal owns it. A `catch` beyond that
            // closer belongs to the enclosing receiving boundary, so an argument cast must not
            // treat the handler of its enclosing call as its own. Saturating depth cannot report
            // the boundary, so test it before stepping past the closer.
            if matches!(
                tag,
                TokenTag::CLOSE_PARENTHESIS | TokenTag::CLOSE_CURLY | TokenTag::TEMPLATE_CLOSE
            ) {
                break;
            }

            // The operand ends exactly where the ordinary expression ends: at a statement
            // terminator, at an argument separator, or at a newline that does not continue the
            // expression. Scanning past that boundary would treat a later statement's `catch`
            // as this cast's suffix and swallow every statement in between.
            if matches!(
                tag,
                TokenTag::END
                    | TokenTag::COMMA
                    | TokenTag::CASE
                    | TokenTag::WHEN
                    | TokenTag::OPEN_CURLY
            ) {
                break;
            }
            if tag == TokenTag::NEWLINE {
                let previous_tag = token_stream
                    .previous()
                    .map(|token| token.tag())
                    .unwrap_or(TokenTag::NEWLINE);
                if !newline_continues_expression(
                    token_stream,
                    previous_tag,
                    consume_closing_parenthesis,
                ) {
                    break;
                }
                token_stream.skip_newlines();
                continue;
            }
        }
        depth.step_tag(tag);
        // A malformed payload is surfaced by typed readers at the consuming parser boundary.
        if tag == TokenTag::EOF {
            break;
        }
        has_operand_token = true;
        token_stream.advance();
    }
    token_stream
        .set_position(resume)
        .expect("catch pre-scan resume stays inside the active parser view");

    // `cast` with nothing before its boundary has no source to convert. The fragment would reach
    // evaluation empty, so the missing operand is reported here at the `cast` keyword.
    if !has_operand_token {
        return Err(token_lexical::missing_operator_operand(
            string_table.intern("cast"),
            OperatorOperandPosition::Unary,
            token_stream.previous_span(),
        )
        .into());
    }

    let mut cast_target_context = CastTargetContext::None;

    if catch_is_cast_suffix {
        let input = ExpressionParseInput::without_boundary_catch(
            ExpressionParseResources {
                token_stream,
                scope_context: context,
                type_interner,
                expression_builder,
                const_values,
                expected_type,
                cast_target_context: &mut cast_target_context,
                value_mode,
                string_table,
                path_fork,
            },
            false,
        )
        .with_generic_call_receiver(GenericCallExpectedContext::None)
        // The bounded operand owns its whole fragment; a `catch` beyond the operand belongs to
        // the enclosing receiving boundary and is never part of this source.
        .with_numeric_deferral_owner();
        return create_expression_until(input, &[TokenTag::CATCH]);
    }

    let mut input = ExpressionParseInput::without_boundary_catch(
        ExpressionParseResources {
            token_stream,
            scope_context: context,
            type_interner,
            expression_builder,
            const_values,
            expected_type,
            cast_target_context: &mut cast_target_context,
            value_mode,
            string_table,
            path_fork,
        },
        consume_closing_parenthesis,
    )
    .with_generic_call_receiver(GenericCallExpectedContext::None);
    // The operand is parsed while its enclosing expression loop is still running, so the
    // operand must hand the loop back at the operand's own end. Skipping the terminating
    // newline here would move the loop onto the next statement's first token and report it as
    // an adjacent operand. The enclosing parse owns the ordinary trailing-newline skip.
    input.trailing_policy.skip_trailing_newlines = false;
    create_expression_with_trailing_newline_policy(input.with_numeric_deferral_owner())
}

/// A group's direct-level shape. A nested group is seen only through its `GroupClose`.
struct GroupContentFacts {
    /// Operand-shaped direct items. A nested group counts once, through its `GroupClose`.
    operands: usize,
    /// Direct binary operators.
    binary_operators: usize,
    /// A construction-only numeric item sits directly in this group.
    unresolvable: bool,
    /// The earliest operand-shaped direct item. Its span is the group's anchor.
    first_operand: Option<usize>,
    /// A resolved operator reached this group, which an infix group never holds.
    resolved_operator: bool,
}

impl GroupContentFacts {
    /// Shunting-yard diagnostics belong to the malformed group when its operand shape says so.
    /// A dangling inner operator placed in the outer stream would report at the wrong anchor.
    fn has_balanced_operands(&self) -> bool {
        !self.resolved_operator && self.operands == self.binary_operators + 1
    }
}

/// Reads a group's direct items from right to left, without entering any nested group.
///
/// WHAT: a nested `GroupClose` is one operand here. Its `open_distance` jumps the walk back
///       to the nested `GroupOpen`, so none of the nested items are visited.
/// WHY: each item is read only by its direct parent's close, so the walk is linear in the
///      group's direct width. A nested unresolved flag reaches this group via `child_unresolvable`.
fn group_content_facts(
    expression: &[ExpressionRpnItem],
    item_start: usize,
) -> Result<GroupContentFacts, InfrastructureFailure> {
    let mut facts = GroupContentFacts {
        operands: 0,
        binary_operators: 0,
        unresolvable: false,
        first_operand: None,
        resolved_operator: false,
    };
    let mut index = expression.len();
    while index > item_start {
        index -= 1;
        let item = &expression[index];
        facts.unresolvable |= items_contain_unresolvable_numeric(std::slice::from_ref(item));
        match item {
            ExpressionRpnItem::GroupClose { open_distance, .. } => {
                let open_index = usize::try_from(*open_distance)
                    .ok()
                    .and_then(|distance| index.checked_sub(distance))
                    .filter(|open| {
                        *open >= item_start
                            && matches!(expression[*open], ExpressionRpnItem::GroupOpen { .. })
                    })
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "grouped expression close does not match its open marker",
                        )
                    })?;
                facts.operands += 1;
                facts.first_operand = Some(index);
                index = open_index;
            }
            ExpressionRpnItem::GroupOpen { .. } => {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "grouped expression open marker has no matching close",
                ));
            }
            ExpressionRpnItem::Operand(_)
            | ExpressionRpnItem::PendingNumericLiteral { .. }
            | ExpressionRpnItem::PendingNumericBinding { .. }
            | ExpressionRpnItem::PendingNumericCall { .. }
            | ExpressionRpnItem::PendingNumericCast { .. }
            | ExpressionRpnItem::PendingNumericExpression { .. }
            | ExpressionRpnItem::NeverCall(_) => {
                facts.operands += 1;
                facts.first_operand = Some(index);
            }
            ExpressionRpnItem::Operator { operator, .. } => {
                if operator.required_values() == 2 {
                    facts.binary_operators += 1;
                }
            }
            ExpressionRpnItem::ResolvedOperator(_) => {
                debug_assert!(false, "resolved operation reached an infix group");
                facts.resolved_operator = true;
            }
        }
    }
    Ok(facts)
}

#[cfg(test)]
#[path = "tests/expression_dispatch_tests.rs"]
mod expression_dispatch_tests;
