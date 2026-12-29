//! Choice expression parsing tests.
//!
//! WHAT: validates `Choice::Variant` expression resolution and diagnostics.
//! WHY: alpha choices are unit-variant-only and must fail fast for unknown/deferred forms.

use crate::compiler_frontend::ast::ast_nodes::NodeKind;
use crate::compiler_frontend::ast::expressions::expression_store::ExpressionOperationView;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    names_declarations::TypeUsedAsValueView, token_lexical::CommonSyntaxMistakeView,
};
use crate::compiler_frontend::compiler_messages::{
    ChoiceVariantSeparatorGap, NameNamespace, TypeUsedAsValueReason,
};
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::tests::ast_fixture_support::{
    function_body_by_name, start_function_body,
};
use crate::compiler_frontend::tests::parse_support::{
    LayoutSite, assert_ast_diagnostic, ast_error_primary_span, parse_single_file_ast,
    parse_single_file_ast_diagnostic,
};

#[test]
fn resolves_choice_variant_expressions_with_choice_types() {
    let (ast, path_fork, string_table) = parse_single_file_ast(
        "Status = (:Ready, Busy)\n\
     echo_status {status Status  -> Status:\n\
         return status\n\
     }\n\
     make_status {  -> Status:\n\
         selected = Status::Busy\n\
         return echo_status(selected)\n\
     }\n\
     current Status = Status::Ready\n\
     next = make_status()\n",
    );

    let start_body = start_function_body(&ast);
    let current_declaration = start_body
        .iter()
        .find_map(|node| match &node.kind {
            NodeKind::VariableDeclaration(declaration)
                if path_fork
                    .component(declaration.id)
                    .map(|id| string_table.resolve(id))
                    == Some("current") =>
            {
                Some(declaration)
            }
            _ => None,
        })
        .expect("expected 'current' declaration in start function");

    let choice = ast
        .expressions
        .view(
            current_declaration
                .value
                .initializer()
                .expect("fixture initializer"),
        )
        .expect("fixture initializer belongs to AST");
    let ExpressionOperationView::Choice { tag, .. } = choice.operation() else {
        panic!("expected Choice operation");
    };
    let current_type_id = current_declaration.type_id;
    let Some(definition) = ast
        .type_environment
        .custom_type_for(current_type_id)
        .filter(|definition| definition.has_variants())
    else {
        panic!("expected the current declaration to have a registered choice type");
    };
    assert_eq!(tag, 0, "expected Status::Ready to have tag 0");
    assert_eq!(
        path_fork
            .component(definition.path)
            .map(|id| string_table.resolve(id)),
        Some("Status"),
        "expected nominal path to be Status"
    );

    let make_status_body = function_body_by_name(&ast, &path_fork, &string_table, "make_status");
    let selected_declaration = make_status_body
        .iter()
        .find_map(|node| match &node.kind {
            NodeKind::VariableDeclaration(declaration)
                if path_fork
                    .component(declaration.id)
                    .map(|id| string_table.resolve(id))
                    == Some("selected") =>
            {
                Some(declaration)
            }
            _ => None,
        })
        .expect("expected 'selected' declaration in make_status");

    let selected = ast
        .expressions
        .view(
            selected_declaration
                .value
                .initializer()
                .expect("fixture initializer"),
        )
        .expect("fixture initializer belongs to AST");
    let ExpressionOperationView::Choice { tag, .. } = selected.operation() else {
        panic!("expected Choice operation");
    };
    let Some(TypeDefinition::Custom(definition)) =
        ast.type_environment.get(selected_declaration.type_id)
    else {
        panic!("expected the selected declaration to have a registered choice type");
    };
    assert_eq!(tag, 1, "expected Status::Busy to have tag 1");
    assert_eq!(
        path_fork
            .component(definition.path)
            .map(|id| string_table.resolve(id)),
        Some("Status"),
        "expected nominal path to be Status"
    );
    assert_eq!(
        selected_declaration.type_id, current_type_id,
        "choice literals should share the declaration-backed semantic type"
    );
}

#[test]
fn reports_unknown_choice_variant_with_targeted_diagnostic() {
    let failure = parse_single_file_ast_diagnostic(
        "Status = (:Ready, Busy)\n\
         value = Status::Unknown\n",
    );
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0029",
        Some("invalid_choice_variant.unknown_variant"),
    );
}

#[test]
fn contextual_variant_requires_a_receiving_type() {
    let source = "Status = (: Ready)\nvalue = ::Ready\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0029",
        Some("invalid_choice_variant.unreceived_variant"),
    );
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(LayoutSite::nth("::", 0).span_in(source))
    );
}

#[test]
fn variant_parentheses_follow_total_selected_fields() {
    for source in [
        "Status = (count I32 = 0 : Ready)\nvalue = Status::Ready\n",
        "Status = (: Ready = (count I32 = 0))\nvalue = Status::Ready\n",
        "Status = (count I32 : Ready)\nvalue = Status::Ready\n",
        "Status = (count I32 = 0 : Ready)\nvalue Status = ::Ready\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0029",
            Some("invalid_choice_variant.variant_missing_parentheses"),
        );
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::nth("Ready", 1).span_in(source))
        );
    }

    let missing_field =
        parse_single_file_ast_diagnostic("Status = (count I32 : Ready)\nvalue = Status::Ready()\n");
    assert_ast_diagnostic(
        &missing_field,
        "MOTH-RULE-0054",
        Some("invalid_call_shape.missing_argument"),
    );
    let fieldless =
        parse_single_file_ast_diagnostic("Direction = (: North)\nvalue = Direction::North()\n");
    assert_ast_diagnostic(
        &fieldless,
        "MOTH-RULE-0029",
        Some("invalid_choice_variant.unit_variant_with_parentheses"),
    );

    parse_single_file_ast(
        "Status = (count I32 = 0 : Ready, Done = (value I32 = 1))\n\
         first = Status::Ready()\n\
         second Status = ::Done()\n\
         Direction = (: North)\n\
         third = Direction::North\n",
    );
}

#[test]
fn reports_spacing_after_choice_separator_without_variant_text() {
    assert_choice_separator_gap(
        "Status = (:Ready, Busy)\nvalue = Status::\n",
        ChoiceVariantSeparatorGap::After,
    );
}

#[test]
fn rejects_line_break_or_comment_before_choice_separator() {
    for reference in ["Status\n::Ready", "Status -- note\n::Ready"] {
        let source = format!("Status = (:Ready)\nvalue = {reference}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0037",
            Some("type_used_as_value.bare_type_name"),
        );
        let facts = diagnostic
            .family_view::<TypeUsedAsValueView>()
            .expect("line-separated qualifier retains its namespace facts");
        assert_eq!(facts.expected, NameNamespace::Value);
        assert_eq!(facts.found, NameNamespace::Type);
    }
}

#[test]
fn generic_choice_application_in_value_position_is_a_type_annotation() {
    let source = r#"
T = {}
Maybe of T = (:
    Some = ( value T ),
    Empty,
)

value = Maybe of I32
"#;
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0037",
        Some("type_used_as_value.generic_choice_application"),
    );
    let facts = diagnostic
        .family_view::<TypeUsedAsValueView>()
        .expect("generic choice application retains its namespace facts");
    assert_eq!(facts.expected, NameNamespace::Value);
    assert_eq!(facts.found, NameNamespace::Type);
    assert_eq!(
        facts.reason,
        TypeUsedAsValueReason::GenericChoiceApplication
    );
}

fn assert_choice_separator_gap(source: &str, expected_gap: ChoiceVariantSeparatorGap) {
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0031",
        Some("common_syntax_mistake.invalid_choice_variant_spacing"),
    );
    let facts = diagnostic
        .family_view::<CommonSyntaxMistakeView>()
        .expect("choice separator spacing retains its typed gap");
    assert_eq!(facts.choice_gap, Some(expected_gap));
}

#[test]
fn rejects_choice_separator_gaps_in_expressions() {
    for (constructor, expected_gap) in [
        ("Status ::Ready", ChoiceVariantSeparatorGap::Before),
        ("Status:: Ready", ChoiceVariantSeparatorGap::After),
        ("Status :: Ready", ChoiceVariantSeparatorGap::Both),
        ("Status::\nReady", ChoiceVariantSeparatorGap::After),
        (
            "Status:: -- comment\nReady",
            ChoiceVariantSeparatorGap::After,
        ),
    ] {
        let source = format!("Status = (:Ready)\nvalue = {constructor}\n");
        assert_choice_separator_gap(&source, expected_gap);
    }
}

#[test]
fn rejects_newline_after_choice_separator_in_function_body() {
    assert_choice_separator_gap(
        "Status = (:Ready)\n\
         make {  -> Status:\n\
             return Status::\n\
                 Ready\n\
         }\n",
        ChoiceVariantSeparatorGap::After,
    );
}

#[test]
fn direct_choice_constructor_projects_common_fields_and_checks_siblings() {
    use crate::compiler_frontend::ast::const_values::ConstValuePayload;

    let source = concat!(
        "Holder = (n I32: Plain, Other = (extra I32))\n",
        "Outer = (inner Holder: Wrap)\n",
        "Box = (v I32 = Holder::Plain(2).n)\n",
        "named #= Holder::Plain(2)\n",
        "a #I32 = Holder::Plain(2).n\n",
        "b #I32 = named.n\n",
        "c #I32 = Outer::Wrap(Holder::Plain(2)).inner.n\n",
        "d #I32 = Box().v\n",
        "run {-> I32: return Holder::Plain(2).n}\n",
        "summary #String = [:[a]|[b]|[c]|[d]]\n",
        "result = summary\n",
    );
    let (ast, path_fork, string_table) = parse_single_file_ast(source);
    let summary = start_function_body(&ast)
        .iter()
        .find_map(|node| match &node.kind {
            NodeKind::VariableDeclaration(decl)
                if path_fork
                    .component(decl.id)
                    .map(|id| string_table.resolve(id))
                    == Some("result") =>
            {
                let init = ast.expressions.view(decl.value.initializer()?).ok()?;
                match init.operation() {
                    ExpressionOperationView::Constant(value) => Some(value),
                    ExpressionOperationView::Reference(path) => {
                        ast.const_values.value_for_path(&path)
                    }
                    _ => None,
                }
            }
            _ => None,
        })
        .expect("expected folded summary constant");
    match ast.const_values.payload(summary) {
        Some(ConstValuePayload::String(
            crate::compiler_frontend::ast::const_values::store::ConstStringValue::Text(text),
        )) => assert_eq!(string_table.resolve(*text), "2|2|2|2"),
        other => panic!("expected folded summary string, got {other:?}"),
    }

    let payload_dot =
        "Holder = (n I32: Other = (extra I32))\nbad #I32 = Holder::Other(2, 9).extra\n";
    let failure = parse_single_file_ast_diagnostic(payload_dot);
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0048",
        Some("invalid_field_access.choice_payload_projection"),
    );

    let sibling_div_zero =
        "Holder = (n I32: Other = (extra I32))\nbad #I32 = Holder::Other(2, 1 // 0).n\n";
    let failure = parse_single_file_ast_diagnostic(sibling_div_zero);
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.divide_by_zero"),
    );
}
