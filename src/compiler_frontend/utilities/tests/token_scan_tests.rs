//! Shared token scans on canonical ranges and bounded views. Synthetic tokens
//! isolate delimiter ownership from later expression parsing and recovery.

use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::compiler_messages::DiagnosticBag;
use crate::compiler_frontend::compiler_messages::SourceScopeConstruct;
use crate::compiler_frontend::compiler_messages::diagnostics::{
    families::templates::{InvalidTemplateStructureCode, InvalidTemplateStructureView},
    families::token_lexical::{UnclosedSourceScopeView, UnexpectedEndOfFileView},
    foreign::SiteRef,
    labels::DurableLabelMessage,
    test_support::compact_bag_for_test,
};
use crate::compiler_frontend::numeric_text::token::NumericLiteralToken;
use crate::compiler_frontend::source::{ExtendedSpanBuilder, LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::tokens::{
    SourceTokens, TestSourceTokensBuilder, TokenCursor, TokenIndex, TokenRange, TokenTag,
};
use crate::compiler_frontend::utilities::token_scan::{
    TokenFactView, TokenScanFailure, UnclosedDelimiter, collect_body_local_bindings,
    collect_cursor_symbol_references, collect_declaration_initializer_range,
    collect_scanned_symbol_references, consume_balanced_template_region_from_source,
    has_top_level_comma_before_statement_end, innermost_unclosed_delimiter,
    scan_control_header_boundary, unclosed_delimiter_eof_diagnostic,
};
use std::sync::Arc;

enum FixturePart {
    Static(TokenTag),
    SpannedStatic(TokenTag, LocalSpan),
    Symbol(crate::compiler_frontend::symbols::string_interning::StringId),
    SpannedSymbol(
        crate::compiler_frontend::symbols::string_interning::StringId,
        LocalSpan,
    ),
    StyleDirective(crate::compiler_frontend::symbols::string_interning::StringId),
    Numeric(NumericLiteralToken),
    StringSlice(crate::compiler_frontend::symbols::string_interning::StringId),
}

fn source_tokens_from_parts(source: SourceId, parts: Vec<FixturePart>) -> Arc<SourceTokens> {
    let mut builder = TestSourceTokensBuilder::new(source);
    for part in parts {
        match part {
            FixturePart::Static(tag) => builder
                .push_static(tag, LocalSpan::source_start())
                .expect("static fixture token should build"),
            FixturePart::SpannedStatic(tag, span) => builder
                .push_static(tag, span)
                .expect("spanned fixture token should build"),
            FixturePart::Symbol(value) => builder
                .push_symbol(TokenTag::SYMBOL, value, LocalSpan::source_start())
                .expect("symbol fixture token should build"),
            FixturePart::SpannedSymbol(value, span) => builder
                .push_symbol(TokenTag::SYMBOL, value, span)
                .expect("spanned symbol fixture token should build"),
            FixturePart::StyleDirective(value) => builder
                .push_symbol(TokenTag::STYLE_DIRECTIVE, value, LocalSpan::source_start())
                .expect("style directive fixture token should build"),
            FixturePart::Numeric(literal) => builder
                .push_numeric(literal, LocalSpan::source_start())
                .expect("numeric fixture token should build"),
            FixturePart::StringSlice(value) => builder
                .push_symbol(
                    TokenTag::STRING_SLICE_LITERAL,
                    value,
                    LocalSpan::source_start(),
                )
                .expect("string fixture token should build"),
        }
    }
    builder
        .finish()
        .expect("canonical fixture tokens should build")
}

fn full_cursor(owner: &SourceTokens) -> TokenCursor<'_> {
    owner
        .cursor(owner.full_range().expect("test owner range should fit"))
        .expect("test cursor range should fit")
}

fn scan_initializer(
    owner: &SourceTokens,
    string_table: &mut StringTable,
) -> Result<TokenRange, TokenScanFailure> {
    let mut cursor = full_cursor(owner);
    collect_declaration_initializer_range(&mut cursor, string_table)
}

fn tags_in_range(owner: &SourceTokens, range: TokenRange) -> Vec<TokenTag> {
    let mut cursor = owner.cursor(range).expect("checked range should fit");
    (0..range.len() as usize)
        .filter_map(|_| cursor.advance())
        .map(|token| token.tag())
        .collect()
}

fn boundary_tag(owner: &SourceTokens, range: TokenRange) -> Option<TokenTag> {
    owner.token(range.end()).ok().map(|token| token.tag())
}

fn symbol_ids_in_range(
    owner: &SourceTokens,
    range: TokenRange,
) -> Vec<crate::compiler_frontend::symbols::string_interning::StringId> {
    let mut cursor = owner.cursor(range).expect("checked range should fit");
    (0..range.len() as usize)
        .filter_map(|_| cursor.advance())
        .filter(|token| token.tag() == TokenTag::SYMBOL)
        .filter_map(|token| token.string_id())
        .collect()
}

fn ast_cursor(owner: &Arc<SourceTokens>) -> AstCursor<'_> {
    AstCursor::from_source_tokens(
        owner,
        owner.full_range().expect("test owner range should fit"),
    )
    .expect("canonical AST cursor should construct")
}

#[test]
fn canonical_range_view_rejects_foreign_source() {
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![FixturePart::Static(TokenTag::EOF)],
    );
    let canonical = &owner;
    let foreign = TokenRange::new(
        SourceId::from_index(1),
        TokenIndex::from_raw(0),
        TokenIndex::from_raw(1),
    )
    .expect("ordered foreign range should construct");

    assert!(matches!(
        TokenFactView::from_source_range(canonical, foreign),
        Err(crate::compiler_frontend::tokenizer::tokens::TokenRangeError::ForeignSource {
            expected,
            actual,
        }) if expected == canonical.source() && actual == foreign.source()
    ));
}

#[test]
fn canonical_range_view_rejects_out_of_owner_range() {
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![FixturePart::Static(TokenTag::EOF)],
    );
    let out_of_owner = TokenRange::new(
        owner.source(),
        TokenIndex::from_raw(0),
        TokenIndex::from_raw(2),
    )
    .expect("ordered range should construct");

    assert!(matches!(
        TokenFactView::from_source_range(&owner, out_of_owner),
        Err(crate::compiler_frontend::tokenizer::tokens::TokenRangeError::OutOfBounds { .. })
    ));
}

fn fixture_span(start: u32, length: u32) -> LocalSpan {
    LocalSpan::exact(start, length, &mut ExtendedSpanBuilder::new())
        .expect("small fixture span should fit")
}

fn unclosed_delimiter_for(
    parts: Vec<FixturePart>,
    _string_table: &StringTable,
) -> Option<UnclosedDelimiter> {
    let owner = source_tokens_from_parts(SourceId::COMPILATION_ROOT, parts);
    let eof = TokenIndex::try_from_index(owner.len() - 1).expect("EOF index should fit");
    innermost_unclosed_delimiter(&owner, TokenIndex::from_raw(0), eof)
}

#[test]
fn eof_scan_names_the_innermost_unclosed_template() {
    let inner = SourceSpan::new(SourceId::COMPILATION_ROOT, fixture_span(5, 1));
    assert_eq!(
        unclosed_delimiter_for(
            vec![
                FixturePart::SpannedStatic(TokenTag::TEMPLATE_HEAD, fixture_span(0, 1)),
                FixturePart::SpannedStatic(TokenTag::TEMPLATE_HEAD, fixture_span(5, 1)),
                FixturePart::Static(TokenTag::EOF),
            ],
            &StringTable::new(),
        ),
        Some(UnclosedDelimiter::Bracket(inner)),
    );
}

#[test]
fn eof_scan_ignores_a_stray_close_before_an_unclosed_template() {
    let opening = SourceSpan::new(SourceId::COMPILATION_ROOT, fixture_span(5, 1));
    assert_eq!(
        unclosed_delimiter_for(
            vec![
                FixturePart::SpannedStatic(TokenTag::TEMPLATE_CLOSE, fixture_span(0, 1)),
                FixturePart::SpannedStatic(TokenTag::TEMPLATE_HEAD, fixture_span(5, 1)),
                FixturePart::Static(TokenTag::EOF),
            ],
            &StringTable::new(),
        ),
        Some(UnclosedDelimiter::Bracket(opening)),
    );
}

#[test]
fn stray_bracket_does_not_split_a_balanced_call_at_eof() {
    assert_eq!(
        unclosed_delimiter_for(
            vec![
                FixturePart::Static(TokenTag::OPEN_PARENTHESIS),
                FixturePart::Static(TokenTag::TEMPLATE_CLOSE),
                FixturePart::Static(TokenTag::CLOSE_PARENTHESIS),
                FixturePart::Static(TokenTag::EOF),
            ],
            &StringTable::new(),
        ),
        None,
    );
}

#[test]
fn eof_scan_reports_no_delimiter_when_the_region_is_balanced() {
    assert_eq!(
        unclosed_delimiter_for(
            vec![
                FixturePart::SpannedStatic(TokenTag::TEMPLATE_HEAD, fixture_span(0, 1)),
                FixturePart::SpannedStatic(TokenTag::TEMPLATE_CLOSE, fixture_span(5, 1)),
                FixturePart::Static(TokenTag::EOF),
            ],
            &StringTable::new(),
        ),
        None,
    );
}

#[test]
fn eof_scan_skips_balanced_nested_pairs() {
    let outer_opening = SourceSpan::new(SourceId::COMPILATION_ROOT, fixture_span(0, 1));
    assert_eq!(
        unclosed_delimiter_for(
            vec![
                FixturePart::SpannedStatic(TokenTag::TEMPLATE_HEAD, fixture_span(0, 1)),
                FixturePart::SpannedStatic(TokenTag::TEMPLATE_HEAD, fixture_span(10, 1)),
                FixturePart::SpannedStatic(TokenTag::TEMPLATE_CLOSE, fixture_span(11, 1)),
                FixturePart::SpannedStatic(TokenTag::TEMPLATE_HEAD, fixture_span(20, 1)),
                FixturePart::SpannedStatic(TokenTag::TEMPLATE_CLOSE, fixture_span(21, 1)),
                FixturePart::Static(TokenTag::EOF),
            ],
            &StringTable::new(),
        ),
        Some(UnclosedDelimiter::Bracket(outer_opening)),
    );
}

#[test]
fn eof_scan_returns_the_innermost_unmatched_parenthesis() {
    let parenthesis = SourceSpan::new(SourceId::COMPILATION_ROOT, fixture_span(5, 1));
    assert_eq!(
        unclosed_delimiter_for(
            vec![
                FixturePart::SpannedStatic(TokenTag::TEMPLATE_HEAD, fixture_span(0, 1)),
                FixturePart::SpannedStatic(TokenTag::OPEN_PARENTHESIS, fixture_span(5, 1)),
                FixturePart::Static(TokenTag::EOF),
            ],
            &StringTable::new(),
        ),
        Some(UnclosedDelimiter::Parenthesis(parenthesis)),
    );
}

#[test]
fn control_header_scan_ends_on_authored_eof_at_any_depth() {
    let mut strings = StringTable::new();
    let operand = strings.intern("ready");
    for opening in [None, Some(TokenTag::OPEN_PARENTHESIS)] {
        let parts = opening
            .into_iter()
            .map(FixturePart::Static)
            .chain([
                FixturePart::Symbol(operand),
                FixturePart::Static(TokenTag::EOF),
            ])
            .collect();
        let owner = source_tokens_from_parts(SourceId::COMPILATION_ROOT, parts);
        assert_eq!(
            scan_control_header_boundary(&ast_cursor(&owner), &[TokenTag::OPEN_CURLY]).unwrap(),
            None,
            "a truncated header must leave the missing brace to the caller"
        );
    }
}

#[test]
fn top_level_comma_detection_ignores_nested_commas() {
    let source = SourceId::COMPILATION_ROOT;
    let mut string_table = StringTable::new();

    let nested_only = source_tokens_from_parts(
        source,
        vec![
            FixturePart::Static(TokenTag::OPEN_PARENTHESIS),
            FixturePart::Numeric(NumericLiteralToken::test_new("1", &mut string_table)),
            FixturePart::Static(TokenTag::COMMA),
            FixturePart::Numeric(NumericLiteralToken::test_new("2", &mut string_table)),
            FixturePart::Static(TokenTag::CLOSE_PARENTHESIS),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::EOF),
        ],
    );
    let nested_cursor = ast_cursor(&nested_only);
    assert!(!has_top_level_comma_before_statement_end(&nested_cursor));

    let top_level = source_tokens_from_parts(
        source,
        vec![
            FixturePart::Symbol(string_table.intern("a")),
            FixturePart::Static(TokenTag::COMMA),
            FixturePart::Symbol(string_table.intern("b")),
            FixturePart::Static(TokenTag::ASSIGN),
            FixturePart::Numeric(NumericLiteralToken::test_new("1", &mut string_table)),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::EOF),
        ],
    );
    let top_level_cursor = ast_cursor(&top_level);
    assert!(has_top_level_comma_before_statement_end(&top_level_cursor));

    let multiline = source_tokens_from_parts(
        source,
        vec![
            FixturePart::Symbol(string_table.intern("a")),
            FixturePart::Static(TokenTag::COMMA),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Symbol(string_table.intern("b")),
            FixturePart::Static(TokenTag::ASSIGN),
            FixturePart::Symbol(string_table.intern("pair")),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::EOF),
        ],
    );
    let multiline_cursor = ast_cursor(&multiline);
    assert!(has_top_level_comma_before_statement_end(&multiline_cursor));
}

#[test]
fn canonical_comma_gate_respects_nested_call_depth() {
    let mut string_table = StringTable::new();
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Symbol(string_table.intern("call")),
            FixturePart::Static(TokenTag::OPEN_PARENTHESIS),
            FixturePart::Symbol(string_table.intern("a")),
            FixturePart::Static(TokenTag::COMMA),
            FixturePart::Symbol(string_table.intern("b")),
            FixturePart::Static(TokenTag::CLOSE_PARENTHESIS),
            FixturePart::Static(TokenTag::COMMA),
            FixturePart::Symbol(string_table.intern("tail")),
            FixturePart::Static(TokenTag::EOF),
        ],
    );
    let cursor = ast_cursor(&owner);
    assert!(
        has_top_level_comma_before_statement_end(&cursor),
        "the gate must ignore the nested comma and see the top-level comma"
    );
}

#[test]
fn declaration_initializer_range_includes_terminal_catch_then_block() {
    let mut string_table = StringTable::new();
    let load_name = string_table.intern("load");
    let next_statement_name = string_table.intern("next_statement");
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Symbol(load_name),
            FixturePart::Static(TokenTag::OPEN_PARENTHESIS),
            FixturePart::Static(TokenTag::CLOSE_PARENTHESIS),
            FixturePart::Static(TokenTag::CATCH),
            FixturePart::Static(TokenTag::OPEN_CURLY),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::THEN),
            FixturePart::Numeric(NumericLiteralToken::test_new("0", &mut string_table)),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::CLOSE_CURLY),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Symbol(next_statement_name),
            FixturePart::Static(TokenTag::EOF),
        ],
    );

    let range = scan_initializer(&owner, &mut string_table)
        .expect("catch initializer should scan successfully");
    assert_eq!(
        tags_in_range(&owner, range),
        vec![
            TokenTag::SYMBOL,
            TokenTag::OPEN_PARENTHESIS,
            TokenTag::CLOSE_PARENTHESIS,
            TokenTag::CATCH,
            TokenTag::OPEN_CURLY,
            TokenTag::NEWLINE,
            TokenTag::THEN,
            TokenTag::NUMERIC_LITERAL,
            TokenTag::NEWLINE,
            TokenTag::CLOSE_CURLY,
        ]
    );
    assert_eq!(boundary_tag(&owner, range), Some(TokenTag::NEWLINE));
}

#[test]
fn declaration_initializer_range_balances_nested_blocks_inside_catch() {
    let mut string_table = StringTable::new();
    let load_name = string_table.intern("load");
    let flag_name = string_table.intern("flag");
    let io_name = string_table.intern("io");
    let next_statement_name = string_table.intern("next_statement");
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Symbol(load_name),
            FixturePart::Static(TokenTag::OPEN_PARENTHESIS),
            FixturePart::Static(TokenTag::CLOSE_PARENTHESIS),
            FixturePart::Static(TokenTag::CATCH),
            FixturePart::Static(TokenTag::OPEN_CURLY),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::IF),
            FixturePart::Symbol(flag_name),
            FixturePart::Static(TokenTag::OPEN_CURLY),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Symbol(io_name),
            FixturePart::Static(TokenTag::OPEN_PARENTHESIS),
            FixturePart::Static(TokenTag::CLOSE_PARENTHESIS),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::CLOSE_CURLY),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::THEN),
            FixturePart::Numeric(NumericLiteralToken::test_new("0", &mut string_table)),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::CLOSE_CURLY),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Symbol(next_statement_name),
            FixturePart::Static(TokenTag::EOF),
        ],
    );

    let range = scan_initializer(&owner, &mut string_table)
        .expect("nested catch initializer should scan successfully");
    let tags = tags_in_range(&owner, range);
    assert!(tags.contains(&TokenTag::THEN));
    assert_eq!(
        tags.iter()
            .filter(|tag| **tag == TokenTag::CLOSE_CURLY)
            .count(),
        2,
        "both nested and outer terminators should be collected"
    );
    assert_eq!(boundary_tag(&owner, range), Some(TokenTag::NEWLINE));
}

#[test]
fn declaration_initializer_range_pairs_nested_loop_block_inside_value_if() {
    let mut string_table = StringTable::new();
    let flag_name = string_table.intern("flag");
    let items_name = string_table.intern("items");
    let item_name = string_table.intern("item");
    let io_name = string_table.intern("io");
    let next_statement_name = string_table.intern("next_statement");
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Static(TokenTag::IF),
            FixturePart::Symbol(flag_name),
            FixturePart::Static(TokenTag::OPEN_CURLY),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::LOOP),
            FixturePart::Symbol(items_name),
            FixturePart::Static(TokenTag::TYPE_PARAMETER_BRACKET),
            FixturePart::Symbol(item_name),
            FixturePart::Static(TokenTag::TYPE_PARAMETER_BRACKET),
            FixturePart::Static(TokenTag::OPEN_CURLY),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Symbol(io_name),
            FixturePart::Static(TokenTag::OPEN_PARENTHESIS),
            FixturePart::Static(TokenTag::CLOSE_PARENTHESIS),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::CLOSE_CURLY),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::THEN),
            FixturePart::Numeric(NumericLiteralToken::test_new("1", &mut string_table)),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::ELSE),
            FixturePart::Static(TokenTag::COLON),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::THEN),
            FixturePart::Numeric(NumericLiteralToken::test_new("0", &mut string_table)),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::CLOSE_CURLY),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Symbol(next_statement_name),
            FixturePart::Static(TokenTag::EOF),
        ],
    );

    let range = scan_initializer(&owner, &mut string_table)
        .expect("value-if initializer with a loop block should scan successfully");
    let tags = tags_in_range(&owner, range);
    assert!(tags.contains(&TokenTag::THEN));
    assert_eq!(
        tags.iter()
            .filter(|tag| **tag == TokenTag::CLOSE_CURLY)
            .count(),
        2,
        "the loop block and the value-if block should both contribute a terminator",
    );
    assert_eq!(boundary_tag(&owner, range), Some(TokenTag::NEWLINE));
}

#[test]
fn balanced_template_region_consumes_nested_templates_from_source() {
    let mut string_table = StringTable::new();
    let text_outer = string_table.intern("outer");
    let text_inner = string_table.intern("inner");
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Static(TokenTag::TEMPLATE_HEAD),
            FixturePart::StringSlice(text_outer),
            FixturePart::Static(TokenTag::TEMPLATE_HEAD),
            FixturePart::StringSlice(text_inner),
            FixturePart::Static(TokenTag::TEMPLATE_CLOSE),
            FixturePart::Static(TokenTag::TEMPLATE_CLOSE),
            FixturePart::Static(TokenTag::EOF),
        ],
    );

    let mut cursor = full_cursor(&owner);
    let opening = cursor.advance().expect("opening token should be present");
    let mut consumed = Vec::new();
    let end = consume_balanced_template_region_from_source(
        &mut cursor,
        opening,
        |token| consumed.push(token.tag()),
        |_eof| String::from("unexpected eof"),
        |error| format!("infrastructure failure: {error:?}"),
    )
    .expect("balanced template scan should succeed");

    assert_eq!(
        consumed,
        vec![
            TokenTag::STRING_SLICE_LITERAL,
            TokenTag::TEMPLATE_HEAD,
            TokenTag::STRING_SLICE_LITERAL,
            TokenTag::TEMPLATE_CLOSE,
            TokenTag::TEMPLATE_CLOSE,
        ]
    );
    assert_eq!(
        end,
        TokenIndex::try_from_index(6).expect("index should fit")
    );
    assert_eq!(
        cursor.current().map(|token| token.tag()),
        Some(TokenTag::EOF)
    );
}

#[test]
fn balanced_template_region_errors_on_eof_before_close_from_source() {
    let mut string_table = StringTable::new();
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Static(TokenTag::TEMPLATE_HEAD),
            FixturePart::StringSlice(string_table.intern("x")),
            FixturePart::Static(TokenTag::EOF),
        ],
    );

    let mut cursor = full_cursor(&owner);
    let opening = cursor.advance().expect("opening token should be present");
    let error = consume_balanced_template_region_from_source(
        &mut cursor,
        opening,
        |_token| {},
        |_eof| String::from("missing template close"),
        |error| format!("infrastructure failure: {error:?}"),
    )
    .expect_err("unterminated template should fail");

    assert_eq!(error, "missing template close");
}

/// A styled body keeps its balanced literal brackets. The scan must consume the whole
/// template rather than closing at the inner literal pair.
#[test]
fn balanced_template_region_consumes_styled_body_literal_brackets() {
    let mut string_table = StringTable::new();
    let style_directive = string_table.intern("md");
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Static(TokenTag::TEMPLATE_HEAD),
            FixturePart::StyleDirective(style_directive),
            FixturePart::Static(TokenTag::START_TEMPLATE_BODY),
            FixturePart::StringSlice(string_table.intern("see ")),
            FixturePart::Static(TokenTag::TEMPLATE_HEAD),
            FixturePart::StringSlice(string_table.intern("linked text")),
            FixturePart::Static(TokenTag::TEMPLATE_CLOSE),
            FixturePart::StringSlice(string_table.intern(" after")),
            FixturePart::Static(TokenTag::TEMPLATE_CLOSE),
            FixturePart::Static(TokenTag::EOF),
        ],
    );

    let mut cursor = full_cursor(&owner);
    let opening = cursor.advance().expect("opening token should be present");
    let end = consume_balanced_template_region_from_source(
        &mut cursor,
        opening,
        |_token| {},
        |_eof| String::from("unexpected eof"),
        |error| format!("infrastructure failure: {error:?}"),
    )
    .expect("balanced styled template should scan successfully");

    assert_eq!(
        end,
        TokenIndex::try_from_index(9).expect("index should fit")
    );
    assert_eq!(
        cursor.current().map(|token| token.tag()),
        Some(TokenTag::EOF)
    );
}

/// An unclosed styled template reports its own opening, even when a literal bracket in
/// its body is still unbalanced.
#[test]
fn balanced_template_region_labels_styled_opening_on_eof() {
    let mut string_table = StringTable::new();
    let style_directive = string_table.intern("md");
    let styled_opening = SourceSpan::new(SourceId::COMPILATION_ROOT, fixture_span(0, 1));
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::SpannedStatic(TokenTag::TEMPLATE_HEAD, fixture_span(0, 1)),
            FixturePart::StyleDirective(style_directive),
            FixturePart::Static(TokenTag::START_TEMPLATE_BODY),
            FixturePart::StringSlice(string_table.intern("see ")),
            FixturePart::SpannedStatic(TokenTag::TEMPLATE_HEAD, fixture_span(10, 1)),
            FixturePart::StringSlice(string_table.intern("linked text")),
            FixturePart::SpannedStatic(TokenTag::TEMPLATE_CLOSE, fixture_span(11, 1)),
            FixturePart::Static(TokenTag::EOF),
        ],
    );

    let mut cursor = full_cursor(&owner);
    let opening = cursor.advance().expect("opening token should be present");
    let diagnostic = consume_balanced_template_region_from_source(
        &mut cursor,
        opening,
        |_token| {},
        |eof| {
            unclosed_delimiter_eof_diagnostic(
                innermost_unclosed_delimiter(&owner, opening.index(), eof.index()),
                Some(eof.source_span()),
                Some("]"),
                &mut string_table,
            )
        },
        |error| panic!("template scan infrastructure failure: {error:?}"),
    )
    .expect_err("unclosed documentation template should fail");

    assert_eq!(
        assert_template_missing_close(TokenScanFailure::Diagnostic(diagnostic)),
        styled_opening
    );
}

#[test]
fn collect_scanned_symbol_references_matches_initializer_behavior_for_bare_symbol() {
    let mut string_table = StringTable::new();
    let name = string_table.intern("value");
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Symbol(name),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::EOF),
        ],
    );
    let references = collect_scanned_symbol_references(
        TokenFactView::from_source(&owner),
        SourceId::COMPILATION_ROOT,
        &string_table,
    );

    assert_eq!(references.len(), 1);
    assert_eq!(string_table.resolve(references[0].name), "value");
    assert!(references[0].dot_member.is_none());
    assert!(!references[0].followed_by_call);
    assert!(!references[0].followed_by_choice_namespace);
}

#[test]
fn collect_scanned_symbol_references_matches_initializer_behavior_for_dot_member() {
    let mut string_table = StringTable::new();
    let name = string_table.intern("config");
    let member = string_table.intern("setting");
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Symbol(name),
            FixturePart::Static(TokenTag::DOT),
            FixturePart::Symbol(member),
            FixturePart::Static(TokenTag::NEWLINE),
        ],
    );
    let references = collect_scanned_symbol_references(
        TokenFactView::from_source(&owner),
        SourceId::COMPILATION_ROOT,
        &string_table,
    );

    assert_eq!(references.len(), 1);
    assert_eq!(string_table.resolve(references[0].name), "config");
    assert_eq!(
        references[0]
            .dot_member
            .map(|member| string_table.resolve(member)),
        Some("setting")
    );
    assert!(!references[0].followed_by_call);
}

#[test]
fn collect_scanned_symbol_references_matches_initializer_behavior_for_call() {
    let mut string_table = StringTable::new();
    let name = string_table.intern("helper");
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Symbol(name),
            FixturePart::Static(TokenTag::OPEN_PARENTHESIS),
            FixturePart::Static(TokenTag::CLOSE_PARENTHESIS),
        ],
    );
    let references = collect_scanned_symbol_references(
        TokenFactView::from_source(&owner),
        SourceId::COMPILATION_ROOT,
        &string_table,
    );

    assert_eq!(references.len(), 1);
    assert_eq!(string_table.resolve(references[0].name), "helper");
    assert!(references[0].followed_by_call);
    assert!(!references[0].followed_by_choice_namespace);
}

#[test]
fn collect_scanned_symbol_references_matches_initializer_behavior_for_choice_namespace() {
    let mut string_table = StringTable::new();
    let name = string_table.intern("Status");
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Symbol(name),
            FixturePart::Static(TokenTag::DOUBLE_COLON),
            FixturePart::Symbol(string_table.intern("Ready")),
        ],
    );
    let references = collect_scanned_symbol_references(
        TokenFactView::from_source(&owner),
        SourceId::COMPILATION_ROOT,
        &string_table,
    );

    assert_eq!(references.len(), 1);
    assert_eq!(string_table.resolve(references[0].name), "Status");
    assert!(!references[0].followed_by_call);
    assert!(references[0].followed_by_choice_namespace);
}

#[test]
fn reference_scans_exclude_only_required_directive_labels() {
    let mut strings = StringTable::new();
    let region = strings.intern("region");
    let fast_math = strings.intern("fast_math");
    let label = strings.intern("label");
    let extra = strings.intern("extra");
    let note = strings.intern("note");
    let after_newline = strings.intern("after_newline");
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::StyleDirective(region),
            FixturePart::Symbol(label),
            FixturePart::Symbol(extra),
            FixturePart::StyleDirective(fast_math),
            FixturePart::Symbol(note),
            FixturePart::StyleDirective(region),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Symbol(after_newline),
            FixturePart::Static(TokenTag::EOF),
        ],
    );
    let view = collect_scanned_symbol_references(
        TokenFactView::from_source(&owner),
        SourceId::COMPILATION_ROOT,
        &strings,
    );
    let cursor =
        collect_cursor_symbol_references(full_cursor(&owner), SourceId::COMPILATION_ROOT, &strings);
    for references in [view, cursor] {
        let names: Vec<_> = references.iter().map(|reference| reference.name).collect();
        assert_eq!(names, [extra, note, after_newline]);
    }
}

#[test]
fn scanned_references_skip_multiline_structural_keys_but_keep_defaults_and_capacities() {
    // `[from\n title = fallback][in\n target: [shown]][loop from\n rows\n [cap Item]:]`
    let mut string_table = StringTable::new();
    let symbol = |name: &str, strings: &mut StringTable| FixturePart::Symbol(strings.intern(name));
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Static(TokenTag::TEMPLATE_HEAD),
            FixturePart::Static(TokenTag::FROM),
            FixturePart::Static(TokenTag::NEWLINE),
            symbol("title", &mut string_table),
            FixturePart::Static(TokenTag::ASSIGN),
            symbol("fallback", &mut string_table),
            FixturePart::Static(TokenTag::TEMPLATE_CLOSE),
            FixturePart::Static(TokenTag::TEMPLATE_HEAD),
            FixturePart::Static(TokenTag::IN),
            FixturePart::Static(TokenTag::NEWLINE),
            symbol("target", &mut string_table),
            FixturePart::Static(TokenTag::START_TEMPLATE_BODY),
            FixturePart::Static(TokenTag::TEMPLATE_HEAD),
            symbol("shown", &mut string_table),
            FixturePart::Static(TokenTag::TEMPLATE_CLOSE),
            FixturePart::Static(TokenTag::TEMPLATE_CLOSE),
            FixturePart::Static(TokenTag::TEMPLATE_HEAD),
            FixturePart::Static(TokenTag::LOOP),
            FixturePart::Static(TokenTag::FROM),
            FixturePart::Static(TokenTag::NEWLINE),
            symbol("rows", &mut string_table),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::TEMPLATE_HEAD),
            symbol("cap", &mut string_table),
            symbol("Item", &mut string_table),
            FixturePart::Static(TokenTag::TEMPLATE_CLOSE),
            FixturePart::Static(TokenTag::START_TEMPLATE_BODY),
            FixturePart::Static(TokenTag::TEMPLATE_CLOSE),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::EOF),
        ],
    );
    let references = collect_scanned_symbol_references(
        TokenFactView::from_source(&owner),
        SourceId::COMPILATION_ROOT,
        &string_table,
    );

    // Slot keys and the slot-loop collection type name slots and types, so they are not
    // dependencies. The default value, the body reference and the capacity constant are.
    let names: Vec<_> = references
        .iter()
        .map(|reference| string_table.resolve(reference.name))
        .collect();
    assert_eq!(names, ["fallback", "shown", "cap"]);
}

#[test]
fn scanned_references_keep_only_the_capacity_and_default_of_a_typed_slot() {
    // `[:[from key [cap Row] = fallback]]`
    let mut string_table = StringTable::new();
    let symbol = |name: &str, strings: &mut StringTable| FixturePart::Symbol(strings.intern(name));
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Static(TokenTag::TEMPLATE_HEAD),
            FixturePart::Static(TokenTag::START_TEMPLATE_BODY),
            FixturePart::Static(TokenTag::TEMPLATE_HEAD),
            FixturePart::Static(TokenTag::FROM),
            symbol("key", &mut string_table),
            FixturePart::Static(TokenTag::TEMPLATE_HEAD),
            symbol("cap", &mut string_table),
            symbol("Row", &mut string_table),
            FixturePart::Static(TokenTag::TEMPLATE_CLOSE),
            FixturePart::Static(TokenTag::ASSIGN),
            symbol("fallback", &mut string_table),
            FixturePart::Static(TokenTag::TEMPLATE_CLOSE),
            FixturePart::Static(TokenTag::TEMPLATE_CLOSE),
            FixturePart::Static(TokenTag::EOF),
        ],
    );
    let view = collect_scanned_symbol_references(
        TokenFactView::from_source(&owner),
        SourceId::COMPILATION_ROOT,
        &string_table,
    );
    let cursor = collect_cursor_symbol_references(
        full_cursor(&owner),
        SourceId::COMPILATION_ROOT,
        &string_table,
    );

    for references in [view, cursor] {
        let names: Vec<_> = references
            .iter()
            .map(|reference| string_table.resolve(reference.name))
            .collect();
        assert_eq!(names, ["cap", "fallback"]);
    }
}

// ---------------------------------------------------------------------------
// Declaration-initializer EOF delimiter reporting
// ---------------------------------------------------------------------------

fn eof_expected_delimiter(failure: TokenScanFailure, string_table: &StringTable) -> Option<String> {
    let draft = match failure {
        TokenScanFailure::Diagnostic(diagnostic) => diagnostic,
        TokenScanFailure::Infrastructure(error) => {
            panic!("token scanner infrastructure failure: {error:?}")
        }
    };
    let compacted = compact_bag_for_test(DiagnosticBag::from(draft), None);
    let diagnostic = compacted
        .first()
        .expect("the failed scan should retain its diagnostic");
    let view = diagnostic
        .family_view::<UnexpectedEndOfFileView>()
        .expect("the failed scan should report an unexpected end of file");
    view.expected_delimiter
        .map(|id| string_table.resolve(id).to_owned())
}

/// Asserts a failed declaration-initializer scan named `expected_construct` as the open source
/// scope and returns the span of every related label, opener first.
fn source_scope_eof_label_spans(
    failure: TokenScanFailure,
    expected_construct: SourceScopeConstruct,
) -> Vec<Option<SourceSpan>> {
    let draft = match failure {
        TokenScanFailure::Diagnostic(diagnostic) => diagnostic,
        TokenScanFailure::Infrastructure(error) => {
            panic!("token scanner infrastructure failure: {error:?}")
        }
    };
    let compacted = compact_bag_for_test(DiagnosticBag::from(draft), None);
    let diagnostic = compacted
        .first()
        .expect("the failed scan should retain its diagnostic");
    assert_eq!(
        diagnostic.descriptor().code,
        "MOTH-SYNTAX-0042",
        "a `;`-terminated source scope must not report the delimiter family"
    );
    let facts = diagnostic
        .family_view::<UnclosedSourceScopeView>()
        .expect("the failed scan should retain its open construct");
    assert_eq!(facts.reason, expected_construct);
    let labels: Vec<_> = diagnostic.durable_labels().collect();
    assert!(!labels.is_empty(), "the report should label its opener");
    assert!(matches!(
        labels[0].message,
        DurableLabelMessage::UnclosedScopeStartsHere
    ));
    for label in &labels[1..] {
        assert!(
            matches!(label.message, DurableLabelMessage::InnerBlockCloser),
            "only the opener and an exact inner closer may be labelled"
        );
    }
    labels
        .into_iter()
        .map(|label| match label.site {
            SiteRef::Local(span) => Some(span),
            SiteRef::Absent | SiteRef::Foreign { .. } => None,
        })
        .collect()
}

/// Asserts a failed declaration-initializer scan reported one EOF opener label, and returns its
/// span. `matches_expected` names the label role the report must carry.
fn eof_opener_label_span(
    failure: TokenScanFailure,
    matches_expected: impl Fn(&DurableLabelMessage<'_>) -> bool,
) -> Option<SourceSpan> {
    let draft = match failure {
        TokenScanFailure::Diagnostic(diagnostic) => diagnostic,
        TokenScanFailure::Infrastructure(error) => {
            panic!("token scanner infrastructure failure: {error:?}")
        }
    };
    let compacted = compact_bag_for_test(DiagnosticBag::from(draft), None);
    let diagnostic = compacted
        .first()
        .expect("the failed scan should retain its diagnostic");
    assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0017");
    let labels: Vec<_> = diagnostic.durable_labels().collect();
    assert_eq!(
        labels.len(),
        1,
        "the EOF report should carry exactly its opener label"
    );
    assert!(matches_expected(&labels[0].message));
    match labels[0].site {
        SiteRef::Local(span) => Some(span),
        SiteRef::Absent | SiteRef::Foreign { .. } => None,
    }
}

/// Asserts a failed declaration-initializer scan reported an unclosed template.
fn assert_template_missing_close(failure: TokenScanFailure) -> SourceSpan {
    let draft = match failure {
        TokenScanFailure::Diagnostic(diagnostic) => diagnostic,
        TokenScanFailure::Infrastructure(error) => {
            panic!("token scanner infrastructure failure: {error:?}")
        }
    };
    let compacted = compact_bag_for_test(DiagnosticBag::from(draft), None);
    let diagnostic = compacted
        .first()
        .expect("the failed scan should retain its diagnostic");
    assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0022");
    let facts = diagnostic
        .family_view::<InvalidTemplateStructureView>()
        .expect("an unclosed template should retain structure facts");
    assert_eq!(
        facts.reason,
        InvalidTemplateStructureCode::MissingClosingBracket
    );
    let labels: Vec<_> = diagnostic.durable_labels().collect();
    assert_eq!(labels.len(), 1, "the opening bracket should carry a label");
    assert!(matches!(
        labels[0].message,
        DurableLabelMessage::TemplateStartsHere
    ));
    let SiteRef::Local(span) = labels[0].site else {
        panic!("template-opening label should be source-local");
    };
    span
}

#[test]
fn eof_in_template_reports_missing_closing_bracket() {
    let mut string_table = StringTable::new();
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Symbol(string_table.intern("value")),
            FixturePart::Static(TokenTag::TEMPLATE_HEAD),
            FixturePart::Static(TokenTag::START_TEMPLATE_BODY),
            FixturePart::Static(TokenTag::EOF),
        ],
    );

    let error = scan_initializer(&owner, &mut string_table)
        .expect_err("unterminated template should report EOF");
    assert_template_missing_close(error);
}

#[test]
fn eof_in_spread_bracket_labels_its_opening() {
    use crate::compiler_frontend::tests::parse_support::{
        assert_ast_diagnostic, ast_error_label_spans, ast_error_primary_span,
        parse_single_file_ast_diagnostic,
    };

    let source = "value = [..x";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0022",
        Some("invalid_template_structure.missing_closing_bracket"),
    );
    let facts = diagnostic
        .family_view::<InvalidTemplateStructureView>()
        .unwrap();
    assert_eq!(
        facts.reason,
        InvalidTemplateStructureCode::MissingClosingBracket
    );
    let primary = ast_error_primary_span(diagnostic)
        .unwrap()
        .local()
        .inline_range()
        .unwrap();
    assert_eq!(primary.start() as usize, source.len());
    assert_eq!(primary.end() as usize, source.len());
    let labels = ast_error_label_spans(diagnostic);
    let [Some(opening)] = labels.as_slice() else {
        panic!("expected one opening-bracket label");
    };
    let opening = opening.local().inline_range().unwrap();
    assert_eq!(
        &source[opening.start() as usize..opening.end() as usize],
        "["
    );
}

#[test]
fn eof_in_parenthesis_reports_closing_paren() {
    let mut string_table = StringTable::new();
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Symbol(string_table.intern("call")),
            FixturePart::Static(TokenTag::OPEN_PARENTHESIS),
            FixturePart::Static(TokenTag::EOF),
        ],
    );

    let error = scan_initializer(&owner, &mut string_table)
        .expect_err("unterminated parenthesis should report EOF");
    assert_eq!(
        eof_expected_delimiter(error, &string_table),
        Some(")".to_owned()),
        "open parenthesis expects )"
    );
}

#[test]
fn eof_in_collection_reports_closing_bracket() {
    let mut string_table = StringTable::new();
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Symbol(string_table.intern("data")),
            FixturePart::Static(TokenTag::TEMPLATE_HEAD),
            FixturePart::Static(TokenTag::EOF),
        ],
    );

    let error = scan_initializer(&owner, &mut string_table)
        .expect_err("unterminated collection should report EOF");
    assert_eq!(
        eof_expected_delimiter(error, &string_table),
        Some("]".to_owned()),
        "open collection expects ]",
    );
}

#[test]
fn eof_in_nested_parenthesis_inside_catch_reports_innermost_paren() {
    let mut string_table = StringTable::new();
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Symbol(string_table.intern("load")),
            FixturePart::Static(TokenTag::OPEN_PARENTHESIS),
            FixturePart::Static(TokenTag::CLOSE_PARENTHESIS),
            FixturePart::Static(TokenTag::CATCH),
            FixturePart::Static(TokenTag::OPEN_CURLY),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Symbol(string_table.intern("arg")),
            FixturePart::Static(TokenTag::OPEN_PARENTHESIS),
            FixturePart::Static(TokenTag::EOF),
        ],
    );

    let error = scan_initializer(&owner, &mut string_table)
        .expect_err("unterminated nested parenthesis should report EOF");
    assert_eq!(
        eof_expected_delimiter(error, &string_table),
        Some(")".to_owned()),
        "innermost open parenthesis inside catch expects ) not }}"
    );
}

#[test]
fn eof_in_parenthesis_inside_template_reports_innermost_paren() {
    let mut string_table = StringTable::new();
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Static(TokenTag::TEMPLATE_HEAD),
            FixturePart::Static(TokenTag::OPEN_PARENTHESIS),
            FixturePart::Static(TokenTag::EOF),
        ],
    );

    let error = scan_initializer(&owner, &mut string_table)
        .expect_err("unterminated parenthesis inside template should report EOF");
    assert_eq!(
        eof_expected_delimiter(error, &string_table),
        Some(")".to_owned())
    );
}

#[test]
fn eof_in_template_inside_parenthesis_reports_innermost_template() {
    let mut string_table = StringTable::new();
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Static(TokenTag::OPEN_PARENTHESIS),
            FixturePart::Static(TokenTag::TEMPLATE_HEAD),
            FixturePart::Static(TokenTag::START_TEMPLATE_BODY),
            FixturePart::Static(TokenTag::EOF),
        ],
    );

    let error = scan_initializer(&owner, &mut string_table)
        .expect_err("unterminated template inside parenthesis should report EOF");
    assert_template_missing_close(error);
}

#[test]
fn eof_in_parenthesis_labels_its_opening_span() {
    let mut string_table = StringTable::new();
    let opening = fixture_span(4, 1);
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Symbol(string_table.intern("call")),
            FixturePart::SpannedStatic(TokenTag::OPEN_PARENTHESIS, opening),
            FixturePart::Static(TokenTag::EOF),
        ],
    );

    let failure = scan_initializer(&owner, &mut string_table)
        .expect_err("unterminated parenthesis should report EOF");
    let label_span = eof_opener_label_span(failure, |message| {
        matches!(message, DurableLabelMessage::UnclosedDelimiterStartsHere)
    });
    assert_eq!(
        label_span,
        Some(SourceSpan::new(SourceId::COMPILATION_ROOT, opening)),
        "the report should label the authored `(`"
    );
}

#[test]
fn initializer_eof_names_the_innermost_braced_control_and_its_child_closer() {
    let mut string_table = StringTable::new();
    let ready = string_table.intern("ready");
    let outer = fixture_span(12, 1);
    let inner = fixture_span(26, 1);
    let closer = fixture_span(40, 1);
    for (header, construct) in [
        (TokenTag::IF, SourceScopeConstruct::IfBlock),
        (TokenTag::LOOP, SourceScopeConstruct::LoopBlock),
        (TokenTag::CATCH, SourceScopeConstruct::CatchHandler),
    ] {
        let owner = source_tokens_from_parts(
            SourceId::COMPILATION_ROOT,
            vec![
                FixturePart::Static(TokenTag::CATCH),
                FixturePart::SpannedStatic(TokenTag::OPEN_CURLY, outer),
                FixturePart::Static(TokenTag::NEWLINE),
                FixturePart::Static(header),
                FixturePart::Symbol(ready),
                FixturePart::SpannedStatic(TokenTag::OPEN_CURLY, inner),
                FixturePart::Static(TokenTag::LOOP),
                FixturePart::Static(TokenTag::OPEN_CURLY),
                FixturePart::SpannedStatic(TokenTag::CLOSE_CURLY, closer),
                FixturePart::Static(TokenTag::EOF),
            ],
        );
        let failure = scan_initializer(&owner, &mut string_table)
            .expect_err("the innermost braced control should retain its EOF labels");
        assert_eq!(
            source_scope_eof_label_spans(failure, construct),
            vec![
                Some(SourceSpan::new(SourceId::COMPILATION_ROOT, inner)),
                Some(SourceSpan::new(SourceId::COMPILATION_ROOT, closer)),
            ],
        );
    }
}

#[test]
fn initializer_eof_names_a_case_block_before_its_unclosed_body() {
    let mut string_table = StringTable::new();
    let subject = string_table.intern("value");
    let opener = fixture_span(20, 1);
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Static(TokenTag::IF),
            FixturePart::Symbol(subject),
            FixturePart::SpannedStatic(TokenTag::OPEN_CURLY, opener),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::CASE),
            FixturePart::Static(TokenTag::EOF),
        ],
    );
    let failure = scan_initializer(&owner, &mut string_table)
        .expect_err("an unclosed case block should report EOF");
    assert_eq!(
        source_scope_eof_label_spans(failure, SourceScopeConstruct::MatchBlock),
        vec![Some(SourceSpan::new(SourceId::COMPILATION_ROOT, opener))],
    );
}

#[test]
fn executable_scope_name_scan_distinguishes_braced_locals_from_other_targets() {
    let mut strings = StringTable::new();
    let variant = strings.intern("Ready");
    let field = strings.intern("value");
    let renamed = strings.intern("current");
    let sibling = strings.intern("other");
    let inferred = strings.intern("theme");
    let callable = strings.intern("render");
    let named_argument = strings.intern("color");
    let write = strings.intern("outside");
    let offer = strings.intern("message");
    let endpoint = strings.intern("reader");
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Static(TokenTag::OPEN_CURLY),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::CASE),
            FixturePart::Symbol(variant),
            FixturePart::Static(TokenTag::TYPE_PARAMETER_BRACKET),
            FixturePart::Symbol(field),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::AS),
            FixturePart::Symbol(renamed),
            FixturePart::Static(TokenTag::COMMA),
            FixturePart::Symbol(sibling),
            FixturePart::Static(TokenTag::TYPE_PARAMETER_BRACKET),
            FixturePart::Static(TokenTag::COLON),
            FixturePart::Symbol(inferred),
            FixturePart::Static(TokenTag::ASSIGN),
            FixturePart::Symbol(renamed),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Symbol(callable),
            FixturePart::Static(TokenTag::OPEN_PARENTHESIS),
            FixturePart::Symbol(named_argument),
            FixturePart::Static(TokenTag::ASSIGN),
            FixturePart::Symbol(inferred),
            FixturePart::Static(TokenTag::CLOSE_PARENTHESIS),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::MUTABLE),
            FixturePart::Symbol(write),
            FixturePart::Static(TokenTag::ASSIGN),
            FixturePart::Symbol(inferred),
            FixturePart::Static(TokenTag::CLOSE_CURLY),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::OPEN_CURLY),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::WHEN),
            FixturePart::Symbol(offer),
            FixturePart::Static(TokenTag::ASSIGN),
            FixturePart::Static(TokenTag::CHANNEL_RECEIVE),
            FixturePart::Symbol(endpoint),
            FixturePart::Static(TokenTag::COLON),
            FixturePart::Static(TokenTag::CLOSE_CURLY),
            FixturePart::Static(TokenTag::EOF),
        ],
    );

    let bindings = collect_body_local_bindings(TokenFactView::from_source(&owner), &mut strings)
        .expect("the binder scan uses the owned token range");
    assert_eq!(
        bindings.names,
        [renamed, sibling, inferred, offer].into_iter().collect()
    );
}

#[test]
fn initializer_keeps_comment_separated_inline_else_and_stops_at_first_boundary() {
    let mut strings = StringTable::new();
    let condition = strings.intern("condition");
    let yes = strings.intern("yes");
    let no = strings.intern("no");
    let next = strings.intern("next");
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Static(TokenTag::IF),
            FixturePart::Symbol(condition),
            FixturePart::Static(TokenTag::THEN),
            FixturePart::Symbol(yes),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::ELSE),
            FixturePart::Symbol(no),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Symbol(next),
            FixturePart::Static(TokenTag::EOF),
        ],
    );
    let range = scan_initializer(&owner, &mut strings).expect("inline else should remain");
    assert_eq!(
        tags_in_range(&owner, range),
        vec![
            TokenTag::IF,
            TokenTag::SYMBOL,
            TokenTag::THEN,
            TokenTag::SYMBOL,
            TokenTag::NEWLINE,
            TokenTag::NEWLINE,
            TokenTag::NEWLINE,
            TokenTag::ELSE,
            TokenTag::SYMBOL,
        ]
    );
    assert_eq!(boundary_tag(&owner, range), Some(TokenTag::NEWLINE));
}

#[test]
fn continued_multi_bind_filters_type_names_but_not_updates_or_capacities() {
    let mut strings = StringTable::new();
    let point = strings.intern("point");
    let record = strings.intern("Record");
    let existing = strings.intern("existing");
    let items = strings.intern("items");
    let capacity = strings.intern("capacity");
    let element = strings.intern("Element");
    let producer = strings.intern("produce");
    let third = strings.intern("third");
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Symbol(point),
            FixturePart::SpannedSymbol(record, fixture_span(6, 6)),
            FixturePart::Static(TokenTag::COMMA),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::MUTABLE),
            FixturePart::SpannedSymbol(existing, fixture_span(16, 8)),
            FixturePart::SpannedSymbol(record, fixture_span(25, 6)),
            FixturePart::Static(TokenTag::COMMA),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Symbol(items),
            FixturePart::Static(TokenTag::TEMPLATE_HEAD),
            FixturePart::SpannedSymbol(capacity, fixture_span(35, 8)),
            FixturePart::SpannedSymbol(element, fixture_span(44, 7)),
            FixturePart::Static(TokenTag::TEMPLATE_CLOSE),
            FixturePart::Static(TokenTag::ASSIGN),
            FixturePart::Symbol(producer),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::MUTABLE),
            FixturePart::SpannedSymbol(existing, fixture_span(60, 8)),
            FixturePart::SpannedSymbol(record, fixture_span(69, 6)),
            FixturePart::Static(TokenTag::COMMA),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Symbol(third),
            FixturePart::SpannedSymbol(record, fixture_span(80, 6)),
            FixturePart::Static(TokenTag::ASSIGN),
            FixturePart::Symbol(producer),
            FixturePart::Static(TokenTag::EOF),
        ],
    );
    let view = TokenFactView::from_source(&owner);
    let bindings =
        collect_body_local_bindings(view, &mut strings).expect("continued targets should scan");
    let references = collect_scanned_symbol_references(view, SourceId::COMPILATION_ROOT, &strings);
    for name in [record, element] {
        let reference = references
            .iter()
            .find(|reference| reference.name == name)
            .expect("type name should be present in the raw scan");
        assert!(
            bindings.filters_reference(reference),
            "annotation should be filtered"
        );
    }
    for name in [existing, capacity, producer] {
        let reference = references
            .iter()
            .find(|reference| reference.name == name)
            .expect("value reference should be present in the raw scan");
        assert!(
            !bindings.filters_reference(reference),
            "value reference must remain"
        );
    }
    assert!(bindings.names.contains(&point));
    assert!(bindings.names.contains(&items));
    assert!(bindings.names.contains(&third));
    assert!(!bindings.names.contains(&existing));
    assert!(
        references
            .iter()
            .filter(|reference| reference.name == record)
            .all(|reference| bindings.filters_reference(reference))
    );
}

#[test]
fn declaration_initializer_range_keeps_a_multiline_pipe_list_together() {
    let mut string_table = StringTable::new();
    let field_a = string_table.intern("a");
    let field_b = string_table.intern("b");
    let next_statement = string_table.intern("next");
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Static(TokenTag::TYPE_PARAMETER_BRACKET),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Symbol(field_a),
            FixturePart::Static(TokenTag::ASSIGN),
            FixturePart::Numeric(NumericLiteralToken::test_new("1", &mut string_table)),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Symbol(field_b),
            FixturePart::Static(TokenTag::ASSIGN),
            FixturePart::Numeric(NumericLiteralToken::test_new("2", &mut string_table)),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::TYPE_PARAMETER_BRACKET),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Symbol(next_statement),
            FixturePart::Static(TokenTag::EOF),
        ],
    );

    let range = scan_initializer(&owner, &mut string_table)
        .expect("multiline pipe list should scan as one initializer");
    assert!(
        symbol_ids_in_range(&owner, range).contains(&field_b),
        "the scanner must not stop at the newline between record fields"
    );
    assert_eq!(boundary_tag(&owner, range), Some(TokenTag::NEWLINE));
}

#[test]
fn declaration_initializer_range_keeps_a_malformed_multiline_pipe_list_together() {
    let mut string_table = StringTable::new();
    let field_b = string_table.intern("b");
    let next_statement = string_table.intern("next");
    let owner = source_tokens_from_parts(
        SourceId::COMPILATION_ROOT,
        vec![
            FixturePart::Static(TokenTag::TYPE_PARAMETER_BRACKET),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Numeric(NumericLiteralToken::test_new("1", &mut string_table)),
            FixturePart::Static(TokenTag::COMMA),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Symbol(field_b),
            FixturePart::Static(TokenTag::ASSIGN),
            FixturePart::Numeric(NumericLiteralToken::test_new("2", &mut string_table)),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Static(TokenTag::TYPE_PARAMETER_BRACKET),
            FixturePart::Static(TokenTag::NEWLINE),
            FixturePart::Symbol(next_statement),
            FixturePart::Static(TokenTag::EOF),
        ],
    );

    let range = scan_initializer(&owner, &mut string_table)
        .expect("malformed multiline pipe list should remain one initializer");
    let symbol_ids = symbol_ids_in_range(&owner, range);
    assert!(
        symbol_ids.contains(&field_b),
        "the scanner must not stop at the comma after a malformed first pipe-list member"
    );
    assert!(
        !symbol_ids.contains(&next_statement),
        "the closing pipe must end the initializer before the next statement"
    );
    assert_eq!(range.end().index(), 10);
    assert_eq!(boundary_tag(&owner, range), Some(TokenTag::NEWLINE));
}

#[test]
fn initializer_references_carry_the_scanned_token_span() {
    let source_id = SourceId::from_index(1);
    let mut string_table = StringTable::new();
    let mut span_builder = ExtendedSpanBuilder::new();
    let name = string_table.intern("other_const");
    let span = LocalSpan::exact(4, 11, &mut span_builder).expect("reference bounds should encode");
    let mut token_builder = TestSourceTokensBuilder::new(source_id);
    token_builder
        .push_symbol(TokenTag::SYMBOL, name, span)
        .expect("symbol fixture token should build");
    token_builder
        .push_static(TokenTag::NEWLINE, LocalSpan::source_start())
        .expect("newline fixture token should build");
    token_builder
        .push_static(TokenTag::EOF, LocalSpan::source_start())
        .expect("EOF fixture token should build");
    let owner = token_builder
        .finish()
        .expect("canonical span fixture should satisfy source-token invariants");

    let references = collect_scanned_symbol_references(
        TokenFactView::from_source(&owner),
        source_id,
        &string_table,
    );

    assert_eq!(references.len(), 1);
    assert_eq!(references[0].name, name);
    assert_eq!(
        references[0].span,
        Some(SourceSpan::new(source_id, span)),
        "reference must keep exact token span and source identity"
    );
}
