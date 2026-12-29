//! Fallible-handling parsing and validation regression tests.
//!
//! WHAT: exercises shared fallible-handling helpers across call/expression paths.
//! WHY: fallible handling spans dense syntax plus control-flow constraints, so focused tests prevent
//! parser and validation drift during refactors.

use crate::compiler_frontend::ast::ast_nodes::NodeKind;
use crate::compiler_frontend::ast::const_values::{ConstValuePayload, ConstValueStore};
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::expression::{
    FallibleExpressionHandling, FallibleHandling,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExpressionOperationView,
};
use crate::compiler_frontend::ast::generic_functions::numeric_origins::GenericErrorReturn;
use crate::compiler_frontend::ast::module_ast::scope_context::{
    EnclosingCallableContract, EnclosingCallableOwner,
};
use crate::compiler_frontend::ast::statements::fallible_handling::catch_handler::{
    CatchFallibleHandlerSite, FallibleSuccessContract, parse_catch_handler,
};
use crate::compiler_frontend::ast::statements::value_production::types::ValueBlock;
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::{ContextKind, ScopeContext, TopLevelDeclarationTable};
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    calls_data::InvalidReturnShapeView, choices_control_flow::InvalidFallibleHandlingView,
    types_borrows_targets::TypeMismatchView,
};
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, InvalidAssignmentTargetReason, InvalidFallibleHandlingReason,
    SourceScopeConstruct, TypeMismatchContext,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::source::test_support::TestSourceContext;
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::tests::ast_fixture_support::{
    function_body_by_name, start_function_body,
};
use crate::compiler_frontend::tests::parse_support::{
    LayoutSite, assert_ast_diagnostic, assert_ast_unclosed_source_scope, ast_error_primary_span,
    ast_first_error_type_display, parse_single_file_ast, parse_single_file_ast_diagnostic,
};
use crate::compiler_frontend::tokenizer::tokens::{TokenTag, TokenizerEntryMode};
use crate::compiler_frontend::type_coercion::compatibility::TypeCompatibilityCache;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};
use std::rc::Rc;
use std::sync::Arc;

#[test]
fn optional_propagation_call_argument_preserves_unwrapped_receiving_type() {
    let (ast, paths, strings) = parse_single_file_ast(
        "identity {text String  -> String:\n    return text\n}\nreceive {value String?  -> String?:\n    return identity(value?)\n}\n",
    );
    let body = function_body_by_name(&ast, &paths, &strings, "receive");
    let NodeKind::Return(values) = &body[0].kind else {
        panic!("expected optional return");
    };
    assert_eq!(values.len(), 1);
    let returned = ast.expressions.view(values[0]).unwrap();
    let optional_type = returned.value_type_id().unwrap();
    assert_eq!(
        ast.type_environment.option_inner_type(optional_type),
        Some(builtin_type_ids::STRING)
    );
    let call_value = match returned.operation() {
        ExpressionOperationView::Coerce { value, .. } => value,
        _ => returned,
    };
    assert_eq!(call_value.success_types(), &[builtin_type_ids::STRING]);
    let ExpressionOperationView::Call(call) = call_value.operation() else {
        panic!("expected typed source-call consumer");
    };
    assert_eq!(call.arguments().len(), 1);
    let argument = call.arguments().iter().next().unwrap();
    assert_eq!(argument.metadata().parameter_slot, Some(0));
    let propagated = argument.value();
    assert_eq!(propagated.success_types(), &[builtin_type_ids::STRING]);
    assert_eq!(propagated.error_type(), None);
    let ExpressionOperationView::PropagateOption { value } = propagated.operation() else {
        panic!("expected argument's optional exit before its consumer call");
    };
    assert_eq!(value.success_types(), &[optional_type]);
    assert!(matches!(
        value.operation(),
        ExpressionOperationView::Reference(_)
    ));
}

#[test]
fn optional_propagation_context_reasons_retain_authored_operator_span() {
    let cases = [
        (
            "receive {value String  -> String?:\n    return value?\n}\n",
            InvalidFallibleHandlingReason::NotOptionExpression,
        ),
        (
            "receive {value String?  -> String:\n    return value?\n}\n",
            InvalidFallibleHandlingReason::FunctionHasNoOptionalReturn,
        ),
        (
            "find {  -> String?:\n    return \"Priya\"\n}\nfind()?\n",
            InvalidFallibleHandlingReason::FunctionHasNoOptionalReturn,
        ),
        (
            "receive {value String? :\n    io.line(value?)\n}\n",
            InvalidFallibleHandlingReason::FunctionHasNoOptionalReturn,
        ),
        (
            "receive {value String?  -> String?, I32:\n    name = value?\n    return name, 1\n}\n",
            InvalidFallibleHandlingReason::FunctionHasMultipleSuccessReturns { count: 2 },
        ),
        (
            "receive {value String?  -> I32?:\n    name = value?\n    return 1\n}\n",
            InvalidFallibleHandlingReason::OptionPropagationReturnTypeMismatch,
        ),
    ];
    for (source, expected_reason) in cases {
        let failure = parse_single_file_ast_diagnostic(source);
        let diagnostic = assert_ast_diagnostic(
            &failure,
            "MOTH-RULE-0051",
            Some(invalid_fallible_reason_key(&expected_reason)),
        );
        if let InvalidFallibleHandlingReason::FunctionHasMultipleSuccessReturns { count } =
            expected_reason
        {
            let handling = diagnostic
                .family_view::<InvalidFallibleHandlingView>()
                .expect("optional propagation retains its typed failure facts");
            assert_eq!(handling.count, Some(count));
        }
        assert_postfix_span(source, '?', ast_error_primary_span(diagnostic));
    }
}

#[test]
fn error_propagation_without_error_slot_retains_authored_operator_span() {
    let source = "produce {  -> I32, Error!:\n    return! Error(\"failed\")\n}\nreceive {  -> I32:\n    return produce()!\n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0051",
        Some("invalid_fallible_handling.function_has_no_error_slot"),
    );
    assert_postfix_span(source, '!', ast_error_primary_span(diagnostic));
}

#[test]
fn error_propagation_incompatible_entry_retains_error_types_and_operator_span() {
    let source = "produce {  -> I32, String!:\n    return! \"failed\"\n}\nvalue = produce()!\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0051",
        Some("invalid_fallible_handling.entry_has_incompatible_error"),
    );
    let handling = diagnostic
        .family_view::<InvalidFallibleHandlingView>()
        .expect("the first error is invalid fallible handling");
    let produced_type = handling
        .first_error_type
        .expect("the produced error type is retained");
    let entry_type = handling
        .second_error_type
        .expect("the entry error type is retained");
    assert_eq!(
        ast_first_error_type_display(&failure, produced_type),
        "String"
    );
    assert_eq!(ast_first_error_type_display(&failure, entry_type), "Error");
    assert_postfix_span(source, '!', ast_error_primary_span(diagnostic));
}

#[test]
fn error_propagation_return_mismatch_retains_error_types_and_operator_span() {
    let source = "produce {  -> I32, String!:\n    return! \"failed\"\n}\nreceive {  -> I32, Error!:\n    return produce()!\n}\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    let mismatch = diagnostic
        .family_view::<TypeMismatchView>()
        .expect("the first error is a type mismatch");
    assert_eq!(mismatch.context, TypeMismatchContext::ErrorReturn);
    assert_eq!(
        ast_first_error_type_display(&failure, mismatch.expected),
        "Error"
    );
    assert_eq!(
        ast_first_error_type_display(&failure, mismatch.found),
        "String"
    );
    assert_postfix_span(source, '!', ast_error_primary_span(diagnostic));
}

fn assert_postfix_span(
    source: &str,
    operator: char,
    actual: Option<crate::compiler_frontend::source::SourceSpan>,
) {
    use crate::compiler_frontend::source::{ExtendedSpanBuilder, LocalSpan, SourceId, SourceSpan};
    let start = source.rfind(operator).expect("authored postfix operator");
    let local = LocalSpan::exact(start as u32, 1, &mut ExtendedSpanBuilder::new()).unwrap();
    assert_eq!(
        actual,
        Some(SourceSpan::new(SourceId::COMPILATION_ROOT, local))
    );
}

// --------------------------
//  Catch handler with fallback
// --------------------------

#[test]
fn parses_catch_handler_with_fallback() {
    let (ast, path_fork, string_table) = parse_single_file_ast(
        "can_error {value String  -> String, Error!:\n    return! Error(\"boom\")\n}\n\nrecover {value String  -> String:\n    output = can_error(value) catch |err| {\n        io.line([: [err.message]])\n        then \"fallback\"\n    }\n    return output\n}\n",
    );

    let body = function_body_by_name(&ast, &path_fork, &string_table, "recover");
    let NodeKind::VariableDeclaration(output_decl) = &body[0].kind else {
        panic!("expected declaration statement in recover()")
    };

    let ExpressionOperationView::ValueBlock(block) = ast
        .expressions
        .view(
            output_decl
                .value
                .initializer()
                .expect("fixture initializer"),
        )
        .unwrap()
        .operation()
    else {
        panic!("expected catch value block in recover declaration")
    };
    let ValueBlock::Catch(value_catch) = block else {
        panic!("expected catch value block")
    };
    let ExpressionOperationView::Call(call) = ast
        .expressions
        .view(value_catch.handled_value)
        .unwrap()
        .operation()
    else {
        panic!("expected handled call expression in catch value block")
    };
    assert!(matches!(
        call.handling().unwrap().handling,
        FallibleExpressionHandling::Recover
    ));
    assert_eq!(
        ast.expressions
            .view(value_catch.handled_value)
            .unwrap()
            .success_types()
            .len(),
        1
    );
    let FallibleHandling::Handler {
        body: handler_body, ..
    } = &value_catch.handler
    else {
        panic!("expected catch handler handling")
    };

    assert_eq!(handler_body.len(), 2);
    assert!(matches!(handler_body[1].kind, NodeKind::ThenValue(_)));
}

#[test]
fn parses_catch_handler_fallback_that_reads_error_binding() {
    let (ast, path_fork, string_table) = parse_single_file_ast(
        "can_error {value String  -> String, Error!:\n    return! Error(\"boom\")\n}\n\nrecover {value String  -> String:\n    output = can_error(value) catch |err| {\n        io.line([: [err.code]])\n        then err.message\n    }\n    return output\n}\n",
    );

    let body = function_body_by_name(&ast, &path_fork, &string_table, "recover");
    let NodeKind::VariableDeclaration(output_decl) = &body[0].kind else {
        panic!("expected declaration statement in recover()")
    };

    let ExpressionOperationView::ValueBlock(block) = ast
        .expressions
        .view(
            output_decl
                .value
                .initializer()
                .expect("fixture initializer"),
        )
        .unwrap()
        .operation()
    else {
        panic!("expected catch value block in recover declaration")
    };
    let ValueBlock::Catch(value_catch) = block else {
        panic!("expected catch value block")
    };
    let ExpressionOperationView::Call(call) = ast
        .expressions
        .view(value_catch.handled_value)
        .unwrap()
        .operation()
    else {
        panic!("expected handled call expression in catch value block")
    };
    assert!(matches!(
        call.handling().unwrap().handling,
        FallibleExpressionHandling::Recover
    ));
    let FallibleHandling::Handler { body, .. } = &value_catch.handler else {
        panic!("expected catch handler handling")
    };

    assert!(matches!(
        body.last().map(|node| &node.kind),
        Some(NodeKind::ThenValue(_))
    ));
}

#[test]
fn preserves_u32_peer_and_fallback_literal_types_in_expression_catch() {
    let (ast, path_fork, string_table) = parse_single_file_ast(
        "increment {code U32  -> U32:\n    return code + 1\n}\n\
         recover {code U32  -> U32:\n    return code + 1 catch then 0\n}\n",
    );
    let body = function_body_by_name(&ast, &path_fork, &string_table, "recover");
    let NodeKind::Return(values) = &body[0].kind else {
        panic!("expected recovered return");
    };
    let u32_type_id = builtin_type_ids::fixed_scalar(FixedScalar::U32);
    assert_eq!(
        ast.expressions
            .view(values[0])
            .unwrap()
            .value_type_id()
            .unwrap(),
        u32_type_id
    );
    let ExpressionOperationView::ValueBlock(block) =
        ast.expressions.view(values[0]).unwrap().operation()
    else {
        panic!("expected expression catch");
    };
    let ValueBlock::Catch(catch) = block else {
        panic!("expected catch value block");
    };
    assert_eq!(
        ast.expressions
            .view(catch.handled_value)
            .unwrap()
            .value_type_id()
            .unwrap(),
        u32_type_id
    );
    let FallibleHandling::Handler { body, .. } = &catch.handler else {
        panic!("expected recovery handler");
    };
    let NodeKind::ThenValue(fallback) = &body[0].kind else {
        panic!("expected literal fallback");
    };
    assert_eq!(
        ast.expressions
            .view(fallback.expressions[0])
            .unwrap()
            .value_type_id()
            .unwrap(),
        u32_type_id
    );
}

#[test]
fn parses_inline_catch_fallback_as_value_block() {
    let (ast, path_fork, string_table) = parse_single_file_ast(
        "can_error {  -> I32, Error!:\n    return! Error(\"boom\")\n}\n\nrecover {  -> I32:\n    value = can_error() catch then 0\n    return value\n}\n",
    );

    let body = function_body_by_name(&ast, &path_fork, &string_table, "recover");
    let NodeKind::VariableDeclaration(value_decl) = &body[0].kind else {
        panic!("expected declaration statement in recover()")
    };

    let ExpressionOperationView::ValueBlock(block) = ast
        .expressions
        .view(value_decl.value.initializer().expect("fixture initializer"))
        .unwrap()
        .operation()
    else {
        panic!("expected inline catch to parse as a value block")
    };
    let ValueBlock::Catch(value_catch) = block else {
        panic!("expected catch value block")
    };
    let ExpressionOperationView::Call(call) = ast
        .expressions
        .view(value_catch.handled_value)
        .unwrap()
        .operation()
    else {
        panic!("expected handled call expression in catch value block")
    };
    assert!(matches!(
        call.handling().unwrap().handling,
        FallibleExpressionHandling::Recover
    ));
    let FallibleHandling::Handler { body, .. } = &value_catch.handler else {
        panic!("expected catch handler handling")
    };

    assert_eq!(body.len(), 1);
    assert!(matches!(body[0].kind, NodeKind::ThenValue(_)));
}

#[test]
fn parses_inline_catch_fallback_that_reads_error_binding() {
    let (ast, path_fork, string_table) = parse_single_file_ast(
        "can_error {value String  -> String, Error!:\n    return! Error(\"boom\")\n}\n\nrecover {value String  -> String:\n    output = can_error(value) catch |err| then err.message\n    return output\n}\n",
    );

    let body = function_body_by_name(&ast, &path_fork, &string_table, "recover");
    let NodeKind::VariableDeclaration(output_decl) = &body[0].kind else {
        panic!("expected declaration statement in recover()")
    };

    let ExpressionOperationView::ValueBlock(block) = ast
        .expressions
        .view(
            output_decl
                .value
                .initializer()
                .expect("fixture initializer"),
        )
        .unwrap()
        .operation()
    else {
        panic!("expected inline catch to parse as a value block")
    };
    let ValueBlock::Catch(value_catch) = block else {
        panic!("expected catch value block")
    };
    let ExpressionOperationView::Call(call) = ast
        .expressions
        .view(value_catch.handled_value)
        .unwrap()
        .operation()
    else {
        panic!("expected handled call expression in catch value block")
    };
    assert!(matches!(
        call.handling().unwrap().handling,
        FallibleExpressionHandling::Recover
    ));
    let FallibleHandling::Handler { body, error, .. } = &value_catch.handler else {
        panic!("expected catch handler handling")
    };

    assert!(error.is_some());
    assert_eq!(body.len(), 1);
    assert!(matches!(body[0].kind, NodeKind::ThenValue(_)));
}

#[test]
fn catch_binding_rejects_invalid_names() {
    for name in ["BadError", "_error"] {
        let source = format!(
            "load {{ -> I32, Error!:\n    return 1\n}}\nrecover {{ -> I32:\n    return load() catch |{name}| {{ then 2 }}\n}}\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0021", None);
        assert_eq!(
            ast_error_primary_span(diagnostic),
            Some(LayoutSite::first(name).span_in(&source))
        );
    }
}

#[test]
fn catch_body_warnings_require_a_warning_sink() {
    let (expression_catch_ast, _, _) = parse_single_file_ast(
        "can_error {  -> I32, Error!:\n    return 1\n}\n\nrecover {  -> I32:\n    return can_error() catch {\n        if 'x' {\n            case 'x': io.line(\"first\")\n            case 'x': io.line(\"duplicate\")\n            else: io.line(\"other\")\n        }\n        then 2\n    }\n}\n",
    );
    assert!(
        !expression_catch_ast
            .warnings
            .iter()
            .any(|warning| warning.code() == "MOTH-RULE-0022"),
        "expression catch without a warning sink must drop handler-body warnings"
    );

    let sink_warning_codes = catch_handler_warning_codes();
    assert_eq!(
        sink_warning_codes,
        ["MOTH-RULE-0022"],
        "handler-body warnings must reach the supplied sink"
    );
}

fn catch_handler_warning_codes() -> Vec<&'static str> {
    let source = "|error| {\n    if 'x' {\n        case 'x': return 0\n        case 'x': return 1\n        else: return 2\n    }\n}";
    let mut path_fork = PathInternerFork::empty();
    let mut source_context = TestSourceContext::new("@entry.moth");
    let style_directives = StyleDirectiveRegistry::built_ins();
    let lexed = source_context
        .tokenize(
            source,
            &mut path_fork,
            &style_directives,
            TokenizerEntryMode::SourceFile,
        )
        .expect("catch warning test source should tokenize");
    let owner = lexed.tokens;
    let range = owner
        .full_range()
        .expect("catch warning test tokens should have a full range");
    let mut token_stream =
        AstCursor::from_source_tokens(&owner, range).expect("catch warning cursor should build");
    while !token_stream.is_at_end()
        && token_stream.current_tag() != TokenTag::TYPE_PARAMETER_BRACKET
    {
        token_stream.advance();
    }
    let mut string_table = {
        let (string_table, _) = source_context.preparation_parts();
        std::mem::take(string_table)
    };
    let mut context = ScopeContext::new_for_tests(
        ContextKind::Function,
        PathId::ROOT,
        Rc::new(TopLevelDeclarationTable::new(vec![], &path_fork)),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );
    context.enclosing_callable = Some(Rc::new(EnclosingCallableContract {
        owner: EnclosingCallableOwner::Function,
        success_types: vec![builtin_type_ids::fixed_scalar(FixedScalar::I32)],
        authored_success_slot_count: 1,
        error_type: None,
    }));
    let success_types = [builtin_type_ids::fixed_scalar(FixedScalar::I32)];
    let site = CatchFallibleHandlerSite {
        success_contract: FallibleSuccessContract::Known(&success_types),
        error_return: GenericErrorReturn::Concrete(success_types[0]),
        value_required: true,
        value_required_span: None,
    };
    let mut type_environment = TypeEnvironment::new();
    let mut compatibility_cache = TypeCompatibilityCache::new();
    let mut type_interner = AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);
    let mut expression_builder =
        AstExpressionBuilder::new().expect("expression builder should initialize");
    let mut const_values = ConstValueStore::default();
    let mut warning_sink = DiagnosticBag::new();
    let warnings = Some(&mut warning_sink);

    parse_catch_handler(
        &mut token_stream,
        context,
        &mut type_interner,
        &mut expression_builder,
        &mut const_values,
        site,
        warnings,
        &mut string_table,
        &mut path_fork,
    )
    .expect("catch warning test body should parse");

    warning_sink
        .into_diagnostics()
        .into_iter()
        .map(|warning| warning.code())
        .collect()
}

// --------------------------
//  Catch handler without fallback (terminating body)
// --------------------------

#[test]
fn parses_catch_handler_without_fallback_when_handler_guarantees_return() {
    let (ast, path_fork, string_table) = parse_single_file_ast(
        "can_error {value String  -> String, Error!:\n    return! Error(\"boom\")\n}\n\nrecover {value String  -> String:\n    output = can_error(value) catch |err| { return \"recovered\" }\n    return output\n}\n",
    );

    let body = function_body_by_name(&ast, &path_fork, &string_table, "recover");
    let NodeKind::VariableDeclaration(output_decl) = &body[0].kind else {
        panic!("expected declaration statement in recover()")
    };

    let ExpressionOperationView::ValueBlock(block) = ast
        .expressions
        .view(
            output_decl
                .value
                .initializer()
                .expect("fixture initializer"),
        )
        .unwrap()
        .operation()
    else {
        panic!("expected catch value block in recover declaration")
    };
    let ValueBlock::Catch(value_catch) = block else {
        panic!("expected catch value block")
    };
    let ExpressionOperationView::Call(call) = ast
        .expressions
        .view(value_catch.handled_value)
        .unwrap()
        .operation()
    else {
        panic!("expected handled call expression in catch value block")
    };
    assert!(matches!(
        call.handling().unwrap().handling,
        FallibleExpressionHandling::Recover
    ));
    let FallibleHandling::Handler {
        body: handler_body, ..
    } = &value_catch.handler
    else {
        panic!("expected catch handler handling")
    };

    assert!(matches!(handler_body[0].kind, NodeKind::Return(_)));
}

#[test]
fn parses_catch_handler_without_fallback_when_handler_ends_with_assert_false() {
    let (ast, path_fork, string_table) = parse_single_file_ast(
        "can_error {value String  -> String, Error!:\n    return! Error(\"boom\")\n}\n\nrecover {value String  -> String:\n    output = can_error(value) catch |err| {\n        io.line([: [err.message]])\n        assert(false, \"unreachable error path\")\n    }\n    return output\n}\n",
    );

    let body = function_body_by_name(&ast, &path_fork, &string_table, "recover");
    let NodeKind::VariableDeclaration(output_decl) = &body[0].kind else {
        panic!("expected declaration statement in recover()")
    };

    let ExpressionOperationView::ValueBlock(block) = ast
        .expressions
        .view(
            output_decl
                .value
                .initializer()
                .expect("fixture initializer"),
        )
        .unwrap()
        .operation()
    else {
        panic!("expected catch value block in recover declaration")
    };
    let ValueBlock::Catch(value_catch) = block else {
        panic!("expected catch value block")
    };
    let ExpressionOperationView::Call(call) = ast
        .expressions
        .view(value_catch.handled_value)
        .unwrap()
        .operation()
    else {
        panic!("expected handled call expression in catch value block")
    };
    assert!(matches!(
        call.handling().unwrap().handling,
        FallibleExpressionHandling::Recover
    ));
    let FallibleHandling::Handler {
        body: handler_body, ..
    } = &value_catch.handler
    else {
        panic!("expected catch handler handling")
    };

    assert_eq!(handler_body.len(), 2);
    assert!(matches!(handler_body[1].kind, NodeKind::Assert { .. }));
}

#[test]
fn parses_catch_handler_without_fallback_when_handler_ends_with_assert_false_no_binding() {
    let (ast, path_fork, string_table) = parse_single_file_ast(
        "can_error {value String  -> String, Error!:\n    return! Error(\"boom\")\n}\n\nrecover {value String  -> String:\n    output = can_error(value) catch { assert(false, \"unreachable error path\") }\n    return output\n}\n",
    );

    let body = function_body_by_name(&ast, &path_fork, &string_table, "recover");
    let NodeKind::VariableDeclaration(output_decl) = &body[0].kind else {
        panic!("expected declaration statement in recover()")
    };

    let ExpressionOperationView::ValueBlock(block) = ast
        .expressions
        .view(
            output_decl
                .value
                .initializer()
                .expect("fixture initializer"),
        )
        .unwrap()
        .operation()
    else {
        panic!("expected catch value block in recover declaration")
    };
    let ValueBlock::Catch(value_catch) = block else {
        panic!("expected catch value block")
    };
    let ExpressionOperationView::Call(call) = ast
        .expressions
        .view(value_catch.handled_value)
        .unwrap()
        .operation()
    else {
        panic!("expected handled call expression in catch value block")
    };
    assert!(matches!(
        call.handling().unwrap().handling,
        FallibleExpressionHandling::Recover
    ));
    let FallibleHandling::Handler {
        body: handler_body, ..
    } = &value_catch.handler
    else {
        panic!("expected catch handler handling")
    };

    assert_eq!(handler_body.len(), 1);
    assert!(matches!(handler_body[0].kind, NodeKind::Assert { .. }));
}

// --------------------------
//  Catch handler fallthrough rejection
// --------------------------

#[test]
fn rejects_catch_handler_without_fallback_when_handler_can_fall_through() {
    assert_invalid_fallible_handling(
        "can_error {value String  -> String, Error!:\n    return! Error(\"boom\")\n}\n\nrecover {value String, route Bool  -> String:\n    return can_error(value) catch |err| {\n        if route {\n            io.line([: [err.message]])\n        else:\n            io.line([: [err.code]])\n        }\n    }\n}\n",
        InvalidFallibleHandlingReason::CatchHandlerCanFallThrough,
    );
}

#[test]
fn accepts_catch_handler_ending_in_loop_exit_inside_loop() {
    for exit in ["break", "continue"] {
        let source = format!(
            "can_error {{  -> I32, Error!:\n    return! Error(\"boom\")\n}}\n\nrecover {{keep_going Bool  -> I32:\n    loop keep_going {{\n        output = can_error() catch {{ {exit} }}\n        return output\n    }}\n    return 0\n}}\n"
        );
        let (ast, path_fork, string_table) = parse_single_file_ast(&source);
        let body = function_body_by_name(&ast, &path_fork, &string_table, "recover");
        assert!(
            matches!(body[0].kind, NodeKind::WhileLoop(..)),
            "the accepted value-required catch handler stays inside its loop"
        );
    }
}

#[test]
fn rejects_catch_handler_whose_nested_loop_consumes_its_break() {
    assert_invalid_fallible_handling(
        "can_error {  -> I32, Error!:\n    return! Error(\"boom\")\n}\n\nrecover {keep_going Bool  -> I32:\n    loop keep_going {\n        output = can_error() catch {\n            loop { break }\n        }\n        return output\n    }\n    return 0\n}\n",
        InvalidFallibleHandlingReason::CatchHandlerCanFallThrough,
    );
}

#[test]
fn rejects_catch_handler_if_without_else_even_when_then_branch_returns() {
    assert_invalid_fallible_handling(
        "can_error {value String  -> String, Error!:\n    return! Error(\"boom\")\n}\n\nrecover {value String, route Bool  -> String:\n    return can_error(value) catch {\n        if route { return \"fallback\" }\n    }\n}\n",
        InvalidFallibleHandlingReason::CatchHandlerCanFallThrough,
    );
}

#[test]
fn accepts_catch_handler_with_mixed_produce_and_return_paths() {
    let (ast, path_fork, string_table) = parse_single_file_ast(
        "can_error {value String  -> String, Error!:\n    return! Error(\"boom\")\n}\n\nrecover {value String, route Bool  -> String:\n    return can_error(value) catch |err| {\n        if route {\n            then \"fallback\"\n        else:\n            return \"returned\"\n        }\n    }\n}\n",
    );
    let body = function_body_by_name(&ast, &path_fork, &string_table, "recover");
    assert!(
        matches!(body[0].kind, NodeKind::Return(_)),
        "mixed produce/terminate catch handlers must parse as a value-producing return"
    );
}

#[test]
fn rejects_assignment_target_read_inside_catch_fallback() {
    assert_invalid_assignment_target(
        "can_error {  -> I32, Error!:\n    return 1\n}\n\nrecover {  -> I32:\n    value ~= 0\n    ~value = can_error() catch { then value }\n    return value\n}\n",
        InvalidAssignmentTargetReason::UnavailableInCatchRecovery,
    );
}

#[test]
fn rejects_assignment_target_read_inside_inline_catch_fallback() {
    assert_invalid_assignment_target(
        "can_error {  -> I32, Error!:\n    return 1\n}\n\nrecover {  -> I32:\n    value ~= 0\n    ~value = can_error() catch then value\n    return value\n}\n",
        InvalidAssignmentTargetReason::UnavailableInCatchRecovery,
    );
}

#[test]
fn rejects_assignment_target_mutation_inside_catch_handler() {
    assert_invalid_assignment_target(
        "can_error {  -> I32, Error!:\n    return 1\n}\n\nrecover {  -> I32:\n    value ~= 0\n    ~value = can_error() catch |err| {\n        ~value = 2\n        then 0\n    }\n    return value\n}\n",
        InvalidAssignmentTargetReason::UnavailableInCatchRecovery,
    );
}

#[test]
fn rejects_multiline_inline_catch_fallback_value() {
    assert_invalid_fallible_handling(
        "can_error {  -> I32, Error!:\n    return 1\n}\n\nrecover {  -> I32:\n    value = can_error() catch then\n        0\n    return value\n}\n",
        InvalidFallibleHandlingReason::InlineCatchMultiline,
    );
}

#[test]
fn rejects_bound_inline_catch_with_line_break_before_then() {
    assert_invalid_fallible_handling(
        "can_error {  -> I32, Error!:\n    return 1\n}\n\nrecover {  -> I32:\n    value = can_error() catch |err|\n        then err.code\n    return value\n}\n",
        InvalidFallibleHandlingReason::InlineCatchMultiline,
    );
}

#[test]
fn rejects_unbound_inline_catch_then_at_eof() {
    // A missing inline catch fallback at a real EOF boundary must report the shared
    // missing-value reason at the boundary, not the multiline recovery reason.
    let source = "can_error {  -> I32, Error!:\n    return 1\n}\n\nvalue = can_error() catch then";
    let diagnostic = parse_single_file_ast_diagnostic(source);

    assert_ast_diagnostic(
        &diagnostic,
        "MOTH-RULE-0051",
        Some("invalid_fallible_handling.then_requires_values"),
    );
}

#[test]
fn rejects_bound_inline_catch_then_at_eof() {
    // The bound `catch |err| then` form reaches the same boundary routing through its
    // own binding-parse path and must report the same missing-value reason at the EOF
    // boundary.
    let source =
        "can_error {  -> I32, Error!:\n    return 1\n}\n\nvalue = can_error() catch |err| then";
    let diagnostic = parse_single_file_ast_diagnostic(source);

    assert_ast_diagnostic(
        &diagnostic,
        "MOTH-RULE-0051",
        Some("invalid_fallible_handling.then_requires_values"),
    );
}

#[test]
fn rejects_string_literal_as_catch_handler_binding() {
    assert_invalid_fallible_handling(
        "can_error {  -> I32, Error!:\n    return 1\n}\n\nrecover {  -> I32:\n    value = can_error() catch |\"oops\"| { then 0 }\n    return value\n}\n",
        InvalidFallibleHandlingReason::ExpectedCatchHandlerIdentifier,
    );
}

// --------------------------
//  Fallback arity validation
// --------------------------

#[test]
fn rejects_fallback_arity_mismatch_for_multi_value_success_returns() {
    let diagnostic = parse_single_file_ast_diagnostic(
        "pair_error {value String  -> String, I32, Error!:\n    return! Error(\"boom\")\n}\n\nrecover {value String  -> String, I32:\n    first, count = pair_error(value) catch { then \"fallback\", 0, 1 }\n    return first, count\n}\n",
    );

    assert_ast_diagnostic(
        &diagnostic,
        "MOTH-RULE-0055",
        Some("invalid_return_shape.too_many_return_values"),
    );
}

#[test]
fn rejects_fallback_type_mismatch_before_hir_lowering() {
    let failure = parse_single_file_ast_diagnostic(
        "can_error {  -> I32, Error!:\n    return 1\n}\n\nrecover {  -> I32:\n    return can_error() catch { then \"fallback\" }\n}\n",
    );
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    let mismatch = diagnostic
        .family_view::<TypeMismatchView>()
        .expect("the first error is a type mismatch");
    assert_eq!(mismatch.context, TypeMismatchContext::CatchRecovery);
}

#[test]
fn rejects_fallback_too_few_values_for_multi_success() {
    let failure = parse_single_file_ast_diagnostic(
        "pair_error {value String  -> String, I32, Error!:\n    return! Error(\"boom\")\n}\n\nrecover {value String  -> String, I32:\n    first, count = pair_error(value) catch { then \"fallback\" }\n    return first, count\n}\n",
    );
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0055",
        Some("invalid_return_shape.too_few_return_values"),
    );
    let shape = diagnostic
        .family_view::<InvalidReturnShapeView>()
        .expect("the first error is an invalid return shape");
    assert_eq!(shape.expected_count, Some(2));
    assert_eq!(shape.provided_count, Some(1));
}

#[test]
fn rejects_fallback_too_many_values_for_single_success() {
    let failure = parse_single_file_ast_diagnostic(
        "can_error {  -> I32, Error!:\n    return 1\n}\n\nrecover {  -> I32:\n    return can_error() catch { then 0, 1 }\n}\n",
    );
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0055",
        Some("invalid_return_shape.too_many_return_values"),
    );
    let shape = diagnostic
        .family_view::<InvalidReturnShapeView>()
        .expect("the first error is an invalid return shape");
    assert_eq!(shape.expected_count, Some(1));
}

#[test]
fn rejects_fallback_statement_after_then_multiline() {
    // A bare literal after `then` is still not a valid statement, even though
    // ordinary statements after `then` are parsed as unreachable handler tails.
    let diagnostic = parse_single_file_ast_diagnostic(
        "can_error {  -> I32, Error!:\n    return 1\n}\n\nrecover {  -> I32:\n    return can_error() catch {\n        then 0\n        1\n    }\n}\n",
    );

    assert_ast_diagnostic(&diagnostic, "MOTH-SYNTAX-0002", None);
}

#[test]
fn accepts_then_none_for_optional_success() {
    let (ast, path_fork, string_table) = parse_single_file_ast(
        "find_name {  -> String?, Error!:\n    return! Error(\"boom\")\n}\n\nrecover {  -> String?:\n    return find_name() catch { then none }\n}\n",
    );

    let body = function_body_by_name(&ast, &path_fork, &string_table, "recover");
    let NodeKind::Return(return_values) = &body[0].kind else {
        panic!("expected return statement in recover()")
    };

    assert!(matches!(
        ast.expressions.view(return_values[0]).unwrap().operation(),
        ExpressionOperationView::ValueBlock(_)
    ));
}

#[test]
fn accepts_then_string_for_optional_success() {
    let (ast, path_fork, string_table) = parse_single_file_ast(
        "find_name {  -> String?, Error!:\n    return! Error(\"boom\")\n}\n\nrecover {  -> String?:\n    return find_name() catch { then \"fallback\" }\n}\n",
    );

    let body = function_body_by_name(&ast, &path_fork, &string_table, "recover");
    let NodeKind::Return(return_values) = &body[0].kind else {
        panic!("expected return statement in recover()")
    };

    assert!(matches!(
        ast.expressions.view(return_values[0]).unwrap().operation(),
        ExpressionOperationView::ValueBlock(_)
    ));
}

#[test]
fn rejects_empty_catch_on_success_producing_call_without_then() {
    assert_invalid_fallible_handling(
        "can_error {  -> I32, Error!:\n    return 1\n}\n\nrecover {  -> I32:\n    return can_error() catch {}\n}\n",
        InvalidFallibleHandlingReason::CatchHandlerCanFallThrough,
    );
}

#[test]
fn accepts_empty_catch_on_zero_success_statement() {
    let (ast, path_fork, string_table) = parse_single_file_ast(
        "fail {  -> Error!:\n    return! Error(\"boom\")\n}\n\nrecover {: fail() catch {} }\n",
    );

    let body = function_body_by_name(&ast, &path_fork, &string_table, "recover");
    let NodeKind::ExpressionStatement(expression) = &body[0].kind else {
        panic!("expected expression statement in recover()")
    };

    let ExpressionOperationView::ValueBlock(block) =
        ast.expressions.view(*expression).unwrap().operation()
    else {
        panic!("expected zero-success catch statement to parse as a catch value block");
    };
    let ValueBlock::Catch(value_catch) = block else {
        panic!("expected catch value block");
    };
    assert!(
        ast.expressions
            .view(*expression)
            .unwrap()
            .success_types()
            .is_empty()
    );
    assert!(
        ast.expressions
            .view(value_catch.handled_value)
            .unwrap()
            .success_types()
            .is_empty()
    );
    assert_eq!(
        ast.expressions.view(*expression).unwrap().error_type(),
        None
    );
    assert!(matches!(
        ast.expressions.view(value_catch.handled_value).unwrap().operation(),
        ExpressionOperationView::Call(call) if matches!(call.handling().unwrap().handling, FallibleExpressionHandling::Recover)
    ));
}

#[test]
fn accepts_nested_postfix_propagation_in_fallback() {
    let (ast, path_fork, string_table) = parse_single_file_ast(
        "inner {  -> I32, Error!:\n    return 1\n}\n\nouter {  -> I32, Error!:\n    return 2\n}\n\nrecover {  -> I32, Error!:\n    return outer() catch { then inner()! }\n}\n",
    );

    let body = function_body_by_name(&ast, &path_fork, &string_table, "recover");
    let NodeKind::Return(return_values) = &body[0].kind else {
        panic!("expected return statement in recover()")
    };

    assert!(matches!(
        ast.expressions.view(return_values[0]).unwrap().operation(),
        ExpressionOperationView::ValueBlock(_)
    ));
}

#[test]
fn nested_catches_preserve_whole_expression_and_outer_arm_ownership() {
    let (ast, paths, strings) = parse_single_file_ast(
        r#"
can_error { number I32 -> I32, Error!:
    return! Error("boom")
}

recover { attempt I32 -> I32:
    if attempt {
        case 0:
            return can_error(attempt) + attempt catch |outer_error| {
                next = can_error(attempt) catch |inner_error| { then 5 }
                { then next }
            }
        case -1:
            return 7
        else:
            return 8
    }
}
"#,
    );
    let body = function_body_by_name(&ast, &paths, &strings, "recover");
    let NodeKind::Match { arms, default, .. } = &body[0].kind else {
        panic!("expected the subject match");
    };
    let [first, second] = arms.as_slice() else {
        panic!("the catch must leave both outer cases intact");
    };
    assert!(matches!(second.body[0].kind, NodeKind::Return(_)));
    assert!(matches!(
        default.as_deref(),
        Some([node]) if matches!(node.kind, NodeKind::Return(_))
    ));

    let NodeKind::Return(values) = &first.body[0].kind else {
        panic!("expected the first case's recovered return");
    };
    let ExpressionOperationView::ValueBlock(ValueBlock::Catch(outer_catch)) =
        ast.expressions.view(values[0]).unwrap().operation()
    else {
        panic!("expected a catch around the complete sum");
    };
    assert!(matches!(
        ast.expressions
            .view(outer_catch.handled_value)
            .unwrap()
            .operation(),
        ExpressionOperationView::NumericBinary { .. }
    ));
    let FallibleHandling::Handler { body, .. } = &outer_catch.handler else {
        panic!("expected the outer handler");
    };
    let [binding, scope] = body.as_slice() else {
        panic!("expected the inner recovery followed by the outer fallback");
    };
    let NodeKind::VariableDeclaration(binding) = &binding.kind else {
        panic!("expected a declaration for the inner recovery");
    };
    assert!(matches!(
        ast.expressions
            .view(binding.value.initializer().unwrap())
            .unwrap()
            .operation(),
        ExpressionOperationView::ValueBlock(ValueBlock::Catch(_))
    ));
    assert!(matches!(
        &scope.kind,
        NodeKind::LexicalScope { body, .. } if matches!(body[0].kind, NodeKind::ThenValue(_))
    ));
}

#[test]
fn accepts_statement_after_then_as_unreachable_handler_tail() {
    parse_single_file_ast(
        "can_error {  -> I32, Error!:\n    return 1\n}\n\nrecover {  -> I32:\n    return can_error() catch {\n        then 0\n        io.line([: [\"late\"]])\n    }\n}\n",
    );
}

// --------------------------
//  Boundary-only catch placement
// --------------------------

#[test]
fn rejects_catch_inside_function_call_argument() {
    assert_invalid_fallible_handling(
        "can_error {value String  -> String, Error!:\n    return value\n}\n\nrender {value String  -> String:\n    return value\n}\n\nrecover {  -> String:\n    return render(can_error(\"x\") catch { then \"fallback\" })\n}\n",
        InvalidFallibleHandlingReason::CatchOutsideBoundary,
    );
}

#[test]
fn rejects_catch_inside_parenthesized_arithmetic_expression() {
    assert_invalid_fallible_handling(
        "can_error {  -> I32, Error!:\n    return 1\n}\n\nrecover {  -> I32:\n    value = 1 + (can_error() catch { then 0 })\n    return value\n}\n",
        InvalidFallibleHandlingReason::CatchOutsideBoundary,
    );
}

#[test]
fn rejects_catch_inside_parenthesized_field_access_base() {
    assert_invalid_fallible_handling(
        "User = (\n    name String,\n)\n\nload_user {  -> User, Error!:\n    return User(\"Ana\")\n}\n\nrecover {  -> String:\n    default_user = User(\"fallback\")\n    return (load_user() catch { then default_user }).name\n}\n",
        InvalidFallibleHandlingReason::CatchOutsideBoundary,
    );
}

#[test]
fn rejects_catch_inside_collection_literal_item() {
    assert_invalid_fallible_handling(
        "can_error {  -> I32, Error!:\n    return 1\n}\n\nrecover {  -> [I32]:\n    return [can_error() catch { then 0 }]\n}\n",
        InvalidFallibleHandlingReason::CatchOutsideBoundary,
    );
}

#[test]
fn rejects_catch_inside_if_condition() {
    assert_invalid_fallible_handling(
        "can_error {  -> Bool, Error!:\n    return true\n}\n\nrecover {  -> String:\n    if can_error() catch { then false } {\n        return \"yes\"\n    else:\n        return \"no\"\n    }\n}\n",
        InvalidFallibleHandlingReason::CatchOutsideBoundary,
    );
}

#[test]
fn rejects_catch_inside_loop_condition() {
    assert_invalid_fallible_handling(
        "can_error {  -> Bool, Error!:\n    return false\n}\n\nrecover {  -> I32:\n    count ~= 0\n    loop can_error() catch { then false } {\n        ~count = count + 1\n    }\n    return count\n}\n",
        InvalidFallibleHandlingReason::CatchOutsideBoundary,
    );
}

#[test]
fn rejects_catch_inside_range_loop_bound() {
    assert_invalid_fallible_handling(
        "can_error {  -> I32, Error!:\n    return 3\n}\n\nrecover {  -> I32:\n    count ~= 0\n    loop 0 to can_error() catch { then 3 } |value| {\n        ~count = count + value\n    }\n    return count\n}\n",
        InvalidFallibleHandlingReason::CatchOutsideBoundary,
    );
}

#[test]
fn rejects_catch_inside_collection_loop_source() {
    assert_invalid_fallible_handling(
        "can_error {  -> [I32], Error!:\n    return [1, 2]\n}\n\nrecover {  -> I32:\n    count ~= 0\n    loop can_error() catch { then [0] } |value| {\n        ~count = count + value\n    }\n    return count\n}\n",
        InvalidFallibleHandlingReason::CatchOutsideBoundary,
    );
}

#[test]
fn rejects_catch_inside_template_interpolation() {
    assert_invalid_fallible_handling(
        "can_error {  -> String, Error!:\n    return \"ok\"\n}\n\nrecover {  -> String:\n    return [:value=[can_error() catch { then \"fallback\" }]]\n}\n",
        InvalidFallibleHandlingReason::CatchOutsideBoundary,
    );
}

fn assert_invalid_fallible_handling(source: &str, expected_reason: InvalidFallibleHandlingReason) {
    let expected_count = match &expected_reason {
        InvalidFallibleHandlingReason::FunctionHasMultipleSuccessReturns { count } => Some(*count),
        _ => None,
    };
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0051",
        Some(invalid_fallible_reason_key(&expected_reason)),
    );
    if let Some(expected_count) = expected_count {
        let handling = diagnostic
            .family_view::<InvalidFallibleHandlingView>()
            .expect("the first error is invalid fallible handling");
        assert_eq!(handling.count, Some(expected_count));
    }
}

fn invalid_fallible_reason_key(reason: &InvalidFallibleHandlingReason) -> &'static str {
    match reason {
        InvalidFallibleHandlingReason::NotOptionExpression => {
            "invalid_fallible_handling.not_option_expression"
        }
        InvalidFallibleHandlingReason::FunctionHasNoOptionalReturn => {
            "invalid_fallible_handling.function_has_no_optional_return"
        }
        InvalidFallibleHandlingReason::FunctionHasMultipleSuccessReturns { .. } => {
            "invalid_fallible_handling.function_has_multiple_success_returns"
        }
        InvalidFallibleHandlingReason::OptionPropagationReturnTypeMismatch => {
            "invalid_fallible_handling.option_propagation_return_type_mismatch"
        }
        InvalidFallibleHandlingReason::CatchHandlerCanFallThrough => {
            "invalid_fallible_handling.catch_handler_can_fall_through"
        }
        InvalidFallibleHandlingReason::InlineCatchMultiline => {
            "invalid_fallible_handling.inline_catch_multiline"
        }
        InvalidFallibleHandlingReason::ExpectedCatchHandlerIdentifier => {
            "invalid_fallible_handling.expected_catch_handler_identifier"
        }
        InvalidFallibleHandlingReason::CatchOutsideBoundary => {
            "invalid_fallible_handling.catch_outside_boundary"
        }
        _ => panic!("unsupported test reason key: {reason:?}"),
    }
}

fn assert_invalid_assignment_target(source: &str, expected_reason: InvalidAssignmentTargetReason) {
    match expected_reason {
        InvalidAssignmentTargetReason::UnavailableInCatchRecovery => {}
        _ => panic!("unsupported assignment target reason: {expected_reason:?}"),
    }
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0044",
        Some("invalid_assignment_target.unavailable_in_catch_recovery"),
    );
}

#[test]
fn preserves_multiple_success_slots_through_catch() {
    let (ast, path_fork, string_table) = parse_single_file_ast(
        "pair {  -> String, I32, Error!:\n    return! Error(\"missing\")\n}\n\nrecover {  -> String, I32:\n    return pair() catch { then \"guest\", 0 }\n}\n",
    );
    let body = function_body_by_name(&ast, &path_fork, &string_table, "recover");
    let NodeKind::Return(values) = &body[0].kind else {
        panic!("expected forwarded catch return");
    };
    let [expression] = values.as_slice() else {
        panic!("expected one producer for both returned slots");
    };
    assert_eq!(
        ast.expressions.view(*expression).unwrap().success_types(),
        &[
            builtin_type_ids::STRING,
            builtin_type_ids::fixed_scalar(FixedScalar::I32)
        ],
    );
    assert_eq!(
        ast.expressions.view(*expression).unwrap().error_type(),
        None
    );
    let ExpressionOperationView::ValueBlock(block) =
        ast.expressions.view(*expression).unwrap().operation()
    else {
        panic!("expected catch value block");
    };
    let ValueBlock::Catch(catch) = block else {
        panic!("expected catch value block");
    };
    assert_eq!(
        ast.expressions
            .view(catch.handled_value)
            .unwrap()
            .success_types(),
        ast.expressions.view(*expression).unwrap().success_types()
    );
}

#[test]
fn catch_recovery_collection_element_mismatch_keeps_recovery_context() {
    let failure = parse_single_file_ast_diagnostic(
        "f {  -> [I32], Error!:\n    return [1]\n}\n\nvalues [I32] = f() catch { then [\"no\"] }\n",
    );
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    let mismatch = diagnostic
        .family_view::<TypeMismatchView>()
        .expect("the first error is a type mismatch");
    assert_eq!(
        mismatch.context,
        TypeMismatchContext::CatchRecoveryCollectionElement
    );
}

#[test]
fn catch_recovery_map_value_mismatch_names_the_map_slot() {
    let failure = parse_single_file_ast_diagnostic(
        "f {  -> [String -> I32], Error!:\n    return [\"a\" -> 1]\n}\n\nvalues [String -> I32] = f() catch { then [\"a\" -> \"no\"] }\n",
    );
    let diagnostic = assert_ast_diagnostic(&failure, "MOTH-TYPE-0001", None);
    let mismatch = diagnostic
        .family_view::<TypeMismatchView>()
        .expect("the first error is a type mismatch");
    assert_eq!(mismatch.context, TypeMismatchContext::CatchRecoveryMapValue);
}

#[test]
fn retired_catch_colon_is_diagnosed_at_the_header() {
    for (handler, reason) in [
        (
            "catch:",
            "invalid_fallible_handling.expected_catch_block_or_handler",
        ),
        (
            "catch |err|:",
            "invalid_fallible_handling.expected_catch_handler_opening_brace",
        ),
    ] {
        let source = format!(
            "may_fail {{ -> I32, Error!: return! Error(\"é\") }}\n\
             value = may_fail() {handler}\n"
        );
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = assert_ast_diagnostic(&failure, "MOTH-RULE-0051", Some(reason));
        assert_postfix_span(&source, ':', ast_error_primary_span(diagnostic));
    }
}

#[test]
fn truncated_nested_catch_labels_its_own_opening_brace() {
    let source = "may_fail { -> I32, Error!: return! Error(\"é\") }\n\
                  value = may_fail() catch {\n\
                  inner = may_fail() catch |err| {\n\
                  then 0";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_unclosed_source_scope(
        &failure,
        source,
        "nested catch",
        SourceScopeConstruct::CatchHandler,
        "unclosed_source_scope.catch_handler",
        LayoutSite::nth("{", 2),
    );
}

#[test]
fn catch_rejects_method_propagation_in_protected_argument_at_the_postfix() {
    let source = r#"
Point = ( x I32 )
read { this Point -> I32, Error!: return! Error("é") }
take { number I32 -> I32: return number }
recover { point Point -> I32, Error!:
    return take(point.read()!) catch { then 0 }
}
"#;
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0051",
        Some("invalid_fallible_handling.explicit_propagation_catch_conflict"),
    );
    assert_postfix_span(source, '!', ast_error_primary_span(diagnostic));
}

#[test]
fn module_constant_catch_preserves_cast_and_binding_across_directive_waits() {
    assert_module_constant_catch_result(
        r#"
Record = (value I32)
enabled #{ -> Bool: return true }
encoded #{ -> String: return "not a number" }

output #I32 = if enabled() {
    raw String = encoded()
    recovered I32 = cast raw catch |problem| {
        first [I32] = [[:[10][from key = [Record(3).first_value()]]]:]
        second [I32] = [[:[20][from key = [Record(5).second_value()]]]:]
        if problem.code > 0 {
            then first.length() + second.length()
        else:
            then -1
        }
    }
    then recovered
else:
    then 0
}

first_value #{ this Record -> I32: return this.value }
second_value #{ this Record -> I32: return this.value }
result = output
"#,
        4,
        4,
    );
}

#[test]
fn module_constant_catch_preserves_mutable_receiver_access_across_directive_wait() {
    assert_module_constant_catch_result(
        r#"
Record = (value I32)
enabled #{ -> Bool: return true }

output #I32 = if enabled() {
    rows ~[[I32]] = [[1]]
    ~rows.set(0, [[:[10][from key = [Record(3).first_value()]]]:]) catch {}
    row = rows.get(0) catch then [0]
    first = row.get(0) catch then 0
    second = row.get(1) catch then 0
    then first * 10 + second
else:
    then 0
}

first_value #{ this Record -> I32: return this.value }
result = output
"#,
        103,
        2,
    );
}

#[test]
fn module_constant_member_statement_catch_resume_keeps_discarded_result_diagnostic() {
    let failure = parse_single_file_ast_diagnostic(
        r#"
Record = (value I32)
enabled #{ -> Bool: return true }

output #I32 = if enabled() {
    values [I32] = [1]
    values.get(0) catch {
        fallback [I32] = [[:[10][from key = [Record(3).first_value()]]]:]
        then fallback.length()
    }
    then 1
else:
    then 0
}

first_value #{ this Record -> I32: return this.value }
"#,
    );
    assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0025",
        Some("invalid_standalone_statement.expression"),
    );
}

fn assert_module_constant_catch_result(source: &str, expected: i64, calls: usize) {
    let (ast, _, _) = parse_single_file_ast(source);
    let [node] = start_function_body(&ast) else {
        panic!("only the result binding should reach the runtime entry");
    };
    let NodeKind::VariableDeclaration(declaration) = &node.kind else {
        panic!("expected the result binding");
    };
    let initializer = ast
        .expressions
        .view(declaration.value.initializer().unwrap())
        .unwrap();
    let value = match initializer.operation() {
        ExpressionOperationView::Reference(path) => ast.const_values.value_for_path(&path).unwrap(),
        ExpressionOperationView::Constant(value) => value,
        _ => panic!("expected a folded module constant"),
    };
    let expected = FixedScalarValue::signed(FixedScalar::I32, expected).unwrap();
    assert!(matches!(
        ast.const_values.payload(value),
        Some(ConstValuePayload::FixedScalar(value)) if *value == expected
    ));
    assert_eq!(
        ast.const_values.execution_meter().borrow().entered_calls,
        calls
    );
}
