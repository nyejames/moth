//! Quoted literals and template-body tokenization.
//!
//! Quoted literals and template text have their own delimiter and line-ending
//! rules. The ordinary lexer dispatches to these scanners at their openers.

use crate::compiler_frontend::compiler_messages::InvalidStringEscapeReason;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::{
    self, InvalidCharLiteralCode,
};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::lexer::{
    TokenizeResult, consume_comment_only_brackets, current_source_span, map_token_emit_error,
    source_span_for_bytes,
};
use crate::compiler_frontend::tokenizer::newline_handling::{
    consume_pending_carriage_return_newline, normalize_consumed_carriage_return_newline,
};
use crate::compiler_frontend::tokenizer::tokens::{TokenStream, TokenTag};
use moth_lexical::is_line_break;
use std::iter::Peekable;
use std::ops::Range;
use std::str::Chars;

fn emit_static(stream: &mut TokenStream<'_>, tag: TokenTag) -> TokenizeResult<TokenTag> {
    let source = stream.file_id;
    stream
        .emit_static(tag)
        .map_err(|error| map_token_emit_error(error, source))
}

fn emit_string(
    stream: &mut TokenStream<'_>,
    value: crate::compiler_frontend::symbols::string_interning::StringId,
) -> TokenizeResult<TokenTag> {
    let source = stream.file_id;
    stream
        .emit_string_literal(value)
        .map_err(|error| map_token_emit_error(error, source))
}

fn emit_raw(
    stream: &mut TokenStream<'_>,
    value: crate::compiler_frontend::symbols::string_interning::StringId,
) -> TokenizeResult<TokenTag> {
    let source = stream.file_id;
    stream
        .emit_raw_string(value)
        .map_err(|error| map_token_emit_error(error, source))
}

pub(super) fn tokenize_raw_string(
    stream: &mut TokenStream<'_>,
    string_table: &mut StringTable,
) -> TokenizeResult<TokenTag> {
    let mut token_value = String::new();

    while let Some(ch) = stream.next() {
        if ch == '`' {
            let interned_string = string_table.intern(&token_value);
            return emit_raw(stream, interned_string);
        }

        if ch == '\r' {
            let normalized_char = normalize_consumed_carriage_return_newline(stream);
            token_value.push_str(normalized_char);
            continue;
        }

        token_value.push(ch);
    }

    Err(token_lexical::unterminated_string_literal(Some(current_source_span(stream)?)).into())
}

/// WHAT: lexes a double-quoted string slice, decoding only the supported escapes.
/// WHY: quoted strings implement one defined escape grammar. Unsupported escapes, physical
/// line continuation and trailing backslashes are rejected with typed diagnostics so the
/// span points at the actual mistake rather than the whole literal.
pub(super) fn tokenize_string(
    stream: &mut TokenStream<'_>,
    string_table: &mut StringTable,
) -> TokenizeResult<TokenTag> {
    let mut token_value = String::new();
    loop {
        // Capture the byte offset of the next source character before consuming it so escape
        // diagnostics can span the backslash and its escape body precisely.
        let span_start_byte = stream.byte_offset;

        let Some(ch) = stream.next() else {
            return Err(
                token_lexical::unterminated_string_literal(Some(current_source_span(stream)?))
                    .into(),
            );
        };

        if ch == '\\' {
            // The backslash has been consumed, so the stream now points at the escaped character.
            let after_backslash_byte = stream.byte_offset;

            let Some(&escaped_char) = stream.peek() else {
                // A backslash at end of source never received an escaped character.
                return Err(token_lexical::invalid_string_escape(
                    InvalidStringEscapeReason::TrailingBackslash,
                    Some(source_span_for_bytes(
                        stream,
                        span_start_byte,
                        after_backslash_byte,
                    )?),
                )
                .into());
            };

            // A physical newline after a backslash is a line-continuation attempt, not a
            // supported escape. LF and CRLF continuation are the same source mistake.
            if is_line_break(escaped_char) {
                return Err(token_lexical::invalid_string_escape(
                    InvalidStringEscapeReason::PhysicalNewline,
                    Some(source_span_for_bytes(
                        stream,
                        span_start_byte,
                        after_backslash_byte,
                    )?),
                )
                .into());
            }

            // Consume the escaped character so the unsupported-escape span covers both chars.
            let escaped_char = stream.advance_after_peek(
                "Tokenizer peeked an escaped string character but could not advance the stream.",
            );

            let Some(decoded) = decode_quoted_escape(escaped_char, '"') else {
                return Err(token_lexical::invalid_string_escape(
                    InvalidStringEscapeReason::UnsupportedEscape {
                        escaped: escaped_char,
                    },
                    Some(source_span_for_bytes(
                        stream,
                        span_start_byte,
                        stream.byte_offset,
                    )?),
                )
                .into());
            };
            token_value.push(decoded);
            continue;
        }

        if ch == '"' {
            let interned_string = string_table.intern(&token_value);
            return emit_string(stream, interned_string);
        }

        if ch == '\r' {
            let normalized_char = normalize_consumed_carriage_return_newline(stream);
            token_value.push_str(normalized_char);
            continue;
        }

        token_value.push(ch);
    }
}

fn decode_quoted_escape(escaped: char, quote: char) -> Option<char> {
    match escaped {
        '\\' => Some('\\'),
        'n' => Some('\n'),
        'r' => Some('\r'),
        't' => Some('\t'),
        character if character == quote => Some(quote),
        _ => None,
    }
}

pub(super) fn tokenize_char_literal(stream: &mut TokenStream<'_>) -> TokenizeResult<TokenTag> {
    let start = stream.start_byte_offset;
    let (value, width) = match scan_char_literal(&mut stream.chars) {
        Ok(literal) => literal,
        Err(error) => {
            let span =
                source_span_for_bytes(stream, start + error.bytes.start, start + error.bytes.end)?;
            return Err(token_lexical::invalid_char_literal(
                error.reason,
                error.escaped,
                Some(span),
            )
            .into());
        }
    };

    // Lexical errors discard the stream. On success the scanner has advanced
    // the iterator through the ASCII closing quote, so bring the cursor to it.
    stream.byte_offset = start + width;
    stream.last_char_start = stream.byte_offset - 1;
    let source = stream.file_id;
    stream
        .emit_char(value)
        .map_err(|error| map_token_emit_error(error, source))
}

/// Width of a complete Char after its opening quote, for source-listing presentation.
pub(crate) fn char_literal_tail_width(tail: &str) -> Option<usize> {
    let (_, width) = scan_char_literal(&mut tail.chars().peekable()).ok()?;
    Some(width as usize - 1)
}

struct CharLiteralError {
    reason: InvalidCharLiteralCode,
    bytes: Range<u32>,
    escaped: Option<char>,
}

impl CharLiteralError {
    fn new(reason: InvalidCharLiteralCode, bytes: Range<u32>) -> Self {
        Self {
            reason,
            bytes,
            escaped: None,
        }
    }
}

/// The opener was already consumed. Widths and errors count from that quote,
/// so decoded scalars never determine source offsets.
fn scan_char_literal(chars: &mut Peekable<Chars<'_>>) -> Result<(char, u32), CharLiteralError> {
    use InvalidCharLiteralCode::{
        Empty, EscapedPhysicalNewline, MissingClosingQuote, MissingClosingQuoteBeforeLineBreak,
        PhysicalNewline, TrailingBackslash, UnexpectedScalar, UnsupportedEscape,
    };

    let (value, after_value) = match chars.next() {
        None => return Err(CharLiteralError::new(MissingClosingQuote, 1..1)),
        Some('\'') => return Err(CharLiteralError::new(Empty, 0..2)),
        Some('\\') => {
            let Some(escaped) = chars.peek().copied() else {
                return Err(CharLiteralError::new(TrailingBackslash, 1..2));
            };
            if is_line_break(escaped) {
                return Err(CharLiteralError::new(EscapedPhysicalNewline, 1..2));
            }
            chars.next();
            let end = 2 + escaped.len_utf8() as u32;
            let Some(decoded) = decode_quoted_escape(escaped, '\'') else {
                return Err(CharLiteralError {
                    reason: UnsupportedEscape,
                    bytes: 1..end,
                    escaped: Some(escaped),
                });
            };
            (decoded, end)
        }
        Some(character) if is_line_break(character) => {
            let width = if character == '\r' && chars.peek() == Some(&'\n') {
                2
            } else {
                1
            };
            return Err(CharLiteralError::new(PhysicalNewline, 1..1 + width));
        }
        Some(character) => (character, 1 + character.len_utf8() as u32),
    };

    let (reason, width) = match chars.peek().copied() {
        Some('\'') => {
            chars.next();
            return Ok((value, after_value + 1));
        }
        None => (MissingClosingQuote, 0),
        Some(character) if is_line_break(character) => (MissingClosingQuoteBeforeLineBreak, 0),
        Some(character) => (UnexpectedScalar, character.len_utf8() as u32),
    };
    Err(CharLiteralError::new(
        reason,
        after_value..after_value + width,
    ))
}

/// Tokenize one run of body text up to the next child bracket or the body's own `]`.
///
/// Comment-only brackets don't split the run. The text on both sides therefore reaches
/// formatting, layout and slot routing exactly as it would without the comment.
pub(super) fn tokenize_template_body(
    current_char: char,
    stream: &mut TokenStream<'_>,
    string_table: &mut StringTable,
) -> TokenizeResult<TokenTag> {
    let mut token_value = String::new();
    append_template_body_char(current_char, &mut token_value, stream);

    while let Some(ch) = stream.peek() {
        match ch {
            '[' => {
                let before_opening = stream.source_position();
                stream.next();
                if consume_comment_only_brackets(stream) {
                    continue;
                }
                stream.rewind(before_opening);
                break;
            }

            ']' => break,

            '\r' => {
                let normalized_char = consume_pending_carriage_return_newline(stream);
                token_value.push_str(normalized_char);
            }

            _ => {
                let next_char = stream.advance_after_peek(
                    "Tokenizer peeked a template-body character but could not advance the stream.",
                );
                token_value.push(next_char);
            }
        }
    }

    let interned_string = string_table.intern(&token_value);
    emit_string(stream, interned_string)
}

fn append_template_body_char(
    current_char: char,
    token_value: &mut String,
    stream: &mut TokenStream<'_>,
) {
    match current_char {
        '\r' => token_value.push_str(normalize_consumed_carriage_return_newline(stream)),
        _ => token_value.push(current_char),
    }
}

pub(super) fn tokenize_code_template_body(
    current_char: char,
    stream: &mut TokenStream<'_>,
    string_table: &mut StringTable,
) -> TokenizeResult<TokenTag> {
    // `$code` template bodies treat square brackets as literal code characters.
    // The template only closes when the running bracket counts become balanced.
    if current_char == ']' && stream.template_body_next_close_balances_brackets() {
        stream.register_template_body_close_square_bracket();
        stream.pop_template_mode();
        return emit_static(stream, TokenTag::TEMPLATE_CLOSE);
    }

    let mut token_value = String::new();
    append_code_template_body_char(current_char, &mut token_value, stream);

    while let Some(&ch) = stream.peek() {
        if ch == ']' && stream.template_body_next_close_balances_brackets() {
            break;
        }

        let next_char = stream.advance_after_peek(
            "Tokenizer peeked a code-template body character but could not advance the stream.",
        );

        append_code_template_body_char(next_char, &mut token_value, stream);
    }

    let interned_string = string_table.intern(&token_value);
    emit_string(stream, interned_string)
}

fn append_code_template_body_char(
    ch: char,
    token_value: &mut String,
    stream: &mut TokenStream<'_>,
) {
    match ch {
        '[' => stream.register_template_body_open_square_bracket(),
        ']' => stream.register_template_body_close_square_bracket(),
        '\r' => {
            let normalized_char = normalize_consumed_carriage_return_newline(stream);
            token_value.push_str(normalized_char);
            return;
        }
        _ => {}
    }

    token_value.push(ch);
}
