//! Branching and match parsing regression tests.
//!
//! WHAT: validates `if`/`else` and `match`-style AST construction.
//! WHY: control-flow lowering relies on branch bodies and match arms staying structurally correct.

use super::*;
use crate::compiler_frontend::ast::ast_nodes::MatchExhaustiveness;
use crate::compiler_frontend::ast::const_values::store::{ConstValuePayload, ConstValueStore};
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::expression_kind::Operator;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExpressionOperationView, ExpressionView,
};
use crate::compiler_frontend::ast::numeric_construction::PendingChoicePattern;
use crate::compiler_frontend::ast::statements::if_headers::{IfHeaderShape, classify_if_header};
use crate::compiler_frontend::ast::statements::match_exhaustiveness::MatchArmCoverageTracker;
use crate::compiler_frontend::ast::statements::match_patterns::{
    MatchPattern, PatternValue, PatternValueKind, RelationalPatternOp,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    calls_data::InvalidValueReceiverView, choices_control_flow::InvalidMatchPatternView,
    names_declarations::DuplicateDeclarationView, token_lexical::CommonSyntaxMistakeView,
    types_borrows_targets::TypeMismatchView,
};
use crate::compiler_frontend::compiler_messages::{
    ChoiceVariantSeparatorGap, TypeMismatchContext, ValueReceiverContext,
};
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::source::{ExtendedSpanBuilder, LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringId;
use crate::compiler_frontend::tests::ast_fixture_support::start_function_body;
use crate::compiler_frontend::tests::parse_support::{
    LayoutSite, assert_ast_diagnostic, assert_ast_scope_layout, ast_error_count,
    ast_error_label_spans, ast_error_primary_span, first_ast_error_view, parse_single_file_ast,
    parse_single_file_ast_diagnostic,
};
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

#[test]
fn rejects_non_single_conditions_scrutinees_and_assertion_arguments() {
    let producers = "pair || -> Bool, Bool:\nreturn true, false\n;\nempty ||:\nreturn\n;\n";
    for (statement, receiver, produced_count) in [
        ("if pair():\n;\n", ValueReceiverContext::Condition, 2),
        ("if empty():\n;\n", ValueReceiverContext::Condition, 0),
        (
            "if pair() is:\nelse =>\n;\n",
            ValueReceiverContext::MatchScrutinee,
            2,
        ),
        (
            "if empty() is:\nelse =>\n;\n",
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
        "flag ~= true\nif flag:\n    io.line([: [\"yes\"]])\nelse\n    io.line([: [\"no\"]])\n;\n",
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
fn rejects_same_line_else_if_statement() {
    let failure = parse_single_file_ast_diagnostic(
        "if true:\n    io.line([: [\"selected\"]])\nelse if false:\n    io.line([: [\"unsupported\"]])\n;\n",
    );
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0042",
        Some("invalid_control_flow_statement.else_if_unsupported"),
    );
}

#[test]
fn rejects_missing_if_conditions_at_the_first_boundary() {
    let cases = [
        "if:\n    io.line([: [\"ready\"]])\n;\n",
        "if\nio.line([: [\"ready\"]])\n;\n",
        "if;\n",
        "if then 1\n",
        "if else\n",
        "if",
        "value = if then 1 else 0\n",
        "value = if:\n    then 1\nelse\n    then 0\n;\n",
        "a, b = if then 1, 2 else 3, 4\n",
    ];

    for source in cases {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0042",
            Some("invalid_control_flow_statement.expected_condition_after_if"),
        );
    }
}

fn literal_scalar_of(
    pattern: &MatchPattern,
    ast: &crate::compiler_frontend::ast::Ast,
) -> moth_lexical::numeric::fixed_scalar::FixedScalarValue {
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

fn guard_is_bool_true(
    guard: Option<crate::compiler_frontend::ast::expressions::expression_store::ExprId>,
    ast: &crate::compiler_frontend::ast::Ast,
) -> bool {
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

fn runtime_operator_sequence(
    condition: crate::compiler_frontend::ast::expressions::expression_store::ExprId,
    ast: &crate::compiler_frontend::ast::Ast,
) -> Vec<Operator> {
    // Post-order matches the RPN order the operator sequences were written against: operands
    // first, then the operator that consumes them.
    fn collect_operators(view: ExpressionView<'_>, out: &mut Vec<Operator>) {
        view.visit_children(|child| collect_operators(child, out));
        match view.operation() {
            ExpressionOperationView::NumericBinary { facts, .. }
            | ExpressionOperationView::Compare { facts, .. } => out.push(facts.operator),
            ExpressionOperationView::NumericUnary { facts, .. } => out.push(facts.operator),
            ExpressionOperationView::LogicalNot { .. } => out.push(Operator::Not),
            ExpressionOperationView::LogicalBinary { operation, .. } => {
                out.push(match operation {
                    crate::compiler_frontend::ast::expressions::expression_store::LogicalOperator::And => Operator::And,
                    crate::compiler_frontend::ast::expressions::expression_store::LogicalOperator::Or => Operator::Or,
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
        "outer ~= true\ninner ~= false\nif outer:\n    if inner:\n        io.line([: [\"inner\"]])\n    else\n        io.line([: [\"not inner\"]])\n    ;\nelse\n    io.line([: [\"outer false\"]])\n;\n",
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
    let failure = parse_single_file_ast_diagnostic("if 1:\n    io.line([: [\"bad\"]])\n;\n");
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    let mismatch = diagnostic
        .family_view::<TypeMismatchView>()
        .expect("the first error is a type mismatch");
    assert_eq!(mismatch.context, TypeMismatchContext::Condition);
}

#[test]
fn rejects_string_if_condition_with_type_error_metadata() {
    let failure = parse_single_file_ast_diagnostic("if \"text\":\n    io.line([: [\"bad\"]])\n;\n");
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
        "a ~= true\nb ~= false\nif not a and b:\n    io.line([: [\"x\"]])\n;\n",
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
        "a ~= true\nb ~= false\nc ~= false\nif a or b and c:\n    io.line([: [\"x\"]])\n;\n",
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
        "a ~= true\nb ~= false\nc ~= false\nif (a or b) and c:\n    io.line([: [\"x\"]])\n;\n",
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
        "a ~= 1\nb ~= 2\nc ~= 3\nd ~= 4\nif a < b and c < d:\n    io.line([: [\"x\"]])\n;\n",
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
        parse_single_file_ast("a ~= 1\nb ~= 2\nif not (a < b):\n    io.line([: [\"x\"]])\n;\n");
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
        "a ~= 1\nb ~= 1\nc ~= 2\nd ~= 2\nif a is b or c is d:\n    io.line([: [\"x\"]])\n;\n",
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
        "value = 42\nif value is:\n    0 => io.line([: [\"zero\"]])\n    42 => io.line([: [\"forty-two\"]])\n    else => io.line([: [\"other\"]])\n;\n",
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
        "value = 42\nif value is:\n    42 if true => io.line([: [\"forty-two\"]])\n    else => io.line([: [\"other\"]])\n;\n",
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
fn parses_negative_match_arm_with_multiline_boolean_guard() {
    let (ast, _, _) = parse_single_file_ast(
        "value = 42\nif value is:\n    42 => io.line([: [\"forty-two\"]])\n    -42 if\n        true => io.line([: [\"negative\"]])\n    else => io.line([: [\"other\"]])\n;\n",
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
            .record_arm(&literal, true, None, &constants)
            .unreachable
    );
    assert!(
        !guarded_then_unguarded
            .record_arm(&literal, false, None, &constants)
            .unreachable
    );

    let mut unguarded_then_duplicate = MatchArmCoverageTracker::default();
    assert!(
        !unguarded_then_duplicate
            .record_arm(&literal, false, None, &constants)
            .unreachable
    );
    assert!(
        unguarded_then_duplicate
            .record_arm(&literal, true, None, &constants)
            .unreachable
    );
}

#[test]
fn rejects_non_boolean_match_guard_with_type_error_metadata() {
    let failure = parse_single_file_ast_diagnostic(
        "value = 1\nif value is:\n    1 if 7 => io.line([: [\"one\"]])\n    else => io.line([: [\"other\"]])\n;\n",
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
        "Status :: Ready, Busy;\n\
     current Status = Status::Ready\n\
     if current is:\n\
         Ready => io.line([: [\"ready\"]])\n\
         Status::Busy => io.line([: [\"busy\"]])\n\
         else => io.line([: [\"other\"]])\n\
     ;\n",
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
            .choice_definition_for(scrutinee_type)
            .is_some(),
        "choice match scrutinee should preserve choice type identity"
    );
    assert_eq!(arms.len(), 2);
    assert!(
        matches!(arms[0].pattern, MatchPattern::ChoiceVariant { tag: 0, .. }),
        "expected first arm to match Ready (tag 0)"
    );
    assert!(
        matches!(arms[1].pattern, MatchPattern::ChoiceVariant { tag: 1, .. }),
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
            "Ready if true => io.line(\"a\")\nReady => io.line(\"b\")",
            0,
        ),
        (
            "Ready if true => io.line(\"a\")\nReady if true => io.line(\"b\")",
            0,
        ),
        (
            "Ready => io.line(\"a\")\nReady if true => io.line(\"b\")",
            1,
        ),
        ("Ready => io.line(\"a\")\nReady => io.line(\"b\")", 1),
    ] {
        let source = format!(
            "Status :: Ready, Busy;\ncurrent Status = Status::Ready\nif current is:\n{headers}\nelse => io.line(\"other\")\n;\n"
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
        nominal_path: PathId::ROOT,
        tag: 0,
        captures: vec![],
        span: None,
    });
    let variant = Some(StringId::from_index(0));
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
                .record_deferred_arm(&pattern, guard, variant, &constants)
                .unreachable
        });
        assert_eq!(actual, expected);
    }
}

#[test]
fn parses_exhaustive_choice_match_without_else_marks_exhaustive_choice() {
    let (ast, _, _) = parse_single_file_ast(
        "Status :: Ready, Busy;\n\
     current Status = Status::Ready\n\
     if current is:\n\
         Ready => io.line([: [\"ready\"]])\n\
         Busy => io.line([: [\"busy\"]])\n\
     ;\n",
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
        "can_error || -> I32, Error!:\n\
         return 1\n\
         ;\n\
         recover || -> I32:\n\
             return can_error() catch:\n\
                 if 1 is:\n\
                     1 =>\n\
                     else => io.line([: [\"e\"]])\n\
                 ;\n\
                 then 2\n\
             ;\n\
         ;\n",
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
        "can_error || -> I32, Error!:\n\
         return 1\n\
         ;\n\
         recover || -> I32:\n\
             return can_error() catch:\n\
                 if 1 is:\n\
                     1 => \"text\"\n\
                     else => io.line([: [\"e\"]])\n\
                 ;\n\
                 then 2\n\
             ;\n\
         ;\n",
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
         if value is:\n\
             1 => \"text\"\n\
             else => io.line([: [\"e\"]])\n\
         ;\n",
        "value = 1\n\
         if value is:\n\
             1 =>\n\
                 42\n\
                 io.line([: [\"one\"]])\n\
             else => io.line([: [\"e\"]])\n\
         ;\n",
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
         if value is:\n\
             1 => io.line([: [\"one\"]])\n\
             2: io.line([: [\"two\"]])\n\
             else => io.line([: [\"other\"]])\n\
         ;\n",
    );
    assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0002", None);
}

#[test]
fn rejects_symbol_shaped_colon_arm_as_an_expected_arm_header() {
    // A line-initial `name:` where an arm is expected is either a declared region or an arm
    // that used the wrong separator. The match body accepts `=>` only, so the statement scan
    // stops there and the match parser names the missing arm header.
    let sources = [
        (
            "Status :: Ready, Busy;\nhandle |s Status|:\n    if s is:\n        Ready => io.line(\"ready\")\n        Busy: io.line(\"busy\")\n        else => io.line(\"other\")\n    ;\n;\n",
            "Busy",
        ),
        (
            "work ||:\n    value = 1\n    if value is:\n        1 => io.line(\"one\")\n        Ready: io.line(\"ready\")\n        else => io.line(\"other\")\n    ;\n;\n",
            "Ready",
        ),
    ];

    for (source, arm_name) in sources {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0028",
            Some("invalid_match_arm.expected_arm_header"),
        );
        let needle = format!("{arm_name}:");
        let start = source
            .find(needle.as_str())
            .expect("the malformed arm must occur") as u32;
        let mut builder = ExtendedSpanBuilder::new();
        let span = LocalSpan::exact(start, arm_name.len() as u32, &mut builder)
            .expect("the malformed arm span must fit");
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(SourceSpan::new(SourceId::COMPILATION_ROOT, span)),
            "{source}: the malformed arm name is primary",
        );
    }
}

#[test]
fn capture_name_mismatch_with_alias_suggests_the_authored_binding() {
    let failure = parse_single_file_ast_diagnostic(
        "Response :: Success, Err | message String |;\n\
         r Response = Response::Err(\"bad\")\n\
         if r is:\n\
             Err(text as msg) => io.line(msg)\n\
             Success => io.line(\"ok\")\n\
         ;\n",
    );
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0049",
        Some("invalid_match_pattern.capture_binding_name_mismatch"),
    );
    let message =
        crate::compiler_frontend::tests::parse_support::ast_first_error_rendered_message(&failure);
    assert!(
        message.contains("Capture 'text' does not match payload field 'message'")
            && message.contains("write 'message as msg'"),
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
            "Status :: Ready, Busy;\ncurrent Status = Status::Ready\nif current is:\n    {pattern} => io.line([: [\"ready\"]])\n;\n",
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
        "Status :: Ready, Busy;\n\
         current Status = Status::Ready\n\
         if current is:\n\
             Ready => io.line([: [\"ready\"]])\n\
         ;\n",
    );
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0050",
        Some("non_exhaustive_match.missing_variants"),
    );
    assert_eq!(diagnostic.string_ids().len(), 1);
}

#[test]
fn rejects_guarded_choice_match_without_else() {
    let failure = parse_single_file_ast_diagnostic(
        "Status :: Ready, Busy;\n\
         current Status = Status::Ready\n\
         if current is:\n\
             Ready if true => io.line([: [\"ready\"]])\n\
             Busy => io.line([: [\"busy\"]])\n\
         ;\n",
    );
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0050",
        Some("non_exhaustive_match.guarded_arms_require_else"),
    );
    assert!(diagnostic.string_ids().is_empty());
}

// --------------------------
//  Option present patterns
// --------------------------

#[test]
fn parses_option_present_capture_statement_condition() {
    let (ast, _, _) = parse_single_file_ast(
        "value I32? = 42\nif value is |amount|:\n    io.line([: [amount]])\n;\n",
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
     if value is:\n\
         |positive| if positive > 0 => io.line([: [positive]])\n\
         |fallback| => io.line([: [fallback]])\n\
         none => io.line([: [\"missing\"]])\n\
     ;\n",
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
        "value = 1\nif value is:\n    < 0 => io.line([: [\"neg\"]])\n    else => io.line([: [\"other\"]])\n;\n",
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
        "else => io.line([: [\"other\"]])",
        "else\n        => io.line([: [\"other\"]])",
        "2 => io.line([: [\"two\"]])\n    else => io.line([: [\"other\"]])",
    ] {
        let source = format!(
            "value = 1\noptional I32? = 42\nif value is:\n    1 =>\n        if optional is:\n        none => io.line([: [\"none\"]])\n        |item| => io.line([: [item]])\n    ;\n    {next_arm}\n;\n"
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        let NodeKind::Match { arms, default, .. } = &start_function_body(&ast)[2].kind else {
            panic!("expected outer match");
        };
        assert_eq!(arms.len(), if next_arm.starts_with("else") { 1 } else { 2 });
        assert!(default.is_some());
        assert!(matches!(arms[0].body[0].kind, NodeKind::Match { .. }));
    }

    let _ = parse_single_file_ast(
        "choose |value I32, optional I32?| -> I32:\n    if value is:\n        1 =>\n            return if optional is:\n                none => then 0\n                |item| => then item\n            ;\n\n        2 => return 2\n        else => return 0\n    ;\n;\n",
    );
}

#[test]
fn rejects_semicolon_between_match_arms() {
    let sources = [
        "value = 1\nif value is:\n    1 => io.line([: [\"one\"]]);\n    2 => io.line([: [\"two\"]])\n    else => io.line([: [\"other\"]])\n;\n",
        "value = 1\noptional I32? = 42\nif value is:\n    1 =>\n        if optional is:\n        none => io.line([: [\"none\"]]);\n        |item| => io.line([: [item]])\n    ;\n    else => io.line([: [\"other\"]])\n;\n",
        "value = 1\noptional I32? = 42\nif value is:\n    1 =>\n        if optional is:\n        none => io.line([: [\"none\"]])\n        |item| => io.line([: [item]])\n    ;\n    else\n;\n",
        // A nested inline scope is legal inside an arm, so the line-initial `;` after it is still
        // the match-arm delimiter error and not a scope-layout error.
        "value = 1\nif value is:\n    1 => if true: io.line([: [\"one\"]]);\n    ;\n    2 => io.line([: [\"two\"]])\n    else => io.line([: [\"other\"]])\n;\n",
        // Header capture sees the later arm outside any open match. The earlier arm delimiter
        // still wins over the invalid function closer and the code or closer after it.
        "f ||:\n    if true is:\n        true => return;\n        else => return\n    ;;\n",
        "f ||:\n    if true is:\n        true => return;\n        else => return\n    ; x()\n;\n",
    ];

    for source in sources {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-SYNTAX-0028",
            Some("invalid_match_arm.semicolon_delimiter"),
        );
    }
}

#[test]
fn a_default_arm_must_start_its_own_line() {
    // A same-line `else =>` is a misplaced default arm, reported at its `else`. A mid-line normal
    // arm has no line-initial pattern to find, so its `=>` anchors the report.
    let rejected = [
        (
            "value = 1\nif value is:\n    1 => io.line(\"one\") else => io.line(\"other\");\n",
            LayoutSite::first("else"),
        ),
        (
            "value = 1\nif value is:\n    1 => io.line(\"one\") 2 => io.line(\"two\")\n    else => io.line(\"other\")\n;\n",
            LayoutSite::nth("=>", 1),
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
        "value = 1\nif value is:\n    1 => io.line(\"one\")\n    else => io.line(\"other\");\n",
        "value = 1\nif value is:\n    1 => io.line(\"one\")\n    else =>\n;\n",
    ];
    for source in accepted {
        let _ = parse_single_file_ast(source);
    }
}

#[test]
fn allows_semicolons_inside_nested_structures_within_match_arms() {
    let (ast, _, _) = parse_single_file_ast(
        "flag ~= true\n\
     value = 1\n\
     if value is:\n\
         1 =>\n\
             if flag:\n\
                 io.line([: [\"nested\"]])\n\
             ;\n\
         else => io.line([: [\"other\"]])\n\
     ;\n",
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
        "value = 5\nif value is:\n    < 0 => io.line([: [\"negative\"]])\n    >= 0 => io.line([: [\"non-negative\"]])\n    else => io.line([: [\"fallback\"]])\n;\n",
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
     if value is:\n\
         < 0 => ~result = \"negative\"\n\
         0 => ~result = \"zero\"\n\
         <= 10 => ~result = \"small\"\n\
         else => ~result = \"fallback\"\n\
     ;\n",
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
        "value = 5\nif value is:\n    < 0 => io.line([: [\"negative\"]])\n    >= 0 => io.line([: [\"non-negative\"]])\n;\n",
    );
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0050",
        Some("non_exhaustive_match.missing_else_arm"),
    );
    assert!(diagnostic.string_ids().is_empty());
}

#[test]
fn relational_pattern_rejects_bool() {
    let failure = parse_single_file_ast_diagnostic(
        "value = true\nif value is:\n    < true => io.line([: [\"bad\"]])\n    else => io.line([: [\"fallback\"]])\n;\n",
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
        "value = \"abc\"\nif value is:\n    < \"def\" => io.line([: [\"before\"]])\n    else => io.line([: [\"fallback\"]])\n;\n",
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
     if value is:\n\
         1 =>\n\
             ~result = \"one\"\n\
             io.line([: [result]])\n\
         2 =>\n\
             ~result = \"two\"\n\
         else => ~result = \"other\"\n\
     ;\n",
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
fn case_is_valid_as_normal_identifier() {
    let (ast, _, _) = parse_single_file_ast("case = 42\nio.line([: [case]])\n");

    let body = start_function_body(&ast);
    assert_eq!(
        body.len(),
        2,
        "should parse declaration and call without treating `case` as a keyword"
    );

    assert!(
        matches!(&body[0].kind, NodeKind::VariableDeclaration { .. }),
        "should parse `case = 42` as a normal variable declaration"
    );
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
        "choose |condition Bool| -> I32:\n    result ~= 0\n    ~result = if condition then 10\n    return result\n;\nvalue = choose(false)\n",
        "invalid_control_flow_statement.value_if_missing_else",
    );
}

#[test]
fn routes_missing_inline_else_at_return_boundary_through_value_if_missing_else() {
    // The return receiver keeps a real newline before the block close, so the
    // absent `else` must be routed through the structured reason.
    assert_inline_control_flow_reason(
        "choose |condition Bool| -> I32:\n    return if condition then 10\n;\nvalue = choose(false)\n",
        "invalid_control_flow_statement.value_if_missing_else",
    );
}

#[test]
fn preserves_inline_multiline_when_newline_precedes_an_authored_else() {
    // A real newline before an authored `else` stays the multiline inline form
    // at both assignment and return receivers, not a missing-`else` diagnostic.
    assert_inline_control_flow_reason(
        "choose |condition Bool| -> I32:\n    result ~= 0\n    ~result = if condition then 10\nelse 0\n    return result\n;\nvalue = choose(false)\n",
        "invalid_control_flow_statement.inline_value_if_multiline",
    );
    assert_inline_control_flow_reason(
        "choose |condition Bool| -> I32:\n    return if condition then 10\nelse 0\n;\nvalue = choose(false)\n",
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
        "choose |maybe String?| -> String:\n    return if maybe is \"Priya\"\nthen \"hi\" else \"guest\"\n;\nvalue = choose(none)\n",
        "invalid_control_flow_statement.inline_value_if_multiline",
    );
}

#[test]
fn ignores_else_owned_by_a_later_statement() {
    assert_inline_control_flow_reason(
        "choose |condition Bool| -> I32:\n    result ~= 0\n    ~result = if condition then 10\n    if condition:\n        ~result = 1\n    else\n        ~result = 2\n    ;\n    return result\n;\nvalue = choose(false)\n",
        "invalid_control_flow_statement.value_if_missing_else",
    );
}

fn classify_header_after_if(source: &str) -> IfHeaderShape {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let style_directives =
        crate::compiler_frontend::style_directives::StyleDirectiveRegistry::built_ins();
    let interned_path = path_fork
        .try_intern_portable_path("test.moth", &mut string_table)
        .expect("test path fits");
    let mut span_builder = crate::compiler_frontend::source::ExtendedSpanBuilder::new();
    let tokens = crate::compiler_frontend::tokenizer::lexer::tokenize(
        source,
        interned_path,
        crate::compiler_frontend::tokenizer::tokens::TokenizerEntryMode::SourceFile,
        &style_directives,
        &mut string_table,
        &mut path_fork,
        crate::compiler_frontend::source::SourceId::COMPILATION_ROOT,
        &mut span_builder,
    )
    .expect("classifier fixture should tokenize");
    let range = tokens
        .tokens
        .full_range()
        .expect("test token stream must expose a checked full range");
    let mut cursor = AstCursor::from_source_tokens(&tokens.tokens, range)
        .expect("test token stream must expose an AST cursor");
    while !cursor.is_at_end() && cursor.current_tag() != TokenTag::IF {
        cursor.advance();
    }
    assert_eq!(cursor.current_tag(), TokenTag::IF);
    cursor.advance();
    classify_if_header(&mut cursor).shape
}

#[test]
fn classifies_ordinary_bool_and_nested_is_inside_parentheses() {
    assert_eq!(
        classify_header_after_if("if ready:\n    io.line(\"x\")\n;\n"),
        IfHeaderShape::OrdinaryBool
    );
    assert_eq!(
        classify_header_after_if("if f(a is b):\n    io.line(\"x\")\n;\n"),
        IfHeaderShape::OrdinaryBool
    );
}

#[test]
fn classifies_full_match_and_single_predicate_shapes() {
    assert_eq!(
        classify_header_after_if("if value is:\n    else =>\n;\n"),
        IfHeaderShape::FullMatch
    );
    assert_eq!(
        classify_header_after_if("if maybe is |name|:\n    io.line(name)\n;\n"),
        IfHeaderShape::PotentialBlockSinglePredicate
    );
    assert_eq!(
        classify_header_after_if("if maybe is |name| then name else \"guest\"\n"),
        IfHeaderShape::PotentialInlineSinglePredicate
    );
}

#[test]
fn classifies_newlines_around_is_without_changing_full_match() {
    assert_eq!(
        classify_header_after_if("if value is\n:\n    else =>\n;\n"),
        IfHeaderShape::FullMatch
    );
}

#[test]
fn newline_between_is_and_option_capture_is_not_committed_as_option_capture() {
    let classification = {
        let mut string_table = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        let style_directives =
            crate::compiler_frontend::style_directives::StyleDirectiveRegistry::built_ins();
        let interned_path = path_fork
            .try_intern_portable_path("test.moth", &mut string_table)
            .expect("test path fits");
        let mut span_builder = crate::compiler_frontend::source::ExtendedSpanBuilder::new();
        let tokens = crate::compiler_frontend::tokenizer::lexer::tokenize(
            "if name is\n|value|:\n    io.line(\"x\")\n;\n",
            interned_path,
            crate::compiler_frontend::tokenizer::tokens::TokenizerEntryMode::SourceFile,
            &style_directives,
            &mut string_table,
            &mut path_fork,
            crate::compiler_frontend::source::SourceId::COMPILATION_ROOT,
            &mut span_builder,
        )
        .expect("classifier fixture should tokenize");
        let range = tokens
            .tokens
            .full_range()
            .expect("test token stream must expose a checked full range");
        let mut cursor = AstCursor::from_source_tokens(&tokens.tokens, range)
            .expect("test token stream must expose an AST cursor");
        while !cursor.is_at_end() && cursor.current_tag() != TokenTag::IF {
            cursor.advance();
        }
        assert_eq!(cursor.current_tag(), TokenTag::IF);
        cursor.advance();
        classify_if_header(&mut cursor)
    };

    assert_eq!(
        classification.shape,
        IfHeaderShape::PotentialBlockSinglePredicate
    );
    assert_ne!(
        classification.token_after_is,
        classification.is_index.map(|index| index + 1),
        "the pipe is not adjacent to is when a newline separates them"
    );

    let failure = parse_single_file_ast_diagnostic(
        "name = \"Priya\"\nif name is\n|value|:\n    io.line(\"x\")\n;\n",
    );
    let diagnostic = first_ast_error_view(&failure);
    assert_ne!(
        diagnostic.reason_key(),
        Some("invalid_match_pattern.optional_present_capture_on_non_optional"),
        "a newline-separated pipe must not report the optional-present-capture error",
    );
}

#[test]
fn capture_collisions_use_duplicate_declaration_with_the_authored_local_label() {
    for (source, capture_name, previous_occurrence, capture_occurrence) in [
        (
            "holder |maybe I32?| -> I32:\n    amount = 1\n    return if maybe is |amount| then amount else 0\n;\n",
            "amount",
            0,
            1,
        ),
        (
            "Response :: Ready |amount I32|;\n\nholder |subject Response| -> I32:\n    amount = 1\n    return if subject is:\n        Ready(amount) => then amount\n    ;\n;\n",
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
            "holder |maybe I32?| -> I32:\n    return if maybe is |io| then 1 else 0\n;\n",
            "io",
            0,
        ),
        (
            "Response :: Ready |io I32|;\n\nholder |subject Response| -> I32:\n    return if subject is:\n        Ready(io) => then io\n    ;\n;\n",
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
        // `else` introduces the terminal body, so the final `;` may share its line.
        "run |ready Bool| -> I32:\n    if ready: return 1 else return 2;\n;\n",
        // A later `else` line still closes inline with its own body.
        "run |ready Bool| -> I32:\n    if ready:\n        return 1\n    else return 2\n    ;\n;\n",
        // An empty inline block closes on its opener's line.
        "if true: ;\n",
        // An empty multiline block closes on its own line.
        "run |ready Bool|:\n    if ready:\n    ;\n;\n",
        // Blank and comment-only lines are legal inside a block and before a standalone closer.
        "run |ready Bool|:\n\n    -- blank and comment lines stay legal inside a block\n    if ready:\n        io.line(\"ready\")\n    -- a comment may sit between the body and its closer\n    ;\n;\n",
        // A comment may follow a legal closer.
        "if true: ; -- closed\n",
        // CRLF and bare CR follow the same layout decisions as LF.
        "run |ready Bool| -> I32:\r\n    if ready: return 1 else return 2;\r\n;\r\n",
        "run |ready Bool| -> I32:\r    if ready: return 1 else return 2;\r;\r",
        // The terminal `else =>` arm introduces the body whose `;` closes the match.
        "Status :: Ready, Busy;\npick |status Status|:\n    if status is:\n        Ready => return\n        else => return;\n;\n",
        // A value-producing block closes with one final `;` after its `else` body.
        "choose |ready Bool| -> I32:\n    value = if ready:\n        then 1\n    else\n        then 2\n    ;\n    return value\n;\n",
        // A loop opened on its own line may close inline.
        "count |n I32|:\n    loop 0 to n: io.line(\"x\");\n;\n",
    ];

    for source in sources {
        parse_single_file_ast(source);
    }
}

/// Rejected statement-`if` layouts: nested opener, closer after code, trailing code, stacked closer
/// and a same-line `else` after the then-body already closed the `if`.
#[test]
fn rejects_statement_if_scope_layout_violations() {
    let rows = [
        (
            "run |ready Bool|: if ready: return 1;\n;\n",
            "invalid_scope_layout.nested_scope_opener_on_line",
            LayoutSite::nth(":", 1),
            LayoutSite::first(":"),
        ),
        (
            "run |ready Bool| -> I32:\n    if ready:\n        io.line(\"x\");\n    ;\n;\n",
            "invalid_scope_layout.multiline_closer_after_code",
            LayoutSite::first(";"),
            LayoutSite::nth(":", 1),
        ),
        (
            "run |ready Bool|:\n    if ready:\n        io.line(\"x\")\n    ; io.line(\"after\")\n;\n",
            "invalid_scope_layout.content_after_closer",
            LayoutSite::nth("io", 1),
            LayoutSite::first(";"),
        ),
        (
            "if true: io.line(\"x\");;\n",
            "invalid_scope_layout.additional_closer_on_line",
            LayoutSite::nth(";", 1),
            LayoutSite::first(";"),
        ),
        (
            "run |ready Bool| -> I32:\n    if ready: return 1; else return 2;\n;\n",
            "invalid_scope_layout.content_after_closer",
            LayoutSite::first("else"),
            LayoutSite::first(";"),
        ),
        (
            // The then body's `;` completes the `if`, so `else if` is trailing content rather than
            // the separate same-line `else if` rejection that applies when no closer ended it.
            "if true: io.line(\"x\"); else if false: io.line(\"y\");\n",
            "invalid_scope_layout.content_after_closer",
            LayoutSite::first("else"),
            LayoutSite::first(";"),
        ),
        (
            // The earlier incomplete expression defers only the placement report; trailing code
            // still changes how the rest of the line parses and keeps its own error.
            "if true:\n    x = 1 + ; other\n",
            "invalid_scope_layout.content_after_closer",
            LayoutSite::first("other"),
            LayoutSite::first(";"),
        ),
    ];

    for (source, reason, primary, label) in rows {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_scope_layout(&failure, source, reason, primary, label);
    }
}

/// A stacked closer after one legal inline closer is one diagnostic, not a closer plus a stray
/// top-level `;`.
///
/// WHY: the second `;` is both an extra closer and (after the scope completed) a token the module
///      body could otherwise report as unmatched. Only the more specific layout reason may appear.
#[test]
fn an_extra_closer_after_an_inline_if_reports_once() {
    let source = "if true: io.line(\"x\");;\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_scope_layout(
        &failure,
        source,
        "invalid_scope_layout.additional_closer_on_line",
        LayoutSite::nth(";", 1),
        LayoutSite::first(";"),
    );
    assert_eq!(
        ast_error_count(&failure),
        1,
        "a stacked closer after a legal closer must not also report a top-level stray `;`"
    );
}

/// A grouped `;` inside a match arm still reports the expression token at its own span.
///
/// WHY: the arm's closer is later and legal, so the grouped delimiter inside the call remains the
///      first structural error and must not become a scope-layout report.
#[test]
fn grouped_semicolon_in_a_match_arm_keeps_its_expression_diagnostic() {
    let source = "value = 1\nif value is:\n    1 => io.line(\"a\"; \"b\")\n    else => io.line(\"other\")\n;\n";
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

/// Rejected statement-match layouts: a stacked closer after the match and code after it.
#[test]
fn rejects_match_scope_layout_violations() {
    let rows = [
        (
            "Status :: Ready, Busy;\npick |status Status|:\n    if status is:\n        Ready => return\n        else => return\n    ;;\n;\n",
            "invalid_scope_layout.additional_closer_on_line",
            LayoutSite::nth(";", 2),
            LayoutSite::nth(";", 1),
        ),
        (
            "Status :: Ready, Busy;\npick |status Status|:\n    if status is:\n        Ready => return\n        else => return\n    ; next()\n;\n",
            "invalid_scope_layout.content_after_closer",
            LayoutSite::first("next"),
            LayoutSite::nth(";", 1),
        ),
    ];

    for (source, reason, primary, label) in rows {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_scope_layout(&failure, source, reason, primary, label);
    }
}

/// One final `;` closes the whole `if`/`else`, so a later-line `else` cannot reopen it.
///
/// WHY: the then body consumed the closer, which completed the `if`; the `else` then appears in the
///      enclosing body and keeps the existing else-outside-if diagnostic for both `if` forms.
#[test]
fn rejects_later_line_else_after_a_closed_then_body() {
    let sources = [
        "run |ready Bool| -> I32:\n    if ready:\n        return 1\n    ;\nelse\n    return 2\n;\n;\n",
        "recover |maybe I32?|:\n    if maybe is |value|:\n        io.line(\"present\")\n    ;\nelse\n    io.line(\"absent\")\n;\n;\n",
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

/// Rejected option-capture and value-producing block layouts.
///
/// WHAT: an option-capture branch closes like a statement `if`, and a value block ends with the
///       `;` that follows its `else` body, including at a bounded declaration initializer.
#[test]
fn rejects_option_capture_and_value_block_scope_layout_violations() {
    let rows = [
        (
            "recover |maybe I32?|:\n    if maybe is |value|: io.line(\"present\"); else io.line(\"absent\");\n;\n",
            "invalid_scope_layout.content_after_closer",
            LayoutSite::first("else"),
            LayoutSite::first(";"),
        ),
        (
            "choose |ready Bool| -> I32:\n    value = if ready: then 1; else then 2;\n    return value\n;\n",
            "invalid_scope_layout.content_after_closer",
            LayoutSite::first("else"),
            LayoutSite::first(";"),
        ),
        (
            "choose |ready Bool| -> I32:\n    value = if ready: then 1 else then 2; next()\n    return value\n;\n",
            "invalid_scope_layout.content_after_closer",
            LayoutSite::first("next"),
            LayoutSite::first(";"),
        ),
    ];

    for (source, reason, primary, label) in rows {
        let failure = parse_single_file_ast_diagnostic(source);
        assert_ast_scope_layout(&failure, source, reason, primary, label);
    }

    // A `;` that completes the value block's then branch leaves the written `else` outside it.
    let failure = parse_single_file_ast_diagnostic(
        "choose |ready Bool| -> I32:\n    value = if ready:\n        then 1\n    ;\n    else\n        then 2\n    ;\n    return value\n;\n",
    );
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0042",
        Some("invalid_control_flow_statement.value_if_missing_else"),
    );
}
