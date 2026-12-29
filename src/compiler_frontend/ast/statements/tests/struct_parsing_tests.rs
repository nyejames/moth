//! Struct parsing regression tests.
//!
//! WHAT: validates struct definitions, defaults, constructors, and field access.
//! WHY: struct parsing feeds both type resolution and HIR place lowering.

use crate::compiler_frontend::ast::Ast;
use crate::compiler_frontend::ast::ast_nodes::{DeclarationValue, NodeKind};
use crate::compiler_frontend::ast::const_values::{ConstValueId, ConstValuePayload};
use crate::compiler_frontend::ast::expressions::expression_store::{
    ExpressionOperationView, ExpressionView,
};
use crate::compiler_frontend::compiler_messages::TypeMismatchContext;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::TypeMismatchView;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::ids::{TypeId, builtin_type_ids};
use crate::compiler_frontend::tests::ast_fixture_support::start_function_body;
use crate::compiler_frontend::tests::parse_support::{
    LayoutSite, assert_ast_diagnostic, ast_error_label_spans, ast_error_primary_span,
    ast_first_error_rendered_message, parse_single_file_ast, parse_single_file_ast_build_result,
    parse_single_file_ast_diagnostic,
};
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

/// One exact `I32` scalar value for struct-default fixtures.
///
/// WHY: an unconstrained whole literal defaults to `I32`, so completed defaults carry the exact
///      `I32` identity.
fn i32_value(value: i64) -> FixedScalarValue {
    FixedScalarValue::signed(FixedScalar::I32, value).expect("test literal fits I32")
}

/// Resolves a parsed declaration initializer to its expression view.
fn initializer_view<'a>(ast: &'a Ast, declaration_value: &DeclarationValue) -> ExpressionView<'a> {
    let id = declaration_value
        .initializer()
        .expect("fixture initializer");
    ast.expressions.view(id).expect("fixture expression view")
}

/// Returns the folded constant behind a struct field default.
///
/// WHY: struct field defaults are stored as folded constants, not as authored expressions.
fn default_constant(declaration_value: &DeclarationValue) -> ConstValueId {
    declaration_value
        .default()
        .expect("fixture field default constant")
}

/// Returns the `OptionSome` payload id behind a present optional default.
///
/// WHY: a present optional default folds to `OptionSome(inner)` carrying the declared optional
///      type on the outer value.
fn optional_payload_inner(ast: &Ast, id: ConstValueId, optional_type: TypeId) -> ConstValueId {
    assert_eq!(
        ast.const_values
            .metadata(id)
            .expect("optional default metadata")
            .type_id,
        optional_type,
        "a present optional default must keep its declared optional type"
    );
    let Some(ConstValuePayload::OptionSome(inner)) = ast.const_values.payload(id) else {
        panic!("a present optional default should fold to OptionSome");
    };
    *inner
}

/// Returns the constant payload behind a constant-backed expression view.
fn constant_payload_of<'a>(ast: &'a Ast, view: ExpressionView<'a>) -> &'a ConstValuePayload {
    let ExpressionOperationView::Constant(id) = view.operation() else {
        panic!("expected a constant-backed expression");
    };
    ast.const_values
        .payload(id)
        .expect("constant id must resolve to a payload")
}

#[test]
fn parses_struct_definitions_with_field_defaults() {
    let (ast, path_fork, string_table) =
        parse_single_file_ast("Point = (\n    x I32,\n    y I32 = 2,\n)\n");

    let struct_node = ast
        .nodes
        .iter()
        .find(|node| {
            matches!(
                &node.kind,
                NodeKind::StructDefinition(path, ..)
                    if path_fork
                        .component(*path)
                        .map(|id| string_table.resolve(id))
                        == Some("Point")
            )
        })
        .expect("expected struct definition");

    let NodeKind::StructDefinition(path, fields) = &struct_node.kind else {
        panic!("expected struct definition node");
    };

    assert_eq!(
        path_fork
            .component(*path)
            .map(|id| string_table.resolve(id)),
        Some("Point")
    );
    assert_eq!(fields.len(), 2);
    assert!(matches!(fields[0].value, DeclarationValue::Absent));
    assert!(matches!(
        ast.const_values.payload(default_constant(&fields[1].value)),
        Some(ConstValuePayload::FixedScalar(value)) if value == &i32_value(2)
    ));
}

#[test]
fn optional_present_default_preserves_struct_field_type() {
    let (ast, path_fork, mut string_table) = parse_single_file_ast(
        "Label = (\n    text String? = \"fallback\",\n    required String?,\n)\n",
    );
    let struct_node = ast
        .nodes
        .iter()
        .find(|node| {
            matches!(
                &node.kind,
                NodeKind::StructDefinition(path, ..)
                    if path_fork
                        .component(*path)
                        .map(|id| string_table.resolve(id))
                        == Some("Label")
            )
        })
        .expect("expected Label struct definition");
    let NodeKind::StructDefinition(path, fields) = &struct_node.kind else {
        panic!("expected struct definition node");
    };
    let string = ast.type_environment.builtins().string;
    assert_eq!(
        ast.type_environment.option_inner_type(fields[0].type_id),
        Some(string),
        "a present default must keep the declared String? field identity"
    );
    assert_eq!(
        fields[0].type_id, fields[1].type_id,
        "the declared String? semantic type must survive a present default"
    );
    let text_inner =
        optional_payload_inner(&ast, default_constant(&fields[0].value), fields[0].type_id);
    assert_eq!(
        ast.const_values
            .metadata(text_inner)
            .expect("text default payload metadata")
            .type_id,
        string
    );
    assert!(matches!(
        ast.const_values.payload(text_inner),
        Some(ConstValuePayload::String(_))
    ));

    let label_type_id = ast
        .type_environment
        .nominal_id_for_path(path)
        .and_then(|nominal_id| ast.type_environment.type_id_for_nominal_id(nominal_id))
        .expect("Label should have a nominal TypeId");
    let published = ast
        .type_environment
        .field_for(label_type_id, string_table.intern("text"), &path_fork)
        .expect("Label.text should be a published field");
    assert_eq!(
        ast.type_environment.option_inner_type(published.type_id),
        Some(string),
        "published FieldDefinition must keep the declared optional type"
    );
}

#[test]
fn parses_struct_construction_and_field_access_in_declarations() {
    let (ast, _, _) = parse_single_file_ast(
        "Point = (\n    x I32,\n    y I32,\n)\n\npoint = Point(1, 2)\nvalue = point.x\n",
    );

    let body = start_function_body(&ast);

    let NodeKind::VariableDeclaration(point_decl) = &body[0].kind else {
        panic!("expected point declaration");
    };
    assert!(matches!(
        initializer_view(&ast, &point_decl.value).operation(),
        ExpressionOperationView::Struct { .. }
    ));

    let NodeKind::VariableDeclaration(value_decl) = &body[1].kind else {
        panic!("expected field-read declaration");
    };
    assert!(
        matches!(
            initializer_view(&ast, &value_decl.value).operation(),
            ExpressionOperationView::FieldAccess { .. }
        ),
        "field access should be stored as an expression-owned field-access payload"
    );
}

#[test]
fn parses_builtin_error_with_default_code_field() {
    let (ast, path_fork, string_table) = parse_single_file_ast("err = Error(\"bad\")\n");

    let body = start_function_body(&ast);
    let NodeKind::VariableDeclaration(error_decl) = &body[0].kind else {
        panic!("expected error declaration");
    };
    let ExpressionOperationView::Struct { fields } =
        initializer_view(&ast, &error_decl.value).operation()
    else {
        panic!("expected Error constructor to lower as a struct instance");
    };

    let field_views: Vec<_> = fields.iter().collect();
    assert_eq!(field_views.len(), 2);
    assert_eq!(
        path_fork
            .component(field_views[0].name())
            .map(|id| string_table.resolve(id)),
        Some("message")
    );
    assert!(matches!(
        constant_payload_of(&ast, field_views[0].value()),
        ConstValuePayload::String(..)
    ));
    assert_eq!(
        path_fork
            .component(field_views[1].name())
            .map(|id| string_table.resolve(id)),
        Some("code")
    );
    // Consumer-visible canonical contract: the omitted `code` materialises as a
    // genuine `U32` zero fixed-scalar value, never a removed identity fallback.
    assert_eq!(
        field_views[1]
            .value()
            .value_type_id()
            .expect("Error.code default type"),
        builtin_type_ids::fixed_scalar(FixedScalar::U32)
    );
    let ConstValuePayload::FixedScalar(default_code) =
        constant_payload_of(&ast, field_views[1].value())
    else {
        panic!("expected Error.code default to lower as a fixed-scalar literal");
    };
    assert_eq!(default_code.scalar(), FixedScalar::U32);
    assert_eq!(default_code.as_u64(), Some(0));
}

#[test]
fn choice_payload_and_unknown_member_diagnostics_follow_declared_fields() {
    let declaration = "Response = (code I32 : Failed = (message I32), Ready)\n";
    let cases = [
        (
            "failure = Response::Failed(1, 2)\nvalue = failure.message\n",
            "invalid_field_access.choice_payload_projection",
        ),
        (
            "failure #= Response::Failed(1, 2)\nvalue = failure.message\n",
            "invalid_field_access.choice_payload_projection",
        ),
        (
            "failure ~= Response::Failed(1, 2)\n~failure.message = 3\n",
            "invalid_field_access.choice_payload_mutation",
        ),
        (
            "failure = Response::Failed(1, 2)\nvalue = failure.cod\n",
            "invalid_field_access.unknown_member",
        ),
        (
            "failure = Response::Failed(1, 2)\nvalue = failure.missing\n",
            "invalid_field_access.unknown_member",
        ),
        (
            "make {value U64 -> Response: return Response::Failed(1, 2) }\n\
             count = 7\nvalue = make(count).message\n",
            "invalid_field_access.choice_payload_projection",
        ),
        (
            "make {value U64 -> Response: return Response::Failed(1, 2) }\n\
             count = 7\nvalue = make(count).cod\n",
            "invalid_field_access.unknown_member",
        ),
    ];
    for (source, reason) in cases {
        let failure = parse_single_file_ast_diagnostic(&format!("{declaration}{source}"));
        assert_ast_diagnostic(&failure, "MOTH-RULE-0048", Some(reason));
        let message = ast_first_error_rendered_message(&failure);
        if reason == "invalid_field_access.choice_payload_mutation" {
            assert!(message.contains("mutable capture"), "{message}");
        } else if reason == "invalid_field_access.choice_payload_projection" {
            assert!(message.contains("Match the variant"), "{message}");
        } else {
            assert!(message.contains("not found"), "{message}");
        }
    }

    let generic_declaration = "T = {}\nResponse of T = (code T : Failed = (message T), Ready)\n";
    for (source, reason) in [
        (
            "failure Response of I32 = Response::Failed(1, 2)\nvalue = failure.message\n",
            "invalid_field_access.choice_payload_projection",
        ),
        (
            "origin Response of I32 = Response::Failed(code = 1, message = 2)\nvalue = origin.message\n",
            "invalid_field_access.choice_payload_projection",
        ),
        (
            "origin Response of I32 = Response::Failed(code = 1, message = 2)\nvalue = origin.cod\n",
            "invalid_field_access.unknown_member",
        ),
        (
            "origin Response of I32 = Response::Failed(code = 1, message = 2)\nvalue = origin.message()\n",
            "invalid_field_access.unknown_member",
        ),
        (
            "make {value U64 -> Response of I32: return Response::Failed(1, 2) }\n\
             count = 7\nvalue = make(count).message\n",
            "invalid_field_access.choice_payload_projection",
        ),
        (
            "make {value U64 -> Response of I32: return Response::Failed(1, 2) }\n\
             count = 7\nvalue = make(count).cod\n",
            "invalid_field_access.unknown_member",
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(&format!("{generic_declaration}{source}"));
        assert_ast_diagnostic(&failure, "MOTH-RULE-0048", Some(reason));
    }

    let typo = format!("{declaration}failure = Response::Failed(1, 2)\nvalue = failure.ready\n");
    let failure = parse_single_file_ast_diagnostic(&typo);
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0048",
        Some("invalid_field_access.unknown_member"),
    );
    let message = ast_first_error_rendered_message(&failure);
    assert!(message.contains("Available: [code]"), "{message}");
}

#[test]
fn rejects_removed_builtin_error_fields() {
    let failure = parse_single_file_ast_diagnostic("err = Error(\"bad\")\nvalue = err.kind\n");
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0048",
        Some("invalid_field_access.unknown_member"),
    );
}

#[test]
fn generic_struct_conflict_keeps_argument_and_expected_type_evidence_labels() {
    let source = "T = {}\n\
        Pair of T = (\n\
            left T,\n\
            right T,\n\
        )\n\
        bad Pair of I32 = Pair(\"two\", 1)\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    let facts = diagnostic
        .family_view::<TypeMismatchView>()
        .expect("the mismatch must retain the constructor argument contract");
    assert_eq!(facts.context, TypeMismatchContext::ConstructorArgument);
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(LayoutSite::first("\"two\"").span_in(source)),
    );
    assert_eq!(
        ast_error_label_spans(diagnostic),
        vec![Some(LayoutSite::first("left").span_in(source))],
    );
}

#[test]
fn generic_constructor_needs_receiver_with_raw_or_typed_arguments() {
    let declarations =
        "First = {}\nSecond = {}\nPair of First, Second = (left First, right Second)\n";
    for statement in [
        "pair = Pair(7, \"seven\")\n",
        "count I32 = 7\ntext String = \"seven\"\npair = Pair(count, text)\n",
    ] {
        let source = format!("{declarations}{statement}");
        assert_missing_nominal_receiver(&source, LayoutSite::nth("Pair", 1));
    }
}

#[test]
fn generic_hidden_payload_needs_receiver_rejected() {
    let source = "T = {}\nEnvelope of T = (payload = (value T))\n\
        envelope = Envelope(payload = (value = \"inferred\"))\n";
    assert_missing_nominal_receiver(source, LayoutSite::nth("Envelope", 1));
}

fn assert_missing_nominal_receiver(source: &str, site: LayoutSite<'_>) {
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0057",
        Some("invalid_generic_instantiation.cannot_infer_arguments"),
    );
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(site.span_in(source))
    );
}

#[test]
fn pending_omissions_share_one_declaration_evaluation() {
    let (ast, _, _) = parse_single_file_ast(concat!(
        "first #= Box()\nsecond #= Box()\n",
        "Box = (n I32 = make())\n",
        "make #{ -> I32: return 3}\n",
        "assert(first.n is 3)\nassert(second.n is 3)\n",
    ));
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 1);
}

#[test]
fn unused_forward_default_checks_the_published_constant_type() {
    for declaration in [
        "Box = (n I32 = width)",
        "State = (: Ready = (n I32 = width), Empty)",
    ] {
        let failure = parse_single_file_ast_diagnostic(&format!("{declaration}\nwidth #= true\n"));
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
        assert_eq!(
            diagnostic
                .family_view::<TypeMismatchView>()
                .unwrap()
                .context,
            TypeMismatchContext::StructFieldDefault
        );
    }

    // A published I32 operand makes `or` itself invalid, even when it short-circuits.
    let failure =
        parse_single_file_ast_diagnostic("Box = (enabled Bool = true or width)\nwidth #= 3\n");
    assert_ast_diagnostic(&failure, "MOTH-TYPE-0003", None);
}

#[test]
fn optional_present_default_preserves_constant_struct_field_type() {
    let source = "Label = (text String? = fallback_text, required String?)\nfallback_text #= \"fallback\"\nlate #= Label(required = none)\n";
    let (ast, path_fork, mut string_table) = parse_single_file_ast(source);
    let struct_node = ast
        .nodes
        .iter()
        .find(|node| {
            matches!(
                &node.kind,
                NodeKind::StructDefinition(path, ..)
                    if path_fork
                        .component(*path)
                        .map(|id| string_table.resolve(id))
                        == Some("Label")
            )
        })
        .expect("expected Label struct definition");
    let NodeKind::StructDefinition(path, fields) = &struct_node.kind else {
        panic!("expected struct definition node");
    };
    let defaulted = &fields[0];
    let required = &fields[1];
    assert!(matches!(required.value, DeclarationValue::Absent));
    let string = ast.type_environment.builtins().string;

    assert_eq!(
        ast.type_environment.option_inner_type(defaulted.type_id),
        Some(string),
        "a constant-backed present default must keep the declared String? field identity"
    );
    assert_eq!(
        defaulted.type_id, required.type_id,
        "the declared String? semantic type must survive a constant-backed field default"
    );
    let default_inner =
        optional_payload_inner(&ast, default_constant(&defaulted.value), defaulted.type_id);
    assert_eq!(
        ast.const_values
            .metadata(default_inner)
            .expect("default payload metadata")
            .type_id,
        string
    );
    assert!(
        matches!(
            ast.const_values.payload(default_inner),
            Some(ConstValuePayload::String(_))
        ),
        "the constant should inline as a String payload"
    );

    let label_type_id = ast
        .type_environment
        .nominal_id_for_path(path)
        .and_then(|nominal_id| ast.type_environment.type_id_for_nominal_id(nominal_id))
        .expect("Label should have a nominal TypeId");
    let published = ast
        .type_environment
        .field_for(label_type_id, string_table.intern("text"), &path_fork)
        .expect("Label.text should be a published field");
    assert_eq!(
        ast.type_environment.option_inner_type(published.type_id),
        Some(string),
        "published FieldDefinition must keep the declared optional type"
    );
}

#[test]
fn optional_present_default_survives_nested_nominal_field_publication() {
    let source = "inner_label #= \"nested\"\n\
Inner = (\n\
    label String? = inner_label,\n\
)\n\
Outer = (\n\
    child Inner = Inner(),\n\
)\n\
outer = Outer()\n";
    let (ast, path_fork, mut string_table) = parse_single_file_ast(source);
    let inner_node = ast
        .nodes
        .iter()
        .find(|node| {
            matches!(
                &node.kind,
                NodeKind::StructDefinition(path, ..)
                    if path_fork
                        .component(*path)
                        .map(|id| string_table.resolve(id))
                        == Some("Inner")
            )
        })
        .expect("expected Inner struct definition");
    let NodeKind::StructDefinition(inner_path, inner_fields) = &inner_node.kind else {
        panic!("expected Inner struct definition node");
    };
    let outer_node = ast
        .nodes
        .iter()
        .find(|node| {
            matches!(
                &node.kind,
                NodeKind::StructDefinition(path, ..)
                    if path_fork
                        .component(*path)
                        .map(|id| string_table.resolve(id))
                        == Some("Outer")
            )
        })
        .expect("expected Outer struct definition");
    let NodeKind::StructDefinition(outer_path, outer_fields) = &outer_node.kind else {
        panic!("expected Outer struct definition node");
    };
    let string = ast.type_environment.builtins().string;
    let inner_type_id = ast
        .type_environment
        .nominal_id_for_path(inner_path)
        .and_then(|nominal_id| ast.type_environment.type_id_for_nominal_id(nominal_id))
        .expect("Inner should have a nominal TypeId");
    let outer_type_id = ast
        .type_environment
        .nominal_id_for_path(outer_path)
        .and_then(|nominal_id| ast.type_environment.type_id_for_nominal_id(nominal_id))
        .expect("Outer should have a nominal TypeId");
    assert_eq!(
        outer_fields[0].type_id, inner_type_id,
        "Outer.child's constructor default should resolve to the nested Inner nominal"
    );
    let outer_child = default_constant(&outer_fields[0].value);
    assert_eq!(
        ast.const_values
            .metadata(outer_child)
            .expect("Outer.child default metadata")
            .type_id,
        inner_type_id,
        "Outer.child's constructor default should fold to an Inner record"
    );
    let Some(ConstValuePayload::Record(nested_fields)) = ast.const_values.payload(outer_child)
    else {
        panic!("Outer.child should retain its explicit nested nominal default");
    };
    let nested_label = nested_fields
        .iter()
        .find(|field| {
            path_fork
                .component(field.name)
                .map(|id| string_table.resolve(id))
                == Some("label")
        })
        .expect("the inlined Inner default should retain its label field");
    let nested_label_inner =
        optional_payload_inner(&ast, nested_label.value, inner_fields[0].type_id);
    assert_eq!(
        ast.const_values
            .metadata(nested_label_inner)
            .expect("nested label payload metadata")
            .type_id,
        string,
        "inlining the nested constructor default must keep Inner.label as String?"
    );
    assert!(
        matches!(
            ast.const_values.payload(nested_label_inner),
            Some(ConstValuePayload::String(_))
        ),
        "the inlined nested label should keep its String payload"
    );
    let inner_label = optional_payload_inner(
        &ast,
        default_constant(&inner_fields[0].value),
        inner_fields[0].type_id,
    );
    assert_eq!(
        ast.const_values
            .metadata(inner_label)
            .expect("Inner.label payload metadata")
            .type_id,
        string,
        "Inner.label default payload should be String"
    );
    assert!(
        matches!(
            ast.const_values.payload(inner_label),
            Some(ConstValuePayload::String(_))
        ),
        "Inner.label default should retain a String payload"
    );
    assert_eq!(
        ast.type_environment
            .option_inner_type(inner_fields[0].type_id),
        Some(string)
    );

    let published_inner_label = ast
        .type_environment
        .field_for(inner_type_id, string_table.intern("label"), &path_fork)
        .expect("Inner.label should be published");
    assert_eq!(
        ast.type_environment
            .option_inner_type(published_inner_label.type_id),
        Some(string),
        "the inner nominal's published FieldDefinition must remain String?"
    );
    let published_outer_child = ast
        .type_environment
        .field_for(outer_type_id, string_table.intern("child"), &path_fork)
        .expect("Outer.child should be published");
    assert_eq!(
        published_outer_child.type_id, inner_type_id,
        "the nested nominal field should retain the Inner identity"
    );
}

#[test]
fn optional_present_default_does_not_supply_generic_nominal_type_argument() {
    let declarations = "fallback_text #= \"generic\"\n\
T = {}\n\
Box of T = (\n\
    value T,\n\
    label String? = fallback_text,\n\
)\n";
    let source = format!("{declarations}boxed Box of I32 = Box(value = 7)\n");
    let (build_result, path_fork, mut string_table) = parse_single_file_ast_build_result(&source)
        .expect("generic nominal default should resolve");
    let ast = &build_result.ast;
    let boxed = start_function_body(ast)
        .iter()
        .find_map(|node| match &node.kind {
            NodeKind::VariableDeclaration(declaration)
                if path_fork
                    .component(declaration.id)
                    .map(|id| string_table.resolve(id))
                    == Some("boxed") =>
            {
                Some(declaration)
            }
            _ => None,
        })
        .expect("boxed declaration should be present");
    let int = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let string = ast.type_environment.builtins().string;

    let TypeDefinition::GenericInstance(instance) = ast
        .type_environment
        .get(boxed.type_id)
        .expect("boxed value should have a resolved type")
    else {
        panic!("Box(value = 7) should resolve to a concrete generic instance");
    };
    assert_eq!(
        instance.arguments.as_ref(),
        &[int],
        "the receiving Box fixes T independently of the optional default"
    );
    let published_label = ast
        .type_environment
        .field_for(boxed.type_id, string_table.intern("label"), &path_fork)
        .expect("the concrete Box should publish its label field");
    assert_eq!(
        ast.type_environment
            .option_inner_type(published_label.type_id),
        Some(string),
        "the independent String? default must not be substituted as T"
    );

    let untyped = format!("{declarations}boxed = Box(value = 7)\n");
    assert_missing_nominal_receiver(&untyped, LayoutSite::nth("Box", 1));
}

#[test]
fn generic_default_only_inference_rejected() {
    let declarations = "T = {}\n\
        Reading of T = (:Defaulted = (count I32 = 41), Measured = (value T), Empty)\n";
    let source = format!(
        "{declarations}Observations = (\n\
         seed Reading of String = Reading::Defaulted(),\n\
         empty Reading of String = Reading::Empty,\n)\n"
    );
    let (ast, _, _) = parse_single_file_ast(&source);
    let fields = ast
        .nodes
        .iter()
        .find_map(|node| match &node.kind {
            NodeKind::StructDefinition(_, fields) if fields.len() == 2 => Some(fields),
            _ => None,
        })
        .expect("the pair of applied choice defaults");
    let defaulted_type = fields[0].type_id;
    assert_eq!(defaulted_type, fields[1].type_id);
    let defaulted = default_constant(&fields[0].value);
    let empty = default_constant(&fields[1].value);
    for value in [defaulted, empty] {
        assert_eq!(
            ast.const_values
                .metadata(value)
                .expect("folded choice")
                .type_id,
            defaulted_type,
        );
    }
    let Some(TypeDefinition::GenericInstance(instance)) = ast.type_environment.get(defaulted_type)
    else {
        panic!("the applied receiver must construct a concrete Reading");
    };
    assert_eq!(instance.arguments.as_ref(), &[builtin_type_ids::STRING]);

    let ConstValuePayload::Choice {
        tag: defaulted_tag,
        fields,
        ..
    } = ast
        .const_values
        .payload(defaulted)
        .expect("folded choice default")
    else {
        panic!("expected a folded choice with its evaluated payload default");
    };
    let [field] = fields.as_slice() else {
        panic!("defaulted variant contains one field");
    };
    assert!(matches!(
        ast.const_values.payload(field.value),
        Some(ConstValuePayload::FixedScalar(value)) if *value == i32_value(41)
    ));
    let ConstValuePayload::Choice {
        tag: empty_tag,
        fields,
        ..
    } = ast
        .const_values
        .payload(empty)
        .expect("folded choice default")
    else {
        panic!("expected a folded payload-free choice");
    };
    assert_ne!(defaulted_tag, empty_tag);
    assert!(fields.is_empty());

    for variant in ["Defaulted()", "Empty"] {
        let source = format!("{declarations}untyped #= Reading::{variant}\n");
        assert_missing_nominal_receiver(&source, LayoutSite::nth("Reading", 1));
    }
}

#[test]
fn optional_present_default_numeric_payloads_keep_declared_types() {
    let source = "NumericDefaults = (\n\
    octet U8? = 255,\n\
    amount Dec2? = 1.20,\n\
)\n";
    let (ast, path_fork, mut string_table) = parse_single_file_ast(source);
    let struct_node = ast
        .nodes
        .iter()
        .find(|node| {
            matches!(
                &node.kind,
                NodeKind::StructDefinition(path, ..)
                    if path_fork
                        .component(*path)
                        .map(|id| string_table.resolve(id))
                        == Some("NumericDefaults")
            )
        })
        .expect("expected NumericDefaults struct definition");
    let NodeKind::StructDefinition(path, fields) = &struct_node.kind else {
        panic!("expected NumericDefaults struct definition node");
    };
    let u8_type = builtin_type_ids::fixed_scalar(FixedScalar::U8);
    assert_eq!(
        ast.type_environment.option_inner_type(fields[0].type_id),
        Some(u8_type),
        "U8? default should keep its declared optional identity"
    );
    let u8_default =
        optional_payload_inner(&ast, default_constant(&fields[0].value), fields[0].type_id);
    assert_eq!(
        ast.const_values
            .metadata(u8_default)
            .expect("U8 payload metadata")
            .type_id,
        u8_type
    );
    let ConstValuePayload::FixedScalar(value) =
        ast.const_values.payload(u8_default).expect("U8 payload")
    else {
        panic!("U8? default should preserve its fixed-scalar payload");
    };
    assert_eq!(value.scalar(), FixedScalar::U8);
    assert_eq!(value.as_u64(), Some(255));

    let dec_type = ast
        .type_environment
        .option_inner_type(fields[1].type_id)
        .expect("Dec2? default should remain optional");
    assert_eq!(
        ast.type_environment
            .number_scale(dec_type)
            .map(|scale| scale.get()),
        Some(2),
        "Dec2? default should preserve its declared scale"
    );
    let dec_default =
        optional_payload_inner(&ast, default_constant(&fields[1].value), fields[1].type_id);
    assert_eq!(
        ast.const_values
            .metadata(dec_default)
            .expect("Dec2 payload metadata")
            .type_id,
        dec_type
    );
    let ConstValuePayload::Number(number) =
        ast.const_values.payload(dec_default).expect("Dec2 payload")
    else {
        panic!("Dec2? default should preserve its exact Number payload");
    };
    assert_eq!(number.coefficient().to_string(), "120");
    assert_eq!(number.scale().get(), 2);

    let nominal_type_id = ast
        .type_environment
        .nominal_id_for_path(path)
        .and_then(|nominal_id| ast.type_environment.type_id_for_nominal_id(nominal_id))
        .expect("NumericDefaults should have a nominal TypeId");
    let published_octet = ast
        .type_environment
        .field_for(nominal_type_id, string_table.intern("octet"), &path_fork)
        .expect("NumericDefaults.octet should be published");
    let published_amount = ast
        .type_environment
        .field_for(nominal_type_id, string_table.intern("amount"), &path_fork)
        .expect("NumericDefaults.amount should be published");
    assert_eq!(
        ast.type_environment
            .option_inner_type(published_octet.type_id),
        Some(u8_type)
    );
    assert_eq!(
        ast.type_environment
            .option_inner_type(published_amount.type_id),
        Some(dec_type)
    );
}
