//! Branching and match parsing regression tests.
//!
//! WHAT: validates `if`/`else` and `match`-style AST construction.
//! WHY: control-flow lowering relies on branch bodies and match arms staying structurally correct.

use super::*;
use crate::compiler_frontend::ast::Ast;
use crate::compiler_frontend::ast::ast_nodes::MatchExhaustiveness;
use crate::compiler_frontend::ast::const_values::store::{ConstValuePayload, ConstValueStore};
use crate::compiler_frontend::ast::expressions::expression_kind::Operator;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOperationView, ExpressionView, LogicalOperator,
};
use crate::compiler_frontend::ast::numeric_construction::PendingChoicePattern;
use crate::compiler_frontend::ast::statements::match_exhaustiveness::MatchArmCoverageTracker;
use crate::compiler_frontend::ast::statements::match_patterns::{
    MatchPattern, PatternValue, PatternValueKind, RelationalPatternOp,
};
use crate::compiler_frontend::compiler_errors::CompilationOutcome;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    calls_data::InvalidValueReceiverView,
    choices_control_flow::{InvalidChoiceVariantView, InvalidMatchPatternView},
    names_declarations::DuplicateDeclarationView,
    token_lexical::CommonSyntaxMistakeView,
    types_borrows_targets::TypeMismatchView,
};
use crate::compiler_frontend::compiler_messages::{
    ChoiceVariantSeparatorGap, DiagnosticSeverity, TypeMismatchContext, ValueReceiverContext,
};
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::source::{ExtendedSpanBuilder, LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::string_interning::StringId;
use crate::compiler_frontend::tests::ast_fixture_support::{
    function_body_by_name, start_function_body,
};
use crate::compiler_frontend::tests::parse_support::{
    LayoutSite, assert_ast_diagnostic, ast_error_count, ast_error_label_spans,
    ast_error_primary_span, ast_first_error_rendered_message, first_ast_error_view,
    parse_single_file_ast, parse_single_file_ast_diagnostic,
};
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

#[test]
fn rejects_non_single_conditions_scrutinees_and_assertion_arguments() {
    let producers = "pair {  -> Bool, Bool:\nreturn true, false\n}\nempty { :\nreturn\n}\n";
    for (statement, receiver, produced_count) in [
        ("if pair() {\n}\n", ValueReceiverContext::Condition, 2),
        ("if empty() {\n}\n", ValueReceiverContext::Condition, 0),
        (
            "if pair() {\n    case true: io.line(\"one\")\n    else:\n}\n",
            ValueReceiverContext::MatchScrutinee,
            2,
        ),
        (
            "if empty() {\n    case true: io.line(\"one\")\n    else:\n}\n",
            ValueReceiverContext::MatchScrutinee,
            0,
        ),
        (
            "assert(pair())\n",
            ValueReceiverContext::AssertionArgument,
            2,
        ),
        (
            "assert(empty())\n",
            ValueReceiverContext::AssertionArgument,
            0,
        ),
    ] {
        let source = format!("{producers}{statement}");
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_ast_diagnostic(&failure, "MOTH-RULE-0087", None);
        let diagnostic = first_ast_error_view(&failure);
        let receiver_facts = diagnostic
            .family_view::<InvalidValueReceiverView>()
            .expect("the first error is an invalid value receiver");
        assert_eq!(receiver_facts.receiver, receiver, "{source}");
        assert_eq!(receiver_facts.target_count, 1, "{source}");
        assert_eq!(receiver_facts.produced_count, produced_count, "{source}");
    }
}

/// One exact `I32` scalar value for match fixtures.
///
/// WHY: an unconstrained whole literal defaults to `I32`, so completed patterns and scrutinees
///      carry the exact `I32` identity.
fn i32_value(value: i64) -> FixedScalarValue {
    FixedScalarValue::signed(FixedScalar::I32, value).expect("test literal fits I32")
}

#[test]
fn parses_if_else_statements() {
    let (ast, _, _) = parse_single_file_ast(
        "flag ~= true\nif flag {\n    io.line([: [\"yes\"]])\nelse:\n    io.line([: [\"no\"]])\n}\n",
    );

    let body = start_function_body(&ast);

    let NodeKind::If(condition, then_block, else_block, metadata) = &body[1].kind else {
        panic!("expected if statement in entry body");
    };

    assert_eq!(
        ast.expressions
            .view(*condition)
            .expect("condition belongs to AST")
            .value_type_id()
            .expect("condition is single-valued"),
        builtin_type_ids::BOOL,
        "if condition should keep Bool type identity"
    );
    assert_eq!(then_block.len(), 1);
    assert_eq!(metadata.then_scope, then_block[0].scope);
    assert_eq!(
        else_block.as_ref().map(Vec::len),
        Some(1),
        "else block should contain one host call"
    );
    assert_eq!(
        metadata.else_scope.as_ref(),
        else_block.as_ref().map(|body| &body[0].scope)
    );
    assert_eq!(metadata.request_ranges.then_branch.start, 0);
    assert_eq!(metadata.request_ranges.then_branch.end, 0);
    assert_eq!(metadata.request_ranges.else_branch.start, 0);
    assert_eq!(metadata.request_ranges.else_branch.end, 0);
}

#[test]
fn retired_braced_control_and_outer_match_is_reject_at_the_authored_boundary() {
    let braced = "if {true: }\n";
    let failure = parse_single_file_ast_diagnostic(braced);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0042",
        Some("invalid_control_flow_statement.expected_case_or_when_after_if"),
    );
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(LayoutSite::first("true").span_in(braced))
    );

    let outer_is = "if true is { case true: }\n";
    let failure = parse_single_file_ast_diagnostic(outer_is);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0024", None);
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(LayoutSite::first("is").span_in(outer_is))
    );
    assert!(
        ast_first_error_rendered_message(&failure).contains("right-hand operand"),
        "outer `is` must fail as a missing operator operand"
    );
}

#[test]
fn rejects_same_line_else_if_statement() {
    let failure = parse_single_file_ast_diagnostic(
        "if true {\n    io.line([: [\"selected\"]])\nelse if false { io.line([: [\"unsupported\"]]) }\n}\n",
    );
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0042",
        Some("invalid_control_flow_statement.else_if_unsupported"),
    );
}

#[test]
fn rejects_missing_if_bodies_and_subjectless_arm_modes() {
    for (source, reason) in [
        (
            "if true\n{ io.line(\"ready\") }\n",
            "expected_opening_brace_after_condition",
        ),
        (
            "if\nio.line(\"ready\")\n",
            "expected_opening_brace_after_condition",
        ),
        ("if", "expected_opening_brace_after_condition"),
        ("if {}\n", "expected_case_or_when_after_if"),
        (
            "if {\n    io.line(\"ready\")\n}\n",
            "expected_case_or_when_after_if",
        ),
        (
            "value = if {\n    then 1\nelse: then 0\n}\n",
            "expected_case_or_when_after_if",
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0042",
            Some(&format!("invalid_control_flow_statement.{reason}")),
        );
    }
}

#[test]
fn a_late_case_in_a_binary_if_preserves_independent_body_errors() {
    let source = concat!(
        "f {:\n    if true {\n        {}\n        case false: {}\n    }\n}\n",
        "g {:\n    if 1 {\n        case 1\n        else:\n    }\n}\n",
    );
    let failure = parse_single_file_ast_diagnostic(source);
    let Ok(CompilationOutcome::Diagnosed(reports)) = &failure else {
        panic!("both malformed bodies must produce source diagnostics");
    };

    let mut errors = reports.iter_severity(DiagnosticSeverity::Error);
    for (case_index, reason) in [
        "invalid_match_arm.case_in_binary_if",
        "invalid_match_arm.expected_arm_colon",
    ]
    .into_iter()
    .enumerate()
    {
        let (_, diagnostic) = errors.next().expect("one primary per failed body");
        assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0028");
        assert_eq!(diagnostic.reason_key(), Some(reason));
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::nth("case", case_index).span_in(source))
        );
    }
    assert!(errors.next().is_none());

    let message = ast_first_error_rendered_message(&failure);
    assert!(message.contains("binary `if`"), "{message}");
    assert!(message.contains("begins its body with `case`"), "{message}");
}

#[test]
fn reports_missing_if_opener_at_the_header_boundary() {
    for (source, boundary) in [
        ("if true\n{ io.line(\"ready\") }\n", LayoutSite::first("\n")),
        ("if true: io.line(\"ready\")\n", LayoutSite::first(":")),
        ("if (true and\n    false)\n{ }\n", LayoutSite::nth("\n", 1)),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0042",
            Some("invalid_control_flow_statement.expected_opening_brace_after_condition"),
        );
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(boundary.span_in(source)),
            "{source}"
        );
    }
}

#[test]
fn ordered_decisions_accept_the_last_representable_arm_and_keep_its_fallback() {
    for nested in [false, true] {
        let cases = "case flag: return 1\n".repeat(32);
        let tail = if nested {
            format!("if {{\n{cases}else: return 0\n}}")
        } else {
            "return 0".to_owned()
        };
        let prefix = if nested { cases } else { cases.repeat(2) };
        let source = format!("run {{flag Bool -> I32:\nif {{\n{prefix}else: {tail}\n}}\n}}\n");
        let (ast, paths, strings) = parse_single_file_ast(&source);
        let mut edge = &function_body_by_name(&ast, &paths, &strings, "run")[0];
        for _ in 0..64 {
            let NodeKind::If(_, _, Some(fallback), _) = &edge.kind else {
                panic!("ordered case lost its false edge");
            };
            edge = &fallback[0];
        }
        assert!(matches!(edge.kind, NodeKind::Return(..)));
    }
}

#[test]
fn ordered_decisions_bound_generated_false_edges_across_nested_bodies() {
    use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::CompilerCapacityExceededView;
    use crate::compiler_frontend::compiler_messages::{AstCapacityResource, CapacityResource};

    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let case = "case flag: return 1\n";
            for (prefix, suffix) in [
                (case.repeat(4096), ""),
                (
                    format!("{}case flag: if {{\n{}", case.repeat(31), case.repeat(33)),
                    "else: return 0\n}\n",
                ),
            ] {
                let source = format!(
                    "run {{flag Bool -> I32:\nif {{\n{prefix}else: return 0\n}}\n{suffix}}}\n"
                );
                let failure = parse_single_file_ast_diagnostic(&source);
                let diagnostic = assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0037", None);
                let facts = diagnostic
                    .family_view::<CompilerCapacityExceededView>()
                    .unwrap();
                assert_eq!(
                    facts.resource,
                    CapacityResource::Ast(AstCapacityResource::OrderedDecisionDepth)
                );
                assert_eq!(
                    ast_error_primary_span(diagnostic),
                    Some(LayoutSite::nth("case", 64).span_in(&source))
                );
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn ordered_decisions_require_a_fallback_even_for_true_predicates() {
    for source in [
        "if {\n    case true: io.line(\"yes\")\n}\n",
        "value = if {\n    case true: then 1\n}\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0042",
            Some("invalid_control_flow_statement.ordered_decision_missing_else"),
        );
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::first("}").span_in(source)),
            "{source}"
        );
    }
}

#[test]
fn rejects_inline_value_if_without_a_condition() {
    for source in [
        "value = if then 1 else 0\n",
        "a, b = if then 1, 2 else 3, 4\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0042",
            Some("invalid_control_flow_statement.expected_condition_after_if"),
        );
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::first("then").span_in(source)),
            "{source}"
        );
    }
}

fn literal_scalar_of(pattern: &MatchPattern, ast: &Ast) -> FixedScalarValue {
    let MatchPattern::Literal(value) = pattern else {
        panic!("expected literal pattern, got {pattern:?}");
    };
    let PatternValueKind::Constant(id) = value.kind else {
        panic!("expected folded literal pattern");
    };
    let ConstValuePayload::FixedScalar(scalar) = ast
        .const_values
        .payload(id)
        .expect("pattern constant belongs to AST")
    else {
        panic!("expected fixed-scalar literal pattern");
    };
    *scalar
}

fn guard_is_bool_true(guard: Option<ExprId>, ast: &Ast) -> bool {
    let Some(guard) = guard else {
        return false;
    };
    let view = ast.expressions.view(guard).expect("guard belongs to AST");
    matches!(
        view.operation(),
        ExpressionOperationView::Constant(id)
            if matches!(ast.const_values.payload(id), Some(ConstValuePayload::Bool(true)))
    )
}

fn runtime_operator_sequence(condition: ExprId, ast: &Ast) -> Vec<Operator> {
    // Post-order records operands before the operator that consumes them.
    fn collect_operators(view: ExpressionView<'_>, operators: &mut Vec<Operator>) {
        view.visit_children(|child| collect_operators(child, operators));
        match view.operation() {
            ExpressionOperationView::NumericBinary { facts, .. }
            | ExpressionOperationView::Compare { facts, .. } => operators.push(facts.operator),
            ExpressionOperationView::NumericUnary { facts, .. } => operators.push(facts.operator),
            ExpressionOperationView::LogicalNot { .. } => operators.push(Operator::Not),
            ExpressionOperationView::LogicalBinary { operation, .. } => {
                operators.push(match operation {
                    LogicalOperator::And => Operator::And,
                    LogicalOperator::Or => Operator::Or,
                });
            }
            _ => {}
        }
    }

    let view = ast
        .expressions
        .view(condition)
        .expect("condition belongs to AST");
    let mut operators = Vec::new();
    collect_operators(view, &mut operators);
    operators
}

#[test]
fn parses_nested_if_else_statements() {
    let (ast, _, _) = parse_single_file_ast(
        "outer ~= true\ninner ~= false\nif outer {\n    if inner {\n        io.line([: [\"inner\"]])\n    else:\n        io.line([: [\"not inner\"]])\n    }\nelse:\n    io.line([: [\"outer false\"]])\n}\n",
    );

    let body = start_function_body(&ast);
    let NodeKind::If(_, then_block, else_block, _) = &body[2].kind else {
        panic!("expected top-level if statement in entry body");
    };
    let NodeKind::If(_, nested_then, nested_else, _) = &then_block[0].kind else {
        panic!("expected nested if statement in top-level then block");
    };

    assert_eq!(nested_then.len(), 1);
    assert_eq!(nested_else.as_ref().map(Vec::len), Some(1));
    assert_eq!(else_block.as_ref().map(Vec::len), Some(1));
}

// --------------------------
//  If-condition type checks
// --------------------------

#[test]
fn rejects_non_boolean_if_condition_with_type_error_metadata() {
    let failure = parse_single_file_ast_diagnostic("if 1 {\n    io.line([: [\"bad\"]])\n}\n");
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    let mismatch = diagnostic
        .family_view::<TypeMismatchView>()
        .expect("the first error is a type mismatch");
    assert_eq!(mismatch.context, TypeMismatchContext::Condition);
}

#[test]
fn rejects_string_if_condition_with_type_error_metadata() {
    let failure =
        parse_single_file_ast_diagnostic("if \"text\" {\n    io.line([: [\"bad\"]])\n}\n");
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    let mismatch = diagnostic
        .family_view::<TypeMismatchView>()
        .expect("the first error is a type mismatch");
    assert_eq!(mismatch.context, TypeMismatchContext::Condition);
}

// --------------------------
//  Operator precedence in conditions
// --------------------------

#[test]
fn precedence_not_binds_tighter_than_and_in_if_conditions() {
    let (ast, _, _) = parse_single_file_ast(
        "a ~= true\nb ~= false\nif not a and b {\n    io.line([: [\"x\"]])\n}\n",
    );
    let body = start_function_body(&ast);

    let NodeKind::If(condition, _, _, _) = &body[2].kind else {
        panic!("expected if statement in entry body");
    };

    assert_eq!(
        runtime_operator_sequence(*condition, &ast),
        vec![Operator::Not, Operator::And]
    );
}

#[test]
fn precedence_and_binds_tighter_than_or_in_if_conditions() {
    let (ast, _, _) = parse_single_file_ast(
        "a ~= true\nb ~= false\nc ~= false\nif a or b and c {\n    io.line([: [\"x\"]])\n}\n",
    );
    let body = start_function_body(&ast);

    let NodeKind::If(condition, _, _, _) = &body[3].kind else {
        panic!("expected if statement in entry body");
    };

    assert_eq!(
        runtime_operator_sequence(*condition, &ast),
        vec![Operator::And, Operator::Or]
    );
}

#[test]
fn parenthesized_grouping_overrides_default_logical_precedence() {
    let (ast, _, _) = parse_single_file_ast(
        "a ~= true\nb ~= false\nc ~= false\nif (a or b) and c {\n    io.line([: [\"x\"]])\n}\n",
    );
    let body = start_function_body(&ast);

    let NodeKind::If(condition, _, _, _) = &body[3].kind else {
        panic!("expected if statement in entry body");
    };

    assert_eq!(
        runtime_operator_sequence(*condition, &ast),
        vec![Operator::Or, Operator::And]
    );
}

#[test]
fn comparisons_bind_tighter_than_and_in_if_conditions() {
    let (ast, _, _) = parse_single_file_ast(
        "a ~= 1\nb ~= 2\nc ~= 3\nd ~= 4\nif a < b and c < d {\n    io.line([: [\"x\"]])\n}\n",
    );
    let body = start_function_body(&ast);

    let NodeKind::If(condition, _, _, _) = &body[4].kind else {
        panic!("expected if statement in entry body");
    };

    assert_eq!(
        runtime_operator_sequence(*condition, &ast),
        vec![Operator::LessThan, Operator::LessThan, Operator::And]
    );
}

#[test]
fn parenthesized_comparison_can_be_negated_in_if_conditions() {
    let (ast, _, _) =
        parse_single_file_ast("a ~= 1\nb ~= 2\nif not (a < b) {\n    io.line([: [\"x\"]])\n}\n");
    let body = start_function_body(&ast);

    let NodeKind::If(condition, _, _, _) = &body[2].kind else {
        panic!("expected if statement in entry body");
    };

    assert_eq!(
        runtime_operator_sequence(*condition, &ast),
        vec![Operator::LessThan, Operator::Not]
    );
}

#[test]
fn equality_and_or_precedence_stays_deterministic_in_if_conditions() {
    let (ast, _, _) = parse_single_file_ast(
        "a ~= 1\nb ~= 1\nc ~= 2\nd ~= 2\nif a is b or c is d {\n    io.line([: [\"x\"]])\n}\n",
    );
    let body = start_function_body(&ast);

    let NodeKind::If(condition, _, _, _) = &body[4].kind else {
        panic!("expected if statement in entry body");
    };

    assert_eq!(
        runtime_operator_sequence(*condition, &ast),
        vec![Operator::Equality, Operator::Equality, Operator::Or]
    );
}

// --------------------------
//  Match statements
// --------------------------

#[test]
fn parses_match_statements_with_else_arm() {
    let (ast, _, _) = parse_single_file_ast(
        "value = 42\nif value {\n    case 0: io.line([: [\"zero\"]])\n    case 42: io.line([: [\"forty-two\"]])\n    else: io.line([: [\"other\"]])\n}\n",
    );

    let body = start_function_body(&ast);

    let NodeKind::Match {
        scrutinee,
        arms,
        default: else_block,
        exhaustiveness,
    } = &body[1].kind
    else {
        panic!("expected match statement in entry body");
    };

    assert_eq!(
        ast.type_environment.fixed_scalar(
            ast.expressions
                .view(*scrutinee)
                .expect("scrutinee belongs to AST")
                .value_type_id()
                .expect("scrutinee is single-valued")
        ),
        Some(FixedScalar::I32)
    );
    assert_eq!(arms.len(), 2);
    assert_eq!(literal_scalar_of(&arms[0].pattern, &ast), i32_value(0));
    assert_eq!(literal_scalar_of(&arms[1].pattern, &ast), i32_value(42));
    assert_eq!(
        else_block.as_ref().map(Vec::len),
        Some(1),
        "match should keep the default arm body"
    );
    assert_eq!(*exhaustiveness, MatchExhaustiveness::HasDefault);
}

#[test]
fn parses_match_arm_with_boolean_guard() {
    let (ast, _, _) = parse_single_file_ast(
        "value = 42\nif value {\n    case 42 if true: io.line([: [\"forty-two\"]])\n    else: io.line([: [\"other\"]])\n}\n",
    );

    let body = start_function_body(&ast);

    let NodeKind::Match {
        arms,
        default: else_block,
        exhaustiveness,
        ..
    } = &body[1].kind
    else {
        panic!("expected match statement in entry body");
    };

    assert_eq!(arms.len(), 1);
    assert!(
        guard_is_bool_true(arms[0].guard, &ast),
        "guard should parse as a Bool expression attached to the arm"
    );
    assert!(
        else_block.is_some(),
        "guarded literal match should still preserve explicit else body"
    );
    assert_eq!(*exhaustiveness, MatchExhaustiveness::HasDefault);
}

#[test]
fn comparison_peers_type_the_literal_in_binary_and_ordered_predicates() {
    let (ast, paths, strings) = parse_single_file_ast(
        "check {peer U64:\n\
             if 4294967296 is peer { io.line(\"binary\") }\n\
             if {\n\
                 case (4294967295 + 1) is peer: io.line(\"ordered\")\n\
                 else:\n\
             }\n\
         }\n",
    );
    let [binary, ordered, ..] = function_body_by_name(&ast, &paths, &strings, "check") else {
        panic!("expected both decisions");
    };
    let u64_type = builtin_type_ids::fixed_scalar(FixedScalar::U64);
    for statement in [binary, ordered] {
        let NodeKind::If(condition, ..) = &statement.kind else {
            panic!("expected a Boolean decision");
        };
        let condition = ast.expressions.view(*condition).expect("condition exists");
        let ExpressionOperationView::Compare { facts, .. } = condition.operation() else {
            panic!("expected ordinary equality against the supplied peer");
        };
        assert_eq!(facts.operator, Operator::Equality);
        assert_eq!(facts.left_type, u64_type);
        assert_eq!(facts.right_type, Some(u64_type));
    }
}

#[test]
fn choice_predicate_distinguishes_value_operands_from_contextual_variants() {
    let (ast, paths, strings) = parse_single_file_ast(
        "Response = (:Ready, Failed = (message String))\n\
         make_response {text String -> Response: return Response::Failed(text) }\n\
         check {left Response, right Response, message String -> I32:\n\
             if left is right { return 1 }\n\
             if left is make_response(message) { return 2 }\n\
             if left is Response::Failed(message) { return 3 }\n\
             if left is Response::Ready { return 4 }\n\
             return 0\n\
         }\n\
         capture {value Response -> String:\n\
             return if value is Response::Failed |message| then message else \"\"\n\
         }\n",
    );
    let [binding, call, constructor, variant, ..] =
        function_body_by_name(&ast, &paths, &strings, "check")
    else {
        panic!("expected decisions for all four RHS forms");
    };
    for statement in [binding, call, constructor] {
        let NodeKind::If(condition, ..) = &statement.kind else {
            panic!("a value operand should produce ordinary equality");
        };
        assert_eq!(
            runtime_operator_sequence(*condition, &ast),
            vec![Operator::Equality]
        );
    }
    let NodeKind::Match { arms, .. } = &variant.kind else {
        panic!("a qualified bare variant should test its tag");
    };
    assert!(matches!(
        arms[0].pattern,
        MatchPattern::Custom { tag: Some(0), .. }
    ));
}

#[test]
fn rejects_extra_tokens_inside_predicate_prefix_suffix_and_guards() {
    for (source, comma) in [
        (
            "check {left Bool, right Bool:\n\
                 if {\n\
                     case left, false is right: io.line(\"unexpected\")\n\
                     else:\n\
                 }\n\
             }\n",
            1,
        ),
        (
            "check {left Bool, right Bool:\n\
                 if {\n\
                     case left is right, false: io.line(\"unexpected\")\n\
                     else:\n\
                 }\n\
             }\n",
            1,
        ),
        (
            "check {score I32, allowed Bool:\n\
                 if score {\n\
                     case 1 if allowed, false: io.line(\"unexpected\")\n\
                     else:\n\
                 }\n\
             }\n",
            1,
        ),
        (
            "check {maybe I32? -> I32:\n\
                 return if maybe is |n| if n > 0, false then n else 0\n\
             }\n",
            0,
        ),
        (
            "T = {}\nidentity {value T -> T: return value }\n\
             inferred = identity(1)\n\
             peer I32 = 1\n\
             if {\n\
                 case inferred is peer, false: io.line(\"unexpected\")\n\
                 else:\n\
             }\n",
            0,
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0002", None);
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::nth(",", comma).span_in(source)),
            "{source}"
        );
    }
}

#[test]
fn parses_negative_match_arm_with_multiline_boolean_guard() {
    let (ast, _, _) = parse_single_file_ast(
        "value = 42\nif value {\n    case 42: io.line([: [\"forty-two\"]])\n    case -42 if\n        true: io.line([: [\"negative\"]])\n    else: io.line([: [\"other\"]])\n}\n",
    );

    let body = start_function_body(&ast);

    let NodeKind::Match { arms, .. } = &body[1].kind else {
        panic!("expected match statement in entry body");
    };

    assert_eq!(arms.len(), 2);
    assert_eq!(literal_scalar_of(&arms[1].pattern, &ast), i32_value(-42));
    assert!(
        guard_is_bool_true(arms[1].guard, &ast),
        "negative arm guard should parse as a Bool expression"
    );
}

#[test]
fn guarded_literal_coverage_only_tracks_unguarded_duplicates() {
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut constants = ConstValueStore::default();
    let literal_id = expressions
        .fixed_scalar(
            &mut constants,
            i32_value(2),
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("fixture literal fits store");
    let literal = MatchPattern::Literal(
        PatternValue::from_expression(expressions.view_owned(literal_id).expect("fixture literal"))
            .expect("literal pattern value"),
    );

    let mut guarded_then_unguarded = MatchArmCoverageTracker::default();
    assert!(
        !guarded_then_unguarded
            .record_arm(&literal, true, None, &expressions, &constants)
            .unreachable
    );
    assert!(
        !guarded_then_unguarded
            .record_arm(&literal, false, None, &expressions, &constants)
            .unreachable
    );

    let mut unguarded_then_duplicate = MatchArmCoverageTracker::default();
    assert!(
        !unguarded_then_duplicate
            .record_arm(&literal, false, None, &expressions, &constants)
            .unreachable
    );
    assert!(
        unguarded_then_duplicate
            .record_arm(&literal, true, None, &expressions, &constants)
            .unreachable
    );
}

#[test]
fn rejects_non_boolean_match_guard_with_type_error_metadata() {
    let failure = parse_single_file_ast_diagnostic(
        "value = 1\nif value {\n    case 1 if 7: io.line([: [\"one\"]])\n    else: io.line([: [\"other\"]])\n}\n",
    );
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    let mismatch = diagnostic
        .family_view::<TypeMismatchView>()
        .expect("the first error is a type mismatch");
    assert_eq!(mismatch.context, TypeMismatchContext::Condition);
}

#[test]
fn parses_choice_match_arms_with_bare_and_qualified_variants() {
    let (ast, _, _) = parse_single_file_ast(
        "Status = (:Ready, Busy)\n\
     current Status = Status::Ready\n\
     if current {\n\
         case Ready: io.line([: [\"ready\"]])\n\
         case Status::Busy: io.line([: [\"busy\"]])\n\
         else: io.line([: [\"other\"]])\n\
     }\n",
    );

    let body = start_function_body(&ast);
    let NodeKind::Match {
        scrutinee,
        arms,
        default: else_block,
        exhaustiveness,
    } = &body[1].kind
    else {
        panic!("expected match statement in entry body");
    };

    let scrutinee_type = ast
        .expressions
        .view(*scrutinee)
        .expect("scrutinee belongs to AST")
        .value_type_id()
        .expect("scrutinee is single-valued");
    assert!(
        ast.type_environment
            .custom_type_for(scrutinee_type)
            .is_some(),
        "choice match scrutinee should preserve choice type identity"
    );
    assert_eq!(arms.len(), 2);
    assert!(
        matches!(arms[0].pattern, MatchPattern::Custom { tag: Some(0), .. }),
        "expected first arm to match Ready (tag 0)"
    );
    assert!(
        matches!(arms[1].pattern, MatchPattern::Custom { tag: Some(1), .. }),
        "expected second arm to match Busy (tag 1)"
    );
    assert!(
        else_block.is_some(),
        "choice match should keep explicit else default"
    );
    assert_eq!(*exhaustiveness, MatchExhaustiveness::HasDefault);
}

#[test]
fn guarded_choice_arms_warn_only_after_unguarded_coverage() {
    for (headers, expected_warnings) in [
        (
            "case Ready if true: io.line(\"a\")\n    case Ready: io.line(\"b\")",
            0,
        ),
        (
            "case Ready if true: io.line(\"a\")\n    case Ready if true: io.line(\"b\")",
            0,
        ),
        (
            "case Ready: io.line(\"a\")\n    case Ready if true: io.line(\"b\")",
            1,
        ),
        (
            "case Ready: io.line(\"a\")\n    case Ready: io.line(\"b\")",
            1,
        ),
    ] {
        let source = format!(
            "Status = (:Ready, Busy)\ncurrent Status = Status::Ready\nif current {{\n    {headers}\n    else: io.line(\"other\")\n}}\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        let NodeKind::Match { arms, default, .. } = &start_function_body(&ast)[1].kind else {
            panic!("expected choice match");
        };
        assert_eq!(arms.len(), 2);
        assert!(default.is_some());
        assert_eq!(
            ast.warnings
                .iter()
                .filter(|warning| warning.code() == "MOTH-RULE-0022")
                .count(),
            expected_warnings,
            "{headers}"
        );
    }
}

#[test]
fn pending_choice_coverage_only_tracks_unguarded_variants() {
    let pattern = DeferredArmPattern::PendingChoice(PendingChoicePattern {
        tag: Some(0),
        captures: vec![],
        span: None,
    });
    let variant = Some(StringId::from_index(0));
    let expressions = AstExpressionBuilder::new().unwrap();
    let constants = ConstValueStore::default();
    for (guards, expected) in [
        ([true, false], [false, false]),
        ([true, true], [false, false]),
        ([false, true], [false, true]),
        ([false, false], [false, true]),
    ] {
        let mut tracker = MatchArmCoverageTracker::default();
        let actual = guards.map(|guard| {
            tracker
                .record_deferred_arm(&pattern, guard, variant, &expressions, &constants)
                .unreachable
        });
        assert_eq!(actual, expected);
    }
}

#[test]
fn parses_exhaustive_choice_match_without_else_marks_exhaustive_choice() {
    let (ast, _, _) = parse_single_file_ast(
        "Status = (:Ready, Busy)\n\
     current Status = Status::Ready\n\
     if current {\n\
         case Ready: io.line([: [\"ready\"]])\n\
         case Busy: io.line([: [\"busy\"]])\n\
     }\n",
    );

    let body = start_function_body(&ast);
    let NodeKind::Match {
        scrutinee: _,
        arms,
        default,
        exhaustiveness,
    } = &body[1].kind
    else {
        panic!("expected match statement in entry body");
    };

    assert_eq!(arms.len(), 2);
    assert!(default.is_none());
    assert_eq!(*exhaustiveness, MatchExhaustiveness::ExhaustiveChoice);
}

#[test]
fn rejects_bodyless_statement_match_arm_nested_in_catch() {
    let failure = parse_single_file_ast_diagnostic(
        "can_error {  -> I32, Error!:\n\
         return 1\n\
         }\n\
         recover {  -> I32:\n\
             return can_error() catch {\n\
                 if 1 {\n\
                     case 1:\n\
                     else: io.line([: [\"e\"]])\n\
                 }\n\
                 then 2\n\
             }\n\
         }\n",
    );
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0028",
        Some("invalid_match_arm.missing_body"),
    );
}

#[test]
fn rejects_statement_match_expression_body_nested_in_catch() {
    let failure = parse_single_file_ast_diagnostic(
        "can_error {  -> I32, Error!:\n\
         return 1\n\
         }\n\
         recover {  -> I32:\n\
             return can_error() catch {\n\
                 if 1 {\n\
                     case 1: \"text\"\n\
                     else: io.line([: [\"e\"]])\n\
                 }\n\
                 then 2\n\
             }\n\
         }\n",
    );
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0028",
        Some("invalid_match_arm.expression_body_in_statement_match"),
    );
}

#[test]
fn rejects_typed_operand_expression_body_in_statement_match() {
    // A literal skips its trailing newline, so the mid-body case ends at a line-initial call.
    let sources = [
        "value = 1\n\
         if value {\n\
             case 1: \"text\"\n\
             else: io.line([: [\"e\"]])\n\
         }\n",
        "value = 1\n\
         if value {\n\
             case 1:\n\
                 42\n\
                 io.line([: [\"one\"]])\n\
             else: io.line([: [\"e\"]])\n\
         }\n",
    ];
    for source in sources {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0028",
            Some("invalid_match_arm.expression_body_in_statement_match"),
        );
    }
}

#[test]
fn rejects_malformed_colon_arm_as_unexpected_token() {
    let failure = parse_single_file_ast_diagnostic(
        "value = 1\n\
         if value {\n\
             case 1: io.line([: [\"one\"]])\n\
             2: io.line([: [\"two\"]])\n\
             else: io.line([: [\"other\"]])\n\
         }\n",
    );
    assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0002", None);
}

#[test]
fn malformed_case_is_reported_before_the_following_arm() {
    let sources = [
        "Status = (:Ready, Busy)\nhandle {s Status :\n    if s {\n        case Ready: io.line(\"ready\")\n        case Busy\n        else: io.line(\"other\")\n    }\n}\n",
        "work {:\n    value = 1\n    if value {\n        case 1: io.line(\"one\") -- déjà vu 🦋\n        case -1\n        case 2: io.line(\"two\")\n        else:\n    }\n}\n",
    ];
    for source in sources {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0028",
            Some("invalid_match_arm.expected_arm_colon"),
        );
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::nth("case", 1).span_in(source)),
            "{source}"
        );
    }
}

#[test]
fn unknown_capture_with_alias_reports_the_selected_field() {
    let failure = parse_single_file_ast_diagnostic(
        "Response = (:Success, Err = ( message String ))\n\
         r Response = Response::Err(\"bad\")\n\
         if r {\n\
             case Err |text as msg|: io.line(msg)\n\
             case Success: io.line(\"ok\")\n\
         }\n",
    );
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0049",
        Some("invalid_match_pattern.unknown_selected_field"),
    );
    let message =
        crate::compiler_frontend::tests::parse_support::ast_first_error_rendered_message(&failure);
    assert!(
        message.contains("'text'") && !message.contains("'msg'"),
        "{message}"
    );
}

#[test]
fn rejects_choice_separator_gaps_in_qualified_match_patterns() {
    for (pattern, expected_gap) in [
        ("Status ::Ready", ChoiceVariantSeparatorGap::Before),
        ("Status:: Ready", ChoiceVariantSeparatorGap::After),
    ] {
        let source = format!(
            "Status = (:Ready, Busy)\ncurrent Status = Status::Ready\nif current {{\n    case {pattern}: io.line([: [\"ready\"]])\n}}\n",
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0031",
            Some("common_syntax_mistake.invalid_choice_variant_spacing"),
        );
        let mistake = diagnostic
            .family_view::<CommonSyntaxMistakeView>()
            .expect("the first error is a common syntax mistake");
        assert_eq!(mistake.choice_gap, Some(expected_gap), "{source}");
    }
}

#[test]
fn rejects_non_exhaustive_choice_match_without_else() {
    let failure = parse_single_file_ast_diagnostic(
        "Status = (:Ready, Busy)\n\
         current Status = Status::Ready\n\
         if current {\n\
             case Ready: io.line([: [\"ready\"]])\n\
         }\n",
    );
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0050",
        Some("non_exhaustive_match.missing_variants"),
    );
    assert_eq!(diagnostic.string_ids().len(), 1);
}

#[test]
fn guarded_tag_alone_leaves_that_variant_uncovered() {
    let failure = parse_single_file_ast_diagnostic(
        "Status = (:Ready, Busy)\n\
         current Status = Status::Ready\n\
         if current {\n\
             case Ready if true: io.line([: [\"ready\"]])\n\
             case Busy: io.line([: [\"busy\"]])\n\
         }\n",
    );
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0050",
        Some("non_exhaustive_match.missing_variants"),
    );
    assert_eq!(diagnostic.string_ids().len(), 1);
}

// --------------------------
//  Option present patterns
// --------------------------

#[test]
fn parses_option_present_capture_statement_condition() {
    let (ast, _, _) = parse_single_file_ast(
        "value I32? = 42\nif value is |amount| {\n    io.line([: [amount]])\n}\n",
    );

    let body = start_function_body(&ast);
    let NodeKind::Match {
        scrutinee,
        arms,
        default,
        exhaustiveness,
    } = &body[1].kind
    else {
        panic!("expected option present capture to parse as a single-arm match statement");
    };

    assert_eq!(
        ast.type_environment.option_inner_type(
            ast.expressions
                .view(*scrutinee)
                .expect("scrutinee belongs to AST")
                .value_type_id()
                .expect("scrutinee is single-valued")
        ),
        Some(builtin_type_ids::fixed_scalar(FixedScalar::I32)),
        "scrutinee should keep semantic I32? identity even when its diagnostic spelling is inferred"
    );
    assert_eq!(arms.len(), 1);
    assert!(
        matches!(arms[0].pattern, MatchPattern::OptionPresentCapture { .. }),
        "single-predicate statement form should use option present capture"
    );
    assert_eq!(arms[0].body.len(), 1);
    assert_eq!(*exhaustiveness, MatchExhaustiveness::HasDefault);
    assert!(
        default.as_ref().is_some_and(Vec::is_empty),
        "statement-only present capture should synthesize an empty default so `none` falls through"
    );
}

#[test]
fn parses_option_match_present_capture_guard_and_none_patterns() {
    let (ast, _, _) = parse_single_file_ast(
        "value I32? = 42\n\
     if value {\n\
         case |positive| if positive > 0: io.line([: [positive]])\n\
         case |fallback|: io.line([: [fallback]])\n\
         case none: io.line([: [\"missing\"]])\n\
     }\n",
    );

    let body = start_function_body(&ast);
    let NodeKind::Match { arms, default, .. } = &body[1].kind else {
        panic!("expected option full match statement");
    };

    assert_eq!(arms.len(), 3);
    assert!(
        matches!(arms[0].pattern, MatchPattern::OptionPresentCapture { .. }),
        "first arm should capture any present option value"
    );
    assert!(arms[0].guard.is_some(), "first arm should keep its guard");
    assert!(
        matches!(arms[1].pattern, MatchPattern::OptionPresentCapture { .. }),
        "second arm should be the unguarded present-value fallback"
    );
    assert!(
        matches!(arms[2].pattern, MatchPattern::OptionNone { .. }),
        "third arm should cover absence"
    );
    assert!(default.is_none(), "the source did not include an else arm");
}

// --------------------------
//  Relational match patterns
// --------------------------

#[test]
fn parses_relational_match_patterns() {
    let (ast, _, _) = parse_single_file_ast(
        "value = 1\nif value {\n    case < 0: io.line([: [\"neg\"]])\n    else: io.line([: [\"other\"]])\n}\n",
    );

    let body = start_function_body(&ast);
    let NodeKind::Match { arms, .. } = &body[1].kind else {
        panic!("expected match statement in entry body");
    };

    assert_eq!(arms.len(), 1);
    assert!(
        matches!(arms[0].pattern, MatchPattern::Relational { .. }),
        "relational pattern should parse successfully"
    );
}

#[test]
fn parses_exhaustive_nested_match_before_outer_arm() {
    for next_arm in [
        "else: io.line([: [\"other\"]])",
        "case 2: io.line([: [\"two\"]])\n    else: io.line([: [\"other\"]])",
    ] {
        let source = format!(
            "value = 1\noptional I32? = 42\nif value {{\n    case 1:\n        if optional {{\n            case none: io.line([: [\"none\"]])\n            case |item|: io.line([: [item]])\n        }} -- only the child closes\n    {next_arm}\n}}\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        let NodeKind::Match { arms, default, .. } = &start_function_body(&ast)[2].kind else {
            panic!("expected outer match");
        };
        assert_eq!(arms.len(), if next_arm.starts_with("else") { 1 } else { 2 });
        assert!(default.is_some());
        let NodeKind::Match {
            arms: child_arms,
            default: child_default,
            ..
        } = &arms[0].body[0].kind
        else {
            panic!("expected the nested match in the first outer arm");
        };
        assert_eq!(child_arms.len(), 2);
        assert!(child_default.is_none());
    }

    parse_single_file_ast(
        "choose {value I32, optional I32? -> I32:\n    if value {\n        case 1:\n            return if optional {\n                case none: then 0\n                case |item|: then item\n            }\n        case 2: return 2\n        else: return 0\n    }\n}\n",
    );
}

#[test]
fn match_arm_after_nested_body_still_requires_a_new_line() {
    let source = "value = 1\nif value {\n    case 1: if true { io.line(\"one\") } case 2: io.line(\"two\")\n    else:\n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0028",
        Some("invalid_match_arm.arm_must_start_new_line"),
    );
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(LayoutSite::nth("case", 1).span_in(source))
    );
}

#[test]
fn each_match_arm_must_start_its_own_logical_line() {
    let rejected = [
        (
            "value = 1\nif value { case 1: io.line(\"one\")\n    else:\n}\n",
            LayoutSite::first("case"),
        ),
        (
            "value = 1\nif value {\n    case 1: io.line(\"one\") else: io.line(\"other\") }\n",
            LayoutSite::first("else"),
        ),
        (
            "value = 1\nif value {\n    case 1: io.line(\"one\") case 2: io.line(\"two\")\n    else: io.line(\"other\")\n}\n",
            LayoutSite::nth("case", 1),
        ),
    ];
    for (source, site) in rejected {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0028",
            Some("invalid_match_arm.arm_must_start_new_line"),
        );
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(site.span_in(source)),
            "{source}"
        );
    }

    let accepted = [
        "value = 1\nif value {\n    case 1: io.line(\"one\")\n    else: io.line(\"other\") }\n",
        "value = 1\nif value {\n    case 1: io.line(\"one\")\n    else:\n}\n",
    ];
    for source in accepted {
        let _ = parse_single_file_ast(source);
    }
}

#[test]
fn allows_nested_braces_inside_match_arms() {
    let (ast, _, _) = parse_single_file_ast(
        "flag ~= true\n\
     value = 1\n\
     if value {\n\
         case 1:\n\
             if flag {\n\
                 io.line([: [\"nested\"]])\n\
             }\n\
         else: io.line([: [\"other\"]])\n\
     }\n",
    );

    let body = start_function_body(&ast);

    let NodeKind::Match { arms, .. } = &body[2].kind else {
        panic!("expected match statement in entry body");
    };

    assert_eq!(arms.len(), 1);
    assert!(
        matches!(arms[0].body[0].kind, NodeKind::If(..)),
        "nested if body inside a match arm should parse successfully"
    );
}

#[test]
fn parses_relational_int_patterns() {
    let (ast, _, _) = parse_single_file_ast(
        "value = 5\nif value {\n    case < 0: io.line([: [\"negative\"]])\n    case >= 0: io.line([: [\"non-negative\"]])\n    else: io.line([: [\"fallback\"]])\n}\n",
    );

    let body = start_function_body(&ast);
    let NodeKind::Match { arms, .. } = &body[1].kind else {
        panic!("expected match statement in entry body");
    };

    assert_eq!(arms.len(), 2);
    assert!(
        matches!(
            arms[0].pattern,
            MatchPattern::Relational {
                op: RelationalPatternOp::LessThan,
                ..
            }
        ),
        "first arm should be < pattern"
    );
    assert!(
        matches!(
            arms[1].pattern,
            MatchPattern::Relational {
                op: RelationalPatternOp::GreaterThanOrEqual,
                ..
            }
        ),
        "second arm should be >= pattern"
    );
}

#[test]
fn parses_relational_arm_after_single_line_assignment_body() {
    let (ast, _, _) = parse_single_file_ast(
        "value = 5\n\
     result ~= \"\"\n\
     if value {\n\
         case < 0: ~result = \"negative\"\n\
         case 0: ~result = \"zero\"\n\
         case <= 10: ~result = \"small\"\n\
         else: ~result = \"fallback\"\n\
     }\n",
    );

    let body = start_function_body(&ast);
    let NodeKind::Match { arms, .. } = &body[2].kind else {
        panic!("expected match statement in entry body");
    };

    assert_eq!(arms.len(), 3);
    assert!(
        matches!(
            arms[2].pattern,
            MatchPattern::Relational {
                op: RelationalPatternOp::LessThanOrEqual,
                ..
            }
        ),
        "assignment bodies must not consume the next relational arm header"
    );
}

#[test]
fn relational_patterns_without_default_are_not_exhaustive() {
    let failure = parse_single_file_ast_diagnostic(
        "value = 5\nif value {\n    case < 0: io.line([: [\"negative\"]])\n    case >= 0: io.line([: [\"non-negative\"]])\n}\n",
    );
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0050",
        Some("non_exhaustive_match.missing_else_arm"),
    );
    assert!(diagnostic.string_ids().is_empty());
}

#[test]
fn contextual_choice_constructor_diagnostics_keep_authored_spelling() {
    for (construction, reason) in [
        (
            "::Empty()",
            "invalid_choice_variant.unit_variant_with_parentheses",
        ),
        (
            "::Ready",
            "invalid_choice_variant.variant_missing_parentheses",
        ),
        ("::Ready()", "invalid_call_shape.missing_argument"),
    ] {
        let source = format!(
            "Envelope = (state = (: Empty, Ready = (count I32)))\nitem = Envelope(state = {construction})\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        let code = if construction == "::Ready()" {
            "MOTH-RULE-0054"
        } else {
            "MOTH-RULE-0029"
        };
        assert_ast_diagnostic(&failure, code, Some(reason));
        let message = ast_first_error_rendered_message(&failure);
        let variant = if construction == "::Empty()" {
            "::Empty"
        } else {
            "::Ready"
        };
        assert!(message.contains(variant), "{construction}: {message}");
        assert!(!message.contains("state::"), "{construction}: {message}");
        assert!(!message.contains("<choice>"), "{construction}: {message}");
    }
}

#[test]
fn hidden_choice_diagnostics_never_publish_a_member_as_a_qualifier() {
    for source in [
        "Envelope = (state = (: Ready, Busy))\nitem = Envelope(state = ::Ready)\nif item.state {\n    case Readi: io.line(\"bad\")\n    else:\n}\n",
        "Envelope = (state = (: Ready, Busy))\nitem = Envelope(state = ::Ready)\nif item.state is Readi { io.line(\"bad\") }\n",
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0049",
            Some("invalid_match_pattern.unknown_variant"),
        );
        let facts = diagnostic
            .family_view::<InvalidMatchPatternView>()
            .expect("match facts");
        assert_eq!(facts.scrutinee_name, None, "{source}");
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::first("Readi").span_in(source))
        );
    }

    let source = "Envelope = (state = (: Ready, Busy))\nitem = Envelope(state = ::Readi)\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0029",
        Some("invalid_choice_variant.unknown_variant"),
    );
    let facts = diagnostic
        .family_view::<InvalidChoiceVariantView>()
        .expect("choice facts");
    assert_eq!(facts.choice_name, None);
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(LayoutSite::first("Readi").span_in(source))
    );
}

#[test]
fn custom_patterns_reject_hidden_qualifiers_and_invalid_captures() {
    for (source, reason, token) in [
        (
            "Envelope = (state = (: Ready, Busy))\nitem = Envelope(state = ::Ready)\nif item.state {\n    case state::Ready: io.line(\"ready\")\n    else:\n}\n",
            "invalid_match_pattern.qualifier_does_not_match_scrutinee",
            LayoutSite::nth("state", 3),
        ),
        (
            "Envelope = (state = (: Ready, Busy))\nitem = Envelope(state = ::Ready)\nif item.state is state::Ready { io.line(\"ready\") }\n",
            "invalid_match_pattern.qualifier_does_not_match_scrutinee",
            LayoutSite::nth("state", 3),
        ),
        (
            "Position = (x I32, y I32)\np = Position(1, 2)\nif p is |x = local| { io.line(\"bad\") }\n",
            "invalid_match_pattern.capture_assignment",
            LayoutSite::nth("=", 2),
        ),
        (
            "Position = (x I32, y I32)\np = Position(1, 2)\nif p is |x y| { io.line(\"bad\") }\n",
            "invalid_match_pattern.custom_capture_continuation",
            LayoutSite::nth("y", 1),
        ),
        (
            "Position = (x I32, y I32)\np = Position(1, 2)\nif p is |x { io.line(\"bad\") }\n",
            "invalid_match_pattern.custom_capture_continuation",
            LayoutSite::first("{"),
        ),
        (
            "Event = (: Ready = (message String))\ne = Event::Ready(\"ok\")\nif e is Ready |message(inner)| { io.line(\"bad\") }\n",
            "deferred_feature.nested_payload_pattern",
            LayoutSite::nth("(", 3),
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let code = if reason == "deferred_feature.nested_payload_pattern" {
            "MOTH-DEFERRED-0001"
        } else {
            "MOTH-RULE-0049"
        };
        let diagnostic = assert_ast_diagnostic(&failure, code, Some(reason));
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(token.span_in(source)),
            "{source}"
        );
    }
}

#[test]
fn relational_pattern_rejects_bool() {
    let failure = parse_single_file_ast_diagnostic(
        "value = true\nif value {\n    case < true: io.line([: [\"bad\"]])\n    else: io.line([: [\"fallback\"]])\n}\n",
    );
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0049",
        Some("invalid_match_pattern.scrutinee_type_unsupported_for_relational"),
    );
    let pattern = diagnostic
        .family_view::<InvalidMatchPatternView>()
        .expect("the first error is an invalid match pattern");
    assert_eq!(pattern.variant_name, None);
    assert_eq!(pattern.scrutinee_name, None);
}

#[test]
fn relational_pattern_rejects_string() {
    let failure = parse_single_file_ast_diagnostic(
        "value = \"abc\"\nif value {\n    case < \"def\": io.line([: [\"before\"]])\n    else: io.line([: [\"fallback\"]])\n}\n",
    );
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0049",
        Some("invalid_match_pattern.scrutinee_type_unsupported_for_relational"),
    );
    let pattern = diagnostic
        .family_view::<InvalidMatchPatternView>()
        .expect("the first error is an invalid match pattern");
    assert_eq!(pattern.variant_name, None);
    assert_eq!(pattern.scrutinee_name, None);
}

#[test]
fn parses_multi_statement_match_arm_body_delimited_by_next_arm() {
    let (ast, _, _) = parse_single_file_ast(
        "value = 1\n\
     result ~= \"unset\"\n\
     if value {\n\
         case 1:\n\
             ~result = \"one\"\n\
             io.line([: [result]])\n\
         case 2:\n\
             ~result = \"two\"\n\
         else: ~result = \"other\"\n\
     }\n",
    );

    let body = start_function_body(&ast);
    let NodeKind::Match {
        arms,
        default: else_block,
        ..
    } = &body[2].kind
    else {
        panic!("expected match statement in entry body");
    };

    assert_eq!(arms.len(), 2, "should have two pattern arms");
    assert_eq!(
        arms[0].body.len(),
        2,
        "first arm should have two statements"
    );
    assert_eq!(
        arms[1].body.len(),
        1,
        "second arm should have one statement"
    );
    assert!(else_block.is_some(), "should have an else default arm");
}

#[test]
fn checked_and_select_are_ordinary_identifiers() {
    let (ast, paths, strings) = parse_single_file_ast(
        "check {checked Bool -> I32:\n    select = checked\n    if select { return 1 }\n    return 0\n}\n",
    );
    let body = function_body_by_name(&ast, &paths, &strings, "check");
    assert!(matches!(&body[1].kind, NodeKind::If(..)));
}

// Inline value-if missing-else routing.

/// Asserts the first diagnostic is the requested inline control-flow reason.
fn assert_inline_control_flow_reason(source: &str, expected_reason_key: &'static str) {
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(&failure, "MOTH-RULE-0042", Some(expected_reason_key));
}

#[test]
fn routes_missing_inline_else_at_declaration_boundary_through_value_if_missing_else() {
    for source in ["value = if true then 1", "value = if true then 1\n"] {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0042",
            Some("invalid_control_flow_statement.value_if_missing_else"),
        );
    }
}

#[test]
fn routes_missing_inline_else_at_assignment_boundary_through_value_if_missing_else() {
    // The assignment receiver keeps a real newline before the next statement,
    // so the absent `else` must be routed through the structured reason.
    assert_inline_control_flow_reason(
        "choose {condition Bool  -> I32:\n    result ~= 0\n    ~result = if condition then 10\n    return result\n}\nvalue = choose(false)\n",
        "invalid_control_flow_statement.value_if_missing_else",
    );
}

#[test]
fn routes_missing_inline_else_at_return_boundary_through_value_if_missing_else() {
    // The return receiver keeps a real newline before the block close, so the
    // absent `else` must be routed through the structured reason.
    assert_inline_control_flow_reason(
        "choose {condition Bool  -> I32:\n    return if condition then 10\n}\nvalue = choose(false)\n",
        "invalid_control_flow_statement.value_if_missing_else",
    );
}

#[test]
fn preserves_inline_multiline_when_newline_precedes_an_authored_else() {
    // A real newline before an authored `else` stays the multiline inline form
    // at both assignment and return receivers, not a missing-`else` diagnostic.
    assert_inline_control_flow_reason(
        "choose {condition Bool  -> I32:\n    result ~= 0\n    ~result = if condition then 10\nelse 0\n    return result\n}\nvalue = choose(false)\n",
        "invalid_control_flow_statement.inline_value_if_multiline",
    );
    assert_inline_control_flow_reason(
        "choose {condition Bool  -> I32:\n    return if condition then 10\nelse 0\n}\nvalue = choose(false)\n",
        "invalid_control_flow_statement.inline_value_if_multiline",
    );
    assert_inline_control_flow_reason(
        "value = if true then 1\nelse 0\n",
        "invalid_control_flow_statement.inline_value_if_multiline",
    );
}

#[test]
fn multiline_option_literal_predicate_stays_inline_value_if_multiline() {
    // A return receiver keeps `then` in the same expression window, so a
    // newline before `then` must stay the multiline diagnostic rather than
    // the option-literal predicate reason.
    assert_inline_control_flow_reason(
        "choose {maybe String?  -> String:\n    return if maybe is \"Priya\"\nthen \"hi\" else \"guest\"\n}\nvalue = choose(none)\n",
        "invalid_control_flow_statement.inline_value_if_multiline",
    );
}

#[test]
fn ignores_else_owned_by_a_later_statement() {
    assert_inline_control_flow_reason(
        "choose {condition Bool  -> I32:\n    result ~= 0\n    ~result = if condition then 10\n    if condition {\n        ~result = 1\n    else:\n        ~result = 2\n    }\n    return result\n}\nvalue = choose(false)\n",
        "invalid_control_flow_statement.value_if_missing_else",
    );
}

#[test]
fn nested_comparison_and_newline_leading_is_remain_boolean_conditions() {
    let (ast, _, _) = parse_single_file_ast(
        "truth {value Bool -> Bool: return value}\na ~= 1\nif truth(a is 1) { io.line(\"ready\") }\nif a\n    is 1 { io.line(\"one\") }\n",
    );
    for node in &start_function_body(&ast)[1..] {
        assert!(matches!(&node.kind, NodeKind::If(..)));
    }
}

#[test]
fn capture_collisions_use_duplicate_declaration_with_the_authored_local_label() {
    for (source, capture_name, previous_occurrence, capture_occurrence) in [
        (
            "holder {maybe I32?  -> I32:\n    amount = 1\n    return if maybe is |amount| then amount else 0\n}\n",
            "amount",
            0,
            1,
        ),
        (
            "Response = (:Ready = (amount I32))\n\nholder {subject Response  -> I32:\n    amount = 1\n    return if subject {\n        case Ready |amount|: then amount\n    }\n}\n",
            "amount",
            1,
            2,
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0002", None);
        let mut builder = ExtendedSpanBuilder::new();
        // The payload declaration repeats the field name before the local binding, so each
        // shape names its authored occurrences explicitly.
        let previous_start = source
            .match_indices(capture_name)
            .nth(previous_occurrence)
            .map(|(start, _)| start as u32)
            .expect("the local must occur");
        let capture_start = source
            .match_indices(capture_name)
            .nth(capture_occurrence)
            .map(|(start, _)| start as u32)
            .expect("the capture must occur");
        let capture_span = LocalSpan::exact(capture_start, capture_name.len() as u32, &mut builder)
            .expect("the capture span must fit");
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(SourceSpan::new(SourceId::COMPILATION_ROOT, capture_span)),
            "{source}: the capture location is primary",
        );

        let previous_span =
            LocalSpan::exact(previous_start, capture_name.len() as u32, &mut builder)
                .expect("the local span must fit");
        assert_eq!(
            ast_error_label_spans(diagnostic),
            vec![Some(SourceSpan::new(
                SourceId::COMPILATION_ROOT,
                previous_span
            ))],
            "{source}: the earlier authored binding is the secondary label",
        );
    }
}

#[test]
fn capture_collisions_without_an_authored_binding_omit_the_label() {
    // The payload capture repeats its declared field name, so its authored position is the
    // second occurrence; an option capture has no earlier source occurrence.
    for (source, capture_name, capture_occurrence) in [
        (
            "holder {maybe I32?  -> I32:\n    return if maybe is |io| then 1 else 0\n}\n",
            "io",
            0,
        ),
        (
            "Response = (:Ready = (io I32))\n\nholder {subject Response  -> I32:\n    return if subject {\n        case Ready |io|: then io\n    }\n}\n",
            "io",
            1,
        ),
    ] {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0002", None);
        assert!(
            diagnostic
                .family_view::<DuplicateDeclarationView>()
                .is_some(),
            "{source}: the capture collision is a duplicate declaration",
        );
        let mut builder = ExtendedSpanBuilder::new();
        let capture_start = source
            .match_indices(capture_name)
            .nth(capture_occurrence)
            .map(|(start, _)| start as u32)
            .expect("the capture must occur");
        let capture_span = LocalSpan::exact(capture_start, capture_name.len() as u32, &mut builder)
            .expect("the capture span must fit");
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(SourceSpan::new(SourceId::COMPILATION_ROOT, capture_span)),
            "{source}",
        );
        assert!(
            ast_error_label_spans(diagnostic).is_empty(),
            "{source}: a compiler-owned name has no authored binding location",
        );
    }
}

/// Valid physical-line layouts for `if`/`else` and match scopes.
///
/// WHAT: every row must parse without a diagnostic.
/// WHY: the layout contract is only safe to enforce when inline closers, branch continuations,
///      empty bodies, comments and non-LF line endings stay legal.
#[test]
fn accepts_valid_scope_closer_layouts() {
    let sources = [
        // A fallback and its closing brace may share a line.
        "run {ready Bool  -> I32:\n    if ready { return 1\n    else: return 2 }\n}\n",
        // A later `else` line still closes inline with its own body.
        "run {ready Bool  -> I32:\n    if ready {\n        return 1\n    else: return 2\n    }\n}\n",
        // Nested blocks and their enclosing callable can share a closing line.
        "run {ready Bool : if ready { io.line(\"ready\") }}\n",
        "if true {}\n",
        // An empty multiline block closes on its own line.
        "run {ready Bool :\n    if ready {\n    }\n}\n",
        // Blank and comment-only lines are legal inside a block and before a standalone closer.
        "run {ready Bool :\n\n    -- blank and comment lines stay legal inside a block\n    if ready {\n        io.line(\"ready\")\n    -- a comment may sit between the body and its closer\n    }\n}\n",
        // A comment may follow a legal closer.
        "if true { } -- closed\n",
        // CRLF and bare CR follow the same layout decisions as LF.
        "run {ready Bool  -> I32:\r\n    if ready { return 1\r\n    else: return 2 }\r\n}\r\n",
        "run {ready Bool  -> I32:\r    if ready { return 1\r    else: return 2 }\r}\r",
        "Status = (:Ready, Busy)\npick {status Status :\n    if status {\n        case Ready: return\n        else: return }\n}\n",
        "choose {ready Bool  -> I32:\n    value = if ready {\n        then 1\n    else:\n        then 2\n    }\n    return value\n}\n",
        // A loop opened on its own line may close inline.
        "count {n I32 :\n    loop 0 to n { io.line(\"x\") }\n}\n",
    ];

    for source in sources {
        parse_single_file_ast(source);
    }
}

#[test]
fn rejects_sibling_statement_on_the_closing_braces_line() {
    let rows = [
        (
            "run {ready Bool :\n    if ready { io.line(\"x\") } io.line(\"after\")\n}\n",
            LayoutSite::nth("io", 1),
        ),
        (
            "pick {value I32 :\n    if value {\n        case 1: return\n        else: return\n    } io.line(\"after\")\n}\n",
            LayoutSite::first("io"),
        ),
        (
            "choose {ready Bool -> I32:\n    value = if ready { then 1\n    else: then 2 } io.line(\"after\")\n    return value\n}\n",
            LayoutSite::first("io"),
        ),
    ];
    for (source, site) in rows {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0042",
            Some("invalid_control_flow_statement.sibling_needs_new_line"),
        );
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(site.span_in(source))
        );
    }
}

#[test]
fn extra_closer_after_an_inline_if_reports_once() {
    let source = "if true { io.line(\"x\") }}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0030",
        Some("invalid_statement_position.unexpected_close_curly"),
    );
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(LayoutSite::nth("}", 1).span_in(source))
    );
    assert_eq!(ast_error_count(&failure), 1);
}

/// A grouped `;` inside a match arm still reports the expression token at its own span.
///
/// WHY: the arm's closer is later and legal, so the grouped delimiter inside the call remains the
///      first structural error and must not become a scope-layout report.
#[test]
fn grouped_semicolon_in_a_match_arm_keeps_its_expression_diagnostic() {
    let source = "value = 1\nif value {\n    case 1: io.line(\"a\"; \"b\")\n    else: io.line(\"other\")\n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0002", None);
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(LayoutSite::first(";").span_in(source))
    );
    assert!(
        ast_error_label_spans(diagnostic).is_empty(),
        "the grouped `;` is reported without a scope label"
    );
}

#[test]
fn rejects_else_outside_a_closed_statement_if() {
    let sources = [
        "run {ready Bool -> I32:\n    if ready { return 1 }\n    else: return 2\n}\n",
        "recover {maybe I32? :\n    if maybe is |value| { io.line(\"present\") }\n    else: io.line(\"absent\")\n}\n",
    ];
    for source in sources {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0042",
            Some("invalid_control_flow_statement.else_outside_if_or_match"),
        );
    }
}

#[test]
fn closed_value_block_cannot_take_an_else_from_the_enclosing_body() {
    let failure = parse_single_file_ast_diagnostic(
        "choose {ready Bool -> I32:\n    value = if ready { then 1 }\n    else: then 2\n    return value\n}\n",
    );
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0042",
        Some("invalid_control_flow_statement.value_if_missing_else"),
    );
}
