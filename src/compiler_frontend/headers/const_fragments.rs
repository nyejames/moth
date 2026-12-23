//! Top-level const-template header creation.
//!
//! WHAT: turns bare direct entry-file `[...]` templates into const-template headers plus placement metadata.
//! WHY: const fragments are folded by AST but ordered by header parsing through runtime insertion
//! indices, so this logic must stay in the header stage.

use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::compiler_messages::{
    CapacityResource, CompilerStage, SourceSpanCapacityResource,
};
use crate::compiler_frontend::headers::ordering_hints::dependency_path_for_local_name;
use crate::compiler_frontend::headers::types::{
    DirectRootInsert, Header, HeaderBuildContext, HeaderExportMode, HeaderKind, HeaderParseFailure,
    LocalDeclarationOrderingHint,
};
use crate::compiler_frontend::source::{
    ExtendedSpanBuilder, LocalSpan, SourceId, SourceSpan, SpanJoinError,
};
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::tokens::{
    SourceTokens, TokenCursor, TokenIndex, TokenRange, TokenRef, TokenTag,
};
use crate::compiler_frontend::utilities::token_scan::{
    InitializerReference, TokenFactView, collect_bar_bindings, collect_scanned_symbol_references,
    head_insert_key, innermost_unclosed_delimiter, unclosed_delimiter_eof_diagnostic,
};
use crate::projects::settings::TOP_LEVEL_CONST_TEMPLATE_NAME;
use std::collections::HashSet;

fn canonical_token_at<'a>(
    canonical: &'a SourceTokens,
    file_id: SourceId,
    index: usize,
    owner: &'static str,
) -> Result<TokenRef<'a>, HeaderParseFailure> {
    if canonical.source() != file_id {
        return Err(HeaderParseFailure::Infrastructure(
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                format!("{owner} source token owner does not match its file identity"),
            ),
        ));
    }
    let position = TokenIndex::try_from_index(index).ok_or_else(|| {
        HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            format!("{owner} token index exceeded its checked domain",),
        ))
    })?;
    canonical.token(position).map_err(|error| {
        HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            format!("{owner} token index exceeded its source token owner: {error:?}",),
        ))
    })
}

pub(super) fn create_top_level_const_template(
    scope: PathId,
    opening: TokenRef<'_>,
    const_template_number: usize,
    cursor: &mut TokenCursor<'_>,
    context: &mut HeaderBuildContext<'_>,
    span_builder: &mut ExtendedSpanBuilder,
) -> Result<(Header, Option<DirectRootInsert>), HeaderParseFailure> {
    let const_template_name = context.string_table.intern(&format!(
        "{TOP_LEVEL_CONST_TEMPLATE_NAME}{const_template_number}"
    ));
    let mut local_ordering_hints: HashSet<LocalDeclarationOrderingHint> = HashSet::new();
    let file_id = opening.source();
    let first_body_index = opening.index().index().checked_add(1).ok_or_else(|| {
        HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "const-template first body index exceeded the source token index space",
        ))
    })?;
    let canonical = cursor.source_tokens();
    let start_span = canonical_token_at(
        canonical,
        file_id,
        first_body_index,
        "const-template first body token",
    )?
    .source_span();
    let post_close = crate::compiler_frontend::utilities::token_scan::consume_balanced_template_region_from_source(
        cursor,
        opening,
        |_token| {},
        |eof| {
            let unclosed = innermost_unclosed_delimiter(canonical, opening.index(), eof.index());
            HeaderParseFailure::Diagnostic(unclosed_delimiter_eof_diagnostic(
                unclosed, Some(eof.source_span()), Some("]"), context.string_table,
            ))
        },
        HeaderParseFailure::Infrastructure,
    )?;
    let opening_index = opening.index();
    let root_insert = head_insert_key(canonical, opening_index).and_then(|key| {
        Some(DirectRootInsert {
            name: key.string_id()?,
            span: key.source_span(),
        })
    });
    let template_range = canonical
        .range(opening_index, post_close)
        .map_err(|error| {
            HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                format!("const-template retained range exceeded its source owner: {error:?}",),
            ))
        })?;
    let template_facts =
        TokenFactView::from_source_range(canonical, template_range).map_err(|error| {
            HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                format!("const-template fact range exceeded its source owner: {error:?}",),
            ))
        })?;

    for index in 0..template_facts.len() {
        let Some(token) = template_facts.get(index) else {
            continue;
        };
        if let Some(name_id) = token.symbol.filter(|_| token.tag == TokenTag::SYMBOL) {
            match dependency_path_for_local_name(
                name_id,
                context.file_dependency_clauses,
                context.dependency_selections,
                context.string_table,
                context.path_fork,
            ) {
                Ok(Some(path)) => {
                    local_ordering_hints
                        .insert(LocalDeclarationOrderingHint::provider_spelling(path));
                }
                Ok(None) => {}
                Err(error) => return Err(error),
            }
        }
    }

    let end_span = canonical
        .token(post_close)
        .map_err(|error| {
            HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                format!("const-template post-close index exceeded its source owner: {error:?}",),
            ))
        })?
        .source_span();
    let control_references =
        collect_template_control_references(template_facts, file_id, context.string_table);

    let full_name = context
        .path_fork
        .try_intern_child(scope, const_template_name)
        .ok_or_else(|| {
            HeaderParseFailure::Diagnostic(token_lexical::compiler_capacity_exceeded(
                CapacityResource::PathNodes,
                Some(start_span),
            ))
        })?;
    let name_span = start_span
        .join(end_span, span_builder)
        .map_err(|error| match error {
            SpanJoinError::Capacity(error) => {
                if error.reason().reports_as_source_diagnostic() {
                    HeaderParseFailure::Diagnostic(token_lexical::source_span_capacity(
                        error.start(),
                        error.length(),
                        SourceSpanCapacityResource::ExtendedSpan,
                        Some(SourceSpan::new(file_id, LocalSpan::source_start())),
                    ))
                } else {
                    crate::compiler_bug!(
                        CompilerStage::HeaderParsing,
                        "const-template span at byte offset {} with length {} ends past u32::MAX in a \
                         source that was accepted as addressable",
                        error.start(),
                        error.length(),
                    )
                }
            }
            SpanJoinError::DifferentSources { .. } => {
                HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                    CompilerStage::HeaderParsing,
                    "const-template span join crossed source identities",
                ))
            }
        })?;

    let mut body_end = post_close.index();
    let post_close_tag = canonical
        .token(post_close)
        .map_err(|error| {
            HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                format!("const-template post-close index exceeded its source owner: {error:?}",),
            ))
        })?
        .tag();
    if post_close_tag == TokenTag::EOF {
        body_end = body_end.checked_add(1).ok_or_else(|| {
            HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "const-template body end exceeded the source token index space",
            ))
        })?;
    } else if post_close_tag == TokenTag::NEWLINE {
        let next_index = post_close.index().checked_add(1).ok_or_else(|| {
            HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "const-template newline follower exceeded the source token index space",
            ))
        })?;
        if canonical_token_at(
            canonical,
            file_id,
            next_index,
            "const-template EOF follower",
        )?
        .tag()
            == TokenTag::EOF
        {
            body_end = body_end.checked_add(2).ok_or_else(|| {
                HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                    CompilerStage::HeaderParsing,
                    "const-template body end exceeded the source token index space",
                ))
            })?;
        }
    }
    let end = TokenIndex::try_from_index(body_end).ok_or_else(|| {
        HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "const-template body end exceeded the source token index space",
        ))
    })?;
    let retained_range = TokenRange::new(file_id, opening_index, end).ok_or_else(|| {
        HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "const-template body range was reversed",
        ))
    })?;
    canonical
        .range(retained_range.start(), retained_range.end())
        .map_err(|error| {
            HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                format!("const-template body range exceeded its source owner: {error:?}",),
            ))
        })?;

    let header = Header {
        kind: HeaderKind::ConstTemplate { control_references },
        file_role: context.file_role,
        export_mode: HeaderExportMode::Private,
        local_ordering_hints,
        name_span: Some(name_span),
        source_directives: Vec::new(),
        synthetic_content_payload: None,
        tokens: retained_range,
        declaration_path: full_name,
        token_sequence: None,
        capacity_references: Vec::new(),
    };
    Ok((header, root_insert))
}

/// Source ordering applies to authored controls even inside an inactive branch.
fn collect_template_control_references(
    tokens: TokenFactView<'_>,
    source_id: SourceId,
    string_table: &StringTable,
) -> Vec<InitializerReference> {
    let mut references = Vec::new();
    let mut captures = Vec::new();
    let mut depth = 0usize;
    let mut operand = None;
    let mut index = 0;

    while let Some(token) = tokens.get(index) {
        let current = index;
        index += 1;
        match token.tag {
            TokenTag::TEMPLATE_HEAD => depth += 1,
            TokenTag::IF | TokenTag::LOOP => {
                // A nested template used as a source is part of the outer
                // operand, including its body. Scan each range only once.
                operand.get_or_insert((depth, index));
            }
            TokenTag::TYPE_PARAMETER_BRACKET
            | TokenTag::START_TEMPLATE_BODY
            | TokenTag::TEMPLATE_CLOSE => {
                let closing = token.tag == TokenTag::TEMPLATE_CLOSE;
                let binding = token.tag == TokenTag::TYPE_PARAMETER_BRACKET;
                let leaves_scope =
                    closing && captures.last().is_some_and(|&(owner, _)| owner == depth);
                if let Some((owner, start)) = operand
                    && (owner == depth || binding || leaves_scope)
                {
                    // Split the operand wherever the visible captures change.
                    // Never submit a binder itself as a declaration reference.
                    if let Some(range) = tokens.subrange(start, current) {
                        references.extend(
                            collect_scanned_symbol_references(range, source_id, string_table)
                                .into_iter()
                                .filter(|reference| {
                                    !captures.iter().any(|&(_, name)| name == reference.name)
                                }),
                        );
                    }
                    if binding {
                        index = collect_bar_bindings(tokens, current, |name| {
                            captures.push((depth, name))
                        });
                    }
                    operand = (owner != depth).then_some((owner, index));
                }
                if closing {
                    while captures.last().is_some_and(|&(owner, _)| owner == depth) {
                        captures.pop();
                    }
                    depth = depth.saturating_sub(1);
                }
            }
            _ => {}
        }
    }

    references
}
