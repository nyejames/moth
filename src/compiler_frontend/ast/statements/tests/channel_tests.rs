//! Readiness binding visibility and standalone channel syntax diagnostics.

use super::*;
use crate::compiler_frontend::ast::ContextKind;
use crate::compiler_frontend::ast::module_ast::environment::TopLevelDeclarationTable;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::source::{ExtendedSpanBuilder, SourceId};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::tokenizer::lexer::tokenize;
use crate::compiler_frontend::tokenizer::tokens::TokenizerEntryMode;
use std::rc::Rc;
use std::sync::Arc;

#[test]
fn readiness_bindings_follow_scopes_and_initializer_order() {
    for (source, accepted) in [
        ("result I32 = result\n", false),
        (
            "value = load() catch |result| then 0\nio.line(result)\n",
            false,
        ),
        ("value = load() catch |result| then 0\nresult = 1\n", true),
        (
            "value = if maybe is |result| then result else result\n",
            false,
        ),
        (
            "value = if maybe is |result| then result else 0\nresult = 1\n",
            true,
        ),
        ("result I32 = 1\nio.line(result)\n", true),
        ("result ~= 0\n~result = 1\n", true),
        ("~result = 1\n", false),
        ("if {\n when result = << other: io.line(result)\n}\n", true),
        (
            "if {\n when result = << other if result: io.line(result)\n}\n",
            false,
        ),
        (
            "loop item is |result| if result { io.line(result) }\n",
            true,
        ),
        (
            "loop next() is Message |result as text| { io.line(result) }\n",
            false,
        ),
        (
            "loop next() is Message |text as result| { io.line(result) }\n",
            true,
        ),
        ("loop items |result| { io.line(result) }\n", true),
        (
            "loop items |result| { io.line(result) }\nio.line(result)\n",
            false,
        ),
        (
            "if ready {\n result = 1\nelse:\n io.line(result)\n}\n",
            false,
        ),
        (
            "if {\n case ready: result = 1\n case other: io.line(result)\n else:\n}\n",
            false,
        ),
        ("consume(result = 1)\n", true),
        ("consume(value = nested(result))\n", false),
        ("{ result = 1\n io.line(result) }\nio.line(result)\n", false),
    ] {
        let mut strings = StringTable::new();
        let mut paths = PathInternerFork::empty();
        let path = paths
            .try_intern_portable_path("test.moth", &mut strings)
            .expect("path fits");
        let mut spans = ExtendedSpanBuilder::new();
        let tokens = tokenize(
            source,
            path,
            TokenizerEntryMode::SourceFile,
            &StyleDirectiveRegistry::built_ins(),
            &mut strings,
            &mut paths,
            SourceId::COMPILATION_ROOT,
            &mut spans,
        )
        .expect("source tokenizes");
        let cursor = AstCursor::from_source_tokens(
            &tokens.tokens,
            tokens.tokens.full_range().expect("token range"),
        )
        .expect("cursor");
        let context = ScopeContext::new_for_tests(
            ContextKind::Function,
            path,
            Rc::new(TopLevelDeclarationTable::new(vec![], &paths)),
            Arc::new(ExternalPackageRegistry::new()),
            0,
        );
        let name = strings.intern("result");
        let outcome = check_bindings(
            &cursor,
            0..cursor.active_end(),
            &[name],
            None,
            &mut strings,
            &context,
        );
        if accepted {
            assert!(outcome.is_ok(), "{source}: {outcome:?}");
        } else {
            let Err(ExpressionParseError::Diagnostic(diagnostic)) = outcome else {
                panic!("expected unknown name for {source}");
            };
            assert_eq!(diagnostic.code(), "MOTH-RULE-0034", "{source}");
        }
    }
}

#[test]
fn readiness_receive_binding_rejects_wrong_case_before_capability_check() {
    use crate::compiler_frontend::tests::parse_support::{
        LayoutSite, assert_ast_diagnostic, ast_error_primary_span, parse_single_file_ast_diagnostic,
    };

    let source = "if {\n when BadResult = << endpoint: io.line(BadResult)\n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0021", None);
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(LayoutSite::first("BadResult").span_in(source))
    );
}

#[test]
fn malformed_standalone_operations_have_operation_specific_reasons() {
    use crate::compiler_frontend::tests::parse_support::{
        assert_ast_diagnostic, parse_single_file_ast_diagnostic,
    };

    for (source, reason) in [
        (">> worker\n", "expected_channel_dispatch_call"),
        ("<<\n", "expected_channel_endpoint"),
        ("1 >>\n", "expected_channel_endpoint"),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0042",
            Some(&format!("invalid_control_flow_statement.{reason}")),
        );
    }
}
