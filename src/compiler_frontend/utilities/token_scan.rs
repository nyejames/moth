//! Shared frontend token-scanning utilities.
//!
//! WHAT: centralizes reusable delimiter-depth and balanced-template scan helpers.
//! WHY: shared depth bookkeeping keeps declaration, multi-bind, header, expression-boundary and
//! template scanners consistent.
//!
//! This module owns generic scan mechanics only.
//! It does NOT own statement/feature semantics or diagnostics policy.

use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::{
    draft::DiagnosticDraft,
    families::{templates, token_lexical},
    labels::LabelDraftMessage,
};
use crate::compiler_frontend::compiler_messages::{
    CommonSyntaxMistakeReason, CompilerStage, SourceScopeConstruct,
};
use crate::compiler_frontend::declaration_syntax::DeclarationCursor;
use crate::compiler_frontend::declaration_syntax::declaration_shell::{
    BindingTargetSyntax, parse_binding_target_syntax,
};
use crate::compiler_frontend::declaration_syntax::type_syntax::{
    ParsedNamedTypeReference, for_each_named_type_in_parsed_ref, token_can_start_type_atom,
};
use crate::compiler_frontend::paths::path_syntax::PathSyntaxId;
use crate::compiler_frontend::source::{LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::style_directives::{
    SourceModifierOperand, StyleDirectiveRegistry, source_modifier_contract,
};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringIdRemap, StringTable};
use crate::compiler_frontend::syntax_errors::expression_position::{
    c_family_operator, spread_typo_token_span, tokens_are_adjacent,
};
use crate::compiler_frontend::tokenizer::line_scanning::tag_continues_into_next_line;
use crate::compiler_frontend::tokenizer::tokens::{
    SourceTokens, TokenCursor, TokenIndex, TokenRange, TokenRangeError, TokenRef, TokenShape,
    TokenTag,
};
use rustc_hash::FxHashSet;

/// Failure lanes for declaration-initializer scanning.
///
/// User-authored unterminated constructs remain structured diagnostics. An impossible scanner
/// state stays a compiler error so the declaration-shell boundary can preserve it as
/// infrastructure instead of fabricating a user-facing diagnostic.
#[derive(Debug)]
pub(crate) enum TokenScanFailure {
    Diagnostic(DiagnosticDraft),
    Infrastructure(InfrastructureFailure),
}

/// A lightweight value-reference hint extracted from a token slice.
///
/// WHAT: records symbol-shaped references in an expression token slice without resolving or
/// parsing the full expression.
/// WHY: dependency sorting and capacity-expression reference discovery both need shallow
/// reference facts without duplicating the scan logic.
#[derive(Clone, Debug)]
pub struct InitializerReference {
    pub name: StringId,
    pub dot_member: Option<StringId>,
    /// A shallow `namespace.member(...)` calls the member, not the root.
    pub dot_member_called: bool,
    /// Exact authored source span of the referenced name, when the token belongs to a source
    /// with a retained identity.
    pub span: Option<SourceSpan>,
    pub followed_by_call: bool,
    pub followed_by_choice_namespace: bool,
}

impl InitializerReference {
    /// Remap the reference names into a merged string table.
    ///
    // Called by per-file frontend output remapping before module-wide dependency sorting.
    pub fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        self.name = remap.get(self.name);
        if let Some(dot_member) = &mut self.dot_member {
            *dot_member = remap.get(*dot_member);
        }
    }
}

/// One expression-qualified selection recognized in a token window.
///
/// WHAT: pairs one authored `PATH` handle with the single `SYMBOL` that immediately follows it on
///       the same physical line, keeping both source-local spans.
/// WHY: the syntax-shape decision "is this one qualified reference?" must have exactly one owner.
///      Occurrence collection and shallow initializer-reference scanning read this recognition
///      instead of each re-deriving an ad-hoc predecessor check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScannedQualifiedSelection {
    pub(crate) path_syntax_id: PathSyntaxId,
    pub(crate) path_span: LocalSpan,
    pub(crate) selected_name: StringId,
    pub(crate) selected_span: LocalSpan,
}

/// Recognize one expression-qualified selection whose `PATH` token sits at `path_index`.
///
/// WHAT: recognizes a dependency path immediately followed by one symbol token.
/// WHY: whitespace produces no token, so an authored physical newline between the path and its
///      selected symbol can only appear as a `NEWLINE` token. Requiring the next token to be the
///      `SYMBOL` therefore enforces the same-line contract without a second line index or a
///      second path parser. Recognition decides syntax shape only; provider and value validity
///      belong to later stages.
pub(crate) fn recognize_qualified_selection(
    tokens: TokenFactView<'_>,
    path_index: usize,
) -> Option<ScannedQualifiedSelection> {
    qualified_selection(
        tokens.get(path_index)?,
        tokens.get(path_index.checked_add(1)?)?,
    )
}

fn qualified_selection(
    path: ScannedToken,
    selected: ScannedToken,
) -> Option<ScannedQualifiedSelection> {
    if path.tag != TokenTag::PATH {
        return None;
    }
    let path_syntax_id = path.path_syntax_id?;
    if selected.tag != TokenTag::SYMBOL {
        return None;
    }
    Some(ScannedQualifiedSelection {
        path_syntax_id,
        path_span: path.span,
        selected_name: selected.symbol?,
        selected_span: selected.span,
    })
}

/// Whether the symbol at `symbol_index` is the selected name owned by the preceding path token.
///
/// WHY: a selected name is not an unrelated bare value reference. Shallow scanners must skip it
///      so no false local-name dependency or collision is derived from the occurrence.
pub(crate) fn scanned_symbol_is_qualified_selection(
    tokens: TokenFactView<'_>,
    symbol_index: usize,
) -> bool {
    let Some(path_index) = symbol_index.checked_sub(1) else {
        return false;
    };
    recognize_qualified_selection(tokens, path_index).is_some()
}

/// Scan short-lived scanned facts for symbol-shaped references.
///
/// WHAT: produces `InitializerReference` hints for every bare symbol that is not a
/// dot/namespace accessor, an assignment target, preceded by a dot/double-colon, a slot
/// target after `from`/`in`, or the selected symbol of a preceding qualified path.
/// WHY: both contiguous and segmented callers use the same forward scan without copying a window.
pub(crate) fn collect_scanned_symbol_references(
    tokens: TokenFactView<'_>,
    source_id: SourceId,
    string_table: &StringTable,
) -> Vec<InitializerReference> {
    collect_symbol_references(
        (0..tokens.len()).filter_map(|index| tokens.shape_and_span(index)),
        source_id,
        string_table,
    )
}

/// Scan a retained cursor in logical order, including across source gaps.
pub(crate) fn collect_cursor_symbol_references(
    mut cursor: TokenCursor<'_>,
    source_id: SourceId,
    string_table: &StringTable,
) -> Vec<InitializerReference> {
    collect_symbol_references(
        // A full cursor parks on its EOF sentinel instead of advancing past it.
        std::iter::from_fn(|| cursor.advance())
            .take_while(|token| token.tag() != TokenTag::EOF)
            .map(|token| (token.shape(), token.span())),
        source_id,
        string_table,
    )
}

/// Position inside a typed slot source: `from key T`, `from, T` or `loop from key [T]`.
///
/// The `from` keyword, its slot key and its type name a slot and a type, never a value, so none
/// of them is a dependency of the enclosing constant. A capacity constant inside the type stays
/// a dependency. As in the template and type parsers, newlines are skipped and a symbol opening
/// a collection type is a capacity only before a type. A non-positive position is not checked
/// here because the parser rejects that slot whichever way `from` is read.
#[derive(Clone, Copy)]
enum SlotTypeScan {
    Outside,
    AwaitingKey { form: TypedSlotForm },
    AfterKey { form: TypedSlotForm },
    InType { form: TypedSlotForm, depth: usize },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TypedSlotForm {
    /// The type ends at the declaration's default or its closing bracket.
    Declaration,
    /// The bracketed collection type is the whole source. Its bindings follow.
    Loop,
}

impl SlotTypeScan {
    fn after(self, before: Option<TokenTag>, tag: TokenTag) -> Self {
        match self {
            Self::Outside => match (tag, before) {
                (TokenTag::FROM, Some(TokenTag::LOOP)) => Self::AwaitingKey {
                    form: TypedSlotForm::Loop,
                },
                (TokenTag::FROM, Some(TokenTag::TEMPLATE_HEAD | TokenTag::IF)) => {
                    Self::AwaitingKey {
                        form: TypedSlotForm::Declaration,
                    }
                }
                _ => Self::Outside,
            },
            Self::AwaitingKey { form } => match tag {
                TokenTag::SYMBOL | TokenTag::NUMERIC_LITERAL => Self::AfterKey { form },
                TokenTag::COMMA if form == TypedSlotForm::Declaration => Self::AfterKey { form },
                TokenTag::TEMPLATE_HEAD if form == TypedSlotForm::Loop => {
                    Self::InType { form, depth: 1 }
                }
                _ => Self::Outside,
            },
            Self::AfterKey { form } => match tag {
                TokenTag::TEMPLATE_HEAD => Self::InType { form, depth: 1 },
                TokenTag::ASSIGN | TokenTag::TEMPLATE_CLOSE | TokenTag::START_TEMPLATE_BODY => {
                    Self::Outside
                }
                _ if form == TypedSlotForm::Declaration => Self::InType { form, depth: 0 },
                _ => Self::Outside,
            },
            Self::InType { form, depth } => match (tag, depth) {
                (TokenTag::TEMPLATE_HEAD, _) => Self::InType {
                    form,
                    depth: depth + 1,
                },
                (TokenTag::TEMPLATE_CLOSE, 0) => Self::Outside,
                (TokenTag::TEMPLATE_CLOSE, 1) if form == TypedSlotForm::Loop => Self::Outside,
                (TokenTag::TEMPLATE_CLOSE, _) => Self::InType {
                    form,
                    depth: depth - 1,
                },
                (TokenTag::ASSIGN | TokenTag::COMMA | TokenTag::START_TEMPLATE_BODY, 0) => {
                    Self::Outside
                }
                _ => self,
            },
        }
    }
}

/// Index explicit typed defaults in lexical order, including deferred operands.
/// A plain read, presence test or collecting fallback is not a default author.
pub(crate) fn typed_default_sites(mut cursor: TokenCursor<'_>) -> Vec<TokenIndex> {
    let mut sites = Vec::new();
    let mut scan = SlotTypeScan::Outside;
    let mut previous = None;
    let mut opening = None;
    while let Some(token) = cursor.advance().filter(|token| !token.is_eof()) {
        let tag = token.tag();
        if tag == TokenTag::NEWLINE {
            continue;
        }
        if tag == TokenTag::FROM {
            opening = Some(token.index());
        } else if tag == TokenTag::ASSIGN
            && matches!(
                scan,
                SlotTypeScan::InType {
                    form: TypedSlotForm::Declaration,
                    depth: 0
                }
            )
        {
            sites.push(opening.take().expect("typed slot opening"));
        }
        // A slot declaration has a single type. Unlike the dependency scan,
        // keep looking for its `=` across generic arguments (`Pair of A, B`).
        if tag == TokenTag::COMMA && matches!(scan, SlotTypeScan::InType { .. }) {
            continue;
        }
        scan = scan.after(previous.replace(tag), tag);
    }
    sites
}

fn collect_symbol_references(
    tokens: impl Iterator<Item = (TokenShape, LocalSpan)>,
    source_id: SourceId,
    string_table: &StringTable,
) -> Vec<InitializerReference> {
    let mut references = Vec::new();

    let mut tokens = tokens.peekable();
    let mut next = tokens.next();
    let mut following = tokens.next();
    let mut previous = None;
    let mut static_slot_target = false;
    let mut slot_type = SlotTypeScan::Outside;
    let mut pending_capacity = None;
    let mut last_meaningful = None;
    let mut directive_registry = None;
    let mut label_operand = false;
    while let Some((shape, span)) = next {
        next = following;
        following = tokens.next();
        let token = ScannedToken::from_shape(shape, span);
        let preceding = previous.replace(token);
        // Only the immediate token belongs to a required label; a newline or another
        // directive ends that operand, and expression operands remain value references.
        let skip_as_label = std::mem::take(&mut label_operand);
        if token.tag == TokenTag::STYLE_DIRECTIVE
            && let Some(name) = shape.string_id()
        {
            let registry = directive_registry.get_or_insert_with(StyleDirectiveRegistry::built_ins);
            label_operand = registry
                .find(string_table.resolve(name))
                .and_then(source_modifier_contract)
                .is_some_and(|(_, operand)| operand == SourceModifierOperand::RequiredLabel);
        }
        let skip_as_slot_target = static_slot_target;
        let mut holds_capacity = false;
        if token.tag != TokenTag::NEWLINE {
            let before = last_meaningful.replace(token.tag);
            if let Some(capacity) = pending_capacity.take()
                && token_can_start_type_atom(token.tag)
            {
                references.push(capacity);
            }
            slot_type = slot_type.after(before, token.tag);
            // The `from` and `in` keywords introduce one static slot key when they are not
            // the slot-loop marker. Authored newlines between the keyword and key keep the
            // pending target, matching the head parsers.
            static_slot_target = match token.tag {
                TokenTag::FROM if before != Some(TokenTag::LOOP) => true,
                TokenTag::IN => true,
                _ => false,
            };
            holds_capacity = matches!(slot_type, SlotTypeScan::InType { .. })
                && token.tag == TokenTag::SYMBOL
                && before == Some(TokenTag::TEMPLATE_HEAD);
            if !holds_capacity && !matches!(slot_type, SlotTypeScan::Outside) {
                continue;
            }
        }

        let Some(name) = token.symbol else {
            continue;
        };

        // Accessor members and qualified selections belong to the preceding token, not to a
        // bare value reference or local dependency of their own.
        if preceding.is_some_and(|previous| {
            matches!(previous.tag, TokenTag::DOT | TokenTag::DOUBLE_COLON)
                || qualified_selection(previous, token).is_some()
        }) {
            continue;
        }

        if skip_as_slot_target || skip_as_label {
            continue;
        }

        let next = next.map(|(shape, _)| shape.tag());
        if next == Some(TokenTag::ASSIGN) || next == Some(TokenTag::AS) {
            continue;
        }

        let dot_member = if next == Some(TokenTag::DOT) {
            following.and_then(|(member, _)| {
                if member.tag() == TokenTag::SYMBOL {
                    member.string_id()
                } else {
                    None
                }
            })
        } else {
            None
        };

        let reference = InitializerReference {
            name,
            dot_member,
            dot_member_called: dot_member.is_some()
                && tokens
                    .peek()
                    .is_some_and(|(token, _)| token.tag() == TokenTag::OPEN_PARENTHESIS),
            span: Some(SourceSpan::new(source_id, token.span)),
            followed_by_call: next == Some(TokenTag::OPEN_PARENTHESIS),
            followed_by_choice_namespace: next == Some(TokenTag::DOUBLE_COLON),
        };
        if holds_capacity {
            pending_capacity = Some(reference);
        } else {
            references.push(reference);
        }
    }

    references
}

#[derive(Default)]
pub(crate) struct BodyLocalBindings {
    pub(crate) names: FxHashSet<StringId>,
    type_reference_spans: FxHashSet<SourceSpan>,
}

impl BodyLocalBindings {
    fn record(&mut self, target: BindingTargetSyntax, update: bool) {
        if !update {
            self.names.insert(target.name);
        }
        for_each_named_type_in_parsed_ref(&target.type_annotation, &mut |reference| {
            let span = match reference {
                ParsedNamedTypeReference::Bare { span, .. }
                | ParsedNamedTypeReference::Qualified { span, .. } => span,
            };
            if let Some(span) = span {
                self.type_reference_spans.insert(span);
            }
        });
    }

    pub(crate) fn filters_reference(&self, reference: &InitializerReference) -> bool {
        self.names.contains(&reference.name)
            || reference
                .span
                .is_some_and(|span| self.type_reference_spans.contains(&span))
    }
}

/// Collect local declarations and type-name occurrences from one const body.
///
/// WHAT: recognizes explicit declaration targets with the shared declaration-shell grammar, plus
///       loop/catch bindings, multi-bind targets and match payload bindings.
/// WHY: const-body dependency scanning sees parameter and local names as bare symbols. Moth
///      forbids shadowing, so a body-local spelling is never a reference to a top-level
///      declaration; filtering these names prevents false graph edges and false cycles without a
///      second expression parser.
pub(crate) fn collect_body_local_bindings(
    tokens: TokenFactView<'_>,
    string_table: &mut StringTable,
) -> Result<BodyLocalBindings, InfrastructureFailure> {
    let mut bindings = BodyLocalBindings::default();
    let mut index = 0usize;
    let mut parenthesis_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut at_statement_start = true;
    let mut previous = None;
    while let Some(token) = tokens.get(index) {
        match token.tag {
            TokenTag::OPEN_PARENTHESIS => parenthesis_depth += 1,
            TokenTag::CLOSE_PARENTHESIS => {
                parenthesis_depth = parenthesis_depth.saturating_sub(1);
            }
            TokenTag::TEMPLATE_HEAD => bracket_depth += 1,
            TokenTag::TEMPLATE_CLOSE => bracket_depth = bracket_depth.saturating_sub(1),
            _ => {}
        }

        let statement_level = parenthesis_depth == 0 && bracket_depth == 0;
        if token.tag == TokenTag::NEWLINE {
            // The same significant token follows every newline in this run.
            index += 1;
            while tokens
                .get(index)
                .is_some_and(|token| token.tag == TokenTag::NEWLINE)
            {
                index += 1;
            }
            if statement_level && !at_statement_start {
                let next = tokens.get(index).map(|token| token.tag);
                at_statement_start = !logical_line_continues(previous, next);
            }
            continue;
        }

        // Executable braces and arm colons can open a statement on their own line.
        // Elsewhere a bare assignment is not a declaration target: named arguments,
        // map entries and an authored `~name` write must not hide external reads.
        let starts_statement = statement_level && at_statement_start;
        at_statement_start = statement_level
            && matches!(
                token.tag,
                TokenTag::MODULE_START | TokenTag::OPEN_CURLY | TokenTag::COLON
            );
        previous = Some(token.tag);
        if parenthesis_depth == 0 {
            if token.tag == TokenTag::TYPE_PARAMETER_BRACKET {
                index = collect_bar_bindings(tokens, index, |name| {
                    bindings.names.insert(name);
                });
                continue;
            }
            if starts_statement {
                if token.tag == TokenTag::WHEN
                    && let Some(name) = tokens
                        .get(index + 1)
                        .filter(|name| name.tag == TokenTag::SYMBOL)
                        .and_then(|name| name.symbol)
                    && tokens
                        .get(index + 2)
                        .is_some_and(|token| token.tag == TokenTag::ASSIGN)
                    && tokens
                        .get(index + 3)
                        .is_some_and(|token| token.tag == TokenTag::CHANNEL_RECEIVE)
                {
                    bindings.names.insert(name);
                }

                let target_index = if token.tag == TokenTag::MUTABLE {
                    index + 1
                } else {
                    index
                };
                if let Some(target) = tokens.get(target_index)
                    && target.tag == TokenTag::SYMBOL
                    && let Some(name) = target.symbol
                    && let Some(next) = collect_binding_targets(
                        tokens,
                        target_index,
                        name,
                        token.tag == TokenTag::MUTABLE,
                        string_table,
                        &mut bindings,
                    )?
                {
                    previous = Some(TokenTag::ASSIGN);
                    index = next;
                    continue;
                }
            }
        }
        index += 1;
    }
    Ok(bindings)
}

/// Collect the facts declared by one statement-level binding target.
///
/// The shared target parser retains each annotation and distinguishes targets from expressions.
/// The `=` confirms a declaration even when the target has no marker or type annotation.
fn collect_binding_targets(
    tokens: TokenFactView<'_>,
    index: usize,
    name: StringId,
    first_is_update: bool,
    string_table: &mut StringTable,
    bindings: &mut BodyLocalBindings,
) -> Result<Option<usize>, InfrastructureFailure> {
    let mut declaration_cursor = DeclarationCursor::new(tokens.cursor_at(index + 1)?);
    let initial_position = declaration_cursor.position();
    let Ok(first_target) = parse_binding_target_syntax(name, &mut declaration_cursor, string_table)
    else {
        return Ok(None);
    };
    let consumed = declaration_cursor
        .position()
        .saturating_sub(initial_position);
    let mut cursor = index + 1 + consumed;
    let mut pending = Vec::new();

    while let Some(separator) = tokens.get(cursor) {
        match separator.tag {
            TokenTag::COMMA => {
                cursor += 1;
                while tokens
                    .get(cursor)
                    .is_some_and(|token| token.tag == TokenTag::NEWLINE)
                {
                    cursor += 1;
                }
                let update = tokens
                    .get(cursor)
                    .is_some_and(|token| token.tag == TokenTag::MUTABLE);
                if update {
                    cursor += 1;
                }
                let Some(next) = tokens.get(cursor) else {
                    break;
                };
                let Some(next_name) = next.symbol.filter(|_| next.tag == TokenTag::SYMBOL) else {
                    break;
                };
                // Each multi-bind target may carry its own annotation or marker after its name.
                let Some(after_name) = tokens.cursor_at(cursor + 1).ok() else {
                    break;
                };
                let mut declaration_cursor = DeclarationCursor::new(after_name);
                let initial_position = declaration_cursor.position();
                let Ok(target) =
                    parse_binding_target_syntax(next_name, &mut declaration_cursor, string_table)
                else {
                    break;
                };
                pending.push((target, update));
                let consumed = declaration_cursor
                    .position()
                    .saturating_sub(initial_position);
                let Some(next_cursor) = (cursor + 1).checked_add(consumed) else {
                    break;
                };
                cursor = next_cursor;
            }
            TokenTag::ASSIGN => {
                bindings.record(first_target, first_is_update);
                for (target, update) in pending {
                    bindings.record(target, update);
                }
                return Ok(Some(cursor + 1));
            }
            _ => break,
        }
    }

    Ok(None)
}

pub(crate) fn collect_bar_bindings(
    tokens: TokenFactView<'_>,
    start: usize,
    mut bind: impl FnMut(StringId),
) -> usize {
    let mut inside = false;
    let mut index = start;
    while index < tokens.len() {
        let Some(token) = tokens.get(index) else {
            break;
        };
        if token.tag == TokenTag::TYPE_PARAMETER_BRACKET {
            if inside {
                return index + 1;
            }
            inside = true;
        } else if inside
            && token.tag == TokenTag::SYMBOL
            && let Some(name) = token.symbol
        {
            // In `field as local`, the field spelling selects a projection. Only
            // the alias introduces a new binding.
            let mut next = index + 1;
            while tokens
                .get(next)
                .is_some_and(|token| token.tag == TokenTag::NEWLINE)
            {
                next += 1;
            }
            if tokens
                .get(next)
                .is_none_or(|token| token.tag != TokenTag::AS)
            {
                bind(name);
            }
        }
        index += 1;
    }
    index
}

/// One short-lived scanned token fact for tag-based shared scanners.
///
/// WHAT: carries the stable `TokenTag`, optional interned symbol payload and exact
///       source-local span for one token in a scan window.
/// WHY: canonical source/token views share one scan implementation without retaining durable
///      references.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScannedToken {
    pub(crate) tag: TokenTag,
    pub(crate) symbol: Option<StringId>,
    pub(crate) path_syntax_id: Option<PathSyntaxId>,
    pub(crate) span: LocalSpan,
}

impl ScannedToken {
    fn from_shape(shape: TokenShape, span: LocalSpan) -> Self {
        let tag = shape.tag();
        Self {
            tag,
            symbol: if tag == TokenTag::SYMBOL {
                shape.string_id()
            } else {
                None
            },
            path_syntax_id: shape.path_syntax_id(),
            span,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TokenFactView<'a> {
    tokens: &'a SourceTokens,
    start: usize,
    end: usize,
}

impl<'a> TokenFactView<'a> {
    pub(crate) fn from_source(tokens: &'a SourceTokens) -> Self {
        Self {
            tokens,
            start: 0,
            end: tokens.len(),
        }
    }

    /// Borrow one checked contiguous canonical source range.
    ///
    /// The range is revalidated against the source owner before its indexes enter the view. The
    /// resulting adapter remains zero-copy and exposes range-local offsets to shared scanners.
    pub(crate) fn from_source_range(
        tokens: &'a SourceTokens,
        range: TokenRange,
    ) -> Result<Self, TokenRangeError> {
        if range.source() != tokens.source() {
            return Err(TokenRangeError::ForeignSource {
                expected: tokens.source(),
                actual: range.source(),
            });
        }
        let range = tokens.range(range.start(), range.end())?;
        Ok(Self {
            tokens,
            start: range.start().index(),
            end: range.end().index(),
        })
    }

    /// Restrict this view to a checked local subrange without projecting token facts.
    pub(crate) fn subrange(self, start: usize, end: usize) -> Option<Self> {
        if start > end || end > self.len() {
            return None;
        }
        Some(Self {
            tokens: self.tokens,
            start: self.start + start,
            end: self.start + end,
        })
    }

    /// Construct a bounded canonical cursor beginning at `offset` in this view.
    ///
    /// WHAT: exposes the same checked token owner the view scans so declaration-shell parsers can
    ///       read one local binding target without materialising a separate token window.
    /// WHY: const-body dependency filtering must reuse the binding grammar instead of inventing a
    ///      second declaration recognizer.
    pub(crate) fn cursor_at(self, offset: usize) -> Result<TokenCursor<'a>, InfrastructureFailure> {
        let end = self.end;
        let absolute = self.start.checked_add(offset).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "const body local-binding cursor offset overflowed",
            )
        })?;
        if absolute > end {
            return Err(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "const body local-binding cursor escaped its token view",
            ));
        }
        let start = u32::try_from(absolute).map_err(|_| {
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "const body local-binding token index exceeds its representation",
            )
        })?;
        let end = u32::try_from(end).map_err(|_| {
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "const body local-binding token end exceeds its representation",
            )
        })?;
        let range = TokenRange::try_new_for(
            self.tokens,
            TokenIndex::from_raw(start),
            TokenIndex::from_raw(end),
        )
        .map_err(|error| {
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                format!("const body local-binding token range failed: {error:?}"),
            )
        })?;
        TokenCursor::new(self.tokens, range).map_err(|error| {
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                format!("const body local-binding cursor failed: {error:?}"),
            )
        })
    }

    pub(crate) fn len(self) -> usize {
        self.end - self.start
    }

    fn shape_and_span(self, index: usize) -> Option<(TokenShape, LocalSpan)> {
        if index >= self.len() {
            return None;
        }
        let absolute = self.start + index;
        Some((
            *self.tokens.shapes().get(absolute)?,
            *self.tokens.spans().get(absolute)?,
        ))
    }

    pub(crate) fn get(self, index: usize) -> Option<ScannedToken> {
        let (shape, span) = self.shape_and_span(index)?;
        Some(ScannedToken::from_shape(shape, span))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct NestingDepth {
    parenthesis: usize,
    brace: usize,
    bracket: usize,
}

impl NestingDepth {
    pub(crate) fn is_top_level(self) -> bool {
        self.parenthesis == 0 && self.brace == 0 && self.bracket == 0
    }

    pub(crate) fn in_bracket(self) -> bool {
        self.bracket != 0
    }

    pub(crate) fn in_brace_or_bracket(self) -> bool {
        self.brace != 0 || self.in_bracket()
    }

    pub(crate) fn step_tag(&mut self, tag: TokenTag) {
        if tag == TokenTag::OPEN_PARENTHESIS {
            self.parenthesis = self.parenthesis.saturating_add(1);
        } else if tag == TokenTag::CLOSE_PARENTHESIS {
            self.parenthesis = self.parenthesis.saturating_sub(1);
        } else if tag == TokenTag::OPEN_CURLY {
            self.brace = self.brace.saturating_add(1);
        } else if tag == TokenTag::CLOSE_CURLY {
            self.brace = self.brace.saturating_sub(1);
        } else if tag == TokenTag::TEMPLATE_HEAD {
            self.bracket = self.bracket.saturating_add(1);
        } else if tag == TokenTag::TEMPLATE_CLOSE {
            self.bracket = self.bracket.saturating_sub(1);
        }
    }
}

/// Find the first requested delimiter at the control's own depth and logical line.
///
/// A nested call, closure or complete bracket owns its internal punctuation. The
/// caller decides which delimiter is valid and retains ownership of consuming it.
pub(crate) fn scan_control_header_boundary(
    cursor: &AstCursor<'_>,
    end_tags: &[TokenTag],
) -> Result<Option<(usize, TokenTag)>, InfrastructureFailure> {
    let mut cursor = cursor.subcursor_window(cursor.position(), cursor.length())?;
    let mut depth = NestingDepth::default();
    // A guard's `if` belongs to this window. The control's own introducer does not.
    let mut previous = None;

    while !cursor.is_at_end() {
        let tag = cursor.current_tag();
        if tag == TokenTag::EOF {
            return Ok((depth.is_top_level() && end_tags.contains(&tag))
                .then_some((cursor.position(), tag)));
        }
        cursor.validate_current_payload()?;
        if depth.is_top_level() {
            if tag != TokenTag::NEWLINE && end_tags.contains(&tag) {
                return Ok(Some((cursor.position(), tag)));
            }

            if matches!(
                tag,
                TokenTag::OPEN_CURLY
                    | TokenTag::CLOSE_CURLY
                    | TokenTag::CLOSE_PARENTHESIS
                    | TokenTag::TEMPLATE_CLOSE
                    | TokenTag::CASE
                    | TokenTag::WHEN
                    | TokenTag::ELSE
                    | TokenTag::THEN
                    | TokenTag::COLON
                    | TokenTag::END
            ) {
                return Ok(None);
            }

            if tag == TokenTag::NEWLINE {
                let newline_index = cursor.position();
                cursor.skip_newlines();
                let next = cursor.current_tag();
                let continues =
                    previous == Some(TokenTag::IF) || logical_line_continues(previous, Some(next));

                if !continues {
                    return Ok(end_tags
                        .contains(&TokenTag::NEWLINE)
                        .then_some((newline_index, TokenTag::NEWLINE)));
                }
                continue;
            }
        }

        if tag == TokenTag::TEMPLATE_HEAD && cursor.skip_current_bracket()? {
            previous = Some(TokenTag::TEMPLATE_CLOSE);
            continue;
        }

        depth.step_tag(tag);
        if tag != TokenTag::NEWLINE {
            previous = Some(tag);
        }
        cursor.advance();
    }

    // Retained initializers end at a window boundary, without a physical EOF row.
    Ok((depth.is_top_level() && end_tags.contains(&TokenTag::EOF))
        .then_some((cursor.position(), TokenTag::EOF)))
}

#[derive(Clone, Copy)]
pub(crate) enum BodyChildViolation {
    SeparatorOrSpread(SourceSpan),
    MapEntry(SourceSpan),
}

/// How a nested bracket's body participates in its enclosing operand stream.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum TemplateBodyChildForm {
    #[default]
    Operand,
    Control,
    Supplied,
}

impl TemplateBodyChildForm {
    /// These bodies share typed operands, but remain placement boundaries for inserts.
    pub(crate) fn traverses_body(self) -> bool {
        matches!(self, Self::Control | Self::Supplied)
    }
}

/// Grammar-only evidence from one authored bracket head. The lexer has already
/// assigned body colons to their owning heads.
#[derive(Default)]
pub(crate) struct BracketHead {
    pub(crate) body_colon: Option<SourceSpan>,
    pub(crate) body_start: Option<usize>,
    /// The first direct `->` in an ordinary item. It alone selects a map.
    pub(crate) map_arrow: Option<SourceSpan>,
    pub(crate) head_spread: Option<SourceSpan>,
    pub(crate) ordinary_dots: Option<SourceSpan>,
    pub(crate) spread_typo: Option<SourceSpan>,
    pub(crate) body_child_violation: Option<BodyChildViolation>,
    pub(crate) operator_mistake: Option<(CommonSyntaxMistakeReason, SourceSpan)>,
    pub(crate) arrow_after_unkeyed: Option<SourceSpan>,
    pub(crate) closing_position: Option<usize>,
    pub(crate) is_empty: bool,
    pub(crate) body_child_form: TemplateBodyChildForm,
    pub(crate) control_body: Option<BracketControlBody>,
    structural_item: bool,
    /// Start of the last item that follows one which could name a wrapper. Only
    /// such a head can apply one without a body, so only it needs a lookup.
    pub(crate) argument_start: Option<usize>,
    /// This bodyless head applies an open wrapper to the items after it. The
    /// grammar can't know that: `resolve_wrapper_application` decides it.
    pub(crate) applies_wrapper: bool,
    /// Position of the head's `in` item. [`Self::insert_key`] reads its key without another walk.
    insert_keyword: Option<usize>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct BracketControlBody {
    pub(crate) start: usize,
    pub(crate) prefix_end: usize,
}

impl BracketHead {
    pub(crate) fn is_structural(&self) -> bool {
        self.structural_item || self.body_colon.is_some() || self.applies_wrapper
    }

    pub(crate) fn uses_template_construction(&self) -> bool {
        self.is_structural() || self.head_spread.is_some()
    }
}

fn scan_bracket_head<'a>(
    source: &SourceTokens,
    closing: Option<TokenIndex>,
    mut index: usize,
    token_at: impl Fn(usize) -> Option<TokenRef<'a>>,
) -> BracketHead {
    // The authored bracket ends here even if an inner parenthesis is unclosed.
    // Bound lookahead too: an operator on the next statement is not head evidence.
    let token_at =
        |index| token_at(index).filter(|token| closing.is_none_or(|close| token.index() < close));
    let mut head = BracketHead::default();
    let mut depth = NestingDepth::default();
    let mut item_start = true;
    let mut ordinary_item = true;
    let mut item_has_arrow = false;
    let mut seen_unkeyed_item = false;
    let mut seen_wrapper_candidate = false;
    let mut first_non_newline = None;
    let mut has_multiple_tokens = false;
    let mut first_control = None;
    // Position of the `if` whose `from` still reads as a bare presence guard.
    let mut presence_guard = None;
    // An arrow that leads its item, repeats in it or touches an operand.
    let mut malformed_arrow = false;
    while let Some(token) = token_at(index) {
        let tag = token.tag();
        index += 1;
        if tag == TokenTag::EOF {
            break;
        }
        if tag != TokenTag::NEWLINE && !has_multiple_tokens {
            has_multiple_tokens = first_non_newline.replace(tag).is_some();
        }
        if depth.is_top_level() {
            match tag {
                TokenTag::TEMPLATE_CLOSE | TokenTag::CLOSE_CURLY => break,
                TokenTag::START_TEMPLATE_BODY => {
                    head.body_colon = Some(token.source_span());
                    head.body_start = Some(index);
                    head.control_body = first_control.map(|prefix_end| BracketControlBody {
                        start: index,
                        prefix_end,
                    });
                    break;
                }
                TokenTag::NEWLINE => continue,
                TokenTag::COMMA => {
                    head.body_child_violation.get_or_insert_with(|| {
                        BodyChildViolation::SeparatorOrSpread(token.source_span())
                    });
                    seen_unkeyed_item |= !item_start && ordinary_item && !item_has_arrow;
                    item_has_arrow = false;
                    item_start = true;
                    presence_guard = None;
                    continue;
                }
                // A tested value makes the guard an ordinary condition.
                TokenTag::IS => {
                    if let Some(position) = presence_guard.take() {
                        first_control.get_or_insert(position);
                    }
                }
                _ => {}
            }
            if tag == TokenTag::VARIADIC {
                if item_start {
                    head.head_spread.get_or_insert_with(|| token.source_span());
                }
                if item_start || ordinary_item {
                    head.ordinary_dots
                        .get_or_insert_with(|| token.source_span());
                    if head.spread_typo.is_none() {
                        head.spread_typo =
                            token_at(index).and_then(|next| spread_typo_token_span(token, next));
                    }
                }
                head.body_child_violation.get_or_insert_with(|| {
                    BodyChildViolation::SeparatorOrSpread(token.source_span())
                });
            }
            if item_start {
                malformed_arrow |= tag == TokenTag::ARROW;
                if seen_wrapper_candidate {
                    head.argument_start = Some(index - 1);
                }
                seen_wrapper_candidate |= matches!(
                    tag,
                    TokenTag::SYMBOL
                        | TokenTag::PATH
                        | TokenTag::OPEN_PARENTHESIS
                        | TokenTag::TEMPLATE_HEAD
                );
                let starts_from_guard = tag == TokenTag::IF && {
                    let mut lookahead = index;
                    loop {
                        match token_at(lookahead).map(|token| token.tag()) {
                            Some(TokenTag::NEWLINE) => lookahead += 1,
                            Some(next) => break next == TokenTag::FROM,
                            None => break false,
                        }
                    }
                };
                if starts_from_guard {
                    head.body_child_form = TemplateBodyChildForm::Supplied;
                    presence_guard = Some(index - 1);
                    ordinary_item = false;
                    head.structural_item = true;
                    item_start = false;
                } else {
                    let control = matches!(tag, TokenTag::IF | TokenTag::LOOP);
                    if control {
                        first_control.get_or_insert(index - 1);
                    }
                    if tag == TokenTag::IN {
                        head.insert_keyword.get_or_insert(index - 1);
                    }
                    let structural_keyword = matches!(tag, TokenTag::FROM | TokenTag::IN);
                    ordinary_item =
                        tag != TokenTag::STYLE_DIRECTIVE && !control && !structural_keyword;
                    head.structural_item |= !ordinary_item;
                    item_start = false;
                }
            }
            if ordinary_item && tag == TokenTag::ARROW {
                if seen_unkeyed_item {
                    head.arrow_after_unkeyed
                        .get_or_insert_with(|| token.source_span());
                }
                let shape = token.shape();
                malformed_arrow |=
                    item_has_arrow || shape.arrow_left_attached() || shape.arrow_right_attached();
                item_has_arrow = true;
                head.map_arrow.get_or_insert_with(|| token.source_span());
                head.body_child_violation
                    .get_or_insert_with(|| BodyChildViolation::MapEntry(token.source_span()));
            }
            if ordinary_item && tag == TokenTag::ASSIGN {
                let assign = index - 1;
                if let Some(prefix) = token_at(assign - 1) {
                    if matches!(prefix.tag(), TokenTag::HASH | TokenTag::MUTABLE)
                        && tokens_are_adjacent(prefix, token)
                    {
                        // Leave declaration punctuation for the template head's
                        // expression parser to reject.
                        continue;
                    }
                    if prefix.tag() == TokenTag::BANG
                        && let Some(mistake) = c_family_operator([prefix, token].into_iter())
                    {
                        head.operator_mistake = Some(mistake);
                        break;
                    }
                }
                // No ordinary bracket item takes a direct `=`.
                head.operator_mistake = Some(
                    c_family_operator((assign..).map_while(&token_at)).unwrap_or_else(|| {
                        (
                            CommonSyntaxMistakeReason::MapEqualsSeparator,
                            token.source_span(),
                        )
                    }),
                );
                break;
            }
        }
        // The retained closer lets outer classifications skip child heads and bodies.
        // Check the logical coordinate as well so a bounded or segmented viewport never
        // follows an endpoint it does not contain.
        if tag == TokenTag::TEMPLATE_HEAD
            && let Some(close) = source.bracket_closer(token.index())
        {
            let logical_close = index - 1 + (close.index() - token.index().index());
            if token_at(logical_close).is_some_and(|token| token.index() == close) {
                index = logical_close + 1;
                continue;
            }
        }
        depth.step_tag(tag);
    }
    // Entry parsing rejects a malformed arrow itself, before it reaches a later operator.
    if malformed_arrow {
        head.operator_mistake = None;
    }
    if first_control.is_some() {
        head.body_child_form = TemplateBodyChildForm::Control;
    }
    // A map entry is never a wrapper argument.
    if head.map_arrow.is_some() {
        head.argument_start = None;
    }
    head.is_empty =
        !has_multiple_tokens && matches!(first_non_newline, None | Some(TokenTag::ARROW));
    head
}

pub(crate) fn classify_ast_bracket(token_stream: &AstCursor<'_>) -> BracketHead {
    classify_ast_bracket_at(token_stream, token_stream.position())
}

pub(crate) fn classify_ast_bracket_at(
    token_stream: &AstCursor<'_>,
    position: usize,
) -> BracketHead {
    let source = token_stream.source_tokens();
    let closer = token_stream.bracket_closer_at(position);
    let mut head = scan_bracket_head(
        source,
        closer.map(|(index, _)| index),
        position + 1,
        |index| token_stream.token_ref_at(index),
    );
    head.closing_position = closer.and_then(|(_, position)| position);
    head.is_empty &= head.closing_position.is_some();
    head
}

/// Count the remaining top-level positional items of a parenthesised list, from the
/// cursor through the list's matching `)`.
///
/// WHAT: call arguments and choice payload captures report the total authored count when
/// they reject the first extra item.
/// WHY: the list's opening parenthesis is already consumed, so `NestingDepth` starts at zero.
/// A named entry (`name = ...`) is reported by its own diagnostic, so the scan stops there
/// and the count names positional items only.
pub(crate) fn count_remaining_top_level_positional_items(token_stream: &AstCursor) -> usize {
    let mut depth = NestingDepth::default();
    let mut offset = 0usize;
    let mut count = 0usize;
    let mut in_item = false;
    let remaining = token_stream
        .length()
        .saturating_sub(token_stream.position());

    while offset < remaining {
        let Some(token) = token_stream.token_ref_at_offset(offset) else {
            break;
        };
        let tag = token.tag();
        if tag == TokenTag::EOF {
            break;
        }

        if depth.is_top_level() {
            if tag == TokenTag::CLOSE_PARENTHESIS {
                break;
            }
            if tag == TokenTag::COMMA {
                in_item = false;
                offset += 1;
                continue;
            }
            if tag == TokenTag::NEWLINE {
                offset += 1;
                continue;
            }
            if !in_item {
                if item_at_offset_is_named(token_stream, offset) {
                    break;
                }
                count += 1;
                in_item = true;
            }
        }

        depth.step_tag(tag);
        offset += 1;
    }
    count
}

fn item_at_offset_is_named(token_stream: &AstCursor, offset: usize) -> bool {
    token_stream
        .token_ref_at_offset(offset)
        .map(|token| token.tag())
        == Some(TokenTag::SYMBOL)
        && token_stream
            .token_ref_at_offset(offset.saturating_add(1))
            .map(|token| token.tag())
            == Some(TokenTag::ASSIGN)
}

/// Shared delimiter ownership for retained code. The brace itself, not the shape of
/// a control header, determines where the body closes. Header facts only refine EOF labels.
#[derive(Default)]
pub(crate) struct RetainedDelimiters<'a> {
    open: Vec<RetainedOpener<'a>>,
    control: Option<SourceScopeConstruct>,
    previous: Option<TokenTag>,
    statement_start: bool,
    newline_follower: Option<(TokenIndex, Option<TokenTag>)>,
}

struct RetainedOpener<'a> {
    token: TokenRef<'a>,
    scope: Option<SourceScopeConstruct>,
    outer_control: Option<SourceScopeConstruct>,
    inner_closer: Option<SourceSpan>,
}

impl<'a> RetainedDelimiters<'a> {
    pub(crate) fn function_body(opening: TokenRef<'a>) -> Self {
        let mut delimiters = Self::default();
        delimiters.open(opening, Some(SourceScopeConstruct::FunctionBody));
        delimiters.statement_start = true;
        delimiters
    }

    pub(crate) fn is_top_level(&self) -> bool {
        self.open.is_empty()
    }

    /// A complete bracket is one operand regardless of its nested code or raw body.
    pub(crate) fn record_bracket_operand(&mut self) {
        self.previous = Some(TokenTag::TEMPLATE_CLOSE);
        self.statement_start = false;
        self.newline_follower = None;
    }

    fn open(&mut self, token: TokenRef<'a>, scope: Option<SourceScopeConstruct>) {
        self.open.push(RetainedOpener {
            token,
            scope,
            outer_control: self.control.take(),
            inner_closer: None,
        });
    }

    fn close(&mut self, token: TokenRef<'a>, expected_opening: TokenTag) {
        if let Some(opener) = self
            .open
            .pop_if(|entry| entry.token.tag() == expected_opening)
        {
            self.control = opener.outer_control;
            if expected_opening == TokenTag::OPEN_CURLY
                && let Some(parent) = self.open.last_mut()
            {
                parent.inner_closer = Some(token.source_span());
            }
        }
    }

    fn newline_follower(&mut self, rest: TokenCursor<'a>) -> Option<TokenTag> {
        let position = rest.position();
        let follower = match self.newline_follower {
            Some((previous, follower))
                if position == previous || position.raw() == previous.raw().saturating_add(1) =>
            {
                follower
            }
            _ => next_significant_tag(rest),
        };
        self.newline_follower = Some((position, follower));
        follower
    }

    pub(crate) fn step(&mut self, token: TokenRef<'a>, rest: TokenCursor<'a>) {
        let tag = token.tag();
        if tag != TokenTag::NEWLINE {
            self.newline_follower = None;
        }
        match tag {
            TokenTag::OPEN_CURLY => {
                let mut scope = self.control.take();
                if scope == Some(SourceScopeConstruct::IfBlock)
                    && self.previous != Some(TokenTag::IF)
                    && rest
                        .current()
                        .is_some_and(|token| token.tag() == TokenTag::NEWLINE)
                    && next_significant_tag(rest) == Some(TokenTag::CASE)
                {
                    scope = Some(SourceScopeConstruct::MatchBlock);
                }
                if scope.is_none()
                    && self.statement_start
                    && self
                        .open
                        .last()
                        .is_none_or(|entry| entry.token.tag() == TokenTag::OPEN_CURLY)
                {
                    scope = Some(SourceScopeConstruct::PlainScope);
                }
                self.open(token, scope);
            }
            TokenTag::OPEN_PARENTHESIS | TokenTag::TEMPLATE_HEAD => self.open(token, None),
            TokenTag::CLOSE_CURLY => self.close(token, TokenTag::OPEN_CURLY),
            TokenTag::CLOSE_PARENTHESIS => self.close(token, TokenTag::OPEN_PARENTHESIS),
            TokenTag::TEMPLATE_CLOSE => self.close(token, TokenTag::TEMPLATE_HEAD),

            TokenTag::IF if self.control != Some(SourceScopeConstruct::LoopBlock) => {
                self.control = Some(SourceScopeConstruct::IfBlock);
            }
            TokenTag::LOOP => self.control = Some(SourceScopeConstruct::LoopBlock),
            TokenTag::CATCH => self.control = Some(SourceScopeConstruct::CatchHandler),

            TokenTag::NEWLINE => {
                let continued_guard = self.control == Some(SourceScopeConstruct::LoopBlock)
                    && self.previous == Some(TokenTag::IF);
                if self.previous == Some(TokenTag::COLON)
                    || (!continued_guard
                        && !logical_line_continues(self.previous, self.newline_follower(rest)))
                {
                    self.control = None;
                    self.statement_start = true;
                }
                return;
            }

            // Capture lists can contain commas before the body opens.
            TokenTag::THEN
            | TokenTag::ELSE
            | TokenTag::CASE
            | TokenTag::WHEN
            | TokenTag::COLON
            | TokenTag::END => self.control = None,
            _ => {}
        }
        self.statement_start = matches!(
            tag,
            TokenTag::MODULE_START | TokenTag::OPEN_CURLY | TokenTag::COLON
        );
        self.previous = Some(tag);
    }

    pub(crate) fn unclosed_diagnostic(
        &self,
        source: &SourceTokens,
        start: TokenIndex,
        end: TokenIndex,
        end_span: Option<SourceSpan>,
        string_table: &mut StringTable,
    ) -> Option<DiagnosticDraft> {
        let opener = self.open.last()?;
        // A completed child bracket was opaque during capture. If the enclosing range is
        // truncated, a group trapped in that bracket can be the later unmatched opener.
        let token_at = |index| {
            (index < end.index())
                .then(|| TokenIndex::try_from_index(index))
                .flatten()
                .and_then(|index| source.token(index).ok())
        };
        if let Some(inner) = innermost_unclosed_opener(
            start.max(opener.token.index()).index()..end.index(),
            DelimiterBoundary::EndOfFile,
            token_at,
        ) && inner.index() > opener.token.index()
        {
            return Some(unclosed_delimiter_eof_diagnostic(
                Some(delimiter_at_opener(source, inner, token_at)),
                end_span,
                None,
                string_table,
            ));
        }
        let span = opener.token.source_span();
        Some(if let Some(scope) = opener.scope {
            token_lexical::unclosed_source_scope(scope, end_span, span, opener.inner_closer)
        } else if opener.token.tag() == TokenTag::TYPE_PARAMETER_BRACKET {
            token_lexical::unexpected_end_of_file(Some(string_table.intern("|")), end_span)
                .with_label(
                    Some(span),
                    Some(LabelDraftMessage::UnclosedDelimiterStartsHere),
                )
        } else {
            unclosed_delimiter_eof_diagnostic(
                Some(delimiter_at_opener(source, opener.token, token_at)),
                end_span,
                None,
                string_table,
            )
        })
    }
}

/// The line owning an expression ends only when neither side carries it forward.
pub(crate) fn logical_line_continues(previous: Option<TokenTag>, next: Option<TokenTag>) -> bool {
    let is_range_operator = |tag| {
        matches!(
            tag,
            TokenTag::EXCLUSIVE_RANGE | TokenTag::THROUGH | TokenTag::BY
        )
    };
    previous.is_some_and(|tag| tag_continues_into_next_line(tag) || is_range_operator(tag))
        || next.is_some_and(|tag| {
            is_range_operator(tag) || (tag != TokenTag::END && tag.continues_expression())
        })
}

fn next_significant_tag(mut cursor: TokenCursor<'_>) -> Option<TokenTag> {
    while let Some(token) = cursor.advance() {
        if token.tag() != TokenTag::NEWLINE {
            return Some(token.tag());
        }
    }
    None
}

/// A balanced bracket owns all of its code and literal punctuation. Skip it as
/// one operand so malformed internal groups cannot alter the enclosing range.
pub(crate) fn skip_balanced_bracket(
    cursor: &mut TokenCursor<'_>,
    opening: TokenRef<'_>,
) -> Result<bool, TokenRangeError> {
    let Some(close) = cursor.source_tokens().bracket_closer(opening.index()) else {
        return Ok(false);
    };
    let end = TokenIndex::from_raw(close.raw() + 1);
    // A parser window can be narrower than the retained source segment.
    if end > cursor.range().end()
        || end.index() - cursor.position().index()
            > cursor.parser_length() - cursor.parser_position()
    {
        return Ok(false);
    }
    cursor.set_position(end)?;
    Ok(true)
}

/// Skips documentation's `--` and its bracket pair, leaving the cursor on what follows.
///
/// Returns false without moving when the cursor isn't on a complete `--[...]`.
pub(crate) fn skip_documentation(cursor: &mut TokenCursor<'_>) -> Result<bool, TokenRangeError> {
    if cursor.current().map(TokenRef::tag) != Some(TokenTag::DOC_COMMENT) {
        return Ok(false);
    }
    let mut after_marker = *cursor;
    after_marker.advance();
    let Some(opening) = after_marker.current() else {
        return Ok(false);
    };
    if !skip_balanced_bracket(&mut after_marker, opening)? {
        return Ok(false);
    }
    *cursor = after_marker;
    Ok(true)
}

/// Skips newlines and leading prefixes to reach the item they are written above.
///
/// WHAT: passes complete documentation, `$` directives and `must NAME`.
/// WHY: a prefix never decides which construct a body holds, so lookahead must classify the
///      item after it. Attachment still owns whether that item accepts the prefix.
pub(crate) fn skip_prefixes(cursor: &mut TokenCursor<'_>) -> Result<(), TokenRangeError> {
    while let Some(tag) = cursor.current().map(TokenRef::tag) {
        match tag {
            TokenTag::NEWLINE => {
                cursor.advance();
            }
            TokenTag::STYLE_DIRECTIVE | TokenTag::MUST => {
                cursor.advance();
                // A constraint name, region label or route is the only operand.
                if matches!(
                    cursor.current().map(TokenRef::tag),
                    Some(TokenTag::SYMBOL | TokenTag::PATH)
                ) {
                    cursor.advance();
                }
            }
            _ => {
                if !skip_documentation(cursor)? {
                    break;
                }
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RecordPipeAction {
    Open,
    Close,
    Ignore,
}

/// Shared `|...|` member-list lookahead over an index-addressed token view.
///
/// Both canonical cursor callers supply one lightweight fact probe, keeping lookahead boundaries
/// identical without cloning non-`Copy` token payloads.
fn pipe_opens_member_list_with(
    fact_at: impl Fn(usize) -> Option<PipeMemberFact>,
    pipe_index: usize,
    allow_value_first: bool,
) -> bool {
    let skip_newlines = |mut cursor: usize| {
        while fact_at(cursor).is_some_and(|fact| fact.tag == TokenTag::NEWLINE) {
            cursor = cursor.saturating_add(1);
        }
        cursor
    };

    let mut cursor = skip_newlines(pipe_index.saturating_add(1));
    if fact_at(cursor).is_some_and(|fact| fact.tag == TokenTag::TYPE_PARAMETER_BRACKET) {
        return true;
    }
    match fact_at(cursor).map(|fact| fact.shape) {
        Some(PipeMemberShape::Name) => {
            cursor = skip_newlines(cursor.saturating_add(1));
            !fact_at(cursor).is_some_and(|fact| fact.tag == TokenTag::TYPE_PARAMETER_BRACKET)
        }
        Some(PipeMemberShape::Value) => allow_value_first,
        Some(PipeMemberShape::Other) | None => false,
    }
}

/// Only the distinctions consumed by the shared lookahead are modeled, so canonical callers avoid
/// cloning full token payloads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PipeMemberFact {
    tag: TokenTag,
    shape: PipeMemberShape,
}

impl PipeMemberFact {
    fn of_ref(token: TokenRef<'_>) -> Self {
        Self::of_tag(token.tag())
    }

    fn of_tag(tag: TokenTag) -> Self {
        Self {
            tag,
            shape: PipeMemberShape::of_tag(tag),
        }
    }
}

/// Narrow shape probe for pipe-list member classification.
///
/// Only the distinctions consumed by the shared lookahead are modeled, so canonical callers avoid
/// cloning full token payloads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PipeMemberShape {
    Name,
    Value,
    Other,
}
impl PipeMemberShape {
    fn of_tag(tag: TokenTag) -> Self {
        match tag {
            TokenTag::SYMBOL | TokenTag::THIS => Self::Name,
            TokenTag::NUMERIC_LITERAL
            | TokenTag::STRING_SLICE_LITERAL
            | TokenTag::RAW_STRING_LITERAL
            | TokenTag::CHAR_LITERAL
            | TokenTag::BOOL_LITERAL
            | TokenTag::NONE_LITERAL
            | TokenTag::PATH => Self::Value,
            _ => Self::Other,
        }
    }
}

/// True when `|` at `pipe_offset` opens a balanced `|...|` member list on a live cursor.
///
/// This reads through [`AstCursor::token_ref_at_offset`] so the multi-bind lookahead follows the
fn pipe_opens_member_list_at_cursor(
    token_stream: &AstCursor,
    pipe_offset: usize,
    allow_value_first: bool,
) -> bool {
    pipe_opens_member_list_with(
        |offset| {
            token_stream
                .token_ref_at_offset(offset)
                .map(PipeMemberFact::of_ref)
        },
        pipe_offset,
        allow_value_first,
    )
}

fn classify_pipe_list_at_cursor(
    token_stream: &AstCursor,
    pipe_index: usize,
    pipe_list_depth: usize,
    nesting_is_top_level: bool,
    allow_value_first: bool,
) -> RecordPipeAction {
    record_pipe_action(
        pipe_list_depth,
        nesting_is_top_level,
        pipe_opens_member_list_at_cursor(token_stream, pipe_index, allow_value_first),
    )
}

/// Map one pipe observation to its record-list depth action.
///
/// WHAT: single branching body shared by the slice and cursor classifiers.
/// WHY: depth/top-level handling must stay identical across both scan lanes.
fn record_pipe_action(
    pipe_list_depth: usize,
    nesting_is_top_level: bool,
    opens_member_list: bool,
) -> RecordPipeAction {
    if !nesting_is_top_level {
        return RecordPipeAction::Ignore;
    }

    if pipe_list_depth == 0 && opens_member_list {
        RecordPipeAction::Open
    } else if pipe_list_depth > 0 {
        RecordPipeAction::Close
    } else {
        RecordPipeAction::Ignore
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TemplateBalance {
    opened: usize,
    closed: usize,
}

impl TemplateBalance {
    pub(crate) fn with_opening_template() -> Self {
        Self {
            opened: 1,
            closed: 0,
        }
    }

    pub(crate) fn has_unclosed_templates(self) -> bool {
        self.opened > self.closed
    }

    pub(crate) fn step_tag(&mut self, tag: TokenTag) {
        if tag == TokenTag::TEMPLATE_HEAD {
            self.opened = self.opened.saturating_add(1);
        } else if tag == TokenTag::TEMPLATE_CLOSE {
            self.closed = self.closed.saturating_add(1);
        }
    }
}

/// Tracks template nesting for header-stage scans.
///
/// WHAT: balances `TEMPLATE_HEAD`/`TEMPLATE_CLOSE` tokens.
/// WHY: header-stage scanners run before AST body parsing and only need the token-level balance
/// that tokenization guarantees. Whether a balanced bracket group later becomes literal text
/// under a suppressing style is a body-parser decision, not a header-scan exception.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TemplateNestingTracker {
    balance: TemplateBalance,
}

impl TemplateNestingTracker {
    /// Starts a scan whose authored opening token is already consumed.
    pub(crate) fn with_opening_template() -> Self {
        Self {
            balance: TemplateBalance::with_opening_template(),
        }
    }

    pub(crate) fn has_unclosed_templates(self) -> bool {
        self.balance.has_unclosed_templates()
    }

    /// Steps over one token tag.
    pub(crate) fn step_tag(&mut self, tag: TokenTag) {
        self.balance.step_tag(tag);
    }
}

/// One still-open delimiter found by the EOF scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UnclosedDelimiter {
    Bracket(SourceSpan),
    StructuralBracket(SourceSpan),
    Parenthesis(SourceSpan),
    Brace(SourceSpan),
}

impl UnclosedDelimiter {
    /// The delimiter EOF is missing.
    pub(crate) const fn expected_delimiter(self) -> &'static str {
        match self {
            Self::Bracket(_) | Self::StructuralBracket(_) => "]",
            Self::Parenthesis(_) => ")",
            Self::Brace(_) => "}",
        }
    }

    /// The authored opener that still owns a closing delimiter.
    const fn opening_span(self) -> SourceSpan {
        match self {
            Self::Bracket(span)
            | Self::StructuralBracket(span)
            | Self::Parenthesis(span)
            | Self::Brace(span) => span,
        }
    }
}

/// Builds the EOF diagnostic for a token region left open by a truncated scan.
///
/// WHAT: names a missing template bracket or the innermost unmatched `)`/`}`, falling back to
/// the caller's expected delimiter (or a bare EOF) when the region balances.
/// WHY: header function-body capture and signature-member default scanning share one EOF rule;
/// keeping it here makes their template-vs-delimiter precedence and wording identical. The
/// opener label is the only link from the truncation back to the authored `(` or `{`, so callers
/// pass the opener the scan already found rather than rescanning the region here.
pub(crate) fn unclosed_delimiter_eof_diagnostic(
    unclosed: Option<UnclosedDelimiter>,
    eof_span: Option<SourceSpan>,
    fallback_expected_delimiter: Option<&'static str>,
    string_table: &mut StringTable,
) -> DiagnosticDraft {
    match unclosed {
        Some(UnclosedDelimiter::StructuralBracket(opening)) => {
            templates::missing_closing_bracket(eof_span, Some(opening))
        }
        Some(delimiter) => token_lexical::unexpected_end_of_file(
            Some(string_table.intern(delimiter.expected_delimiter())),
            eof_span,
        )
        .with_label(
            Some(delimiter.opening_span()),
            Some(LabelDraftMessage::UnclosedDelimiterStartsHere),
        ),
        None => token_lexical::unexpected_end_of_file(
            fallback_expected_delimiter.map(|delimiter| string_table.intern(delimiter)),
            eof_span,
        ),
    }
}

/// A real closer belongs to its enclosing operand window. At EOF the
/// innermost error can instead be trapped inside a completed child bracket.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DelimiterBoundary {
    BracketClose,
    EndOfFile,
}

/// Find the latest unmatched opener within a canonical or bounded parser view.
/// Each bracket owns its groups: the `)` in `[f([g(1], 2)` closes `f`, not `g`.
/// A stray `]` has no such boundary and cannot split a balanced group.
pub(crate) fn innermost_unclosed_opener<'a>(
    range: std::ops::Range<usize>,
    boundary: DelimiterBoundary,
    token_at: impl Fn(usize) -> Option<TokenRef<'a>>,
) -> Option<TokenRef<'a>> {
    let mut brackets = Vec::new();
    let mut parentheses = Vec::new();
    let mut braces = Vec::new();
    let mut trapped = None;
    for index in range {
        match token_at(index)?.tag() {
            TokenTag::TEMPLATE_HEAD => brackets.push(index),
            TokenTag::TEMPLATE_CLOSE => {
                if let Some(opening) = brackets.pop() {
                    for groups in [&mut parentheses, &mut braces] {
                        while let Some(group) = groups.pop_if(|group| *group > opening) {
                            if boundary == DelimiterBoundary::EndOfFile {
                                trapped = trapped.max(Some(group));
                            }
                        }
                    }
                }
            }
            TokenTag::OPEN_PARENTHESIS => parentheses.push(index),
            TokenTag::CLOSE_PARENTHESIS if parentheses.last() > brackets.last() => {
                parentheses.pop();
            }
            TokenTag::OPEN_CURLY => braces.push(index),
            TokenTag::CLOSE_CURLY if braces.last() > brackets.last() => {
                braces.pop();
            }
            _ => {}
        }
    }
    [trapped, brackets.pop(), parentheses.pop(), braces.pop()]
        .into_iter()
        .flatten()
        .max()
        .and_then(token_at)
}

/// Classify the opener for EOF reporting. Pipe lists need declaration-specific
/// lookahead to distinguish them from other uses of `|`, so their scanner owns them.
pub(crate) fn innermost_unclosed_delimiter(
    source: &SourceTokens,
    start: TokenIndex,
    eof: TokenIndex,
) -> Option<UnclosedDelimiter> {
    let end = eof.index().min(source.len());
    let token_at = |index| {
        if index >= end {
            return None;
        }
        source.token(TokenIndex::try_from_index(index)?).ok()
    };
    let opening =
        innermost_unclosed_opener(start.index()..end, DelimiterBoundary::EndOfFile, token_at)?;
    Some(delimiter_at_opener(source, opening, token_at))
}

/// The key named by the `in` item of the template head at `opening`, if it has one.
///
/// Header preparation records it as syntax. It doesn't know what the key addresses.
pub(crate) fn head_insert_key(source: &SourceTokens, opening: TokenIndex) -> Option<TokenRef<'_>> {
    let token_at = |index| source.token(TokenIndex::try_from_index(index)?).ok();
    let head = scan_bracket_head(source, None, opening.index() + 1, token_at);
    token_at(head.insert_key(token_at)?)
}

impl BracketHead {
    /// Position of the symbol which the head's `in` item names, if it names one.
    pub(crate) fn insert_key<'a>(
        &self,
        token_at: impl Fn(usize) -> Option<TokenRef<'a>>,
    ) -> Option<usize> {
        let mut index = self.insert_keyword? + 1;
        while token_at(index)?.tag() == TokenTag::NEWLINE {
            index += 1;
        }
        (token_at(index)?.tag() == TokenTag::SYMBOL).then_some(index)
    }
}

fn delimiter_at_opener<'a>(
    source: &SourceTokens,
    opening: TokenRef<'_>,
    token_at: impl Fn(usize) -> Option<TokenRef<'a>>,
) -> UnclosedDelimiter {
    let span = opening.source_span();
    match opening.tag() {
        TokenTag::OPEN_PARENTHESIS => UnclosedDelimiter::Parenthesis(span),
        TokenTag::OPEN_CURLY => UnclosedDelimiter::Brace(span),
        _ => {
            let head = scan_bracket_head(source, None, opening.index().index() + 1, token_at);
            if head.uses_template_construction() {
                UnclosedDelimiter::StructuralBracket(span)
            } else {
                UnclosedDelimiter::Bracket(span)
            }
        }
    }
}

/// Capture one initializer without consuming its declaration boundary. Only module
/// headers need dependency hints; body-local ranges can carry donor-local strings.
pub(crate) fn collect_declaration_initializer_range(
    cursor: &mut TokenCursor<'_>,
    string_table: &mut StringTable,
) -> Result<TokenRange, TokenScanFailure> {
    let source = cursor.source_tokens();
    let start = cursor.position();
    let mut delimiters = RetainedDelimiters::default();
    let mut inline_elses_owed = 0usize;
    let mut inline_catch_operand = false;

    let end = loop {
        let current = cursor.current();
        if current.is_none_or(|token| token.tag() == TokenTag::EOF)
            && let Some(diagnostic) = delimiters.unclosed_diagnostic(
                source,
                start,
                cursor.position(),
                source
                    .token(cursor.position())
                    .ok()
                    .map(TokenRef::source_span),
                string_table,
            )
        {
            return Err(TokenScanFailure::Diagnostic(diagnostic));
        }
        let Some(token) = current else {
            break cursor.position();
        };
        let tag = token.tag();
        let mut rest = *cursor;
        rest.advance();
        if delimiters.is_top_level() {
            let boundary = match tag {
                TokenTag::COMMA | TokenTag::END | TokenTag::EOF | TokenTag::CLOSE_CURLY => true,
                TokenTag::NEWLINE => {
                    let next = delimiters.newline_follower(rest);
                    !(logical_line_continues(delimiters.previous, next)
                        || inline_elses_owed > 0 && next == Some(TokenTag::ELSE)
                        || delimiters.control == Some(SourceScopeConstruct::CatchHandler)
                        || inline_catch_operand)
                }
                _ => false,
            };
            if boundary {
                // A malformed inline conditional still owns its missing-result diagnostic at
                // the authored boundary, rather than at the artificial end of a retained view.
                break if inline_elses_owed > 0 || delimiters.previous == Some(TokenTag::ELSE) {
                    TokenIndex::from_raw(token.index().raw() + 1)
                } else {
                    token.index()
                };
            }
            match tag {
                TokenTag::THEN => match delimiters.control {
                    Some(SourceScopeConstruct::IfBlock) => inline_elses_owed += 1,
                    Some(SourceScopeConstruct::CatchHandler) => inline_catch_operand = true,
                    _ => {}
                },
                TokenTag::ELSE => inline_elses_owed = inline_elses_owed.saturating_sub(1),
                TokenTag::NEWLINE => {}
                _ => inline_catch_operand = false,
            }
        }

        if tag == TokenTag::TEMPLATE_HEAD
            && skip_balanced_bracket(cursor, token).map_err(initializer_range_failure)?
        {
            delimiters.record_bracket_operand();
            continue;
        }
        if tag == TokenTag::TYPE_PARAMETER_BRACKET {
            if delimiters
                .open
                .last()
                .is_some_and(|opener| opener.token.tag() == TokenTag::TYPE_PARAMETER_BRACKET)
            {
                delimiters.close(token, TokenTag::TYPE_PARAMETER_BRACKET);
            } else if delimiters.is_top_level()
                && pipe_opens_member_list_with(
                    |offset| {
                        let mut lookahead = *cursor;
                        for _ in 0..offset {
                            lookahead.advance()?;
                        }
                        lookahead.current().map(PipeMemberFact::of_ref)
                    },
                    0,
                    delimiters.previous.is_none(),
                )
            {
                delimiters.open(token, None);
            }
        }
        *cursor = rest;
        delimiters.step(token, rest);
    };
    TokenRange::try_new_for(source, start, end).map_err(initializer_range_failure)
}

fn initializer_range_failure(error: TokenRangeError) -> TokenScanFailure {
    TokenScanFailure::Infrastructure(InfrastructureFailure::internal(
        CompilerStage::AstConstruction,
        format!("declaration initializer escaped its retained token owner: {error:?}"),
    ))
}

pub(crate) fn has_top_level_comma_before_statement_end(token_stream: &AstCursor) -> bool {
    let mut depth = NestingDepth::default();
    let mut record_pipe_depth = 0usize;
    let mut offset = 0usize;
    let remaining_tokens = token_stream
        .length()
        .saturating_sub(token_stream.position());
    let mut seen_non_newline = false;

    while offset < remaining_tokens {
        let Some(token) = token_stream.token_ref_at_offset(offset) else {
            break;
        };
        let tag = token.tag();
        if tag == TokenTag::TYPE_PARAMETER_BRACKET {
            match classify_pipe_list_at_cursor(
                token_stream,
                offset,
                record_pipe_depth,
                depth.is_top_level(),
                !seen_non_newline,
            ) {
                RecordPipeAction::Open => {
                    record_pipe_depth = record_pipe_depth.saturating_add(1);
                }
                RecordPipeAction::Close => {
                    record_pipe_depth = record_pipe_depth.saturating_sub(1);
                }
                RecordPipeAction::Ignore => {}
            }
        }

        if record_pipe_depth == 0 && depth.is_top_level() && tag == TokenTag::COMMA {
            return true;
        }

        // A comma in the producer does not turn a single receiver into a target list.
        if record_pipe_depth == 0 && depth.is_top_level() && tag.is_assignment_operator() {
            break;
        }

        if record_pipe_depth == 0
            && depth.is_top_level()
            && matches!(
                tag,
                TokenTag::NEWLINE
                    | TokenTag::END
                    | TokenTag::EOF
                    | TokenTag::CATCH
                    | TokenTag::COLON
                    | TokenTag::CLOSE_CURLY
                    | TokenTag::CASE
                    | TokenTag::WHEN
                    | TokenTag::ELSE
                    | TokenTag::THEN
            )
        {
            break;
        }

        if tag != TokenTag::NEWLINE {
            seen_non_newline = true;
        }
        depth.step_tag(tag);
        offset += 1;
    }

    false
}

/// Consume a header-owned balanced template through the canonical source owner.
///
/// The opening token is already consumed by the caller; the returned position is the first token
/// after the close. Tags and spans are read only through checked `TokenRef`s owned by the cursor's
/// canonical source, so this helper never creates a separate token window.
pub(crate) fn consume_balanced_template_region_from_source<E>(
    cursor: &mut TokenCursor<'_>,
    opening: TokenRef<'_>,
    mut on_token: impl FnMut(TokenRef<'_>),
    mut on_eof_error: impl FnMut(TokenRef<'_>) -> E,
    on_infrastructure_error: impl Fn(InfrastructureFailure) -> E,
) -> Result<TokenIndex, E> {
    let source_tokens = cursor.source_tokens();
    let source_id = source_tokens.source();
    if opening.source() != source_id {
        return Err(on_infrastructure_error(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "template opening source token owner does not match its cursor owner",
        )));
    }

    let expected_current = opening
        .index()
        .index()
        .checked_add(1)
        .and_then(TokenIndex::try_from_index)
        .ok_or_else(|| {
            on_infrastructure_error(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "template body index exceeded the source token index space",
            ))
        })?;
    if cursor.position() != expected_current {
        return Err(on_infrastructure_error(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "template cursor was not positioned after its opening token",
        )));
    }
    if opening.tag() != TokenTag::TEMPLATE_HEAD {
        return Err(on_infrastructure_error(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "template range did not begin with a template opening token",
        )));
    }

    let mut balance = TemplateNestingTracker::with_opening_template();
    while balance.has_unclosed_templates() {
        let token = cursor.current().ok_or_else(|| {
            on_infrastructure_error(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "template cursor exceeded its source token owner before its closing delimiter",
            ))
        })?;
        if token.source() != source_id {
            return Err(on_infrastructure_error(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "template cursor token owner changed its source identity",
            )));
        }
        if token.is_eof() {
            return Err(on_eof_error(token));
        }
        balance.step_tag(token.tag());
        on_token(token);
        let _ = cursor.advance();
    }

    Ok(cursor.position())
}
