//! Deferred declared-region statement classification tests.
//!
//! Keeps the retained region refusal distinct from ordinary names and plain scopes.

use crate::compiler_frontend::ast::ast_nodes::NodeKind;
use crate::compiler_frontend::tests::ast_fixture_support::{
    function_body_by_name, start_function_body,
};
use crate::compiler_frontend::tests::parse_support::{
    assert_ast_diagnostic, parse_single_file_ast, parse_single_file_ast_diagnostic,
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
fn reserves_declared_region_header_before_declaration_dispatch() {
    assert_declared_region_is_deferred("request:\n");
}

#[test]
fn callable_default_retains_the_deferred_region_inside_catch() {
    assert_declared_region_is_deferred(
        "draw {value I32 = cast \"4\" catch {\n    scratch:\n    then 4\n} -> I32: return value}\n",
    );
}

#[test]
fn callable_body_retains_the_deferred_region_inside_a_branch() {
    assert_declared_region_is_deferred("run {:\n    if true {\n        scratch:\n    }\n}\n");
}

#[test]
fn reserves_existing_local_name_as_declared_region_header() {
    assert_declared_region_is_deferred("request = 1\nrequest:\n");
}

#[test]
fn underscore_prefixed_name_uses_the_declared_region_path() {
    assert_declared_region_is_deferred("_request:\n");
}

#[test]
fn ordinary_identifier_spellings_use_the_declared_region_path() {
    for name in ["block", "group", "region"] {
        assert_declared_region_is_deferred(&format!("{name}:\n"));
    }
}

#[test]
fn colon_type_shape_still_uses_the_declared_region_path() {
    assert_declared_region_is_deferred("request: String = \"Priya\"\n");
}

#[test]
fn rejects_exact_anonymous_declared_region_spelling() {
    let failure = parse_single_file_ast_diagnostic("_:\n");
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0030",
        Some("invalid_statement_position.anonymous_declared_region"),
    );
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
