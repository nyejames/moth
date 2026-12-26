//! Selectors attached to one path token with `::`.
//!
//! Config paths take an exact ObVer build. Elsewhere a path with a file extension takes a file
//! selector and any other path takes the key of a generated output. All of them parse before the
//! path token is emitted, so no later stage reclassifies the authored suffix.

use super::components::is_component_terminator;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    project_config, token_lexical,
};
use crate::compiler_frontend::compiler_messages::{
    DependencyClauseKind, GeneratedLinkReason, InvalidDependencyClauseReason,
    InvalidFileSelectorReason,
};
use crate::compiler_frontend::paths::file_selection::{FileSelection, FileView, FileViewSet};
use crate::compiler_frontend::paths::generated_link::{is_generated_family, is_generated_key};
use crate::compiler_frontend::paths::path_syntax::{
    GeneratedLinkSyntax, PathBuildQualifierSyntax, PathSelectorSyntax,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::lexer::{
    TokenizeFailure, TokenizeResult, current_source_span, skip_line_comment, source_span_for_bytes,
};
use crate::compiler_frontend::tokenizer::tokens::TokenStream;
use moth_lexical::is_line_break;
use std::path::Path;

/// Consume the selector that follows a parsed path on the same line.
///
/// A separator with spaces around it is rejected here, before its suffix can lex as code.
pub(super) fn scan_path_selector(
    stream: &mut TokenStream<'_>,
    root: PathId,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> TokenizeResult<Option<PathSelectorSyntax>> {
    let Some((separator_start, suffix_start)) = next_separator(stream) else {
        return Ok(None);
    };
    let is_attached = separator_start == stream.byte_offset;
    let starts_build = suffix_start.is_some_and(|ch| ch.is_ascii_digit());
    let separator = source_span_for_bytes(stream, separator_start, separator_start + 2)?;

    if stream.allows_path_build_qualifiers {
        if !is_attached || !starts_build {
            return Err(build_qualifier_error(
                InvalidDependencyClauseReason::ExpectedBuildQualifier,
                separator,
            ));
        }
        return scan_build_qualifier(stream).map(|build| Some(PathSelectorSyntax::Build(build)));
    }
    if !is_attached || suffix_start.is_none_or(char::is_whitespace) {
        return Err(selector_error(
            InvalidFileSelectorReason::Detached,
            separator,
        ));
    }
    let names_file = path_fork.component(root).is_some_and(|name| {
        Path::new(string_table.resolve(name))
            .extension()
            .is_some_and(|extension| !extension.is_empty())
    });
    if !names_file {
        return scan_generated_key(stream, false, root, string_table, path_fork).map(Some);
    }

    stream.next();
    stream.next();
    let selection = scan_file_selection(stream, separator)?;
    reject_chained_selector(stream)?;
    Ok(Some(PathSelectorSyntax::File(selection)))
}

fn reject_chained_selector(stream: &mut TokenStream<'_>) -> TokenizeResult<()> {
    if let Some((start, _)) = next_separator(stream) {
        let chained = source_span_for_bytes(stream, start, start + 2)?;
        return Err(selector_error(InvalidFileSelectorReason::Chained, chained));
    }
    Ok(())
}

/// Whether an attached `::` follows directly.
pub(super) fn next_is_separator(stream: &TokenStream<'_>) -> bool {
    next_separator(stream).is_some_and(|(start, _)| start == stream.byte_offset)
}

/// Consume `::` and the literal key after it, or leave a parenthesised key to the expression parser.
pub(super) fn scan_generated_key(
    stream: &mut TokenStream<'_>,
    from_site_root: bool,
    family: PathId,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> TokenizeResult<PathSelectorSyntax> {
    let separator = source_span_for_bytes(stream, stream.byte_offset, stream.byte_offset + 2)?;
    if stream.allows_path_build_qualifiers {
        return Err(build_qualifier_error(
            InvalidDependencyClauseReason::ExpectedBuildQualifier,
            separator,
        ));
    }
    let family = path_fork.render_portable(family, string_table, &mut Vec::new());
    if !is_generated_family(&family) {
        return Err(project_config::invalid_generated_link(
            GeneratedLinkReason::InvalidFamily,
            None,
            Some(current_source_span(stream)?),
        )
        .into());
    }
    let family = family.into_boxed_str();
    stream.next();
    stream.next();
    if stream.peek() == Some(&'(') {
        return Ok(PathSelectorSyntax::Generated(GeneratedLinkSyntax {
            from_site_root,
            family,
            key: None,
        }));
    }

    let start = stream.byte_offset;
    let mut key = String::new();
    while let Some(&character) = stream.peek()
        && !is_component_terminator(character)
    {
        key.push(character);
        stream.next();
    }
    let span = if key.is_empty() {
        separator
    } else {
        source_span_for_bytes(stream, start, stream.byte_offset)?
    };
    if !is_generated_key(&key) || matches!(stream.peek(), Some('/' | '\\' | '"' | '?' | '*')) {
        return Err(project_config::invalid_generated_link(
            GeneratedLinkReason::InvalidKey,
            None,
            Some(span),
        )
        .into());
    }
    reject_chained_selector(stream)?;
    Ok(PathSelectorSyntax::Generated(GeneratedLinkSyntax {
        from_site_root,
        family,
        key: Some(key.into_boxed_str()),
    }))
}

/// Parse the selector after its attached separator.
fn scan_file_selection(
    stream: &mut TokenStream<'_>,
    separator: SourceSpan,
) -> TokenizeResult<FileSelection> {
    let (name, name_span) = scan_name(stream)?;
    if name == "File" {
        if stream.peek() != Some(&'(') {
            return Err(selector_error(
                InvalidFileSelectorReason::RecordNeedsParentheses,
                name_span,
            ));
        }
        stream.next();
        return scan_record_views(stream).map(FileSelection::Record);
    }

    match FileView::from_selector_name(&name) {
        Some(FileView::Url) => Err(selector_error(
            InvalidFileSelectorReason::UrlNeedsRecord,
            name_span,
        )),
        Some(_) if stream.peek() == Some(&'(') => Err(selector_error(
            InvalidFileSelectorReason::ArgumentsNotAllowed,
            name_span,
        )),
        Some(view) => Ok(FileSelection::Direct(view)),
        None => Err(selector_error(
            InvalidFileSelectorReason::UnknownSelector,
            if name.is_empty() {
                separator
            } else {
                name_span
            },
        )),
    }
}

/// Parse the literal names of `File(...)`, starting after its opening parenthesis.
fn scan_record_views(stream: &mut TokenStream<'_>) -> TokenizeResult<FileViewSet> {
    let mut views = FileViewSet::default();
    let mut sites = Vec::<(FileView, SourceSpan)>::with_capacity(FileView::ALL.len());
    loop {
        skip_layout(stream);
        if stream.peek() == Some(&')') {
            stream.next();
            return Ok(views);
        }

        let (name, name_span) = scan_name(stream)?;
        let Some(view) = FileView::from_selector_name(&name) else {
            return Err(selector_error(
                InvalidFileSelectorReason::UnknownRepresentation,
                if name.is_empty() {
                    next_character_span(stream)?
                } else {
                    name_span
                },
            ));
        };
        if !views.insert(view)
            && let Some((_, first)) = sites.iter().find(|(selected, _)| *selected == view)
        {
            return Err(token_lexical::duplicate_file_representation(name_span, *first).into());
        }
        sites.push((view, name_span));

        skip_layout(stream);
        match stream.peek() {
            Some(',') => {
                stream.next();
            }
            Some(')') => {}
            _ => {
                return Err(selector_error(
                    InvalidFileSelectorReason::ExpectedCommaOrClose,
                    next_character_span(stream)?,
                ));
            }
        }
    }
}

/// Consume one identifier-shaped word, which may be empty.
fn scan_name(stream: &mut TokenStream<'_>) -> TokenizeResult<(String, SourceSpan)> {
    let start = stream.byte_offset;
    let mut name = String::new();
    while let Some(&ch) = stream.peek()
        && (ch.is_alphanumeric() || ch == '_')
    {
        name.push(ch);
        stream.next();
    }
    let span = source_span_for_bytes(stream, start, stream.byte_offset)?;
    Ok((name, span))
}

/// Skip whitespace, line breaks and line comments between the names of `File(...)`.
fn skip_layout(stream: &mut TokenStream<'_>) {
    while let Some(&ch) = stream.peek() {
        if ch == '-' && stream.chars.clone().nth(1) == Some('-') {
            stream.next();
            stream.next();
            let mode = stream.mode;
            skip_line_comment(stream, mode);
        } else if ch.is_whitespace() {
            stream.next();
        } else {
            return;
        }
    }
}

/// The next `::` on this line, past any spaces: its byte offset and the character after it.
fn next_separator(stream: &TokenStream<'_>) -> Option<(u32, Option<char>)> {
    let mut lookahead = stream.chars.clone();
    let mut start = stream.byte_offset;
    while let Some(&ch) = lookahead.peek()
        && ch.is_whitespace()
        && !is_line_break(ch)
    {
        start += ch.len_utf8() as u32;
        lookahead.next();
    }
    (lookahead.next() == Some(':') && lookahead.next() == Some(':'))
        .then(|| (start, lookahead.next()))
}

/// The next unread character, or the whole path token at end of file.
fn next_character_span(stream: &mut TokenStream<'_>) -> TokenizeResult<SourceSpan> {
    let start = stream.byte_offset;
    match stream.peek().copied() {
        Some(ch) => source_span_for_bytes(stream, start, start + ch.len_utf8() as u32),
        None => current_source_span(stream),
    }
}

/// Consume an attached ObVer build spelling. ObVer owns its validation.
fn scan_build_qualifier(stream: &mut TokenStream<'_>) -> TokenizeResult<PathBuildQualifierSyntax> {
    let path_span = current_source_span(stream)?.local();
    stream.next();
    stream.next();
    let start = stream.byte_offset;
    let mut spelling = String::new();
    // Leave Moth delimiters and comments to the normal lexer. ObVer owns validation
    // of everything else, including malformed Unicode anywhere in the spelling.
    while let Some(ch) = stream.peek().copied() {
        if ch.is_whitespace()
            || matches!(
                ch,
                ':' | ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}' | '|'
            )
            || (ch == '-' && stream.chars.clone().nth(1) == Some('-'))
        {
            break;
        }
        spelling.push(ch);
        stream.next();
    }
    let span = source_span_for_bytes(stream, start, stream.byte_offset)?.local();
    Ok(PathBuildQualifierSyntax {
        spelling: spelling.into_boxed_str(),
        span,
        path_span,
    })
}

fn build_qualifier_error(
    reason: InvalidDependencyClauseReason,
    span: SourceSpan,
) -> TokenizeFailure {
    project_config::invalid_dependency_clause(DependencyClauseKind::Namespace, reason, Some(span))
        .into()
}

fn selector_error(reason: InvalidFileSelectorReason, span: SourceSpan) -> TokenizeFailure {
    token_lexical::invalid_file_selector(reason, Some(span)).into()
}
