//! Deferred declared-region statement classification tests.
//!
//! Keeps the retained region refusal distinct from ordinary names and plain scopes.

use crate::compiler_frontend::ast::ast_nodes::NodeKind;
use crate::compiler_frontend::source::{ExtendedSpanBuilder, LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::tests::ast_fixture_support::{
    function_body_by_name, start_function_body,
};
use crate::compiler_frontend::tests::parse_support::{
    LayoutSite, assert_ast_diagnostic, ast_error_primary_span, parse_single_file_ast,
    parse_single_file_ast_diagnostic,
};

fn assert_declared_region_is_deferred(source: &str) {
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(
        &failure,
        "MOTH-DEFERRED-0001",
        Some("deferred_feature.declared_region"),
    );
}

#[test]
fn retired_named_region_brace_spellings_reject_the_colon() {
    for source in ["{scratch: }\n", "scratch: {}\n"] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0014",
            Some("invalid_type_annotation.unexpected_colon"),
        );
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::first(":").span_in(source)),
            "{source}"
        );
    }

    let source = "run {:\n    {: value = 1 }\n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0002", None);
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(LayoutSite::nth(":", 1).span_in(source))
    );

    parse_single_file_ast("{ value = 1 }\n");
    assert_declared_region_is_deferred("$region scratch\n{ value = 1 }\n");
}

#[test]
fn region_binds_only_the_immediate_runtime_statement() {
    for target in [
        "{ value = 1 }",
        "loop { break }",
        "if true { value = 1 }",
        "if 1 {\n    case 1: io.line(1)\n}",
        "if {\n    when << reader: io.line(1)\n}",
    ] {
        assert_declared_region_is_deferred(&format!("$region scratch\n{target}\n"));
    }
    for modifiers in [
        "$fast_math $region scratch",
        "must NOT_FAIL\n$region scratch\nmust NOT_USE_FAST_MATH",
    ] {
        assert_declared_region_is_deferred(&format!(
            "run {{:\r\n{modifiers}\r\n-- still attached\r\n{{ value = 1 }}\r\n}}\r\n"
        ));
    }
}

#[test]
fn region_operand_is_a_label_not_a_value_or_lookup() {
    for (operand, reason) in [
        ("", "missing_argument"),
        ("_", "invalid_argument"),
        ("\"scratch\"", "invalid_argument"),
        ("scratch()", "unexpected_arguments"),
        ("scratch = 1", "unexpected_arguments"),
        ("scratch other", "unexpected_arguments"),
        ("scratch $region other", "duplicate_modifier"),
        ("scratch\n", "dangling_modifier"),
    ] {
        let failure = parse_single_file_ast_diagnostic(&format!(
            "run {{:\n$region {operand}\n{{ value = 1 }}\n}}\n"
        ));
        assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0021",
            Some(&format!("invalid_template_directive.{reason}")),
        );
    }
    for name in ["Scratch", "_scratch"] {
        let source = format!("$region {name}\n{{ value = 1 }}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0021", None);
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::first(name).span_in(&source))
        );
    }
}

#[test]
fn unsuitable_targets_are_rejected_before_region_capability() {
    for target in [
        "if true then 1 else 2",
        "loop",
        "value = 1",
        "run {: return }",
        "catch { then 1 }",
        "value = if true { then 1 } else { then 2 }",
        "case 1: return",
        "when << reader: return",
        "Shape = (value I32,)",
        "DISPLAY = { text String }",
        "[:page]",
    ] {
        let source = format!("run_test {{:\n$region scratch\n{target}\n}}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0021",
            Some("invalid_template_directive.wrong_target"),
        );
    }
    let failure = parse_single_file_ast_diagnostic(
        "compute #{ -> I32:\nif false {\n$region scratch\n{ value = 1 }\n}\nreturn 1\n}\n",
    );
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0021",
        Some("invalid_template_directive.wrong_target"),
    );
}

#[test]
fn region_labels_cannot_be_used_as_exit_destinations_or_anonymous_placements() {
    for statement in ["break scratch", "continue scratch"] {
        let failure = parse_single_file_ast_diagnostic(&format!("loop {{\n{statement}\n}}\n"));
        assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0002", None);
    }

    let source = "loop { value String into _ = \"text\" }\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0001", None);
    let start = source.find("into").expect("placement keyword") as u32;
    let mut spans = ExtendedSpanBuilder::new();
    let expected = SourceSpan::new(
        SourceId::COMPILATION_ROOT,
        LocalSpan::exact(start, 4, &mut spans).expect("placement span fits"),
    );
    assert_eq!(ast_error_primary_span(diagnostic), Some(expected));
}

#[test]
fn unselected_initializer_branches_still_reject_region_targets() {
    for prefix in ["", "run {:\n"] {
        let suffix = if prefix.is_empty() { "" } else { "}\n" };
        let source = format!(
            "{prefix}value #I32 = if true {{\nthen 1\nelse:\n$region value\n{{ other = 1 }}\nthen 2\n}}\n{suffix}"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0021",
            Some("invalid_template_directive.wrong_target"),
        );
    }
}

#[test]
fn block_group_and_region_are_ordinary_variable_names() {
    let (ast, _, _) = parse_single_file_ast("block = 1\ngroup = 2\nregion = 3\n");
    let body = start_function_body(&ast);

    assert_eq!(body.len(), 3);
    assert!(
        body.iter()
            .all(|node| matches!(node.kind, NodeKind::VariableDeclaration(_)))
    );
}

#[test]
fn block_is_an_ordinary_function_name() {
    let (ast, path_fork, string_table) =
        parse_single_file_ast("block {  -> I32:\n    return 1\n}\n\nresult = block()\n");

    assert_eq!(
        function_body_by_name(&ast, &path_fork, &string_table, "block").len(),
        1
    );
}

#[test]
fn typed_declaration_is_not_a_declared_region_header() {
    let (ast, _, _) = parse_single_file_ast("name String = \"Priya\"\n");
    let body = start_function_body(&ast);

    assert!(matches!(body[0].kind, NodeKind::VariableDeclaration(_)));
}

#[test]
fn plain_scope_keeps_its_bindings_local() {
    let (ast, _, _) = parse_single_file_ast(
        "{\n    value = 1\n    io.line([: [value]])\n}\nvalue = 2\nio.line([: [value]])\n",
    );
    let body = start_function_body(&ast);
    let NodeKind::LexicalScope { body: scope, .. } = &body[0].kind else {
        panic!("the authored braces retain a lexical scope");
    };
    assert!(matches!(scope[0].kind, NodeKind::VariableDeclaration(_)));
    assert!(matches!(body[1].kind, NodeKind::VariableDeclaration(_)));

    let failure = parse_single_file_ast_diagnostic("{ local = 1 }\nio.line([: [local]])\n");
    assert_ast_diagnostic(&failure, "MOTH-RULE-0034", None);
}
