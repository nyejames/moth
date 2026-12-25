//! Short-lived cursor used by AST parsers.
//!
//! Canonical parser paths borrow one [`TokenCursor`] over [`SourceTokens`]. Retained parser
//! payloads stay in the canonical source owner and are read through checked [`TokenRef`] views.

use crate::compiler_frontend::ast::templates::template_head_parser::PrescannedHeadRole;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::{ChoiceVariantSeparatorGap, DiagnosticToken};
use crate::compiler_frontend::declaration_syntax::DeclarationCursor;
use crate::compiler_frontend::declaration_syntax::signature_members::{
    SignatureDefaultTokens, SignatureDefaultView,
};
use crate::compiler_frontend::numeric_text::token::NumericLiteralToken;
use crate::compiler_frontend::paths::path_syntax::{PathSyntax, PathSyntaxId, PathSyntaxTable};
use crate::compiler_frontend::source::{LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::style_directives::{PrefixAnnotation, PreparedEntryRun};
use crate::compiler_frontend::symbols::string_interning::{
    FrozenStringTable, StringId, StringTable,
};
use crate::compiler_frontend::tokenizer::tokens::{
    SourceTokens, TokenCursor, TokenIndex, TokenPayloadOrigin, TokenRange, TokenRangeError,
    TokenRef, TokenSequenceId, TokenTag, TokenViewError,
};
use crate::compiler_frontend::utilities::token_scan::skip_prefixes;
use rustc_hash::FxHashMap;
use std::cell::RefCell;
use std::sync::Arc;

/// Mutable AST parser position over a canonical source-token view.
/// The cursor owns no secondary payload store and never materialises a wide token payload for
/// lookahead. Consumers read tags and typed payloads directly from the checked canonical view.
#[derive(Debug)]
pub(crate) struct AstCursor<'a> {
    cursor: TokenCursor<'a>,
    entry_runs: Option<&'a mut std::vec::IntoIter<PreparedEntryRun>>,
    /// Canonical source ownership retained for bounded parser handoffs.
    canonical_owner: Option<Arc<SourceTokens>>,
    /// Optional frozen donor identity for retained foreign bodies.
    ///
    /// The cursor keeps provenance in the donor `SourceTokens` and translates only payloads that a
    /// requester explicitly reads through the `*_in` accessors.
    payload_strings: Option<&'a Arc<FrozenStringTable>>,
    /// Synthetic parser EOF observed at the end of a bounded canonical range.
    ///
    /// WHAT: reports the declaration EOF span without materialising a trailing token.
    /// WHY: canonical initializer cursors share source storage; the EOF is parser data only.
    synthetic_eof: Option<SourceSpan>,
    /// Retains structural evidence so nested-control lookahead and head intake agree.
    head_roles: RefCell<FxHashMap<usize, PrescannedHeadRole>>,
    /// Settled wrapper-application facts by bracket opening, so each is decided once.
    head_applications: RefCell<FxHashMap<usize, bool>>,
}

fn move_token_cursor(
    cursor: &mut TokenCursor<'_>,
    position: usize,
) -> Result<(), InfrastructureFailure> {
    if position < cursor.parser_window_start() {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "AST cursor position precedes its active parser window",
        ));
    }
    if position > cursor.parser_length() {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "AST cursor position exceeds its active parser limit",
        ));
    }
    if cursor.is_segmented() {
        return cursor.set_parser_position(position).map_err(|error| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("AST segmented cursor reposition failed: {error:?}"),
            )
        });
    }
    let position = TokenIndex::try_from_index(position).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "AST cursor position exceeds the checked index domain",
        )
    })?;
    cursor.set_position(position).map_err(|error| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!("AST cursor reposition failed: {error:?}"),
        )
    })
}

impl<'a> AstCursor<'a> {
    fn new_with_owner(cursor: TokenCursor<'a>, canonical_owner: Option<Arc<SourceTokens>>) -> Self {
        Self {
            cursor,
            canonical_owner,
            entry_runs: None,
            payload_strings: None,
            synthetic_eof: None,
            head_roles: RefCell::default(),
            head_applications: RefCell::default(),
        }
    }

    /// Only the root cursor consumes prepared runs. Nested statement bodies capture
    /// their own annotations, even when they share the entry's source token owner.
    pub(crate) fn set_entry_runs(&mut self, runs: &'a mut std::vec::IntoIter<PreparedEntryRun>) {
        self.entry_runs = Some(runs);
    }

    pub(crate) fn take_entry_annotations(
        &mut self,
    ) -> Result<Option<Vec<PrefixAnnotation>>, InfrastructureFailure> {
        let Some(runs) = self.entry_runs.as_mut() else {
            return Ok(None);
        };
        let Some(next) = runs.as_slice().first() else {
            return Ok(None);
        };
        if self.cursor.position() != next.range.start() {
            return Ok(None);
        }
        let target = self
            .cursor
            .parser_position_at_range_end(next.range)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "prepared directive run crossed an entry sequence gap",
                )
            })?;
        let run = runs.next().expect("the current run was just borrowed");
        self.set_position(target)?;
        Ok(Some(run.annotations))
    }

    /// Construct an owner-retaining canonical cursor directly from one canonical source owner.
    ///
    /// The cursor borrows the owner while retaining an `Arc` clone for later bounded parser
    /// handoffs. Filesystem identity lives in the source database and module symbol maps, never
    /// in the cursor.
    pub(crate) fn from_source_tokens(
        source_tokens: &'a Arc<SourceTokens>,
        range: TokenRange,
    ) -> Result<Self, InfrastructureFailure> {
        Self::from_source_tokens_for_handoff(source_tokens, range)
    }

    /// Construct an owner-retaining canonical cursor for a bounded parser handoff.
    ///
    /// The handoff retains only the checked range and source owner; parser facts are read
    /// directly from the cursor view when a consumer asks for them.
    pub(crate) fn from_source_tokens_for_handoff(
        source_tokens: &'a Arc<SourceTokens>,
        range: TokenRange,
    ) -> Result<Self, InfrastructureFailure> {
        let canonical = source_tokens.cursor(range).map_err(|error| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("canonical source range cursor construction failed: {error:?}"),
            )
        })?;
        Ok(Self::new_with_owner(
            canonical,
            Some(Arc::clone(source_tokens)),
        ))
    }

    /// Construct an owner-retaining canonical cursor directly from one segmented sequence.
    ///
    /// Segmented start bodies retain a `TokenSequenceId` rather than a contiguous range;
    /// this shares the same canonical owner without materialising a second payload store.
    pub(crate) fn from_source_sequence(
        source_tokens: &'a Arc<SourceTokens>,
        sequence: TokenSequenceId,
    ) -> Result<Self, InfrastructureFailure> {
        let view = source_tokens.token_sequence(sequence).map_err(|error| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("canonical source sequence cursor construction failed: {error:?}"),
            )
        })?;
        let canonical = view.cursor().map_err(|error| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("canonical source sequence cursor construction failed: {error:?}"),
            )
        })?;
        Ok(Self::new_with_owner(
            canonical,
            Some(Arc::clone(source_tokens)),
        ))
    }

    pub(crate) fn with_payload_strings(mut self, strings: &'a Arc<FrozenStringTable>) -> Self {
        self.payload_strings = Some(strings);
        self
    }

    pub(crate) fn payload_strings(&self) -> Option<&'a Arc<FrozenStringTable>> {
        self.payload_strings
    }
    pub(crate) fn with_synthetic_eof_span(mut self, span: SourceSpan) -> Self {
        self.synthetic_eof = Some(span);
        self
    }

    fn active_start(&self) -> usize {
        self.cursor.parser_window_start()
    }

    /// Canonical token store this cursor reads.
    ///
    /// WHAT: the source owner behind every token fact, used by layout checks that must look past a
    ///       bounded view's end for real authored neighbours.
    pub(crate) fn source_tokens(&self) -> &'a SourceTokens {
        self.cursor.source_tokens()
    }

    /// Exclusive end of the active parser view.
    pub(crate) fn active_end(&self) -> usize {
        self.cursor.parser_length()
    }

    pub(crate) fn current(&self) -> Option<TokenRef<'a>> {
        let token = self.cursor.current()?;
        self.visible_at(self.cursor.parser_position(), token)
    }

    pub(crate) fn current_choice_variant_separator_gap(&self) -> Option<ChoiceVariantSeparatorGap> {
        let token = self.current()?;
        if token.tag() != TokenTag::DOUBLE_COLON {
            return None;
        }

        let shape = token.shape();
        match (
            shape.double_colon_qualifier_attached(),
            shape.double_colon_variant_attached(),
        ) {
            (true, true) => None,
            (false, true) => Some(ChoiceVariantSeparatorGap::Before),
            (true, false) => Some(ChoiceVariantSeparatorGap::After),
            (false, false) => Some(ChoiceVariantSeparatorGap::Both),
        }
    }

    pub(crate) fn previous(&self) -> Option<TokenRef<'a>> {
        let logical_position = self.cursor.parser_position().checked_sub(1)?;
        let token = self.cursor.parser_previous()?;
        self.visible_at(logical_position, token)
    }

    /// Borrow the next token without materialising a wide payload.
    pub(crate) fn peek_next_ref(&self) -> Option<TokenRef<'a>> {
        let position = self.cursor.parser_position();
        let token = if self.cursor.is_segmented() {
            self.cursor.parser_peek_next()
        } else {
            self.cursor.peek_next()
        }?;
        self.visible_at(position.checked_add(1)?, token)
    }

    /// Borrow one token at a parser-coordinate position without materialising a wide payload.
    pub(crate) fn token_ref_at(&self, index: usize) -> Option<TokenRef<'a>> {
        if index < self.active_start() || index >= self.active_end() {
            return None;
        }
        let token = self.cursor.parser_token_at(index)?;
        self.visible_at(index, token)
    }

    /// Looks through parsed groups that contain just the current operand.
    /// A partial result exposes a postfix inside an outer group without treating
    /// that outer expression as transparent.
    pub(crate) fn after_transparent_groups(
        &self,
        mut position: usize,
        count: usize,
    ) -> (usize, bool) {
        for _ in 0..count {
            let closer = self.after_newlines(position);
            if self.token_ref_at(closer).map(|token| token.tag())
                != Some(TokenTag::CLOSE_PARENTHESIS)
            {
                return (closer, false);
            }
            position = closer + 1;
        }
        (position, true)
    }

    pub(crate) fn after_newlines(&self, mut position: usize) -> usize {
        while self.token_ref_at(position).map(|token| token.tag()) == Some(TokenTag::NEWLINE) {
            position += 1;
        }
        position
    }

    /// Returns the canonical closer and its parser position, if visible.
    /// Start bodies and signature defaults keep each bracket pair in one run.
    /// A narrower view can omit the closer: it still bounds lookahead, not cursor movement.
    pub(crate) fn bracket_closer_at(
        &self,
        opening_position: usize,
    ) -> Option<(TokenIndex, Option<usize>)> {
        let opening = self.token_ref_at(opening_position)?;
        if opening.tag() != TokenTag::TEMPLATE_HEAD {
            return None;
        }
        let opening = opening.index();
        let closing = self.source_tokens().bracket_closer(opening)?;
        let position = opening_position + (closing.index() - opening.index());
        let visible = self
            .token_ref_at(position)
            .filter(|token| token.index() == closing)
            .map(|_| position);
        Some((closing, visible))
    }

    pub(crate) fn bracket_closer_position(&self, opening_position: usize) -> Option<usize> {
        let (_, visible) = self.bracket_closer_at(opening_position)?;
        visible
    }

    /// Skip a lexically complete child bracket, leaving its inner delimiters to its parser.
    pub(crate) fn skip_current_bracket(&mut self) -> Result<bool, InfrastructureFailure> {
        let Some(closing) = self.bracket_closer_position(self.position()) else {
            return Ok(false);
        };
        self.set_position(closing + 1)?;
        Ok(true)
    }

    /// Borrow one token by canonical source index, without parser-coordinate translation.
    ///
    /// Canonical ranges such as declaration initializer ranges carry raw source indexes. Segmented
    /// start-body cursors index parser coordinates densely, so `token_ref_at` is wrong for them.
    pub(crate) fn canonical_token_ref_at(&self, index: TokenIndex) -> Option<TokenRef<'a>> {
        self.cursor.source_tokens().token(index).ok()
    }

    /// Borrow one token at an offset from the current parser position.
    pub(crate) fn token_ref_at_offset(&self, offset: usize) -> Option<TokenRef<'a>> {
        self.position()
            .checked_add(offset)
            .and_then(|index| self.token_ref_at(index))
    }

    fn string_id_in(
        &self,
        token: TokenRef<'a>,
        destination: &mut StringTable,
    ) -> Result<Option<StringId>, InfrastructureFailure> {
        let Some(id) = token.string_id() else {
            return Ok(None);
        };
        let Some(strings) = self.payload_strings else {
            return Ok(Some(id));
        };
        let spelling = strings.try_resolve(id).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("donor string handle {id:?} is outside its issuing frozen table"),
            )
        })?;
        Ok(Some(destination.intern(spelling)))
    }

    /// Return a token string payload at an absolute parser position in the requester's table.
    ///
    /// Tag-only lookups deliberately remain separate: callers that consume a string-shaped
    /// payload must opt into this fallible, origin-aware accessor.
    pub(crate) fn token_string_id_at_in(
        &self,
        index: usize,
        destination: &mut StringTable,
    ) -> Result<Option<StringId>, InfrastructureFailure> {
        let Some(token) = self.token_ref_at(index) else {
            return Ok(None);
        };
        if matches!(
            token.tag(),
            TokenTag::SYMBOL
                | TokenTag::STYLE_DIRECTIVE
                | TokenTag::STRING_SLICE_LITERAL
                | TokenTag::RAW_STRING_LITERAL
        ) && token.string_id().is_none()
        {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "canonical string-shaped token is missing its payload",
            ));
        }
        self.string_id_in(token, destination)
    }

    /// Return the current string payload in the requester table's domain.
    pub(crate) fn current_string_id_in(
        &self,
        destination: &mut StringTable,
    ) -> Result<Option<StringId>, InfrastructureFailure> {
        let Some(token) = self.current() else {
            return Ok(None);
        };
        if matches!(
            token.tag(),
            TokenTag::SYMBOL
                | TokenTag::STYLE_DIRECTIVE
                | TokenTag::STRING_SLICE_LITERAL
                | TokenTag::RAW_STRING_LITERAL
        ) && token.string_id().is_none()
        {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "canonical string-shaped token is missing its payload",
            ));
        }

        self.string_id_in(token, destination)
    }
    /// Project the current token into a durable diagnostic payload in the requester's string
    /// domain. Donor-origin strings and numeric text are translated by spelling; static, path,
    /// character and boolean payloads remain compact tag-local values.
    pub(crate) fn current_diagnostic_token(
        &self,
        destination: &mut StringTable,
    ) -> Result<Option<DiagnosticToken>, TokenViewError> {
        self.current()
            .map(|token| {
                DiagnosticToken::try_from_token_ref_in(
                    token,
                    self.payload_strings.map(Arc::as_ref),
                    destination,
                )
            })
            .transpose()
    }

    /// Return the current numeric payload with text IDs translated only when consumed.
    pub(crate) fn current_numeric_literal_in(
        &self,
        destination: &mut StringTable,
    ) -> Result<Option<NumericLiteralToken>, InfrastructureFailure> {
        let Some(token) = self.current() else {
            return Ok(None);
        };
        match self.payload_strings {
            Some(strings) => token
                .numeric_literal_in(strings.as_ref(), destination)
                .map_err(|error| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        format!("donor numeric payload could not be translated: {error:?}"),
                    )
                }),
            None => token
                .numeric_literal()
                .map(|literal| literal.cloned())
                .map_err(|error| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        format!("canonical numeric payload could not be read: {error:?}"),
                    )
                }),
        }
    }

    pub(crate) fn current_path_syntax_id(&self) -> Option<PathSyntaxId> {
        self.current().and_then(TokenRef::path_syntax_id)
    }

    /// Read and validate the current authored path row without cloning its source owner.
    pub(crate) fn current_path_syntax(
        &self,
    ) -> Result<Option<&'a PathSyntax>, InfrastructureFailure> {
        match self.current() {
            Some(token) => token.path_syntax().map_err(|error| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    format!("canonical path payload could not be read: {error:?}"),
                )
            }),
            None => Ok(None),
        }
    }

    pub(crate) fn advance(&mut self) {
        if self.cursor.parser_position() >= self.active_end() || self.cursor.is_at_end() {
            return;
        }
        self.cursor.advance();
    }

    pub(crate) fn skip_newlines(&mut self) {
        while self.current_tag() == TokenTag::NEWLINE && !self.is_at_end() {
            self.advance();
        }
    }

    /// Structural head evidence resolved while looking ahead on this cursor.
    pub(crate) fn head_roles(&self) -> &RefCell<FxHashMap<usize, PrescannedHeadRole>> {
        &self.head_roles
    }

    pub(crate) fn head_applications(&self) -> &RefCell<FxHashMap<usize, bool>> {
        &self.head_applications
    }

    pub(crate) fn position(&self) -> usize {
        self.cursor.parser_position()
    }

    /// Exclusive end of what this cursor may parse.
    pub(crate) fn length(&self) -> usize {
        self.active_end()
    }

    pub(crate) fn span_at(&self, index: usize) -> Option<SourceSpan> {
        self.token_ref_at(index).map(TokenRef::source_span)
    }

    pub(crate) fn declaration_cursor(&self) -> DeclarationCursor<'_> {
        DeclarationCursor::new(self.cursor).with_payload_origin(
            self.payload_strings
                .map(|strings| TokenPayloadOrigin { strings }),
        )
    }

    /// Copy the token cursor at another parser position, for lookahead that leaves this one alone.
    pub(crate) fn token_cursor_at(
        &self,
        position: usize,
    ) -> Result<TokenCursor<'a>, InfrastructureFailure> {
        let mut cursor = self.cursor;
        move_token_cursor(&mut cursor, position)?;
        Ok(cursor)
    }

    /// Returns the position of the first token after any newlines and leading prefixes.
    pub(crate) fn after_prefixes(&self, position: usize) -> Result<usize, InfrastructureFailure> {
        let mut cursor = self.token_cursor_at(position)?;
        skip_prefixes(&mut cursor).map_err(|error| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("AST prefix lookahead left its token view: {error:?}"),
            )
        })?;
        Ok(cursor.parser_position())
    }

    pub(crate) fn set_position(&mut self, position: usize) -> Result<(), InfrastructureFailure> {
        move_token_cursor(&mut self.cursor, position)
    }

    /// Narrow the active parser view's end and return the replaced end for restoration.
    pub(crate) fn set_limit(&mut self, end: usize) -> Result<usize, InfrastructureFailure> {
        let current = self.position();
        if end < current {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "AST cursor parser limit precedes its current position",
            ));
        }
        let previous = self.active_end();
        if end > previous {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "AST cursor parser limit exceeds its active range",
            ));
        }
        let window_start = self.cursor.parser_window_start();
        self.cursor.narrow_parser_window(window_start, end)?;
        Ok(previous)
    }

    /// Restore an end returned by `set_limit`.
    ///
    /// Only a saved end can be restored, so a nested parse can never widen the view it inherited.
    pub(crate) fn restore_limit(&mut self, end: usize) {
        let window_start = self.cursor.parser_window_start();
        self.cursor.restore_parser_window((window_start, end));
    }

    pub(crate) fn is_at_end(&self) -> bool {
        self.position() >= self.active_end() || self.cursor.is_at_end()
    }

    pub(crate) fn nested(&self, range: TokenRange) -> Result<TokenCursor<'a>, TokenRangeError> {
        self.cursor.nested(range)
    }

    /// Create a nested canonical cursor while preserving this cursor's active parser bounds.
    ///
    /// The nested range must fit inside both the current canonical range and any active parser
    /// window/limit. A child built from a bounded parent therefore cannot widen ordinary parser
    /// reads before the window start or after its effective end.
    pub(crate) fn nested_cursor(&self, range: TokenRange) -> Result<Self, TokenRangeError> {
        let active_start = self.active_start();
        let active_end = self.active_end();
        let within_active_bounds = if self.cursor.is_segmented() {
            let start_range = TokenRange::new(range.source(), range.start(), range.start());
            match (
                start_range.and_then(|range| self.cursor.parser_position_at_range_end(range)),
                self.cursor.parser_position_at_range_end(range),
            ) {
                (Some(start), Some(end)) => start >= active_start && end <= active_end,
                _ => true,
            }
        } else {
            range.start().index() >= active_start && range.end().index() <= active_end
        };
        if !within_active_bounds {
            return Err(TokenRangeError::OutOfBounds {
                start: range.start().raw(),
                end: range.end().raw(),
                len: active_end,
            });
        }

        let nested = self.nested(range)?;
        let mut cursor = Self::new_with_owner(nested, self.canonical_owner.clone());
        cursor.payload_strings = self.payload_strings;
        Ok(cursor)
    }

    /// Return to a source range that an earlier parse of the same body already bounded.
    ///
    /// WHY: `nested_cursor` only reaches the segment this cursor is on, and a body can have
    ///      moved past the segment that holds the range.
    pub(crate) fn revisit(&self, range: TokenRange) -> Result<Self, TokenRangeError> {
        let source = TokenCursor::new(self.source_tokens(), range)?;
        let mut cursor = Self::new_with_owner(source, self.canonical_owner.clone());
        cursor.payload_strings = self.payload_strings;
        Ok(cursor)
    }

    /// Use the declaration parser's whitespace-free head runs without copying their tokens.
    pub(crate) fn signature_default_cursor(
        &self,
        default: SignatureDefaultTokens,
    ) -> Result<Self, InfrastructureFailure> {
        let view = default.view(self.source_tokens())?;
        let mut cursor = self.nested_cursor(view.source_extent()).map_err(|error| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "signature default expression range is outside its source owner: {error:?}"
                ),
            )
        })?;
        if let SignatureDefaultView::Sequence(sequence) = view {
            cursor.cursor = sequence.cursor().map_err(|error| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    format!("signature default expression token runs are invalid: {error:?}"),
                )
            })?;
        }
        Ok(cursor)
    }

    /// Create a short-lived canonical child over the half-open parser-position window `[start, end)`.
    ///
    /// Contiguous cursors use source-local positions; segmented cursors use dense sequence
    /// positions, so source gaps are never exposed.
    pub(crate) fn subcursor_window(
        &self,
        start: usize,
        end: usize,
    ) -> Result<Self, InfrastructureFailure> {
        if start > end {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "AST cursor subcursor window is inverted",
            ));
        }
        if start < self.active_start() || end > self.active_end() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "AST cursor subcursor window is outside its active bounds",
            ));
        }

        let mut child = Self::new_with_owner(self.cursor, self.canonical_owner.clone());
        child.payload_strings = self.payload_strings;
        child.synthetic_eof = self.synthetic_eof;
        child.set_position(start)?;
        child.cursor.narrow_parser_window(start, end)?;
        Ok(child)
    }

    pub(crate) fn current_span(&self) -> SourceSpan {
        if let Some(span) = self.current().map(TokenRef::source_span) {
            return span;
        }
        if self.is_at_end()
            && let Some(span) = self.synthetic_eof
        {
            return span;
        }
        SourceSpan::new(self.source_id(), LocalSpan::source_start())
    }

    pub(crate) fn path_syntax_table(&self) -> Result<&PathSyntaxTable, InfrastructureFailure> {
        self.cursor.source_tokens().path_syntax_table()
    }

    pub(crate) fn previous_span(&self) -> Option<SourceSpan> {
        self.previous().map(TokenRef::source_span)
    }

    pub(crate) fn source_id(&self) -> SourceId {
        self.cursor.range().source()
    }

    /// Canonical source owner retained for bounded parser handoffs.
    pub(crate) fn canonical_owner(&self) -> Option<&Arc<SourceTokens>> {
        self.canonical_owner.as_ref()
    }

    /// Mutable access to the underlying canonical token cursor.
    ///
    /// WHAT: lets a focused source-directive helper consume its own operand tokens.
    /// WHY: operand capture must advance the same parser cursor without cloning a token window.
    pub(crate) fn token_cursor_mut(&mut self) -> &mut TokenCursor<'a> {
        &mut self.cursor
    }

    pub(crate) fn current_tag(&self) -> TokenTag {
        self.current()
            .map(|token| token.tag())
            .unwrap_or(TokenTag::EOF)
    }

    /// Validate the current trusted shape before a tag-only scanner turns it into syntax.
    ///
    /// Tag classification remains allocation-free; this explicit boundary is used only by
    /// scanners whose fallback diagnosis would otherwise hide a malformed payload.
    pub(crate) fn validate_current_payload(&self) -> Result<(), InfrastructureFailure> {
        if let Some(token) = self.current() {
            token.validate_payload().map_err(|error| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    format!(
                        "canonical token payload invariant failed at index {}: {error:?}",
                        token.index().raw()
                    ),
                )
            })?;
        }
        Ok(())
    }

    pub(crate) fn peek_next_tag(&self) -> Option<TokenTag> {
        self.peek_next_ref().map(|token| token.tag())
    }

    fn visible_at(&self, logical_position: usize, token: TokenRef<'a>) -> Option<TokenRef<'a>> {
        (logical_position >= self.active_start() && logical_position < self.active_end())
            .then_some(token)
    }
}
