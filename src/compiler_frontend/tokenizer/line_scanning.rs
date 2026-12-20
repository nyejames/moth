//! Logical-line continuation and retained physical-line evidence for declaration closers.

use crate::compiler_frontend::compiler_messages::SourceScopeConstruct;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::tokenizer::tokens::{SourceTokens, TokenIndex, TokenTag};

/// Whether the previous token needs the next physical line as part of its expression.
pub(crate) fn tag_continues_into_next_line(tag: TokenTag) -> bool {
    tag.continues_expression() && !matches!(tag, TokenTag::END | TokenTag::TYPE_PARAMETER_BRACKET)
}

/// Authored body opener retained until its owner consumes the matching brace or reports it missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScopeOpening {
    /// The canonical token that opened the construct.
    pub(crate) opener: TokenIndex,
    /// The span that labels the construct that opened.
    pub(crate) label_span: SourceSpan,
    /// The construct this opener began, named by an end-of-file report.
    pub(crate) construct: SourceScopeConstruct,
}

/// How a scope closer sits on its physical line.
///
/// Choice and trait shells still share a `;` closer until they migrate to their own grouped syntax.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloserPlacement {
    /// The closer shares its physical line with the scope's opening site.
    Inline,
    /// The closer begins its own physical line.
    Standalone,
    /// Another `;` closes a scope directly before this one on the same line.
    AdditionalCloser { previous_closer: SourceSpan },
    /// The closer's line holds authored code after the opening site but before the closer.
    AfterCode,
}

/// What follows a scope closer on its physical line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloserTrailing {
    /// Only whitespace or a comment follows, or the line ends at the closer.
    LineEnd,
    /// Another `;` follows the closer on the same physical line.
    AdditionalCloser { closer: SourceSpan },
    /// Authored code follows the closer on the same physical line.
    Content { first: SourceSpan },
}

/// Whether a physical line break lies strictly between two canonical source tokens.
///
/// WHAT: walks backward from `later` to `earlier`, stopping at the first `NEWLINE` token or at a
///       token whose owned source text crosses a line.
/// WHY: the retained token stream already records every authored line break except those inside
///       quoted strings, raw strings, template-body text and discarded template bodies. The
///       lexer flags the token that owns each of those runs, so this walk is exact without a
///       source scan or a second line table. It is bounded by the later token's own physical
///       line whenever the answer is needed for a misplaced multiline closer, and by the
///       scope's opening site otherwise.
pub(crate) fn has_physical_line_break_between(
    tokens: &SourceTokens,
    earlier: TokenIndex,
    later: TokenIndex,
) -> bool {
    let mut index = later.index();
    while let Some(previous) = index.checked_sub(1) {
        if previous <= earlier.index() {
            return false;
        }
        let Some(previous_index) = TokenIndex::try_from_index(previous) else {
            return false;
        };
        let Ok(token) = tokens.token(previous_index) else {
            return false;
        };
        let shape = token.shape();
        if shape.tag() == TokenTag::NEWLINE || shape.contains_line_break() {
            return true;
        }
        index = previous;
    }
    false
}

/// Classify the closer at `closer` against the opening site at `opening`.
///
/// WHAT: a closer that directly follows another `;` is an additional closer; a closer directly
///       after a `NEWLINE` stands alone; otherwise the closer is inline only when its opening
///       site shares its physical line.
/// WHY: a preceding `NEWLINE` makes the `;` standalone, but a preceding `;` on the same
///      line is never legal.
///
/// `None` means the closer had no canonical predecessor, which cannot happen for authored source.
pub(crate) fn closer_placement(
    tokens: &SourceTokens,
    opening: TokenIndex,
    closer: TokenIndex,
) -> Option<CloserPlacement> {
    let previous_index = TokenIndex::try_from_index(closer.index().checked_sub(1)?)?;
    let previous = tokens.token(previous_index).ok()?;
    if previous.tag() == TokenTag::END {
        return Some(CloserPlacement::AdditionalCloser {
            previous_closer: previous.source_span(),
        });
    }
    if previous.tag() == TokenTag::NEWLINE {
        return Some(CloserPlacement::Standalone);
    }
    if has_physical_line_break_between(tokens, opening, closer) {
        Some(CloserPlacement::AfterCode)
    } else {
        Some(CloserPlacement::Inline)
    }
}

/// Classify the token that follows the closer at `closer`.
///
/// A newline or EOF ends the line. Another `;` is an additional Alpha closer and
/// any other token is authored content.
pub(crate) fn closer_trailing(tokens: &SourceTokens, closer: TokenIndex) -> CloserTrailing {
    let Some(next_index) = closer
        .index()
        .checked_add(1)
        .and_then(TokenIndex::try_from_index)
    else {
        return CloserTrailing::LineEnd;
    };
    let Ok(next) = tokens.token(next_index) else {
        return CloserTrailing::LineEnd;
    };
    match next.tag() {
        TokenTag::NEWLINE | TokenTag::EOF => CloserTrailing::LineEnd,
        TokenTag::END => CloserTrailing::AdditionalCloser {
            closer: next.source_span(),
        },
        _ => CloserTrailing::Content {
            first: next.source_span(),
        },
    }
}

/// Report any authored content after a declaration closer on the same line.
fn closer_trailing_diagnostic(
    tokens: &SourceTokens,
    closer: TokenIndex,
    closer_span: SourceSpan,
) -> Option<DiagnosticDraft> {
    use crate::compiler_frontend::compiler_messages::InvalidScopeLayoutReason;
    use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
    use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;

    match closer_trailing(tokens, closer) {
        CloserTrailing::LineEnd => None,
        CloserTrailing::AdditionalCloser {
            closer: extra_closer,
        } => Some(
            token_lexical::invalid_scope_layout(
                InvalidScopeLayoutReason::AdditionalCloserOnLine,
                Some(extra_closer),
            )
            .with_label(
                Some(closer_span),
                Some(LabelDraftMessage::ScopeCloserBeforeThis),
            ),
        ),
        CloserTrailing::Content { first } => Some(
            token_lexical::invalid_scope_layout(
                InvalidScopeLayoutReason::ContentAfterCloser,
                Some(first),
            )
            .with_label(
                Some(closer_span),
                Some(LabelDraftMessage::ScopeCloserBeforeThis),
            ),
        ),
    }
}

/// Apply the shared Alpha `;` layout contract at its effective opening site.
///
/// `opening_span` labels the authored declaration opener.
pub(crate) fn closer_layout_diagnostic(
    tokens: &SourceTokens,
    opening: TokenIndex,
    opening_span: SourceSpan,
    closer: TokenIndex,
    closer_span: SourceSpan,
) -> Option<DiagnosticDraft> {
    use crate::compiler_frontend::compiler_messages::InvalidScopeLayoutReason;
    use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
    use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;

    match closer_placement(tokens, opening, closer) {
        Some(CloserPlacement::AdditionalCloser { previous_closer }) => {
            return Some(
                token_lexical::invalid_scope_layout(
                    InvalidScopeLayoutReason::AdditionalCloserOnLine,
                    Some(closer_span),
                )
                .with_label(
                    Some(previous_closer),
                    Some(LabelDraftMessage::ScopeCloserBeforeThis),
                ),
            );
        }
        Some(CloserPlacement::AfterCode) => {
            return Some(
                token_lexical::invalid_scope_layout(
                    InvalidScopeLayoutReason::MultilineCloserAfterCode,
                    Some(closer_span),
                )
                .with_label(
                    Some(opening_span),
                    Some(LabelDraftMessage::ScopeOpenerStartsHere),
                ),
            );
        }
        Some(CloserPlacement::Inline | CloserPlacement::Standalone) | None => {}
    }

    closer_trailing_diagnostic(tokens, closer, closer_span)
}

#[cfg(test)]
#[path = "tests/line_scanning_tests.rs"]
mod line_scanning_tests;
