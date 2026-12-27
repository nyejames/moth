//! Common language-mismatch mistakes in expression position.
//!
//! WHAT: Detects patterns like `==`, `!=`, `&&`, `||`, `!expr`, `&expr` that
//! users from C-family languages write when they first encounter Moth.
//!
//! WHY: Once neighbouring operator tokens are proven adjacent in the source these are
//! unambiguous syntax errors. Catching them early with specific guidance prevents confusion before
//! generic "invalid token" messages waste the user's time.

use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::compiler_messages::{
    CommonSyntaxMistakeReason, InvalidExpressionReason, SymbolicSpacingConstruct,
    SymbolicSpacingError,
};
use crate::compiler_frontend::source::{LocalSpan, SourceSpan};
use crate::compiler_frontend::tokenizer::lexer::missing_whitespace_side;
use crate::compiler_frontend::tokenizer::tokens::{TokenRef, TokenTag};

/// Detect a C-family operator beginning at the parser-coordinate token `start`.
///
/// WHAT: recognises `==`, `===`, `!=`, `&&` and `||`, and spans the whole authored lexeme.
/// WHY: several named-field and named-argument parsers consume the first `=` before expression
/// parsing sees the second one. Keeping the recogniser here gives every caller the same answer and
/// the same highlighted operator.
///
/// Tags alone cannot prove one lexeme, because `= =` and `! =` carry the same tag sequence. The
/// repair is reported only when every token of the run is adjacent in the source, so the span
/// covers the authored operator and never the bytes between two separate tokens.
pub(crate) fn c_family_operator_mistake_at(
    token_stream: &AstCursor,
    start: usize,
) -> Option<DiagnosticDraft> {
    let tokens = (start..).map_while(|index| token_stream.token_ref_at(index));
    let (reason, span) = c_family_operator(tokens)?;
    Some(token_lexical::common_syntax_mistake(reason, Some(span)))
}

/// Recognise one contiguous operator inside the caller's token window.
pub(crate) fn c_family_operator<'a>(
    mut tokens: impl Iterator<Item = TokenRef<'a>>,
) -> Option<(CommonSyntaxMistakeReason, SourceSpan)> {
    let first = tokens.next()?;
    let (continuation, reason) = match first.tag() {
        TokenTag::ASSIGN => (
            TokenTag::ASSIGN,
            CommonSyntaxMistakeReason::EqualityOperator,
        ),
        TokenTag::BANG => (
            TokenTag::ASSIGN,
            CommonSyntaxMistakeReason::InequalityOperator,
        ),
        TokenTag::AMPERSAND => (
            TokenTag::AMPERSAND,
            CommonSyntaxMistakeReason::LogicalAndOperator,
        ),
        TokenTag::TYPE_PARAMETER_BRACKET => (
            TokenTag::TYPE_PARAMETER_BRACKET,
            CommonSyntaxMistakeReason::LogicalOrOperator,
        ),
        _ => return None,
    };
    let mut last = tokens.next()?;
    if last.tag() != continuation || !tokens_are_adjacent(first, last) {
        return None;
    }
    let start = first.span().inline_range()?.start();
    let end = last.span().inline_range()?.end();
    let mut span = LocalSpan::exact_inline(start, end - start)?;
    if first.tag() == TokenTag::ASSIGN {
        for token in tokens {
            if token.tag() != continuation || !tokens_are_adjacent(last, token) {
                break;
            }
            let Some(widened) = token
                .span()
                .inline_range()
                .and_then(|range| LocalSpan::exact_inline(start, range.end() - start))
            else {
                // A long run is still an operator even if its full span requires extended storage.
                break;
            };
            span = widened;
            last = token;
        }
    }

    Some((reason, SourceSpan::new(first.source(), span)))
}

/// Tags do not prove adjacency. An extended span which cannot resolve inline
/// keeps the ordinary token diagnostic instead of inventing an operator.
pub(crate) fn tokens_are_adjacent(left: TokenRef<'_>, right: TokenRef<'_>) -> bool {
    left.source() == right.source()
        && left.span().inline_range().is_some_and(|left_range| {
            right
                .span()
                .inline_range()
                .is_some_and(|right_range| left_range.end() == right_range.start())
        })
}

/// The lexer retains `...` as two tokens; only adjacent dots form the typo.
pub(crate) fn spread_typo_span(cursor: &AstCursor<'_>) -> Option<SourceSpan> {
    spread_typo_token_span(cursor.current()?, cursor.token_ref_at_offset(1)?)
}

/// Map types and entries require outer whitespace around an arrow that callables may write tight.
pub(crate) fn map_arrow_spacing_error(arrow: TokenRef<'_>) -> Option<DiagnosticDraft> {
    let shape = arrow.shape();
    let missing =
        missing_whitespace_side(shape.arrow_left_attached(), shape.arrow_right_attached())?;
    Some(token_lexical::common_syntax_mistake(
        CommonSyntaxMistakeReason::InvalidSymbolicSpacing {
            error: SymbolicSpacingError {
                construct: SymbolicSpacingConstruct::MapArrow,
                missing,
            },
        },
        Some(arrow.source_span()),
    ))
}

pub(crate) fn spread_typo_token_span(
    spread: TokenRef<'_>,
    next: TokenRef<'_>,
) -> Option<SourceSpan> {
    if next.tag() != TokenTag::DOT || !tokens_are_adjacent(spread, next) {
        return None;
    }
    let start = spread.span().inline_range()?.start();
    let end = next.span().inline_range()?.end();
    Some(SourceSpan::new(
        spread.source(),
        LocalSpan::exact_inline(start, end - start)?,
    ))
}

pub(crate) fn misplaced_spread_error(cursor: &AstCursor<'_>) -> DiagnosticDraft {
    let (reason, span) = match spread_typo_span(cursor) {
        Some(span) => (InvalidExpressionReason::SpreadTypo, span),
        None => (
            InvalidExpressionReason::MisplacedSpread,
            cursor.current_span(),
        ),
    };
    token_lexical::invalid_expression(reason, Some(span))
}

/// Report an equality whose first `=` a separator parser is about to consume.
///
/// Declaration defaults, typed declarations and assignment targets own the first `=` as
/// punctuation. Checking before they advance keeps the whole authored operator visible instead of
/// leaving expression parsing to report a lone `=` at the second character.
///
/// The tokens must be adjacent in the source, so `name = = value` keeps the ordinary diagnostic
/// rather than claiming the user wrote `==`.
pub(crate) fn separator_equality_mistake(
    first: Option<TokenRef<'_>>,
    second: Option<TokenRef<'_>>,
    third: Option<TokenRef<'_>>,
) -> Option<DiagnosticDraft> {
    let first = first.filter(|token| token.tag() == TokenTag::ASSIGN)?;
    let tokens = [Some(first), second, third]
        .into_iter()
        .map_while(|token| token);
    let (reason, span) = c_family_operator(tokens)?;
    Some(token_lexical::common_syntax_mistake(reason, Some(span)))
}

/// Find a C-family operator in the small window a statement or field parser is inspecting.
///
/// WHAT: tries the current parser-coordinate position and the two positions after it.
/// WHY: segmented cursors and already-consumed separators disagree with the canonical token index
/// by one in different contexts. Scanning the local window keeps every caller on one recogniser.
pub(crate) fn c_family_operator_mistake_near(token_stream: &AstCursor) -> Option<DiagnosticDraft> {
    let position = token_stream.position();
    (0..=2).find_map(|offset| {
        c_family_operator_mistake_at(token_stream, position.saturating_add(offset))
    })
}

/// Check for common expression-position mistakes before falling back to a generic error.
///
/// WHAT: inspects the current token (and sometimes the next token) for patterns
/// that are valid in other languages but not in Moth.
///
/// Returns `Some(diagnostic)` when a known mistake is detected, `None` otherwise.
pub(crate) fn check_expression_common_mistake(
    token_stream: &AstCursor,
    expression_is_empty: bool,
) -> Option<DiagnosticDraft> {
    let current = token_stream.current_tag();
    let location = token_stream.current_span();

    if let Some(diagnostic) = c_family_operator_mistake_at(token_stream, token_stream.position()) {
        return Some(diagnostic);
    }

    match current {
        // `!` used as boolean negation (not fallible handling)
        // Fallible handling `!` is parsed as a postfix suffix after the primary expression,
        // so encountering `Bang` at the start of an operand or after an operator means
        // the user is trying to use it as unary negation.
        TokenTag::BANG if expression_is_empty => Some(token_lexical::common_syntax_mistake(
            CommonSyntaxMistakeReason::BooleanBangNegation,
            Some(location),
        )),

        // Single `=` in expression position where it is not valid.
        // `=` is only valid in declarations and assignments (statement position).
        TokenTag::ASSIGN => Some(token_lexical::common_syntax_mistake(
            CommonSyntaxMistakeReason::ExpressionAssignment,
            Some(location),
        )),

        // Single `&` in expression position (likely Rust borrow attempt)
        TokenTag::AMPERSAND if expression_is_empty => Some(token_lexical::common_syntax_mistake(
            CommonSyntaxMistakeReason::RustBorrowPrefix,
            Some(location),
        )),

        // `as` outside its three supported domains
        TokenTag::AS => Some(token_lexical::common_syntax_mistake(
            CommonSyntaxMistakeReason::InvalidAsOperator,
            Some(location),
        )),

        _ => None,
    }
}
