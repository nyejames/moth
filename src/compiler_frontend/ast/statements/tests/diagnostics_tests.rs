//! Statement diagnostics retain exact source-owned byte spans.
//!
//! WHY: the plain diagnostic lane must preserve the token's authored span,
//! including multibyte source, rather than reconstructing line/column data.

use super::{unexpected_scope_close, unexpected_statement_token};
use crate::compiler_frontend::ast::ContextKind;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow::InvalidStatementPositionView;
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::compiler_messages::{DiagnosticBag, InvalidStatementPositionReason};
use crate::compiler_frontend::external_packages::{
    ExternalFunctionId, ExternalPackageRegistry, ExternalSymbolId,
};
use crate::compiler_frontend::source::{ExtendedSpanBuilder, LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tests::parse_support::{
    assert_ast_diagnostic, ast_error_label_spans, ast_error_primary_span,
    ast_first_error_rendered_message, freeze_ast_diagnostic_failure,
    parse_single_file_ast_build_result_with_registry,
};
use crate::compiler_frontend::tokenizer::lexer::{LexedSource, tokenize};
use crate::compiler_frontend::tokenizer::tokens::{TokenIndex, TokenTag, TokenizerEntryMode};

fn tokenize_source(source: &str) -> (LexedSource, StringTable) {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_path = path_fork
        .try_intern_portable_path("test.moth", &mut string_table)
        .expect("test path fits");
    let style_directives = StyleDirectiveRegistry::built_ins();
    let mut span_builder = ExtendedSpanBuilder::new();
    let lexed = tokenize(
        source,
        source_path,
        TokenizerEntryMode::SourceFile,
        &style_directives,
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    )
    .expect("statement diagnostic fixture should tokenize");

    (lexed, string_table)
}

fn token_position(tokens: &LexedSource, tag: TokenTag) -> usize {
    (0..tokens.tokens.len())
        .find_map(|index| {
            let index = TokenIndex::try_from_index(index)?;
            let token = tokens.tokens.token(index).ok()?;
            (token.tag() == tag).then_some(index.index())
        })
        .expect("statement diagnostic fixture should contain the requested token")
}

#[test]
fn unexpected_statement_token_retains_exact_multibyte_span() {
    let (tokens, mut string_table) = tokenize_source("value = \"é\"\n,\n");
    let token_position = token_position(&tokens, TokenTag::COMMA);
    let owner = &tokens.tokens;
    let range = owner
        .full_range()
        .expect("test token stream must expose a checked full range");
    let mut cursor = AstCursor::from_source_tokens(owner, range)
        .expect("test token stream must expose an AST cursor");
    cursor
        .set_position(token_position)
        .expect("the canonical cursor must seek to the requested token");
    assert_eq!(cursor.current_tag(), TokenTag::COMMA);
    let token_span = cursor.current_span();
    let diagnostic = unexpected_statement_token(&cursor, &mut string_table)
        .expect("unexpected statement token projection should stay on the diagnostic lane");
    let compact = compact_bag_for_test(DiagnosticBag::from(diagnostic), None);
    let diagnostic = compact
        .first()
        .expect("the draft compacts to a diagnostic view");
    let facts = diagnostic
        .family_view::<InvalidStatementPositionView>()
        .expect("the diagnostic is an invalid statement position");
    assert_eq!(
        facts.reason,
        InvalidStatementPositionReason::UnexpectedComma
    );
    assert!(matches!(diagnostic.primary_site(), SiteRef::Local(span) if span == token_span));
}
#[test]
fn unexpected_scope_close_retains_exact_multibyte_span() {
    let (tokens, _string_table) = tokenize_source("value = \"é\";\n");
    let token_position = token_position(&tokens, TokenTag::END);
    let owner = &tokens.tokens;
    let range = owner
        .full_range()
        .expect("test token stream must expose a checked full range");
    let mut cursor = AstCursor::from_source_tokens(owner, range)
        .expect("test token stream must expose an AST cursor");
    cursor
        .set_position(token_position)
        .expect("the canonical cursor must seek to the requested token");
    assert_eq!(cursor.current_tag(), TokenTag::END);
    let token_span = cursor.current_span();
    let diagnostic = unexpected_scope_close(&ContextKind::Expression, &cursor);
    let compact = compact_bag_for_test(DiagnosticBag::from(diagnostic), None);
    let diagnostic = compact
        .first()
        .expect("the draft compacts to a diagnostic view");
    let facts = diagnostic
        .family_view::<InvalidStatementPositionView>()
        .expect("the diagnostic is an invalid statement position");
    assert_eq!(
        facts.reason,
        InvalidStatementPositionReason::UnexpectedScopeCloseInExpression
    );
    assert!(matches!(diagnostic.primary_site(), SiteRef::Local(span) if span == token_span));
}

fn assert_external_binding_collision(source: &str, name: &str) {
    let mut registry = ExternalPackageRegistry::new();
    registry
        .register_prelude_symbol(
            "prelude_print",
            ExternalSymbolId::Function(ExternalFunctionId::IoPrint),
        )
        .unwrap();
    let failure = parse_single_file_ast_build_result_with_registry(source, registry)
        .err()
        .expect("external binding collision should fail AST construction");
    let boundary_failure = freeze_ast_diagnostic_failure(failure);
    let diagnostic = assert_ast_diagnostic(&boundary_failure, "MOTH-RULE-0002", None);
    assert_eq!(
        ast_first_error_rendered_message(&boundary_failure),
        format!(
            "Cannot declare '{name}' because that name is already visible in this scope. Moth does not allow duplicate names or shadowing."
        ),
        "{source}",
    );

    let start = source.rfind(name).unwrap() as u32;
    let span = LocalSpan::exact(start, name.len() as u32, &mut ExtendedSpanBuilder::new()).unwrap();
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(SourceSpan::new(SourceId::COMPILATION_ROOT, span)),
        "{source}",
    );
    assert!(ast_error_label_spans(diagnostic).is_empty(), "{source}");
}

#[test]
fn loop_external_binding_collisions_retain_name_spans() {
    for (source, name) in [
        ("items [I32] = [1]\nloop items |io| {\n}\n", "io"),
        (
            "items = [1]\nloop items |prelude_print| {\n}\n",
            "prelude_print",
        ),
        ("loop 0 to 2 |io| {\n}\n", "io"),
        (
            "start I32 = 0\nend I32 = 2\nloop start to end |io| {\n}\n",
            "io",
        ),
        ("loop 0 to 2 |item, prelude_print| {\n}\n", "prelude_print"),
    ] {
        assert_external_binding_collision(source, name);
    }
}

#[test]
fn option_external_capture_collisions_retain_name_spans() {
    for (source, name) in [
        ("value I32? = 1\nif value is |io| {\n}\n", "io"),
        (
            "T = {}\nSlot of T = (value T?)\nslot Slot of I32 = Slot(1)\nif slot.value {\n    case |prelude_print|: io.line(\"present\")\n    case none: io.line(\"absent\")\n}\n",
            "prelude_print",
        ),
    ] {
        assert_external_binding_collision(source, name);
    }
}

#[test]
fn choice_external_capture_collisions_retain_alias_spans() {
    assert_external_binding_collision(
        "Response = (:Ready = (amount I32))\nvalue Response = Response::Ready(1)\nif value {\n    case Ready |amount as prelude_print|: io.line(\"ready\")\n}\n",
        "prelude_print",
    );
    assert_external_binding_collision(
        "T = {}\nOutcome of T = (:Some = (value T), Empty)\norigin Outcome of I32 = Outcome::Some(1)\nif (origin) {\n    case Some |value as io|: assert(true)\n    case Empty: assert(true)\n}\n",
        "io",
    );
}

#[test]
fn catch_external_binding_collisions_retain_name_spans() {
    assert_external_binding_collision("value = 1 + 2 catch |io| then 0\n", "io");
    assert_external_binding_collision(
        "T = {}\nE = {}\nfail_value {fallback T, err E  -> T, E!:\n    return! err\n}\nvalue = fail_value(7, 1) catch |prelude_print| then 0\n",
        "prelude_print",
    );
}
