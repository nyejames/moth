//! Expression token and identifier dispatch tests.
//!
//! WHAT: validates token steps and identifier-led semantic routing at the expression entry gate.
//! WHY: dispatch owns both token advancement and context-sensitive reference validation, so focused
//!      tests keep those decisions aligned without exercising unrelated statement parsing.

use crate::compiler_frontend::ast::ast_nodes::DeclarationValue;
use crate::compiler_frontend::ast::ast_nodes::{Declaration, NodeKind};
use crate::compiler_frontend::ast::const_values::ConstValueStore;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::expression_kind::Operator;
use crate::compiler_frontend::ast::expressions::expression_rpn::ExpressionRpnItem;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExpressionOperationView,
};
use crate::compiler_frontend::ast::expressions::expression_types::CastHandling;
use crate::compiler_frontend::ast::expressions::parse_expression::create_expression_with_trailing_newline_policy;
use crate::compiler_frontend::ast::expressions::parse_expression_dispatch::{
    ExpressionDispatchState, ExpressionTokenStep, dispatch_expression_token,
};
use crate::compiler_frontend::ast::expressions::parse_expression_input::{
    ExpressionParseInput, ExpressionParseResources, NumericFragmentRetention,
};
use crate::compiler_frontend::ast::field_access::StoredTemplateUse;
use crate::compiler_frontend::ast::templates::template::Template;
use crate::compiler_frontend::ast::templates::template::{SlotKey, Style, TemplateType};
use crate::compiler_frontend::ast::templates::tir::{
    TemplateIrBuilder, TemplateIrStore, TemplateIrSummary, TemplateTirPhase, TemplateTirReference,
    TemplateViewContext,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::{ContextKind, ScopeContext, TopLevelDeclarationTable};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::numeric_text::token::NumericLiteralToken;
use crate::compiler_frontend::source::{ExtendedSpanBuilder, LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;

use crate::compiler_frontend::tokenizer::lexer::tokenize;
use crate::compiler_frontend::tokenizer::tokens::{
    TestSourceTokensBuilder, TokenTag, TokenizerEntryMode,
};
use crate::compiler_frontend::type_coercion::compatibility::TypeCompatibilityCache;
use crate::compiler_frontend::type_coercion::parse_context::CastTargetContext;
use crate::compiler_frontend::type_coercion::parse_context::ExpectedType;
use crate::compiler_frontend::value_mode::ValueMode;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

#[test]
fn group_distance_capacity_is_a_typed_diagnostic() {
    let maximum = u32::MAX as usize;
    assert_eq!(
        super::group_open_distance(maximum, 0, None).unwrap(),
        u32::MAX
    );
    let oversized = maximum.checked_add(1).expect("test requires a 64-bit host");
    let Err(super::ExpressionParseError::Diagnostic(diagnostic)) =
        super::group_open_distance(oversized, 0, None)
    else {
        panic!("an exhausted group distance must be a typed capacity diagnostic");
    };
    use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::CompilerCapacityExceededView;
    use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
    use crate::compiler_frontend::compiler_messages::{
        AstCapacityResource, CapacityResource, DiagnosticBag,
    };

    let compact = compact_bag_for_test(DiagnosticBag::from(diagnostic), None);
    let diagnostic = compact.first().expect("the diagnostic is retained");
    assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0037");
    let facts = diagnostic
        .family_view::<CompilerCapacityExceededView>()
        .expect("the diagnostic is a capacity failure");
    assert_eq!(
        facts.resource,
        CapacityResource::Ast(AstCapacityResource::GroupDistances)
    );
}

#[test]
fn malformed_group_distances_return_invariant_errors() {
    use crate::compiler_frontend::ast::expressions::expression_rpn::{
        single_operand, trailing_operand_start,
    };

    let items = [ExpressionRpnItem::GroupClose {
        open_distance: 1,
        anchor_span: None,
    }];
    assert!(trailing_operand_start(&items).is_err());
    assert!(super::group_content_facts(&items, 0).is_err());
    assert!(super::group_open_distance(0, 1, None).is_err());
    let zero_distance = [ExpressionRpnItem::GroupClose {
        open_distance: 0,
        anchor_span: None,
    }];
    assert!(trailing_operand_start(&zero_distance).is_err());
    assert!(single_operand(&zero_distance).is_some());
}

fn test_scope(string_table: &mut StringTable) -> (PathId, ScopeContext, PathInternerFork) {
    let mut path_fork = PathInternerFork::empty();
    let scope = path_fork
        .try_intern_portable_path("test.moth", string_table)
        .expect("test path fits");
    let context = ScopeContext::new_for_tests(
        ContextKind::Expression,
        scope,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );
    (scope, context, path_fork)
}

fn numeric_token(
    builder: &mut TestSourceTokensBuilder,
    value: &str,
    string_table: &mut StringTable,
) {
    builder
        .push_numeric(
            NumericLiteralToken::test_new(value, string_table),
            LocalSpan::source_start(),
        )
        .expect("numeric fixture token should build");
}

fn static_token(builder: &mut TestSourceTokensBuilder, tag: TokenTag) {
    builder
        .push_static(tag, LocalSpan::source_start())
        .expect("static fixture token should build");
}

#[test]
fn hash_in_expression_position_rejected() {
    let mut string_table = StringTable::default();
    let (_scope, context, mut path_fork) = test_scope(&mut string_table);
    let mut builder = TestSourceTokensBuilder::new(SourceId::COMPILATION_ROOT);
    numeric_token(&mut builder, "1", &mut string_table);
    static_token(&mut builder, TokenTag::HASH);
    numeric_token(&mut builder, "2", &mut string_table);
    static_token(&mut builder, TokenTag::EOF);
    let owner = builder
        .finish()
        .expect("canonical fixture tokens should build");
    let range = owner
        .full_range()
        .expect("test token stream must expose a checked full range");
    let mut stream = AstCursor::from_source_tokens(&owner, range)
        .expect("test token stream must expose an AST cursor");
    let mut expression = vec![];
    let mut expected_type = ExpectedType::Infer;
    let mut next_number_negative = false;
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut group_frames = Vec::new();
    let mut state = ExpressionDispatchState {
        construction_receiver: None,
        head_construction: None,
        ordered_literal_receiver: None,
        structural_insert: None,
        expected_type: &mut expected_type,
        cast_target_context: &mut CastTargetContext::None,
        value_mode: &ValueMode::ImmutableOwned,
        consume_closing_parenthesis: false,
        allow_boundary_catch: true,
        allow_expected_result_evidence: true,
        expression: &mut expression,
        next_number_negative: &mut next_number_negative,
        numeric_retention: NumericFragmentRetention::UnresolvedOnly,
        expression_builder: &mut expression_builder,
        const_values: &mut const_values,
        group_frames: &mut group_frames,
        stored_template_use: StoredTemplateUse::ORDINARY,
        mismatch_context: crate::compiler_frontend::compiler_messages::TypeMismatchContext::General,
        stop_at_adjacent_operand: false,
    };
    let mut type_environment = TypeEnvironment::new();
    let mut compatibility_cache = TypeCompatibilityCache::new();
    let mut type_interner = AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);

    let result = dispatch_expression_token(
        TokenTag::NUMERIC_LITERAL,
        &mut stream,
        &context,
        &mut type_interner,
        &mut state,
        &mut string_table,
        &mut path_fork,
    );
    assert!(result.is_ok());
    stream.advance();

    // Second token: Hash — should error because next token is NumericLiteral, not TemplateHead
    let result = dispatch_expression_token(
        TokenTag::HASH,
        &mut stream,
        &context,
        &mut type_interner,
        &mut state,
        &mut string_table,
        &mut path_fork,
    );
    assert!(
        result.is_err(),
        "Expected Hash in expression position to be rejected"
    );
}

#[test]
fn negative_token_before_identifier_pushes_unary_negation_operator() {
    let mut string_table = StringTable::default();
    let (_scope, context, mut path_fork) = test_scope(&mut string_table);
    let name = string_table.intern("count");
    let mut builder = TestSourceTokensBuilder::new(SourceId::COMPILATION_ROOT);
    static_token(&mut builder, TokenTag::NEGATIVE);
    builder
        .push_symbol(TokenTag::SYMBOL, name, LocalSpan::source_start())
        .expect("symbol fixture token should build");
    static_token(&mut builder, TokenTag::EOF);
    let owner = builder
        .finish()
        .expect("canonical fixture tokens should build");
    let range = owner
        .full_range()
        .expect("test token stream must expose a checked full range");
    let mut stream = AstCursor::from_source_tokens(&owner, range)
        .expect("test token stream must expose an AST cursor");
    let mut expression = vec![];
    let mut expected_type = ExpectedType::Infer;
    let mut next_number_negative = false;
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut group_frames = Vec::new();
    let mut state = ExpressionDispatchState {
        construction_receiver: None,
        head_construction: None,
        ordered_literal_receiver: None,
        structural_insert: None,
        expected_type: &mut expected_type,
        cast_target_context: &mut CastTargetContext::None,
        value_mode: &ValueMode::ImmutableOwned,
        consume_closing_parenthesis: false,
        allow_boundary_catch: true,
        allow_expected_result_evidence: true,
        expression: &mut expression,
        next_number_negative: &mut next_number_negative,
        numeric_retention: NumericFragmentRetention::UnresolvedOnly,
        expression_builder: &mut expression_builder,
        const_values: &mut const_values,
        group_frames: &mut group_frames,
        stored_template_use: StoredTemplateUse::ORDINARY,
        mismatch_context: crate::compiler_frontend::compiler_messages::TypeMismatchContext::General,
        stop_at_adjacent_operand: false,
    };
    let mut type_environment = TypeEnvironment::new();
    let mut compatibility_cache = TypeCompatibilityCache::new();
    let mut type_interner = AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);

    let result = dispatch_expression_token(
        TokenTag::NEGATIVE,
        &mut stream,
        &context,
        &mut type_interner,
        &mut state,
        &mut string_table,
        &mut path_fork,
    );

    assert!(matches!(result, Ok(ExpressionTokenStep::Advance)));
    assert!(!*state.next_number_negative);
    assert!(matches!(
        state.expression.first(),
        Some(ExpressionRpnItem::Operator {
            operator: Operator::Negate,
            ..
        })
    ));
}

#[test]
fn hash_from_tokenized_source_rejected() {
    let mut path_fork = PathInternerFork::empty();
    let mut string_table = StringTable::default();
    let source = "result = 1 # 2";
    let file_path = path_fork
        .try_intern_portable_path("test.moth", &mut string_table)
        .expect("test path fits");
    let mut span_builder = ExtendedSpanBuilder::new();
    let lexed = tokenize(
        source,
        file_path,
        TokenizerEntryMode::SourceFile,
        &crate::compiler_frontend::style_directives::StyleDirectiveRegistry::built_ins(),
        &mut string_table,
        &mut path_fork,
        SourceId::COMPILATION_ROOT,
        &mut span_builder,
    )
    .unwrap();
    let range = lexed
        .tokens
        .full_range()
        .expect("test token stream must expose a checked full range");
    let mut stream = AstCursor::from_source_tokens(&lexed.tokens, range)
        .expect("test token stream must expose an AST cursor");
    while stream.current_tag() != TokenTag::ASSIGN {
        assert!(
            !stream.is_at_end(),
            "the source fixture must contain an assignment"
        );
        stream.advance();
    }
    stream.advance();

    let context = ScopeContext::new_for_tests(
        ContextKind::Expression,
        file_path,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );

    let mut type_environment = TypeEnvironment::new();
    let mut compatibility_cache = TypeCompatibilityCache::new();
    let mut type_interner = AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut expected_type = ExpectedType::Infer;

    let mut cast_target_context = CastTargetContext::None;
    let result = create_expression_with_trailing_newline_policy(ExpressionParseInput::ordinary(
        ExpressionParseResources {
            token_stream: &mut stream,
            scope_context: &context,
            type_interner: &mut type_interner,
            expression_builder: &mut expression_builder,
            const_values: &mut const_values,
            expected_type: &mut expected_type,
            cast_target_context: &mut cast_target_context,
            value_mode: &ValueMode::ImmutableOwned,
            string_table: &mut string_table,
            path_fork: &mut path_fork,
        },
        false,
    ));

    assert!(
        result.is_err(),
        "Expected expression with stray # to fail, but got: ok"
    );
}

use crate::compiler_frontend::tests::ast_fixture_support::start_function_body;
use crate::compiler_frontend::tests::parse_support::{
    assert_ast_diagnostic, ast_error_primary_span, parse_single_file_ast,
    parse_single_file_ast_diagnostic,
};

#[test]
fn full_frontend_stray_hash_error() {
    let source = "result = 1 # 2";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(&failure, "MOTH-SYNTAX-0002", None);
}

#[test]
fn constant_identifier_uses_module_store_tir() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let scope = path_fork
        .try_intern_portable_path("test.moth", &mut string_table)
        .expect("test path fits");
    let constant_name = string_table.intern("wrapper");

    let store = Rc::new(RefCell::new(TemplateIrStore::new()));

    let template_id = {
        let mut store = store.borrow_mut();
        let mut builder = TemplateIrBuilder::new(&mut store);
        let slot = builder.push_slot_node(SlotKey::Default, None);
        builder.finish_template(
            slot,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };

    let template = Template {
        tir_reference: TemplateTirReference {
            root: template_id,
            phase: TemplateTirPhase::Composed,
            context: TemplateViewContext::default(),
        },
        span: None,
        body_only_directive_span: None,
    };

    let mut context = ScopeContext::new_for_tests(
        ContextKind::Constant,
        scope,
        Rc::new(TopLevelDeclarationTable::new(
            vec![],
            &PathInternerFork::empty(),
        )),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    )
    .with_template_ir_store(Rc::clone(&store));
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let template_expression = expression_builder
        .template(template, ValueMode::ImmutableOwned)
        .expect("test template expression should construct");
    let template_type_id = expression_builder
        .view_owned(template_expression)
        .expect("test template expression must be a valid expression")
        .value_type_id()
        .expect("test template expression must carry a type");
    context
        .set_local_declarations(
            vec![Declaration {
                id: path_fork
                    .try_intern_components(&[constant_name])
                    .expect("test path fits"),
                type_id: template_type_id,
                type_syntax: None,
                value_mode: ValueMode::ImmutableOwned,
                value: DeclarationValue::Initializer(template_expression.id()),
                binding_span: None,
                config_contract: None,
            }],
            &path_fork,
            &string_table,
        )
        .expect("the local template binding must remain visible");

    let mut builder = TestSourceTokensBuilder::new(SourceId::COMPILATION_ROOT);
    builder
        .push_symbol(TokenTag::SYMBOL, constant_name, LocalSpan::source_start())
        .expect("symbol fixture token should build");
    static_token(&mut builder, TokenTag::EOF);
    let owner = builder
        .finish()
        .expect("canonical fixture tokens should build");
    let range = owner
        .full_range()
        .expect("test token stream must expose a checked full range");
    let mut token_stream = AstCursor::from_source_tokens(&owner, range)
        .expect("test token stream must expose an AST cursor");
    let mut type_environment = TypeEnvironment::new();
    let mut compatibility_cache = TypeCompatibilityCache::new();
    let mut type_interner = AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);
    let mut expected_type = ExpectedType::Infer;

    let mut cast_target_context = CastTargetContext::None;
    let mut input = ExpressionParseInput::ordinary(
        ExpressionParseResources {
            token_stream: &mut token_stream,
            scope_context: &context,
            type_interner: &mut type_interner,
            expression_builder: &mut expression_builder,
            const_values: &mut const_values,
            expected_type: &mut expected_type,
            cast_target_context: &mut cast_target_context,
            value_mode: &ValueMode::ImmutableOwned,
            string_table: &mut string_table,
            path_fork: &mut path_fork,
        },
        false,
    );
    input.stored_template_use =
        crate::compiler_frontend::ast::field_access::StoredTemplateUse::CONSTANT_COMPOSITION;
    let parsed = create_expression_with_trailing_newline_policy(input)
        .expect("module-store constant reference should inline through effective TIR");

    let ExpressionOperationView::Template(parsed_template) = expression_builder
        .view_owned(parsed)
        .expect("the parsed constant reference must be a valid expression")
        .operation()
    else {
        panic!("constant reference should preserve the existing inlined template behavior");
    };
    assert_eq!(parsed_template.tir_reference.root, template_id);
}

//  Adjacent operand spans
// ----------------------------------

/// Asserts the missing-operator diagnosis starts at the authored second operand.
fn assert_missing_operator_at(source: &str, second_operand: &str) {
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0023",
        Some("invalid_expression.expected_operator_before_expression"),
    );
    let span = ast_error_primary_span(diagnostic).expect("the second operand keeps its span");
    let spans = ExtendedSpanBuilder::new();
    let range = span.resolve_with(spans.resolver_for(SourceId::COMPILATION_ROOT));
    assert_eq!(
        range.start(),
        source
            .rfind(second_operand)
            .expect("fixture contains the second operand") as u32,
        "the diagnosis should start at `{second_operand}` in {source:?}"
    );
}

#[test]
fn adjacent_numeric_literals_report_missing_operator_at_second_expression() {
    assert_missing_operator_at("value = 1 2", "2");
}

#[test]
fn adjacent_grouped_expression_reports_missing_operator_at_second_group() {
    assert_missing_operator_at("value = (1) (2)", "(2)");
}

#[test]
fn operand_before_template_reports_missing_operator_at_template_start() {
    assert_missing_operator_at("value = 1 [: two]", "[: two]");
}

#[test]
fn template_before_operand_reports_missing_operator_at_second_expression() {
    assert_missing_operator_at("value = [: one] 2", "2");
}

#[test]
fn standalone_template_stays_valid() {
    let _ = parse_single_file_ast("value = [: one]");
}

#[test]
fn binary_expression_with_operator_between_operands_stays_valid() {
    let _ = parse_single_file_ast("value = 1 + 2");
}

#[test]
fn adjacent_identifier_reports_missing_operator_before_unknown_name_lookup() {
    assert_missing_operator_at("value = 1 missing_name", "missing_name");
}

#[test]
fn adjacent_symbol_led_call_reports_missing_operator_at_identifier_start() {
    assert_missing_operator_at("value = 1 identity(2)", "identity(2)");
}

#[test]
fn adjacent_value_templates_report_missing_operator_at_second_template() {
    assert_missing_operator_at("value = [: one] [: two]", "[: two]");
}

#[test]
fn adjacent_bracket_literal_reports_missing_operator_at_second_operand() {
    assert_missing_operator_at("value = 1 [1]", "[1]");
}

#[test]
fn adjacent_copy_reports_missing_operator_at_copy_keyword() {
    assert_missing_operator_at("value = 1 copy place", "copy place");
}

// ----------------------------------
//  `$note` placement
// ----------------------------------

/// Asserts the source is rejected at the authored `$note` directive.
///
/// WHAT: pins the placement diagnostic to the five-byte directive token the author wrote.
/// WHY: the note rule owns the directive location, so a multiline head or a following operand
///      must not move the primary span to a bracket or a later token.
fn assert_note_rejected_at_directive(source: &str) {
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = assert_ast_diagnostic(
        &failure,
        "MOTH-SYNTAX-0021",
        Some("invalid_template_directive.wrong_context"),
    );
    let mut spans = ExtendedSpanBuilder::new();
    let note_offset = source
        .find("$note")
        .expect("fixture contains the note directive") as u32;
    let note = LocalSpan::exact(note_offset, "$note".len() as u32, &mut spans)
        .expect("directive span fits");
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(SourceSpan::new(SourceId::COMPILATION_ROOT, note)),
        "the diagnosis should point at the `$note` directive in {source:?}"
    );
}

#[test]
fn note_only_binding_is_rejected() {
    assert_note_rejected_at_directive("value = [$note: hi]\n");
}

#[test]
fn note_typed_binding_is_rejected() {
    assert_note_rejected_at_directive("value String = [$note: hi]\n");
}

#[test]
fn note_constant_binding_is_rejected() {
    assert_note_rejected_at_directive("value #= [$note: hi]\n");
}

#[test]
fn note_mutable_reassignment_is_rejected() {
    assert_note_rejected_at_directive("value ~= \"a\"\n~value = [$note: hi]\n");
}

#[test]
fn note_return_value_is_rejected() {
    assert_note_rejected_at_directive("produce {  -> String:\n    return [$note: hi]\n}\n");
}

#[test]
fn note_second_return_value_is_rejected() {
    assert_note_rejected_at_directive(
        "pair {  -> String, String:\n    return \"first\", [$note: hi]\n}\n",
    );
}

#[test]
fn note_if_condition_is_rejected() {
    assert_note_rejected_at_directive("if [$note: hi] {\n    value = 1\n}\n");
}

#[test]
fn note_match_subject_is_rejected() {
    assert_note_rejected_at_directive(
        "value = 1\nif [$note: hi] {\n    case 1: io.line(\"one\")\n    else: io.line(\"other\")\n}\n",
    );
}

#[test]
fn note_loop_condition_is_rejected() {
    assert_note_rejected_at_directive(
        "run { :\n    flag = true\n    loop [$note: hi] {\n        io.line(\"x\")\n    }\n}\n",
    );
}

#[test]
fn note_template_control_flow_conditions_are_rejected() {
    assert_note_rejected_at_directive("flag = true\nvalue = [if [$note: hi]: shown]\n");
    assert_note_rejected_at_directive("items = [1, 2]\nvalue = [loop [$note: hi] |item|: shown]\n");
}

#[test]
fn note_call_argument_is_rejected() {
    assert_note_rejected_at_directive(
        "identity {value String  -> String:\n    return value\n}\nresult = identity([$note: hi])\n",
    );
}

#[test]
fn note_parenthesised_value_is_rejected() {
    assert_note_rejected_at_directive("value = ([$note: hi])\n");
}

#[test]
fn note_collection_items_are_rejected() {
    assert_note_rejected_at_directive("value = [1, [$note: hi]]\n");
    assert_note_rejected_at_directive("value = [[$note: hi]]\n");
}

#[test]
fn note_struct_field_default_is_rejected() {
    assert_note_rejected_at_directive("Person = ( name String = [$note: hi] )\n");
}

#[test]
fn note_after_a_value_is_rejected_as_a_misplaced_note() {
    assert_note_rejected_at_directive("value = 1 [$note: hi]\n");
}

#[test]
fn note_before_a_value_is_rejected_as_a_misplaced_note() {
    assert_note_rejected_at_directive("value = [$note: hi] 1\n");
}

#[test]
fn first_of_two_adjacent_notes_is_reported() {
    assert_note_rejected_at_directive("value = [$note: a] [$note: b]\n");
}

#[test]
fn note_after_a_value_template_is_rejected_as_a_misplaced_note() {
    assert_note_rejected_at_directive("value = [:one] [$note: hi]\n");
}

#[test]
fn multiline_note_expression_is_rejected_at_the_directive() {
    assert_note_rejected_at_directive("value = [\n    $note: hi\n]\n");
}

#[test]
fn crlf_multiline_note_expression_is_rejected_at_the_directive() {
    assert_note_rejected_at_directive("value = [\r\n    $note: hi\r\n]\r\n");
}

#[test]
fn note_as_a_slot_default_operand_is_rejected() {
    assert_note_rejected_at_directive("content String = [:[from title = [$note: hi]]]\n");
}

// ----------------------------------
//  Cast operand statement boundaries
// ----------------------------------

/// A cast whose operand ends on its own statement boundary must not adopt the `catch` of a
/// later statement.
///
/// WHAT: parses sibling statements where an earlier implicit cast is followed by a later
///       `catch`; the cast must stay implicit and every later binding must survive.
/// WHY: the cast operand lookahead once treated the next statement's `catch` as the cast's
///      suffix, which swallowed the statements in between and left `recovered` undeclared.
#[test]
fn cast_operand_ends_at_statement_boundary_before_later_catch() {
    let (ast, path_fork, string_table) = parse_single_file_ast(
        r#"
octet U8 = 7
value ~U64 = 0
~value = cast octet
parse_int {text String  -> I32, Error!:
    return cast text
}
maybe String = "not an integer"
recovered = parse_int(maybe) catch then 0
assert(value is 7)
assert(recovered is 0)
"#,
    );
    let body = start_function_body(&ast);

    let declared_names: Vec<String> = body
        .iter()
        .filter_map(|node| match &node.kind {
            NodeKind::VariableDeclaration(declaration) => Some(declaration.id),
            _ => None,
        })
        .filter_map(|id| path_fork.component(id))
        .map(|component| string_table.resolve(component).to_owned())
        .collect();
    for expected in ["octet", "value", "maybe", "recovered"] {
        assert!(
            declared_names.iter().any(|name| name.as_str() == expected),
            "declaration '{expected}' must survive the cast operand boundary, found {declared_names:?}"
        );
    }

    let assignment_value = *body
        .iter()
        .find_map(|node| match &node.kind {
            NodeKind::Assignment { value, .. } => Some(value),
            _ => None,
        })
        .expect("the cast assignment must be present");
    let assignment_view = ast
        .expressions
        .view(assignment_value)
        .expect("the cast assignment value must be a valid expression");
    let ExpressionOperationView::Cast { facts, .. } = assignment_view.operation() else {
        panic!("expected the assignment to carry a resolved cast");
    };
    assert!(
        matches!(facts.handling, CastHandling::Implicit),
        "a later statement's `catch` must not become this cast's suffix"
    );
}

#[test]
fn copy_place_resume_reuses_saved_root_without_materialising_it_again() {
    use crate::compiler_frontend::ast::directive_wait::DirectiveFrame;
    use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
    use moth_lexical::numeric::fixed_scalar::FixedScalar;

    let mut string_table = StringTable::default();
    let mut path_fork = PathInternerFork::empty();
    let scope = path_fork
        .try_intern_portable_path("copy_resume.moth", &mut string_table)
        .expect("test path fits");
    let root_name = string_table.intern("base");
    let root_path = path_fork
        .try_intern_child(scope, root_name)
        .expect("root declaration path fits");
    let mut context = ScopeContext::new_for_tests(
        ContextKind::Expression,
        scope,
        Rc::new(TopLevelDeclarationTable::new(vec![], &path_fork)),
        Arc::new(ExternalPackageRegistry::new()),
        0,
    );
    let root_type = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    context
        .set_local_declarations(
            vec![Declaration {
                id: root_path,
                type_id: root_type,
                type_syntax: None,
                value_mode: ValueMode::ImmutableOwned,
                value: DeclarationValue::Absent,
                binding_span: None,
                config_contract: None,
            }],
            &path_fork,
            &string_table,
        )
        .expect("the saved root declaration must remain visible");

    let mut expression_builder = AstExpressionBuilder::new().expect("builder should build");
    let saved_root = expression_builder
        .reference_with_type_id(root_path, root_type, None, ValueMode::ImmutableOwned)
        .expect("saved root reference should build");
    let saved_root_id = saved_root.id();
    let rows_before = expression_builder.store().storage_statistics().rows;
    Rc::make_mut(&mut context.shared).directive_resume =
        Some(Rc::new(RefCell::new(vec![DirectiveFrame::CopyPlace {
            receiver: saved_root_id,
            receiver_span: None,
        }])));

    let mut token_builder = TestSourceTokensBuilder::new(SourceId::COMPILATION_ROOT);
    static_token(&mut token_builder, TokenTag::COPY);
    token_builder
        .push_symbol(TokenTag::SYMBOL, root_name, LocalSpan::source_start())
        .expect("root symbol token should build");
    static_token(&mut token_builder, TokenTag::EOF);
    let owner = token_builder
        .finish()
        .expect("canonical fixture tokens should build");
    let range = owner
        .full_range()
        .expect("test token stream must expose a checked full range");
    let mut stream = AstCursor::from_source_tokens(&owner, range)
        .expect("test token stream must expose an AST cursor");
    let mut expression = Vec::new();
    let mut expected_type = ExpectedType::Infer;
    let mut cast_target_context = CastTargetContext::None;
    let value_mode = ValueMode::ImmutableOwned;
    let mut next_number_negative = false;
    let mut const_values = ConstValueStore::default();
    let mut group_frames = Vec::new();
    let mut type_environment = TypeEnvironment::new();
    let mut compatibility_cache = TypeCompatibilityCache::new();
    let mut type_interner = AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);

    let result = {
        let mut state = ExpressionDispatchState {
            construction_receiver: None,
            head_construction: None,
            ordered_literal_receiver: None,
            structural_insert: None,
            expected_type: &mut expected_type,
            cast_target_context: &mut cast_target_context,
            value_mode: &value_mode,
            consume_closing_parenthesis: false,
            allow_boundary_catch: false,
            allow_expected_result_evidence: false,
            expression: &mut expression,
            next_number_negative: &mut next_number_negative,
            numeric_retention: NumericFragmentRetention::UnresolvedOnly,
            group_frames: &mut group_frames,
            expression_builder: &mut expression_builder,
            const_values: &mut const_values,
            stored_template_use: StoredTemplateUse::ORDINARY,
            mismatch_context:
                crate::compiler_frontend::compiler_messages::TypeMismatchContext::General,
            stop_at_adjacent_operand: false,
        };
        dispatch_expression_token(
            TokenTag::COPY,
            &mut stream,
            &context,
            &mut type_interner,
            &mut state,
            &mut string_table,
            &mut path_fork,
        )
    };
    assert!(
        matches!(result, Ok(ExpressionTokenStep::Continue)),
        "the saved copy continuation should resume"
    );
    let rows_after = expression_builder.store().storage_statistics().rows;
    assert_eq!(
        rows_after - rows_before,
        1,
        "copy resume must emit only the copy expression, not materialise its saved root again"
    );
}
