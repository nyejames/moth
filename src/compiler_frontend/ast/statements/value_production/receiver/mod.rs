//! Receiving-site parser entrypoint for value-producing control flow.
//!
//! Closed receivers route inline predicates, brace blocks and decisions through the same
//! predicate and arm owners as statements. They install their own result target before any
//! branch body parses. None of these forms become general expressions.

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::directive_wait::DirectiveFrame;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::numeric_construction::StatementExpression;
use crate::compiler_frontend::ast::statements::if_headers::{
    IfHeaderShape, ParsedPredicateHeader, PredicateReceiver, classify_braced_if,
    decision_header_boundary, expected_opening_brace, parse_predicate,
};
use crate::compiler_frontend::ast::statements::value_production::types::{
    ActiveValueProductionTarget, ParsedReceiverValue, ValueReceiverKind,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, token_lexical,
};
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, InvalidControlFlowStatementReason,
};
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::tokens::TokenTag;

mod block_body;
mod block_if;
mod full_match;
mod inline_if;
mod inline_match;
mod inline_then_else;
mod result_type;
mod retained;

pub(crate) use inline_then_else::InlineBranchWait;
pub(crate) use retained::{DeferredValueBlock, RetainedValueBlock, complete_deferred_value_block};
pub(crate) use retained::{NumericValueBlockFrame, resume_deferred_value_block};

use full_match::{ValueMatchHead, ValueMatchParseInput};
use inline_then_else::same_logical_line;

/// Forwards accumulated parser warnings into the outer scope.
///
/// WHAT: drains a local draft bag and emits each warning through the scope context.
/// WHY: branch-local parsing (e.g. `function_body_to_ast`) may produce warnings
/// that belong to the enclosing receiver site.
pub(super) fn emit_collected_warnings(context: &ScopeContext, warnings: DiagnosticBag) {
    for warning in warnings.into_diagnostics() {
        context.emit_warning(warning);
    }
}

/// Shared input for inline and block value-if parsers.
///
/// WHAT: bundles the common state needed after the condition has been parsed.
pub(super) struct ValueIfParseInput<'a, 'b, 'tokens> {
    pub(super) token_stream: &'a mut AstCursor<'tokens>,
    pub(super) context: &'a ScopeContext,
    pub(super) type_interner: &'a mut AstTypeInterner<'b>,
    pub(super) expression_builder: &'a mut AstExpressionBuilder,
    pub(super) const_values: &'a mut ConstValueStore,
    pub(super) target: ActiveValueProductionTarget,
    pub(super) string_table: &'a mut StringTable,
    pub(super) condition: StatementExpression,
    pub(super) span: Option<SourceSpan>,
    pub(super) path_fork: &'a mut PathInternerFork,
}

/// Attempts to parse a value-producing block when the current token is `if` at a
/// closed receiving site.
///
/// WHAT: returns `None` if the current token is not `If`, otherwise parses the value
/// block and returns the resulting expression. The error preserves authored diagnostics and
/// retained-data infrastructure failures until the enclosing AST emission boundary.
#[allow(
    clippy::too_many_arguments,
    reason = "receiver parsing keeps the cursor, scope, expected types, kind and mutable state separate"
)]
pub fn try_parse_value_block_at_receiver(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    expected_result_type_ids: &[TypeId],
    receiver_kind: ValueReceiverKind,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Option<Result<ParsedReceiverValue, ExpressionParseError>> {
    try_parse_value_block_at_receiver_with_target(
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        ActiveValueProductionTarget::known(expected_result_type_ids.to_vec(), receiver_kind),
        string_table,
        path_fork,
    )
    .map(|parsed| {
        parsed.map(|value| match value {
            ParsedReceiverValue::NeedsSlotInference { .. } => {
                crate::compiler_bug!(
                    CompilerStage::AstConstruction,
                    "known receivers must wrap a finished expression; mixed-slot parse results belong to multi-bind"
                )
            }
            value => value,
        })
    })
}

/// Parses a value-producing `if` at a closed receiver using an explicit production target.
///
/// WHAT: the shared structural dispatcher for known and mixed inferred slots.
#[allow(
    clippy::too_many_arguments,
    reason = "shared dispatch keeps the cursor, scope, target and mutable state separate"
)]
pub fn try_parse_value_block_at_receiver_with_target(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    target: ActiveValueProductionTarget,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Option<Result<ParsedReceiverValue, ExpressionParseError>> {
    if token_stream.current_tag() != TokenTag::IF {
        return None;
    }

    Some(parse_value_if(
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        target,
        string_table,
        path_fork,
    ))
}

#[allow(
    clippy::too_many_arguments,
    reason = "the closed receiver supplies its own target and the shared parser state"
)]
fn parse_value_if(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    target: ActiveValueProductionTarget,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<ParsedReceiverValue, ExpressionParseError> {
    let header_index = token_stream.position();
    let span = Some(token_stream.current_span());
    token_stream.advance();

    let boundary = decision_header_boundary(
        token_stream,
        &[
            TokenTag::OPEN_CURLY,
            TokenTag::THEN,
            TokenTag::CATCH,
            TokenTag::NEWLINE,
            TokenTag::EOF,
        ],
    )?;
    let Some((boundary_index, delimiter)) = boundary else {
        return Err(expected_opening_brace(token_stream.current_span()));
    };
    let boundary_span = token_stream.span_at(boundary_index);
    let eof_span = match delimiter {
        TokenTag::EOF => boundary_span
            .or_else(|| {
                boundary_index
                    .checked_sub(1)
                    .and_then(|index| token_stream.span_at(index))
            })
            .or(span),
        TokenTag::NEWLINE => {
            let next = token_stream.after_newlines(boundary_index);
            let next_span = token_stream.span_at(next);
            match token_stream.token_ref_at(next).map(|token| token.tag()) {
                Some(TokenTag::THEN) => return Err(inline_if_multiline(next_span)),
                None | Some(TokenTag::EOF) => next_span.or(boundary_span),
                _ => {
                    return Err(expected_opening_brace(
                        boundary_span.unwrap_or(token_stream.current_span()),
                    ));
                }
            }
        }
        _ => None,
    };
    if let Some(eof_span) = eof_span {
        return Err(token_lexical::unexpected_end_of_file(
            Some(string_table.intern("then, {")),
            Some(eof_span),
        )
        .into());
    }
    if delimiter == TokenTag::THEN {
        if token_stream.position() == boundary_index {
            return Err(choices_control_flow::invalid_control_flow_statement(
                InvalidControlFlowStatementReason::ExpectedConditionAfterIf,
                boundary_span,
            )
            .into());
        }
        if !same_logical_line(token_stream, header_index, boundary_index) {
            return Err(inline_if_multiline(boundary_span));
        }
    }
    if delimiter == TokenTag::OPEN_CURLY {
        let head = match classify_braced_if(token_stream, boundary_index)? {
            IfHeaderShape::Binary => ValueMatchHead::Binary,
            IfHeaderShape::SubjectMatch => ValueMatchHead::Subject,
            IfHeaderShape::Ordered => ValueMatchHead::Ordered,
            IfHeaderShape::Readiness => {
                let when_index = token_stream.after_newlines(boundary_index + 1);
                return Err(choices_control_flow::invalid_control_flow_statement(
                    InvalidControlFlowStatementReason::ReadinessSelectionAsValue,
                    token_stream.span_at(when_index),
                )
                .into());
            }
        };
        return full_match::parse_value_match_at_receiver(
            ValueMatchParseInput {
                token_stream,
                context,
                type_interner,
                expression_builder,
                const_values,
                target,
                string_table,
                span,
                path_fork,
            },
            head,
        );
    }

    let saved =
        context.directive_frame_if(|frame| matches!(frame, DirectiveFrame::ValueDecision(_)));
    let predicate = if let Some(DirectiveFrame::ValueDecision(saved)) = saved {
        token_stream.set_position(saved.position)?;
        saved.predicate.map_scope(|scope| scope.resume(context))
    } else {
        parse_predicate(
            token_stream,
            context,
            type_interner,
            expression_builder,
            const_values,
            &[TokenTag::THEN],
            PredicateReceiver::Value,
            string_table,
            path_fork,
        )?
    };
    let position = token_stream.position();
    match predicate {
        ParsedPredicateHeader::Bool(condition) => {
            let input = ValueIfParseInput {
                token_stream,
                context,
                type_interner,
                expression_builder,
                const_values,
                target,
                string_table,
                condition,
                span,
                path_fork,
            };
            inline_if::parse_inline_value_if(input, position)
        }
        ParsedPredicateHeader::Pattern(predicate) => inline_match::parse_inline_value_match(
            inline_match::InlineValueMatchParseInput {
                token_stream,
                context,
                type_interner,
                expression_builder,
                const_values,
                target,
                string_table,
                predicate: *predicate,
                span,
                path_fork,
            },
            position,
        ),
    }
}

/// Inline branch expressions can suspend inside a template directive. The completed selector
/// must not be parsed again when that expression resumes.
pub(crate) struct ValueDecisionWait {
    position: usize,
    predicate: ParsedPredicateHeader<ScopeContext<()>>,
}

fn retain_inline_predicate(
    error: ExpressionParseError,
    position: usize,
    predicate: ParsedPredicateHeader,
) -> Result<ParsedReceiverValue, ExpressionParseError> {
    DirectiveFrame::retain(Err(error), || {
        DirectiveFrame::ValueDecision(Box::new(ValueDecisionWait {
            position,
            predicate: predicate.map_scope(|scope| scope.suspend()),
        }))
    })
}

fn inline_if_multiline(span: Option<SourceSpan>) -> ExpressionParseError {
    choices_control_flow::invalid_control_flow_statement(
        InvalidControlFlowStatementReason::InlineValueIfMultiline,
        span,
    )
    .into()
}
