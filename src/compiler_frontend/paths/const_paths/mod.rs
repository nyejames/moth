//! Moth path syntax parsing for path literals.
//!
//! This parser sits directly on tokenizer tokens and returns typed diagnostic drafts for
//! user-authored path mistakes. The lexical entry point also propagates token span infrastructure
//! failures through the shared tokenizer result; component grammar helpers own only diagnostics.
//!
//! Path tokens are terminated by unquoted whitespace. Dependency selections are ordinary
//! identifier and punctuation tokens parsed by the header-owned dependency-clause parser,
//! never part of a path row.

use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    project_config, token_lexical,
};
use crate::compiler_frontend::compiler_messages::{
    CapacityResource, DependencyClauseKind, InvalidDependencyClauseReason, PathKind,
};
use crate::compiler_frontend::paths::path_syntax::PathBuildQualifierSyntax;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::lexer::{
    TokenizeResult, current_source_span, map_token_emit_error, source_span_for_bytes,
};
use crate::compiler_frontend::tokenizer::tokens::{TokenStream, TokenTag};
use moth_lexical::is_line_break;

mod components;
type PathComponents = Vec<StringId>;

#[derive(Debug)]
struct ParsedPathPrefix {
    components: PathComponents,
    ended_with_separator: bool,
}

pub fn parse_file_path(
    stream: &mut TokenStream,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> TokenizeResult<TokenTag> {
    // Path syntax accepted by the tokenizer.
    //
    // Canonical examples:
    // @path/to/file
    // @docs/"my file.md"

    // WHAT: Tokenize exact `@/` as the empty canonical path.
    // WHY: dependency position rejects `@/` with its own diagnostic, while expression position
    // accepts it as the structural site-root value.
    if stream.peek() == Some(&'/') {
        stream.next();

        match stream.peek().copied() {
            None => return mint_path_token(stream, PathId::ROOT),
            Some(next) => {
                if next.is_whitespace() || matches!(next, ':' | ']' | ')' | '}' | ',' | ';') {
                    return mint_path_token(stream, PathId::ROOT);
                }

                return Err(token_lexical::invalid_path(
                    PathKind::OnlyRootSlashSupported,
                    Some(current_source_span(stream)?),
                )
                .into());
            }
        }
    }

    let parsed_prefix = parse_path_prefix(stream, string_table)?;

    if parsed_prefix.components.is_empty() {
        return Err(token_lexical::invalid_path(
            PathKind::Empty,
            Some(current_source_span(stream)?),
        )
        .into());
    }

    if parsed_prefix.ended_with_separator {
        return Err(token_lexical::invalid_path(
            PathKind::TrailingSeparator,
            Some(current_source_span(stream)?),
        )
        .into());
    }
    let path_span = current_source_span(stream)?;
    let root = path_fork
        .try_intern_components(&parsed_prefix.components)
        .ok_or_else(|| {
            token_lexical::compiler_capacity_exceeded(CapacityResource::PathNodes, Some(path_span))
        })?;
    mint_path_token(stream, root)
}

/// Emit the canonical path token, extending its span only when config has a qualifier.
fn mint_path_token(stream: &mut TokenStream<'_>, root: PathId) -> TokenizeResult<TokenTag> {
    let qualifier = scan_build_qualifier(stream)?;
    let source = stream.file_id;
    stream
        .emit_path(root, qualifier)
        .map_err(|error| map_token_emit_error(error, source))
}

fn scan_build_qualifier(
    stream: &mut TokenStream<'_>,
) -> TokenizeResult<Option<PathBuildQualifierSyntax>> {
    let same_line_whitespace = |ch: char| ch.is_whitespace() && !is_line_break(ch);
    if !stream
        .peek()
        .is_some_and(|&ch| ch == ':' || same_line_whitespace(ch))
    {
        return Ok(None);
    }

    // Check attached and spaced separators here, before their suffix can be lexed as code.
    let mut lookahead = stream.chars.clone();
    let mut separator_start = stream.byte_offset;
    while let Some(&ch) = lookahead.peek()
        && same_line_whitespace(ch)
    {
        separator_start += ch.len_utf8() as u32;
        lookahead.next();
    }
    if lookahead.next() != Some(':') || lookahead.next() != Some(':') {
        return Ok(None);
    }

    let reason = if !stream.allows_path_build_qualifiers {
        Some(InvalidDependencyClauseReason::BuildQualifierNotAllowed)
    } else if separator_start != stream.byte_offset
        || !lookahead.next().is_some_and(|ch| ch.is_ascii_digit())
    {
        Some(InvalidDependencyClauseReason::ExpectedBuildQualifier)
    } else {
        None
    };
    if let Some(reason) = reason {
        let separator_span = source_span_for_bytes(stream, separator_start, separator_start + 2)?;
        return Err(project_config::invalid_dependency_clause(
            DependencyClauseKind::Namespace,
            reason,
            Some(separator_span),
        )
        .into());
    }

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
    Ok(Some(PathBuildQualifierSyntax {
        spelling: spelling.into_boxed_str(),
        span,
        path_span,
    }))
}

/// WHAT: Parses the path components of one path token.
/// WHY: an unquoted whitespace or a non-component character after a component terminates the
///      path token; `/` and `\` continue it into another component.
fn parse_path_prefix(
    stream: &mut TokenStream,
    string_table: &mut StringTable,
) -> TokenizeResult<ParsedPathPrefix> {
    let mut components = Vec::with_capacity(2);
    let mut seen_non_relative_component = false;
    let mut ended_with_separator = false;
    let mut expect_component = true;

    loop {
        if expect_component {
            let Some(next) = stream.peek().copied() else {
                return Ok(ParsedPathPrefix {
                    components,
                    ended_with_separator,
                });
            };

            if next.is_whitespace() {
                let path_kind = if components.is_empty() {
                    PathKind::Empty
                } else {
                    PathKind::TrailingSeparator
                };
                return Err(token_lexical::invalid_path(
                    path_kind,
                    Some(current_source_span(stream)?),
                )
                .into());
            }

            if matches!(next, '/' | '\\') {
                return Err(token_lexical::invalid_path(
                    PathKind::EmptyComponent,
                    Some(current_source_span(stream)?),
                )
                .into());
            }

            let parsed_component = components::parse_component(stream, string_table)?;
            components::push_validated_component(
                &mut components,
                parsed_component,
                true,
                &mut seen_non_relative_component,
                stream,
                string_table,
            )?;

            expect_component = false;
            ended_with_separator = false;
            continue;
        }

        let Some(next) = stream.peek().copied() else {
            return Ok(ParsedPathPrefix {
                components,
                ended_with_separator,
            });
        };

        // Unquoted whitespace terminates the path token.
        if next.is_whitespace() {
            return Ok(ParsedPathPrefix {
                components,
                ended_with_separator,
            });
        }

        if matches!(next, '/' | '\\') {
            stream.next();
            expect_component = true;
            ended_with_separator = true;
            continue;
        }

        // Any other character ends the path token: structural delimiters, old selection braces,
        // template-head delimiters or an unrelated operator.
        return Ok(ParsedPathPrefix {
            components,
            ended_with_separator,
        });
    }
}

#[cfg(test)]
#[path = "../tests/paths_tests.rs"]
mod paths_tests;
