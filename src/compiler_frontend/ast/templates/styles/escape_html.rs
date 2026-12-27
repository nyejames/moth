//! HTML text encoding for rendered template bodies, placed URLs, `$code` and the document shell.

use crate::compiler_frontend::ast::templates::template::Formatter;
use crate::compiler_frontend::style_directives::StyleDirectiveArgumentValue;

/// Writes `text` with the five ASCII HTML-sensitive bytes escaped.
///
/// WHAT: copies safe UTF-8 slice batches between the escape bytes and replaces only
///       `& < > " '` with their named entities.
/// WHY: every replacement byte is ASCII, so the byte indexes between escapes stay
///      valid UTF-8 boundaries and plain text is copied without decoding every scalar.
pub(crate) fn push_escaped_html_text(output: &mut String, text: &str) {
    push_html_text_at_depth(output, text, 1);
}

/// Each subsequent application escapes just the leading ampersand of each
/// replacement. Write it directly, without allocating intermediate URL strings.
pub(crate) fn push_html_text_at_depth(output: &mut String, text: &str, depth: u32) {
    if depth == 0 {
        output.push_str(text);
        return;
    }
    let mut chunk_start = 0;

    for (index, byte) in text.bytes().enumerate() {
        let Some(entity) = html_entity(byte) else {
            continue;
        };

        output.push_str(&text[chunk_start..index]);
        output.push('&');
        for _ in 1..depth {
            output.push_str("amp;");
        }
        output.push_str(entity);
        chunk_start = index + 1;
    }

    output.push_str(&text[chunk_start..]);
}

fn html_entity(byte: u8) -> Option<&'static str> {
    match byte {
        b'&' => Some("amp;"),
        b'<' => Some("lt;"),
        b'>' => Some("gt;"),
        b'"' => Some("quot;"),
        b'\'' => Some("#39;"),
        _ => None,
    }
}

/// Extra bytes (also scalars) and number of replacement entities. Only
/// the leading ampersand of each entity expands on a subsequent pass.
pub(crate) fn html_expansion(text: &str) -> (usize, usize) {
    text.bytes()
        .filter_map(html_entity)
        .fold((0, 0), |(extra, count), entity| {
            (extra + entity.len(), count + 1)
        })
}

pub(crate) fn escape_html_formatter_factory(
    argument: Option<&StyleDirectiveArgumentValue>,
) -> Result<Formatter, String> {
    if argument.is_some() {
        return Err("'$escape_html' does not accept arguments.".to_string());
    }

    Ok(Formatter::EscapeHtml)
}
