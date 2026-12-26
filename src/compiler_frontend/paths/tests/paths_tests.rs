//! Path-only syntax tests.

use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::compiler_bug::CompilerBugReport;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::InvalidPathView;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::compiler_messages::{DiagnosticBag, PathKind};
use crate::compiler_frontend::source::{
    ExtendedSpanBuilder, LocalSpan, SourceDatabase, SourceDatabaseBuilder, SourceId, SourceSpan,
};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::lexer::{LexedSource, TokenizeFailure, tokenize};
use crate::compiler_frontend::tokenizer::tokens::{
    SourceTokens, TokenRange, TokenRef, TokenTag, TokenizerEntryMode,
};

fn token_refs(tokens: &SourceTokens) -> impl Iterator<Item = TokenRef<'_>> {
    let range: TokenRange = tokens
        .full_range()
        .expect("path fixture token stream must expose a checked full range");
    let mut cursor = tokens
        .cursor(range)
        .expect("path fixture token range must construct a canonical cursor");
    let mut finished = false;
    std::iter::from_fn(move || {
        if finished {
            return None;
        }
        let token = cursor.advance()?;
        finished = token.is_eof();
        Some(token)
    })
}

fn path_token(tokens: &LexedSource) -> TokenRef<'_> {
    token_refs(tokens.tokens.as_ref())
        .find(|token| token.tag() == TokenTag::PATH)
        .expect("path token")
}

fn tokenize_source(
    source: &str,
    span_builder: &mut ExtendedSpanBuilder,
) -> (LexedSource, StringTable, PathInternerFork) {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_path = path_fork
        .try_intern_portable_path("test.moth", &mut string_table)
        .expect("test path fits");
    let tokens = tokenize(
        source,
        source_path,
        TokenizerEntryMode::SourceFile,
        &StyleDirectiveRegistry::built_ins(),
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        span_builder,
    )
    .expect("source should tokenize");
    (tokens, string_table, path_fork)
}

fn tokenize_source_with_id(
    source: &str,
    span_builder: &mut ExtendedSpanBuilder,
    source_id: SourceId,
) -> (LexedSource, StringTable) {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_path = path_fork
        .try_intern_portable_path("test.moth", &mut string_table)
        .expect("test path fits");
    let tokens = tokenize(
        source,
        source_path,
        TokenizerEntryMode::SourceFile,
        &StyleDirectiveRegistry::built_ins(),
        &mut string_table,
        &mut path_fork,
        source_id,
        span_builder,
    )
    .expect("source should tokenize");
    (tokens, string_table)
}

#[test]
fn path_token_terminates_at_unquoted_whitespace() {
    let mut span_builder = ExtendedSpanBuilder::new();
    let (tokens, string_table, path_fork) = tokenize_source("@core/math sin\n", &mut span_builder);
    let path_token = path_token(&tokens);
    let path_id = path_token
        .path_syntax_id()
        .expect("path token should carry a path syntax handle");
    let path_root = tokens
        .path_syntax
        .try_path(path_id)
        .expect("valid path handle")
        .root;
    assert_eq!(
        path_fork.render_portable(path_root, &string_table, &mut Vec::new()),
        "core/math"
    );
    assert!(token_refs(tokens.tokens.as_ref()).any(|token| {
        token.tag() == TokenTag::SYMBOL
            && token
                .string_id()
                .is_some_and(|id| string_table.resolve(id) == "sin")
    }));
}

#[test]
fn quoted_path_component_retains_whitespace() {
    let mut span_builder = ExtendedSpanBuilder::new();
    let (tokens, string_table, path_fork) =
        tokenize_source("@docs/\"my file.md\"\n", &mut span_builder);
    let path_token = path_token(&tokens);
    let path_id = path_token
        .path_syntax_id()
        .expect("path token should carry a path syntax handle");
    let path_root = tokens
        .path_syntax
        .try_path(path_id)
        .expect("valid path handle")
        .root;
    assert_eq!(
        path_fork.render_portable(path_root, &string_table, &mut Vec::new()),
        "docs/my file.md"
    );
}

#[test]
fn path_table_freeze_rejects_checked_push_and_rejects_foreign_source() {
    use crate::compiler_frontend::paths::path_syntax::{PathSyntaxError, PathSyntaxTable};

    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let root = path_fork
        .try_intern_components(&[strings.intern("core"), strings.intern("math")])
        .expect("test path fits");
    let mut table = PathSyntaxTable::with_source(SourceId::COMPILATION_ROOT);
    assert_eq!(table.owner_source(), Some(SourceId::COMPILATION_ROOT));
    assert!(!table.is_frozen());
    let id = table
        .try_push_for_source(root, SourceId::COMPILATION_ROOT, LocalSpan::source_start())
        .expect("owner push should succeed");
    assert_eq!(id.index(), Some(0));
    assert!(!id.is_none());
    let foreign = SourceId::from_index(7);
    assert!(matches!(
        table.try_push_for_source(root, foreign, LocalSpan::source_start()),
        Err(PathSyntaxError::ForeignSource { .. })
    ));
    table.freeze();
    assert!(table.is_frozen());
    assert!(
        matches!(
            table.try_push_local(root, LocalSpan::source_start()),
            Err(crate::compiler_frontend::paths::path_syntax::PathSyntaxError::Frozen)
        ),
        "a frozen source-owned table must reject another authored row on its frozen lane"
    );
}

#[test]
fn try_path_for_token_rejects_wrong_table_and_span_mismatch() {
    let mut span_builder = ExtendedSpanBuilder::new();
    let (tokens, _, _) = tokenize_source("@core/math\n", &mut span_builder);
    let path_token = path_token(&tokens);
    let path_id = path_token
        .path_syntax_id()
        .expect("path token should carry a path syntax handle");
    let token_span = path_token.source_span();

    tokens
        .path_syntax
        .try_path_for_token(path_id, token_span)
        .expect("the owning table must accept its own token");

    let panic = std::panic::catch_unwind(|| {
        tokens.path_syntax.try_path_for_token(
            crate::compiler_frontend::paths::path_syntax::PathSyntaxId::NONE,
            token_span,
        )
    })
    .expect_err("NONE is a compiler bug because try_from_raw never issues raw 0");
    let report = panic
        .downcast_ref::<CompilerBugReport>()
        .expect("compiler bug panic should carry a structured report");
    assert_eq!(report.stage, CompilerStage::DependencyResolution);
    assert!(
        report.message.as_ref().contains("PathSyntaxId::NONE"),
        "NONE must name the absent-handle invariant: {}",
        report.message
    );

    let empty_error = crate::compiler_frontend::paths::path_syntax::PathSyntaxTable::new()
        .try_path_for_token(path_id, token_span)
        .expect_err("an empty wrong table must stay an infrastructure failure");
    assert!(empty_error.message.contains("outside a table"));

    let mut other_span_builder = ExtendedSpanBuilder::new();
    let (other, _) = tokenize_source_with_id(
        "@other/path\n",
        &mut other_span_builder,
        SourceId::from_index(7),
    );
    let panic =
        std::panic::catch_unwind(|| other.path_syntax.try_path_for_token(path_id, token_span))
            .expect_err("a foreign table row must panic as a compiler bug");
    let report = panic
        .downcast_ref::<CompilerBugReport>()
        .expect("compiler bug panic should carry a structured report");
    assert_eq!(report.stage, CompilerStage::DependencyResolution);
    assert_eq!(
        report.message.as_ref(),
        "path syntax row does not belong to the consumed path token"
    );

    let mismatched_span = SourceSpan::new(path_token.source(), LocalSpan::source_start());
    let panic = std::panic::catch_unwind(|| {
        tokens
            .path_syntax
            .try_path_for_token(path_id, mismatched_span)
    })
    .expect_err("a path span mismatch must panic as a compiler bug");
    let report = panic
        .downcast_ref::<CompilerBugReport>()
        .expect("compiler bug panic should carry a structured report");
    assert_eq!(report.stage, CompilerStage::DependencyResolution);
    assert_eq!(
        report.message.as_ref(),
        "path syntax row does not belong to the consumed path token"
    );
}

#[test]
fn path_rejects_whitespace_after_introducer_or_separator() {
    for (source, expected_path_kind) in [
        ("@ docs\n", PathKind::Empty),
        ("@docs/ my\n", PathKind::TrailingSeparator),
    ] {
        let mut strings = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        let source_path = path_fork
            .try_intern_portable_path("test.moth", &mut strings)
            .expect("test path fits");
        let mut span_builder = ExtendedSpanBuilder::new();
        let error = match tokenize(
            source,
            source_path,
            TokenizerEntryMode::SourceFile,
            &StyleDirectiveRegistry::built_ins(),
            &mut strings,
            &mut path_fork,
            SourceId::COMPILATION_ROOT,
            &mut span_builder,
        ) {
            Ok(_) => panic!(
                "whitespace cannot separate a path introducer or separator from its component"
            ),
            Err(TokenizeFailure::Diagnosed(diagnostic)) => diagnostic,
            Err(TokenizeFailure::Infrastructure(error)) => {
                panic!("path fixture tokenization encountered infrastructure failure: {error:?}")
            }
        };
        let diagnostics = compact_bag_for_test(DiagnosticBag::from(error), None);
        let diagnostic = diagnostics
            .first()
            .expect("the diagnostic bag contains one record");
        assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0018");
        assert_eq!(
            diagnostic
                .family_view::<InvalidPathView>()
                .expect("the path failure remains an invalid-path diagnostic")
                .path_kind,
            expected_path_kind,
        );
    }
}

#[test]
fn path_errors_remain_structured() {
    for (source, expected) in [
        ("@/child", PathKind::OnlyRootSlashSupported),
        ("@*.mtf", PathKind::InvalidPattern),
        ("@posts/*", PathKind::InvalidPattern),
        ("@posts/**", PathKind::InvalidPattern),
        ("@posts/*.", PathKind::InvalidPattern),
        ("@posts/*.en.mtf", PathKind::InvalidPattern),
        ("@posts/*.*", PathKind::InvalidPattern),
        ("@posts/a*.mtf", PathKind::InvalidPattern),
        ("@posts/*a.mtf", PathKind::InvalidPattern),
        ("@posts/*.d/a.mtf", PathKind::InvalidPattern),
        ("@posts/\"a\"*.mtf", PathKind::InvalidPattern),
        ("@posts/\"*.mtf\"", PathKind::InvalidComponent),
    ] {
        assert_eq!(rejected_path_kind(source), expected, "{source}");
    }
}

fn rejected_path_kind(source: &str) -> PathKind {
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let source_path = path_fork
        .try_intern_portable_path("test.moth", &mut strings)
        .expect("test path fits");
    let mut span_builder = ExtendedSpanBuilder::new();
    let error = match tokenize(
        source,
        source_path,
        TokenizerEntryMode::SourceFile,
        &StyleDirectiveRegistry::built_ins(),
        &mut strings,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    ) {
        Ok(_) => panic!("{source} should fail"),
        Err(TokenizeFailure::Diagnosed(diagnostic)) => diagnostic,
        Err(TokenizeFailure::Infrastructure(error)) => {
            panic!("path fixture tokenization encountered infrastructure failure: {error:?}")
        }
    };
    let diagnostics = compact_bag_for_test(DiagnosticBag::from(error), None);
    diagnostics
        .first()
        .expect("the diagnostic bag contains one record")
        .family_view::<InvalidPathView>()
        .expect("the diagnostic is an invalid path")
        .path_kind
}

/// Long path rows retain the token's single source-owned encoding.
#[test]
fn long_multibyte_path_retains_one_original_span() {
    let path_text = format!("@docs/\"{}.md\"", "é".repeat(700));
    let source = format!("-- 🦋\n{path_text}\n");
    let mut strings = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = path_fork
        .try_intern_portable_path("long-path.moth", &mut strings)
        .expect("test path fits");
    let canonical_path = path_fork.render_native(scope, &strings, &mut Vec::new());
    let sources = SourceDatabase::build([&canonical_path], &canonical_path, None, &mut strings)
        .expect("source should register");
    let source_id = sources
        .get_by_canonical_path(&canonical_path)
        .expect("registered source")
        .id;
    let mut spans = ExtendedSpanBuilder::new();
    let tokens = tokenize(
        &source,
        scope,
        TokenizerEntryMode::SourceFile,
        &StyleDirectiveRegistry::built_ins(),
        &mut strings,
        &mut path_fork,
        source_id,
        &mut spans,
    )
    .expect("quoted multibyte path should tokenize");
    let token = path_token(&tokens);
    let path_id = token
        .path_syntax_id()
        .expect("path token should carry a path syntax handle");
    let row = tokens
        .path_syntax
        .try_path_for_token(path_id, token.source_span())
        .expect("owned path");
    assert_eq!(row.span, token.span());

    let retained_span = SourceSpan::new(token.source(), row.span);
    let mut database = SourceDatabaseBuilder::new(sources);
    database
        .sources_mut()
        .retain_text(source_id, source.clone())
        .expect("retain source snapshot");
    database.retain_span_builder(source_id, spans);
    database
        .finish_source(source_id)
        .expect("the source should finalize after tokenization");
    database
        .assemble_finalized_tables()
        .expect("the frozen token span table should assemble");
    let database = database
        .finish()
        .expect("the already-finalized source table should validate");
    let range = retained_span.byte_range(&database);
    assert_eq!(
        &source[range.start() as usize..range.end() as usize],
        path_text
    );
}
