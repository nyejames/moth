//! Moth path syntax parsing for path literals.
//!
//! This parser sits directly on tokenizer tokens and returns typed diagnostic drafts for
//! user-authored path mistakes. The lexical entry point also propagates token span infrastructure
//! failures through the shared tokenizer result; component grammar helpers own only diagnostics.
//!
//! Path tokens are terminated by unquoted whitespace, after any attached `::` selector.
//! Dependency selections are ordinary identifier and punctuation tokens parsed by the
//! header-owned dependency-clause parser, never part of a path row.

use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::compiler_messages::{CapacityResource, PathKind};
use crate::compiler_frontend::paths::path_syntax::PathSelectorSyntax;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::lexer::{
    TokenizeResult, current_source_span, map_token_emit_error,
};
use crate::compiler_frontend::tokenizer::tokens::{TokenStream, TokenTag};

mod components;
pub(crate) use components::{is_portable_component, is_reserved_windows_name};
mod selectors;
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
    // @blog::hello-world

    // WHAT: Tokenize exact `@/` as the empty canonical path.
    // WHY: dependency position rejects `@/` with its own diagnostic, while expression position
    // accepts it as the structural site-root value.
    if stream.peek() == Some(&'/') {
        stream.next();

        match stream.peek().copied() {
            None => return mint_path_token(stream, PathId::ROOT, string_table, path_fork),
            Some(next) => {
                if selectors::next_is_separator(stream) {
                    return mint_generated_link(
                        stream,
                        true,
                        PathId::ROOT,
                        string_table,
                        path_fork,
                    );
                }
                if next.is_whitespace() || matches!(next, ':' | ']' | ')' | '}' | ',' | ';') {
                    return mint_path_token(stream, PathId::ROOT, string_table, path_fork);
                }

                // Only a generated link descends from the site root.
                let not_a_link = token_lexical::invalid_path(
                    PathKind::OnlyRootSlashSupported,
                    Some(current_source_span(stream)?),
                );
                return match parse_path_prefix(stream, string_table) {
                    Ok(family)
                        if !family.ended_with_separator && selectors::next_is_separator(stream) =>
                    {
                        let family = intern_components(stream, &family.components, path_fork)?;
                        mint_generated_link(stream, true, family, string_table, path_fork)
                    }
                    _ => Err(not_a_link.into()),
                };
            }
        }
    }

    if selectors::next_is_separator(stream) {
        return mint_generated_link(stream, false, PathId::ROOT, string_table, path_fork);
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
    let root = intern_components(stream, &parsed_prefix.components, path_fork)?;
    mint_path_token(stream, root, string_table, path_fork)
}

fn intern_components(
    stream: &mut TokenStream<'_>,
    components: &[StringId],
    path_fork: &mut PathInternerFork,
) -> TokenizeResult<PathId> {
    let span = current_source_span(stream)?;
    path_fork.try_intern_components(components).ok_or_else(|| {
        token_lexical::compiler_capacity_exceeded(CapacityResource::PathNodes, Some(span)).into()
    })
}

/// Emit the canonical path token, whose span includes any selector.
fn mint_path_token(
    stream: &mut TokenStream<'_>,
    root: PathId,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> TokenizeResult<TokenTag> {
    let selector = selectors::scan_path_selector(stream, root, string_table, path_fork)?;
    let root = match selector {
        Some(PathSelectorSyntax::Generated(_)) => PathId::ROOT,
        _ => root,
    };
    emit_path_token(stream, root, selector)
}

/// Emit the token of a link whose spelling already rules out a file, such as `@::key`.
fn mint_generated_link(
    stream: &mut TokenStream<'_>,
    from_site_root: bool,
    family: PathId,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> TokenizeResult<TokenTag> {
    let link =
        selectors::scan_generated_key(stream, from_site_root, family, string_table, path_fork)?;
    emit_path_token(stream, PathId::ROOT, Some(link))
}

fn emit_path_token(
    stream: &mut TokenStream<'_>,
    root: PathId,
    selector: Option<PathSelectorSyntax>,
) -> TokenizeResult<TokenTag> {
    let source = stream.file_id;
    stream
        .emit_path(root, selector)
        .map_err(|error| map_token_emit_error(error, source))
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

            if next == '*' {
                let has_parent = !components.is_empty();
                let pattern =
                    components::parse_pattern_component(stream, has_parent, string_table)?;
                components.push(pattern);
                return Ok(ParsedPathPrefix {
                    components,
                    ended_with_separator: false,
                });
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

        // A star attached to a name is an unsupported pattern, never multiplication.
        if next == '*' {
            return Err(token_lexical::invalid_path(
                PathKind::InvalidPattern,
                Some(current_source_span(stream)?),
            )
            .into());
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
