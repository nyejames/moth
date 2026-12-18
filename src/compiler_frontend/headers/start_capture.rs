//! Implicit entry body capture.
//!
//! Records source-owned token ranges for non-header top-level tokens and bracket fragments.
//! WHY: only the active root executes top-level runtime code; ordinary source executable code must
//! be rejected before AST lowering, while a reached foreign root's body is discarded after
//! balancing.

use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::headers::types::HeaderParseFailure;
use crate::compiler_frontend::source::SourceId;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::tokens::{
    TokenCursor, TokenIndex, TokenRange, TokenRef, TokenTag,
};
use crate::compiler_frontend::utilities::token_scan::{
    consume_balanced_template_region_from_source, innermost_unclosed_delimiter,
    unclosed_delimiter_eof_diagnostic,
};

/// Complete pairs can be captured from their opener or the token after it. Without a pair,
/// the caller has consumed the opener and the scan locates the innermost unclosed delimiter.
pub(super) fn capture_entry_bracket_range(
    opening: TokenRef<'_>,
    cursor: &mut TokenCursor<'_>,
    file_id: SourceId,
    string_table: &mut StringTable,
) -> Result<TokenRange, HeaderParseFailure> {
    if opening.source() != file_id || opening.tag() != TokenTag::TEMPLATE_HEAD {
        return Err(HeaderParseFailure::Infrastructure(
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "runtime template opening does not match its canonical header identity",
            ),
        ));
    }
    let source = cursor.source_tokens();
    let end = if let Some(close) = source.bracket_closer(opening.index()) {
        // A retained closer addresses a token, so its exclusive endpoint fits the owner.
        let end = TokenIndex::from_raw(close.raw() + 1);
        cursor.set_position(end).map_err(|error| {
            HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                format!("runtime bracket capture exceeded its canonical cursor: {error:?}"),
            ))
        })?;
        end
    } else {
        consume_balanced_template_region_from_source(
            cursor,
            opening,
            |_| {},
            |eof| {
                let unclosed = innermost_unclosed_delimiter(source, opening.index(), eof.index());
                unclosed_delimiter_eof_diagnostic(
                    unclosed,
                    Some(eof.source_span()),
                    Some("]"),
                    string_table,
                )
                .into()
            },
            HeaderParseFailure::Infrastructure,
        )?
    };
    TokenRange::try_new_for(cursor.source_tokens(), opening.index(), end).map_err(|error| {
        HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            format!("runtime template source range exceeded its canonical owner: {error:?}",),
        ))
    })
}
