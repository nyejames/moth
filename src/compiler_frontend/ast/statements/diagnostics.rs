//! Statement-position diagnostic helpers.
//!
//! WHAT: builds diagnostic drafts for unexpected tokens and scope closes encountered during
//!       function-body statement dispatch.
//! WHY: keeps `body_dispatch.rs` focused on parsing logic rather than diagnostic construction.

use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, token_lexical,
};
use crate::compiler_frontend::compiler_messages::trait_keyword_diagnostics::{
    reserved_trait_keyword_error, reserved_trait_keyword_for_tag,
};
use crate::compiler_frontend::compiler_messages::{
    DiagnosticToken, InvalidControlFlowStatementReason, InvalidStatementPositionReason,
    SourceScopeConstruct,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::line_scanning::ScopeOpening;
use crate::compiler_frontend::tokenizer::tokens::{TokenIndex, TokenTag};

/// Attach the exact authored range of the current token when this stream has a source identity.
fn with_current_token_span(
    token_stream: &AstCursor,
    mut diagnostic: DiagnosticDraft,
) -> DiagnosticDraft {
    if diagnostic.primary_span().is_none() {
        diagnostic.set_primary_span(Some(token_stream.current_span()));
    }

    diagnostic
}

/// Shared by the live statement cursor and retained initializer tails. An arm or a
/// closing delimiter still belongs to the enclosing body, not to a new sibling.
pub(crate) fn same_line_scope_sibling(token_stream: &AstCursor<'_>) -> Option<DiagnosticDraft> {
    if matches!(
        token_stream.current_tag(),
        TokenTag::NEWLINE
            | TokenTag::CLOSE_CURLY
            | TokenTag::EOF
            | TokenTag::CASE
            | TokenTag::WHEN
            | TokenTag::ELSE
    ) || !token_stream
        .previous()
        .is_some_and(|token| token.tag() == TokenTag::CLOSE_CURLY)
    {
        return None;
    }

    Some(choices_control_flow::invalid_control_flow_statement(
        InvalidControlFlowStatementReason::SiblingNeedsNewLine,
        Some(token_stream.current_span()),
    ))
}

/// Produce a diagnostic for an unexpected token in statement position.
///
/// WHAT: maps each unexpected token tag to the most appropriate typed diagnostic.
/// WHY: centralizes the constructor decision so the statement dispatch loop stays readable.
pub(crate) fn unexpected_statement_token(
    token_stream: &AstCursor,
    string_table: &mut StringTable,
) -> Result<DiagnosticDraft, InfrastructureFailure> {
    let current_tag = token_stream.current_tag();
    let span = Some(token_stream.current_span());
    let diagnostic = match current_tag {
        TokenTag::COMMA => choices_control_flow::invalid_statement_position(
            InvalidStatementPositionReason::UnexpectedComma,
            span,
        ),

        TokenTag::CLOSE_PARENTHESIS => choices_control_flow::invalid_statement_position(
            InvalidStatementPositionReason::UnexpectedCloseParenthesis,
            span,
        ),

        TokenTag::CLOSE_CURLY => choices_control_flow::invalid_statement_position(
            InvalidStatementPositionReason::UnexpectedCloseCurly,
            span,
        ),

        // Pipe shells and captures cannot appear as standalone statements.
        TokenTag::TYPE_PARAMETER_BRACKET => choices_control_flow::invalid_statement_position(
            InvalidStatementPositionReason::UnexpectedPipe,
            span,
        ),

        TokenTag::ARROW => choices_control_flow::invalid_statement_position(
            InvalidStatementPositionReason::UnexpectedArrow,
            span,
        ),

        TokenTag::WILDCARD => choices_control_flow::invalid_statement_position(
            InvalidStatementPositionReason::UnexpectedWildcard,
            span,
        ),

        // `type` in statement position looks like an attempt to declare a generic parameter.
        TokenTag::TYPE => choices_control_flow::invalid_statement_position(
            InvalidStatementPositionReason::GenericParameterOutsideDeclarationHeader,
            span,
        ),

        TokenTag::OF => choices_control_flow::invalid_statement_position(
            InvalidStatementPositionReason::UnexpectedOf,
            span,
        ),

        TokenTag::FROM => choices_control_flow::invalid_statement_position(
            InvalidStatementPositionReason::FromOutsideTemplateHead,
            span,
        ),

        TokenTag::IN => choices_control_flow::invalid_statement_position(
            InvalidStatementPositionReason::InOutsideTemplateHead,
            span,
        ),

        TokenTag::MUST | TokenTag::TRAIT_THIS => {
            if let Some(keyword) = reserved_trait_keyword_for_tag(current_tag) {
                reserved_trait_keyword_error(keyword, span)
            } else {
                // Invariant: Must and TraitThis are always reserved trait keywords.
                let found = token_stream
                    .current_diagnostic_token(string_table)
                    .map_err(|error| {
                        InfrastructureFailure::malformed_token_projection(
                            "statement-position unexpected-token diagnostic",
                            error,
                        )
                    })?
                    .unwrap_or_else(|| {
                        DiagnosticToken::from_static_tag(token_stream.current_tag())
                    });
                token_lexical::unexpected_token_from_tag(found, span)
            }
        }

        _ => {
            let found = token_stream
                .current_diagnostic_token(string_table)
                .map_err(|error| {
                    InfrastructureFailure::malformed_token_projection(
                        "statement-position unexpected-token diagnostic",
                        error,
                    )
                })?
                .unwrap_or_else(|| DiagnosticToken::from_static_tag(token_stream.current_tag()));
            token_lexical::unexpected_token_from_tag(found, span)
        }
    };

    Ok(with_current_token_span(token_stream, diagnostic))
}

/// Context for an unexpected scope-close (`;`) diagnostic.
pub(crate) enum UnexpectedScopeCloseContext {
    /// The scope close appeared inside an expression, where `;` is not valid.
    Expression,

    /// The scope close appeared inside a template literal, where `;` is not valid.
    Template,

    /// The scope close appeared in top-level code, where no block is open.
    TopLevel,
}

/// Produce a diagnostic for an unexpected scope-close (`;`) in expression, template or
/// top-level context.
///
/// WHAT: expressions and templates are not terminated with `;`, and top-level code has no
///       open block, so encountering `End` there needs a targeted explanation.
pub(crate) fn unexpected_scope_close(
    context: UnexpectedScopeCloseContext,
    token_stream: &AstCursor,
) -> DiagnosticDraft {
    let reason = match context {
        UnexpectedScopeCloseContext::Expression => {
            InvalidStatementPositionReason::UnexpectedScopeCloseInExpression
        }
        UnexpectedScopeCloseContext::Template => {
            InvalidStatementPositionReason::UnexpectedScopeCloseInTemplate
        }
        UnexpectedScopeCloseContext::TopLevel => {
            InvalidStatementPositionReason::UnexpectedScopeCloseAtTopLevel
        }
    };

    with_current_token_span(
        token_stream,
        choices_control_flow::invalid_statement_position(reason, Some(token_stream.current_span())),
    )
}

/// Preserve the canonical opener and its authored label through a bounded body parse.
pub(crate) fn scope_opening_at(
    token_stream: &AstCursor,
    index: usize,
    construct: SourceScopeConstruct,
) -> Result<ScopeOpening, InfrastructureFailure> {
    let token = token_stream.token_ref_at(index).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "a scope opener was read outside its token view",
        )
    })?;
    Ok(ScopeOpening {
        opener: token.index(),
        label_span: token.source_span(),
        construct,
    })
}

/// At EOF, the last brace inside the innermost open body closed a direct child.
pub(crate) fn last_child_closer_span(
    token_stream: &AstCursor,
    opener: TokenIndex,
) -> Option<SourceSpan> {
    let eof = token_stream.current()?.index().index();
    let opener = opener.index();
    let mut index = eof.checked_sub(1)?;
    while index >= opener {
        let token = token_stream.canonical_token_ref_at(TokenIndex::from_raw(index as u32))?;
        if token.tag() == TokenTag::CLOSE_CURLY {
            return Some(token.source_span());
        }
        index = index.checked_sub(1)?;
    }
    None
}

#[cfg(test)]
#[path = "tests/diagnostics_tests.rs"]
mod diagnostics_tests;
