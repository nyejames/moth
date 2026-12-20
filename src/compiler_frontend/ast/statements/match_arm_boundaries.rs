//! Token boundaries shared by binary `else:`, `case` and `when` arms.
//!
//! Child parsers consume their own delimiters. At an arm's depth the reserved marker ends the
//! preceding body even when the new header is malformed or starts mid-line.

use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::InvalidMatchArmReason;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::utilities::token_scan::NestingDepth;

pub(crate) fn token_is_line_initial(token_stream: &AstCursor, index: usize) -> bool {
    index == 0
        || token_stream
            .token_ref_at(index - 1)
            .is_some_and(|token| token.tag() == TokenTag::NEWLINE)
}

pub(crate) fn require_line_initial_arm(
    token_stream: &AstCursor,
) -> Result<(), ExpressionParseError> {
    if !token_is_line_initial(token_stream, token_stream.position()) {
        return Err(choices_control_flow::invalid_match_arm(
            InvalidMatchArmReason::ArmMustStartNewLine,
            Some(token_stream.current_span()),
        )
        .into());
    }
    Ok(())
}

pub(crate) fn consume_arm_colon(
    token_stream: &mut AstCursor,
    arm_span: SourceSpan,
) -> Result<(), ExpressionParseError> {
    if token_stream.current_tag() != TokenTag::COLON {
        recover_to_next_arm(token_stream)?;
        return Err(missing_arm_colon(arm_span));
    }
    token_stream.advance();
    Ok(())
}

pub(crate) fn missing_arm_colon(arm_span: SourceSpan) -> ExpressionParseError {
    choices_control_flow::invalid_match_arm(InvalidMatchArmReason::ExpectedArmColon, Some(arm_span))
        .into()
}

/// After a malformed header, leave the next same-depth arm or closer for its owner. Nested
/// conditionals, closure braces and literal bracket contents cannot supply recovery markers.
pub(crate) fn recover_to_next_arm(
    token_stream: &mut AstCursor,
) -> Result<(), InfrastructureFailure> {
    let mut depth = NestingDepth::default();
    let mut inline_values = 0usize;
    while !token_stream.is_at_end() {
        let tag = token_stream.current_tag();
        if depth.is_top_level()
            && tag == TokenTag::THEN
            && !token_is_line_initial(token_stream, token_stream.position())
        {
            inline_values += 1;
        }
        if depth.is_top_level()
            && tag == TokenTag::ELSE
            && inline_values > 0
            && token_stream.peek_next_tag() != Some(TokenTag::COLON)
        {
            inline_values -= 1;
            token_stream.advance();
            continue;
        }
        if tag == TokenTag::EOF
            || (depth.is_top_level()
                && matches!(
                    tag,
                    TokenTag::CASE | TokenTag::WHEN | TokenTag::ELSE | TokenTag::CLOSE_CURLY,
                ))
        {
            break;
        }
        if tag == TokenTag::TEMPLATE_HEAD && token_stream.skip_current_bracket()? {
            continue;
        }
        depth.step_tag(tag);
        token_stream.advance();
    }
    Ok(())
}

pub(crate) fn current_token_ends_match_arm_body(token_stream: &AstCursor) -> bool {
    matches!(
        token_stream.current_tag(),
        TokenTag::NEWLINE
            | TokenTag::CLOSE_CURLY
            | TokenTag::EOF
            | TokenTag::CASE
            | TokenTag::WHEN
            | TokenTag::ELSE
    ) || token_is_line_initial(token_stream, token_stream.position())
}

#[cfg(test)]
#[path = "tests/arm_boundary_tests.rs"]
mod arm_boundary_tests;
