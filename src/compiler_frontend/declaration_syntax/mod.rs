//! Reusable declaration shell parsers shared between the header stage and AST.
//!
//! WHAT: `declaration_syntax` owns the syntax parsers that build declaration shells (unresolved
//! structural metadata) for both header top-level declarations and AST body-local declarations.
//! Header parsing stores shells; AST resolves shells.
//!
//! WHY: centralising shell parsing prevents header and AST from rediscovering the same syntax
//! rules independently, and makes the shell/resolution boundary explicit.
//!
//! AST stage and headers also parse function signatures and type annotations the same way,
//! so that logic is centralized in this module.

pub(crate) mod binding_mode;
pub(crate) mod build_config_contract;
pub(crate) mod custom_type;
pub(crate) mod declaration_shell;
mod generic_parameters;
pub(crate) use generic_parameters::parse_nominal_generic_names;
pub(crate) mod signature_members;

use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::DiagnosticToken;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, templates, token_lexical,
};
use crate::compiler_frontend::compiler_messages::{
    InvalidStatementPositionReason, InvalidTemplateDirectiveReason,
};
use crate::compiler_frontend::headers::HeaderParseFailure;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::style_directives::{StyleDirectiveKind, StyleDirectiveRegistry};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::{
    TokenCursor, TokenPayloadOrigin, TokenRef, TokenTag, TokenViewError,
};

pub(crate) mod type_syntax;

/// Short-lived canonical adapter used by declaration/sig/type parsers.
///
/// WHAT: preserves parser ergonomics (`current_tag`, `advance` and newline skipping) while the
/// backing storage is a checked `TokenCursor` over `SourceTokens`.
/// WHY: classification uses `TokenTag`; typed payloads come from the canonical `TokenRef` view.
pub(crate) struct DeclarationCursor<'a> {
    cursor: TokenCursor<'a>,
    /// Canonical parser position exposed for the declaration shell handoff.
    pub(crate) index: usize,
    /// Exclusive end of the active canonical parser view.
    pub(crate) length: usize,
    current_tag: TokenTag,
    /// Frozen donor identity for retained foreign bodies. Payload IDs are translated only by
    /// the explicit `*_in` accessors at the requester read boundary.
    payload_origin: Option<TokenPayloadOrigin<'a>>,
}

impl<'a> DeclarationCursor<'a> {
    pub(crate) fn new(cursor: TokenCursor<'a>) -> Self {
        let index = cursor.parser_position();
        let length = cursor.parser_length();
        let current_tag = cursor.current().map(TokenRef::tag).unwrap_or(TokenTag::EOF);
        Self {
            cursor,
            index,
            length,
            current_tag,
            payload_origin: None,
        }
    }

    pub(crate) fn with_payload_origin(mut self, origin: Option<TokenPayloadOrigin<'a>>) -> Self {
        self.payload_origin = origin;
        self
    }

    pub(crate) fn payload_origin(&self) -> Option<TokenPayloadOrigin<'a>> {
        self.payload_origin
    }

    pub(crate) fn canonical_cursor(&self) -> TokenCursor<'a> {
        self.cursor
    }

    pub(crate) fn canonical_cursor_mut(&mut self) -> &mut TokenCursor<'a> {
        &mut self.cursor
    }

    /// Read a test-only indexed symbol payload through the requester string-table domain.
    #[cfg(test)]
    pub(crate) fn token_string_id_at_in(
        &self,
        index: usize,
        destination: &mut crate::compiler_frontend::symbols::string_interning::StringTable,
    ) -> Result<Option<StringId>, crate::compiler_frontend::compiler_errors::InfrastructureFailure>
    {
        if index < self.cursor.parser_window_start() || index >= self.length {
            return Ok(None);
        }
        let token = self.cursor.parser_token_at(index).ok_or_else(|| {
            crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "indexed symbol token is missing its canonical source view",
            )
        })?;
        self.string_id_in(token, destination)
    }

    pub(crate) fn position(&self) -> usize {
        self.index
    }

    pub(crate) fn refresh(&mut self) {
        self.index = self.cursor.parser_position();
        self.length = self.cursor.parser_length();
        self.current_tag = self
            .cursor
            .current()
            .map(TokenRef::tag)
            .unwrap_or(TokenTag::EOF);
    }

    pub(crate) fn current_tag(&self) -> TokenTag {
        self.current_tag
    }

    pub(crate) fn current_span(&self) -> Option<SourceSpan> {
        self.cursor.current().map(TokenRef::source_span)
    }

    /// Borrow a token at a parser-coordinate offset without materialising its payload.
    pub(crate) fn token_ref_at_offset(&self, offset: usize) -> Option<TokenRef<'a>> {
        let index = self.cursor.parser_position().checked_add(offset)?;
        self.cursor.parser_token_at(index)
    }

    /// Borrow the current canonical token without materialising a wide payload.
    pub(crate) fn current_token_ref(&self) -> Option<TokenRef<'a>> {
        self.cursor.current()
    }

    /// Project the current token into a durable diagnostic payload in the requester's string
    /// domain, translating retained donor strings and numeric text by spelling.
    pub(crate) fn current_diagnostic_token(
        &self,
        destination: &mut StringTable,
    ) -> Result<Option<DiagnosticToken>, TokenViewError> {
        self.current_token_ref()
            .map(|token| {
                DiagnosticToken::try_from_token_ref_in(
                    token,
                    self.payload_origin.map(|origin| origin.strings),
                    destination,
                )
            })
            .transpose()
    }

    /// Project one token borrowed from this declaration cursor's canonical owner.
    pub(crate) fn diagnostic_token_from_ref(
        &self,
        token: TokenRef<'_>,
        destination: &mut StringTable,
    ) -> Result<DiagnosticToken, TokenViewError> {
        DiagnosticToken::try_from_token_ref_in(
            token,
            self.payload_origin.map(|origin| origin.strings),
            destination,
        )
    }

    fn string_id_in(
        &self,
        token: TokenRef<'a>,
        destination: &mut crate::compiler_frontend::symbols::string_interning::StringTable,
    ) -> Result<Option<StringId>, crate::compiler_frontend::compiler_errors::InfrastructureFailure>
    {
        let Some(id) = token.string_id() else {
            return Ok(None);
        };
        let Some(origin) = self.payload_origin else {
            return Ok(Some(id));
        };
        let spelling = origin.strings.try_resolve(id).ok_or_else(|| {
            crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                format!("donor string handle {id:?} is outside its issuing frozen table"),
            )
        })?;
        Ok(Some(destination.intern(spelling)))
    }

    /// Read the current symbol payload in the requester's string-table domain.
    pub(crate) fn current_string_id_in(
        &self,
        destination: &mut crate::compiler_frontend::symbols::string_interning::StringTable,
    ) -> Result<Option<StringId>, crate::compiler_frontend::compiler_errors::InfrastructureFailure>
    {
        if self.current_tag != TokenTag::SYMBOL {
            return Ok(None);
        }
        let token = self.current_token_ref().ok_or_else(|| {
            crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "symbol token is missing its canonical source view",
            )
        })?;
        if token.string_id().is_none() {
            return Err(
                crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(
                    CompilerStage::HeaderParsing,
                    "canonical symbol token is missing its payload",
                ),
            );
        }
        self.string_id_in(token, destination)
    }

    pub(crate) fn advance(&mut self) {
        let _ = self.cursor.advance();
        self.refresh();
    }

    pub(crate) fn skip_newlines(&mut self) {
        while self.current_tag == TokenTag::NEWLINE {
            self.advance();
        }
    }
}

/// Builds the rejection for one token that cannot continue a declaration shell.
///
/// WHAT: a recognised directive is reported through the typed placement diagnostic that names it
///       and its authored span; every other token keeps the generic unexpected-token diagnostic.
/// WHY: directive recognition is already complete at tokenization, so a `$name` where a variant,
///      field or parameter belongs is a misplaced directive, not an anonymous illegal token. The
///      shell still rejects it: nothing is accepted, attached or recovered.
pub(crate) fn declaration_shell_token_error(
    token_stream: &DeclarationCursor<'_>,
    string_table: &mut StringTable,
) -> Result<DiagnosticDraft, HeaderParseFailure> {
    let span = token_stream.current_span();
    let Some(found) = token_stream
        .current_diagnostic_token(string_table)
        .map_err(|error| {
            HeaderParseFailure::Infrastructure(InfrastructureFailure::malformed_token_projection(
                "declaration-shell diagnostic projection",
                error,
            ))
        })?
    else {
        return Ok(token_lexical::unexpected_end_of_file(None, span));
    };

    // The structural template-head keywords name a slot, never a declaration member.
    let template_head_keyword = match found.tag() {
        TokenTag::FROM => Some(InvalidStatementPositionReason::FromOutsideTemplateHead),
        TokenTag::IN => Some(InvalidStatementPositionReason::InOutsideTemplateHead),
        _ => None,
    };
    if let Some(reason) = template_head_keyword {
        return Ok(choices_control_flow::invalid_statement_position(
            reason, span,
        ));
    }

    if found.tag() == TokenTag::STYLE_DIRECTIVE {
        let name_id = found.string_id();
        let directive_name = string_table.resolve(name_id);
        let style_directives = StyleDirectiveRegistry::built_ins();
        if let Some(spec) = style_directives.find(directive_name) {
            let reason = match spec.kind {
                StyleDirectiveKind::SourceModifier { .. } => {
                    InvalidTemplateDirectiveReason::WrongTarget
                }
                _ => InvalidTemplateDirectiveReason::WrongContext,
            };
            return Ok(templates::invalid_template_directive(
                Some(name_id),
                reason,
                span,
            ));
        }
    }

    Ok(token_lexical::unexpected_token_from_tag(found, span))
}
