//! Logical-line continuation and authored scope openings.

use crate::compiler_frontend::compiler_messages::SourceScopeConstruct;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::tokenizer::tokens::{TokenIndex, TokenTag};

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
