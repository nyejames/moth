//! Template-aware lexer for raw Moth source text.
//!
//! WHAT: converts source text into token streams while switching modes for templates, strings, and directives.
//! WHY: lexing owns the first precise source-location mapping and all delimiter-balancing rules;
//! callers can run it against worker-local string tables before deterministic module aggregation.

use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    names_declarations, templates, token_lexical,
};
use crate::compiler_frontend::compiler_messages::{
    CommonSyntaxMistakeReason, DiagnosticCompoundAssignmentOperator, DiagnosticOperator,
    InvalidTemplateDirectiveReason, MissingWhitespace, ReservedNameOwner, RetiredTemplateDirective,
    SourceSpanCapacityResource, SymbolicSpacingConstruct, SymbolicSpacingError,
};
use crate::compiler_frontend::keywords::{
    attached_bang_keyword_token_tag, reserved_word_spelling, token_tag_for_source_word,
};
use crate::compiler_frontend::paths::const_paths::parse_file_path;
use crate::compiler_frontend::source::{
    ExtendedSpanBuilder, LocalSpan, SourceId, SourceSpan, SpanCapacityError,
};
use crate::compiler_frontend::style_directives::DirectiveOccurrence;
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::newline_handling::normalize_consumed_carriage_return_newline;
use crate::compiler_frontend::tokenizer::numeric::tokenize_numeric_literal;
use crate::compiler_frontend::tokenizer::text_modes::{
    tokenize_code_template_body, tokenize_discard_template_body, tokenize_raw_string,
    tokenize_string, tokenize_template_body,
};
use crate::compiler_frontend::tokenizer::tokens::{
    SourceTokenBuildError, SourceTokens, TemplateBodyMode, TokenEmitError, TokenStream, TokenTag,
    TokenizeMode, TokenizerEntryMode,
};
use crate::projects::settings;
use crate::token_log;
use moth_lexical::identifier::{is_identifier, is_identifier_continue};
use moth_lexical::is_line_break;
use moth_lexical::numeric::grammar::NumericLiteralSign;
use moth_lexical::numeric::parse::parse_numeric_literal;
use moth_lexical::words::classify_source_word;
use std::iter::Peekable;
use std::str::Chars;
/// Lexical source diagnoses and infrastructure failures leave preparation through separate lanes.
#[derive(Debug)]
pub(crate) enum TokenizeFailure {
    Diagnosed(DiagnosticDraft),
    Infrastructure(InfrastructureFailure),
}

pub(crate) type TokenizeResult<T> = Result<T, TokenizeFailure>;

impl From<DiagnosticDraft> for TokenizeFailure {
    fn from(diagnostic: DiagnosticDraft) -> Self {
        Self::Diagnosed(diagnostic)
    }
}

impl From<InfrastructureFailure> for TokenizeFailure {
    fn from(error: InfrastructureFailure) -> Self {
        Self::Infrastructure(error)
    }
}

/// Map one source-owned span packing failure without allocating another span from the builder.
///
/// The inline source-start anchor is always representable, so ExtendedTableFull retains the
/// rejected range as typed facts while EndUnrepresentable stays on the compiler-invariant lane.
pub(crate) fn map_span_capacity_error(
    source: SourceId,
    error: SpanCapacityError,
) -> TokenizeFailure {
    let source_start = SourceSpan::new(source, LocalSpan::source_start());
    if error.reason().reports_as_source_diagnostic() {
        TokenizeFailure::Diagnosed(token_lexical::source_span_capacity(
            error.start(),
            error.length(),
            SourceSpanCapacityResource::ExtendedSpan,
            Some(source_start),
        ))
    } else {
        crate::compiler_bug!(
            CompilerStage::Tokenization,
            "span at byte offset {} with length {} ends past u32::MAX in a source \
             that was accepted as addressable; this is a compiler bug",
            error.start(),
            error.length(),
        )
    }
}

/// Encode a tokenizer-owned source span while retaining the stream's source identity on failure.
pub(crate) fn current_source_span(stream: &mut TokenStream<'_>) -> TokenizeResult<SourceSpan> {
    let source = stream.file_id;
    stream
        .current_source_span()
        .map_err(|error| map_span_capacity_error(source, error))
}

/// Encode an exact tokenizer-owned source range while retaining its source identity on failure.
pub(crate) fn source_span_for_bytes(
    stream: &mut TokenStream<'_>,
    start: u32,
    end: u32,
) -> TokenizeResult<SourceSpan> {
    let source = stream.file_id;
    stream
        .source_span_for_bytes(start, end)
        .map_err(|error| map_span_capacity_error(source, error))
}

/// Map one direct canonical token-emission failure into the tokenizer's typed lanes.
pub(crate) fn map_token_emit_error(error: TokenEmitError, source: SourceId) -> TokenizeFailure {
    match error {
        TokenEmitError::Span(error) => map_span_capacity_error(source, error),
        TokenEmitError::Build(error) => map_source_token_build_error(error),
        TokenEmitError::Path(
            crate::compiler_frontend::paths::path_syntax::PathSyntaxError::Capacity(_),
        ) => TokenizeFailure::Diagnosed(token_lexical::source_span_capacity(
            0,
            u32::MAX,
            SourceSpanCapacityResource::PathSyntax,
            None,
        )),
        TokenEmitError::Path(
            crate::compiler_frontend::paths::path_syntax::PathSyntaxError::Frozen,
        ) => crate::compiler_bug!(
            CompilerStage::Tokenization,
            "path syntax table was frozen during tokenization",
        ),
        TokenEmitError::Path(
            crate::compiler_frontend::paths::path_syntax::PathSyntaxError::ForeignSource {
                ..
            },
        ) => crate::compiler_bug!(
            CompilerStage::Tokenization,
            "path syntax table received a path row from another source",
        ),
        TokenEmitError::Numeric(
            crate::compiler_frontend::numeric_text::store::NumericLiteralStoreError::Capacity(_),
        ) => TokenizeFailure::Diagnosed(token_lexical::source_span_capacity(
            0,
            u32::MAX,
            SourceSpanCapacityResource::NumericLiteral,
            None,
        )),
        TokenEmitError::Numeric(
            crate::compiler_frontend::numeric_text::store::NumericLiteralStoreError::Frozen
            | crate::compiler_frontend::numeric_text::store::NumericLiteralStoreError::Absent
            | crate::compiler_frontend::numeric_text::store::NumericLiteralStoreError::OutOfRange {
                ..
            }
            | crate::compiler_frontend::numeric_text::store::NumericLiteralStoreError::ForeignSource {
                ..
            },
        ) => crate::compiler_bug!(
            CompilerStage::Tokenization,
            "numeric literal store rejected a lexer-owned record",
        ),
    }
}

pub const END_SCOPE_CHAR: char = ';';

fn emit_static(stream: &mut TokenStream<'_>, tag: TokenTag) -> TokenizeResult<TokenTag> {
    let source = stream.file_id;
    stream
        .emit_static(tag)
        .map_err(|error| map_token_emit_error(error, source))
}

fn emit_double_colon(
    stream: &mut TokenStream<'_>,
    qualifier_attached: bool,
    variant_attached: bool,
) -> TokenizeResult<TokenTag> {
    let source = stream.file_id;
    stream
        .emit_double_colon(qualifier_attached, variant_attached)
        .map_err(|error| map_token_emit_error(error, source))
}

fn next_character_starts_comment_or_whitespace(stream: &mut TokenStream<'_>) -> bool {
    if stream
        .peek()
        .is_some_and(|character| character.is_whitespace())
    {
        return true;
    }

    if stream.peek() != Some(&'-') {
        return false;
    }

    let mut characters = stream.chars.clone();
    characters.next();
    characters.next() == Some('-')
}

fn emit_symbol(
    stream: &mut TokenStream<'_>,
    value: crate::compiler_frontend::symbols::string_interning::StringId,
) -> TokenizeResult<TokenTag> {
    let source = stream.file_id;
    stream
        .emit_symbol(value)
        .map_err(|error| map_token_emit_error(error, source))
}

fn emit_style_directive(
    stream: &mut TokenStream<'_>,
    value: crate::compiler_frontend::symbols::string_interning::StringId,
    attached: bool,
) -> TokenizeResult<TokenTag> {
    let source = stream.file_id;
    stream
        .emit_style_directive(value, attached)
        .map_err(|error| map_token_emit_error(error, source))
}

fn emit_newline(stream: &mut TokenStream<'_>, blank_line: bool) -> TokenizeResult<TokenTag> {
    let source = stream.file_id;
    stream
        .emit_newline(blank_line)
        .map_err(|error| map_token_emit_error(error, source))
}

fn emit_char(stream: &mut TokenStream<'_>, value: char) -> TokenizeResult<TokenTag> {
    let source = stream.file_id;
    stream
        .emit_char(value)
        .map_err(|error| map_token_emit_error(error, source))
}

fn emit_bool(stream: &mut TokenStream<'_>, value: bool) -> TokenizeResult<TokenTag> {
    let source = stream.file_id;
    stream
        .emit_bool(value)
        .map_err(|error| map_token_emit_error(error, source))
}

fn emit_keyword(
    stream: &mut TokenStream<'_>,
    tag: TokenTag,
    bool_value: Option<bool>,
) -> TokenizeResult<TokenTag> {
    match bool_value {
        Some(value) => emit_bool(stream, value),
        None => emit_static(stream, tag),
    }
}

/// Canonical output of one lexer pass.
#[derive(Debug)]
pub(crate) struct LexedSource {
    pub(crate) tokens: std::sync::Arc<SourceTokens>,
    pub(crate) path_syntax:
        std::sync::Arc<crate::compiler_frontend::paths::path_syntax::PathSyntaxTable>,
    pub(crate) logical_path: PathId,
    pub(crate) file_id: SourceId,
}
/// Immediate lexical surroundings for the next token.
///
/// WHAT: carries the tags of the previous emitted token and the previous non-newline token,
/// plus the previous token's exact end byte.
/// WHY: signed literals and spacing diagnostics need a small amount of left context, but the
/// tokenizer must not ask AST parsing whether a token is in expression position. Tags carry
/// every fact those decisions read, so the loop keeps no token payload alive. The end byte lets
/// the reserved-keyword spacing check report at the keyword the author wrote instead of at the
/// following operator.
#[derive(Clone, Copy)]
struct LexerTokenContext {
    previous_token_tag: Option<TokenTag>,
    last_meaningful_token_tag: Option<TokenTag>,
    meaningful_token_before_last_tag: Option<TokenTag>,
    previous_token_end_byte: u32,
}

impl LexerTokenContext {
    fn previous_can_end_expression(self) -> bool {
        self.last_meaningful_token_tag
            .is_some_and(TokenTag::can_end_expression)
    }

    fn has_leading_whitespace(self, whitespace_before_current: bool) -> bool {
        self.previous_token_tag == Some(TokenTag::NEWLINE) || whitespace_before_current
    }
}

fn next_char_is_whitespace_or_end(stream: &mut TokenStream<'_>) -> bool {
    stream
        .peek()
        .is_none_or(|character| character.is_whitespace())
}

fn next_char_is_missing_rhs_boundary(stream: &mut TokenStream<'_>) -> bool {
    character_is_missing_rhs_boundary(stream.peek().copied())
}

/// Returns whether the current position begins a line-initial match-arm header.
///
/// WHAT: identifies the one lexical boundary where a leading `-` must not inherit
///       expression-ending context from the preceding line.
/// WHY: the AST match parser owns arm recognition after tokenization, but signed
///      numeric tokenization must decide before that parser can see the `=>`.
fn line_initial_match_arm_header(stream: &mut TokenStream<'_>, context: LexerTokenContext) -> bool {
    if context.previous_token_tag != Some(TokenTag::NEWLINE) {
        return false;
    }

    let mut remaining_line = stream.chars.clone();
    let Some(numeric_text) = consume_match_arm_numeric_candidate(&mut remaining_line) else {
        return false;
    };

    if parse_numeric_literal(&numeric_text).is_err() {
        return false;
    }

    let had_whitespace_after_literal = consume_line_horizontal_whitespace(&mut remaining_line);
    if consume_fat_arrow(&mut remaining_line) {
        return true;
    }

    if !had_whitespace_after_literal || !consume_match_guard_keyword(&mut remaining_line) {
        return false;
    }

    consume_line_horizontal_whitespace(&mut remaining_line);
    consume_match_guard_newlines(&mut remaining_line);
    line_contains_match_arm_arrow(&mut remaining_line)
}

/// Consume the narrow numeric candidate that can follow a signed match-pattern `-`.
///
/// WHAT: collects only characters that can belong to a numeric literal, then lets the shared
///       numeric grammar validate the complete candidate.
/// WHY: the arm-boundary lookahead must not duplicate numeric separator or exponent rules.
fn consume_match_arm_numeric_candidate(chars: &mut Peekable<Chars<'_>>) -> Option<String> {
    let mut numeric_text = String::new();

    while let Some(&character) = chars.peek() {
        if !matches!(character, '0'..='9' | '_' | '.' | 'e' | 'E' | '+' | '-') {
            break;
        }

        numeric_text.push(chars.next()?);
    }

    numeric_text
        .chars()
        .next()
        .is_some_and(|character| character.is_ascii_digit())
        .then_some(numeric_text)
}

fn consume_line_horizontal_whitespace(chars: &mut Peekable<Chars<'_>>) -> bool {
    let mut consumed = false;

    while let Some(&character) = chars.peek() {
        if is_line_break(character) || !character.is_whitespace() {
            break;
        }

        chars.next();
        consumed = true;
    }

    consumed
}

fn consume_fat_arrow(chars: &mut Peekable<Chars<'_>>) -> bool {
    if chars.peek() != Some(&'=') {
        return false;
    }

    chars.next();
    if chars.peek() != Some(&'>') {
        return false;
    }

    chars.next();
    true
}

fn consume_match_guard_keyword(chars: &mut Peekable<Chars<'_>>) -> bool {
    let mut candidate = chars.clone();
    for expected in "if".chars() {
        if candidate.next() != Some(expected) {
            return false;
        }
    }

    if candidate
        .peek()
        .is_some_and(|character| is_identifier_continue(*character))
    {
        return false;
    }

    *chars = candidate;
    true
}

fn consume_match_guard_newlines(chars: &mut Peekable<Chars<'_>>) {
    loop {
        consume_line_horizontal_whitespace(chars);

        if consume_match_guard_comment(chars) {
            if !consume_line_break(chars) {
                break;
            }
            continue;
        }

        if !consume_line_break(chars) {
            break;
        }
    }
}

fn consume_match_guard_comment(chars: &mut Peekable<Chars<'_>>) -> bool {
    let mut comment_start = chars.clone();
    if comment_start.next() != Some('-') || comment_start.next() != Some('-') {
        return false;
    }

    chars.next();
    chars.next();
    while chars
        .peek()
        .is_some_and(|character| !is_line_break(*character))
    {
        chars.next();
    }
    true
}

fn consume_line_break(chars: &mut Peekable<Chars<'_>>) -> bool {
    match chars.peek().copied() {
        Some('\n') => {
            chars.next();
            true
        }
        Some('\r') => {
            chars.next();
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            true
        }
        _ => false,
    }
}

#[derive(Default)]
struct MatchGuardNesting {
    parentheses: usize,
    curly: usize,
    square: usize,
}

impl MatchGuardNesting {
    fn is_top_level(&self) -> bool {
        self.parentheses == 0 && self.curly == 0 && self.square == 0
    }

    fn step(&mut self, character: char) {
        match character {
            '(' => self.parentheses += 1,
            ')' => self.parentheses = self.parentheses.saturating_sub(1),
            '{' => self.curly += 1,
            '}' => self.curly = self.curly.saturating_sub(1),
            '[' => self.square += 1,
            ']' => self.square = self.square.saturating_sub(1),
            _ => {}
        }
    }
}

fn line_contains_match_arm_arrow(chars: &mut Peekable<Chars<'_>>) -> bool {
    let mut guard_has_content = false;
    let mut nesting = MatchGuardNesting::default();

    while let Some(&character) = chars.peek() {
        if is_line_break(character) {
            return false;
        }

        if character == ';' {
            return false;
        }

        if character == '-' {
            let mut comment_start = chars.clone();
            comment_start.next();
            if comment_start.peek() == Some(&'-') {
                return false;
            }
        }

        if matches!(character, '"' | '`') {
            guard_has_content = true;
            if !consume_match_guard_string(chars, character) {
                return false;
            }
            continue;
        }

        if character == '=' {
            let mut possible_arrow = chars.clone();
            if nesting.is_top_level() && consume_fat_arrow(&mut possible_arrow) {
                return guard_has_content;
            }

            guard_has_content = true;
            chars.next();
            continue;
        }

        if !character.is_whitespace() {
            guard_has_content = true;
        }
        nesting.step(character);
        chars.next();
    }

    false
}

fn consume_match_guard_string(chars: &mut Peekable<Chars<'_>>, delimiter: char) -> bool {
    chars.next();
    let mut escaped = false;

    for character in chars.by_ref() {
        if is_line_break(character) {
            return false;
        }

        if delimiter == '"' && escaped {
            escaped = false;
            continue;
        }

        if delimiter == '"' && character == '\\' {
            escaped = true;
            continue;
        }

        if character == delimiter {
            return true;
        }
    }

    false
}

fn character_is_missing_rhs_boundary(character: Option<char>) -> bool {
    character.is_none_or(|character| {
        is_line_break(character) || matches!(character, ',' | ')' | ']' | '}' | ';')
    })
}

fn symbolic_spacing_error(
    stream: &mut TokenStream<'_>,
    construct: SymbolicSpacingConstruct,
    missing: MissingWhitespace,
) -> TokenizeResult<DiagnosticDraft> {
    let span = Some(current_source_span(stream)?);
    Ok(token_lexical::common_syntax_mistake(
        CommonSyntaxMistakeReason::InvalidSymbolicSpacing {
            error: SymbolicSpacingError { construct, missing },
        },
        span,
    ))
}

/// Compute the missing whitespace side from independent leading and trailing checks.
fn missing_whitespace_side(missing_left: bool, missing_right: bool) -> Option<MissingWhitespace> {
    match (missing_left, missing_right) {
        (true, true) => Some(MissingWhitespace::Both),
        (true, false) => Some(MissingWhitespace::Before),
        (false, true) => Some(MissingWhitespace::After),
        (false, false) => None,
    }
}

fn unary_negation_spacing_error(stream: &mut TokenStream<'_>) -> TokenizeResult<DiagnosticDraft> {
    let span = Some(current_source_span(stream)?);
    Ok(token_lexical::common_syntax_mistake(
        CommonSyntaxMistakeReason::InvalidUnaryNegationSpacing,
        span,
    ))
}

/// Token tags that put a following word in value position.
///
/// WHAT: binary operators, `then`, `else`, `return`, a comma and `(`.
/// WHY: `ay - by - ay` and `else by - ay` read the reserved word as a name followed by binary
/// minus. A header keyword such as the step `by` in `loop 0 to 10 by - 1` follows an
/// expression-ending bound instead, so it keeps the unary-negation diagnostic.
fn keyword_name_position_predecessor(tag: TokenTag) -> bool {
    matches!(
        tag,
        TokenTag::ADD
            | TokenTag::SUBTRACT
            | TokenTag::MULTIPLY
            | TokenTag::DIVIDE
            | TokenTag::INT_DIVIDE
            | TokenTag::MODULUS
            | TokenTag::EXPONENT
            | TokenTag::LESS_THAN
            | TokenTag::LESS_THAN_OR_EQUAL
            | TokenTag::GREATER_THAN
            | TokenTag::GREATER_THAN_OR_EQUAL
            | TokenTag::AND
            | TokenTag::OR
            | TokenTag::IS
            | TokenTag::THEN
            | TokenTag::ELSE
            | TokenTag::RETURN
            | TokenTag::RETURN_BANG
            | TokenTag::COMMA
            | TokenTag::OPEN_PARENTHESIS
    )
}

/// Words that read as operators rather than candidate binding names.
///
/// WHAT: excludes `not`, `is`, `and`, `or`, `copy` and `cast` from the reserved-name report.
/// WHY: these words legitimately introduce or continue an operand, so `then not - 1` and
/// `base + copy - delta` are unary spacing mistakes rather than attempts to name a binding.
fn word_operator_token(tag: TokenTag) -> bool {
    matches!(
        tag,
        TokenTag::NOT
            | TokenTag::IS
            | TokenTag::AND
            | TokenTag::OR
            | TokenTag::COPY
            | TokenTag::CAST
    )
}

/// Reserved words that introduce an operand rather than name one.
///
/// WHAT: extends [`word_operator_token`] with the conditional keyword.
/// WHY: `x = if - 1 then ...` starts a conditional operand after the assignment operator, so a
/// spaced minus there stays a unary-spacing mistake instead of a name collision. `this` needs no
/// arm because it can end an expression, so the binary path already runs before this check.
fn keyword_introduces_operand(tag: TokenTag) -> bool {
    word_operator_token(tag) || tag == TokenTag::IF
}

/// Recognises a reserved word in name position after an assignment operator before a spaced
/// minus.
///
/// WHAT: matches `x = by - 1`, where the minus has whitespace on both sides and the reserved word
///       directly before it follows an assignment operator.
/// WHY: the minus is a binary operator because the author wrote the reserved word as a name. The
///      tokenizer emits that operator and leaves the reserved-name report to the AST, so an
///      earlier invalid declaration such as `by = a` still produces the first diagnostic. A
///      second lexical pre-scan or a token replay would not be needed.
fn reserved_keyword_name_after_assignment_before_spaced_minus(
    context: LexerTokenContext,
    whitespace_before_current: bool,
) -> bool {
    whitespace_before_current
        && context.previous_token_tag == context.last_meaningful_token_tag
        && context.last_meaningful_token_tag.is_some_and(|tag| {
            !keyword_introduces_operand(tag) && reserved_word_spelling(tag).is_some()
        })
        && context
            .meaningful_token_before_last_tag
            .is_some_and(TokenTag::is_assignment_operator)
}

/// Reports a reserved word read as a name before a spaced binary minus.
///
/// WHAT: when `-` has whitespace on both sides and directly follows a reserved keyword that sits
///       in value position, returns the reserved-name diagnostic at the keyword.
/// WHY: `else by - ay` would otherwise abort tokenization as malformed unary negation before the
///      AST can explain that `by` is reserved. The predecessor check keeps the unary diagnostic
///      for loop steps and other positions where the keyword introduces the operand itself.
///      Assignment position is handled by
///      [`reserved_keyword_name_after_assignment_before_spaced_minus`] instead, because aborting
///      there would hide an earlier invalid declaration.
fn reserved_keyword_name_before_spaced_minus(
    stream: &mut TokenStream<'_>,
    context: LexerTokenContext,
    whitespace_before_current: bool,
    string_table: &mut StringTable,
) -> TokenizeResult<Option<DiagnosticDraft>> {
    // The pattern is `name -` only with whitespace before the minus and the keyword immediately
    // before it, which also means the recorded token end byte is the keyword's end.
    if !whitespace_before_current || context.previous_token_tag != context.last_meaningful_token_tag
    {
        return Ok(None);
    }

    let Some(keyword_tag) = context.last_meaningful_token_tag else {
        return Ok(None);
    };
    if word_operator_token(keyword_tag)
        || !context
            .meaningful_token_before_last_tag
            .is_some_and(keyword_name_position_predecessor)
    {
        return Ok(None);
    }

    let Some(spelling) = reserved_word_spelling(keyword_tag) else {
        return Ok(None);
    };
    let Some(keyword_start) = context
        .previous_token_end_byte
        .checked_sub(spelling.len() as u32)
    else {
        return Ok(None);
    };

    let span = source_span_for_bytes(stream, keyword_start, context.previous_token_end_byte)?;
    let keyword = string_table.intern(spelling);
    Ok(Some(names_declarations::reserved_name_collision(
        keyword,
        ReservedNameOwner::Keyword,
        Some(span),
    )))
}

/// Enforce outer spacing when the current complete symbolic token follows an expression.
///
/// WHAT: requires whitespace before and after binary operators and compound assignments.
/// WHY: tokenizer-front-loaded spacing catches ambiguous forms such as `a+b` and `a*-1` before
/// later parsing can reinterpret the same characters in a less readable way.
fn require_symbolic_spacing(
    stream: &mut TokenStream<'_>,
    context: LexerTokenContext,
    whitespace_before_current: bool,
    construct: SymbolicSpacingConstruct,
) -> TokenizeResult<()> {
    if !context.previous_can_end_expression() {
        return Ok(());
    }

    let missing_left = !context.has_leading_whitespace(whitespace_before_current);
    let missing_right = !next_char_is_whitespace_or_end(stream);

    if let Some(missing) = missing_whitespace_side(missing_left, missing_right) {
        return Err(symbolic_spacing_error(stream, construct, missing)?.into());
    }

    Ok(())
}

fn less_than_is_template_tag_start(
    stream: &mut TokenStream<'_>,
    context: LexerTokenContext,
    whitespace_before_current: bool,
) -> bool {
    stream.mode != TokenizeMode::Normal
        && !whitespace_before_current
        && (matches!(stream.peek(), Some('/'))
            || (context.previous_token_tag == Some(TokenTag::TEMPLATE_CLOSE)
                && stream
                    .peek()
                    .is_some_and(|character| character.is_alphabetic())))
}

fn greater_than_is_template_tag_end(
    stream: &TokenStream<'_>,
    context: LexerTokenContext,
    whitespace_before_current: bool,
) -> bool {
    stream.mode != TokenizeMode::Normal
        && !whitespace_before_current
        && context.previous_token_tag == Some(TokenTag::SYMBOL)
        && matches!(
            context.meaningful_token_before_last_tag,
            Some(TokenTag::LESS_THAN | TokenTag::DIVIDE)
        )
}

/// Tokenize one source file directly into its canonical source-token owner.
#[allow(
    clippy::too_many_arguments,
    reason = "tokenization keeps the source text, path identity, entry mode, directives, mutable string/path/span state, and file identity as separate borrows"
)]
pub(crate) fn tokenize(
    source_code: &str,
    src_path: PathId,
    entry_mode: TokenizerEntryMode,
    style_directives: &StyleDirectiveRegistry,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    file_id: SourceId,
    span_builder: &mut ExtendedSpanBuilder,
) -> TokenizeResult<LexedSource> {
    let initial_capacity = source_code.len() / settings::SRC_TO_TOKEN_RATIO;
    let mut stream = TokenStream::with_capacity(
        source_code,
        file_id,
        entry_mode,
        span_builder,
        initial_capacity,
    );
    let mut current_tag = emit_static(&mut stream, TokenTag::MODULE_START)?;
    let mut last_meaningful_token_tag: Option<TokenTag> = None;
    let mut meaningful_token_before_last_tag: Option<TokenTag> = None;

    loop {
        token_log!(current_tag.raw(), " ", current_tag.descriptor().text());
        if current_tag == TokenTag::EOF {
            break;
        }

        let previous_token_tag = Some(current_tag);
        if previous_token_tag != Some(TokenTag::NEWLINE) {
            meaningful_token_before_last_tag = last_meaningful_token_tag;
            last_meaningful_token_tag = previous_token_tag;
        }

        let context = LexerTokenContext {
            previous_token_tag,
            last_meaningful_token_tag,
            meaningful_token_before_last_tag,
            previous_token_end_byte: stream.byte_offset,
        };
        current_tag = match get_token_tag(
            &mut stream,
            style_directives,
            string_table,
            path_fork,
            context,
        ) {
            Ok(next_tag) => next_tag,
            Err(TokenizeFailure::Diagnosed(diagnostic)) => {
                if let Err(error) = crate::compiler_frontend::compiler_messages::diagnostics::draft::validate_preparation_draft_spans(&diagnostic, file_id) {
                    return Err(TokenizeFailure::Infrastructure(error));
                }
                return Err(TokenizeFailure::Diagnosed(diagnostic));
            }
            Err(failure @ TokenizeFailure::Infrastructure(_)) => return Err(failure),
        };
    }

    let path_syntax = std::sync::Arc::new(std::mem::replace(
        &mut stream.path_syntax,
        crate::compiler_frontend::paths::path_syntax::PathSyntaxTable::new(),
    ));
    let numeric_literals = std::mem::take(&mut stream.numeric_literals);
    let builder = stream.take_source_tokens_builder();
    let source_tokens = builder.finish(numeric_literals);
    let tokens = std::sync::Arc::new(source_tokens);
    #[cfg(feature = "data_layout_memory_probe")]
    crate::compiler_frontend::instrumentation::record_source_tokens_path_table(
        &tokens,
        &path_syntax,
    );
    Ok(LexedSource {
        tokens,
        path_syntax,
        logical_path: src_path,
        file_id,
    })
}

fn map_source_token_build_error(error: SourceTokenBuildError) -> TokenizeFailure {
    match error {
        SourceTokenBuildError::Capacity => {
            TokenizeFailure::Diagnosed(token_lexical::source_span_capacity(
                0,
                u32::MAX,
                SourceSpanCapacityResource::Token,
                None,
            ))
        }
        SourceTokenBuildError::Invariant(error) => TokenizeFailure::Infrastructure(error),
    }
}

fn get_token_tag(
    stream: &mut TokenStream<'_>,
    style_directives: &StyleDirectiveRegistry,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    context: LexerTokenContext,
) -> TokenizeResult<TokenTag> {
    // WHY: Comments do not produce tokens. A labeled loop allows the comment handler
    // to restart tokenization with `continue` instead of a recursive call, preventing
    // stack overflow in files with deep comment blocks.
    'next_token: loop {
        let mut whitespace_before_current = false;

        // Anchor the token's byte start at the character that begins it, before any dispatch can
        // return. Every path below — template bodies, raw strings, newline runs, comments that
        // restart this loop — inherits an exact byte start from here.
        let mut current_char = match stream.next() {
            Some(ch) => {
                stream.begin_token_bytes_at_consumed_char();
                ch
            }
            None => {
                stream.begin_token_bytes_at_cursor();
                return emit_static(stream, TokenTag::EOF);
            }
        };

        let mut token_value = String::new();

        // -----------------
        //  Template bodies
        // -----------------

        // Template bodies are tokenized as "mostly raw text" so the body parser can
        // treat everything between delimiters as string content unless a nested
        // template begins or the current template closes.
        if stream.mode == TokenizeMode::TemplateBody {
            match stream.current_template_body_mode() {
                TemplateBodyMode::Balanced => {
                    return tokenize_code_template_body(current_char, stream, string_table);
                }
                TemplateBodyMode::DiscardBalanced => {
                    return tokenize_discard_template_body(current_char, stream);
                }
                TemplateBodyMode::Normal => {
                    if current_char != ']' && current_char != '[' {
                        return tokenize_template_body(current_char, stream, string_table);
                    }
                }
            }
        }

        // ------------------------
        //  Raw strings (backticks)
        // ------------------------

        // Preserve raw tokens without enabling them as source expressions. Template-body
        // backticks are consumed as ordinary body text before this code-mode branch.
        if current_char == '`' {
            return tokenize_raw_string(stream, string_table);
        }

        // ------------
        //  Whitespace
        // ------------

        while current_char.is_whitespace() {
            whitespace_before_current = true;

            if current_char == '\n' {
                // Skip trailing whitespace after a newline to reduce redundant tokens.
                // The parser treats consecutive newlines as a single boundary, while the
                // run's shape keeps the blank-physical-line fact for source-directive
                // attachment.
                let blank_line = consume_whitespace_after_line_break(stream);
                return emit_newline(stream, blank_line);
            } else if current_char == '\r' {
                let _ = normalize_consumed_carriage_return_newline(stream);
                let blank_line = consume_whitespace_after_line_break(stream);
                return emit_newline(stream, blank_line);
            } else {
                current_char = match stream.next() {
                    Some(ch) => {
                        // Discarded whitespace: re-anchor so the token starts where it starts.
                        stream.begin_token_bytes_at_consumed_char();
                        ch
                    }
                    None => {
                        stream.begin_token_bytes_at_cursor();
                        return emit_static(stream, TokenTag::EOF);
                    }
                };
            }
        }

        // Byte offsets are anchored at the token's own first character; no character positions
        // need to be rewound after trivia.
        // ---------------------
        //  Template delimiters
        // ---------------------

        if current_char == '[' {
            // Nested templates begin with '[' and switch to TemplateHead mode.
            stream.push_template_head();
            return emit_static(stream, TokenTag::TEMPLATE_HEAD);
        }

        if current_char == ']' {
            if let Some(source_kind) = stream.initial_template_close_rejection() {
                return Err(templates::unescaped_implicit_template_close(
                    source_kind,
                    Some(current_source_span(stream)?),
                )
                .into());
            }

            // Closing a template restores the parent template's mode.
            stream.pop_template_mode();
            return emit_static(stream, TokenTag::TEMPLATE_CLOSE);
        }

        // Colon handling: StartTemplateBody (:) vs DoubleColon (::) vs Colon (:)
        if current_char == ':' {
            if let Some(&next_char) = stream.peek()
                && next_char == ':'
            {
                let qualifier_attached = !context.has_leading_whitespace(whitespace_before_current);
                stream.next();
                let variant_attached = !next_character_starts_comment_or_whitespace(stream);
                return emit_double_colon(stream, qualifier_attached, variant_attached);
            }

            if stream.try_start_template_body(context.last_meaningful_token_tag) {
                return emit_static(stream, TokenTag::START_TEMPLATE_BODY);
            }

            return emit_static(stream, TokenTag::COLON);
        }

        // -------------------
        //  Style directives
        // -------------------

        if current_char == '$' && stream.peek() != Some(&'(') {
            let attached = !context.has_leading_whitespace(whitespace_before_current);
            return tokenize_style_directive(stream, style_directives, string_table, attached);
        }

        if current_char == END_SCOPE_CHAR {
            return emit_static(stream, TokenTag::END);
        }

        // ----------------
        //  String literals
        // ----------------

        if current_char == '"' {
            return tokenize_string(stream, string_table);
        }

        if current_char == '\'' {
            if let Some(c) = stream.next()
                && let Some(&char_after_next) = stream.peek()
                && char_after_next == '\''
            {
                stream.next(); // Consume closing quote
                return emit_char(stream, c);
            };

            return Err(
                token_lexical::invalid_char_literal(Some(current_source_span(stream)?)).into(),
            );
        }

        // -----------------
        //  Basic operators
        // -----------------

        if current_char == '(' {
            stream.track_template_head_group(current_char);
            let attached = !context.has_leading_whitespace(whitespace_before_current);
            let source = stream.file_id;
            return stream
                .emit_open_parenthesis(attached)
                .map_err(|error| map_token_emit_error(error, source));
        }

        if current_char == ')' {
            stream.track_template_head_group(current_char);
            return emit_static(stream, TokenTag::CLOSE_PARENTHESIS);
        }

        if current_char == '=' {
            if let Some(&next_char) = stream.peek()
                && next_char == '>'
            {
                stream.next();
                return emit_static(stream, TokenTag::FAT_ARROW);
            }

            // `==` is a common equality mistake. Keep it on the existing parser diagnostic path
            // instead of reporting the first `=` as a spacing error.
            if stream.peek() != Some(&'=') {
                let previous_is_mutable_marker =
                    context.previous_token_tag == Some(TokenTag::MUTABLE);
                // A line break before `=` is leading whitespace, so the entry still needs its
                // right-hand spacing (for example a map key whose `=` starts the next line).
                let previous_can_start_assignment = context
                    .previous_token_tag
                    .is_some_and(|tag| tag.can_end_expression() || tag == TokenTag::NEWLINE);

                if !previous_is_mutable_marker
                    && previous_can_start_assignment
                    && context.previous_token_tag != Some(TokenTag::BANG)
                {
                    // Like symbolic operators, a missing right-hand side keeps its own
                    // diagnostic, but the left side is always checked.
                    let missing_left = !context.has_leading_whitespace(whitespace_before_current);
                    let missing_right = !next_char_is_missing_rhs_boundary(stream)
                        && !next_char_is_whitespace_or_end(stream);

                    if let Some(missing) = missing_whitespace_side(missing_left, missing_right) {
                        let diagnostic = symbolic_spacing_error(
                            stream,
                            SymbolicSpacingConstruct::Assignment,
                            missing,
                        )?;
                        return Err(diagnostic.into());
                    }
                }
            }

            return emit_static(stream, TokenTag::ASSIGN);
        }

        if current_char == ',' {
            return emit_static(stream, TokenTag::COMMA);
        }

        if current_char == '.' {
            if let Some(&peeked_char) = stream.peek()
                && peeked_char == '.'
            {
                stream.next();
                return emit_static(stream, TokenTag::VARIADIC);
            }

            return emit_static(stream, TokenTag::DOT);
        }

        if current_char == '{' {
            stream.note_template_head_brace();
            stream.track_template_head_group(current_char);
            return emit_static(stream, TokenTag::OPEN_CURLY);
        }

        if current_char == '}' {
            stream.track_template_head_group(current_char);
            return emit_static(stream, TokenTag::CLOSE_CURLY);
        }

        if current_char == '|' {
            return emit_static(stream, TokenTag::TYPE_PARAMETER_BRACKET);
        }

        if current_char == '!' {
            return emit_static(stream, TokenTag::BANG);
        }

        if current_char == '?' {
            return emit_static(stream, TokenTag::QUESTION_MARK);
        }

        // ------------------------------
        //  Subtraction & Line comments
        // ------------------------------

        if current_char == '-'
            && let Some(&next_char) = stream.peek()
        {
            // Line comments (--)
            if next_char == '-' {
                stream.next();

                while let Some(ch) = stream.peek() {
                    if is_line_break(*ch) {
                        break;
                    }

                    stream.next();
                }

                // WHY: Comments do not produce tokens. Loop back to lex the next item.
                continue 'next_token;
            }

            if next_char == '=' {
                stream.next();
                require_symbolic_spacing(
                    stream,
                    context,
                    whitespace_before_current,
                    SymbolicSpacingConstruct::CompoundAssignment {
                        operator: DiagnosticCompoundAssignmentOperator::Subtract,
                    },
                )?;
                return emit_static(stream, TokenTag::SUBTRACT_ASSIGN);
            }

            if next_char == '>' {
                stream.next();
                return emit_static(stream, TokenTag::ARROW);
            }

            if next_char.is_ascii_digit() {
                if context.previous_can_end_expression()
                    && !line_initial_match_arm_header(stream, context)
                {
                    require_symbolic_spacing(
                        stream,
                        context,
                        whitespace_before_current,
                        SymbolicSpacingConstruct::BinaryOperator {
                            operator: DiagnosticOperator::Subtract,
                        },
                    )?;
                }

                let first_digit = stream.advance_after_peek(
                    "Tokenizer peeked a signed numeric literal digit but could not advance.",
                );
                return tokenize_numeric_literal(
                    first_digit,
                    stream,
                    string_table,
                    NumericLiteralSign::Negative,
                );
            }

            if context.previous_can_end_expression() {
                require_symbolic_spacing(
                    stream,
                    context,
                    whitespace_before_current,
                    SymbolicSpacingConstruct::BinaryOperator {
                        operator: DiagnosticOperator::Subtract,
                    },
                )?;
                return emit_static(stream, TokenTag::SUBTRACT);
            }

            if !next_char_is_whitespace_or_end(stream) {
                return emit_static(stream, TokenTag::NEGATIVE);
            }

            // A reserved word after an assignment operator is the author's attempted name, so
            // this minus is binary and tokenization continues. The AST reports the reserved-name
            // collision, which keeps an earlier `by = a` declaration diagnostic ahead of it.
            if reserved_keyword_name_after_assignment_before_spaced_minus(
                context,
                whitespace_before_current,
            ) {
                return emit_static(stream, TokenTag::SUBTRACT);
            }

            if let Some(diagnostic) = reserved_keyword_name_before_spaced_minus(
                stream,
                context,
                whitespace_before_current,
                string_table,
            )? {
                return Err(diagnostic.into());
            }

            return Err(unary_negation_spacing_error(stream)?.into());
        }

        // ------------------------
        //  Mathematical operators
        // ------------------------

        if current_char == '+' {
            if let Some(&next_char) = stream.peek()
                && next_char == '='
            {
                stream.next();
                require_symbolic_spacing(
                    stream,
                    context,
                    whitespace_before_current,
                    SymbolicSpacingConstruct::CompoundAssignment {
                        operator: DiagnosticCompoundAssignmentOperator::Add,
                    },
                )?;
                return emit_static(stream, TokenTag::ADD_ASSIGN);
            }

            if context.previous_can_end_expression() {
                require_symbolic_spacing(
                    stream,
                    context,
                    whitespace_before_current,
                    SymbolicSpacingConstruct::BinaryOperator {
                        operator: DiagnosticOperator::Add,
                    },
                )?;
                return emit_static(stream, TokenTag::ADD);
            }

            return Err(token_lexical::common_syntax_mistake(
                CommonSyntaxMistakeReason::UnsupportedUnaryPlus,
                Some(current_source_span(stream)?),
            )
            .into());
        }

        if current_char == '*' {
            if let Some(&next_char) = stream.peek()
                && next_char == '='
            {
                stream.next();
                require_symbolic_spacing(
                    stream,
                    context,
                    whitespace_before_current,
                    SymbolicSpacingConstruct::CompoundAssignment {
                        operator: DiagnosticCompoundAssignmentOperator::Multiply,
                    },
                )?;
                return emit_static(stream, TokenTag::MULTIPLY_ASSIGN);
            }

            require_symbolic_spacing(
                stream,
                context,
                whitespace_before_current,
                SymbolicSpacingConstruct::BinaryOperator {
                    operator: DiagnosticOperator::Multiply,
                },
            )?;
            return emit_static(stream, TokenTag::MULTIPLY);
        }

        if current_char == '/' {
            if let Some(&next_char) = stream.peek() {
                // Integer division (//)
                if next_char == '/' {
                    stream.next();

                    if let Some(&next_next_char) = stream.peek()
                        && next_next_char == '='
                    {
                        stream.next();
                        require_symbolic_spacing(
                            stream,
                            context,
                            whitespace_before_current,
                            SymbolicSpacingConstruct::CompoundAssignment {
                                operator: DiagnosticCompoundAssignmentOperator::IntDivide,
                            },
                        )?;
                        return emit_static(stream, TokenTag::INT_DIVIDE_ASSIGN);
                    }
                    require_symbolic_spacing(
                        stream,
                        context,
                        whitespace_before_current,
                        SymbolicSpacingConstruct::BinaryOperator {
                            operator: DiagnosticOperator::IntDivide,
                        },
                    )?;
                    return emit_static(stream, TokenTag::INT_DIVIDE);
                }

                // Divide assign (/=)
                if next_char == '=' {
                    stream.next();
                    require_symbolic_spacing(
                        stream,
                        context,
                        whitespace_before_current,
                        SymbolicSpacingConstruct::CompoundAssignment {
                            operator: DiagnosticCompoundAssignmentOperator::Divide,
                        },
                    )?;
                    return emit_static(stream, TokenTag::DIVIDE_ASSIGN);
                }
            }

            require_symbolic_spacing(
                stream,
                context,
                whitespace_before_current,
                SymbolicSpacingConstruct::BinaryOperator {
                    operator: DiagnosticOperator::Divide,
                },
            )?;
            return emit_static(stream, TokenTag::DIVIDE);
        }

        if current_char == '%' {
            if let Some(&next_char) = stream.peek()
                && next_char == '='
            {
                stream.next();
                require_symbolic_spacing(
                    stream,
                    context,
                    whitespace_before_current,
                    SymbolicSpacingConstruct::CompoundAssignment {
                        operator: DiagnosticCompoundAssignmentOperator::Modulus,
                    },
                )?;
                return emit_static(stream, TokenTag::MODULUS_ASSIGN);
            }

            require_symbolic_spacing(
                stream,
                context,
                whitespace_before_current,
                SymbolicSpacingConstruct::BinaryOperator {
                    operator: DiagnosticOperator::Modulus,
                },
            )?;
            return emit_static(stream, TokenTag::MODULUS);
        }

        if current_char == '^' {
            if let Some(&next_char) = stream.peek()
                && next_char == '='
            {
                stream.next();
                require_symbolic_spacing(
                    stream,
                    context,
                    whitespace_before_current,
                    SymbolicSpacingConstruct::CompoundAssignment {
                        operator: DiagnosticCompoundAssignmentOperator::Exponent,
                    },
                )?;
                return emit_static(stream, TokenTag::EXPONENT_ASSIGN);
            }

            require_symbolic_spacing(
                stream,
                context,
                whitespace_before_current,
                SymbolicSpacingConstruct::BinaryOperator {
                    operator: DiagnosticOperator::Exponent,
                },
            )?;
            return emit_static(stream, TokenTag::EXPONENT);
        }

        // -------------------
        //  Logic & Channels
        // -------------------

        if current_char == '>' {
            if let Some(&next_char) = stream.peek() {
                if next_char == '=' {
                    stream.next();
                    require_symbolic_spacing(
                        stream,
                        context,
                        whitespace_before_current,
                        SymbolicSpacingConstruct::BinaryOperator {
                            operator: DiagnosticOperator::GreaterThanOrEqual,
                        },
                    )?;
                    return emit_static(stream, TokenTag::GREATER_THAN_OR_EQUAL);
                }

                if next_char == '>' {
                    stream.next();
                    return emit_static(stream, TokenTag::CHANNEL_SEND);
                }
            }

            if !greater_than_is_template_tag_end(stream, context, whitespace_before_current) {
                require_symbolic_spacing(
                    stream,
                    context,
                    whitespace_before_current,
                    SymbolicSpacingConstruct::BinaryOperator {
                        operator: DiagnosticOperator::GreaterThan,
                    },
                )?;
            }
            return emit_static(stream, TokenTag::GREATER_THAN);
        }

        if current_char == '<' {
            if let Some(&next_char) = stream.peek() {
                if next_char == '=' {
                    stream.next();
                    require_symbolic_spacing(
                        stream,
                        context,
                        whitespace_before_current,
                        SymbolicSpacingConstruct::BinaryOperator {
                            operator: DiagnosticOperator::LessThanOrEqual,
                        },
                    )?;
                    return emit_static(stream, TokenTag::LESS_THAN_OR_EQUAL);
                }

                if next_char == '<' {
                    stream.next();
                    return emit_static(stream, TokenTag::CHANNEL_RECEIVE);
                }
            }

            if !less_than_is_template_tag_start(stream, context, whitespace_before_current) {
                require_symbolic_spacing(
                    stream,
                    context,
                    whitespace_before_current,
                    SymbolicSpacingConstruct::BinaryOperator {
                        operator: DiagnosticOperator::LessThan,
                    },
                )?;
            }
            return emit_static(stream, TokenTag::LESS_THAN);
        }

        if current_char == '~' {
            if context.previous_can_end_expression() && stream.peek() == Some(&'=') {
                let mut remaining_chars = stream.chars.clone();
                let marker_assign = remaining_chars.next();
                debug_assert_eq!(marker_assign, Some('='));

                let missing_left = !context.has_leading_whitespace(whitespace_before_current);
                let trailing_char = remaining_chars.next();
                let missing_right = !character_is_missing_rhs_boundary(trailing_char)
                    && trailing_char.is_some_and(|character| !character.is_whitespace());

                if let Some(missing) = missing_whitespace_side(missing_left, missing_right) {
                    stream.advance_after_peek(
                        "Tokenizer peeked the mutable declaration assignment marker but could not advance.",
                    );
                    let diagnostic = symbolic_spacing_error(
                        stream,
                        SymbolicSpacingConstruct::MutableDeclaration,
                        missing,
                    )?;
                    return Err(diagnostic.into());
                }
            }

            return emit_static(stream, TokenTag::MUTABLE);
        }

        if current_char == '#' {
            return emit_static(stream, TokenTag::HASH);
        }

        if current_char == '&' {
            return emit_static(stream, TokenTag::AMPERSAND);
        }

        // -----------------------
        //  Identifiers & Values
        // -----------------------

        // Paths (@/path)
        if current_char == '@' {
            return parse_file_path(stream, string_table, path_fork);
        }

        // Wildcard or Identifier starting with '_'
        if current_char == '_' {
            if let Some(next_char) = stream.peek()
                && is_identifier_continue(*next_char)
            {
                token_value.push(current_char);
                return tokenize_identifier_or_keyword(&mut token_value, stream, string_table);
            }

            return emit_static(stream, TokenTag::WILDCARD);
        }

        // Numeric literals
        if current_char.is_ascii_digit() {
            return tokenize_numeric_literal(
                current_char,
                stream,
                string_table,
                NumericLiteralSign::Positive,
            );
        }

        // Keywords or variables starting with a letter
        if current_char.is_alphabetic() {
            token_value.push(current_char);
            return tokenize_identifier_or_keyword(&mut token_value, stream, string_table);
        }

        return Err(token_lexical::invalid_character(
            current_char,
            Some(current_source_span(stream)?),
        )
        .into());
    } // 'next_token loop
}

fn tokenize_style_directive(
    stream: &mut TokenStream<'_>,
    style_directives: &StyleDirectiveRegistry,
    string_table: &mut StringTable,
    attached: bool,
) -> TokenizeResult<TokenTag> {
    let Some(&first_char) = stream.peek() else {
        return Err(token_lexical::unexpected_end_of_file(
            None,
            Some(current_source_span(stream)?),
        )
        .into());
    };

    if !first_char.is_alphabetic() && first_char != '_' {
        return Err(token_lexical::invalid_character(
            first_char,
            Some(current_source_span(stream)?),
        )
        .into());
    }

    let mut directive_text = String::new();
    let first_directive_char = stream.advance_after_peek(
        "Tokenizer validated a style directive name but failed to consume its first character.",
    );
    directive_text.push(first_directive_char);

    while let Some(&next_char) = stream.peek() {
        if !is_identifier_continue(next_char) {
            break;
        }

        let directive_char = stream.advance_after_peek(
            "Tokenizer peeked a style directive character but could not advance the stream.",
        );
        directive_text.push(directive_char);
    }

    let directive = string_table.intern(&directive_text);
    let retired = match directive_text.as_str() {
        "slot" => Some(RetiredTemplateDirective::Slot),
        "supplied" => Some(RetiredTemplateDirective::Supplied),
        "in" => Some(RetiredTemplateDirective::In),
        "before" => Some(RetiredTemplateDirective::Before),
        "after" => Some(RetiredTemplateDirective::After),
        "fresh" => Some(RetiredTemplateDirective::Fresh),
        _ => None,
    };
    if let Some(directive_kind) = retired {
        return Err(templates::invalid_template_directive(
            Some(directive),
            InvalidTemplateDirectiveReason::RetiredDirective {
                directive: directive_kind,
            },
            Some(current_source_span(stream)?),
        )
        .into());
    }
    let Some(spec) = style_directives.find(&directive_text) else {
        // Only a template head owns template directives; every other position, including a code
        // template body, is a source position.
        let occurrence = if stream.mode == TokenizeMode::TemplateHead {
            DirectiveOccurrence::TemplateHead
        } else {
            DirectiveOccurrence::Source
        };
        // Intern the occurrence-filtered directive list for the error diagnostic payload.
        // This is diagnostic-only string-table mutation.
        let supported =
            string_table.intern(&style_directives.supported_directives_for_diagnostic(occurrence));
        return Err(templates::unknown_directive(
            directive,
            supported,
            occurrence,
            Some(current_source_span(stream)?),
        )
        .into());
    };

    if let Some(body_mode) = spec.body_mode {
        stream.set_pending_template_body_mode(body_mode);
    }
    emit_style_directive(stream, directive, attached)
}

// ----------------------
//  Variables & Keywords
// ----------------------

pub(crate) fn tokenize_identifier_or_keyword(
    token_value: &mut String,
    stream: &mut TokenStream<'_>,
    string_table: &mut StringTable,
) -> TokenizeResult<TokenTag> {
    // WHY: Variable names and keywords can contain alphanumeric characters or underscores.
    // The loop keeps consuming identifier characters until a non-identifier boundary is
    // reached, then falls through to keyword and symbol matching.
    loop {
        if let Some(char) = stream.peek()
            && is_identifier_continue(*char)
        {
            let identifier_char = stream.advance_after_peek(
                "Tokenizer peeked an identifier character but could not advance the stream.",
            );
            token_value.push(identifier_char);
            continue;
        }

        if attached_bang_keyword_token_tag(token_value.as_str()).is_some()
            && stream.peek() == Some(&'!')
        {
            stream.next();
            let tag = attached_bang_keyword_token_tag(token_value.as_str())
                .expect("attached keyword tag was checked above");
            return emit_static(stream, tag);
        }

        if let Some(word) = classify_source_word(token_value.as_str()) {
            return emit_keyword(
                stream,
                token_tag_for_source_word(word),
                word.bool_literal_value(),
            );
        }

        if is_identifier(token_value) {
            let interned_symbol = string_table.intern(token_value);
            return emit_symbol(stream, interned_symbol);
        }

        return Err(token_lexical::invalid_identifier(Some(current_source_span(stream)?)).into());
    }
}

/// Consume the whitespace that follows one line break and report whether it holds another.
///
/// WHAT: returns `true` when the remainder of the whitespace run contains a second line break.
/// WHY: the token stream merges a whitespace run into one NEWLINE token, so a blank physical line
///      is only observable as extra line breaks inside that run. Source-directive attachment
///      must break on a blank line but not on indentation or comment-only lines, and comments
///      produce no token of their own.
fn consume_whitespace_after_line_break(stream: &mut TokenStream<'_>) -> bool {
    let mut saw_line_break = false;

    while let Some(&character) = stream.peek() {
        if !character.is_whitespace() {
            break;
        }
        stream.next();
        if is_line_break(character) {
            saw_line_break = true;
        }
    }

    saw_line_break
}

#[cfg(test)]
#[path = "tests/lexer_tests.rs"]
mod lexer_tests;
