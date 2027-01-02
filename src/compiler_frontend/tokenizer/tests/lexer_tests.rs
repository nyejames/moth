//! Checks token boundaries, retained payloads and diagnostic spans as the
//! lexer switches between Moth code, template heads and body text.

use super::*;
use crate::builder_surface::SourceFileKind;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations::ReservedNameCollisionView;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::{
    UnescapedImplicitTemplateCloseView, UnknownDirectiveView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::{
    self, CommonSyntaxMistakeCode, InvalidCharacterContext, InvalidCharacterView,
    InvalidNumberLiteralView, InvalidStringEscapeCode, InvalidStringEscapeView,
    SourceSpanCapacityView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::{
    CompactDiagnosticBagForTest, compact_bag_for_test,
};
use crate::compiler_frontend::compiler_messages::diagnostics::view::DiagnosticView;
use crate::compiler_frontend::compiler_messages::render::{
    DiagnosticRenderContext, terminal::format_guidance_view, terse::format_terse_diagnostic_view,
};
use crate::compiler_frontend::compiler_messages::{
    CommonSyntaxMistakeReason, DiagnosticBag, DiagnosticCompoundAssignmentOperator,
    DiagnosticOperator, InvalidStringEscapeReason, MissingWhitespace, ReservedNameOwner,
    SourceSpanCapacityResource, SymbolicSpacingConstruct, SymbolicSpacingError,
};
use crate::compiler_frontend::numeric_text::token::NumericLiteralToken;
use crate::compiler_frontend::paths::file_selection::{FileSelection, FileView, FileViewSet};
use crate::compiler_frontend::paths::path_syntax::PathSyntaxId;
use crate::compiler_frontend::source::line_index::{LineIndex, line_start_offsets};
use crate::compiler_frontend::source::{
    ExtendedSpanBuilder, LocalSpan, SourceDatabase, SourceDatabaseBuilder, SourceId, SourceSpan,
};
use crate::compiler_frontend::style_directives::DirectiveOccurrence;
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringId;
use crate::compiler_frontend::tokenizer::tokens::{
    SourceTokenBuildError, SourceTokens, SourceTokensBuilder, TokenIndex, TokenRef, TokenTag,
    token_store_append_fits, token_store_length_fits,
};
use crate::compiler_tests::test_support::frontend_test_style_directives;
use moth_lexical::numeric::grammar::NumericLiteralSign;
use moth_lexical::numeric::parse::NumberLiteralErrorReason;

fn token_string_is(token: TokenRef<'_>, string_table: &StringTable, expected: &str) -> bool {
    token
        .string_id()
        .is_some_and(|id| string_table.resolve(id) == expected)
}

fn numeric_payload(token: TokenRef<'_>) -> Option<&'_ NumericLiteralToken> {
    if token.tag() != TokenTag::NUMERIC_LITERAL {
        return None;
    }
    token
        .numeric_literal()
        .expect("numeric token payload must resolve")
}

fn token_has_path_payload(token: TokenRef<'_>) -> bool {
    token.tag() == TokenTag::PATH && token.path_syntax_id().is_some()
}

fn tokenize_source(source: &str) -> (LexedSource, StringTable) {
    let style_directives = frontend_test_style_directives();
    tokenize_source_with_registry(source, &style_directives)
}

fn tokenize_html_source(source: &str) -> (LexedSource, StringTable) {
    let style_directives = frontend_test_style_directives();
    tokenize_source_with_registry(source, &style_directives)
}

fn expect_lexical_diagnostic(failure: TokenizeFailure) -> CompactDiagnosticBagForTest {
    match failure {
        TokenizeFailure::Diagnosed(diagnostic) => {
            compact_bag_for_test(DiagnosticBag::from(diagnostic), None)
        }
        TokenizeFailure::Infrastructure(error) => {
            panic!("lexical diagnosis fixture encountered infrastructure failure: {error:?}")
        }
    }
}

fn tokenize_source_error(source: &str) -> (CompactDiagnosticBagForTest, StringTable) {
    tokenize_source_error_in_mode(source, TokenizerEntryMode::SourceFile)
}

fn tokenize_source_error_in_mode(
    source: &str,
    mode: TokenizerEntryMode,
) -> (CompactDiagnosticBagForTest, StringTable) {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let source_path = path_fork
        .try_intern_portable_path("test.moth", &mut string_table)
        .expect("test path fits");
    let mut span_builder = ExtendedSpanBuilder::new();
    let Err(diagnostic) = tokenize(
        source,
        source_path,
        mode,
        &style_directives,
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    ) else {
        panic!("tokenization should fail");
    };
    (expect_lexical_diagnostic(diagnostic), string_table)
}

fn assert_invalid_character(
    source: &str,
    range: (u32, u32),
    character: char,
    context: InvalidCharacterContext,
    message: &str,
) {
    let (diagnostics, string_table) = tokenize_source_error(source);
    assert_eq!(diagnostics.len(), 1, "{source:?}");
    assert_eq!(diagnostic_byte_range(&diagnostics), range, "{source:?}");

    let diagnostic = first_diagnostic_view(&diagnostics);
    assert_eq!(
        diagnostic.descriptor().code,
        "MOTH-SYNTAX-0007",
        "{source:?}"
    );
    let facts = diagnostic
        .family_view::<InvalidCharacterView>()
        .expect("the diagnostic is an invalid character");
    assert_eq!(facts.character, character, "{source:?}");
    assert_eq!(facts.context, context, "{source:?}");
    assert_lexical_diagnostic_message(diagnostic, &string_table, message);
}

fn assert_unknown_directive(
    source: &str,
    expected_name: &str,
    expected_occurrence: DirectiveOccurrence,
) {
    let (diagnostic, string_table) = tokenize_source_error(source);
    let diagnostic = first_diagnostic_view(&diagnostic);
    assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0010");
    let facts = diagnostic
        .family_view::<UnknownDirectiveView>()
        .expect("the diagnostic is an unknown directive");
    assert_eq!(string_table.resolve(facts.directive_name), expected_name);
    assert_eq!(facts.occurrence, expected_occurrence);
}

fn tokenize_source_with_registry(
    source: &str,
    style_directives: &StyleDirectiveRegistry,
) -> (LexedSource, StringTable) {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_path = path_fork
        .try_intern_portable_path("test.moth", &mut string_table)
        .expect("test path fits");
    let mut span_builder = ExtendedSpanBuilder::new();
    let lexed = tokenize(
        source,
        source_path,
        TokenizerEntryMode::SourceFile,
        style_directives,
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    )
    .expect("tokenization should succeed");
    (lexed, string_table)
}

fn tokenize_moth_template_source(source: &str) -> (LexedSource, StringTable) {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let style_directives = frontend_test_style_directives();
    let source_path = path_fork
        .try_intern_portable_path("test.mtf", &mut string_table)
        .expect("test path fits");
    let mut span_builder = ExtendedSpanBuilder::new();
    let lexed = tokenize(
        source,
        source_path,
        TokenizerEntryMode::for_source_file_kind(SourceFileKind::MothTemplate)
            .expect("Moth template should tokenize"),
        &style_directives,
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    )
    .expect("Moth template tokenization should succeed");
    (lexed, string_table)
}

fn tokenize_moth_template_error(source: &str) -> (CompactDiagnosticBagForTest, StringTable) {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let style_directives = frontend_test_style_directives();
    let source_path = path_fork
        .try_intern_portable_path("test.mtf", &mut string_table)
        .expect("test path fits");
    let mut span_builder = ExtendedSpanBuilder::new();
    let Err(diagnostic) = tokenize(
        source,
        source_path,
        TokenizerEntryMode::for_source_file_kind(SourceFileKind::MothTemplate)
            .expect("Moth template should tokenize"),
        &style_directives,
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    ) else {
        panic!("Moth template tokenization should fail");
    };
    (expect_lexical_diagnostic(diagnostic), string_table)
}

fn token_refs(tokens: &SourceTokens) -> impl Iterator<Item = TokenRef<'_>> {
    (0..tokens.len()).map(|index| {
        let index = TokenIndex::try_from_index(index).expect("source token range fits");
        tokens
            .token(index)
            .expect("source token index must resolve")
    })
}

fn token_at(tokens: &SourceTokens, index: usize) -> TokenRef<'_> {
    let index = TokenIndex::try_from_index(index).expect("source token range fits");
    tokens
        .token(index)
        .expect("source token index must resolve")
}

fn find_token_index(tokens: &SourceTokens, predicate: impl Fn(TokenRef<'_>) -> bool) -> usize {
    token_refs(tokens)
        .position(predicate)
        .expect("expected token to be present")
}

fn span_byte_range(span: LocalSpan) -> (u32, u32) {
    let resolver = ExtendedSpanBuilder::new();
    let resolved = span.resolve_with(resolver.resolver());
    (resolved.start(), resolved.end())
}

fn token_byte_range(token: TokenRef<'_>) -> (u32, u32) {
    span_byte_range(token.span())
}

fn first_diagnostic_view(diagnostics: &CompactDiagnosticBagForTest) -> DiagnosticView<'_> {
    diagnostics
        .first()
        .expect("the diagnostic bag contains one record")
}

fn diagnostic_byte_range(diagnostics: &CompactDiagnosticBagForTest) -> (u32, u32) {
    let span = match first_diagnostic_view(diagnostics).primary_site() {
        SiteRef::Local(span) | SiteRef::Foreign { span, .. } => span,
        SiteRef::Absent => panic!("tokenizer diagnostics should retain an authored source span"),
    };
    span_byte_range(span.local())
}

fn assert_lexical_diagnostic_message(
    diagnostic: DiagnosticView<'_>,
    string_table: &StringTable,
    message: &str,
) {
    let context = DiagnosticRenderContext::new(string_table);
    assert_eq!(format_guidance_view(diagnostic, context), [message]);
    assert_eq!(
        format_terse_diagnostic_view(diagnostic, context),
        format!("E|{}|||{message}", diagnostic.descriptor().code),
    );
}

fn assert_invalid_number_literal(
    diagnostics: &CompactDiagnosticBagForTest,
    string_table: &StringTable,
    expected_literal: &str,
    expected_reason: NumberLiteralErrorReason,
) {
    let facts = first_diagnostic_view(diagnostics)
        .family_view::<InvalidNumberLiteralView>()
        .expect("the diagnostic is an invalid number literal");
    assert_eq!(string_table.resolve(facts.literal_text), expected_literal);
    assert_eq!(
        facts.code.to_reason(facts.scalar, facts.scale),
        Some(expected_reason),
    );
}

fn assert_common_syntax_mistake(
    diagnostics: &CompactDiagnosticBagForTest,
    expected_reason: CommonSyntaxMistakeReason,
) {
    let facts = first_diagnostic_view(diagnostics)
        .family_view::<token_lexical::CommonSyntaxMistakeView>()
        .expect("the diagnostic is a common syntax mistake");
    assert_eq!(
        facts
            .reason
            .to_reason(facts.keyword, facts.spacing_error, facts.choice_gap),
        Some(expected_reason),
    );
}

fn assert_symbolic_spacing(
    diagnostics: &CompactDiagnosticBagForTest,
    construct: SymbolicSpacingConstruct,
    missing: MissingWhitespace,
) {
    let facts = first_diagnostic_view(diagnostics)
        .family_view::<token_lexical::CommonSyntaxMistakeView>()
        .expect("the diagnostic is a common syntax mistake");
    assert_eq!(
        facts.reason,
        CommonSyntaxMistakeCode::InvalidSymbolicSpacing,
    );
    assert_eq!(
        facts.spacing_error,
        Some(SymbolicSpacingError { construct, missing }),
        "symbolic spacing construct or missing side mismatch",
    );
}

fn numeric_literal_signs(lexed: &LexedSource) -> Vec<NumericLiteralSign> {
    token_refs(lexed.tokens.as_ref())
        .filter(|&token| token.tag() == TokenTag::NUMERIC_LITERAL)
        .map(|token| {
            token
                .numeric_literal()
                .expect("numeric token payload must resolve")
                .expect("numeric token must carry a literal")
                .sign
        })
        .collect()
}

fn collect_literal_texts(lexed: &LexedSource, string_table: &StringTable) -> Vec<String> {
    token_refs(lexed.tokens.as_ref())
        .filter(|&token| {
            matches!(
                token.tag(),
                TokenTag::STRING_SLICE_LITERAL | TokenTag::RAW_STRING_LITERAL
            )
        })
        .map(|token| {
            string_table
                .resolve(token.string_id().expect("string token must carry a handle"))
                .to_owned()
        })
        .collect()
}

#[test]
fn normalizes_regular_string_newlines_from_crlf_and_bare_cr() {
    let (file_tokens, string_table) = tokenize_source("value = \"line1\r\nline2\rline3\"\n");
    let texts = collect_literal_texts(&file_tokens, &string_table);
    let string_literal = texts
        .first()
        .expect("expected one regular string literal to be tokenized");

    assert_eq!(string_literal, "line1\nline2\nline3");
    assert!(
        !string_literal.contains('\r'),
        "regular string literals should not retain carriage returns"
    );
}

#[test]
fn normalizes_raw_string_newlines_from_crlf_and_bare_cr() {
    let (file_tokens, string_table) = tokenize_source("`line1\r\nline2\rline3`");
    let texts = collect_literal_texts(&file_tokens, &string_table);
    let raw_literal = texts
        .first()
        .expect("expected one raw string literal to be tokenized");

    assert_eq!(raw_literal, "line1\nline2\nline3");
    assert!(
        !raw_literal.contains('\r'),
        "raw string literals should not retain carriage returns"
    );
}

#[test]
fn normalizes_template_body_newlines_from_crlf_and_bare_cr() {
    let (file_tokens, string_table) = tokenize_source("[:line1\r\nline2\rline3]");
    let texts = collect_literal_texts(&file_tokens, &string_table);
    let body_literal = texts
        .first()
        .expect("expected one template-body string literal to be tokenized");

    assert_eq!(body_literal, "line1\nline2\nline3");
    assert!(
        !body_literal.contains('\r'),
        "template body literals should not retain carriage returns"
    );
}

#[test]
fn normal_template_body_preserves_backslash_as_literal_text() {
    let (file_tokens, string_table) = tokenize_source(r#"[: \ ]"#);
    let texts = collect_literal_texts(&file_tokens, &string_table);

    assert_eq!(texts, vec![" \\ "]);
}

#[test]
fn normal_template_body_preserves_backslash_followed_by_n_as_literal_text() {
    let (file_tokens, string_table) = tokenize_source("[:\\n]");
    let texts = collect_literal_texts(&file_tokens, &string_table);
    assert_eq!(texts, vec!["\\n"]);
}

#[test]
fn normal_template_body_does_not_escape_opening_square_bracket() {
    let (file_tokens, string_table) = tokenize_source("[:\\[]");
    let texts = collect_literal_texts(&file_tokens, &string_table);

    assert_eq!(texts, vec!["\\"]);
}

#[test]
fn normal_template_body_preserves_backtick_as_literal_text() {
    let (file_tokens, string_table) = tokenize_source("[:` ]");
    let texts = collect_literal_texts(&file_tokens, &string_table);

    assert_eq!(texts, vec!["` "]);
}

fn assert_invalid_string_escape(source: &str, expected_reason: InvalidStringEscapeReason) {
    let (diagnostics, _string_table) = tokenize_source_error(source);
    let expected_span_width = match expected_reason {
        InvalidStringEscapeReason::UnsupportedEscape { .. } => 2,
        InvalidStringEscapeReason::PhysicalNewline
        | InvalidStringEscapeReason::TrailingBackslash => 1,
    };

    let diagnostic = first_diagnostic_view(&diagnostics);
    assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0034");
    let (start, end) = diagnostic_byte_range(&diagnostics);
    assert_eq!(end - start, expected_span_width);
    let facts = diagnostic
        .family_view::<InvalidStringEscapeView>()
        .expect("the diagnostic is an invalid string escape");
    assert_eq!(facts.reason.to_reason(facts.escaped), expected_reason);
}

#[test]
fn quoted_string_decodes_carriage_return_escape() {
    // The integration case `print_special_chars` owns the other accepted escapes.
    let (file_tokens, string_table) = tokenize_source(r#"value = "a\rb""#);
    let texts = collect_literal_texts(&file_tokens, &string_table);

    assert_eq!(texts, vec!["a\rb"]);
}

#[test]
fn quoted_string_rejects_unsupported_letter_escape() {
    assert_invalid_string_escape(
        r#"value = "a\qb""#,
        InvalidStringEscapeReason::UnsupportedEscape { escaped: 'q' },
    );
}

#[test]
fn quoted_string_rejects_unsupported_digit_escape() {
    assert_invalid_string_escape(
        r#"value = "a\0b""#,
        InvalidStringEscapeReason::UnsupportedEscape { escaped: '0' },
    );
}

#[test]
fn quoted_string_rejects_trailing_backslash() {
    // A backslash at end of source never receives an escaped character.
    assert_invalid_string_escape(
        r###"value = "ab\"###,
        InvalidStringEscapeReason::TrailingBackslash,
    );
}

#[test]
fn quoted_string_without_a_trailing_backslash_stays_unterminated() {
    let (diagnostic, _string_table) = tokenize_source_error("value = \"ab");

    assert_eq!(
        first_diagnostic_view(&diagnostic).descriptor().code,
        "MOTH-SYNTAX-0006",
    );
}

#[test]
fn quoted_string_rejects_lf_physical_newline_continuation() {
    // A backslash before a physical line feed is a line-continuation attempt.
    assert_invalid_string_escape(
        "value = \"ab\\\ncd\"",
        InvalidStringEscapeReason::PhysicalNewline,
    );
}

#[test]
fn quoted_string_rejects_crlf_physical_newline_continuation() {
    // LF and CRLF continuation are the same typed source mistake.
    assert_invalid_string_escape(
        "value = \"ab\\\r\ncd\"",
        InvalidStringEscapeReason::PhysicalNewline,
    );
}

#[test]
fn raw_string_preserves_backslashes_and_newlines_without_escape_decoding() {
    // Raw backtick strings keep backslashes literal and physical newlines normalized to LF,
    // without any escape decoding or invalid-escape diagnostics.
    let (file_tokens, string_table) = tokenize_source("`a\\nb\\qc\nd`");
    let texts = collect_literal_texts(&file_tokens, &string_table);

    assert_eq!(texts, vec!["a\\nb\\qc\nd"]);
}

#[test]
fn moth_template_entry_body_rejects_unescaped_outer_template_close() {
    let source = "]";
    let (diagnostics, string_table) = tokenize_moth_template_error(source);

    let diagnostic = first_diagnostic_view(&diagnostics);
    assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0032");
    let facts = diagnostic
        .family_view::<UnescapedImplicitTemplateCloseView>()
        .expect("the diagnostic is an unescaped implicit template close");
    assert_eq!(facts.source_kind, SourceFileKind::MothTemplate);
    let (start, end) = diagnostic_byte_range(&diagnostics);
    assert_eq!(
        source.get(start as usize..end as usize),
        Some("]"),
        "unescaped template close should retain its authored byte",
    );

    let guidance =
        format_guidance_view(diagnostic, DiagnosticRenderContext::new(&string_table)).join("\n");
    assert!(guidance.contains("Moth template `.mtf` source"));
    assert!(guidance.contains(r#"["]"]"#));
}

#[test]
fn moth_template_entry_body_preserves_backslash_as_literal_text() {
    let (file_tokens, string_table) = tokenize_moth_template_source("\\n");
    let texts = collect_literal_texts(&file_tokens, &string_table);

    assert_eq!(texts, vec!["\\n"]);
}

#[test]
fn moth_template_entry_body_allows_nested_template_close() {
    let (file_tokens, string_table) = tokenize_moth_template_source("before [:inner] after");
    let template_closes = token_refs(file_tokens.tokens.as_ref())
        .filter(|token| token.tag() == TokenTag::TEMPLATE_CLOSE)
        .count();
    let texts = collect_literal_texts(&file_tokens, &string_table);

    assert_eq!(template_closes, 1);
    assert_eq!(texts, vec!["before ", "inner", " after"]);
}

#[test]
fn moth_template_entry_body_keeps_double_dash_as_text() {
    let (file_tokens, string_table) = tokenize_moth_template_source("alpha -- still text\nbeta");
    let texts = collect_literal_texts(&file_tokens, &string_table);

    assert_eq!(texts, vec!["alpha -- still text\nbeta"]);
}

#[test]
fn normalizes_code_template_body_newlines_from_crlf_and_bare_cr() {
    let (file_tokens, string_table) =
        tokenize_source("[$code:\r\nalpha\nline\rbravo\r\ncharlie\r\ndelta\r]");
    let texts = collect_literal_texts(&file_tokens, &string_table);
    let body_literal = texts
        .iter()
        .find(|text| text.contains("alpha"))
        .expect("expected code template body literal");

    assert!(
        body_literal.contains("alpha\nline\nbravo\ncharlie\ndelta\n"),
        "code template body should normalize mixed newline sequences to LF"
    );
    assert!(
        !body_literal.contains('\r'),
        "code template body literals should not retain carriage returns"
    );
}

#[test]
fn tokenizes_double_slash_as_integer_division_operator() {
    let (file_tokens, _string_table) = tokenize_source("value = 5 // 2\n");
    let tokens = file_tokens.tokens.as_ref();

    assert!(
        token_refs(tokens).any(|token| token.tag() == TokenTag::INT_DIVIDE),
        "expected '//' to tokenize as IntDivide"
    );
    assert!(
        !token_refs(tokens).any(|token| token.tag() == TokenTag::DIVIDE_ASSIGN),
        "integer division token should not be confused with '/='"
    );
}

#[test]
fn tokenizes_double_slash_equals_as_integer_division_assignment_operator() {
    let (file_tokens, _string_table) = tokenize_source("value ~= 10\nvalue //= 3\n");
    assert!(
        token_refs(file_tokens.tokens.as_ref())
            .any(|token| token.tag() == TokenTag::INT_DIVIDE_ASSIGN),
        "expected '//=' to tokenize as IntDivideAssign"
    );
}

#[test]
fn rejects_uppercase_exponent_marker() {
    let (error, string_table) = tokenize_source_error("value = 1E2\n");

    assert_invalid_number_literal(
        &error,
        &string_table,
        "1E2",
        NumberLiteralErrorReason::UppercaseExponentMarker,
    );
}

#[test]
fn rejects_missing_exponent_digits() {
    for (source, expected_literal) in [
        ("value = 1e\n", "1e"),
        ("value = 1e+\n", "1e+"),
        ("value = 1e-\n", "1e-"),
    ] {
        let (error, string_table) = tokenize_source_error(source);

        assert_invalid_number_literal(
            &error,
            &string_table,
            expected_literal,
            NumberLiteralErrorReason::MissingExponentDigits,
        );
    }
}

#[test]
fn rejects_multiple_decimal_points_in_numeric_literal() {
    for (source, prefix, dot) in [
        ("value = 1.2.3\n", "1.2", 11),
        ("value = 1.2.", "1.2", 11),
        ("value = -1_000.2.3\n", "-1_000.2", 16),
    ] {
        let (diagnostics, string_table) = tokenize_source_error(source);
        assert_eq!(diagnostics.len(), 1, "{source:?}");
        assert_eq!(
            diagnostic_byte_range(&diagnostics),
            (dot, dot + 1),
            "{source:?}"
        );
        assert_invalid_number_literal(
            &diagnostics,
            &string_table,
            prefix,
            NumberLiteralErrorReason::MultipleDecimalPoints,
        );

        let diagnostic = first_diagnostic_view(&diagnostics);
        assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0008");
        assert_eq!(
            diagnostic.reason_key(),
            Some("invalid_number_literal.multiple_decimal_points"),
        );
        assert_lexical_diagnostic_message(
            diagnostic,
            &string_table,
            &format!("Unexpected second decimal point after '{prefix}'."),
        );
    }
}

#[test]
fn rejects_non_ascii_numeric_leads_as_invalid_characters() {
    for (source, expected_character) in [
        ("٣ = 2\n", '٣'),
        ("b = ½\n", '½'),
        ("value = -٣\n", '٣'),
        ("value = -½\n", '½'),
    ] {
        let (diagnostics, _string_table) = tokenize_source_error(source);
        let diagnostic = first_diagnostic_view(&diagnostics);
        assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0007");
        assert_eq!(
            diagnostic
                .family_view::<InvalidCharacterView>()
                .expect("the diagnostic is an invalid character")
                .character,
            expected_character,
        );
    }
}

#[test]
fn tokenizes_decimal_and_lowercase_exponent_literals() {
    let (file_tokens, string_table) = tokenize_source("value = 1.2 1e2 1e6 1e-6 1e+6 1.0e+21\n");
    let numeric_texts: Vec<String> = token_refs(file_tokens.tokens.as_ref())
        .filter_map(numeric_payload)
        .map(|token| string_table.resolve(token.normalized_text).to_owned())
        .collect();

    assert_eq!(
        numeric_texts,
        vec!["1.2", "1e2", "1e6", "1e-6", "1e+6", "1.0e+21"],
        "decimal and lowercase exponent literals should keep their normalized text"
    );
}

#[test]
fn tokenizes_signed_numeric_literals() {
    let (file_tokens, string_table) = tokenize_source("value = [-1, -1.5, -1e6]\n");
    let numeric_texts: Vec<String> = token_refs(file_tokens.tokens.as_ref())
        .filter_map(numeric_payload)
        .map(|token| string_table.resolve(token.normalized_text).to_owned())
        .collect();

    assert_eq!(
        numeric_literal_signs(&file_tokens),
        vec![
            NumericLiteralSign::Negative,
            NumericLiteralSign::Negative,
            NumericLiteralSign::Negative
        ]
    );
    assert_eq!(numeric_texts, vec!["1", "1.5", "1e6"]);
}

#[test]
fn preserves_signed_numeric_literal_after_binary_operator() {
    let (file_tokens, _string_table) = tokenize_source("value = count * -1\n");
    let tokens = file_tokens.tokens.as_ref();

    assert!(
        token_refs(tokens).any(|token| {
            numeric_payload(token)
                .is_some_and(|numeric| numeric.sign == NumericLiteralSign::Negative)
        }),
        "`-1` after a spaced binary operator should remain one signed numeric token"
    );
    assert!(
        !token_refs(tokens).any(|token| token.tag() == TokenTag::NEGATIVE),
        "signed numeric literals should not also emit a unary Negative token"
    );
}

#[test]
fn signed_case_patterns_preserve_line_continuations_and_exact_spans() {
    let source = concat!(
        "if score {\r\n",
        "    case 0: résultat = score -- précédent\r\n",
        "        is 0\r\n",
        "    case -1: record(résultat)\r\n",
        "    case -2 if allowed(\r\n",
        "        value = résultat, marker = \"=>\"\r\n",
        "    ): record(false)\r\n",
        "}\r\n",
    );
    let (lexed, strings) = tokenize_source(source);
    let tokens = &lexed.tokens;

    let is_index = find_token_index(tokens, |token| token.tag() == TokenTag::IS);
    assert_eq!(token_at(tokens, is_index - 1).tag(), TokenTag::NEWLINE);
    assert!(token_string_is(
        token_at(tokens, is_index - 2),
        &strings,
        "score"
    ));

    let patterns: Vec<_> = token_refs(tokens)
        .filter(|token| token.tag() == TokenTag::CASE)
        .skip(1)
        .map(|arm| token_at(tokens, arm.index().index() + 1))
        .collect();
    assert_eq!(patterns.len(), 2);
    for (pattern, spelling, after_pattern) in [
        (patterns[0], "-1", TokenTag::COLON),
        (patterns[1], "-2", TokenTag::IF),
    ] {
        let numeric = numeric_payload(pattern).expect("case pattern should be one numeric token");
        assert_eq!(numeric.sign, NumericLiteralSign::Negative);
        assert_eq!(strings.resolve(numeric.source_text), spelling);
        let (start, end) = token_byte_range(pattern);
        assert_eq!(&source[start as usize..end as usize], spelling);
        assert_eq!(
            token_at(tokens, pattern.index().index() + 1).tag(),
            after_pattern
        );
    }
}

#[test]
fn malformed_case_keeps_the_next_arm_available_for_recovery() {
    let source = "if score {\r\n    case -1 -- missing colon après é\r\n    case 0: record()\r\n}";
    let (lexed, strings) = tokenize_source(source);
    let tokens = &lexed.tokens;
    let first_case = find_token_index(tokens, |token| token.tag() == TokenTag::CASE);
    let negative = numeric_payload(token_at(tokens, first_case + 1))
        .expect("a case with no colon still begins with a signed numeric pattern");
    assert_eq!(negative.sign, NumericLiteralSign::Negative);
    assert_eq!(strings.resolve(negative.source_text), "-1");
    assert_eq!(token_at(tokens, first_case + 2).tag(), TokenTag::NEWLINE);

    let next_case = token_at(tokens, first_case + 3);
    assert_eq!(next_case.tag(), TokenTag::CASE);
    let expected_start = source.rfind("case").expect("second case spelling") as u32;
    assert_eq!(
        token_byte_range(next_case),
        (expected_start, expected_start + 4)
    );
    assert_eq!(token_at(tokens, first_case + 5).tag(), TokenTag::COLON);
}

#[test]
fn tokenizes_attached_unary_negation_for_non_numeric_operands() {
    let (file_tokens, _string_table) = tokenize_source("value = -count\nother = total * -count\n");

    let negative_count = token_refs(file_tokens.tokens.as_ref())
        .filter(|token| token.tag() == TokenTag::NEGATIVE)
        .count();
    assert_eq!(negative_count, 2);
}

#[test]
fn rejects_unary_plus() {
    for source in ["value = +1\n", "value = +count\n"] {
        let (diagnostic, _string_table) = tokenize_source_error(source);
        assert_common_syntax_mistake(&diagnostic, CommonSyntaxMistakeReason::UnsupportedUnaryPlus);
    }
}

#[test]
fn rejects_unary_negation_with_whitespace() {
    for source in ["value = - 1\n", "value = - count\n"] {
        let (diagnostic, _string_table) = tokenize_source_error(source);
        assert_common_syntax_mistake(
            &diagnostic,
            CommonSyntaxMistakeReason::InvalidUnaryNegationSpacing,
        );
    }
}

#[test]
fn reports_reserved_keyword_name_before_spaced_binary_minus() {
    for (source, keyword) in [
        ("value = if ok then 0 else by - 1\n", "by"),
        ("value = left - by - right\n", "by"),
        ("value = (by - 1)\n", "by"),
        ("return by - 1\n", "by"),
        ("value = pair(by - 1)\n", "by"),
    ] {
        let (diagnostic, string_table) = tokenize_source_error(source);
        let view = first_diagnostic_view(&diagnostic);
        assert_eq!(
            view.descriptor().code,
            "MOTH-RULE-0039",
            "{source}: a reserved word before a spaced minus must be a name collision",
        );
        let facts = view
            .family_view::<ReservedNameCollisionView>()
            .expect("the diagnostic is a reserved name collision");
        assert_eq!(string_table.resolve(facts.name), keyword);
        assert_eq!(facts.reserved_by, ReservedNameOwner::Keyword);
        let keyword_start = source.find(keyword).expect("keyword must occur") as u32;
        assert_eq!(
            diagnostic_byte_range(&diagnostic),
            (keyword_start, keyword_start + keyword.len() as u32),
            "{source}: the collision must point at the keyword, not the minus",
        );
    }
}

#[test]
fn classifies_assignment_name_before_spaced_minus_as_binary() {
    // `value = by - 1` names a reserved word before a binary minus. Tokenization continues so
    // the AST can report the collision after any earlier declaration is diagnosed.
    let (file_tokens, _string_table) = tokenize_source("value = by - 1\n");
    let tags: Vec<TokenTag> = token_refs(file_tokens.tokens.as_ref())
        .map(|token| token.tag())
        .collect();
    let by_index = tags
        .iter()
        .position(|tag| *tag == TokenTag::BY)
        .expect("the reserved word must remain a keyword token");
    assert_eq!(
        tags.get(by_index + 1),
        Some(&TokenTag::SUBTRACT),
        "the spaced minus after an assignment-position name must be binary",
    );
    assert_eq!(
        tags.iter()
            .filter(|tag| **tag == TokenTag::SUBTRACT)
            .count(),
        1,
    );
}

#[test]
fn keeps_unary_negation_spacing_after_operand_introducing_keywords() {
    // The keyword itself introduces the operand, so the minus stays a unary spacing mistake.
    for source in [
        "loop 0 to 10 by - 1 {}\n",
        "loop items by - 1 {}\n",
        "loop 0 through - 1 {}\n",
        "if score {\ncase - 1: record()\n}\n",
        "if {\nwhen - 1 >> writer: record()\n}\n",
        "value = if ok then - 1 else 0\n",
        "value = if ok then not - 1 else 0\n",
        "value = if - 1 then 0 else 0\n",
        "value = not - 1\n",
        "value = copy - 1\n",
        "value = - 1\n",
        "value = base + copy - delta\n",
        "value = base + cast - delta\n",
    ] {
        let (diagnostic, _string_table) = tokenize_source_error(source);
        assert_common_syntax_mistake(
            &diagnostic,
            CommonSyntaxMistakeReason::InvalidUnaryNegationSpacing,
        );
    }
}

#[test]
fn retains_binary_minus_spacing_across_lines() {
    for source in [
        "value = a\n-1 -- fake =>\n",
        "value = a\n-1 \"fake =>\"\n",
        "value = a\n-1 if \"fake =>\"\n",
    ] {
        let (diagnostic, _string_table) = tokenize_source_error(source);
        assert_symbolic_spacing(
            &diagnostic,
            SymbolicSpacingConstruct::BinaryOperator {
                operator: DiagnosticOperator::Subtract,
            },
            MissingWhitespace::After,
        );
    }
}

#[test]
fn rejects_binary_operator_spacing() {
    for (source, operator, missing) in [
        (
            "value = a+b\n",
            DiagnosticOperator::Add,
            MissingWhitespace::Both,
        ),
        (
            "value = a-1\n",
            DiagnosticOperator::Subtract,
            MissingWhitespace::Both,
        ),
        (
            "value = a -1\n",
            DiagnosticOperator::Subtract,
            MissingWhitespace::After,
        ),
        (
            "value = a- 1\n",
            DiagnosticOperator::Subtract,
            MissingWhitespace::Before,
        ),
        (
            "value = a\n-1\n",
            DiagnosticOperator::Subtract,
            MissingWhitespace::After,
        ),
        (
            "value = a*-1\n",
            DiagnosticOperator::Multiply,
            MissingWhitespace::Both,
        ),
        (
            "value = a //b\n",
            DiagnosticOperator::IntDivide,
            MissingWhitespace::After,
        ),
        (
            "value = a<b\n",
            DiagnosticOperator::LessThan,
            MissingWhitespace::Both,
        ),
        (
            "value = a<B\n",
            DiagnosticOperator::LessThan,
            MissingWhitespace::Both,
        ),
        (
            "value = a>(b)\n",
            DiagnosticOperator::GreaterThan,
            MissingWhitespace::Both,
        ),
        (
            "value = a<(b)\n",
            DiagnosticOperator::LessThan,
            MissingWhitespace::Both,
        ),
        (
            "value = identity<I32>(42)\n",
            DiagnosticOperator::LessThan,
            MissingWhitespace::Both,
        ),
        (
            "value = a>=b\n",
            DiagnosticOperator::GreaterThanOrEqual,
            MissingWhitespace::Both,
        ),
    ] {
        let (diagnostic, _string_table) = tokenize_source_error(source);
        assert_symbolic_spacing(
            &diagnostic,
            SymbolicSpacingConstruct::BinaryOperator { operator },
            missing,
        );
    }
}

/// Compound symbolic assignments (`+=`, `-=`, `*=`, `/=`, `//=`, `%=`, `^=`)
/// must enforce the same spacing rule as ordinary symbolic binary operators.
#[test]
fn accepts_valid_compound_assignment_spacing() {
    for source in [
        "count += 1\n",
        "count -= 1\n",
        "count *= 2\n",
        "count //= 3\n",
        "count /= 4\n",
        "count %= 5\n",
        "count ^= 2\n",
        "count ~= 1\n",
    ] {
        let (file_tokens, _string_table) = tokenize_source(source);
        assert!(
            token_refs(file_tokens.tokens.as_ref()).any(|token| {
                matches!(
                    token.tag(),
                    TokenTag::ADD_ASSIGN
                        | TokenTag::SUBTRACT_ASSIGN
                        | TokenTag::MULTIPLY_ASSIGN
                        | TokenTag::DIVIDE_ASSIGN
                        | TokenTag::INT_DIVIDE_ASSIGN
                        | TokenTag::MODULUS_ASSIGN
                        | TokenTag::EXPONENT_ASSIGN
                        | TokenTag::MUTABLE
                )
            }),
            "expected a compound assignment or mutable token in: {source}"
        );
    }
}

/// Every compound assignment token is covered at least once across the three
/// missing-side branches: both, after and before.
#[test]
fn rejects_compound_assignment_missing_all_spacing() {
    for (source, operator) in [
        ("count+=1\n", DiagnosticCompoundAssignmentOperator::Add),
        ("count-=1\n", DiagnosticCompoundAssignmentOperator::Subtract),
        ("count*=2\n", DiagnosticCompoundAssignmentOperator::Multiply),
        ("count/=4\n", DiagnosticCompoundAssignmentOperator::Divide),
        (
            "count//=3\n",
            DiagnosticCompoundAssignmentOperator::IntDivide,
        ),
        ("count%=5\n", DiagnosticCompoundAssignmentOperator::Modulus),
        ("count^=2\n", DiagnosticCompoundAssignmentOperator::Exponent),
    ] {
        let (diagnostic, _string_table) = tokenize_source_error(source);
        assert_symbolic_spacing(
            &diagnostic,
            SymbolicSpacingConstruct::CompoundAssignment { operator },
            MissingWhitespace::Both,
        );
    }
}

/// Compound assignments with left spacing but missing right spacing remain covered for
/// operators not owned by the `compound_assignment_spacing_rejected` case.
#[test]
fn rejects_compound_assignment_missing_right_spacing_for_other_operators() {
    for (source, operator) in [
        (
            "count -=1\n",
            DiagnosticCompoundAssignmentOperator::Subtract,
        ),
        (
            "count *=2\n",
            DiagnosticCompoundAssignmentOperator::Multiply,
        ),
        ("count /=4\n", DiagnosticCompoundAssignmentOperator::Divide),
        (
            "count //=3\n",
            DiagnosticCompoundAssignmentOperator::IntDivide,
        ),
        ("count %=5\n", DiagnosticCompoundAssignmentOperator::Modulus),
        (
            "count ^=2\n",
            DiagnosticCompoundAssignmentOperator::Exponent,
        ),
    ] {
        let (diagnostic, _string_table) = tokenize_source_error(source);
        assert_symbolic_spacing(
            &diagnostic,
            SymbolicSpacingConstruct::CompoundAssignment { operator },
            MissingWhitespace::After,
        );
    }
}

/// Compound assignments with right spacing but missing left spacing (`count+= 1`) must fail.
#[test]
fn rejects_compound_assignment_missing_left_spacing() {
    for (source, operator) in [
        ("count+= 1\n", DiagnosticCompoundAssignmentOperator::Add),
        (
            "count-= 1\n",
            DiagnosticCompoundAssignmentOperator::Subtract,
        ),
        (
            "count*= 2\n",
            DiagnosticCompoundAssignmentOperator::Multiply,
        ),
        ("count/= 4\n", DiagnosticCompoundAssignmentOperator::Divide),
        (
            "count//= 3\n",
            DiagnosticCompoundAssignmentOperator::IntDivide,
        ),
        ("count%= 5\n", DiagnosticCompoundAssignmentOperator::Modulus),
        (
            "count^= 2\n",
            DiagnosticCompoundAssignmentOperator::Exponent,
        ),
    ] {
        let (diagnostic, _string_table) = tokenize_source_error(source);
        assert_symbolic_spacing(
            &diagnostic,
            SymbolicSpacingConstruct::CompoundAssignment { operator },
            MissingWhitespace::Before,
        );
    }
}

/// Plain assignment `=` requires whitespace on both sides.
#[test]
fn rejects_assignment_spacing() {
    for (source, missing) in [
        ("count=1\n", MissingWhitespace::Both),
        ("count =1\n", MissingWhitespace::After),
        ("count= 1\n", MissingWhitespace::Before),
        ("x Char='a'", MissingWhitespace::Both),
        ("x I32=1", MissingWhitespace::Both),
        ("x Char= 'a'", MissingWhitespace::Before),
        ("x Char ='a'", MissingWhitespace::After),
        ("x #I32= 1", MissingWhitespace::Before),
        ("x ~Bool =true", MissingWhitespace::After),
        ("x I32 =-1", MissingWhitespace::After),
        ("x I32 =::Item", MissingWhitespace::After),
        ("f {x I32=-> I32: }", MissingWhitespace::Before),
        ("c = 'é'\r\nx I32=\n1", MissingWhitespace::Before),
    ] {
        let (diagnostic, _string_table) = tokenize_source_error(source);
        assert_symbolic_spacing(&diagnostic, SymbolicSpacingConstruct::Assignment, missing);
        let start = source.rfind('=').expect("assignment in source") as u32;
        assert_eq!(
            diagnostic_byte_range(&diagnostic),
            (start, start + 1),
            "{source}"
        );
    }
}

#[test]
fn assignment_spacing_accepts_scalar_annotations_and_adjacent_binding_markers() {
    for (source, predecessor) in [
        ("x Char = 'a'", TokenTag::DATATYPE_CHAR),
        ("x I32 = 1", TokenTag::DATATYPE_I32),
        ("x #= 1", TokenTag::HASH),
        ("x ~= 1", TokenTag::MUTABLE),
    ] {
        let (lexed, _) = tokenize_source(source);
        let tokens = lexed.tokens.as_ref();
        let assign = find_token_index(tokens, |token| token.tag() == TokenTag::ASSIGN);
        let previous = token_at(tokens, assign - 1);
        assert_eq!(previous.tag(), predecessor, "{source}");
        assert_eq!(
            previous.shape().binding_marker_is_attached(),
            matches!(predecessor, TokenTag::HASH | TokenTag::MUTABLE),
            "{source}"
        );
    }
}

/// `~=` is tokenized as `Mutable` + `Assign` and must enforce outer whitespace.
/// The tokenizer inspects the complete adjacent marker before reporting either outer side.
#[test]
fn rejects_mutable_declaration_spacing() {
    for (source, missing) in [
        ("count~= 1\n", MissingWhitespace::Before),
        ("count ~=1\n", MissingWhitespace::After),
        ("count~=1\n", MissingWhitespace::Both),
    ] {
        let (diagnostic, _string_table) = tokenize_source_error(source);
        assert_symbolic_spacing(
            &diagnostic,
            SymbolicSpacingConstruct::MutableDeclaration,
            missing,
        );
    }
}

/// Internal whitespace inside the mutable marker pair (`name ~ = value`) is not a
/// tokenizer spacing error. The tokenizer accepts it and the declaration parser
/// owns the `InvalidMutableBindingSpacing` rejection.
#[test]
fn internal_mutable_marker_whitespace_does_not_trigger_symbolic_spacing() {
    for source in ["value ~ = 42\n", "value ~ =42\n"] {
        let (file_tokens, _string_table) = tokenize_source(source);
        assert!(
            token_refs(file_tokens.tokens.as_ref()).any(|token| token.tag() == TokenTag::MUTABLE),
            "expected a Mutable token in `{source}`"
        );
    }
}

/// Numeric tokens preserve both `source_text` and `normalized_text`.
///
/// WHAT: verifies that authored source text (with separators and attached sign)
///       is stored alongside normalized text for diagnostics and materialization.
/// WHY: diagnostics should report what the author typed; materialization should
///      use separator-free, lowercase text.
#[test]
fn numeric_token_preserves_source_and_normalized_text() {
    for (source, expected_source, expected_normalized) in [
        ("value = 1_000.50e-10\n", "1_000.50e-10", "1000.50e-10"),
        ("value = -1_000\n", "-1_000", "1000"),
        ("value = -1.0e+21\n", "-1.0e+21", "1.0e+21"),
    ] {
        let (file_tokens, string_table) = tokenize_source(source);
        let numeric_token = token_refs(file_tokens.tokens.as_ref())
            .find_map(numeric_payload)
            .expect("expected a numeric literal token");

        let resolved_source = string_table.resolve(numeric_token.source_text);
        let resolved_normalized = string_table.resolve(numeric_token.normalized_text);

        assert_eq!(
            resolved_source, expected_source,
            "source_text mismatch for: {source}"
        );
        assert_eq!(
            resolved_normalized, expected_normalized,
            "normalized_text mismatch for: {source}"
        );
    }
}

/// Signed numeric tokens store the attached sign in `source_text` but
/// `normalized_text` remains unsigned.
#[test]
fn signed_numeric_token_source_text_includes_sign() {
    let (file_tokens, string_table) = tokenize_source("value = -42\n");
    let numeric_token = token_refs(file_tokens.tokens.as_ref())
        .find_map(numeric_payload)
        .expect("expected a numeric literal token");

    assert_eq!(numeric_token.sign, NumericLiteralSign::Negative);
    assert_eq!(string_table.resolve(numeric_token.source_text), "-42");
    assert_eq!(string_table.resolve(numeric_token.normalized_text), "42");
}

/// Out-of-range literal with separators is accepted by the tokenizer
/// and the source_text preserves the authored form for the materialization
/// diagnostic.
#[test]
fn out_of_range_literal_with_separators_preserves_authored_text() {
    let (file_tokens, string_table) = tokenize_source("value = 9_999_999_999\n");

    let numeric_token = token_refs(file_tokens.tokens.as_ref())
        .find_map(numeric_payload)
        .expect("expected a numeric literal token");

    // The tokenizer accepts it; source_text preserves separators for later
    // materialization diagnostics.
    assert_eq!(
        string_table.resolve(numeric_token.source_text),
        "9_999_999_999"
    );
    assert_eq!(
        string_table.resolve(numeric_token.normalized_text),
        "9999999999"
    );
}

/// Diagnostic for an uppercase exponent on a negative signed literal
/// preserves the full authored text including the sign.
#[test]
fn uppercase_exponent_on_signed_literal_preserves_authored_text() {
    let (error, string_table) = tokenize_source_error("value = -1E6\n");

    assert_invalid_number_literal(
        &error,
        &string_table,
        "-1E6",
        NumberLiteralErrorReason::UppercaseExponentMarker,
    );
}

#[test]
fn tokenizer_does_not_steal_parser_owned_punctuation_diagnostics() {
    tokenize_source(r#"scores = ["Priya" ->]"#);
}

#[test]
fn legacy_arm_arrow_is_not_code_punctuation_but_remains_literal_text() {
    let source = "if état {\n    case 1 => record()\n}\n";
    let (diagnostic, _) = tokenize_source_error(source);
    assert_symbolic_spacing(
        &diagnostic,
        SymbolicSpacingConstruct::Assignment,
        MissingWhitespace::After,
    );
    let (start, end) = diagnostic_byte_range(&diagnostic);
    assert_eq!(&source[start as usize..end as usize], "=");
    assert_eq!(start as usize, source.find("=>").expect("authored arrow"));

    let (lexed, strings) = tokenize_source("[:case Ready: {ok}; =>]");
    assert_eq!(
        collect_literal_texts(&lexed, &strings),
        ["case Ready: {ok}; =>"]
    );
}

#[test]
fn tokenizes_reserved_trait_keywords_as_reserved_tokens() {
    let (file_tokens, _string_table) = tokenize_source("must This\n");
    let tokens = file_tokens.tokens.as_ref();

    assert_eq!(token_at(tokens, 0).tag(), TokenTag::MODULE_START);
    assert_eq!(token_at(tokens, 1).tag(), TokenTag::MUST);
    assert_eq!(token_at(tokens, 2).tag(), TokenTag::TRAIT_THIS);
    assert_ne!(token_at(tokens, 1).tag(), TokenTag::SYMBOL);
    assert_ne!(token_at(tokens, 2).tag(), TokenTag::SYMBOL);
}

#[test]
fn tokenizes_type_any_and_generic_family_spellings_as_symbols() {
    let names = [
        "type",
        "Type",
        "TYPE",
        "_type",
        "any",
        "Any",
        "_ANY",
        "ANY",
        "NUMERIC",
        "INTEGER",
        "SIGNED_INTEGER",
        "FLOAT",
        "DEC",
        "INT_16_PLUS",
        "INT_32_PLUS",
        "FLOAT_32_PLUS",
        "Dec",
        "Dec0",
        "Dec256",
        "Decimal",
        "DECIMAL",
    ];
    let (lexed, strings) = tokenize_source(&format!("{} of is and\n", names.join(" ")));
    let tokens = lexed.tokens.as_ref();
    for (index, name) in names.into_iter().enumerate() {
        let token = token_at(tokens, index + 1);
        assert_eq!(token.tag(), TokenTag::SYMBOL, "{name}");
        assert!(token_string_is(token, &strings, name), "{name}");
    }
    for (offset, tag) in [TokenTag::OF, TokenTag::IS, TokenTag::AND]
        .into_iter()
        .enumerate()
    {
        assert_eq!(token_at(tokens, names.len() + offset + 1).tag(), tag);
    }
}

#[test]
fn text_alias_spelling_lexes_like_an_identifier_without_changing_quoted_text() {
    let (lexed, string_table) = tokenize_source("String string _string \"String\\n\"\n");
    let tokens = lexed.tokens.as_ref();
    for (index, name) in ["String", "string", "_string"].into_iter().enumerate() {
        let token = token_at(tokens, index + 1);
        assert_eq!(token.tag(), TokenTag::SYMBOL);
        assert!(token_string_is(token, &string_table, name));
    }
    let literal = token_at(tokens, 4);
    assert_eq!(literal.tag(), TokenTag::STRING_SLICE_LITERAL);
    assert!(token_string_is(literal, &string_table, "String\n"));
}

#[test]
fn tokenizes_lowercase_this_as_reserved_receiver_keyword() {
    let (file_tokens, string_table) = tokenize_source("this this_value This _this\n");
    let tokens = file_tokens.tokens.as_ref();

    assert_eq!(token_at(tokens, 0).tag(), TokenTag::MODULE_START);
    assert_eq!(token_at(tokens, 1).tag(), TokenTag::THIS);
    assert_eq!(token_at(tokens, 2).tag(), TokenTag::SYMBOL);
    assert!(token_string_is(
        token_at(tokens, 2),
        &string_table,
        "this_value"
    ));
    assert_eq!(token_at(tokens, 3).tag(), TokenTag::TRAIT_THIS);
    assert_eq!(token_at(tokens, 4).tag(), TokenTag::SYMBOL);
    assert!(token_string_is(token_at(tokens, 4), &string_table, "_this"));
    assert_ne!(token_at(tokens, 1).tag(), TokenTag::SYMBOL);
}

#[test]
fn former_scope_and_readiness_spellings_lex_as_symbols() {
    let words = [
        "block", "group", "region", "checked", "async", "yield", "select",
    ];
    let (lexed, strings) = tokenize_source(&words.join(" "));
    for (index, word) in words.into_iter().enumerate() {
        let token = token_at(&lexed.tokens, index + 1);
        assert_eq!(token.tag(), TokenTag::SYMBOL);
        assert!(token_string_is(token, &strings, word), "{word}");
    }
}

#[test]
fn tokenizes_assert_as_reserved_keyword() {
    let (file_tokens, _string_table) = tokenize_source("assert\n");
    let token = token_at(file_tokens.tokens.as_ref(), 1);
    assert_eq!(token.tag(), TokenTag::ASSERT);
    assert_ne!(token.tag(), TokenTag::SYMBOL);
}

#[test]
fn tokenizes_return_bang_splits_cast_bang_and_preserves_call_bang_span() {
    let source = "return! err\ncast! text\ncall()!\n";
    let (file_tokens, _string_table) = tokenize_source(source);
    let tokens = file_tokens.tokens.as_ref();

    let return_bang_token = token_refs(tokens)
        .find(|token| token.tag() == TokenTag::RETURN_BANG)
        .expect("return! should retain its compound keyword token");
    assert_eq!(token_byte_range(return_bang_token), (0, 7));

    let cast_token = token_refs(tokens)
        .find(|token| token.tag() == TokenTag::CAST)
        .expect("cast keyword should remain a token");
    let cast_start = source.find("cast!").expect("fixture contains cast!") as u32;
    assert_eq!(token_byte_range(cast_token), (cast_start, cast_start + 4));

    let bang_tokens = token_refs(tokens)
        .filter(|token| token.tag() == TokenTag::BANG)
        .collect::<Vec<_>>();
    assert_eq!(bang_tokens.len(), 2);
    assert_eq!(
        token_byte_range(bang_tokens[0]),
        (cast_start + 4, cast_start + 5)
    );

    let postfix_bang_start = source
        .find("call()!")
        .expect("fixture contains postfix call syntax") as u32
        + "call()".len() as u32;
    assert_eq!(
        token_byte_range(bang_tokens[1]),
        (postfix_bang_start, postfix_bang_start + 1)
    );
}

#[test]
fn tokenizes_spaced_bang_keyword_forms_as_separate_tokens() {
    let (file_tokens, _string_table) = tokenize_source("return ! err\ncast ! text\n");
    let tokens = file_tokens.tokens.as_ref();

    assert!(
        !token_refs(tokens).any(|token| token.tag() == TokenTag::RETURN_BANG),
        "spaced return and cast bangs must remain standalone operator tokens"
    );
    assert!(
        token_refs(tokens)
            .filter(|token| token.tag() == TokenTag::BANG)
            .count()
            >= 2,
        "expected spaced keyword/bang pairs to keep standalone bang tokens"
    );
}

#[test]
fn tokenizes_export_as_ordinary_symbol() {
    let (file_tokens, string_table) = tokenize_source("export\n");
    let token = token_at(file_tokens.tokens.as_ref(), 1);
    assert_eq!(token.tag(), TokenTag::SYMBOL);
    assert_eq!(
        string_table.resolve(token.string_id().expect("export symbol handle")),
        "export"
    );
}

#[test]
fn template_body_preserves_export_as_literal_text() {
    let (file_tokens, string_table) = tokenize_source("[: this contains export as ordinary text]");
    let tokens = file_tokens.tokens.as_ref();
    let body_literal = token_refs(tokens)
        .find_map(|token| {
            (token.tag() == TokenTag::STRING_SLICE_LITERAL)
                .then(|| string_table.resolve(token.string_id().expect("literal string handle")))
        })
        .filter(|value| value.contains("export"))
        .expect("expected template body text to preserve 'export' as literal text");

    assert!(body_literal.contains("export"));
}

#[test]
fn tokenizes_panic_as_normal_symbol() {
    let (file_tokens, string_table) = tokenize_source("panic\n");
    let token = token_at(file_tokens.tokens.as_ref(), 1);
    assert_eq!(token.tag(), TokenTag::SYMBOL);
    assert!(token_string_is(token, &string_table, "panic"));
}

#[test]
fn tokenizes_standalone_underscore_as_wildcard_but_prefixed_names_as_symbols() {
    let (file_tokens, string_table) = tokenize_source("_ _true __value\n");
    let tokens = file_tokens.tokens.as_ref();

    assert_eq!(token_at(tokens, 1).tag(), TokenTag::WILDCARD);
    assert_eq!(token_at(tokens, 2).tag(), TokenTag::SYMBOL);
    assert!(token_string_is(token_at(tokens, 2), &string_table, "_true"));
    assert_eq!(token_at(tokens, 3).tag(), TokenTag::SYMBOL);
    assert!(token_string_is(
        token_at(tokens, 3),
        &string_table,
        "__value"
    ));
}

#[test]
fn tokenizes_exact_structural_keywords_before_their_operands() {
    let source = "in from case when into through -2";
    let (lexed, _) = tokenize_source(source);
    let tokens = &lexed.tokens;
    for (position, expected) in [
        TokenTag::IN,
        TokenTag::FROM,
        TokenTag::CASE,
        TokenTag::WHEN,
        TokenTag::INTO,
        TokenTag::THROUGH,
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(token_at(tokens, position + 1).tag(), expected);
    }
    let bound =
        numeric_payload(token_at(tokens, 7)).expect("through's negative bound is one token");
    assert_eq!(bound.sign, NumericLiteralSign::Negative);
}

#[test]
fn tokenizes_pipe_bindings_in_loop_headers() {
    let (file_tokens, string_table) = tokenize_source("loop items |item, index| {}\n");
    let tokens = file_tokens.tokens.as_ref();

    let loop_index = find_token_index(tokens, |token| token.tag() == TokenTag::LOOP);
    let items_index = find_token_index(tokens, |token| {
        token.tag() == TokenTag::SYMBOL && token_string_is(token, &string_table, "items")
    });
    let item_index = find_token_index(tokens, |token| {
        token.tag() == TokenTag::SYMBOL && token_string_is(token, &string_table, "item")
    });
    let index_index = find_token_index(tokens, |token| {
        token.tag() == TokenTag::SYMBOL && token_string_is(token, &string_table, "index")
    });
    let first_pipe = find_token_index(tokens, |token| {
        token.tag() == TokenTag::TYPE_PARAMETER_BRACKET
    });
    let second_pipe = token_refs(tokens)
        .enumerate()
        .skip(first_pipe + 1)
        .find_map(|(idx, token)| (token.tag() == TokenTag::TYPE_PARAMETER_BRACKET).then_some(idx))
        .expect("expected closing pipe token");

    assert!(loop_index < items_index);
    assert!(items_index < first_pipe);
    assert!(first_pipe < item_index);
    assert!(item_index < index_index);
    assert!(index_index < second_pipe);
}

#[test]
fn tokenizes_bare_loop_bindings_without_special_keyword_support() {
    let (file_tokens, string_table) = tokenize_source("loop items item, index {}\n");
    let tokens = file_tokens.tokens.as_ref();

    let items_index = find_token_index(tokens, |token| {
        token.tag() == TokenTag::SYMBOL && token_string_is(token, &string_table, "items")
    });
    let item_index = find_token_index(tokens, |token| {
        token.tag() == TokenTag::SYMBOL && token_string_is(token, &string_table, "item")
    });
    let comma_index = find_token_index(tokens, |token| token.tag() == TokenTag::COMMA);
    let index_index = find_token_index(tokens, |token| {
        token.tag() == TokenTag::SYMBOL && token_string_is(token, &string_table, "index")
    });

    assert!(items_index < item_index);
    assert!(item_index < comma_index);
    assert!(comma_index < index_index);
}

#[test]
fn tokenizes_none_question_mark_bang_and_catch_markers() {
    let (file_tokens, _string_table) = tokenize_source(
        "value String? = none\npersist()!\nrecover = may_fail() catch {\n    then \"\"\n}\n",
    );
    let tokens = file_tokens.tokens.as_ref();

    assert!(
        token_refs(tokens).any(|token| token.tag() == TokenTag::QUESTION_MARK),
        "expected '?' optional-type marker token"
    );
    assert!(
        token_refs(tokens).any(|token| token.tag() == TokenTag::NONE_LITERAL),
        "expected lowercase 'none' literal token"
    );
    assert!(
        token_refs(tokens)
            .filter(|token| token.tag() == TokenTag::BANG)
            .count()
            >= 1,
        "expected bang token for propagation call handling"
    );
    assert!(
        token_refs(tokens).any(|token| token.tag() == TokenTag::CATCH),
        "expected catch token for fallback call handling"
    );
    assert!(
        token_refs(tokens).any(|token| token.tag() == TokenTag::THEN),
        "expected then token for catch fallback handling"
    );
}

#[test]
fn tokenizes_style_directives_inside_template_heads() {
    let (file_tokens, string_table) = tokenize_source("[$md, $raw: body]");
    let tokens = file_tokens.tokens.as_ref();

    let outer_head = find_token_index(tokens, |token| token.tag() == TokenTag::TEMPLATE_HEAD);
    let markdown = find_token_index(tokens, |token| {
        token.tag() == TokenTag::STYLE_DIRECTIVE && token_string_is(token, &string_table, "md")
    });
    let raw = find_token_index(tokens, |token| {
        token.tag() == TokenTag::STYLE_DIRECTIVE && token_string_is(token, &string_table, "raw")
    });

    assert!(outer_head < markdown);
    assert!(markdown < raw);
    assert_eq!(token_at(tokens, markdown).tag(), TokenTag::STYLE_DIRECTIVE);
    assert_eq!(token_at(tokens, raw).tag(), TokenTag::STYLE_DIRECTIVE);
}

#[test]
fn tokenizes_qualified_choice_inside_nested_template_head_before_body_delimiter() {
    let (file_tokens, _string_table) =
        tokenize_source("[: [handle_status(Status::Running): body]]");
    let tokens = file_tokens.tokens.as_ref();

    let template_head_count = token_refs(tokens)
        .filter(|token| token.tag() == TokenTag::TEMPLATE_HEAD)
        .count();
    let body_start_indices: Vec<usize> = token_refs(tokens)
        .enumerate()
        .filter_map(|(index, token)| {
            (token.tag() == TokenTag::START_TEMPLATE_BODY).then_some(index)
        })
        .collect();
    let double_colon_index =
        find_token_index(tokens, |token| token.tag() == TokenTag::DOUBLE_COLON);

    assert_eq!(template_head_count, 2);
    assert_eq!(body_start_indices.len(), 2);
    assert!(body_start_indices[0] < double_colon_index);
    assert!(double_colon_index < body_start_indices[1]);
    assert_eq!(
        token_refs(tokens)
            .filter(|token| token.tag() == TokenTag::DOUBLE_COLON)
            .count(),
        1
    );
}

#[test]
fn bracket_heads_own_body_colons_independently_of_enclosing_groups() {
    let (lexed, strings) = tokenize_source("[f([:inner]):outer]");
    let tokens: Vec<_> = token_refs(&lexed.tokens).skip(1).collect();
    assert_eq!(
        tokens.iter().map(|token| token.tag()).collect::<Vec<_>>(),
        [
            TokenTag::TEMPLATE_HEAD,
            TokenTag::SYMBOL,
            TokenTag::OPEN_PARENTHESIS,
            TokenTag::TEMPLATE_HEAD,
            TokenTag::START_TEMPLATE_BODY,
            TokenTag::STRING_SLICE_LITERAL,
            TokenTag::TEMPLATE_CLOSE,
            TokenTag::CLOSE_PARENTHESIS,
            TokenTag::START_TEMPLATE_BODY,
            TokenTag::STRING_SLICE_LITERAL,
            TokenTag::TEMPLATE_CLOSE,
            TokenTag::EOF,
        ],
    );
    assert_eq!(token_byte_range(tokens[4]), (4, 5));
    assert!(token_string_is(tokens[5], &strings, "inner"));
    assert_eq!(token_byte_range(tokens[8]), (12, 13));
    assert!(token_string_is(tokens[9], &strings, "outer"));
}

#[test]
fn bracket_head_groups_keep_single_colons_as_code() {
    for (source, expected) in [
        (
            "[f(Status::Ready)]",
            &[(TokenTag::DOUBLE_COLON, (9, 11))][..],
        ),
        (
            "[f(arg: value), {head: value}:outer]",
            &[
                (TokenTag::COLON, (6, 7)),
                (TokenTag::COLON, (21, 22)),
                (TokenTag::START_TEMPLATE_BODY, (29, 30)),
            ],
        ),
        (
            "[f({value):first}:second]",
            &[(TokenTag::COLON, (10, 11)), (TokenTag::COLON, (17, 18))],
        ),
        (
            "[parse() catch |err| { if ok { then 1\nelse: then 0 } }:raw]",
            &[
                (TokenTag::COLON, (42, 43)),
                (TokenTag::START_TEMPLATE_BODY, (54, 55)),
            ],
        ),
    ] {
        let (lexed, _) = tokenize_source(source);
        let colons: Vec<_> = token_refs(&lexed.tokens)
            .filter(|token| {
                matches!(
                    token.tag(),
                    TokenTag::COLON | TokenTag::DOUBLE_COLON | TokenTag::START_TEMPLATE_BODY
                )
            })
            .map(|token| (token.tag(), token_byte_range(token)))
            .collect();
        assert_eq!(colons, expected, "{source}");
    }
}

#[test]
fn nested_directive_cannot_change_the_owning_brackets_body_mode() {
    let (lexed, strings) = tokenize_source("[f($css: arg), {$code: arg}:outer[:inner]]");
    let tokens = &lexed.tokens;
    let colons: Vec<_> = token_refs(tokens)
        .filter(|token| token.tag() == TokenTag::COLON)
        .map(token_byte_range)
        .collect();
    assert_eq!(colons, [(7, 8), (21, 22)]);
    let body_literals: Vec<_> = token_refs(tokens)
        .filter(|token| token.tag() == TokenTag::STRING_SLICE_LITERAL)
        .map(|token| strings.resolve(token.string_id().expect("body text handle")))
        .collect();
    assert_eq!(body_literals, ["outer", "inner"]);
}

#[test]
fn unclosed_group_before_a_bracket_close_keeps_its_authored_tokens() {
    let (lexed, strings) = tokenize_source("[f([g(1: arg], 2):outer]");
    let tokens = &lexed.tokens;
    let opener = token_at(tokens, 6);
    assert_eq!(opener.tag(), TokenTag::OPEN_PARENTHESIS);
    assert_eq!(token_byte_range(opener), (5, 6));
    let colon = token_at(tokens, 8);
    assert_eq!(colon.tag(), TokenTag::COLON);
    assert_eq!(token_byte_range(colon), (7, 8));
    let closer = token_at(tokens, 10);
    assert_eq!(closer.tag(), TokenTag::TEMPLATE_CLOSE);
    assert_eq!(token_byte_range(closer), (12, 13));
    assert_eq!(token_at(tokens, 14).tag(), TokenTag::START_TEMPLATE_BODY);
    assert!(token_string_is(token_at(tokens, 15), &strings, "outer"));
}

#[test]
fn rejects_legacy_reset_style_directive_name() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let source_path = path_fork
        .try_intern_portable_path("test.moth", &mut string_table)
        .expect("test path fits");
    let mut span_builder = ExtendedSpanBuilder::new();
    let source = "[$reset: body]";
    let Err(diagnostic) = tokenize(
        source,
        source_path,
        TokenizerEntryMode::SourceFile,
        &style_directives,
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    ) else {
        panic!("legacy reset directive should be rejected");
    };
    let error = expect_lexical_diagnostic(diagnostic);

    let diagnostic = first_diagnostic_view(&error);
    assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0010");
    let facts = diagnostic
        .family_view::<UnknownDirectiveView>()
        .expect("the diagnostic is an unknown directive");
    assert_eq!(string_table.resolve(facts.directive_name), "reset");
    let supported =
        style_directives.supported_directives_for_diagnostic(DirectiveOccurrence::TemplateHead);
    assert_eq!(
        string_table.resolve(facts.supported_directives),
        supported.as_str()
    );
    let (start, end) = diagnostic_byte_range(&error);
    assert_eq!(
        source.get(start as usize..end as usize),
        Some("$reset"),
        "legacy directive diagnostic should cover the authored directive name",
    );
}

#[test]
fn rejects_unknown_style_directive_name() {
    let (error, string_table) = tokenize_source_error("[$unknown_formatter: body]");

    let diagnostic = first_diagnostic_view(&error);
    assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0010");
    let facts = diagnostic
        .family_view::<UnknownDirectiveView>()
        .expect("the diagnostic is an unknown directive");
    assert_eq!(
        string_table.resolve(facts.directive_name),
        "unknown_formatter"
    );
    let supported = StyleDirectiveRegistry::built_ins()
        .supported_directives_for_diagnostic(DirectiveOccurrence::TemplateHead);
    assert_eq!(
        string_table.resolve(facts.supported_directives),
        supported.as_str()
    );
}

#[test]
fn rejects_unknown_source_directive_with_source_suggestions() {
    let (error, string_table) = tokenize_source_error("$does_not_exist\nvalue #I32 = 1\n");

    let diagnostic = first_diagnostic_view(&error);
    assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0010");
    let facts = diagnostic
        .family_view::<UnknownDirectiveView>()
        .expect("the diagnostic is an unknown directive");
    assert_eq!(string_table.resolve(facts.directive_name), "does_not_exist");
    assert_eq!(
        facts.occurrence,
        DirectiveOccurrence::Source,
        "a directive outside a template head is a source-position occurrence"
    );
    assert_eq!(
        string_table.resolve(facts.supported_directives),
        "'$export', '$config', '$region', '$runtime', '$fast_math'",
        "source suggestions must include source modifiers but not template-only directives"
    );
}

#[test]
fn tokenizes_style_directive_with_template_operand() {
    let (file_tokens, string_table) = tokenize_source("[$code [:prefix], $md:\nhello\n]");
    let tokens = file_tokens.tokens.as_ref();

    let outer_head = find_token_index(tokens, |token| token.tag() == TokenTag::TEMPLATE_HEAD);
    let directive = find_token_index(tokens, |token| {
        token.tag() == TokenTag::STYLE_DIRECTIVE && token_string_is(token, &string_table, "code")
    });
    let child_template = token_refs(tokens)
        .enumerate()
        .skip(directive + 1)
        .find_map(|(index, token)| (token.tag() == TokenTag::TEMPLATE_HEAD).then_some(index))
        .expect("expected the bare operand to begin a child template");
    let close = token_refs(tokens)
        .enumerate()
        .skip(child_template + 1)
        .find_map(|(index, token)| (token.tag() == TokenTag::TEMPLATE_CLOSE).then_some(index))
        .expect("expected the operand template to close");
    let comma = token_refs(tokens)
        .enumerate()
        .skip(close + 1)
        .find_map(|(index, token)| (token.tag() == TokenTag::COMMA).then_some(index))
        .expect("expected a comma after the operand template");
    let markdown = token_refs(tokens)
        .enumerate()
        .skip(comma + 1)
        .find_map(|(index, token)| {
            (token.tag() == TokenTag::STYLE_DIRECTIVE
                && token_string_is(token, &string_table, "md"))
            .then_some(index)
        })
        .expect("expected the outer head to continue with '$md'");

    assert!(outer_head < directive);
    assert!(directive < child_template);
    assert!(child_template < close);
    assert!(close < comma);
    assert!(comma < markdown);
}

#[test]
fn rejects_legacy_style_child_template_prefix_syntax() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let source_path = path_fork
        .try_intern_portable_path("test.moth", &mut string_table)
        .expect("test path fits");

    let mut span_builder = ExtendedSpanBuilder::new();
    let result = tokenize(
        "[$[:prefix], $md:\nhello\n]",
        source_path,
        TokenizerEntryMode::SourceFile,
        &style_directives,
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    );
    assert!(
        result.is_err(),
        "legacy '$[' child-template syntax should fail"
    );
}

#[test]
fn comment_only_bracket_diagnostics_span_both_brackets() {
    let brackets = "[-- é [one]\n    -- two\n]";
    let source = format!("value = [{brackets}, 1]\n");

    let (diagnostics, _) = tokenize_source_error(&source);

    let (start, end) = diagnostic_byte_range(&diagnostics);
    assert_eq!(source.get(start as usize..end as usize), Some(brackets));
}

#[test]
fn rejects_removed_comment_directives_in_source_and_heads() {
    for name in ["doc", "note", "todo"] {
        assert_unknown_directive(
            &format!("${name} \"later\"\nvalue = 1\n"),
            name,
            DirectiveOccurrence::Source,
        );
        assert_unknown_directive(
            &format!("[:a[${name}: later]b]"),
            name,
            DirectiveOccurrence::TemplateHead,
        );
    }
}

#[test]
fn rejects_removed_source_forms_as_unknown_directives() {
    for (source, directive) in [
        ("value $String = \"name\"\n", "String"),
        ("read_name {value $String  -> String:\n}\n", "String"),
        ("$async\n{ work() }\n", "async"),
    ] {
        assert_unknown_directive(source, directive, DirectiveOccurrence::Source);
    }
}

#[test]
fn reports_malformed_dollar_directive_prefix() {
    for (source, range) in [
        ("value $= \"name\"\n", (6, 7)),
        ("$1", (0, 1)),
        ("$🦋", (0, 1)),
        ("$|", (0, 1)),
    ] {
        assert_invalid_character(
            source,
            range,
            '$',
            InvalidCharacterContext::DirectiveNameStart,
            "Expected a directive name immediately after '$'.",
        );
    }

    assert_invalid_character(
        "value = 🦋",
        (8, 12),
        '🦋',
        InvalidCharacterContext::Ordinary,
        "Invalid character: '🦋'",
    );
}

#[test]
fn quoted_dollar_marker_and_ordinary_assignment_remain_valid() {
    for (source, expected_text) in [(r#"value = "$=""#, "$="), (r#"value = "name""#, "name")] {
        let (lexed, string_table) = tokenize_source(source);
        assert!(token_refs(lexed.tokens.as_ref()).any(|token| token.tag() == TokenTag::ASSIGN));
        assert_eq!(
            collect_literal_texts(&lexed, &string_table),
            [expected_text]
        );
    }
}

#[test]
fn tokenizes_source_directives_outside_template_heads() {
    let (file_tokens, string_table) = tokenize_source("$config\napi_url #String = \"x\"\n");
    let directive = find_token_index(file_tokens.tokens.as_ref(), |token| {
        token.tag() == TokenTag::STYLE_DIRECTIVE && token_string_is(token, &string_table, "config")
    });

    assert_eq!(
        token_at(file_tokens.tokens.as_ref(), directive).tag(),
        TokenTag::STYLE_DIRECTIVE
    );
}

#[test]
fn newline_token_records_a_blank_physical_line() {
    let blank_line_fact = |source: &str| -> Vec<bool> {
        let (file_tokens, _string_table) = tokenize_source(source);
        token_refs(file_tokens.tokens.as_ref())
            .filter(|token| token.tag() == TokenTag::NEWLINE)
            .map(|token| token.shape().newline_has_blank_line())
            .collect()
    };

    // One whitespace run spanning two line breaks is a blank physical line.
    assert_eq!(
        blank_line_fact("$config\n\napi_url #String\n"),
        [true, false]
    );
    // A comment-only line adds its own line-break token but no blank line.
    assert_eq!(
        blank_line_fact("$config\n-- note\napi_url #String\n"),
        [false, false, false]
    );
    // A blank line inside a comment run is still blank; indentation is not.
    assert_eq!(
        blank_line_fact("$config\n-- note\n\napi_url #String\n"),
        [false, true, false]
    );
    assert_eq!(
        blank_line_fact("$config\n    api_url #String\n"),
        [false, false]
    );
}

#[test]
fn rejects_removed_template_subscription_spelling_as_ordinary_syntax() {
    assert_invalid_character(
        "[:[$(count)]]",
        (3, 4),
        '$',
        InvalidCharacterContext::Ordinary,
        "Invalid character: '$'",
    );
}

#[test]
fn unknown_style_directives_fail_under_strict_registry() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let source_path = path_fork
        .try_intern_portable_path("test.moth", &mut string_table)
        .expect("test path fits");

    let mut span_builder = ExtendedSpanBuilder::new();
    let source = "[$unknown: value]";
    let Err(diagnostic) = tokenize(
        source,
        source_path,
        TokenizerEntryMode::SourceFile,
        &style_directives,
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    ) else {
        panic!("unknown directive should fail during tokenization");
    };
    let error = expect_lexical_diagnostic(diagnostic);

    let diagnostic = first_diagnostic_view(&error);
    assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0010");
    let facts = diagnostic
        .family_view::<UnknownDirectiveView>()
        .expect("the diagnostic is an unknown directive");
    assert_eq!(string_table.resolve(facts.directive_name), "unknown");
    let supported =
        style_directives.supported_directives_for_diagnostic(DirectiveOccurrence::TemplateHead);
    assert_eq!(
        string_table.resolve(facts.supported_directives),
        supported.as_str()
    );
    let (start, end) = diagnostic_byte_range(&error);
    assert_eq!(
        source.get(start as usize..end as usize),
        Some("$unknown"),
        "unknown directive diagnostic should cover the authored directive name",
    );
}

#[test]
fn tokenizes_slot_keywords_inside_template_heads() {
    let (file_tokens, string_table) =
        tokenize_source("[wrapper: [from][from style][in style: blue]]");
    let tokens = file_tokens.tokens.as_ref();

    let from_count = token_refs(tokens)
        .filter(|token| token.tag() == TokenTag::FROM)
        .count();
    let in_count = token_refs(tokens)
        .filter(|token| token.tag() == TokenTag::IN)
        .count();

    assert_eq!(from_count, 2);
    assert_eq!(in_count, 1);
    assert!(token_refs(tokens).any(|token| {
        token.tag() == TokenTag::SYMBOL && token_string_is(token, &string_table, "style")
    }));
}

#[test]
fn rejects_numeric_slot_directive_prefixes() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let style_directives = StyleDirectiveRegistry::built_ins();
    let source_path = path_fork
        .try_intern_portable_path("test.moth", &mut string_table)
        .expect("test path fits");

    let mut span_builder = ExtendedSpanBuilder::new();
    let result = tokenize(
        "[wrapper: [$1: first]]",
        source_path,
        TokenizerEntryMode::SourceFile,
        &style_directives,
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    );
    assert!(
        result.is_err(),
        "legacy numeric '$1' slot directives should fail"
    );
}

#[test]
fn code_template_body_preserves_foreign_punctuation_and_nested_brackets() {
    let javascript = "const project = value => { return [value]; };";
    let (file_tokens, string_table) = tokenize_source(&format!("[$code \"js\":{javascript}]"));
    let tokens = file_tokens.tokens.as_ref();

    let template_heads = token_refs(tokens)
        .filter(|token| token.tag() == TokenTag::TEMPLATE_HEAD)
        .count();
    let template_closes = token_refs(tokens)
        .filter(|token| token.tag() == TokenTag::TEMPLATE_CLOSE)
        .count();

    assert_eq!(
        template_heads, 1,
        "code template bodies should not tokenize nested '[' as template opens"
    );
    assert_eq!(template_closes, 1);

    let body_literal = token_refs(tokens)
        .filter(|&token| token.tag() == TokenTag::STRING_SLICE_LITERAL)
        .map(|token| string_table.resolve(token.string_id().expect("literal string handle")))
        .nth(1)
        .expect("expected literal code body after the language argument");

    assert_eq!(body_literal, javascript);
}

#[test]
fn css_template_body_keeps_selector_brackets_as_literal_text() {
    let (file_tokens, string_table) =
        tokenize_html_source("[$css:\n.button[data-kind=\"cta\"] { color: red; }\n]");
    let tokens = file_tokens.tokens.as_ref();

    let template_heads = token_refs(tokens)
        .filter(|token| token.tag() == TokenTag::TEMPLATE_HEAD)
        .count();
    let template_closes = token_refs(tokens)
        .filter(|token| token.tag() == TokenTag::TEMPLATE_CLOSE)
        .count();

    assert_eq!(
        template_heads, 1,
        "css template bodies should not tokenize selector brackets as nested templates"
    );
    assert_eq!(template_closes, 1);

    let body_literals: Vec<_> = token_refs(tokens)
        .filter(|token| token.tag() == TokenTag::STRING_SLICE_LITERAL)
        .map(|token| string_table.resolve(token.string_id().expect("literal string handle")))
        .collect();
    assert_eq!(
        body_literals,
        ["\n.button[data-kind=\"cta\"] { color: red; }\n"]
    );
}

#[test]
fn balanced_child_mode_does_not_escape_its_template_frame() {
    let (file_tokens, strings) = tokenize_source("[:[$code \"text\": [literal]][:after]]");
    let tokens = file_tokens.tokens.as_ref();
    assert_eq!(
        token_refs(tokens)
            .filter(|token| token.tag() == TokenTag::TEMPLATE_HEAD)
            .count(),
        3
    );
    assert!(token_refs(tokens).any(|token| {
        token.tag() == TokenTag::STRING_SLICE_LITERAL
            && token
                .string_id()
                .is_some_and(|id| strings.resolve(id).contains("after"))
    }));
}

#[test]
fn balanced_child_directive_owns_its_body_inside_an_enclosing_group() {
    let (lexed, strings) = tokenize_source("[f([$code \"text\": [literal]]):outer]");
    let bodies: Vec<_> = token_refs(&lexed.tokens)
        .filter(|token| token.tag() == TokenTag::STRING_SLICE_LITERAL)
        .map(|token| strings.resolve(token.string_id().expect("body text handle")))
        .collect();
    assert_eq!(bodies, ["text", " [literal]", "outer"]);
}

#[test]
fn html_template_body_tokenizes_attribute_brackets_using_normal_rules() {
    let (file_tokens, string_table) =
        tokenize_html_source("[$html:\n<div data-tags=\"[one,two]\">Hello</div>\n]");
    let tokens = file_tokens.tokens.as_ref();

    let template_heads = token_refs(tokens)
        .filter(|token| token.tag() == TokenTag::TEMPLATE_HEAD)
        .count();
    let template_closes = token_refs(tokens)
        .filter(|token| token.tag() == TokenTag::TEMPLATE_CLOSE)
        .count();

    assert_eq!(
        template_heads, 2,
        "normal template-body parsing should tokenize '[one,two]' as a nested template in $html"
    );
    assert_eq!(template_closes, 2);

    assert!(
        token_refs(tokens).any(|token| {
            token.tag() == TokenTag::SYMBOL && token_string_is(token, &string_table, "one")
        }),
        "expected nested template symbol 'one' from bracket content"
    );
    assert!(
        token_refs(tokens).any(|token| {
            token.tag() == TokenTag::SYMBOL && token_string_is(token, &string_table, "two")
        }),
        "expected nested template symbol 'two' from bracket content"
    );

    let preserves_literal_attribute_brackets = token_refs(tokens).any(|token| {
        token.tag() == TokenTag::STRING_SLICE_LITERAL
            && token
                .string_id()
                .is_some_and(|id| string_table.resolve(id).contains("data-tags=\"[one,two]\""))
    });
    assert!(
        !preserves_literal_attribute_brackets,
        "normal $html tokenization should not preserve attribute bracket lists as one literal slice"
    );
}

#[test]
fn html_template_body_tokenizes_slot_templates_inside_quoted_attributes_with_normal_rules() {
    let (file_tokens, _) =
        tokenize_html_source("[$html:\n<h1 style=\"font-size: 2em;[from style]\">[from]</h1>\n]");
    let tokens = file_tokens.tokens.as_ref();

    let template_heads = token_refs(tokens)
        .filter(|token| token.tag() == TokenTag::TEMPLATE_HEAD)
        .count();
    let template_closes = token_refs(tokens)
        .filter(|token| token.tag() == TokenTag::TEMPLATE_CLOSE)
        .count();

    assert_eq!(
        template_heads, 3,
        "normal template-body parsing should still tokenize slot templates inside quoted attributes"
    );
    assert_eq!(template_closes, 3);

    let slot_keywords = token_refs(tokens)
        .filter(|token| token.tag() == TokenTag::FROM)
        .count();
    assert_eq!(slot_keywords, 2);
}

#[test]
fn html_template_body_tokenizes_symbol_wrappers_with_general_template_rules() {
    let (file_tokens, string_table) =
        tokenize_html_source("[$html:\n[title, center: LANGUAGE BASICS]\n]");
    let tokens = file_tokens.tokens.as_ref();

    let template_heads = token_refs(tokens)
        .filter(|token| token.tag() == TokenTag::TEMPLATE_HEAD)
        .count();
    let template_closes = token_refs(tokens)
        .filter(|token| token.tag() == TokenTag::TEMPLATE_CLOSE)
        .count();

    assert_eq!(
        template_heads, 2,
        "normal template-body parsing should tokenize wrapper syntax in $html bodies"
    );
    assert_eq!(template_closes, 2);

    assert!(token_refs(tokens).any(|token| {
        token.tag() == TokenTag::SYMBOL && token_string_is(token, &string_table, "title")
    }));
    assert!(token_refs(tokens).any(|token| {
        token.tag() == TokenTag::SYMBOL && token_string_is(token, &string_table, "center")
    }));
}

#[test]
fn balanced_directive_uses_general_balanced_mode() {
    let (file_tokens, string_table) = tokenize_html_source("[$css:\n[data-kind=\"cta\"]\n]");
    let tokens = file_tokens.tokens.as_ref();

    let template_heads = token_refs(tokens)
        .filter(|token| token.tag() == TokenTag::TEMPLATE_HEAD)
        .count();
    let template_closes = token_refs(tokens)
        .filter(|token| token.tag() == TokenTag::TEMPLATE_CLOSE)
        .count();

    assert_eq!(template_heads, 1);
    assert_eq!(template_closes, 1);
    let body_literal = token_refs(tokens)
        .find_map(|token| {
            (token.tag() == TokenTag::STRING_SLICE_LITERAL)
                .then(|| string_table.resolve(token.string_id().expect("literal string handle")))
        })
        .filter(|value| value.contains("[data-kind=\"cta\"]"))
        .expect("expected balanced directive body to keep brackets as literal text");
    assert!(body_literal.contains("data-kind"));
}

/// A head comment ends at a line break or at its head's own `]`, whichever comes first.
///
/// The authored slices prove both the skipped text and the span of every following token.
#[test]
fn head_comments_leave_the_line_break_and_closing_bracket_to_the_head() {
    let cases: &[(&str, &[&str])] = &[
        ("[a -- x [y] \"),: 'z]", &["", "[", "a", "]", ""]),
        (
            "[a, -- [open\r\n b -- é]",
            &["", "[", "a", ",", "\r\n ", "b", "]", ""],
        ),
        ("[a--[b]c]", &["", "[", "a", "]", ""]),
        ("[a--[b]c\r]", &["", "[", "a", "\r", "]", ""]),
        // Comment-only brackets join the text on both sides into one run.
        ("[:é[-- [b] c]d]", &["", "[", ":", "é[-- [b] c]d", "]", ""]),
        ("[:[\r\n-- b]]", &["", "[", ":", "]", ""]),
        // Whitespace alone is an empty collection, not a comment.
        ("[:a[ ]]", &["", "[", ":", "a", "[", "]", "]", ""]),
    ];

    for (source, expected) in cases {
        let (file_tokens, _string_table) = tokenize_source(source);
        let authored: Vec<&str> = token_refs(file_tokens.tokens.as_ref())
            .map(|token| {
                let (start, end) = token_byte_range(token);
                &source[start as usize..end as usize]
            })
            .collect();
        assert_eq!(authored, *expected, "{source:?}: token byte ranges");
    }
}

/// Only an exact `--[` that starts a line in ordinary code marks documentation. Its template
/// then lexes like any other, and every other form stays a comment without a token.
#[test]
fn documentation_marker_must_be_exact_and_start_its_line() {
    let cases: &[(&str, &[&str])] = &[
        ("--[:a]", &["", "--", "[", ":", "a", "]", ""]),
        (
            "é\r\n\t--[\"]\"]\r\n",
            &["", "é", "\r\n\t", "--", "[", "\"]\"", "]", "\r\n", ""],
        ),
        ("-- [:a]", &["", ""]),
        ("---[:a]", &["", ""]),
        ("a --[:b]", &["", "a", ""]),
        ("(--[:b]\n)", &["", "(", "\n", ")", ""]),
        (
            "[:\n--[a]]",
            &["", "[", ":", "\n--", "[", "a", "]", "]", ""],
        ),
    ];
    for (source, expected) in cases {
        let (file_tokens, _string_table) = tokenize_source(source);
        let authored: Vec<&str> = token_refs(file_tokens.tokens.as_ref())
            .map(|token| {
                let (start, end) = token_byte_range(token);
                &source[start as usize..end as usize]
            })
            .collect();
        assert_eq!(authored, *expected, "{source:?}: token byte ranges");
        assert_eq!(
            token_refs(file_tokens.tokens.as_ref())
                .any(|token| token.tag() == TokenTag::DOC_COMMENT),
            expected.contains(&"--"),
            "{source:?}"
        );
    }
}

#[test]
fn parent_relative_path_does_not_receive_missing_at_prefix_correction() {
    // `import` is an ordinary identifier and `../` is not supported with `@`, so the tokenizer
    // must not fabricate a dependency path or suggest `@../`.
    let (file_tokens, _string_table) = tokenize_source("import ../utils\n");
    assert!(
        !token_refs(file_tokens.tokens.as_ref()).any(token_has_path_payload),
        "parent-relative bare import should not tokenize as a path"
    );
}

#[test]
fn valid_at_prefixed_paths_and_operators_remain_unaffected() {
    for source in [
        "@core/math\n",
        "@./utils\n",
        "value = a / b\n",
        "value = a // b\n",
        "-- comment\n",
    ] {
        let (file_tokens, _string_table) = tokenize_source(source);
        assert!(
            token_refs(file_tokens.tokens.as_ref()).any(|token| token.tag() == TokenTag::EOF),
            "expected valid source to tokenize: {source}"
        );
    }

    let (at_core, _string_table) = tokenize_source("@core/math\n");
    assert!(
        token_refs(at_core.tokens.as_ref()).any(token_has_path_payload),
        "valid @-prefixed dependency should produce a path token"
    );
}

#[test]
fn ordinary_import_identifier_does_not_receive_path_correction() {
    let (file_tokens, _string_table) = tokenize_source("import as drawing\n");
    assert!(
        token_refs(file_tokens.tokens.as_ref()).any(|token| token.tag() == TokenTag::AS),
        "ordinary `import` followed by `as` should tokenize both words independently"
    );
}

/// Token start lines must use the same LF, CRLF and bare-CR boundaries as the lazy line index.
///
/// The fixture drives every path that consumes a carriage return: a whitespace tail, a CRLF
/// statement break, a physical CR inside a quoted string and one inside a template body. Those
/// paths reach the stream through different helpers, so a table that disagreed with only one of
/// them would still pass a single-shape fixture.
///
/// Exact token spans are resolved to bytes before line-index checks; columns are intentionally
/// derived by the line index rather than reconstructed from tokenizer state.
#[test]
fn token_start_lines_match_line_index_across_newline_shapes() {
    let source =
        "name = \"café😀\"  \r  next\nvalue = 'q'\r\ntext = \"a\rb\"\nbody = [:one\rtwo]\nlast = 2";
    let (file_tokens, _string_table) = tokenize_source(source);
    let line_starts = line_start_offsets(source);
    let line_index = LineIndex::new(source, &line_starts);

    let mut lines_with_token_starts: Vec<u32> = Vec::new();
    let mut columns_checked = 0;

    for token in token_refs(file_tokens.tokens.as_ref()) {
        let (start_byte, end_byte) = token_byte_range(token);
        let line = line_index
            .line_of_offset(start_byte)
            .expect("every token start, including EOF, must be addressable");
        if lines_with_token_starts.last() != Some(&line) {
            lines_with_token_starts.push(line);
        }

        if start_byte == end_byte {
            continue;
        }

        let authored = source
            .get(start_byte as usize..end_byte as usize)
            .expect("token byte ranges must stay on UTF-8 boundaries");
        let first_authored_scalar = authored
            .chars()
            .next()
            .expect("non-empty token ranges must contain a scalar");
        if matches!(first_authored_scalar, '\r' | '\n') {
            continue;
        }

        // A column names an offset inside one line's visible text, so the reported column must
        // round-trip back to the token's own byte start.
        let position = line_index
            .position(start_byte)
            .expect("the token start position must resolve");
        let line_text = line_index
            .line_text(line)
            .expect("a token on a non-empty line must have visible text");
        let line_start = line_index
            .line_byte_range(line)
            .expect("a line carrying a token must have a byte range")
            .start;
        let (offset_in_line, scalar_at_column) = line_text
            .char_indices()
            .nth(position.column as usize)
            .expect("a reported column must name a scalar in that line's visible text");
        assert_eq!(
            scalar_at_column,
            first_authored_scalar,
            "{:?}: line-index column must point at the token's first authored scalar",
            token.tag()
        );
        assert_eq!(
            line_start + offset_in_line as u32,
            start_byte,
            "{:?}: line-index column must round-trip to the token's byte start",
            token.tag()
        );
        columns_checked += 1;
    }

    // Every authored line carries a token start, including the two that a multi-line string and
    // a multi-line template body end on, so no CR shape in the fixture goes unmeasured.
    assert_eq!(
        lines_with_token_starts,
        (0..=7).collect::<Vec<u32>>(),
        "every authored line must carry a token start"
    );
    // The column check skips newline and multi-line tokens, so a future tokenizer change that
    // skipped everything would leave it vacuous.
    assert!(
        columns_checked >= 10,
        "the column check ran on only {columns_checked} tokens"
    );
}

/// A head comment still anchors its closing bracket at the authored byte.
///
/// The lexer skips the comment's text, so the close span is checked directly against its
/// authored byte range and then mapped through the lazy line index.
#[test]
fn head_comment_close_resolves_to_its_authored_line() {
    let source = "[1 -- one\r-- two]x = 1";
    let (file_tokens, _string_table) = tokenize_source(source);
    let line_starts = line_start_offsets(source);
    let line_index = LineIndex::new(source, &line_starts);

    let close = token_refs(file_tokens.tokens.as_ref())
        .find(|token| token.tag() == TokenTag::TEMPLATE_CLOSE)
        .expect("a commented head must still emit its closing bracket");

    let (start_byte, end_byte) = token_byte_range(close);
    assert_eq!(
        source.get(start_byte as usize..end_byte as usize),
        Some("]")
    );
    assert_eq!(
        line_index.line_of_offset(start_byte),
        Some(1),
        "the closing bracket is authored on the line after the head comment's carriage return"
    );
}

/// Every token's exact span must recover exactly the text its author wrote.
///
/// The expectations are authored lexemes sliced from the byte range carried by each token.
#[test]
fn token_byte_ranges_recover_the_authored_text() {
    let source = "name = \"café\"\n[outer: a\r\nb[inner: nested]c\rd]\n";
    let (file_tokens, _string_table) = tokenize_source(source);

    let authored: Vec<&str> = token_refs(file_tokens.tokens.as_ref())
        .map(|token| {
            let (start, end) = token_byte_range(token);
            &source[start as usize..end as usize]
        })
        .collect();

    assert_eq!(
        authored,
        vec![
            "", // ModuleStart, before any authored byte
            "name",
            "=",
            "\"café\"", // multi-byte scalar inside the quoted span
            "\n",
            "[",
            "outer",
            ":",
            " a\r\nb", // template body text spanning a CRLF
            "[",
            "inner",
            ":",
            " nested",
            "]",
            // The body's token value normalizes `\r` to `\n`; the byte range still covers the
            // carriage return the author actually wrote.
            "c\rd",
            "]",
            "\n",
            "", // Eof
        ],
        "token byte ranges must slice the authored lexemes"
    );

    let source_len = source.len() as u32;
    let mut previous_end = 0u32;
    for token in token_refs(file_tokens.tokens.as_ref()) {
        let (start_byte, end_byte) = token_byte_range(token);

        assert!(
            start_byte <= end_byte,
            "token byte range must be half-open and well-ordered: {start_byte}..{end_byte}"
        );
        assert!(
            end_byte <= source_len,
            "token end_byte {end_byte} exceeds source length {source_len}"
        );
        assert!(
            start_byte >= previous_end,
            "token ranges must not overlap: {start_byte} precedes the previous end {previous_end}"
        );
        previous_end = end_byte;
    }
}

/// Tokens returned while skipping trivia must span the token, never the trivia before it.
///
/// Whitespace runs and comments are consumed without producing a token.
/// A following token's range starts at its first authored character, after all skipped text.
#[test]
fn skipped_trivia_is_excluded_from_the_following_token_range() {
    let cases: &[(&str, &[&str])] = &[
        ("name   ", &["", "name", ""]),
        ("a  \nb", &["", "a", "\n", "b", ""]),
        // A run of blank lines is one boundary token spanning exactly that run.
        ("\n\n  \nz", &["", "\n\n  \n", "z", ""]),
        ("-- hi\n", &["", "\n", ""]),
        ("-- hi", &["", ""]),
        ("y!", &["", "y", "!", ""]),
        ("`raw`", &["", "`raw`", ""]),
    ];

    for (source, expected) in cases {
        let (file_tokens, _string_table) = tokenize_source(source);
        let authored: Vec<&str> = token_refs(file_tokens.tokens.as_ref())
            .map(|token| {
                let (start, end) = token_byte_range(token);
                &source[start as usize..end as usize]
            })
            .collect();
        assert_eq!(authored, *expected, "{source:?}: token byte ranges");

        let end_of_source = source.len() as u32;
        let final_token = token_refs(file_tokens.tokens.as_ref())
            .last()
            .expect("tokenization always emits Eof");
        assert_eq!(
            token_byte_range(final_token),
            (end_of_source, end_of_source),
            "{source:?}: Eof is a zero-width insertion point at the end of the source"
        );
    }
}

fn assert_char_literal_error(source: &str, range: (u32, u32), reason: &str, message: Option<&str>) {
    let (diagnostics, string_table) = tokenize_source_error(source);
    assert_eq!(diagnostics.len(), 1, "{source:?}");
    assert_eq!(diagnostic_byte_range(&diagnostics), range, "{source:?}");

    let diagnostic = first_diagnostic_view(&diagnostics);
    assert_eq!(
        diagnostic.descriptor().code,
        "MOTH-SYNTAX-0009",
        "{source:?}"
    );
    assert_eq!(diagnostic.reason_key(), Some(reason), "{source:?}");
    if let Some(message) = message {
        assert_lexical_diagnostic_message(diagnostic, &string_table, message);
    }
}

#[test]
fn malformed_character_literals_report_the_failed_scalar_boundary() {
    let extra_scalar_message = "Expected a closing single quote here. A character literal can contain only one Unicode scalar.";
    let missing_quote_message = "Reached the end of the file without a closing single quote. A character literal needs exactly one Unicode scalar between its quotes.";
    for (source, range, key, message) in [
        (
            "letter = ''",
            (9, 11),
            "invalid_char_literal.empty",
            "An empty character literal is invalid. Supply exactly one Unicode scalar.",
        ),
        (
            "letter = 'a",
            (11, 11),
            "invalid_char_literal.missing_closing_quote",
            missing_quote_message,
        ),
        (
            "letter = '",
            (10, 10),
            "invalid_char_literal.missing_closing_quote",
            missing_quote_message,
        ),
        (
            "letter = 'ab'",
            (11, 12),
            "invalid_char_literal.unexpected_scalar",
            extra_scalar_message,
        ),
        (
            "letter = '🦋b'",
            (14, 15),
            "invalid_char_literal.unexpected_scalar",
            extra_scalar_message,
        ),
        (
            "letter = 'a\u{0301}'",
            (11, 13),
            "invalid_char_literal.unexpected_scalar",
            extra_scalar_message,
        ),
        (
            r"letter = '\t🦋'",
            (12, 16),
            "invalid_char_literal.unexpected_scalar",
            extra_scalar_message,
        ),
    ] {
        assert_char_literal_error(source, range, key, Some(message));
    }
}

#[test]
fn character_literals_reject_the_legacy_backslash_and_apostrophe_spellings() {
    assert_char_literal_error(
        r"letter = '\'",
        (12, 12),
        "invalid_char_literal.missing_closing_quote",
        None,
    );
    assert_char_literal_error("letter = '''", (9, 11), "invalid_char_literal.empty", None);
}

#[test]
fn character_literals_diagnose_unsupported_and_incomplete_escapes() {
    for (source, escaped) in [
        (r"letter = '\q'", 'q'),
        (r"letter = '\0'", '0'),
        (r"letter = '\x41'", 'x'),
        (r"letter = '\u{41}'", 'u'),
        (r#"letter = '\"'"#, '"'),
        (r"letter = '\🦋'", '🦋'),
    ] {
        assert_char_literal_error(
            source,
            (10, 11 + escaped.len_utf8() as u32),
            "invalid_char_literal.unsupported_escape",
            None,
        );
    }
    assert_char_literal_error(
        "letter = '\\",
        (10, 11),
        "invalid_char_literal.trailing_backslash",
        None,
    );
}

#[test]
fn character_literals_cannot_cross_physical_line_endings() {
    for line_break in ["\n", "\r", "\r\n"] {
        assert_char_literal_error(
            &format!("letter = '{line_break}'"),
            (10, 10 + line_break.len() as u32),
            "invalid_char_literal.physical_newline",
            None,
        );
        assert_char_literal_error(
            &format!("letter = '\\{line_break}'"),
            (10, 11),
            "invalid_char_literal.escaped_physical_newline",
            None,
        );
        assert_char_literal_error(
            &format!("letter = 'a{line_break}next = 'b'"),
            (11, 11),
            "invalid_char_literal.missing_closing_quote_before_line_break",
            None,
        );
    }
}

#[test]
fn character_literals_decode_exactly_one_unicode_scalar() {
    for (source, character, range) in [
        ("letter = '🦋'", '🦋', (9, 15)),
        ("letter = '\t'", '\t', (9, 12)),
        ("letter = '\"'", '"', (9, 12)),
        ("letter = '\u{2028}'", '\u{2028}', (9, 14)),
        (r"letter = '\\'", '\\', (9, 13)),
        (r"letter = '\''", '\'', (9, 13)),
        (r"letter = '\n'", '\n', (9, 13)),
        (r"letter = '\r'", '\r', (9, 13)),
        (r"letter = '\t'", '\t', (9, 13)),
    ] {
        let (lexed, _) = tokenize_source(source);
        let token = token_refs(lexed.tokens.as_ref())
            .find(|token| token.tag() == TokenTag::CHAR_LITERAL)
            .expect("a one-scalar literal should emit a character token");
        assert_eq!(token.char_value(), Some(character), "{source:?}");
        assert_eq!(token_byte_range(token), range, "{source:?}");
    }
}

#[test]
fn character_literals_leave_adjacent_token_boundaries_intact() {
    // Concatenate without trivia to test only lexing, not expression grammar.
    let (lexed, _) = tokenize_source(concat!(r"'\\'", r"'\''", "'🦋'"));
    let mut tokens = token_refs(lexed.tokens.as_ref());
    assert_eq!(
        tokens.next().map(|token| token.tag()),
        Some(TokenTag::MODULE_START)
    );

    for (value, span) in [('\\', (0, 4)), ('\'', (4, 8)), ('🦋', (8, 14))] {
        let token = tokens
            .next()
            .expect("each adjacent literal has its own token");
        assert_eq!(token.char_value(), Some(value));
        assert_eq!(token_byte_range(token), span);
    }

    assert_eq!(tokens.next().map(|token| token.tag()), Some(TokenTag::EOF));
}

#[test]
fn malformed_and_unclosed_diagnostics_keep_recorded_byte_ranges() {
    let string_source = "prefix = 1\r\nvalue = \"authored text";
    let (string_diagnostic, _string_table) = tokenize_source_error(string_source);

    assert_eq!(
        first_diagnostic_view(&string_diagnostic).descriptor().code,
        "MOTH-SYNTAX-0006",
    );
    let (string_start, string_end) = diagnostic_byte_range(&string_diagnostic);
    assert_eq!(
        string_source.get(string_start as usize..string_end as usize),
        Some("\"authored text"),
        "unterminated-string diagnostics must retain the authored byte range"
    );
    let string_line_starts = line_start_offsets(string_source);
    let string_line_index = LineIndex::new(string_source, &string_line_starts);

    assert_eq!(string_line_index.line_of_offset(string_start), Some(1));
    assert_eq!(string_line_index.line_of_offset(string_end), Some(1));

    // The lexer's own end-of-source path: a style directive name that never arrives.
    let template_source = "prefix = 1\r\nvalue = [$";
    let (template_diagnostic, _template_string_table) = tokenize_source_error(template_source);

    assert_eq!(
        first_diagnostic_view(&template_diagnostic)
            .descriptor()
            .code,
        "MOTH-SYNTAX-0017",
    );
    let (template_start, template_end) = diagnostic_byte_range(&template_diagnostic);
    assert_eq!(
        template_source.get(template_start as usize..template_end as usize),
        Some("$"),
        "an end-of-source diagnostic names the authored character it could not complete"
    );

    let template_line_starts = line_start_offsets(template_source);
    let template_line_index = LineIndex::new(template_source, &template_line_starts);

    assert_eq!(
        template_line_index.line_of_offset(template_start),
        Some(1),
        "the reported range belongs to the line the author left unfinished"
    );
}

/// The token span is resolved against the producer's exact byte table, and the recovered slice is
/// compared against the lexeme the author wrote.
///
/// Token starts must not run backwards, but they may leave gaps, which is where the tokenizer
/// skipped trivia.
#[test]
fn every_token_span_matches_authored_bytes() {
    let source =
        "name = \"café😀\"\r\nvalue = \"quoted\"\rbody = [$md:\nbody\r]\n[1 -- skipped]\nlast = 2";
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_path = path_fork
        .try_intern_portable_path("span-bridge.moth", &mut string_table)
        .expect("test path fits");
    let mut span_builder = ExtendedSpanBuilder::new();
    let file_tokens = tokenize(
        source,
        source_path,
        TokenizerEntryMode::SourceFile,
        &frontend_test_style_directives(),
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    )
    .expect("span bridge fixture should tokenize");
    let resolver = span_builder.resolver();

    assert!(
        token_refs(file_tokens.tokens.as_ref()).any(|token| token.tag() == TokenTag::TEMPLATE_HEAD)
    );
    assert!(
        token_refs(file_tokens.tokens.as_ref())
            .any(|token| token.tag() == TokenTag::STRING_SLICE_LITERAL)
    );

    let mut previous_end = 0u32;
    let authored: Vec<&str> = token_refs(file_tokens.tokens.as_ref())
        .map(|token| {
            let resolved = token.span().resolve_with(resolver);
            assert!(
                resolved.start() >= previous_end,
                "{:?} must not start before the previous token ended",
                token.tag()
            );
            previous_end = resolved.end();

            source
                .get(resolved.start() as usize..resolved.end() as usize)
                .expect("a span must name a character-boundary range of its own source")
        })
        .collect();

    assert_eq!(
        authored,
        vec![
            "", // ModuleStart, before any authored byte
            "name",
            "=",
            "\"café😀\"", // an astral scalar inside the quoted span
            "\r\n",
            "value",
            "=",
            "\"quoted\"",
            "\r", // a bare carriage return ends the line on its own
            "body",
            "=",
            "[",
            "$md",
            ":",
            "\nbody\r", // template body text spanning a bare carriage return
            "]",
            "\n",
            "[",
            "1",
            "]", // anchored past the skipped comment
            "\n",
            "last",
            "=",
            "2",
            "", // Eof
        ],
        "resolved spans must slice the authored lexemes"
    );
}

#[test]
fn extended_token_span_resolves_exactly_through_live_builder() {
    let quoted = "x".repeat(1500);
    let source = format!("value = \"{quoted}\"");
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_path = path_fork
        .try_intern_portable_path("long-token.moth", &mut string_table)
        .expect("test path fits");
    let mut span_builder = ExtendedSpanBuilder::new();
    let file_tokens = tokenize(
        &source,
        source_path,
        TokenizerEntryMode::SourceFile,
        &frontend_test_style_directives(),
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    )
    .expect("long token should tokenize");
    let resolver = span_builder.resolver();
    let token = token_refs(file_tokens.tokens.as_ref())
        .find(|token| token.tag() == TokenTag::STRING_SLICE_LITERAL)
        .expect("long string token");
    let resolved = token.span().resolve_with(resolver);

    assert_eq!(
        span_builder.len(),
        1,
        "the long string is the only token past the inline length limit, so it owns the one row"
    );
    let expected_start = source.find('"').expect("quoted token start") as u32;
    assert_eq!(resolved.start(), expected_start);
    assert_eq!(resolved.end(), expected_start + quoted.len() as u32 + 2);
    assert_eq!(
        resolved.end() - resolved.start(),
        u32::try_from(quoted.len() + 2).expect("fixture length fits in u32")
    );
}

#[test]
fn lexical_failure_retains_extended_token_span_builder_rows() {
    let quoted = "x".repeat(1500);
    let source = format!("value = \"{quoted}\"'");
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_path = path_fork
        .try_intern_portable_path("failed-long-token.moth", &mut string_table)
        .expect("test path fits");
    let canonical_path = path_fork.render_native(source_path, &string_table, &mut Vec::new());
    let sources =
        SourceDatabase::build([&canonical_path], &canonical_path, None, &mut string_table)
            .expect("the physical fixture should register");
    let expected_file_id = sources
        .get_by_canonical_path(&canonical_path)
        .expect("the fixture should have a source identity")
        .id;

    let mut span_builder = ExtendedSpanBuilder::new();
    let Err(diagnostic) = tokenize(
        &source,
        source_path,
        TokenizerEntryMode::SourceFile,
        &frontend_test_style_directives(),
        &mut string_table,
        &mut path_fork,
        expected_file_id,
        &mut span_builder,
    ) else {
        panic!("the malformed trailing character should abort tokenization");
    };
    let diagnostic = expect_lexical_diagnostic(diagnostic);

    let eof = source.len() as u32;
    assert_eq!(diagnostic_byte_range(&diagnostic), (eof, eof));
    assert_eq!(
        span_builder.len(),
        1,
        "the already-emitted long string token must retain its extended row on failure"
    );

    // Encode the expected long range at index zero in an independent builder, then resolve that
    // handle through the failure's retained builder. This checks the row's exact range rather than
    // only proving that some capacity was retained.
    let mut probe_builder = ExtendedSpanBuilder::new();
    let expected_span = LocalSpan::exact(8, (quoted.len() + 2) as u32, &mut probe_builder)
        .expect("the expected long string range should be representable");
    let resolved = expected_span.resolve_with(span_builder.resolver());
    assert_eq!(resolved.start(), 8);
    assert_eq!(resolved.end(), (8 + quoted.len() + 2) as u32);
}

#[test]
fn diagnostic_span_allocates_exactly_when_needed() {
    let source = "x".repeat(3000);
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut stream = TokenStream::new(
        &source,
        SourceId::COMPILATION_ROOT,
        TokenizerEntryMode::SourceFile,
        &mut span_builder,
    );

    for _ in 0..1500 {
        stream.next();
    }
    stream.start_byte_offset = 0;
    stream
        .emit_string_literal(StringId::from_index(0))
        .expect("the long authored string token should encode");
    assert_eq!(
        stream.extended_span_builder.len(),
        1,
        "the long authored token should require one extended row"
    );

    for _ in 0..1500 {
        stream.next();
    }
    let diagnostic_span = stream
        .source_span_for_bytes(1500, 3000)
        .expect("the diagnostic range should be representable");
    let diagnostic_range = diagnostic_span
        .local()
        .resolve_with(stream.extended_span_builder.resolver());
    assert_eq!(
        (diagnostic_range.start(), diagnostic_range.end()),
        (1500, 3000)
    );
    assert_eq!(
        stream.extended_span_builder.len(),
        2,
        "the authored token and exact diagnostic range each retain their extended row"
    );
}

/// The returned diagnostic keeps exact UTF-8 bounds after a long token has used the original table.
#[test]
fn preparation_diagnostics_carry_exact_spans_through_the_original_builder() {
    let quoted = "😀".repeat(600);
    let source = format!("value = \"{quoted}\"\nx = \"\\🦋");
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_path = path_fork
        .try_intern_portable_path("diagnosed-long-token.moth", &mut string_table)
        .expect("test path fits");
    let canonical_path = path_fork.render_native(source_path, &string_table, &mut Vec::new());
    let sources =
        SourceDatabase::build([&canonical_path], &canonical_path, None, &mut string_table)
            .expect("the physical fixture should register");
    let file_id = sources
        .get_by_canonical_path(&canonical_path)
        .expect("the fixture should have a source identity")
        .id;

    let mut span_builder = ExtendedSpanBuilder::new();
    let diagnostic = tokenize(
        &source,
        source_path,
        TokenizerEntryMode::SourceFile,
        &frontend_test_style_directives(),
        &mut string_table,
        &mut path_fork,
        file_id,
        &mut span_builder,
    )
    .expect_err("the unsupported escape should abort tokenization");
    let diagnostic = expect_lexical_diagnostic(diagnostic);
    let diagnostic_view = first_diagnostic_view(&diagnostic);
    let facts = diagnostic_view
        .family_view::<InvalidStringEscapeView>()
        .expect("the diagnostic is an invalid string escape");
    assert_eq!(facts.reason, InvalidStringEscapeCode::UnsupportedEscape);
    assert_eq!(facts.escaped, '🦋');
    assert_eq!(
        span_builder.len(),
        1,
        "the preceding long token uses an extended row"
    );

    let expected_start = source
        .find("\\🦋")
        .expect("fixture should contain the escape") as u32;
    let expected_end = expected_start + "\\🦋".len() as u32;
    let span = match diagnostic_view.primary_site() {
        SiteRef::Local(span) => span,
        SiteRef::Foreign { .. } => panic!("tokenize must capture a local source span"),
        SiteRef::Absent => panic!("tokenize must capture its diagnosed range"),
    };
    assert_eq!(span.source(), file_id);
    let resolved = span.local().resolve_with(span_builder.resolver());
    assert_eq!(
        (resolved.start(), resolved.end()),
        (expected_start, expected_end),
    );

    let mut database_builder = SourceDatabaseBuilder::new(sources);
    database_builder
        .sources_mut()
        .retain_text(file_id, source.clone())
        .expect("the diagnosed source should retain its snapshot");
    database_builder.retain_span_builder(file_id, span_builder);
    database_builder
        .finish_source(file_id)
        .expect("the tokenizer fixture should finalize after its producer returns");
    database_builder
        .assemble_finalized_tables()
        .expect("the frozen tokenizer span table should assemble");
    let installed = database_builder
        .finish()
        .expect("the already-finalized source table should validate");
    let resolved = span.byte_range(&installed);
    assert_eq!(
        (resolved.start(), resolved.end()),
        (expected_start, expected_end)
    );
    assert_eq!(
        &source[resolved.start() as usize..resolved.end() as usize],
        "\\🦋"
    );
}

/// Canonical token payloads retain their typed values and authored spans.
///
/// WHAT: lexes numeric literals (signed, separator, exponent), an authored path, two string
/// shapes, a char and a bool through `tokenize`, then inspects each source-owned token directly.
/// WHY: lexer tests must exercise the compact canonical store and inspect typed payloads directly.
#[test]
fn lexed_canonical_shapes_retain_typed_payloads() {
    // The raw-string branch runs before trivia skipping, so a backtick reached after same-line
    // whitespace is not recognized as a raw literal in code mode; the raw token leads the source.
    let (file_tokens, string_table) = tokenize_source(
        "`raw`\nvalue = -1_000\nsecond = 1.0e-10\npath = @core/math\ntext = \"text\"\nletter = 'q'\nflag = true\n",
    );
    let owner = file_tokens.tokens.as_ref();

    assert!(owner.len() >= 2);
    assert_eq!(
        file_tokens.file_id,
        owner.source(),
        "canonical token owner must retain the lexer's source identity"
    );

    let mut saw_negative_numeric = false;
    let mut saw_separator_numeric = false;
    let mut saw_exponent_numeric = false;
    let mut saw_path = false;
    let mut saw_quoted_string = false;
    let mut saw_raw_string = false;
    let mut saw_char = false;
    let mut saw_bool = false;

    for (index, token) in token_refs(owner).enumerate() {
        let token_index = TokenIndex::try_from_index(index).expect("fixture range fits");
        assert_eq!(
            token.index(),
            token_index,
            "canonical index mismatch at {index}"
        );
        match token.tag() {
            TokenTag::SYMBOL | TokenTag::STYLE_DIRECTIVE => {
                let id = token
                    .string_id()
                    .expect("string-shaped token must carry a handle");
                string_table.resolve(id);
            }
            TokenTag::STRING_SLICE_LITERAL | TokenTag::RAW_STRING_LITERAL => {
                let id = token
                    .string_id()
                    .expect("literal token must carry a handle");
                let text = string_table.resolve(id);
                if token.tag() == TokenTag::STRING_SLICE_LITERAL {
                    if text == "text" {
                        saw_quoted_string = true;
                    }
                } else if text == "raw" {
                    saw_raw_string = true;
                }
            }
            TokenTag::NUMERIC_LITERAL => {
                let numeric = numeric_payload(token).expect("numeric token must carry a literal");
                let source_text = string_table.resolve(numeric.source_text);
                let normalized_text = string_table.resolve(numeric.normalized_text);
                if numeric.sign == NumericLiteralSign::Negative {
                    saw_negative_numeric = true;
                    assert_eq!(source_text, "-1_000");
                }
                if normalized_text == "1000" {
                    saw_separator_numeric = true;
                }
                if normalized_text == "1.0e-10" {
                    saw_exponent_numeric = true;
                }
            }
            TokenTag::PATH => {
                let path_id = token
                    .path_syntax_id()
                    .expect("path token must carry a path handle");
                file_tokens
                    .path_syntax
                    .try_path(path_id)
                    .expect("path handle must resolve in the lexer's source table");
                saw_path = true;
            }
            TokenTag::CHAR_LITERAL => {
                assert_eq!(token.char_value(), Some('q'));
                saw_char = true;
            }
            TokenTag::BOOL_LITERAL => {
                assert_eq!(token.bool_value(), Some(true));
                saw_bool = true;
            }
            _ => {}
        }
    }

    assert!(
        saw_negative_numeric,
        "the fixture must contain a signed numeric literal"
    );
    assert!(
        saw_separator_numeric,
        "the fixture must contain a separator literal"
    );
    assert!(
        saw_exponent_numeric,
        "the fixture must contain an exponent literal"
    );
    assert!(saw_path, "the fixture must contain an authored path");
    assert!(
        saw_quoted_string,
        "the fixture must contain a quoted string literal"
    );
    assert!(
        saw_raw_string,
        "the fixture must contain a raw string literal"
    );
    assert!(saw_char, "the fixture must contain a char literal");
    assert!(saw_bool, "the fixture must contain a bool literal");
}

/// Token-count exhaustion stays on the typed user diagnostic lane without huge allocation.
///
/// WHAT: exercises the production half-open token-store count predicate at its maximum and
///       immediate overflow, keeps the distinct zero-based token-index and one-based numeric
///       handle domain edges visible, and proves the builder's capacity lane maps to
///       `SourceSpanCapacityResource::Token` through `map_source_token_build_error`.
/// WHY: the lexer reports `SourceTokenBuildError::Capacity` as a user diagnostic while malformed
///      trusted records stay infrastructure failures; allocating billions of tokens to reach the
///      edge would be absurd, so the bounded domain-plus-mapping check is the contract.
#[test]
fn token_count_exhaustion_reports_a_typed_user_capacity_diagnostic() {
    use crate::compiler_frontend::numeric_text::store::NumericLiteralId;

    let max_store_length = u32::MAX as usize;
    assert!(
        token_store_length_fits(max_store_length),
        "u32::MAX is the largest valid half-open token-store length"
    );
    assert!(
        token_store_append_fits(max_store_length - 1),
        "a store at u32::MAX - 1 may accept one append"
    );
    assert!(
        !token_store_append_fits(max_store_length),
        "an append resulting in u32::MAX + 1 tokens must be rejected"
    );
    let max_plus_one = max_store_length
        .checked_add(1)
        .expect("this target must represent the first invalid token-store length");
    assert!(
        !token_store_length_fits(max_plus_one),
        "the resulting length u32::MAX + 1 must be rejected"
    );

    assert!(
        TokenIndex::try_from_index(u32::MAX as usize).is_some(),
        "the token domain addresses its own maximum index"
    );
    assert_eq!(
        TokenIndex::try_from_index(max_plus_one),
        None,
        "the token index domain cannot address another token past its u32 domain"
    );
    assert_eq!(
        NumericLiteralId::try_from_index(u32::MAX as usize),
        None,
        "the positional numeric handle domain ends where the staged lane overflows"
    );

    let failure = map_source_token_build_error(SourceTokenBuildError::Capacity);
    let diagnostic = match failure {
        TokenizeFailure::Diagnosed(diagnostic) => diagnostic,
        TokenizeFailure::Infrastructure(error) => {
            panic!("capacity must map to the user lane, found infrastructure: {error:?}")
        }
    };
    let diagnostics = compact_bag_for_test(DiagnosticBag::from(diagnostic), None);
    let diagnostic = first_diagnostic_view(&diagnostics);
    assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0036");
    let facts = diagnostic
        .family_view::<SourceSpanCapacityView>()
        .expect("the diagnostic is a source-span capacity failure");
    assert_eq!(facts.resource, SourceSpanCapacityResource::Token);
}

/// A malformed trusted compact payload stays on the infrastructure invariant lane.
///
/// WHAT: pushes the absent path handle through the canonical source-token builder and asserts
///       `SourceTokenBuildError::Invariant`, not the capacity lane.
/// WHY: capacity exhaustion is user-controlled and diagnosed; a trusted record that cannot pack
///      is a compiler invariant violation and must never surface as a user diagnostic.
#[test]
fn malformed_trusted_record_reports_the_invariant_lane() {
    let source = SourceId::COMPILATION_ROOT;
    let malformed = PathSyntaxId::NONE;
    let mut builder = SourceTokensBuilder::with_capacity(source, 1);
    match builder.push_payload(
        TokenTag::PATH,
        0,
        malformed.raw(),
        LocalSpan::source_start(),
    ) {
        Err(SourceTokenBuildError::Invariant(_)) => {}
        Err(SourceTokenBuildError::Capacity) => {
            panic!("malformed trusted record must not report the capacity lane")
        }
        Ok(()) => panic!("absent path handle must not pack"),
    }
}

/// A path and the symbol selected from it stay separate tokens with no lexical glue.
///
/// WHAT: `@math square(12)` lexes as PATH, SYMBOL, call suffix.
/// WHY: expression-qualified references reuse the existing dependency path and symbol tokens; a
///      new token kind or a lexer-level pair would fork the path parser and the dependency clause
///      syntax the language already owns.
#[test]
fn qualified_reference_path_and_selected_symbol_are_separate_tokens() {
    let source = "@math square(12)\n";
    let (file_tokens, string_table) = tokenize_source(source);
    let tokens = file_tokens.tokens.as_ref();

    let path = token_at(tokens, 1);
    assert_eq!(path.tag(), TokenTag::PATH);
    assert!(
        token_has_path_payload(path),
        "the dependency path must carry its authored path row"
    );
    let selected = token_at(tokens, 2);
    assert_eq!(selected.tag(), TokenTag::SYMBOL);
    assert!(
        token_string_is(selected, &string_table, "square"),
        "the selected name must keep its authored spelling"
    );
    assert_eq!(token_at(tokens, 3).tag(), TokenTag::OPEN_PARENTHESIS);
}

#[test]
fn a_single_colon_after_a_path_still_opens_the_template_body() {
    let source = "fragment = [@icons/logo.svg: body]";
    let (file, _) = tokenize_source(source);
    let path = find_token_index(&file.tokens, |token| token.tag() == TokenTag::PATH);
    let delimiter = token_at(&file.tokens, path + 1);
    assert_eq!(delimiter.tag(), TokenTag::START_TEMPLATE_BODY);
    let start = source.find(':').unwrap() as u32;
    assert_eq!(token_byte_range(delimiter), (start, start + 1));
}

#[test]
fn config_path_requires_an_attached_separator_and_digit_initial_build() {
    for source in [
        "@renderer::",
        "@renderer::🦋",
        "@renderer:: 2027.2",
        "@renderer \t::🦋",
        "@renderer ::2027.2",
    ] {
        let (diagnostics, _) =
            tokenize_source_error_in_mode(source, TokenizerEntryMode::ProjectConfig);
        let diagnostic = first_diagnostic_view(&diagnostics);
        assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0019", "{source}");
        assert_eq!(
            diagnostic.reason_key(),
            Some("invalid_dependency_clause.expected_build_qualifier"),
            "{source}"
        );
        let start = source.find("::").unwrap() as u32;
        assert_eq!(
            diagnostic_byte_range(&diagnostics),
            (start, start + 2),
            "{source}"
        );
    }
}

#[test]
fn config_path_retains_the_lossless_build_qualifier_as_path_syntax() {
    let source = "@renderer::2027.2.0-preview_1 as graphics\n@audio::2027.2-debug-- 🦋\n";
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut spans = ExtendedSpanBuilder::new();
    let file = tokenize(
        source,
        PathId::ROOT,
        TokenizerEntryMode::ProjectConfig,
        &StyleDirectiveRegistry::built_ins(),
        &mut strings,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut spans,
    )
    .unwrap();
    let path = token_at(&file.tokens, 1);
    let qualifier = file
        .path_syntax
        .build_qualifier(path.path_syntax_id().unwrap())
        .unwrap();
    assert_eq!(&*qualifier.spelling, "2027.2.0-preview_1");
    let text = |span| {
        let range =
            SourceSpan::new(file.file_id, span).resolve_with(spans.resolver_for(file.file_id));
        &source[range.start() as usize..range.end() as usize]
    };
    assert_eq!(text(path.span()), "@renderer::2027.2.0-preview_1");
    assert_eq!(text(qualifier.path_span), "@renderer");
    assert_eq!(text(qualifier.span), "2027.2.0-preview_1");
    assert_eq!(token_at(&file.tokens, 2).tag(), TokenTag::AS);
    let alias = token_at(&file.tokens, 3);
    assert!(token_string_is(alias, &strings, "graphics"));
    assert_eq!(text(alias.span()), "graphics");

    let commented_path = token_at(&file.tokens, 5);
    let qualifier = file
        .path_syntax
        .build_qualifier(commented_path.path_syntax_id().unwrap())
        .unwrap();
    assert_eq!(text(commented_path.span()), "@audio::2027.2-debug");
    assert_eq!(&*qualifier.spelling, "2027.2-debug");
}

#[test]
fn file_selectors_retain_shape_and_values_on_the_path_token() {
    use FileView::{Bytes, Content, Url, Utf8};
    let record = |views: &[FileView]| {
        let mut set = FileViewSet::default();
        for view in views {
            assert!(set.insert(*view));
        }
        FileSelection::Record(set)
    };
    for (selector, expected) in [
        ("::Content", FileSelection::Direct(Content)),
        ("::Utf8", FileSelection::Direct(Utf8)),
        ("::Bytes", FileSelection::Direct(Bytes)),
        ("::File()", record(&[])),
        ("::File(Url)", record(&[Url])),
        ("::File(Bytes, Content,)", record(&[Content, Bytes])),
        (
            "::File(\n    Url, -- a comment\n    Utf8,\n    Bytes,\n    Content,\n)",
            record(&FileView::ALL),
        ),
    ] {
        let path = "@\"été 1\"/guide.en.mtf";
        let source = format!("[{path}{selector}: body]");
        let (file, _) = tokenize_source(&source);
        let index = find_token_index(&file.tokens, |token| token.tag() == TokenTag::PATH);
        let token = token_at(&file.tokens, index);
        assert_eq!(
            file.path_syntax
                .file_selection(token.path_syntax_id().unwrap()),
            Some(expected),
            "{selector}"
        );
        assert_eq!(
            token_byte_range(token),
            (1, 1 + (path.len() + selector.len()) as u32),
            "{selector}"
        );
        assert_eq!(
            token_at(&file.tokens, index + 1).tag(),
            TokenTag::START_TEMPLATE_BODY,
            "{selector}"
        );
    }
}

#[test]
fn malformed_file_selectors_name_the_exact_site() {
    // The caret text marks the first occurrence after the path's extension.
    for (source, reason, text) in [
        ("x = @a.txt ::Utf8", "detached", "::"),
        ("x = @a.txt:: Utf8", "detached", "::"),
        ("x = @a.txt::", "detached", "::"),
        ("x = @renderer \t::2026.32.0", "detached", "::"),
        ("x = @icons/logo.svg::2027.2", "unknown_selector", "2027"),
        ("x = @a.txt::Nope", "unknown_selector", "Nope"),
        ("x = @a.txt::content", "unknown_selector", "content"),
        ("x = @a.txt::stem", "unknown_selector", "stem"),
        ("x = @a.txt::Url", "url_needs_record", "Url"),
        ("x = @a.txt::File", "record_needs_parentheses", "File"),
        ("x = @a.txt::File ()", "record_needs_parentheses", "File"),
        ("x = @a.txt::Utf8()", "arguments_not_allowed", "Utf8"),
        ("x = @a.txt::File(All)", "unknown_representation", "All"),
        ("x = @a.txt::File([Utf8])", "unknown_representation", "["),
        ("x = @a.txt::File(, Utf8)", "unknown_representation", ","),
        ("x = @a.txt::File(Utf8 = 1)", "expected_comma_or_close", "="),
        (
            "x = @a.txt::File(Utf8 Bytes)",
            "expected_comma_or_close",
            "B",
        ),
        ("x = @a.txt::Utf8::Bytes", "chained", "::Bytes"),
        ("x = @a.txt::File()::Utf8", "chained", "::Utf8"),
        ("x = @a.txt::File() ::Bytes", "chained", "::Bytes"),
    ] {
        let (diagnostics, _) = tokenize_source_error(source);
        let diagnostic = first_diagnostic_view(&diagnostics);
        assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0043", "{source}");
        assert_eq!(
            diagnostic.reason_key(),
            Some(format!("invalid_file_selector.{reason}").as_str()),
            "{source}"
        );
        let selector = source.find("::").unwrap();
        let start = selector + source[selector..].find(text).unwrap();
        let length = if reason == "chained" { 2 } else { text.len() };
        assert_eq!(
            diagnostic_byte_range(&diagnostics),
            (start as u32, (start + length) as u32),
            "{source}"
        );
    }
}

#[test]
fn malformed_generated_links_name_the_exact_site() {
    for (source, reason, text) in [
        ("x = @::", "invalid_key", "::"),
        ("x = @blog:: hello", "invalid_file_selector", "::"),
        ("x = @/:: hello", "invalid_key", "::"),
        ("x = @::a/b", "invalid_key", "a"),
        ("x = @::50%", "invalid_key", "50%"),
        ("x = @::con", "invalid_key", "con"),
        ("x = @::a.", "invalid_key", "a."),
        ("x = @./blog::a", "invalid_family", "@./blog"),
        ("x = @/../blog::a", "invalid_family", "@/../blog"),
    ] {
        let (diagnostics, _) = tokenize_source_error(source);
        let diagnostic = first_diagnostic_view(&diagnostics);
        if reason == "invalid_file_selector" {
            assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0043", "{source}");
        } else {
            assert_eq!(diagnostic.descriptor().code, "MOTH-RULE-0095", "{source}");
            assert_eq!(
                diagnostic.reason_key(),
                Some(format!("generated_link.{reason}").as_str()),
                "{source}"
            );
        }
        let start = source.find(text).unwrap();
        assert_eq!(
            diagnostic_byte_range(&diagnostics),
            (start as u32, (start + text.len()) as u32),
            "{source}"
        );
    }
}

#[test]
fn a_repeated_representation_labels_both_sites() {
    let source = "x = @a.txt::File(Utf8, Bytes, Utf8)";
    let (diagnostics, _) = tokenize_source_error(source);
    let diagnostic = first_diagnostic_view(&diagnostics);
    assert_eq!(
        diagnostic.reason_key(),
        Some("invalid_file_selector.duplicate_representation")
    );
    let last = source.rfind("Utf8").unwrap() as u32;
    assert_eq!(diagnostic_byte_range(&diagnostics), (last, last + 4));
    let first = source.find("Utf8").unwrap() as u32;
    let label = diagnostic
        .durable_labels()
        .next()
        .expect("the first use is labelled");
    let (SiteRef::Local(span) | SiteRef::Foreign { span, .. }) = label.site else {
        panic!("the first use keeps its span");
    };
    assert_eq!(span_byte_range(span.local()), (first, first + 4));
}

/// A physical newline keeps a following symbol or `::` outside the path.
#[test]
fn a_newline_ends_the_path_before_following_tokens() {
    for (source, follower) in [
        ("@math\nsquare\n", TokenTag::SYMBOL),
        ("@math\n::Square\n", TokenTag::DOUBLE_COLON),
        ("@math\r ::Square\n", TokenTag::DOUBLE_COLON),
    ] {
        let (file, _) = tokenize_source(source);
        assert_eq!(token_at(&file.tokens, 1).tag(), TokenTag::PATH, "{source}");
        assert_eq!(
            token_at(&file.tokens, 2).tag(),
            TokenTag::NEWLINE,
            "{source}"
        );
        assert_eq!(token_at(&file.tokens, 3).tag(), follower, "{source}");
    }
}
