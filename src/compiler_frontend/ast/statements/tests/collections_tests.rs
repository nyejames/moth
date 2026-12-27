//! Collection literal parsing regression tests.
//!
//! WHAT: validates collection item parsing and unterminated-literal diagnostics.
//! WHY: collections use expression recursion and can silently drift without focused coverage.

use crate::compiler_frontend::ast::Ast;
use crate::compiler_frontend::ast::ast_nodes::NodeKind;
use crate::compiler_frontend::ast::const_values::{ConstValuePayload, ConstValueStore};
use crate::compiler_frontend::ast::expressions::expression::FallibleExpressionHandling;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOperationView, ExpressionView,
};
use crate::compiler_frontend::ast::expressions::failure_classification::pending_expression_failure_facts;
use crate::compiler_frontend::ast::expressions::failure_facts::FailureDisposition;
use crate::compiler_frontend::ast::statements::value_production::types::ValueBlock;
use crate::compiler_frontend::ast::templates::tir::TemplateIrStore;
use crate::compiler_frontend::builtins::CollectionBuiltinOp;
use crate::compiler_frontend::builtins::maps::MapBuiltinOp;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    calls_data::{InvalidBuiltinCallView, InvalidValueReceiverView},
    types_borrows_targets::TypeMismatchView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, InvalidBuiltinCallReason, TypeMismatchContext, ValueReceiverContext,
};
use crate::compiler_frontend::datatypes::display::display_type_with_resolver;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::source::SourceId;
use crate::compiler_frontend::symbols::path_interner::PathInternerBuilder;
use crate::compiler_frontend::tests::ast_fixture_support::{
    function_body_by_name, start_function_body,
};
use crate::compiler_frontend::tests::parse_support::{
    LayoutSite, assert_ast_diagnostic, ast_error_count, ast_error_label_spans,
    ast_error_primary_span, ast_first_error_rendered_message, ast_first_error_type_display,
    first_ast_error_view, parse_single_file_ast, parse_single_file_ast_diagnostic,
};
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

/// One exact `I32` scalar value for collection-item fixtures.
///
/// WHY: an unconstrained whole literal defaults to `I32`, so completed collection items carry
///      the exact `I32` identity.
fn i32_value(value: i64) -> FixedScalarValue {
    FixedScalarValue::signed(FixedScalar::I32, value).expect("test literal fits I32")
}

#[test]
fn retired_brace_collection_and_map_literals_reject_at_the_opener() {
    use crate::compiler_frontend::compiler_messages::DiagnosticToken;
    use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::{
        UnexpectedTokenShape, UnexpectedTokenView,
    };
    use crate::compiler_frontend::tokenizer::tokens::TokenTag;

    for source in [
        "values [I32] = {1, 2}\n",
        "scores [String -> I32] = {\"a\" = 1}\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0002", None);
        assert!(matches!(
            diagnostic.family_view::<UnexpectedTokenView>().unwrap().shape,
            UnexpectedTokenShape::Token(found)
                if found == DiagnosticToken::from_static_tag(TokenTag::OPEN_CURLY)
        ));
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::first("{").span_in(source)),
            "{source}"
        );
    }

    parse_single_file_ast("values [I32] = [1, 2]\nscores [String -> I32] = [\"a\" -> 1]\n");
}

#[test]
fn bracket_operands_continue_entry_expressions_across_newlines() {
    parse_single_file_ast(concat!(
        "measure { offset I32, values [I32] -> I32:\n",
        "    return offset + values.length()\n}\n",
        "items ~[I32] = [0]\n~items =\n    [1]\n",
        "count = 1 +\n    [2].length()\n",
        "total = measure(count,\n    [3])\n",
        "[:const fragment]\n$runtime\n[:[total]]\n",
    ));
}

#[test]
fn directive_in_a_map_value_reports_the_wrong_target() {
    use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::{
        InvalidTemplateDirectiveCode, InvalidTemplateDirectiveView,
    };

    // Unlike directives at a bracket's item boundary, these occupy map value positions.
    for source in [
        "render { :\n    xs = [\"a\" -> $config]\n}\n",
        "render { :\n    xs = [\"a\" ->\n        $config]\n}\n",
        "render { :\n    xs = [\"a\" -> $code]\n}\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0021",
            Some("invalid_template_directive.wrong_target"),
        );
        let facts = diagnostic
            .family_view::<InvalidTemplateDirectiveView>()
            .expect("a directive entry keeps typed directive facts");
        assert_eq!(
            facts.reason,
            InvalidTemplateDirectiveCode::WrongTarget,
            "{source}"
        );
        let SiteRef::Local(primary_span) = diagnostic.primary_site() else {
            panic!("wrong-target rejection should keep its local authored span: {source}");
        };
        assert_eq!(
            primary_span.source(),
            SourceId::COMPILATION_ROOT,
            "{source}"
        );
    }
}

#[test]
fn rejects_non_single_collection_and_map_entries() {
    let producers = "pair {  -> I32, I32:\nreturn 1, 2\n}\nempty { :\nreturn\n}\n";
    for (entry, receiver, produced_count) in [
        (
            "values = [pair()]\n",
            ValueReceiverContext::CollectionElement,
            2,
        ),
        (
            "values = [empty()]\n",
            ValueReceiverContext::CollectionElement,
            0,
        ),
        ("values = [pair() -> 1]\n", ValueReceiverContext::MapKey, 2),
        ("values = [empty() -> 1]\n", ValueReceiverContext::MapKey, 0),
        (
            "values = [1 -> pair()]\n",
            ValueReceiverContext::MapValue,
            2,
        ),
        (
            "values = [1 -> empty()]\n",
            ValueReceiverContext::MapValue,
            0,
        ),
    ] {
        let source = format!("{producers}{entry}");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0087", None);
        let facts = diagnostic
            .family_view::<InvalidValueReceiverView>()
            .expect("the diagnostic is an invalid value receiver");
        assert_eq!(facts.receiver, receiver, "{source}");
        assert_eq!(facts.target_count, 1, "{source}");
        assert_eq!(facts.produced_count, produced_count, "{source}");
    }
}

fn expression_view(ast: &Ast, expression: ExprId) -> ExpressionView<'_> {
    ast.expressions
        .view(expression)
        .expect("fixture expression view")
}

fn constant_payload(ast: &Ast, expression: ExprId) -> Option<&ConstValuePayload> {
    let view = expression_view(ast, expression);
    let ExpressionOperationView::Constant(constant_id) = view.operation() else {
        return None;
    };
    ast.const_values.payload(constant_id)
}

fn fixed_scalar_constant(ast: &Ast, expression: ExprId) -> Option<FixedScalarValue> {
    match constant_payload(ast, expression)? {
        ConstValuePayload::FixedScalar(value) => Some(*value),
        _ => None,
    }
}

fn collection_items(ast: &Ast, expression: ExprId) -> Vec<ExprId> {
    let view = expression_view(ast, expression);
    let ExpressionOperationView::Collection(items) = view.operation() else {
        panic!("expected collection expression");
    };
    items.iter().map(|item| item.id()).collect()
}

fn map_entries(ast: &Ast, expression: ExprId) -> Vec<(ExprId, ExprId)> {
    let view = expression_view(ast, expression);
    let ExpressionOperationView::Map(entries) = view.operation() else {
        panic!("expected map literal expression");
    };
    entries
        .iter()
        .map(|entry| (entry.key().id(), entry.value().id()))
        .collect()
}

/// Returns the runtime call under a `catch` or propagation handler.
fn handled_runtime_call(ast: &Ast, expression: ExprId) -> ExprId {
    let view = expression_view(ast, expression);
    match view.operation() {
        ExpressionOperationView::HandleFallible { value, .. } => value.id(),
        ExpressionOperationView::ValueBlock(block) => {
            let ValueBlock::Catch(value_catch) = block else {
                panic!("expected catch value block");
            };
            let inner = expression_view(ast, value_catch.handled_value);
            let ExpressionOperationView::HandleFallible { value, .. } = inner.operation() else {
                panic!("expected handled fallible expression inside catch value block");
            };
            value.id()
        }
        _ => panic!("expected handled fallible expression"),
    }
}

fn runtime_collection_builtin_op(ast: &Ast, expression: ExprId) -> CollectionBuiltinOp {
    let view = expression_view(ast, expression);
    let ExpressionOperationView::CollectionBuiltin { facts, .. } = view.operation() else {
        panic!("expected collection builtin call expression");
    };
    facts.operation
}

fn handled_collection_builtin_op(ast: &Ast, expression: ExprId) -> CollectionBuiltinOp {
    runtime_collection_builtin_op(ast, handled_runtime_call(ast, expression))
}

// --------------------------
//  Collection literals
// --------------------------

#[test]
fn parses_collection_literal_items() {
    let (ast, _, _) = parse_single_file_ast("values ~= [1, 2, 3]\n");
    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(values_decl) = &body[0].kind else {
        panic!("expected collection declaration");
    };

    let items = collection_items(
        &ast,
        values_decl
            .value
            .initializer()
            .expect("fixture initializer"),
    );

    assert_eq!(items.len(), 3);
    assert!(matches!(fixed_scalar_constant(&ast, items[0]), Some(value) if value == i32_value(1)));
    assert!(matches!(fixed_scalar_constant(&ast, items[1]), Some(value) if value == i32_value(2)));
    assert!(matches!(fixed_scalar_constant(&ast, items[2]), Some(value) if value == i32_value(3)));
}

#[test]
fn ordinary_bracket_keeps_nested_assignments_at_their_own_depth() {
    let (ast, _, _) = parse_single_file_ast(
        "Entry = (value I32)\nentries = [Entry(value = 8)]\nmaps = [[\"key\" -> 8]]\n",
    );
    for node in start_function_body(&ast) {
        let NodeKind::VariableDeclaration(declaration) = &node.kind else {
            panic!("expected a list declaration");
        };
        let item_type = ast
            .type_environment
            .collection_element_type(declaration.type_id)
            .expect("the nested assignment must not turn the enclosing list into a map");
        let items = collection_items(&ast, declaration.value.initializer().expect("list literal"));
        assert_eq!(items.len(), 1);
        assert_eq!(
            expression_view(&ast, items[0]).success_types(),
            &[item_type]
        );
    }
}

#[test]
fn singleton_i32_and_bound_value_block_are_stored_as_items() {
    let (ast, _, _) =
        parse_single_file_ast("single = [8]\nbound = if true then 1 else 0\nitems = [bound]\n");
    let body = start_function_body(&ast);
    for index in [0, 2] {
        let NodeKind::VariableDeclaration(declaration) = &body[index].kind else {
            panic!("expected collection binding");
        };
        let items = collection_items(&ast, declaration.value.initializer().expect("list literal"));
        assert_eq!(items.len(), 1);
        assert_eq!(
            expression_view(&ast, items[0]).success_types(),
            &[builtin_type_ids::fixed_scalar(FixedScalar::I32)]
        );
        if index == 0 {
            assert_eq!(fixed_scalar_constant(&ast, items[0]), Some(i32_value(8)));
        }
    }
}

#[test]
fn collection_siblings_type_empty_rows_in_either_order() {
    for (source, empty_index) in [("rows = [[], [1, 2]]\n", 0), ("rows = [[1, 2], []]\n", 1)] {
        let (ast, _, _) = parse_single_file_ast(source);
        let NodeKind::VariableDeclaration(rows) = &start_function_body(&ast)[0].kind else {
            panic!("expected row collection");
        };
        let row_type = ast
            .type_environment
            .collection_element_type(rows.type_id)
            .unwrap();
        assert_eq!(
            ast.type_environment.collection_element_type(row_type),
            Some(builtin_type_ids::fixed_scalar(FixedScalar::I32))
        );
        let items = collection_items(&ast, rows.value.initializer().unwrap());
        assert_eq!(items.len(), 2);
        assert!(
            collection_items(&ast, items[empty_index]).is_empty(),
            "{source}"
        );
        let filled = collection_items(&ast, items[1 - empty_index]);
        assert_eq!(
            filled
                .into_iter()
                .map(|item| fixed_scalar_constant(&ast, item))
                .collect::<Vec<_>>(),
            [Some(i32_value(1)), Some(i32_value(2))]
        );
    }

    let failure = parse_single_file_ast_diagnostic("rows = [[]]\n");
    assert_ast_diagnostic(&failure, "MOTH-TYPE-0002", None);
}

#[test]
fn map_value_siblings_type_empty_collections_without_reordering_entries() {
    for (source, empty_index) in [
        ("rows = [1 -> [], 2 -> [3]]\n", 0),
        ("rows = [1 -> [3], 2 -> []]\n", 1),
    ] {
        let (ast, _, _) = parse_single_file_ast(source);
        let NodeKind::VariableDeclaration(rows) = &start_function_body(&ast)[0].kind else {
            panic!("expected map binding");
        };
        let entries = map_entries(&ast, rows.value.initializer().unwrap());
        let [(first_key, first), (second_key, second)] = entries.as_slice() else {
            panic!("expected two map entries");
        };
        assert_eq!(fixed_scalar_constant(&ast, *first_key), Some(i32_value(1)));
        assert_eq!(fixed_scalar_constant(&ast, *second_key), Some(i32_value(2)));
        assert_eq!(
            expression_view(&ast, *first).success_types(),
            expression_view(&ast, *second).success_types()
        );
        let values = [*first, *second];
        assert!(collection_items(&ast, values[empty_index]).is_empty());
        let filled = collection_items(&ast, values[1 - empty_index]);
        let [item] = filled.as_slice() else {
            panic!("expected exactly one filled row element for {source}");
        };
        assert_eq!(fixed_scalar_constant(&ast, *item), Some(i32_value(3)));
    }
}

#[test]
fn incomplete_nested_maps_take_value_types_from_siblings_either_way() {
    for (key_type, key, rows, empty_index) in [
        ("String", "\"a\"", r#"[["a" -> []], ready]"#, 0),
        ("String", "\"a\"", r#"[ready, ["a" -> []]]"#, 1),
        ("I64", "1", "[[1 -> []], ready]", 0),
        ("I64", "1", "[ready, [1 -> []]]", 1),
    ] {
        let (ast, _, _) = parse_single_file_ast(&format!(
            "ready [{key_type} -> [I32]] = [{key} -> [7]]\nrows = {rows}\n"
        ));
        let NodeKind::VariableDeclaration(rows) = &start_function_body(&ast)[1].kind else {
            panic!("expected rows binding");
        };
        let maps = collection_items(&ast, rows.value.initializer().unwrap());
        assert_eq!(
            expression_view(&ast, maps[0]).success_types(),
            expression_view(&ast, maps[1]).success_types(),
        );
        let entries = map_entries(&ast, maps[empty_index]);
        let [(_, empty)] = entries.as_slice() else {
            panic!("expected the authored map entry");
        };
        assert!(collection_items(&ast, *empty).is_empty());
    }
    let failure = parse_single_file_ast_diagnostic("rows = [[\"a\" -> []]]\n");
    assert_ast_diagnostic(&failure, "MOTH-TYPE-0002", None);
}

#[test]
fn incomplete_maps_keep_concrete_keys_when_a_numeric_sibling_types_the_value() {
    for (rows, empty_index) in [
        ("[[key -> []], [2 -> [7]]]", 0),
        ("[[2 -> [7]], [key -> []]]", 1),
    ] {
        let (ast, _, _) = parse_single_file_ast(&format!("key I64 = 1\nrows = {rows}\n"));
        let NodeKind::VariableDeclaration(rows) = &start_function_body(&ast)[1].kind else {
            panic!("expected rows binding");
        };
        let maps = collection_items(&ast, rows.value.initializer().unwrap());
        let empty = map_entries(&ast, maps[empty_index]);
        let filled = map_entries(&ast, maps[1 - empty_index]);
        assert_eq!(
            expression_view(&ast, empty[0].0).success_types(),
            expression_view(&ast, filled[0].0).success_types(),
        );
        assert_eq!(
            fixed_scalar_constant(&ast, filled[0].0),
            Some(FixedScalarValue::signed(FixedScalar::I64, 2).expect("literal fits I64"))
        );
        assert!(collection_items(&ast, empty[0].1).is_empty());
        let [item] = collection_items(&ast, filled[0].1)
            .try_into()
            .expect("filled row has one item");
        assert_eq!(fixed_scalar_constant(&ast, item), Some(i32_value(7)));
    }
}

#[test]
fn nested_incomplete_maps_keep_concrete_keys_across_an_extra_collection_layer() {
    for (rows, empty_index) in [
        ("[[[key -> []]], [[2 -> [7]]]]", 0),
        ("[[[2 -> [7]]], [[key -> []]]]", 1),
    ] {
        let (ast, _, _) = parse_single_file_ast(&format!("key I64 = 1\nrows = {rows}\n"));
        let NodeKind::VariableDeclaration(rows) = &start_function_body(&ast)[1].kind else {
            panic!("expected rows binding");
        };
        let outer = collection_items(&ast, rows.value.initializer().unwrap());
        let empty_maps = collection_items(&ast, outer[empty_index]);
        let filled_maps = collection_items(&ast, outer[1 - empty_index]);
        let empty = map_entries(&ast, empty_maps[0]);
        let filled = map_entries(&ast, filled_maps[0]);
        assert_eq!(
            expression_view(&ast, empty[0].0).success_types(),
            expression_view(&ast, filled[0].0).success_types(),
        );
        assert_eq!(
            fixed_scalar_constant(&ast, filled[0].0),
            Some(FixedScalarValue::signed(FixedScalar::I64, 2).expect("literal fits I64"))
        );
        assert!(collection_items(&ast, empty[0].1).is_empty());
        let [item] = collection_items(&ast, filled[0].1)
            .try_into()
            .expect("filled row has one item");
        assert_eq!(fixed_scalar_constant(&ast, item), Some(i32_value(7)));
    }
}

#[test]
fn nested_empty_rows_take_evidence_from_literal_and_typed_siblings() {
    for (source, declaration_index, empty_index) in [
        ("rows = [[[]], [[1]]]\n", 0, 0),
        ("rows = [[[1]], [[]]]\n", 0, 1),
        ("filled [[I32]] = [[1]]\nrows = [[[]], filled]\n", 1, 0),
    ] {
        let (ast, _, _) = parse_single_file_ast(source);
        let NodeKind::VariableDeclaration(rows) =
            &start_function_body(&ast)[declaration_index].kind
        else {
            panic!("expected rows binding");
        };
        let items = collection_items(&ast, rows.value.initializer().unwrap());
        let empty_row = collection_items(&ast, items[empty_index]);
        assert_eq!(empty_row.len(), 1);
        let empty = expression_view(&ast, empty_row[0]);
        assert_eq!(
            ast.type_environment
                .collection_element_type(empty.value_type_id().unwrap()),
            Some(builtin_type_ids::fixed_scalar(FixedScalar::I32)),
        );
        assert!(collection_items(&ast, empty_row[0]).is_empty());
    }
}

#[test]
fn sibling_and_explicit_option_receivers_wrap_empty_collections() {
    for (source, is_map, empty_index) in [
        ("rows = [[], maybe]\n", false, 0),
        ("rows = [maybe, []]\n", false, 1),
        ("rows [[I32]?] = [[], maybe]\n", false, 0),
        ("rows = [1 -> [], 2 -> maybe]\n", true, 0),
        ("rows [I32 -> [I32]?] = [1 -> [], 2 -> maybe]\n", true, 0),
        ("rows = [1 -> maybe, 2 -> []]\n", true, 1),
    ] {
        let (ast, _, _) = parse_single_file_ast(&format!("maybe [I32]? = [1]\n{source}"));
        let NodeKind::VariableDeclaration(rows) = &start_function_body(&ast)[1].kind else {
            panic!("expected rows binding");
        };
        let id = rows.value.initializer().unwrap();
        let item = if is_map {
            map_entries(&ast, id)[empty_index].1
        } else {
            collection_items(&ast, id)[empty_index]
        };
        let view = expression_view(&ast, item);
        let option_type = view.value_type_id().unwrap();
        let wrapped_type = ast.type_environment.option_inner_type(option_type).unwrap();
        assert_eq!(
            ast.type_environment.collection_element_type(wrapped_type),
            Some(builtin_type_ids::fixed_scalar(FixedScalar::I32)),
        );
        let ExpressionOperationView::Coerce { value, .. } = view.operation() else {
            panic!("expected an optional wrap for {source}");
        };
        assert!(collection_items(&ast, value.id()).is_empty());
    }
}

#[test]
fn const_collection_siblings_complete_in_their_owner() {
    for (rows, empty_index) in [("[[], [1]]", 0), ("[[1], []]", 1)] {
        let source = format!("rows #= {rows}\nresult = rows\n");
        let (ast, _, _) = parse_single_file_ast(&source);
        let NodeKind::VariableDeclaration(result) = &start_function_body(&ast)[0].kind else {
            panic!("expected an observed const value");
        };
        let initializer = expression_view(&ast, result.value.initializer().unwrap());
        let value = match initializer.operation() {
            ExpressionOperationView::Reference(path) => {
                ast.const_values.value_for_path(&path).unwrap()
            }
            ExpressionOperationView::Constant(value) => value,
            _ => panic!("expected the constant binding for {source}"),
        };
        let Some(ConstValuePayload::Collection(items)) = ast.const_values.payload(value) else {
            panic!("expected two folded rows for {source}");
        };
        assert_eq!(items.len(), 2);
        let Some(ConstValuePayload::Collection(empty)) =
            ast.const_values.payload(items[empty_index])
        else {
            panic!("expected the folded empty row");
        };
        let Some(ConstValuePayload::Collection(filled)) =
            ast.const_values.payload(items[1 - empty_index])
        else {
            panic!("expected the folded filled row");
        };
        assert!(empty.is_empty());
        let [item] = filled.as_slice() else {
            panic!("expected exactly one folded filled row element");
        };
        assert!(matches!(
            ast.const_values.payload(*item),
            Some(ConstValuePayload::FixedScalar(value)) if *value == i32_value(1)
        ));
    }
}

#[test]
fn const_map_values_complete_in_their_owner() {
    for (rows, empty_index) in [("[1 -> [], 2 -> [3]]", 0), ("[1 -> [3], 2 -> []]", 1)] {
        let source = format!("rows #= {rows}\n");
        let (ast, _, _) = parse_single_file_ast(&source);
        let rows = ast
            .const_values
            .iter_module_constant_views()
            .next()
            .expect("expected the folded map binding");
        let Some(ConstValuePayload::Map(entries)) = ast.const_values.payload(rows.id) else {
            panic!("expected one folded map for {source}");
        };
        let keys = entries
            .iter()
            .map(|entry| match ast.const_values.payload(entry.key) {
                Some(ConstValuePayload::FixedScalar(value)) => *value,
                _ => panic!("expected an exact key for {source}"),
            })
            .collect::<Vec<_>>();
        assert_eq!(keys, [i32_value(1), i32_value(2)]);
        let rows = entries
            .iter()
            .map(|entry| match ast.const_values.payload(entry.value) {
                Some(ConstValuePayload::Collection(items)) => items.len(),
                _ => panic!("expected a folded row value for {source}"),
            })
            .collect::<Vec<_>>();
        assert_eq!(rows[empty_index], 0);
        assert_eq!(rows[1 - empty_index], 1);
    }
}

#[test]
fn structural_boundaries_are_not_reinterpreted_by_receivers() {
    for (source, code, reason) in [
        (
            "items = [\"key\" -> 8: text]\n",
            "MOTH-SYNTAX-0033",
            "invalid_map_literal.body_not_allowed",
        ),
        (
            "[42]\n",
            "MOTH-SYNTAX-0022",
            "invalid_template_structure.ordinary_entry_fragment",
        ),
        (
            "$runtime\n[42]\n",
            "MOTH-SYNTAX-0022",
            "invalid_template_structure.ordinary_entry_fragment",
        ),
        (
            "text String = [:]\n",
            "MOTH-SYNTAX-0022",
            "invalid_template_structure.empty_body",
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(&failure, code, Some(reason));
    }
}

#[test]
fn empty_root_brackets_report_the_string_contract_and_repair() {
    for source in ["[]\n", "[->]\n", "$runtime\n[]\n", "$runtime\n[->]\n"] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0022",
            Some("invalid_template_structure.ordinary_entry_fragment"),
        );
        let message = ast_first_error_rendered_message(&failure);
        assert!(message.contains("require String"));
        assert!(message.contains(r#"`[:[""]]`"#));
    }
}

#[test]
fn block_catch_braces_keep_the_following_map_entry() {
    let (ast, _, _) = parse_single_file_ast(concat!(
        "read { -> I32, Error!:\n    return! Error(\"missing\")\n}\n",
        "items = [\"a\" -> read() catch |err| {\n",
        "    if true {\n        io.line([: [err.message]])\n    }\n",
        "    fallback = 0\n    then fallback\n}, \"b\" -> 2]\n",
    ));
    let body = start_function_body(&ast);
    let NodeKind::VariableDeclaration(items) = &body[0].kind else {
        panic!("expected the map binding");
    };
    let entries = map_entries(&ast, items.value.initializer().expect("map literal"));
    assert_eq!(entries.len(), 2);
    assert_eq!(
        fixed_scalar_constant(&ast, entries[1].1),
        Some(i32_value(2))
    );

    let failed = parse_single_file_ast_diagnostic(concat!(
        "read { -> I32, Error!:\n    return! Error(\"missing\")\n}\n",
        "items = [\"a\" -> read() catch {\n    then 0\n}\n: text]\n",
    ));
    assert_ast_diagnostic(
        &failed,
        "MOTH-SYNTAX-0033",
        Some("invalid_map_literal.body_not_allowed"),
    );
}

#[test]
fn map_value_catch_requires_a_value_after_then() {
    for handler in ["catch then]", "catch {\n    then\n}]"] {
        let source = format!(
            "read {{ -> I32, Error!:\n    return! Error(\"missing\")\n}}\n\
             items = [\"a\" -> read() {handler}\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_eq!(
            ast_first_error_rendered_message(&failure),
            "Expected a value after 'then'.",
            "{handler}"
        );
    }
}

#[test]
fn block_catch_in_a_collection_reports_the_receiving_boundary() {
    let source = concat!(
        "read { -> String, Error!:\n    return! Error(\"missing\")\n}\n",
        "items = [read() catch {\n    then \"]\"\n}\n]\n",
    );
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0051",
        Some("invalid_fallible_handling.catch_outside_boundary"),
    );
    let SiteRef::Local(span) = diagnostic.primary_site() else {
        panic!("expected the catch keyword site");
    };
    let range = span.local().inline_range().expect("catch keyword range");
    assert_eq!(
        &source[range.start() as usize..range.end() as usize],
        "catch"
    );
}

#[test]
fn runtime_bracket_owns_its_operand_delimiter_error() {
    use crate::compiler_frontend::compiler_messages::DiagnosticToken;
    use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::{
        UnexpectedTokenShape, UnexpectedTokenView,
    };
    use crate::compiler_frontend::compiler_messages::diagnostics::labels::DurableLabelMessage;
    use crate::compiler_frontend::tokenizer::tokens::TokenTag;

    for (expression, closer, paired) in [
        // List items stop in the bounded scan, which skips complete child brackets.
        ("$runtime\n[f(1]", 0, true),
        ("$runtime\n[f(1]\n), extra = 2", 0, true),
        ("v = [([(1]]", 1, true),
        // Map values reach the call parser itself.
        ("v = [1 -> f(]", 0, true),
        ("v = [1 -> f(1, ]", 0, true),
        ("v = [1 -> f(1]", 0, true),
        ("v = [1 -> f(value = ]", 0, true),
        ("v = [1 -> f(~\n    ]", 0, true),
        ("v = f(1])", 0, false),
        ("v = f(])", 0, false),
        ("v = f(1, ])", 0, false),
    ] {
        let source = format!("f {{ value I32 -> I32:\n    return value\n}}\n{expression}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_eq!(ast_error_count(&failure), 1, "{expression}");
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0002", None);
        assert!(matches!(
            diagnostic.family_view::<UnexpectedTokenView>().unwrap().shape,
            UnexpectedTokenShape::Token(found)
                if found == DiagnosticToken::from_static_tag(TokenTag::TEMPLATE_CLOSE)
        ));
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::nth("]", closer).span_in(&source)),
            "{expression}"
        );
        if paired {
            assert_eq!(
                ast_error_label_spans(diagnostic),
                vec![Some(LayoutSite::first("(").span_in(&source))],
                "{expression}"
            );
            assert!(matches!(
                diagnostic.durable_labels().next().unwrap().message,
                DurableLabelMessage::UnclosedDelimiterStartsHere
            ));
        } else {
            assert_eq!(diagnostic.durable_labels().count(), 0, "{expression}");
        }
    }
}

#[test]
fn enclosing_boundaries_leave_delimiter_errors_to_the_child_bracket() {
    for source in [
        "$runtime\n[[(1], [2]]\n",
        "items = [[(1], [2]]\n",
        "items #= [[(1], [2]]\n",
        "build { -> [[I32]]:\n    return [[(1], [2]]\n}\n",
        "consume { items [[I32]]:\n}\nconsume([[(1], [2]])\n",
        "items = [\"a\" -> [[(1], [2]]]\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = first_ast_error_view(&failure);
        assert_eq!(
            diagnostic.descriptor().code,
            "MOTH-SYNTAX-0002",
            "{source}: {}",
            ast_first_error_rendered_message(&failure)
        );
        let SiteRef::Local(span) = diagnostic.primary_site() else {
            panic!("expected the child bracket's closer");
        };
        let range = span.local().inline_range().expect("delimiter range");
        assert_eq!(
            range.start() as usize,
            source.find("1]").expect("fixture has child delimiter") + 1,
            "{source}",
        );
    }
}

#[test]
fn declaration_markers_in_template_heads_are_not_map_evidence() {
    for marker in ["#=", "~="] {
        let source = format!("$runtime\n[1 {marker} 1: text]\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = first_ast_error_view(&failure);
        let SiteRef::Local(span) = diagnostic.primary_site() else {
            panic!("expected the marker's own source site");
        };
        let range = span
            .local()
            .inline_range()
            .expect("declaration marker range");
        let marker_start = source.find(marker).expect("fixture marker");
        assert!(
            (marker_start..marker_start + marker.len()).contains(&(range.start() as usize)),
            "{marker}: {} at {}",
            diagnostic.descriptor().code,
            range.start()
        );
    }
}

#[test]
fn equality_diagnostic_in_a_bracket_spans_the_whole_run() {
    let source = "$runtime\n[1 ==== 1: text]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0031",
        Some("common_syntax_mistake.equality_operator"),
    );
    let SiteRef::Local(span) = diagnostic.primary_site() else {
        panic!("expected the operator's own source site");
    };
    let range = span
        .local()
        .inline_range()
        .expect("equality operator range");
    assert_eq!(
        &source[range.start() as usize..range.end() as usize],
        "===="
    );
}

#[test]
fn oversized_equality_run_keeps_its_operator_kind_and_first_token() {
    let operator = "=".repeat(1023);
    for source in [
        format!("value = 1 {operator} 2\n"),
        format!("$runtime\n[1 {operator} 2: text]\n"),
    ] {
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0031",
            Some("common_syntax_mistake.equality_operator"),
        );
        let SiteRef::Local(span) = diagnostic.primary_site() else {
            panic!("expected the operator's own source site");
        };
        let range = span
            .local()
            .inline_range()
            .expect("representable operator prefix");
        assert_eq!(range.start() as usize, source.find(&operator).unwrap());
        assert!(range.end() - range.start() >= 4);
    }
}

#[test]
fn unsupported_bracket_operands_keep_current_grammar_diagnostics() {
    for source in ["load {: items = {1, 2}}\n", "load {: items = #[1]}\n"] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0002", None);
    }
}

#[test]
fn spread_is_rejected_at_the_operator_outside_an_ordinary_head() {
    for (source, operator, reason) in [
        (
            "items = ..xs\n",
            "..",
            "invalid_expression.misplaced_spread",
        ),
        (
            "take {xs [I32]:\n}\nvalues [I32] = [1]\ntake(..values)\n",
            "..",
            "invalid_expression.misplaced_spread",
        ),
        (
            "if ..xs {\n}\n",
            "..",
            "invalid_expression.misplaced_spread",
        ),
        (
            "items ~= [1]\n~items = ..items\n",
            "..",
            "invalid_expression.misplaced_spread",
        ),
        (
            "bad #= [$code ..lang: example]\n",
            "..",
            "invalid_expression.misplaced_spread",
        ),
        (
            "xs [I32] = [1]\nitems = [...xs]\n",
            "...",
            "invalid_expression.spread_typo",
        ),
        (
            "items [I32] = [1]\ntext String = [:[...items]]\n",
            "...",
            "invalid_expression.spread_typo",
        ),
        (
            "items [I32] = [1]\nvalues [I32] = [:[...items]]\n",
            "...",
            "invalid_expression.spread_typo",
        ),
        ("items = ...xs\n", "...", "invalid_expression.spread_typo"),
        (
            "items = [.., 2]\n",
            "..",
            "invalid_expression.missing_spread_operand",
        ),
    ] {
        assert_spread_operator_diagnostic(source, operator, "MOTH-SYNTAX-0023", reason);
    }
    parse_single_file_ast("xs [I32] = [1]\nitems = [..xs]\n");
    parse_single_file_ast(
        "xs [I32] = [1]\nitems = [..xs, 2]\ncount = items.length()\nratio = 1.25\n",
    );
}

#[test]
fn map_spread_precedes_mixed_entry_diagnostics_but_nested_values_are_legal() {
    for (source, repair) in [
        ("bad = [..\"k\" -> 1]\n", "bad = [\"k\" -> 1]\n"),
        ("bad = [\"k\" -> ..1]\n", "bad = [\"k\" -> 1]\n"),
        (
            "bad = [0, ..\"k\" -> 1]\n",
            "bad = [\"j\" -> 0, \"k\" -> 1]\n",
        ),
    ] {
        assert_spread_operator_diagnostic(
            source,
            "..",
            "MOTH-SYNTAX-0033",
            "invalid_map_literal.spread_not_allowed",
        );
        parse_single_file_ast(repair);
    }
    assert_spread_operator_diagnostic(
        "bad = [\"k\" -> ...items]\n",
        "...",
        "MOTH-SYNTAX-0023",
        "invalid_expression.spread_typo",
    );
    parse_single_file_ast("xs [I32] = [1, 2]\nmap = [\"k\" -> [..xs]]\n");
}

fn assert_spread_operator_diagnostic(source: &str, operator: &str, code: &str, reason: &str) {
    let failure = parse_single_file_ast_diagnostic(source);
    assert_eq!(ast_error_count(&failure), 1, "{source}");
    let diagnostic = assert_ast_diagnostic(&failure, code, Some(reason));
    let span = ast_error_primary_span(diagnostic).expect("the operator owns the source span");
    let range = span
        .local()
        .inline_range()
        .expect("short authored operator");
    let start = source.find(operator).expect("fixture operator");
    assert_eq!(
        (range.start() as usize, range.end() as usize),
        (start, start + operator.len()),
        "{source}"
    );
}

#[test]
fn parses_multiline_inferred_collection_literal_with_constructor_items() {
    let source = "Entry = (\n    value I32,\n)\n\nrender {  -> String:\n    entries = [\n        Entry(1),\n        Entry(2),\n    ]\n    return [:[entries.length()]]\n}\n";
    let (ast, path_fork, string_table) = parse_single_file_ast(source);
    let body = function_body_by_name(&ast, &path_fork, &string_table, "render");

    let NodeKind::VariableDeclaration(entries_decl) = &body[0].kind else {
        panic!("expected collection declaration");
    };

    let items = collection_items(
        &ast,
        entries_decl
            .value
            .initializer()
            .expect("fixture initializer"),
    );

    assert_eq!(items.len(), 2);
    assert_eq!(
        display_type_with_resolver(
            entries_decl.type_id,
            &ast.type_environment,
            &string_table,
            &path_fork.snapshot_table(),
        ),
        "[Entry]"
    );
}

#[test]
fn infers_collection_element_type_from_non_empty_literal() {
    let (ast, _, string_table) = parse_single_file_ast("values ~= [1, 2, 3]\n");
    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(values_decl) = &body[0].kind else {
        panic!("expected values declaration");
    };

    assert_eq!(
        display_type_with_resolver(
            values_decl.type_id,
            &ast.type_environment,
            &string_table,
            &PathInternerBuilder::new().freeze(),
        ),
        "[I32]"
    );
}

#[test]
fn parses_empty_collection_with_explicit_element_type() {
    let (ast, path_fork, string_table) =
        parse_single_file_ast("Reading = (\n    value F64,\n)\n\nreadings ~[Reading] = []\n");
    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(readings_decl) = &body[0].kind else {
        panic!("expected readings declaration");
    };

    assert_eq!(
        display_type_with_resolver(
            readings_decl.type_id,
            &ast.type_environment,
            &string_table,
            &path_fork.snapshot_table(),
        ),
        "[Reading]"
    );
}

#[test]
fn rejects_mixed_item_types_in_inferred_collection() {
    let failure = parse_single_file_ast_diagnostic("values ~= [1, \"bad\"]\n");
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    let facts = diagnostic
        .family_view::<TypeMismatchView>()
        .expect("the diagnostic is a type mismatch");
    assert_eq!(facts.context, TypeMismatchContext::CollectionElement);
}

#[test]
fn inferred_constant_collections_keep_whole_division_operands_in_their_own_domain() {
    let header = "half #{x I32 -> F64:\n    divisor I32 = 2\n    return x / divisor\n}\n";
    for (items, expected) in [
        ("[1 / 3]", "[F64]"),
        ("[1 / 3, cast 2]", "[F64]"),
        ("[1 / 3, 1, cast 2]", "[F64]"),
        ("[1, 1 / 3]", "[F64]"),
        ("[1 / 3, 1]", "[F64]"),
        ("[(1 // 2) / 2]", "[F64]"),
        ("[1, (1 // 2) / 2]", "[F64]"),
        ("[(1 // 2) / 2, half(3)]", "[F64]"),
        ("[half(3), (1 // 2) / 2]", "[F64]"),
        ("[[(1 // 2) / 2]]", "[[F64]]"),
        ("[[(1 // 2) / 2], [half(3)]]", "[[F64]]"),
        ("[[half(3)], [(1 // 2) / 2]]", "[[F64]]"),
    ] {
        let source = format!("{header}values #= {items}\nresult = values\n");
        let (ast, paths, strings) = parse_single_file_ast(&source);
        let NodeKind::VariableDeclaration(result) = &start_function_body(&ast)[0].kind else {
            panic!("expected result: {source}");
        };
        assert_eq!(
            display_type_with_resolver(
                result.type_id,
                &ast.type_environment,
                &strings,
                &paths.snapshot_table(),
            ),
            expected,
            "{source}"
        );
    }
    for items in [
        "[4_294_967_296 / 2]",
        "[4_294_967_296 / 2, cast 2]",
        "[[4_294_967_296 / 2]]",
        "[1, 4_294_967_296 / 2]",
        "[4_294_967_296 / 2, 1]",
    ] {
        let source = format!("{header}values #= {items}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0008",
            Some("invalid_number_literal.outside_fixed_scalar_range"),
        );
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::first("4_294_967_296").span_in(&source)),
            "{source}"
        );
    }
}

#[test]
fn division_supplies_the_next_cast_after_a_selected_method_wait() {
    let source = "Point = (value I32)\n\
        values #= [1 / 3, cast Point(1).size([1, 2]), cast 3]\n\
        width #I32 = 2\n\
        size #{this Point, n [width I32] -> I32: return n.length()}\n\
        result = values\n";
    let (ast, paths, strings) = parse_single_file_ast(source);
    assert!(
        ast.const_values
            .execution_meter()
            .borrow()
            .declaration_wait_resumptions
            >= 1,
        "the middle cast must wait for the selected method's parameter width"
    );
    let NodeKind::VariableDeclaration(result) = &start_function_body(&ast)[0].kind else {
        panic!("expected the completed collection");
    };
    assert_eq!(
        display_type_with_resolver(
            result.type_id,
            &ast.type_environment,
            &strings,
            &paths.snapshot_table(),
        ),
        "[F64]"
    );
}

#[test]
fn constant_collection_division_uses_a_typed_peer_in_either_order() {
    for (binding, items, expected) in [
        ("price #Dec2 = 0.50", "[price, 1 / 3]", "[Dec2]"),
        ("price #Dec2 = 0.50", "[1 / 3, price]", "[Dec2]"),
        ("price #Dec2 = 0.50", "[1, (1 / 3) * 3, price]", "[Dec2]"),
        ("price #F32 = 0.50", "[price, 1 / 3]", "[F32]"),
        ("price #F32 = 0.50", "[1 / 3, price]", "[F32]"),
        ("wide #F64 = 0.50", "[4_294_967_296 / 2, wide]", "[F64]"),
        ("wide #F64 = 0.50", "[wide, 4_294_967_296 / 2]", "[F64]"),
        ("seed #[Dec2] = [0.50]", "[[1 / 3], seed]", "[[Dec2]]"),
        ("seed #[Dec2] = [0.50]", "[seed, [1 / 3]]", "[[Dec2]]"),
        (
            "seed #[String -> Dec2] = [\"a\" -> 0.50]",
            "[seed, [\"b\" -> 1 / 3]]",
            "[[String -> Dec2]]",
        ),
    ] {
        let source = format!("{binding}\nvalues #= {items}\nresult = values\n");
        let (ast, paths, strings) = parse_single_file_ast(&source);
        let NodeKind::VariableDeclaration(result) = &start_function_body(&ast)[0].kind else {
            panic!("expected result: {source}");
        };
        assert_eq!(
            display_type_with_resolver(
                result.type_id,
                &ast.type_environment,
                &strings,
                &paths.snapshot_table(),
            ),
            expected,
            "{source}"
        );
    }
}

#[test]
fn constant_collection_peers_cannot_retype_concrete_numbers() {
    for (declaration, expected, found) in [
        ("values #= [count, half(3)]", "I32", "F64"),
        ("values #= [1, half(3), count]", "F64", "I32"),
        ("values #[I32] = [1, half(3)]", "I32", "F64"),
        ("values #[I32] = [1 / 3]", "I32", "F64"),
        ("values #= [count, 1 / 3]", "I32", "F64"),
        ("values #= [1 / 3, count]", "I32", "F64"),
        ("values #= [count / count, price]", "F64", "Dec2"),
        ("values #= [price, count / count]", "Dec2", "F64"),
    ] {
        let source = format!(
            "half #{{x I32 -> F64:\n    divisor I32 = 2\n    return x / divisor\n}}\ncount #= 1\nprice #Dec2 = 0.50\n{declaration}\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_eq!(ast_error_count(&failure), 1, "{declaration}");
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
        let facts = diagnostic.family_view::<TypeMismatchView>().unwrap();
        assert_eq!(facts.context, TypeMismatchContext::CollectionElement);
        assert_eq!(
            ast_first_error_type_display(&failure, facts.expected),
            expected,
            "{declaration}"
        );
        assert_eq!(
            ast_first_error_type_display(&failure, facts.found),
            found,
            "{declaration}"
        );
    }
}

#[test]
fn rejects_item_that_does_not_match_explicit_collection_type() {
    let failure = parse_single_file_ast_diagnostic("values ~[I32] = [1, \"bad\"]\n");
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    let facts = diagnostic
        .family_view::<TypeMismatchView>()
        .expect("the diagnostic is a type mismatch");
    assert_eq!(facts.context, TypeMismatchContext::CollectionElement);
}

#[test]
fn parses_growable_push_after_explicit_empty_collection() {
    let (ast, _, _) = parse_single_file_ast("values ~[I32] = []\n~values.push(1)\n");
    let body = start_function_body(&ast);

    let NodeKind::ExpressionStatement(push_expr) = &body[1].kind else {
        panic!("expected push statement");
    };

    assert_eq!(
        runtime_collection_builtin_op(&ast, *push_expr),
        CollectionBuiltinOp::PushGrowable
    );
}

#[test]
fn rejects_empty_collection_even_when_later_push_would_reveal_type() {
    let diagnostic = parse_single_file_ast_diagnostic("values ~= []\n~values.push(1)\n");

    assert_ast_diagnostic(&diagnostic, "MOTH-TYPE-0002", None);
}

#[test]
fn empty_literals_suggest_the_spelling_required_by_the_receiver() {
    for (receiver, literal, correction) in [
        ("[String -> I32]", "[]", "Use `[->]`"),
        ("[I32]", "[->]", "Use `[]`"),
    ] {
        let source = format!("take {{values {receiver}:}}\nf {{: take({literal}) }}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0002", None);
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::nth("[", 1).span_in(&source))
        );
        assert!(ast_first_error_rendered_message(&failure).contains(correction));
    }
    for source in [
        "items [4 I32] = [->]",
        "items ~[4 I32] = [->]",
        "Row = (items [4 I32] = [->])",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0002", None);
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::nth("[", 1).span_in(source))
        );
        let message = ast_first_error_rendered_message(&failure);
        assert!(
            message.contains("nonempty initializer")
                && message.contains("`[]` for an empty mutable binding or field default"),
            "{message}"
        );
    }
}

#[test]
fn rejects_missing_collection_item_after_comma() {
    let diagnostic = parse_single_file_ast_diagnostic("values ~= [1, , 2]\n");

    assert_ast_diagnostic(&diagnostic, "MOTH-SYNTAX-0027", None);
}

#[test]
fn closing_brace_in_place_of_map_value_reports_missing_value() {
    let source = "x = [\"key\" -> } ]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0033",
        Some("invalid_map_literal.missing_value_expression"),
    );
    let SiteRef::Local(span) = diagnostic.primary_site() else {
        panic!("expected the closing brace's source site");
    };
    let range = span.local().inline_range().expect("brace range");
    assert_eq!(&source[range.start() as usize..range.end() as usize], "}");
}

/// `;` closes a scope, never a literal entry. Every entry position must name the authored token
/// instead of dropping the rest of the entry window, including an entry that starts on the
/// closer, which must not reach the expression parser's empty-fragment invariant.
#[test]
fn rejects_statement_terminator_in_bracket_entries() {
    for source in [
        "values ~= [1; 2]\n",
        "values ~= [; 2]\n",
        "values ~= [1, 2; 3]\n",
        "values [I32] = [1; 2]\n",
        "scores [String -> I32] = [\"a\" -> 1; \"b\" -> 2]\n",
    ] {
        let diagnostic = parse_single_file_ast_diagnostic(source);

        assert_ast_diagnostic(&diagnostic, "MOTH-SYNTAX-0002", None);
    }
}

// --------------------------
//  Fallible handling on collections
// --------------------------

#[test]
fn parses_collection_get_with_fallback_handler_and_propagation() {
    let (ast, path_fork, string_table) = parse_single_file_ast(
        "read_or_default {values [I32], idx I32  -> I32:\n    return values.get(idx) catch {\n        then 0\n    }\n}\n\nread_with_handler {values [I32], idx I32  -> I32:\n    return values.get(idx) catch |err| {\n        io.line([: [err.message]])\n        then 0\n    }\n}\n\nforward_read {values [I32], idx I32  -> I32, Error!:\n    return values.get(idx)!\n}\n",
    );

    let fallback_body = function_body_by_name(&ast, &path_fork, &string_table, "read_or_default");
    let NodeKind::Return(values) = &fallback_body[0].kind else {
        panic!("expected return statement in fallback function");
    };
    assert!(matches!(
        expression_view(&ast, values[0]).operation(),
        ExpressionOperationView::ValueBlock(_)
    ));

    let handler_body = function_body_by_name(&ast, &path_fork, &string_table, "read_with_handler");
    let NodeKind::Return(values) = &handler_body[0].kind else {
        panic!("expected return statement in handler function");
    };
    assert!(matches!(
        expression_view(&ast, values[0]).operation(),
        ExpressionOperationView::ValueBlock(_)
    ));

    let propagation_body = function_body_by_name(&ast, &path_fork, &string_table, "forward_read");
    let NodeKind::Return(values) = &propagation_body[0].kind else {
        panic!("expected return statement in propagation function");
    };
    let view = expression_view(&ast, values[0]);
    let ExpressionOperationView::HandleFallible { handling, .. } = view.operation() else {
        panic!("expected handled fallible expression for propagation");
    };
    assert!(matches!(
        handling.handling,
        FallibleExpressionHandling::Propagate
    ));
}

// --------------------------
//  Collection mutators and accessors
// --------------------------

#[test]
fn parses_collection_mutators_and_length_calls() {
    let (ast, _, _) = parse_single_file_ast(
        "values ~= [1, 2, 3]\n~values.set(1, 9) catch {\n}\n~values.push(4)\nremoved = ~values.remove(2) catch {\n    then 0\n}\nsize = values.length()\n",
    );
    let body = start_function_body(&ast);

    let NodeKind::ExpressionStatement(set_expr) = &body[1].kind else {
        panic!("expected set(...) statement");
    };
    assert_eq!(
        handled_collection_builtin_op(&ast, *set_expr),
        CollectionBuiltinOp::Set
    );

    let NodeKind::ExpressionStatement(push_expr) = &body[2].kind else {
        panic!("expected push(...) statement");
    };
    assert_eq!(
        runtime_collection_builtin_op(&ast, *push_expr),
        CollectionBuiltinOp::PushGrowable
    );

    let NodeKind::VariableDeclaration(removed_decl) = &body[3].kind else {
        panic!("expected removed declaration");
    };
    assert_eq!(
        handled_collection_builtin_op(
            &ast,
            removed_decl
                .value
                .initializer()
                .expect("fixture initializer"),
        ),
        CollectionBuiltinOp::Remove
    );

    let NodeKind::VariableDeclaration(size_decl) = &body[4].kind else {
        panic!("expected length declaration");
    };
    assert_eq!(
        size_decl.type_id,
        builtin_type_ids::fixed_scalar(FixedScalar::I32)
    );
    assert_eq!(
        runtime_collection_builtin_op(
            &ast,
            size_decl.value.initializer().expect("fixture initializer")
        ),
        CollectionBuiltinOp::Length
    );
}

#[test]
fn parses_collection_mutators_with_explicit_receiver_tilde_prefix() {
    let (ast, _, _) = parse_single_file_ast(
        "values ~= [1, 2, 3]\n~values.push(4)\n~values.set(1, 9) catch {\n}\nremoved = ~values.remove(2) catch {\n    then 0\n}\nsize = values.length()\n",
    );
    let body = start_function_body(&ast);

    let NodeKind::ExpressionStatement(push_expr) = &body[1].kind else {
        panic!("expected push(...) statement");
    };
    assert_eq!(
        runtime_collection_builtin_op(&ast, *push_expr),
        CollectionBuiltinOp::PushGrowable
    );

    let NodeKind::ExpressionStatement(set_expr) = &body[2].kind else {
        panic!("expected set(...) statement");
    };
    assert_eq!(
        handled_collection_builtin_op(&ast, *set_expr),
        CollectionBuiltinOp::Set
    );

    let NodeKind::VariableDeclaration(removed_decl) = &body[3].kind else {
        panic!("expected removed declaration");
    };
    assert_eq!(
        handled_collection_builtin_op(
            &ast,
            removed_decl
                .value
                .initializer()
                .expect("fixture initializer"),
        ),
        CollectionBuiltinOp::Remove
    );
}

#[test]
fn accepts_unhandled_growable_collection_push() {
    let (ast, _, _) = parse_single_file_ast("values ~= [1, 2, 3]\n~values.push(4)\n");
    let body = start_function_body(&ast);

    let NodeKind::ExpressionStatement(push_expr) = &body[1].kind else {
        panic!("expected push statement");
    };

    let view = expression_view(&ast, *push_expr);
    let ExpressionOperationView::CollectionBuiltin { facts, .. } = view.operation() else {
        panic!("expected collection builtin call");
    };

    assert_eq!(facts.operation, CollectionBuiltinOp::PushGrowable);
    assert!(view.success_types().is_empty());
}

#[test]
fn rejects_unhandled_fixed_collection_push_result() {
    let diagnostic = parse_single_file_ast_diagnostic("items ~[2 I32] = [1, 2]\n~items.push(3)\n");

    assert_ast_diagnostic(
        &diagnostic,
        "MOTH-RULE-0046",
        Some("invalid_builtin_call.unhandled_fallible_call"),
    );
}

#[test]
fn rejects_catch_handler_on_growable_collection_push() {
    let diagnostic =
        parse_single_file_ast_diagnostic("values ~= [1, 2, 3]\n~values.push(4) catch {\n}\n");

    assert_ast_diagnostic(
        &diagnostic,
        "MOTH-RULE-0051",
        Some("invalid_fallible_handling.catch_on_non_fallible"),
    );
}

#[test]
fn rejects_propagation_on_growable_collection_push() {
    let diagnostic = parse_single_file_ast_diagnostic(
        "append {  -> Error!:
    values ~= [1, 2, 3]
    ~values.push(4)!
}
",
    );

    assert_ast_diagnostic(
        &diagnostic,
        "MOTH-RULE-0051",
        Some("invalid_fallible_handling.bang_on_non_fallible"),
    );
}

#[test]
fn parses_fixed_collection_push_with_fallback_handler() {
    let (ast, _, _) = parse_single_file_ast("items ~[2 I32] = [1, 2]\n~items.push(3) catch {\n}\n");
    let body = start_function_body(&ast);

    let NodeKind::ExpressionStatement(push_expr) = &body[1].kind else {
        panic!("expected push statement");
    };

    assert_eq!(
        handled_collection_builtin_op(&ast, *push_expr),
        CollectionBuiltinOp::PushFixed
    );
}

#[test]
fn parses_fixed_collection_push_postfix_propagation() {
    let (ast, path_fork, string_table) = parse_single_file_ast(
        "append {  -> Error!:
        items ~[2 I32] = [1, 2]
        ~items.push(3)!
    }
    ",
    );
    let body = function_body_by_name(&ast, &path_fork, &string_table, "append");

    let NodeKind::ExpressionStatement(push_expr) = &body[1].kind else {
        panic!("expected push statement");
    };

    assert_eq!(
        handled_collection_builtin_op(&ast, *push_expr),
        CollectionBuiltinOp::PushFixed
    );
}

#[test]
fn rejects_fixed_collection_push_fallback_value() {
    let diagnostic = parse_single_file_ast_diagnostic(
        "items ~[2 I32] = [1, 2]
~items.push(3) catch {
    then 0
}
",
    );

    assert_ast_diagnostic(
        &diagnostic,
        "MOTH-RULE-0051",
        Some("invalid_fallible_handling.fallback_values_for_error_only_result"),
    );
}

#[test]
fn rejects_mutating_collection_method_without_explicit_receiver_tilde() {
    let diagnostic = parse_single_file_ast_diagnostic("values ~= [1, 2, 3]\nvalues.push(4)\n");

    assert_ast_diagnostic(
        &diagnostic,
        "MOTH-RULE-0047",
        Some("invalid_receiver_call.mutable_receiver_missing_marker"),
    );

    let fixed_diagnostic =
        parse_single_file_ast_diagnostic("items ~[2 I32] = [1, 2]\nitems.push(3)\n");

    assert_ast_diagnostic(
        &fixed_diagnostic,
        "MOTH-RULE-0047",
        Some("invalid_receiver_call.mutable_receiver_missing_marker"),
    );
}

#[test]
fn rejects_explicit_receiver_tilde_for_collection_get_and_length() {
    let get_diagnostic = parse_single_file_ast_diagnostic(
        "values ~= [1, 2, 3]\nvalue = ~values.get(0) catch {\n    then 0\n}\n",
    );
    assert_ast_diagnostic(
        &get_diagnostic,
        "MOTH-RULE-0047",
        Some("invalid_receiver_call.unneeded_mutable_access_marker"),
    );

    let length_diagnostic =
        parse_single_file_ast_diagnostic("values ~= [1, 2, 3]\nvalue = ~values.length()\n");
    assert_ast_diagnostic(
        &length_diagnostic,
        "MOTH-RULE-0047",
        Some("invalid_receiver_call.unneeded_mutable_access_marker"),
    );
}

#[test]
fn parses_multiline_zero_argument_collection_and_map_builtins() {
    let source = "values = [1, 2]\ncount = values.length(\n)\nscores ~[String -> I32] = [\"Ada\" -> 10]\n~scores.clear(\n)\n";

    parse_single_file_ast(source);
}

#[test]
fn preserves_zero_argument_builtin_extra_argument_diagnostic() {
    let diagnostic = parse_single_file_ast_diagnostic("values = [1, 2]\nvalues.length(1)\n");

    assert_ast_diagnostic(
        &diagnostic,
        "MOTH-RULE-0046",
        Some("invalid_builtin_call.takes_no_arguments"),
    );
}

#[test]
fn rejects_pull_method_as_unknown_collection_member() {
    let diagnostic = parse_single_file_ast_diagnostic("values ~= [1, 2, 3]\nvalues.pull(1)\n");

    assert_ast_diagnostic(
        &diagnostic,
        "MOTH-RULE-0048",
        Some("invalid_field_access.unknown_member"),
    );
}

#[test]
fn rejects_get_index_assignment_as_removed_syntax() {
    let diagnostic = parse_single_file_ast_diagnostic("values = [1, 2, 3]\nvalues.get(0) = 9\n");

    assert_ast_diagnostic(
        &diagnostic,
        "MOTH-RULE-0044",
        Some("invalid_assignment_target.collection_get_target_not_writable"),
    );
}

#[test]
fn rejects_unhandled_collection_get_result() {
    let diagnostic =
        parse_single_file_ast_diagnostic("values ~= [1, 2, 3]\nvalue = values.get(0)\n");

    assert_ast_diagnostic(
        &diagnostic,
        "MOTH-RULE-0046",
        Some("invalid_builtin_call.unhandled_fallible_call"),
    );
}

#[test]
fn preserves_nested_builtin_diagnostic_origin_under_whole_expression_catch() {
    let (ast, path_fork, string_table) = parse_single_file_ast(
        "read {values [I32], index I32  -> I32:\n    return values.get(index) + 1 catch then 0\n}\n",
    );
    let body = function_body_by_name(&ast, &path_fork, &string_table, "read");
    let NodeKind::Return(values) = &body[0].kind else {
        panic!("expected return");
    };
    let whole = expression_view(&ast, values[0]);
    let ExpressionOperationView::ValueBlock(block) = whole.operation() else {
        panic!("expected whole-expression catch");
    };
    let ValueBlock::Catch(catch) = block else {
        panic!("expected catch value block");
    };

    assert!(whole.unhandled_typed_error_diagnostic().is_none());

    let protected = expression_view(&ast, catch.handled_value);
    let ExpressionOperationView::NumericBinary { left, .. } = protected.operation() else {
        panic!("expected protected addition");
    };
    let mut constants = ConstValueStore::default();
    let mut builder = AstExpressionBuilder::new().unwrap();
    let stand_in = builder
        .fixed_scalar(
            &mut constants,
            i32_value(0),
            protected.span(),
            protected.value_mode(),
        )
        .expect("fixture pending stand-in");
    let mut pending_facts = protected.failure_facts().cloned().unwrap_or_default();
    pending_facts.disposition = FailureDisposition::Pending;
    let pending = builder
        .with_failure_facts(stand_in, pending_facts)
        .expect("fixture pending failure facts");
    let pending = builder.view_owned(pending).expect("fixture pending view");
    let facts = pending_expression_failure_facts(pending, &TemplateIrStore::new(), &builder)
        .expect("pending failure facts for projected addition");
    assert_eq!(facts.disposition, FailureDisposition::Pending);
    let producer = facts
        .summary
        .first_typed
        .expect("unhandled nested get needs a typed error producer");
    let builtin_name = producer
        .builtin_name
        .expect("unhandled nested get names its builtin");
    assert_eq!(string_table.resolve(builtin_name), "get");
    assert_eq!(producer.span.or(protected.span()), left.span());
    let diagnostic = pending
        .unhandled_typed_error_diagnostic()
        .expect("unhandled nested get needs a builtin diagnostic");
    let compact = compact_bag_for_test(DiagnosticBag::from(diagnostic), None);
    let diagnostic = compact
        .first()
        .expect("the draft compacts to a diagnostic view");
    let facts = diagnostic
        .family_view::<InvalidBuiltinCallView>()
        .expect("unhandled nested get retains the invalid-builtin-call facts");
    assert_eq!(
        facts.reason,
        InvalidBuiltinCallReason::UnhandledFallibleCall
    );
    let diagnostic_builtin = facts
        .builtin_name
        .expect("unhandled nested get names its builtin");
    assert_eq!(string_table.resolve(diagnostic_builtin), "get");
    assert!(matches!(
        diagnostic.primary_site(),
        SiteRef::Local(span) if Some(span) == left.span()
    ));
}

#[test]
fn rejects_unhandled_collection_set_result() {
    let diagnostic = parse_single_file_ast_diagnostic("values ~= [1, 2, 3]\n~values.set(0, 9)\n");

    assert_ast_diagnostic(
        &diagnostic,
        "MOTH-RULE-0046",
        Some("invalid_builtin_call.unhandled_fallible_call"),
    );
}

#[test]
fn rejects_collection_set_fallback_value() {
    let diagnostic = parse_single_file_ast_diagnostic(
        "values ~= [1, 2, 3]\n~values.set(0, 9) catch {\n    then 0\n}\n",
    );

    assert_ast_diagnostic(
        &diagnostic,
        "MOTH-RULE-0051",
        Some("invalid_fallible_handling.fallback_values_for_error_only_result"),
    );
}

#[test]
fn rejects_discarded_collection_remove_success() {
    let diagnostic = parse_single_file_ast_diagnostic(
        "drop_removed {  -> Error!:\n    values ~= [1, 2, 3]\n    ~values.remove(0)!\n}\n",
    );

    assert_ast_diagnostic(
        &diagnostic,
        "MOTH-RULE-0051",
        Some("invalid_fallible_handling.success_value_discarded"),
    );
}

// --------------------------
//  Removed builtin error helpers
// --------------------------

#[test]
fn rejects_removed_builtin_error_helper_methods() {
    let diagnostic =
        parse_single_file_ast_diagnostic("err = Error(\"bad\")\nvalue = err.bubble()\n");

    assert_ast_diagnostic(
        &diagnostic,
        "MOTH-RULE-0048",
        Some("invalid_field_access.unknown_member"),
    );
}

// --------------------------
//  Fixed collection literals
// --------------------------

#[test]
fn fixed_collection_literal_within_capacity_is_accepted() {
    let (ast, _, string_table) = parse_single_file_ast("items [2 I32] = [1, 2]\n");
    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(decl) = &body[0].kind else {
        panic!("expected declaration");
    };

    assert_eq!(
        display_type_with_resolver(
            decl.type_id,
            &ast.type_environment,
            &string_table,
            &PathInternerBuilder::new().freeze(),
        ),
        "[2 I32]"
    );
}

// --------------------------
//  Map literals
// --------------------------

#[test]
fn parses_inferred_map_literal() {
    let (ast, _, string_table) =
        parse_single_file_ast("scores ~= [\"Ada\" -> 10, \"Grace\" -> 12]\n");
    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(scores_decl) = &body[0].kind else {
        panic!("expected scores declaration");
    };

    let entries = map_entries(
        &ast,
        scores_decl
            .value
            .initializer()
            .expect("fixture initializer"),
    );

    assert_eq!(entries.len(), 2);
    assert!(
        ast.type_environment.is_map_type(scores_decl.type_id),
        "expected map type id"
    );
    assert_eq!(
        display_type_with_resolver(
            scores_decl.type_id,
            &ast.type_environment,
            &string_table,
            &PathInternerBuilder::new().freeze(),
        ),
        "[String -> I32]"
    );
}

#[test]
fn parses_explicit_empty_map_literal() {
    let (ast, _, string_table) = parse_single_file_ast("scores [String -> I32] = [->]\n");
    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(scores_decl) = &body[0].kind else {
        panic!("expected scores declaration");
    };

    let entries = map_entries(
        &ast,
        scores_decl
            .value
            .initializer()
            .expect("fixture initializer"),
    );

    assert!(entries.is_empty());
    assert_eq!(
        display_type_with_resolver(
            scores_decl.type_id,
            &ast.type_environment,
            &string_table,
            &PathInternerBuilder::new().freeze(),
        ),
        "[String -> I32]"
    );
}

#[test]
fn parses_map_literal_with_runtime_key_expression() {
    let (ast, _, _) = parse_single_file_ast(
        "get_key {  -> String:\n    return \"Ada\"\n}\n\nscores ~= [get_key() -> 10]\n",
    );
    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(scores_decl) = &body[0].kind else {
        panic!("expected scores declaration");
    };

    let entries = map_entries(
        &ast,
        scores_decl
            .value
            .initializer()
            .expect("fixture initializer"),
    );

    assert_eq!(entries.len(), 1);
    assert!(
        matches!(
            expression_view(&ast, entries[0].0).operation(),
            ExpressionOperationView::Call(_)
        ),
        "expected runtime key expression"
    );
}

#[test]
fn parses_map_literal_with_bare_identifier_key_as_variable() {
    let (ast, _, _) = parse_single_file_ast("key = \"Ada\"\nscores ~= [key -> 10]\n");
    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(scores_decl) = &body[1].kind else {
        panic!("expected scores declaration, got: {:?}", body[1].kind);
    };

    let entries = map_entries(
        &ast,
        scores_decl
            .value
            .initializer()
            .expect("fixture initializer"),
    );

    assert_eq!(entries.len(), 1);
    assert!(
        matches!(
            expression_view(&ast, entries[0].0).operation(),
            ExpressionOperationView::Reference(_)
        ),
        "expected bare identifier key to be parsed as variable reference"
    );
}

#[test]
fn parses_map_literal_with_contextual_none_value() {
    let (ast, _, _) =
        parse_single_file_ast("scores ~[String -> I32?] = [\"Ada\" -> none, \"Grace\" -> 12]\n");
    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(scores_decl) = &body[0].kind else {
        panic!("expected scores declaration");
    };

    let entries = map_entries(
        &ast,
        scores_decl
            .value
            .initializer()
            .expect("fixture initializer"),
    );

    assert_eq!(entries.len(), 2);
    assert!(
        matches!(
            constant_payload(&ast, entries[0].1),
            Some(ConstValuePayload::OptionNone)
        ),
        "expected none in value position with option context"
    );
}

#[test]
fn parses_map_literal_with_string_key_coercion() {
    let (ast, _, _) = parse_single_file_ast("scores ~[String -> I32] = [\"Ada\" -> 10]\n");
    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(scores_decl) = &body[0].kind else {
        panic!("expected scores declaration");
    };

    let entries = map_entries(
        &ast,
        scores_decl
            .value
            .initializer()
            .expect("fixture initializer"),
    );

    assert_eq!(entries.len(), 1);
    assert!(
        matches!(
            constant_payload(&ast, entries[0].0),
            Some(ConstValuePayload::String(_))
        ),
        "expected string literal key"
    );
}

#[test]
fn parses_nested_map_literal_value() {
    let (ast, _, _) = parse_single_file_ast(
        "scores ~[String -> [String -> I32]] = [\"group\" -> [\"Ada\" -> 10]]\n",
    );
    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(scores_decl) = &body[0].kind else {
        panic!("expected scores declaration");
    };

    let entries = map_entries(
        &ast,
        scores_decl
            .value
            .initializer()
            .expect("fixture initializer"),
    );

    assert_eq!(entries.len(), 1);
    assert!(
        matches!(
            expression_view(&ast, entries[0].1).operation(),
            ExpressionOperationView::Map(_)
        ),
        "expected nested map literal value"
    );
}

#[test]
fn parses_map_type_alias_literal() {
    let (ast, _, string_table) =
        parse_single_file_ast("Scores as [String -> I32]\nscores Scores = [\"Ada\" -> 10]\n");
    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(scores_decl) = &body[0].kind else {
        panic!("expected scores declaration");
    };

    let entries = map_entries(
        &ast,
        scores_decl
            .value
            .initializer()
            .expect("fixture initializer"),
    );

    assert_eq!(entries.len(), 1);
    assert_eq!(
        display_type_with_resolver(
            scores_decl.type_id,
            &ast.type_environment,
            &string_table,
            &PathInternerBuilder::new().freeze(),
        ),
        "[String -> I32]"
    );
}

#[test]
fn rejects_collection_first_mixed_collection_map_entries() {
    let source = "scores ~= [1, \"key\" -> 2]\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0033",
        Some("invalid_map_literal.mixed_collection_map_entries"),
    );
    let SiteRef::Local(span) = diagnostic.primary_site() else {
        panic!("expected the conflicting assignment's source span");
    };
    let range = span.local().inline_range().expect("map separator range");
    let separator = source.rfind("->").expect("map entry has a separator");
    assert_eq!(range.start() as usize, separator);
    assert_eq!(range.end() as usize, separator + "->".len());
}

#[test]
fn map_type_arrows_bind_inside_their_own_brackets() {
    for (authored, initializer, displayed) in [
        ("[String -> I32?]", "[->]", "[String -> I32?]"),
        ("[String -> I32]?", "none", "[String -> I32]?"),
        ("[[String -> I32]]", "[]", "[[String -> I32]]"),
        ("[4 [String -> I32]]", "[]", "[4 [String -> I32]]"),
        ("[capacity [String -> I32]]", "[]", "[4 [String -> I32]]"),
        ("[[Char] -> I32]", "[->]", "[String -> I32]"),
        (
            "[String -> [U64 -> I32]]",
            "[->]",
            "[String -> [U64 -> I32]]",
        ),
        ("[String -> I32]", "make()", "[String -> I32]"),
    ] {
        let source = format!(
            "capacity #I32 = 4\nmake {{-> [String -> I32]: return [\"Priya\" -> 1]}}\nvalue ~{authored} = {initializer}\n"
        );
        let (ast, _, strings) = parse_single_file_ast(&source);
        let NodeKind::VariableDeclaration(value) = &start_function_body(&ast)[0].kind else {
            panic!("expected the typed binding for {authored}");
        };
        assert_eq!(
            display_type_with_resolver(
                value.type_id,
                &ast.type_environment,
                &strings,
                &PathInternerBuilder::new().freeze(),
            ),
            displayed,
            "{authored}"
        );
    }
}

#[test]
fn nested_equals_and_literal_arrows_do_not_select_a_map() {
    for (binding, displayed) in [
        ("value = [f(x = 1)]", "[I32]"),
        ("value = [:a -> b]", "String"),
        ("value = [[\"Priya\" -> f(x = 1)]]", "[[String -> I32]]"),
    ] {
        let source = format!("f {{x I32 -> I32: return x}}\n{binding}\n");
        let (ast, _, strings) = parse_single_file_ast(&source);
        let NodeKind::VariableDeclaration(value) = &start_function_body(&ast)[0].kind else {
            panic!("expected the binding for {binding}");
        };
        assert_eq!(
            display_type_with_resolver(
                value.type_id,
                &ast.type_environment,
                &strings,
                &PathInternerBuilder::new().freeze(),
            ),
            displayed,
            "{binding}"
        );
    }

    // Alpha has no element receiver for an anonymous literal. Its field `=` must not add a map error.
    let failure = parse_single_file_ast_diagnostic("Row = (x I32)\nvalue [Row] = [(x = 1)]\n");
    assert_ast_diagnostic(&failure, "MOTH-TYPE-0006", None);
}

#[test]
fn malformed_map_separators_report_their_own_cause() {
    let equals = "common_syntax_mistake.map_equals_separator";
    let spacing = "common_syntax_mistake.invalid_symbolic_spacing";
    let mixed = "invalid_map_literal.mixed_collection_map_entries";
    for (literal, code, reason, site, nth) in [
        (
            "[a -> b -> c]",
            "MOTH-SYNTAX-0033",
            "invalid_map_literal.chained_arrow",
            "->",
            1,
        ),
        (
            "[-> 1]",
            "MOTH-SYNTAX-0033",
            "invalid_map_literal.missing_key_expression",
            "->",
            0,
        ),
        (
            "[1 ->]",
            "MOTH-SYNTAX-0033",
            "invalid_map_literal.missing_value_expression",
            "]",
            0,
        ),
        ("[1->]", "MOTH-SYNTAX-0031", spacing, "->", 0),
        (
            "[->,]",
            "MOTH-SYNTAX-0033",
            "invalid_map_literal.missing_key_expression",
            "->",
            0,
        ),
        ("[a-> b]", "MOTH-SYNTAX-0031", spacing, "->", 0),
        ("[a ->b]", "MOTH-SYNTAX-0031", spacing, "->", 0),
        ("[a->b]", "MOTH-SYNTAX-0031", spacing, "->", 0),
        ("[a -> b, 2]", "MOTH-SYNTAX-0033", mixed, "]", 0),
        ("[2, a -> b]", "MOTH-SYNTAX-0033", mixed, "->", 0),
        ("[a -> b, c = d]", "MOTH-SYNTAX-0031", equals, "=", 0),
        ("[a = b]", "MOTH-SYNTAX-0031", equals, "=", 0),
        ("[2, a = b]", "MOTH-SYNTAX-0031", equals, "=", 0),
        ("[=]", "MOTH-SYNTAX-0031", equals, "=", 0),
        (
            "[a -> b, c == d]",
            "MOTH-SYNTAX-0031",
            "common_syntax_mistake.equality_operator",
            "==",
            0,
        ),
        ("[a->b, c == d]", "MOTH-SYNTAX-0031", spacing, "->", 0),
        (
            "[-> 1, 2 == 3]",
            "MOTH-SYNTAX-0033",
            "invalid_map_literal.missing_key_expression",
            "->",
            0,
        ),
        (
            "[a -> b->c, c == d]",
            "MOTH-SYNTAX-0033",
            "invalid_map_literal.chained_arrow",
            "->",
            1,
        ),
        ("[2, a->b, c = d]", "MOTH-SYNTAX-0033", mixed, "->", 0),
    ] {
        let source = format!("f {{a I32, b I32, c I32, d I32: value ~= {literal}}}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(&failure, code, Some(reason));
        let start = source.find(literal).expect("literal")
            + literal.match_indices(site).nth(nth).expect("site").0;
        let SiteRef::Local(span) = diagnostic.primary_site() else {
            panic!("expected a source site for {literal}");
        };
        let range = span.local().inline_range().expect("inline separator span");
        assert_eq!(
            (range.start() as usize, range.end() as usize),
            (start, start + site.len()),
            "{literal}"
        );
    }
    for (literal, code, site) in [
        ("[a - > b]", "MOTH-SYNTAX-0024", "-"),
        ("[(a -> b)]", "MOTH-SYNTAX-0012", "->"),
    ] {
        let source = format!("f {{a I32, b I32: value ~= {literal}}}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(&failure, code, None);
        let range = ast_error_primary_span(diagnostic)
            .and_then(|span| span.local().inline_range())
            .expect("inline token span");
        assert_eq!(
            &source[range.start() as usize..range.end() as usize],
            site,
            "{literal}"
        );
    }
}

#[test]
fn segmented_default_keeps_map_arrow_adjacency_and_span() {
    // The line break after `+` splits this callable default into two token runs.
    let source = "f {n I32 = 2 +\n    [\"é\" -- key\r\n ->1].length(): }\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0031",
        Some("common_syntax_mistake.invalid_symbolic_spacing"),
    );
    let range = ast_error_primary_span(diagnostic)
        .and_then(|span| span.local().inline_range())
        .expect("inline arrow span");
    let start = source.find("->").expect("authored arrow");
    assert_eq!(
        (range.start() as usize, range.end() as usize),
        (start, start + 2)
    );
    assert_eq!(
        ast_first_error_rendered_message(&failure),
        "Map arrow '->' requires whitespace after it."
    );
}

#[test]
fn map_literal_does_not_match_an_explicit_collection_type() {
    let diagnostic = parse_single_file_ast_diagnostic("values [String] = [\"a\" -> 1]\n");

    assert_ast_diagnostic(&diagnostic, "MOTH-TYPE-0001", None);
}

#[test]
fn rejects_c_family_comparisons_in_bracket_heads() {
    for (literal, reason) in [
        ("[left == right]", "common_syntax_mistake.equality_operator"),
        (
            "[left == right: text]",
            "common_syntax_mistake.equality_operator",
        ),
        ("[1, 2 == 3]", "common_syntax_mistake.equality_operator"),
        (
            "[true != false: text]",
            "common_syntax_mistake.inequality_operator",
        ),
    ] {
        let source = format!("left = true\nright = false\nvalues ~= {literal}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0031", Some(reason));
    }
}

#[test]
fn separated_propagation_and_assignment_select_the_map_lane() {
    let (ast, paths, strings) = parse_single_file_ast(concat!(
        "read { -> I32, Error!:\n    return 4\n}\n",
        "make { -> [I32 -> I32], Error!:\n    items = [read()! -> 1]\n    return items\n}\n",
    ));
    let body = function_body_by_name(&ast, &paths, &strings, "make");
    let NodeKind::VariableDeclaration(items) = &body[0].kind else {
        panic!("expected the map binding");
    };
    let entries = map_entries(&ast, items.value.initializer().expect("map literal"));
    assert_eq!(
        fixed_scalar_constant(&ast, entries[0].1),
        Some(i32_value(1))
    );
}

#[test]
fn rejects_unknown_bare_identifier_key() {
    let diagnostic =
        parse_single_file_ast_diagnostic("scores ~[String -> I32] = [unknown_key -> 10]\n");

    assert_ast_diagnostic(&diagnostic, "MOTH-RULE-0034", None);
}

// --------------------------
//  Map builtin helpers
// --------------------------

fn runtime_map_builtin_op(ast: &Ast, expression: ExprId) -> MapBuiltinOp {
    let view = expression_view(ast, expression);
    let ExpressionOperationView::MapBuiltin { facts, .. } = view.operation() else {
        panic!("expected map builtin call expression");
    };
    facts.operation
}

fn handled_map_builtin_op(ast: &Ast, expression: ExprId) -> MapBuiltinOp {
    runtime_map_builtin_op(ast, handled_runtime_call(ast, expression))
}

// --------------------------
//  Map builtin parsing
// --------------------------

#[test]
fn parses_map_get_with_catch_handler() {
    let (ast, _, _) = parse_single_file_ast(
        "scores ~[String -> I32] = [\"Ada\" -> 10]\nvalue = scores.get(\"Ada\") catch {\n    then 0\n}\n",
    );
    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(value_decl) = &body[1].kind else {
        panic!("expected value declaration");
    };

    assert_eq!(
        handled_map_builtin_op(
            &ast,
            value_decl.value.initializer().expect("fixture initializer")
        ),
        MapBuiltinOp::Get
    );
}

#[test]
fn parses_map_get_with_propagation() {
    let (ast, path_fork, string_table) = parse_single_file_ast(
        "get_value {scores [String -> I32]  -> I32, Error!:\n    return scores.get(\"Ada\")!\n}\n",
    );
    let body = function_body_by_name(&ast, &path_fork, &string_table, "get_value");

    let NodeKind::Return(values) = &body[0].kind else {
        panic!("expected return statement");
    };

    assert_eq!(handled_map_builtin_op(&ast, values[0]), MapBuiltinOp::Get);
}

#[test]
fn parses_map_contains() {
    let (ast, _, _) = parse_single_file_ast(
        "scores ~[String -> I32] = [\"Ada\" -> 10]\nfound = scores.contains(\"Ada\")\n",
    );
    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(found_decl) = &body[1].kind else {
        panic!("expected found declaration");
    };

    assert_eq!(
        runtime_map_builtin_op(
            &ast,
            found_decl.value.initializer().expect("fixture initializer")
        ),
        MapBuiltinOp::Contains
    );
}

#[test]
fn parses_map_set_with_mutable_receiver() {
    let (ast, _, _) = parse_single_file_ast(
        "scores ~[String -> I32] = [\"Ada\" -> 10]\n~scores.set(\"Linus\", 7) catch {\n}\n",
    );
    let body = start_function_body(&ast);

    let NodeKind::ExpressionStatement(expr) = &body[1].kind else {
        panic!("expected expression statement");
    };

    assert_eq!(handled_map_builtin_op(&ast, *expr), MapBuiltinOp::Set);
}

#[test]
fn parses_map_remove_with_mutable_receiver() {
    let (ast, _, _) = parse_single_file_ast(
        "scores ~[String -> I32] = [\"Ada\" -> 10]\nremoved = ~scores.remove(\"Ada\") catch {\n    then 0\n}\n",
    );
    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(removed_decl) = &body[1].kind else {
        panic!("expected removed declaration");
    };

    assert_eq!(
        handled_map_builtin_op(
            &ast,
            removed_decl
                .value
                .initializer()
                .expect("fixture initializer"),
        ),
        MapBuiltinOp::Remove
    );
}

#[test]
fn parses_map_clear_with_mutable_receiver() {
    let (ast, _, _) =
        parse_single_file_ast("scores ~[String -> I32] = [\"Ada\" -> 10]\n~scores.clear()\n");
    let body = start_function_body(&ast);

    let NodeKind::ExpressionStatement(expr) = &body[1].kind else {
        panic!("expected expression statement");
    };

    assert_eq!(runtime_map_builtin_op(&ast, *expr), MapBuiltinOp::Clear);
}

#[test]
fn parses_map_length_method() {
    let (ast, _, _) = parse_single_file_ast(
        "scores [String -> I32] = [\"Ada\" -> 10]\ncount I32 = scores.length()\n",
    );
    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(count_decl) = &body[1].kind else {
        panic!("expected count declaration");
    };

    assert_eq!(
        runtime_map_builtin_op(
            &ast,
            count_decl.value.initializer().expect("fixture initializer")
        ),
        MapBuiltinOp::Length
    );
}

#[test]
fn rejects_map_get_index_assignment() {
    let diagnostic = parse_single_file_ast_diagnostic(
        "scores ~[String -> I32] = [\"Ada\" -> 10]\nscores.get(\"Ada\") = 5\n",
    );

    assert_ast_diagnostic(
        &diagnostic,
        "MOTH-RULE-0044",
        Some("invalid_assignment_target.map_get_target_not_writable"),
    );
}

#[test]
fn rejects_map_mutation_on_immutable_binding() {
    let diagnostic = parse_single_file_ast_diagnostic(
        "scores [String -> I32] = [\"Ada\" -> 10]\n~scores.set(\"Linus\", 7)!\n",
    );

    assert_ast_diagnostic(
        &diagnostic,
        "MOTH-RULE-0047",
        Some("invalid_receiver_call.mutable_marker_on_immutable_receiver"),
    );
}

#[test]
fn rejects_map_contains_with_fallible_suffix() {
    let diagnostic = parse_single_file_ast_diagnostic(
        "scores ~[String -> I32] = [\"Ada\" -> 10]\nvalue = scores.contains(\"Ada\")!\n",
    );

    assert_ast_diagnostic(
        &diagnostic,
        "MOTH-RULE-0051",
        Some("invalid_fallible_handling.bang_on_non_fallible"),
    );
}

#[test]
fn rejects_map_clear_with_fallible_suffix() {
    let diagnostic = parse_single_file_ast_diagnostic(
        "scores ~[String -> I32] = [\"Ada\" -> 10]\n~scores.clear()!\n",
    );

    assert_ast_diagnostic(
        &diagnostic,
        "MOTH-RULE-0051",
        Some("invalid_fallible_handling.bang_on_non_fallible"),
    );
}

#[test]
fn rejects_map_length_with_fallible_suffix() {
    let diagnostic = parse_single_file_ast_diagnostic(
        "scores ~[String -> I32] = [\"Ada\" -> 10]\ncount = scores.length()!\n",
    );

    assert_ast_diagnostic(
        &diagnostic,
        "MOTH-RULE-0051",
        Some("invalid_fallible_handling.bang_on_non_fallible"),
    );
}

#[test]
fn rejects_map_builtin_as_free_function() {
    let diagnostic = parse_single_file_ast_diagnostic(
        "scores ~[String -> I32] = [\"Ada\" -> 10]\nvalue = get(scores, \"Ada\")!\n",
    );

    assert_ast_diagnostic(&diagnostic, "MOTH-RULE-0034", None);
}

#[test]
fn map_builtin_wins_before_visible_value_name() {
    // A visible free function named `get` must not capture `scores.get(...)`.
    // Map member syntax is compiler-owned once the receiver has a map type.
    let (ast, path_fork, string_table) = parse_single_file_ast(
        "get {key String  -> I32:\n    return 0\n}\n\nget_value {scores [String -> I32]  -> I32, Error!:\n    return scores.get(\"Ada\")!\n}\n",
    );
    let body = function_body_by_name(&ast, &path_fork, &string_table, "get_value");

    let NodeKind::Return(values) = &body[0].kind else {
        panic!("expected return statement");
    };

    assert_eq!(handled_map_builtin_op(&ast, values[0]), MapBuiltinOp::Get);
}

#[test]
fn rejects_map_value_that_does_not_match_explicit_map_type() {
    let failure = parse_single_file_ast_diagnostic("values [String -> I32] = [\"a\" -> \"no\"]\n");
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    let facts = diagnostic
        .family_view::<TypeMismatchView>()
        .expect("the diagnostic is a type mismatch");
    assert_eq!(facts.context, TypeMismatchContext::MapValue);
}

#[test]
fn bracket_head_rejects_leading_delimiters_with_unexpected_token() {
    use crate::compiler_frontend::compiler_messages::DiagnosticToken;
    use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::{
        UnexpectedTokenShape, UnexpectedTokenView,
    };
    use crate::compiler_frontend::tokenizer::tokens::TokenTag;

    for (source, token_text, expected_tag) in [
        ("x = [else]\n", "else", TokenTag::ELSE),
        ("x = [1, else]\n", "else", TokenTag::ELSE),
        ("x = [else -> 1]\n", "else", TokenTag::ELSE),
        ("x = [\"a\" -> else]\n", "else", TokenTag::ELSE),
        ("x = [\"a\" -> ;]\n", ";", TokenTag::END),
        ("x = [case]\n", "case", TokenTag::CASE),
        ("x = [when]\n", "when", TokenTag::WHEN),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0002", None);
        assert!(
            matches!(
                diagnostic.family_view::<UnexpectedTokenView>().unwrap().shape,
                UnexpectedTokenShape::Token(found)
                    if found == DiagnosticToken::from_static_tag(expected_tag)
            ),
            "{source}"
        );
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::first(token_text).span_in(source)),
            "{source}"
        );
    }

    // Valid `else`, inline `then ... else ...` and `case ... else:` stay accepted.
    parse_single_file_ast(concat!(
        "pick {flag Bool, score I32 -> String:\n",
        "    label = if flag then \"yes\" else \"no\"\n",
        "    if flag {\n",
        "        io.line(label)\n",
        "    else:\n",
        "        io.line(\"other\")\n",
        "    }\n",
        "    return if score {\n",
        "        case < 0: then \"low\"\n",
        "        else: then label\n",
        "    }\n",
        "}\n",
    ));
}
