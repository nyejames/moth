//! Call argument shapes, access markers and retained parameter slots.
//! Whole-source probes here isolate exact operand spans and parser storage.
//! Executable receiver behaviour belongs in `tests/cases/`, including
//! `aggregate_parameter_projection_receivers_runtime`.

use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::call_argument::{
    CallAccessMode, CallArgument, CallPassingMode,
};
use crate::compiler_frontend::ast::expressions::call_validation::{
    CallArgumentResolutionContext, CallDiagnosticContext, CallDiagnosticName, ExpectedAccessMode,
    ExpectedParameterType, ParameterDefault, ParameterExpectation, resolve_call_arguments,
};
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::{
    ExpressionOperationView, OwnedExpr,
};
use crate::compiler_frontend::ast::templates::tir::TemplateIrStore;
use crate::compiler_frontend::ast::{
    AstTypeInterner, ContextKind, ScopeContext, TopLevelDeclarationTable,
};
use crate::compiler_frontend::compiler_messages::TypeMismatchContext;
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data::{
    InvalidCallShapeCode, InvalidCallShapeView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow::CompileTimeEvaluationErrorView;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::{
    InvalidExpressionView, UnexpectedTokenShape, UnexpectedTokenView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::TypeMismatchView;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::compiler_messages::{
    CompileTimeEvaluationErrorReason, DiagnosticBag, DiagnosticDraft, DiagnosticToken,
    InvalidExpressionReason,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::source::{ExtendedSpanBuilder, LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tests::parse_support::{
    assert_ast_diagnostic, ast_error_primary_span, ast_first_error_rendered_message,
    first_ast_error_view, parse_single_file_ast, parse_single_file_ast_diagnostic,
};
use crate::compiler_frontend::tokenizer::lexer::tokenize;
use crate::compiler_frontend::tokenizer::tokens::{TokenTag, TokenizerEntryMode};
use crate::compiler_frontend::type_coercion::compatibility::TypeCompatibilityCache;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

#[test]
fn choice_call_diagnostic_names_preserve_contextual_and_aliased_spelling() {
    let mut strings = StringTable::new();
    let variant = strings.intern("Ready");
    let alias = strings.intern("Local");
    for (choice_name, expected) in [(None, "::Ready"), (Some(alias), "Local::Ready")] {
        let name = CallDiagnosticName::ChoiceVariant {
            choice_name,
            variant_name: variant,
        };
        assert_eq!(name.rendered_callee_name(&strings), expected);
        let interned = name.diagnostic_callee_name(&mut strings);
        assert_eq!(strings.resolve(interned), expected);
    }
}

fn ast_const_payload_is_fixed_scalar(
    const_values: &crate::compiler_frontend::ast::const_values::store::ConstValueStore,
    id: crate::compiler_frontend::ast::const_values::store::ConstValueId,
    expected: FixedScalarValue,
) -> bool {
    matches!(const_values.payload(id), Some(crate::compiler_frontend::ast::const_values::store::ConstValuePayload::FixedScalar(value)) if *value == expected)
}

type OwnedTestArguments = (
    Vec<CallArgument<OwnedExpr>>,
    crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder,
    crate::compiler_frontend::ast::const_values::store::ConstValueStore,
    Rc<RefCell<TemplateIrStore>>,
);
fn parse_args(source: &str) -> Vec<CallArgument<OwnedExpr>> {
    parse_owned_args_with_syntax(
        source,
        &mut TypeEnvironment::new(),
        None,
        super::CallArgumentSyntax::Supported { callee_name: None },
    )
    .expect("call arguments should parse")
    .0
}
fn parse_args_with_syntax(
    source: &str,
    argument_syntax: super::CallArgumentSyntax,
) -> Result<Vec<CallArgument<OwnedExpr>>, ExpressionParseError> {
    parse_owned_args_with_syntax(source, &mut TypeEnvironment::new(), None, argument_syntax)
        .map(|owned| owned.0)
}
fn parse_owned_args_with_syntax(
    source: &str,
    type_environment: &mut TypeEnvironment,
    expectations: Option<&[ParameterExpectation]>,
    argument_syntax: super::CallArgumentSyntax,
) -> Result<OwnedTestArguments, ExpressionParseError> {
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = path_fork
        .try_intern_portable_path("@entry.moth", &mut string_table)
        .expect("test path fits");
    let tokens = tokenize(
        source,
        file_path,
        TokenizerEntryMode::SourceFile,
        &crate::compiler_frontend::style_directives::StyleDirectiveRegistry::built_ins(),
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    )
    .expect("tokenization should succeed");
    let range = tokens
        .tokens
        .full_range()
        .expect("test token stream must expose a checked full range");
    let mut token_stream = AstCursor::from_source_tokens(&tokens.tokens, range)
        .expect("test token stream must expose an AST cursor");

    while token_stream.current_tag() != TokenTag::OPEN_PARENTHESIS {
        token_stream.advance();
    }

    let context = ScopeContext::new_for_tests(
        ContextKind::Function,
        PathId::ROOT,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );

    let mut expression_builder =
        crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder::new()
            .unwrap();
    let mut const_values =
        crate::compiler_frontend::ast::const_values::store::ConstValueStore::default();
    let mut compatibility_cache = TypeCompatibilityCache::new();
    let mut type_interner = AstTypeInterner::new(type_environment, &mut compatibility_cache);
    super::parse_call_arguments_ready(
        &mut token_stream,
        &context,
        &mut type_interner,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        expectations,
        argument_syntax,
        &mut path_fork,
    )
    .map(|arguments| {
        (
            arguments,
            expression_builder,
            const_values,
            context.template_ir_store,
        )
    })
}

fn parse_args_with_parameter_names(
    source: &str,
    parameter_names: &[&str],
) -> Vec<CallArgument<OwnedExpr>> {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = path_fork
        .try_intern_portable_path("@entry.moth", &mut string_table)
        .expect("test path fits");
    let mut span_builder = ExtendedSpanBuilder::new();
    let tokens = tokenize(
        source,
        file_path,
        TokenizerEntryMode::SourceFile,
        &crate::compiler_frontend::style_directives::StyleDirectiveRegistry::built_ins(),
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    )
    .expect("tokenization should succeed");
    let range = tokens
        .tokens
        .full_range()
        .expect("test token stream must expose a checked full range");
    let mut token_stream = AstCursor::from_source_tokens(&tokens.tokens, range)
        .expect("test token stream must expose an AST cursor");

    while token_stream.current_tag() != TokenTag::OPEN_PARENTHESIS {
        token_stream.advance();
    }

    let context = ScopeContext::new_for_tests(
        ContextKind::Function,
        PathId::ROOT,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );

    let expectations = parameter_names
        .iter()
        .map(|name| ParameterExpectation {
            callback: None,
            name: Some(string_table.intern(name)),
            expected_type: ExpectedParameterType::UnknownExternal,
            access_mode: ExpectedAccessMode::Shared,
            default_value: None,
        })
        .collect::<Vec<_>>();

    let mut expression_builder =
        crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder::new()
            .unwrap();
    let mut const_values =
        crate::compiler_frontend::ast::const_values::store::ConstValueStore::default();
    let mut type_environment = TypeEnvironment::new();
    let mut compatibility_cache = TypeCompatibilityCache::new();
    let mut type_interner = AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);
    super::parse_call_arguments_ready(
        &mut token_stream,
        &context,
        &mut type_interner,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        Some(&expectations),
        super::CallArgumentSyntax::Supported { callee_name: None },
        &mut path_fork,
    )
    .expect("call arguments should parse")
}

/// Parses raw call arguments without parameter expectations for syntax-level tests.
///
/// WHAT: calls the production argument parser with no expectations so syntax-only tests are not
///       coupled to parameter counts or types.
/// WHY: keeping this local to the test module avoids a test-only production API while preserving
///      the exact behavior these syntax tests need.
fn parse_raw_call_args_for_test(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder,
    const_values: &mut crate::compiler_frontend::ast::const_values::store::ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<Vec<CallArgument<OwnedExpr>>, ExpressionParseError> {
    super::parse_call_arguments_ready(
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        None,
        super::CallArgumentSyntax::Supported { callee_name: None },
        path_fork,
    )
}

fn parse_args_diagnostic(source: &str) -> DiagnosticDraft {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = path_fork
        .try_intern_portable_path("@entry.moth", &mut string_table)
        .expect("test path fits");
    let mut span_builder = ExtendedSpanBuilder::new();
    let tokens = tokenize(
        source,
        file_path,
        TokenizerEntryMode::SourceFile,
        &crate::compiler_frontend::style_directives::StyleDirectiveRegistry::built_ins(),
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    )
    .expect("tokenization should succeed");
    let range = tokens
        .tokens
        .full_range()
        .expect("test token stream must expose a checked full range");
    let mut token_stream = AstCursor::from_source_tokens(&tokens.tokens, range)
        .expect("test token stream must expose an AST cursor");

    while token_stream.current_tag() != TokenTag::OPEN_PARENTHESIS {
        token_stream.advance();
    }

    let context = ScopeContext::new_for_tests(
        ContextKind::Function,
        PathId::ROOT,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );

    let mut expression_builder =
        crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder::new()
            .unwrap();
    let mut const_values =
        crate::compiler_frontend::ast::const_values::store::ConstValueStore::default();
    let mut type_environment = TypeEnvironment::new();
    let mut compatibility_cache = TypeCompatibilityCache::new();
    let mut type_interner = AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);
    let error = parse_raw_call_args_for_test(
        &mut token_stream,
        &context,
        &mut type_interner,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut path_fork,
    )
    .expect_err("call arguments should fail");
    match error {
        ExpressionParseError::Diagnostic(diagnostic)
        | ExpressionParseError::NonConstantReferenceInConstant(diagnostic) => diagnostic,
        ExpressionParseError::Infrastructure(error) => {
            panic!("expected user diagnostic, found infrastructure error: {error:?}")
        }
        ExpressionParseError::Diagnostics(batch) => {
            panic!("expected one authored diagnostic, got {batch:?}")
        }
        error @ (ExpressionParseError::NumericDeferral(_)
        | ExpressionParseError::DirectiveOperand(_)) => {
            panic!("expected user diagnostic, found incomplete expression: {error:?}")
        }
    }
}

// ── Parser-level tests (syntax-only call arguments) ──────────────────────────

#[test]
fn parses_positional_and_named_call_arguments_with_equals_syntax() {
    let args = parse_args("sum(1, b = 2)");

    assert_eq!(args.len(), 2);
    assert!(args[0].target_param.is_none());
    assert_eq!(args[0].access_mode, CallAccessMode::Shared);
    assert!(args[1].target_param.is_some());
}

#[test]
fn parses_named_mutable_argument_on_value_side() {
    let args = parse_args("take(value = ~1)");

    assert_eq!(args.len(), 1);
    assert!(args[0].target_param.is_some());
    assert_eq!(args[0].access_mode, CallAccessMode::Mutable);
}

#[test]
fn call_argument_spans_keep_named_target_value_and_marker_distinct() {
    // `parameter = ~value` must keep the named-target token, the value expression and the
    // authored `~` marker at three distinct source spans so diagnostics can label the source the
    // author must change. The value here is a literal, not a binding.
    let args = parse_args("take(value = ~1)");

    assert_eq!(args.len(), 1);
    let argument = &args[0];
    assert_eq!(argument.access_mode, CallAccessMode::Mutable);

    let target_span = argument
        .target_span
        .expect("named argument should carry a target span");
    let marker_span = argument
        .marker_span
        .expect("authored ~ should carry a marker span");

    assert_ne!(argument.span, Some(target_span));
    assert_ne!(argument.span, Some(marker_span));
    assert_ne!(Some(target_span), Some(marker_span));
}

#[test]
fn call_argument_marker_span_is_absent_without_authored_tilde() {
    let args = parse_args("take(value = 1)");

    assert_eq!(args.len(), 1);
    assert_eq!(args[0].access_mode, CallAccessMode::Shared);
    assert!(
        args[0].marker_span.is_none(),
        "absent ~ must not synthesize a marker span",
    );
}

#[test]
fn parses_all_named_arguments() {
    let args = parse_args("sum(a = 1, b = 2)");

    assert_eq!(args.len(), 2);
    assert!(args[0].target_param.is_some());
    assert!(args[1].target_param.is_some());
}

#[test]
fn parses_mixed_positional_then_named() {
    let args = parse_args("sum(1, b = 2, c = 3)");

    assert_eq!(args.len(), 3);
    assert!(args[0].target_param.is_none());
    assert!(args[1].target_param.is_some());
    assert!(args[2].target_param.is_some());
}

#[test]
fn named_only_syntax_keeps_labels_without_signature_slots() {
    let args = parse_args_with_syntax(
        "record(first = 1, second = 2)",
        super::CallArgumentSyntax::AnonymousConstRecord,
    )
    .expect("named-only arguments should parse");

    assert_eq!(args.len(), 2);
    assert!(args.iter().all(|argument| argument.target_param.is_some()));
    assert!(
        args.iter()
            .all(|argument| argument.parameter_slot.is_none()),
        "named-only values must not fabricate declaration-order slots",
    );
}

#[test]
fn named_only_syntax_rejects_positional_arguments() {
    let error =
        parse_args_with_syntax("record(1)", super::CallArgumentSyntax::AnonymousConstRecord)
            .expect_err("named-only arguments must reject positional values");

    let ExpressionParseError::Diagnostic(diagnostic) = error else {
        panic!("expected a user diagnostic for positional named-only input");
    };
    let compact = compact_bag_for_test(DiagnosticBag::from(diagnostic), None);
    let diagnostic = compact.first().expect("the diagnostic is retained");
    let facts = diagnostic
        .family_view::<InvalidExpressionView>()
        .expect("the diagnostic is an invalid expression");
    assert_eq!(
        facts.reason,
        InvalidExpressionReason::AnonymousRecordFieldNotNamed
    );
}

#[test]
fn positional_only_without_signature_rejects_named_arguments() {
    let error = parse_args_with_syntax(
        "host_call(name = 1)",
        super::CallArgumentSyntax::UnsupportedCall { callee_name: None },
    )
    .expect_err("positional-only receivers must reject named arguments without a signature");

    let ExpressionParseError::Diagnostic(diagnostic) = error else {
        panic!("expected a user diagnostic for a named positional-only argument");
    };
    let compact = compact_bag_for_test(DiagnosticBag::from(diagnostic), None);
    let diagnostic = compact.first().expect("the diagnostic is retained");
    let facts = diagnostic
        .family_view::<InvalidCallShapeView>()
        .expect("the diagnostic is an invalid call shape");
    assert_eq!(
        facts.reason,
        InvalidCallShapeCode::NamedArgumentsNotSupported
    );
}

#[test]
fn anonymous_const_record_arguments_reuse_expression_const_classification() {
    for source in ["record(value = 1 + 2)", "record(value = [1 -> 2])"] {
        let args = parse_args_with_syntax(source, super::CallArgumentSyntax::AnonymousConstRecord)
            .expect("constant arguments should parse");

        assert_eq!(args.len(), 1);
        assert!(args[0].target_param.is_some());
        assert!(args[0].parameter_slot.is_none());
    }
}

#[test]
fn anonymous_const_record_arguments_reject_non_constant_values() {
    let error = parse_args_with_syntax(
        "record(value = [1, 2].length())",
        super::CallArgumentSyntax::AnonymousConstRecord,
    )
    .expect_err("const-required arguments must reject runtime operations");

    let ExpressionParseError::Diagnostic(diagnostic) = error else {
        panic!("expected a user diagnostic for a non-constant argument");
    };
    let compact = compact_bag_for_test(DiagnosticBag::from(diagnostic), None);
    let diagnostic = compact.first().expect("the diagnostic is retained");
    let facts = diagnostic
        .family_view::<CompileTimeEvaluationErrorView>()
        .expect("the diagnostic is a compile-time evaluation failure");
    assert_eq!(
        facts.reason,
        CompileTimeEvaluationErrorReason::ConstantInitializerNotFoldable
    );
}

#[test]
fn ordinary_staged_arguments_execute_in_authored_order_before_parameter_delivery() {
    let header =
        "divide #{n I32 -> I32: return 6 // n}\noverflow #{n I32 -> I32: return 2147483647 + n}\n";
    let free = "take {a I32, b I32 -> I32: return a - b}\n";
    let method = "Item = (x I32)\ntake {this Item, a I32, b I32 -> I32: return this.x + a - b}\n";
    for (owner, call, reason, marker) in [
        (
            free,
            "result = take(b = overflow(1), a = divide(0))",
            "integer_overflow",
            "+",
        ),
        (
            method,
            "result = Item(1).take(b = overflow(1), a = divide(0))",
            "integer_overflow",
            "+",
        ),
        (
            method,
            "result = Item(divide(0)).take(b = overflow(1), a = divide(2))",
            "divide_by_zero",
            "//",
        ),
        (
            free,
            "read {-> I32:\n amount = 2\n return take(b = divide(0), a = amount + overflow(1)) }",
            "divide_by_zero",
            "//",
        ),
    ] {
        let source = format!("{header}{owner}{call}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0053",
            Some(&format!("compile_time_evaluation_error.{reason}")),
        );
        let span = ast_error_primary_span(diagnostic)
            .unwrap()
            .local()
            .inline_range()
            .unwrap();
        assert_eq!(
            &source[span.start() as usize..span.end() as usize],
            marker,
            "{source}"
        );
    }
    let source =
        format!("{header}{method}result = Item(divide(1)).take(b = divide(3), a = divide(2))\n");
    let (ast, _, _) = parse_single_file_ast(&source);
    assert_eq!(ast.const_values.execution_meter().borrow().entered_calls, 3);
}

#[test]
fn retains_parser_selected_parameter_slots_for_named_and_positional_arguments() {
    let args = parse_args_with_parameter_names("call(1, c = 3, b = 2)", &["a", "b", "c"]);

    assert_eq!(args.len(), 3);
    assert_eq!(args[0].parameter_slot.map(|slot| slot.index()), Some(0));
    assert_eq!(args[1].parameter_slot.map(|slot| slot.index()), Some(2));
    assert_eq!(args[2].parameter_slot.map(|slot| slot.index()), Some(1));
}

#[test]
fn final_validation_consumes_retained_slots_for_defaults_and_access_policy() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let file_path = path_fork
        .try_intern_portable_path("@entry.moth", &mut string_table)
        .expect("test path fits");
    let mut span_builder = ExtendedSpanBuilder::new();
    let tokens = tokenize(
        "call(1, third = 3)",
        file_path,
        TokenizerEntryMode::SourceFile,
        &crate::compiler_frontend::style_directives::StyleDirectiveRegistry::built_ins(),
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    )
    .expect("tokenization should succeed");
    let range = tokens
        .tokens
        .full_range()
        .expect("test token stream must expose a checked full range");
    let mut token_stream = AstCursor::from_source_tokens(&tokens.tokens, range)
        .expect("test token stream must expose an AST cursor");

    while token_stream.current_tag() != TokenTag::OPEN_PARENTHESIS {
        token_stream.advance();
    }

    let context = ScopeContext::new_for_tests(
        ContextKind::Function,
        PathId::ROOT,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );

    let mut expression_builder =
        crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder::new()
            .unwrap();
    let mut const_values =
        crate::compiler_frontend::ast::const_values::store::ConstValueStore::default();
    let mut type_environment = TypeEnvironment::new();
    let i32_type_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let expectations = [
        ParameterExpectation {
            callback: None,
            name: Some(string_table.intern("first")),
            expected_type: ExpectedParameterType::Known(i32_type_id),
            access_mode: ExpectedAccessMode::Mutable,
            default_value: None,
        },
        ParameterExpectation {
            callback: None,
            name: Some(string_table.intern("second")),
            expected_type: ExpectedParameterType::Known(i32_type_id),
            access_mode: ExpectedAccessMode::Shared,
            default_value: Some(ParameterDefault::Folded(const_values.insert_resolved(i32_type_id, crate::compiler_frontend::ast::const_values::store::ConstValuePayload::FixedScalar(
                FixedScalarValue::signed(FixedScalar::I32, 2).expect("2 is an I32 value"),
            ), None).expect("fixture default"))),
        },
        ParameterExpectation {
            callback: None,
            name: Some(string_table.intern("third")),
            expected_type: ExpectedParameterType::Known(i32_type_id),
            access_mode: ExpectedAccessMode::Shared,
            default_value: None,
        },
    ];

    let mut compatibility_cache = TypeCompatibilityCache::new();
    let mut type_interner = AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);
    let arguments = super::parse_call_arguments_ready(
        &mut token_stream,
        &context,
        &mut type_interner,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        Some(&expectations),
        super::CallArgumentSyntax::Supported { callee_name: None },
        &mut path_fork,
    )
    .expect("call arguments should parse");

    let span = arguments[0].span;
    let type_check_context = type_interner.type_check_context();
    let resolved = resolve_call_arguments(
        CallDiagnosticContext::function(CallDiagnosticName::Borrowed("call")),
        arguments,
        &expectations,
        span,
        CallArgumentResolutionContext {
            expression_builder: &mut expression_builder,
            const_values: &mut const_values,
            string_table: &mut string_table,
            type_environment: type_check_context.type_environment,
            compatibility_cache: type_check_context.compatibility_cache,
            path_fork: &path_fork,
        },
    )
    .unwrap_or_else(|_| panic!("retained slots should resolve without rerouting"));

    assert!(matches!(
        expression_builder.view_owned(resolved[0].value).expect("owned argument").operation(),
        ExpressionOperationView::Constant(id)
            if ast_const_payload_is_fixed_scalar(&const_values, id, FixedScalarValue::signed(FixedScalar::I32, 1).expect("1 is an I32 value"))
    ));
    assert!(matches!(
        expression_builder.view_owned(resolved[1].value).expect("owned argument").operation(),
        ExpressionOperationView::Constant(id)
            if ast_const_payload_is_fixed_scalar(&const_values, id, FixedScalarValue::signed(FixedScalar::I32, 2).expect("2 is an I32 value"))
    ));
    assert!(matches!(
        expression_builder.view_owned(resolved[2].value).expect("owned argument").operation(),
        ExpressionOperationView::Constant(id)
            if ast_const_payload_is_fixed_scalar(&const_values, id, FixedScalarValue::signed(FixedScalar::I32, 3).expect("3 is an I32 value"))
    ));
    assert_eq!(resolved[0].passing_mode, CallPassingMode::FreshMutableValue);
}

#[test]
fn optional_call_context_is_limited_to_bare_none_arguments() {
    let _ = parse_single_file_ast(
        "consume {first String?, second String? :\n    io.line(\"ok\")\n}\n\nconsume(\n    none\n    ,\n    none\n)\n",
    );

    let failure = parse_single_file_ast_diagnostic(
        "consume {message String? :\n    io.line(\"ok\")\n}\n\nmaybe Bool? = none\nconsume(none is maybe)\n",
    );
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    let facts = diagnostic
        .family_view::<TypeMismatchView>()
        .expect("function-argument type mismatch should retain typed facts");
    assert_eq!(facts.context, TypeMismatchContext::FunctionArgument);
}

#[test]
fn flat_bracket_arguments_do_not_allocate_template_nodes_or_slot_plans() {
    let mut types = TypeEnvironment::new();
    let sequence = types.intern_collection(builtin_type_ids::BOOL, None);
    let map = types.intern_map(
        builtin_type_ids::fixed_scalar(FixedScalar::I32),
        builtin_type_ids::BOOL,
    );
    let destinations = [sequence, map, sequence, map];
    let expectations = destinations.map(|ty| ParameterExpectation {
        callback: None,
        name: None,
        expected_type: ExpectedParameterType::Known(ty),
        access_mode: ExpectedAccessMode::Shared,
        default_value: None,
    });
    let (arguments, builder, _, store) = parse_owned_args_with_syntax(
        "take([true, false], [1 -> true], [], [->])",
        &mut types,
        Some(&expectations),
        super::CallArgumentSyntax::Supported { callee_name: None },
    )
    .expect("ordinary list and map arguments");
    assert_eq!(arguments.len(), destinations.len());
    for (argument, ty) in arguments.iter().zip(destinations) {
        assert_eq!(
            builder.view_owned(argument.value).unwrap().success_types(),
            &[ty]
        );
    }
    let mut store = store.borrow_mut();
    assert_eq!(store.node_count(), 0);
    assert_eq!(
        store.reserve_slot_plan().index(),
        0,
        "the first slot plan is still available"
    );
}

#[test]
fn empty_argument_syntax_cannot_switch_container_kinds() {
    for (receiver, argument) in [("[String -> I32]", "[]"), ("[I32]", "[->]")] {
        let source = format!("take {{items {receiver}:}}\ntake({argument})\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0002", None);
        let span = ast_error_primary_span(diagnostic).expect("empty literal");
        assert_eq!(
            span.local().inline_range().unwrap().start() as usize,
            source.rfind(argument).unwrap()
        );
    }
}

#[test]
fn argument_shape_does_not_type_independent_bracket_operands() {
    for argument in [
        "(([])).length()",
        "([] is none)",
        "[]\n    is \"a\"",
        "\"a\" is ([])",
        "cast []",
    ] {
        let source = format!("take {{items String:}}\ntake({argument})\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0002", None);
        let span = ast_error_primary_span(diagnostic).expect("untyped empty literal");
        let range = span.local().inline_range().expect("short argument");
        assert_eq!(
            range.start() as usize,
            source.find("[]").unwrap(),
            "{argument}"
        );
    }
}

#[test]
fn whole_numeric_call_arguments_use_f64_parameter_destinations() {
    let expectation = [ParameterExpectation {
        callback: None,
        name: None,
        expected_type: ExpectedParameterType::Known(builtin_type_ids::fixed_scalar(
            FixedScalar::F64,
        )),
        access_mode: ExpectedAccessMode::Shared,
        default_value: None,
    }];
    let (arguments, expression_builder, const_values, _) = parse_owned_args_with_syntax(
        "identity(18_446_744_073_709_551_615)",
        &mut TypeEnvironment::new(),
        Some(&expectation),
        super::CallArgumentSyntax::Supported { callee_name: None },
    )
    .expect("an F64 parameter should receive an out-of-I32-range whole literal");
    let expected = FixedScalarValue::binary_float(FixedScalar::F64, 18_446_744_073_709_551_615_f64)
        .expect("exact F64 identity");
    assert_eq!(
        expression_builder
            .view_owned(arguments[0].value)
            .expect("owned argument")
            .require_single(
                crate::compiler_frontend::compiler_messages::ValueReceiverContext::FunctionArgument
            )
            .expect("single value"),
        builtin_type_ids::fixed_scalar(FixedScalar::F64)
    );
    assert!(
        matches!(
            expression_builder.view_owned(arguments[0].value).expect("owned argument").operation(),
            ExpressionOperationView::Constant(id)
            if ast_const_payload_is_fixed_scalar(&const_values, id, expected)
        ),
        "expected the call argument to retain exact F64 identity"
    );
}

#[test]
fn generic_call_diagnostic_retains_exact_multibyte_callee_span() {
    let function_name = "f".repeat(1024);
    let declarations = "T = {}\n";
    let source = format!(
        "{declarations}{function_name} {{  -> [T]:\n    return []\n}}\n\nprefix = \"é\"\nvalue = {function_name}()\n"
    );
    let failure = parse_single_file_ast_diagnostic(&source);
    let call_start = source
        .rfind(&format!("{function_name}()"))
        .expect("the generic call should be present") as u32;
    let mut span_builder = ExtendedSpanBuilder::new();
    // The declaration's long name occupies the first extended row in the tokenizer.
    let _declaration_span = LocalSpan::exact(
        declarations.len() as u32,
        function_name.len() as u32,
        &mut span_builder,
    )
    .unwrap();
    let call_span = LocalSpan::exact(call_start, function_name.len() as u32, &mut span_builder)
        .expect("the callee should fit the extended span table");

    assert_eq!(span_builder.len(), 2);
    assert_eq!(
        ast_error_primary_span(first_ast_error_view(&failure)),
        Some(SourceSpan::new(SourceId::COMPILATION_ROOT, call_span))
    );
}

#[test]
fn rejects_mutable_marker_on_named_argument_target() {
    let failure = parse_single_file_ast_diagnostic(
        r#"
take {value ~I32 :
}

value ~= 1
take(~value = value)
"#,
    );
    assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0002", None);
}

#[test]
fn grouped_semicolon_keeps_its_expression_diagnostic_before_scope_layout() {
    // Stage 2 leaves the grouped `;` to the expression parser, which can name the token inside
    // the parentheses. The trailing `next` must not become a scope-layout error first.
    let source = "take {value I32 :\n}\n\nrun { :\n    if true { take(1; 2) } next\n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0002", None);
    let semicolon_start = source.find("1; 2").expect("grouped semicolon") as u32 + 1;
    let semicolon_span = LocalSpan::exact(semicolon_start, 1, &mut ExtendedSpanBuilder::new())
        .expect("the semicolon span should fit inline");

    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(SourceSpan::new(SourceId::COMPILATION_ROOT, semicolon_span))
    );
}

#[test]
fn named_argument_position_rejects_doubled_equals_as_comparison() {
    let source = "\
take {value I32 :
}
take(value == 1)
";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0031",
        Some("common_syntax_mistake.equality_operator"),
    );
    let operator_start = source.find("==").expect("operator should be present") as u32;
    let operator_span = LocalSpan::exact(operator_start, 2, &mut ExtendedSpanBuilder::new())
        .expect("the operator span should fit inline");

    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(SourceSpan::new(SourceId::COMPILATION_ROOT, operator_span))
    );
}

#[test]
fn parenthesized_equality_is_not_an_anonymous_record() {
    let source = "left = 1\nright = 2\nvalue = (left == right)\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0031",
        Some("common_syntax_mistake.equality_operator"),
    );
    let operator_start = source.find("==").expect("operator should be present") as u32;
    let operator_span = LocalSpan::exact(operator_start, 2, &mut ExtendedSpanBuilder::new())
        .expect("the operator span should fit inline");

    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(SourceSpan::new(SourceId::COMPILATION_ROOT, operator_span))
    );
}

#[test]
fn const_record_equality_is_not_a_named_field() {
    let source = "left #= 1\nvalue #= (left == 2)\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0031",
        Some("common_syntax_mistake.equality_operator"),
    );
}

#[test]
fn rejects_tilde_on_left_side_of_named_arg() {
    // ~name = value is explicitly rejected at the parse level before signature binding.
    let diagnostic = parse_args_diagnostic("take(~value = 1)");

    let compact = compact_bag_for_test(DiagnosticBag::from(diagnostic), None);
    let diagnostic = compact.first().expect("the diagnostic is retained");
    assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0002");
    let facts = diagnostic
        .family_view::<UnexpectedTokenView>()
        .expect("the diagnostic is unexpected-token");
    assert!(matches!(
        facts.shape,
        UnexpectedTokenShape::Token(found)
            if found == DiagnosticToken::from_static_tag(TokenTag::MUTABLE)
    ));
}

// ── Source-span diagnostics for mutable-access call shape ───────────────────

#[test]
fn mutable_marker_on_immutable_argument_uses_authored_marker_span() {
    let source = r#"
mutate {value ~I32 :
    ~value = 5
}

x = 1
mutate(~x)
"#;
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0054",
        Some("invalid_call_shape.mutable_access_on_immutable_place"),
    );
    let marker_start = source.rfind("~x").unwrap() as u32;
    let marker_span = LocalSpan::exact(marker_start, 1, &mut ExtendedSpanBuilder::new()).unwrap();
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(SourceSpan::new(SourceId::COMPILATION_ROOT, marker_span))
    );
}

#[test]
fn explicit_generic_call_type_arguments_reject_text_alias_at_its_name() {
    let source = "T = {}\nduplicate {item T -> T: return item}\n\
                  value = duplicate(\"Moth\" String)\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0057",
        Some("invalid_generic_instantiation.explicit_call_type_arguments_unsupported"),
    );
    let type_start = source.find("String").unwrap() as u32;
    let type_span = LocalSpan::exact(type_start, 6, &mut ExtendedSpanBuilder::new()).unwrap();
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(SourceSpan::new(SourceId::COMPILATION_ROOT, type_span))
    );
}

#[test]
fn mutable_marker_on_fresh_value_uses_authored_marker_span() {
    for argument in ["~12", "~copy source"] {
        let source =
            format!("mutate {{value ~I32 :\n    ~value = 5\n}}\nsource ~= 1\nmutate({argument})\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0054",
            Some("invalid_call_shape.mutable_access_on_non_place"),
        );
        let marker_start = source.rfind(argument).unwrap() as u32;
        let marker_span =
            LocalSpan::exact(marker_start, 1, &mut ExtendedSpanBuilder::new()).unwrap();
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(SourceSpan::new(SourceId::COMPILATION_ROOT, marker_span))
        );
    }
}

#[test]
fn unmarked_immutable_argument_uses_value_expression_span() {
    let source = r#"
mutate {value ~I32 :
    ~value = 5
}

x = 1
mutate(x)
"#;
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0054",
        Some("invalid_call_shape.immutable_place_mutable_access_required"),
    );
    let value_start = source.rfind("mutate(x)").unwrap() as u32 + "mutate(".len() as u32;
    let value_span = LocalSpan::exact(value_start, 1, &mut ExtendedSpanBuilder::new()).unwrap();
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(SourceSpan::new(SourceId::COMPILATION_ROOT, value_span))
    );
}

#[test]
fn projected_immutable_argument_keeps_root_and_generic_repair() {
    for (argument, reason) in [
        (
            "box.value",
            "invalid_call_shape.immutable_place_mutable_access_required",
        ),
        (
            "~box.value",
            "invalid_call_shape.mutable_access_on_immutable_place",
        ),
    ] {
        let source = format!(
            "Box = (\n    value I32,\n)\n\nmutate {{value ~I32 :\n    ~value = 5\n}}\n\nbox = Box(1)\nmutate({argument})\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_ast_diagnostic(&failure, "MOTH-RULE-0054", Some(reason));
        let message = ast_first_error_rendered_message(&failure);
        assert!(message.contains("`box` is immutable"), "{message}");
        assert!(
            message.contains("pass the existing argument with `~`"),
            "{message}"
        );
        assert!(!message.contains("`~box`"), "{message}");
    }
}

#[test]
fn projected_mutable_receiver_missing_marker_uses_generic_repair() {
    let source = "Counter = (\n    value I32,\n)\n\nHolder = (\n    counter Counter,\n)\n\nreset {this ~Counter :\n    ~this.value = 0\n}\n\nholder ~= Holder(Counter(1))\nholder.counter.reset()\n";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0047",
        Some("invalid_receiver_call.mutable_receiver_missing_marker"),
    );
    let message = ast_first_error_rendered_message(&failure);
    assert!(
        message.contains("Prefix the receiver with `~`."),
        "{message}"
    );
    assert!(!message.contains("`~holder.reset(...)`"), "{message}");
    assert!(!message.contains("for example"), "{message}");
}

#[test]
fn mutable_marker_on_shared_parameter_is_rejected_at_authored_marker() {
    let source = r#"
inspect {value I32 :
}

x ~= 1
inspect(~x)
"#;
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0054",
        Some("invalid_call_shape.mutable_access_not_allowed"),
    );
    let marker_start = source.rfind("~x").unwrap() as u32;
    let marker_span = LocalSpan::exact(marker_start, 1, &mut ExtendedSpanBuilder::new()).unwrap();
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(SourceSpan::new(SourceId::COMPILATION_ROOT, marker_span))
    );
}

#[test]
fn extra_positional_argument_on_struct_constructor_uses_shared_binder() {
    let source = r#"
Point = (
    x I32,
    y I32,
)

value = Point(1, 2, 3)
"#;
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0054",
        Some("invalid_call_shape.extra_positional_argument"),
    );
    let extra_start = source.rfind('3').expect("extra argument") as u32;
    let extra_span = LocalSpan::exact(extra_start, 1, &mut ExtendedSpanBuilder::new()).unwrap();
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(SourceSpan::new(SourceId::COMPILATION_ROOT, extra_span))
    );
    let message = ast_first_error_rendered_message(&failure);
    assert!(
        message.contains("has 3 positional arguments, but accepts 2"),
        "{message}"
    );
}

#[test]
fn extra_positional_argument_on_choice_constructor_uses_shared_binder() {
    let source = r#"
Status = (:Ready, Failed = ( message String ))

value = Status::Failed("a", "b")
"#;
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0054",
        Some("invalid_call_shape.extra_positional_argument"),
    );
    let extra_start = source.rfind("\"b\"").expect("extra argument") as u32;
    let extra_span = LocalSpan::exact(extra_start, 3, &mut ExtendedSpanBuilder::new()).unwrap();
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(SourceSpan::new(SourceId::COMPILATION_ROOT, extra_span))
    );
    let message = ast_first_error_rendered_message(&failure);
    assert!(
        message.contains("has 2 positional arguments, but accepts 1"),
        "{message}"
    );
}

#[test]
fn extra_positional_argument_counts_all_remaining_positionals() {
    let source = r#"
add {left I32, right I32  -> I32:
    return left + right
}

value = add(1, 2, 3, 4)
"#;
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0054",
        Some("invalid_call_shape.extra_positional_argument"),
    );
    let extra_start = source.rfind('3').expect("first extra argument") as u32;
    let extra_span = LocalSpan::exact(extra_start, 1, &mut ExtendedSpanBuilder::new()).unwrap();
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(SourceSpan::new(SourceId::COMPILATION_ROOT, extra_span))
    );
    let message = ast_first_error_rendered_message(&failure);
    assert!(
        message.contains("has 4 positional arguments, but accepts 2"),
        "{message}"
    );
}

#[test]
fn extra_positional_argument_count_skips_nested_commas_and_stops_at_named_arguments() {
    let cases = [
        ("add(1, 2, add(3, 4), [5, 6])", 4),
        ("add(1, 2, [: one, two], \"x, y\", [1, 2])", 5),
        ("add(1, 2, 3, right = 4)", 3),
    ];
    for (call, expected_count) in cases {
        let source = format!(
            "add {{left I32, right I32  -> I32:\n    return left + right\n}}\n\nvalue = {call}\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0054",
            Some("invalid_call_shape.extra_positional_argument"),
        );
        let message = ast_first_error_rendered_message(&failure);
        assert!(
            message.contains(&format!(
                "has {expected_count} positional arguments, but accepts 2"
            )),
            "{call}: {message}"
        );
    }
}

#[test]
fn extra_positional_argument_on_zero_parameter_function_uses_singular_wording() {
    let source = r#"
empty { :
}

value = empty(1)
"#;
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0054",
        Some("invalid_call_shape.extra_positional_argument"),
    );
    let message = ast_first_error_rendered_message(&failure);
    assert!(
        message.contains("has 1 positional argument, but accepts 0"),
        "{message}"
    );
}
