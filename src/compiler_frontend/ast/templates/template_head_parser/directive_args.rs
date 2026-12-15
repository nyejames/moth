//! Template-head directive operand parsing.
//!
//! WHAT:
//! - Recognises the one optional compile-time operand that may follow a directive name.
//! - Rejects operands after directives that take none.
//! - Rejects the removed call shape `$name(...)`.
//!
//! WHY:
//! - Every directive shares one operand grammar: `$name` or `$name value`. A directive never owns
//!   a parenthesised argument list, so the shared call-argument parser stays out of this path.
//!
//! ## Ownership boundary
//!
//! - **This module** owns directive-level lookahead for the operand boundary and the diagnostic
//!   for a removed call shape.
//! - **The head expression owner** parses the operand expression itself.
//! - **Slot modules** own slot schema and composition; they do not parse tokens.

use super::head_parser::parse_directive_operand_expression;
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::directive_wait::{DirectiveFrame, DirectiveWait};
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, OwnedExpr,
};
use crate::compiler_frontend::ast::expressions::parse_expression_input::ExpressionParseResources;
use crate::compiler_frontend::ast::field_access::StoredTemplateUse;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_messages::InvalidTemplateDirectiveReason;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::value_mode::ValueMode;

/// Typed result shared by directive-operand parsing helpers.
type DirectiveArgsResult<T> = Result<T, TemplateError>;

/// Identifies the boundaries that end a bare directive.
///
/// An operand begins on the directive's line, so a newline also ends the bare form. Balanced
/// operand values may still continue over later lines once the operand has started. Slot and
/// decorator targets keep their own trailing-token rules and never reach this lookahead.
fn directive_operand_ends_at(tag: TokenTag) -> bool {
    matches!(
        tag,
        TokenTag::TEMPLATE_CLOSE
            | TokenTag::START_TEMPLATE_BODY
            | TokenTag::COLON
            | TokenTag::COMMA
            | TokenTag::CLOSE_CURLY
            | TokenTag::ELSE
            | TokenTag::END
            | TokenTag::NEWLINE
            | TokenTag::EOF
    )
}

/// Rejects any operand written after a directive whose contract takes none.
pub(crate) fn reject_directive_operand(
    directive_name: StringId,
    token_stream: &AstCursor,
) -> DirectiveArgsResult<()> {
    let Some(next_tag) = token_stream.peek_next_tag() else {
        return Ok(());
    };
    if directive_operand_ends_at(next_tag) {
        return Ok(());
    }

    Err(with_operand_span(
        token_stream,
        templates::invalid_template_directive(
            Some(directive_name),
            InvalidTemplateDirectiveReason::UnexpectedArguments,
            None,
        ),
    )
    .into())
}

/// Parses the optional single compile-time operand that follows a directive name.
///
/// The caller stays on the directive token. `Ok(None)` leaves the cursor unchanged. A successful
/// operand parse leaves the cursor after the expression so the head parser continues at the
/// separator or body boundary.
#[allow(
    clippy::too_many_arguments,
    reason = "operand parsing keeps the directive name and the head expression owners as separate borrows"
)]
pub(crate) fn parse_optional_directive_operand(
    directive_name: StringId,
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> DirectiveArgsResult<Option<ExprId>> {
    let Some(next_tag) = token_stream.peek_next_tag() else {
        return Ok(None);
    };
    if directive_operand_ends_at(next_tag) {
        return Ok(None);
    }

    // The removed call spelling must not fall through to a generic expression error: an attached
    // `(` is a directive-shaped mistake. A whitespace-separated parenthesised value stays an
    // ordinary operand so a directive whose contract permits a record can accept one.
    if next_tag == TokenTag::OPEN_PARENTHESIS && parenthesis_attaches_to_directive(token_stream) {
        return Err(with_operand_span(
            token_stream,
            templates::invalid_template_directive(
                Some(directive_name),
                InvalidTemplateDirectiveReason::UnexpectedArguments,
                None,
            ),
        )
        .into());
    }

    token_stream.advance();
    let expression = parse_directive_operand_expression(
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        &ValueMode::ImmutableOwned,
        string_table,
        path_fork,
        StoredTemplateUse::ORDINARY,
        crate::compiler_frontend::type_coercion::parse_context::ExpectedType::Infer,
    )?;

    // A directive owns at most one operand. The operand parser stops before a second operand so
    // this boundary reports the extra value with the directive's name and span; ordinary
    // expression positions keep the shared missing-operator diagnostic for the same tokens.
    let following_tag = token_stream.current_tag();
    if !directive_operand_ends_at(following_tag) {
        return Err(with_current_token_span(
            token_stream,
            templates::invalid_template_directive(
                Some(directive_name),
                InvalidTemplateDirectiveReason::UnexpectedArguments,
                None,
            ),
        )
        .into());
    }

    Ok(Some(expression.id()))
}

/// Complete a declaration-owned operand before the caller installs its value.
/// On resumption the enclosing frames have already checked the delimiter;
/// only the typed operand, not the parser, needs to run again.
pub(super) fn declaration_operand(
    name: StringId,
    resources: ExpressionParseResources<'_, '_, '_>,
    parse: impl FnOnce(ExpressionParseResources<'_, '_, '_>) -> Result<OwnedExpr, ExpressionParseError>,
) -> Result<OwnedExpr, ExpressionParseError> {
    let declaration_scope = resources.scope_context.directive_operand_scope();
    let context = declaration_scope
        .as_ref()
        .unwrap_or(resources.scope_context);
    let operand = if let Some(DirectiveFrame::Operand(operand, end)) =
        context.directive_frame_if(|frame| matches!(frame, DirectiveFrame::Operand(..)))
    {
        resources.token_stream.set_position(end)?;
        operand
    } else {
        let operand = parse(ExpressionParseResources {
            scope_context: context,
            token_stream: resources.token_stream,
            type_interner: resources.type_interner,
            expression_builder: resources.expression_builder,
            const_values: resources.const_values,
            string_table: resources.string_table,
            path_fork: resources.path_fork,
            ..resources
        })?;
        reject_extra_directive_operand(name, resources.token_stream)?;
        if context.schedules_required_calls() {
            let callees = crate::compiler_frontend::ast::const_values::required_calls::required_const_callees(
                operand.id(), resources.expression_builder, context,
            )?;
            if callees.is_empty() {
                return Ok(operand);
            }
            return Err(ExpressionParseError::DirectiveOperand(Box::new(
                DirectiveWait {
                    scope: None,
                    callees,
                    frames: vec![DirectiveFrame::Operand(
                        operand,
                        resources.token_stream.position(),
                    )],
                },
            )));
        }
        operand
    };
    if !context.retains_required_calls() {
        return Ok(operand);
    }
    Ok(
        crate::compiler_frontend::ast::expressions::eval_expression::complete_required_const_calls(
            context,
            operand,
            resources.type_interner.environment(),
            resources.expression_builder,
            resources.const_values,
            resources.string_table,
            resources.path_fork,
        )?,
    )
}

/// Rejects a second operand written after a structural directive's own value.
///
/// WHAT: the same operand-boundary test that `parse_optional_directive_operand` applies, exposed
///       for the directives whose operand is parsed by a dedicated entry (`$before`, `$after`,
///       `$slot` defaults).
/// WHY: every directive owns exactly one operand, so a second value must report the directive's
///      own extra-operand diagnostic instead of the expression parser's missing operator.
pub(super) fn reject_extra_directive_operand(
    directive_name: StringId,
    token_stream: &AstCursor,
) -> DirectiveArgsResult<()> {
    if directive_operand_ends_at(token_stream.current_tag()) {
        return Ok(());
    }

    Err(with_current_token_span(
        token_stream,
        templates::invalid_template_directive(
            Some(directive_name),
            InvalidTemplateDirectiveReason::UnexpectedArguments,
            None,
        ),
    )
    .into())
}

/// Rejects the removed call shape `$name(...)` when the attached `(` is already the current token.
///
/// WHAT: the same `(`-attachment test `parse_optional_directive_operand` applies before an
///       operand, for directives that advance past their own name first.
/// WHY: a directive never owns a parenthesised argument list, and a whitespace-separated value
///      may still be a legitimate grouped operand.
pub(super) fn reject_attached_call_parenthesis(
    directive_name: StringId,
    token_stream: &AstCursor,
) -> DirectiveArgsResult<()> {
    let attached = token_stream
        .token_ref_at_offset(0)
        .is_some_and(|token| token.shape().open_parenthesis_is_attached());
    if token_stream.current_tag() != TokenTag::OPEN_PARENTHESIS || !attached {
        return Ok(());
    }

    Err(with_current_token_span(
        token_stream,
        templates::invalid_template_directive(
            Some(directive_name),
            InvalidTemplateDirectiveReason::UnexpectedArguments,
            None,
        ),
    )
    .into())
}

/// Reports whether the `(` after the directive name is written as a call.
fn parenthesis_attaches_to_directive(token_stream: &AstCursor) -> bool {
    token_stream
        .token_ref_at_offset(1)
        .is_some_and(|token| token.shape().open_parenthesis_is_attached())
}

/// Attach the authored span of the operand position to a directive syntax diagnostic.
fn with_operand_span(token_stream: &AstCursor, mut diagnostic: DiagnosticDraft) -> DiagnosticDraft {
    if diagnostic.primary_span().is_none() {
        let operand_span = token_stream
            .token_ref_at_offset(1)
            .map(|token| token.source_span());
        diagnostic.set_primary_span(operand_span);
    }
    diagnostic
}

/// Attach the authored span of the token the cursor currently owns.
fn with_current_token_span(
    token_stream: &AstCursor,
    mut diagnostic: DiagnosticDraft,
) -> DiagnosticDraft {
    if diagnostic.primary_span().is_none() {
        diagnostic.set_primary_span(Some(token_stream.current_span()));
    }
    diagnostic
}
