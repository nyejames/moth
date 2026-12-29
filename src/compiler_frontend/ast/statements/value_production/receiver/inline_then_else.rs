//! Shared inline `then` / `else` parsing for value-producing receivers.
//!
//! WHAT: consumes the shared `then ... else ...` shape that appears in both
//! inline Bool value-if and inline single-predicate value-match.
//! WHY: shared validation keeps newline rejection, `else then` rejection, same-line checks and
//! coercion consistent across both forms.

use super::block_body::ValueBlockBranchBody;
use super::result_type::{infer_inline_result_type, receiver_type_mismatch_context};
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::directive_wait::DirectiveFrame;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, AuthoredBranchRange, ExprId,
};
use crate::compiler_frontend::ast::expressions::parse_expression::{
    create_expression_until, create_expression_with_trailing_newline_policy,
};
use crate::compiler_frontend::ast::expressions::parse_expression_input::{
    ExpressionParseInput, ExpressionParseResources,
};
use crate::compiler_frontend::ast::generic_functions::{
    GenericCallExpectedContext, GenericRequestRange, IfGenericRequestRanges,
};
use crate::compiler_frontend::ast::numeric_construction::{
    BodyDraft, DeferredBody, NumericContinuation, StatementExpression, deferred_numeric_expression,
};
use crate::compiler_frontend::ast::statements::value_production::expression_build::then_value_node;
use crate::compiler_frontend::ast::statements::value_production::parse_values::{
    ProducedValuesParseInput, is_missing_produced_value_boundary, parse_retained_produced_values,
};
use crate::compiler_frontend::ast::statements::value_production::types::{
    ActiveValueProductionTarget, ThenValueContinuation, ThenValueSlot,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow;
use crate::compiler_frontend::compiler_messages::{
    InvalidControlFlowStatementReason, ValueReceiverContext,
};
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::type_coercion::contextual::coerce_expression_to_explicit_type_boundary;
use crate::compiler_frontend::type_coercion::parse_context::{
    CastTargetContext, ExpectedType, cast_target_context_for_type_id,
};
use crate::compiler_frontend::utilities::token_scan::NestingDepth;
use crate::compiler_frontend::value_mode::ValueMode;

/// True when every value of one inline branch completed at its parse position.
fn branch_values_are_ready(values: &[StatementExpression]) -> bool {
    values
        .iter()
        .all(|value| matches!(value, StatementExpression::Built(_)))
}

/// Input for the shared inline then/else parser.
pub(super) struct InlineThenElseInput<'a, 'b, 'tokens> {
    pub(super) token_stream: &'a mut AstCursor<'tokens>,
    pub(super) then_context: &'a ScopeContext,
    pub(super) else_context: &'a ScopeContext,
    pub(super) type_interner: &'a mut AstTypeInterner<'b>,
    pub(super) expression_builder: &'a mut AstExpressionBuilder,
    pub(super) const_values: &'a mut ConstValueStore,
    pub(super) target: ActiveValueProductionTarget,
    pub(super) string_table: &'a mut StringTable,
    pub(super) path_fork: &'a mut PathInternerFork,
}
/// Output of the shared inline then/else parser.
pub(super) struct InlineThenElseOutput {
    pub(super) then_span: Option<SourceSpan>,
    pub(super) else_span: Option<SourceSpan>,
    pub(super) then_range: AuthoredBranchRange,
    pub(super) else_range: AuthoredBranchRange,
    pub(super) then_values: Vec<ExprId>,
    pub(super) else_values: Vec<ExprId>,
    pub(super) needs_slot_inference: bool,
    pub(super) result_type_ids: Vec<TypeId>,
    pub(super) generic_request_ranges: IfGenericRequestRanges,
}

enum InlineValues {
    Single(StatementExpression),
    Multiple(Vec<StatementExpression>),
}

impl InlineValues {
    fn is_ready(&self) -> bool {
        match self {
            Self::Single(value) => matches!(value, StatementExpression::Built(_)),
            Self::Multiple(values) => branch_values_are_ready(values),
        }
    }

    fn into_values(self) -> Vec<StatementExpression> {
        match self {
            Self::Single(value) => vec![value],
            Self::Multiple(values) => values,
        }
    }
}

struct ParsedInlineBranchValues {
    then_span: Option<SourceSpan>,
    else_span: Option<SourceSpan>,
    then_range: AuthoredBranchRange,
    else_range: AuthoredBranchRange,
    then_values: InlineValues,
    else_values: InlineValues,
    generic_request_ranges: IfGenericRequestRanges,
}

/// An inline sibling can wait on a nested directive operand without replaying the completed
/// sibling or losing its authored expression and generic request boundaries.
pub(crate) enum InlineBranchWait {
    Then(ThenStart),
    Else(ElseStart),
}

pub(crate) struct ThenStart {
    index: usize,
    span: Option<SourceSpan>,
    request_start: usize,
    value_start: SourceSpan,
    position: usize,
}

pub(crate) struct ElseStart {
    then_values: InlineValues,
    then_span: Option<SourceSpan>,
    then_range: AuthoredBranchRange,
    then_request_start: usize,
    then_request_end: usize,
    span: Option<SourceSpan>,
    value_start: SourceSpan,
    position: usize,
}

/// The result of parsing the shared inline `then`/`else` shape.
///
/// WHAT: either both branches completed where they were parsed, or at least one branch kept a
///       numeric-dependent value that only the enclosing body root can resolve.
/// WHY: an inline value-if or value-match is an expression over branch values, so a branch that
///      retained a numeric origin travels as the whole authored block instead of escaping as a
///      non-owning deferral that no construct can resume.
pub(super) enum InlineThenElseOutcome {
    /// Both branches completed at their parse position.
    Complete(InlineThenElseOutput),
    /// At least one branch holds values whose numeric origins the body root must select first.
    Retained {
        then_body: InlineBranchBody,
        else_body: InlineBranchBody,
        then_range: AuthoredBranchRange,
        else_range: AuthoredBranchRange,
        generic_request_ranges: IfGenericRequestRanges,
    },
}

/// One parsed inline branch body.
///
/// WHAT: the branch's authored `then` values, or the draft that keeps them for the body root.
/// WHY: the two shapes must stay distinct — a concrete branch publishes directly, while a
///      retained branch resumes through the session's single construction state.
pub(super) enum InlineBranchBody {
    /// The branch completed at its parse position; these values publish as one `then` node.
    Ready {
        values: Vec<ExprId>,
        span: Option<SourceSpan>,
        scope: PathId,
    },
    /// The branch retained numeric continuations for the enclosing body root.
    Retained(DeferredBody),
}

impl InlineBranchBody {
    /// The authored body this branch contributes to its value block.
    pub(super) fn into_value_block_body(self) -> ValueBlockBranchBody {
        match self {
            Self::Ready {
                values,
                span,
                scope,
            } => ValueBlockBranchBody::Nodes {
                nodes: vec![then_value_node(values, span, scope)],
                scope,
            },
            Self::Retained(body) => ValueBlockBranchBody::Draft(body),
        }
    }
}

/// Turns one branch's parsed values into its authored body.
///
/// WHAT: publishes a fully built branch directly, and registers a branch that holds any retained
///       value as one `then` continuation inside a fresh draft.
/// WHY: the enclosing body root owns numeric resolution, so a retained branch keeps its values,
///       scope and authored span until the session resolves them at the resolved receiving slots —
///       never materialised early and never escaped as a non-owning deferral.
fn inline_branch_body(
    values: Vec<StatementExpression>,
    span: Option<SourceSpan>,
    scope: PathId,
    context: &ScopeContext,
    target: &ActiveValueProductionTarget,
) -> InlineThenElseResult<InlineBranchBody> {
    if values
        .iter()
        .all(|value| matches!(value, StatementExpression::Built(_)))
    {
        return Ok(InlineBranchBody::Ready {
            values: into_built_values(values)?,
            span,
            scope,
        });
    }

    let continuation = context.register_numeric_continuation(NumericContinuation::ThenValue(
        ThenValueContinuation {
            values: values.into_iter().map(ThenValueSlot::Pending).collect(),
            slot_expected_types: target.slot_expected_types(),
            receiver_kind: target.receiver_kind,
            span,
            scope,
        },
    ))?;
    let mut draft = BodyDraft::new();
    draft.push_pending(continuation);

    Ok(InlineBranchBody::Retained(DeferredBody { draft, scope }))
}

/// Extracts the built expressions of a fully built branch value list.
fn into_built_values(values: Vec<StatementExpression>) -> InlineThenElseResult<Vec<ExprId>> {
    let mut built = Vec::with_capacity(values.len());
    for value in values {
        let StatementExpression::Built(expression) = value else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "an inline branch reported ready while holding a retained value",
            )
            .into());
        };
        built.push(expression);
    }

    Ok(built)
}

/// Returns `true` when both source locations are on the same logical line.
///
/// Returns `true` when no explicit newline token separates two token positions.
///
/// WHAT: enforces that inline value-if/match arms stay on one line.
/// WHY: token spans intentionally carry byte ranges only; newline tokens are the
/// parser's retained physical-line boundary and avoid reconstructing locations.
pub(in crate::compiler_frontend::ast::statements::value_production) fn same_logical_line(
    token_stream: &AstCursor,
    left_index: usize,
    right_index: usize,
) -> bool {
    let (start, end) = if left_index <= right_index {
        (left_index, right_index)
    } else {
        (right_index, left_index)
    };
    (start..=end).all(|index| {
        token_stream
            .token_ref_at(index)
            .is_some_and(|token| token.tag() != TokenTag::NEWLINE)
    })
}
/// converting a retained-token lifecycle fault into a source diagnostic mid-parse.
type InlineThenElseResult<T> = Result<T, ExpressionParseError>;

/// Parses inline `then` / `else` values against an active production target.
///
/// WHAT: assumes the current token is `then`. Consumes the shared one-line shape
/// and reads each branch through `parse_retained_produced_values`.
/// WHY: known multi-value receivers and inferred multi-bind share this grammar, and each branch
/// owns its numeric deferral so a pending value travels to the body root rather than escaping;
/// slot inference stays with the multi-bind owner after these values are collected.
#[allow(
    clippy::too_many_arguments,
    reason = "inline branch parsing keeps the cursor, both scopes, target and mutable state separate"
)]
fn parse_inline_then_else_with_target(
    token_stream: &mut AstCursor,
    then_context: &ScopeContext,
    else_context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    target: &ActiveValueProductionTarget,
    multiple: bool,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> InlineThenElseResult<ParsedInlineBranchValues> {
    let saved =
        else_context.directive_frame_if(|frame| matches!(frame, DirectiveFrame::InlineBranches(_)));
    let (saved_then, saved_else) = match saved {
        Some(DirectiveFrame::InlineBranches(saved)) => match *saved {
            InlineBranchWait::Then(saved) => (Some(saved), None),
            InlineBranchWait::Else(saved) => (None, Some(saved)),
        },
        _ => (None, None),
    };
    let else_start = match saved_else {
        Some(saved) => {
            token_stream.set_position(saved.position)?;
            saved
        }
        None => {
            let then_start = if let Some(saved) = saved_then {
                token_stream.set_position(saved.position)?;
                saved
            } else {
                begin_inline_then(token_stream, then_context)?
            };
            let then_follows = !multiple && inline_else_follows_before_statement_end(token_stream);
            let parsed = parse_inline_values(
                token_stream,
                then_context,
                type_interner,
                expression_builder,
                const_values,
                target,
                multiple,
                Some(then_follows),
                string_table,
                path_fork,
            );
            let then_values = match parsed {
                Ok(values) => values,
                Err(error) => {
                    return DirectiveFrame::retain(Err(error), || {
                        DirectiveFrame::InlineBranches(Box::new(InlineBranchWait::Then(then_start)))
                    });
                }
            };
            let then_end = token_stream
                .previous_span()
                .unwrap_or(then_start.value_start);
            let then_request_end = then_context.generic_request_checkpoint();
            if then_follows {
                token_stream.skip_newlines();
            }
            require_else_inline(token_stream, then_start.index)?;
            let else_span = Some(token_stream.current_span());
            token_stream.advance();
            reject_else_then(token_stream)?;
            reject_newline_after_else(token_stream)?;
            reject_empty_value_after_else(token_stream)?;
            ElseStart {
                then_values,
                then_span: then_start.span,
                then_range: AuthoredBranchRange {
                    start: then_start.value_start,
                    end: then_end,
                },
                then_request_start: then_start.request_start,
                then_request_end,
                span: else_span,
                value_start: token_stream.current_span(),
                position: token_stream.position(),
            }
        }
    };
    let parsed = parse_inline_values(
        token_stream,
        else_context,
        type_interner,
        expression_builder,
        const_values,
        target,
        multiple,
        None,
        string_table,
        path_fork,
    );
    let else_values = match parsed {
        Ok(values) => values,
        Err(error) => {
            return DirectiveFrame::retain(Err(error), || {
                DirectiveFrame::InlineBranches(Box::new(InlineBranchWait::Else(else_start)))
            });
        }
    };
    let else_end = token_stream
        .previous_span()
        .unwrap_or(else_start.value_start);
    let else_request_end = else_context.generic_request_checkpoint();
    Ok(ParsedInlineBranchValues {
        then_values: else_start.then_values,
        else_values,
        then_span: else_start.then_span,
        else_span: else_start.span,
        then_range: else_start.then_range,
        else_range: AuthoredBranchRange {
            start: else_start.value_start,
            end: else_end,
        },
        generic_request_ranges: IfGenericRequestRanges {
            then_branch: GenericRequestRange::new(
                else_start.then_request_start,
                else_start.then_request_end,
            ),
            else_branch: GenericRequestRange::new(else_start.then_request_end, else_request_end),
        },
    })
}

fn begin_inline_then(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
) -> InlineThenElseResult<ThenStart> {
    let index = token_stream.position();
    let span = Some(token_stream.current_span());
    token_stream.advance();
    let value_start = token_stream.current_span();
    if token_stream.current_tag() == TokenTag::NEWLINE {
        return Err(choices_control_flow::invalid_control_flow_statement(
            InvalidControlFlowStatementReason::InlineValueIfMultiline,
            Some(value_start),
        )
        .into());
    }
    if is_missing_produced_value_boundary(token_stream.current_tag()) {
        return Err(choices_control_flow::invalid_control_flow_statement(
            InvalidControlFlowStatementReason::ExpectedValueAfterThen,
            Some(value_start),
        )
        .into());
    }
    Ok(ThenStart {
        index,
        span,
        request_start: context.generic_request_checkpoint(),
        value_start,
        position: token_stream.position(),
    })
}

#[allow(
    clippy::too_many_arguments,
    reason = "inline branches share parser state and retain their exact receiving policy"
)]
fn parse_inline_values(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    target: &ActiveValueProductionTarget,
    multiple: bool,
    then_else_follows: Option<bool>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> InlineThenElseResult<InlineValues> {
    if multiple {
        return parse_retained_produced_values(ProducedValuesParseInput {
            token_stream,
            context,
            type_interner,
            expression_builder,
            const_values,
            target,
            string_table,
            path_fork,
        })
        .map(InlineValues::Multiple);
    }
    let expected_type_id = target.result_type_ids.first().copied();
    let mut expected_type = expected_type_id.map_or(ExpectedType::Infer, ExpectedType::Known);
    let mut cast_target_context = cast_target_context_for_inline_branch(
        expected_type_id,
        type_interner,
        string_table,
        path_fork,
    );
    let mut input = ExpressionParseInput::ordinary(
        ExpressionParseResources {
            token_stream,
            scope_context: context,
            type_interner,
            expression_builder,
            const_values,
            expected_type: &mut expected_type,
            cast_target_context: &mut cast_target_context,
            value_mode: &ValueMode::ImmutableOwned,
            string_table,
            path_fork,
        },
        false,
    )
    .with_numeric_deferral_owner();
    if let Some(slot_type_id) = expected_type_id.as_ref() {
        input = input.with_generic_call_receiver(GenericCallExpectedContext::ImmediateResult(
            std::slice::from_ref(slot_type_id),
        ));
    } else {
        input = input.with_retained_pending_numeric_fragment();
    }
    let expression = match then_else_follows {
        Some(true) => create_expression_until(input, &[TokenTag::ELSE]),
        Some(false) => create_expression_until(
            input,
            &[
                TokenTag::NEWLINE,
                TokenTag::EOF,
                TokenTag::COMMA,
                TokenTag::CLOSE_PARENTHESIS,
                TokenTag::CLOSE_CURLY,
                TokenTag::CASE,
                TokenTag::WHEN,
            ],
        ),
        None => create_expression_with_trailing_newline_policy(input),
    };
    let value = match expression {
        Ok(expression) => StatementExpression::Built(expression.id()),
        Err(error) => {
            let deferral = error.take_numeric_deferral("an inline value branch")?;
            StatementExpression::Retained(deferred_numeric_expression(
                deferral.items,
                deferral.expected,
                deferral.value_mode,
                deferral.span,
                deferral.suffix,
            ))
        }
    };
    Ok(InlineValues::Single(value))
}

/// Parses the shared `then <branch> else <branch>` inline shape.
///
/// WHAT: assumes the current token is `then`. Consumes it, parses then and else
/// branches, validates same-line constraints, infers/coerces the result type.
/// WHY: consolidates duplicated logic from inline Bool value-if and inline
/// single-predicate value-match.
pub(super) fn parse_inline_then_else(
    input: InlineThenElseInput<'_, '_, '_>,
) -> InlineThenElseResult<InlineThenElseOutcome> {
    let InlineThenElseInput {
        token_stream,
        then_context,
        else_context,
        type_interner,
        expression_builder,
        const_values,
        target,
        string_table,
        path_fork,
    } = input;
    let expected_result_type_ids = target.result_type_ids.clone();
    let receiver_kind = target.receiver_kind;

    let multiple =
        expected_result_type_ids.len() > 1 || target.expected_arity.is_some_and(|arity| arity > 1);
    let parsed = parse_inline_then_else_with_target(
        token_stream,
        then_context,
        else_context,
        type_interner,
        expression_builder,
        const_values,
        &target,
        multiple,
        string_table,
        path_fork,
    )?;
    let ParsedInlineBranchValues {
        then_values,
        else_values,
        then_span,
        else_span,
        then_range,
        else_range,
        generic_request_ranges,
    } = parsed;

    if !then_values.is_ready() || !else_values.is_ready() {
        return Ok(InlineThenElseOutcome::Retained {
            then_body: inline_branch_body(
                then_values.into_values(),
                then_span,
                then_context.scope,
                then_context,
                &target,
            )?,
            else_body: inline_branch_body(
                else_values.into_values(),
                else_span,
                else_context.scope,
                else_context,
                &target,
            )?,
            then_range,
            else_range,
            generic_request_ranges,
        });
    }
    if multiple {
        let then_values = into_built_values(then_values.into_values())?;
        let else_values = into_built_values(else_values.into_values())?;
        let needs_slot_inference = target.needs_slot_inference();
        return Ok(InlineThenElseOutcome::Complete(InlineThenElseOutput {
            then_span,
            else_span,
            then_range,
            else_range,
            then_values,
            else_values,
            needs_slot_inference,
            result_type_ids: if needs_slot_inference {
                Vec::new()
            } else {
                expected_result_type_ids
            },
            generic_request_ranges,
        }));
    }
    let (
        InlineValues::Single(StatementExpression::Built(then_expr)),
        InlineValues::Single(StatementExpression::Built(else_expr)),
    ) = (then_values, else_values)
    else {
        crate::compiler_bug!(
            CompilerStage::AstConstruction,
            "ready single-result inline branches each own one expression"
        );
    };
    let expected_type_id = expected_result_type_ids.first().copied();
    let then_type = expression_builder
        .view(then_expr)?
        .require_single(ValueReceiverContext::Then)?;
    let else_type = expression_builder
        .view(else_expr)?
        .require_single(ValueReceiverContext::Then)?;

    let result_type_id = if let Some(expected_type_id) = expected_type_id {
        expected_type_id
    } else {
        infer_inline_result_type(
            then_type,
            else_type,
            None,
            type_interner,
            expression_builder.view(then_expr)?.span(),
            receiver_kind,
        )?
    };

    let mismatch_context = receiver_type_mismatch_context(receiver_kind);
    let then_expr = coerce_expression_to_explicit_type_boundary(
        expression_builder.own(then_expr),
        result_type_id,
        type_interner.environment(),
        mismatch_context,
        expression_builder,
    )
    .map(|expression| expression.id())?;
    let else_expr = coerce_expression_to_explicit_type_boundary(
        expression_builder.own(else_expr),
        result_type_id,
        type_interner.environment(),
        mismatch_context,
        expression_builder,
    )
    .map(|expression| expression.id())?;

    Ok(InlineThenElseOutcome::Complete(InlineThenElseOutput {
        then_span,
        else_span,
        then_range,
        else_range,
        then_values: vec![then_expr],
        else_values: vec![else_expr],
        needs_slot_inference: false,
        result_type_ids: if expected_result_type_ids.is_empty() {
            vec![result_type_id]
        } else {
            expected_result_type_ids.to_vec()
        },
        generic_request_ranges,
    }))
}

fn cast_target_context_for_inline_branch(
    expected_type_id: Option<TypeId>,
    type_interner: &AstTypeInterner<'_>,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> CastTargetContext {
    expected_type_id
        .map(|type_id| {
            cast_target_context_for_type_id(
                type_id,
                type_interner.environment(),
                string_table,
                path_fork,
            )
        })
        .unwrap_or(CastTargetContext::None)
}

/// Returns whether the current inline branch authors `else` before its statement ends.
///
/// WHAT: follows only expression-continuation newlines, while still recognising
/// a directly authored multiline `else`.
/// WHY: a later statement's unrelated `else` must not capture this value-if branch.
fn inline_else_follows_before_statement_end(token_stream: &mut AstCursor) -> bool {
    let stop_tokens = [
        TokenTag::ELSE,
        TokenTag::NEWLINE,
        TokenTag::EOF,
        TokenTag::COMMA,
        TokenTag::CLOSE_PARENTHESIS,
        TokenTag::CLOSE_CURLY,
        TokenTag::CASE,
        TokenTag::WHEN,
    ];
    let resume = token_stream.position();
    let follows = inline_else_follows_from_position(token_stream, &stop_tokens);
    token_stream
        .set_position(resume)
        .expect("inline else scan resume stays inside the active parser view");
    follows
}

/// Walk the live cursor forward across expression-continuation newlines.
///
/// The caller owns the single position restore.
fn inline_else_follows_from_position(
    token_stream: &mut AstCursor,
    stop_tokens: &[TokenTag],
) -> bool {
    loop {
        let scan_start = token_stream.position();
        let mut depth = NestingDepth::default();
        while !token_stream.is_at_end() {
            if depth.is_top_level() && stop_tokens.contains(&token_stream.current_tag()) {
                break;
            }
            depth.step_tag(token_stream.current_tag());
            if token_stream.current_tag() == TokenTag::EOF {
                break;
            }
            token_stream.advance();
        }
        if token_stream.is_at_end() {
            return false;
        }

        match token_stream.current_tag() {
            TokenTag::ELSE => return true,
            TokenTag::NEWLINE => {}
            _ => return false,
        }

        // The branch survives this newline only when the expression continues
        // across it, either from the token before or the one after.
        let previous_continues = token_stream.position() > scan_start
            && token_stream
                .previous()
                .is_some_and(|token| token.tag().continues_expression());

        token_stream.advance();
        token_stream.skip_newlines();
        if token_stream.is_at_end() {
            return false;
        }

        let next_tag = token_stream.current_tag();
        if next_tag == TokenTag::ELSE {
            return true;
        }
        if !previous_continues && !next_tag.continues_expression() {
            return false;
        }
    }
}

/// Requires that the current token is `else` and that it is on the same logical line.
fn require_else_inline(token_stream: &AstCursor, then_index: usize) -> InlineThenElseResult<()> {
    if token_stream.current_tag() != TokenTag::ELSE {
        return Err(choices_control_flow::invalid_control_flow_statement(
            InvalidControlFlowStatementReason::ValueIfMissingElse,
            Some(token_stream.current_span()),
        )
        .into());
    }

    if !same_logical_line(token_stream, then_index, token_stream.position()) {
        return Err(choices_control_flow::invalid_control_flow_statement(
            InvalidControlFlowStatementReason::InlineValueIfMultiline,
            Some(token_stream.current_span()),
        )
        .into());
    }

    Ok(())
}

/// Rejects `else then`, which is never valid in inline value-producing `if`.
fn reject_else_then(token_stream: &AstCursor) -> InlineThenElseResult<()> {
    if token_stream.current_tag() == TokenTag::THEN {
        return Err(choices_control_flow::invalid_control_flow_statement(
            InvalidControlFlowStatementReason::InlineValueIfElseThen,
            Some(token_stream.current_span()),
        )
        .into());
    }

    Ok(())
}

/// Rejects a newline immediately after `else` in inline form.
fn reject_newline_after_else(token_stream: &AstCursor) -> InlineThenElseResult<()> {
    if token_stream.current_tag() == TokenTag::NEWLINE {
        return Err(choices_control_flow::invalid_control_flow_statement(
            InvalidControlFlowStatementReason::InlineValueIfMultiline,
            Some(token_stream.current_span()),
        )
        .into());
    }

    Ok(())
}

/// Rejects an empty `else` branch at its first definite boundary.
fn reject_empty_value_after_else(token_stream: &AstCursor) -> InlineThenElseResult<()> {
    if is_missing_produced_value_boundary(token_stream.current_tag()) {
        return Err(choices_control_flow::invalid_control_flow_statement(
            InvalidControlFlowStatementReason::ExpectedValueAfterElse,
            Some(token_stream.current_span()),
        )
        .into());
    }

    Ok(())
}
