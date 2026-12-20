//! Exercises control-flow preparation in constant and runtime contexts,
//! including which effective TIR reads determine whether a body can fold.

use super::*;
use crate::compiler_frontend::ast::ast_nodes::DeclarationValue;
use crate::compiler_frontend::ast::const_values::resolver::classify_template_from_effective_tir;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::expression_store::ConstructorField;
use crate::compiler_frontend::compiler_errors::InfrastructureFailureKind;
use crate::compiler_frontend::numeric_text::token::NumericLiteralToken;
use crate::compiler_frontend::source::{LocalSpan, SourceId};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;

#[test]
fn handler_directive_argument_preserves_infrastructure_failure() {
    assert_stale_template_directive_argument_is_infrastructure("[$code stale_template: body]");
}

#[test]
fn truncated_template_head_stream_returns_missing_closing_delimiter() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let scope = path_fork
        .try_intern_portable_path("main.moth/#const_template0", &mut string_table)
        .expect("test path fits");
    let context = new_constant_context(scope.to_owned(), &path_fork);

    let mut builder = TestSourceTokensBuilder::new(SourceId::COMPILATION_ROOT);
    builder
        .push_static(TokenTag::TEMPLATE_HEAD, LocalSpan::source_start())
        .expect("template-head fixture token should be valid");
    builder
        .push_numeric(
            NumericLiteralToken::test_new("3", &mut string_table),
            LocalSpan::source_start(),
        )
        .expect("numeric fixture token should be valid");
    let source_owner =
        SourceTokenOwner::new(builder.finish().expect("canonical fixture should finish"));
    let file_tokens = TemplateSourceFixture {
        source_owner,
        source_path: scope,
        opener_index: 0,
    };
    let source_path = file_tokens.source_path;
    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");

    let result = Template::new(
        &mut token_stream,
        source_path,
        &context,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut path_fork,
    );
    assert!(
        result.is_err(),
        "truncated template-head stream without closing delimiter should produce an error"
    );
}

#[test]
fn const_required_template_head_folds_const_record_instance_field() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let file_tokens = template_tokens_from_source(
        r#"[$html, ..html_defaults.color:[""]]"#,
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let source_path = file_tokens.source_path;
    let scope = source_path;
    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");

    let mut type_environment = TypeEnvironment::new();
    let string_type_id = type_environment.builtins().string;
    let struct_name = string_table.intern("HtmlDefaults");
    let struct_path = path_fork
        .try_intern_child(scope, struct_name)
        .expect("test path fits");
    let field_name = string_table.intern("color");
    let field_path = path_fork
        .try_intern_child(struct_path, field_name)
        .expect("test path fits");
    let (_, struct_type_id) = type_environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: struct_path,
        fields: vec![FieldDefinition {
            name: field_path,
            type_id: string_type_id,
            span: None,
        }]
        .into_boxed_slice(),
        generic_parameters: None,
        variants: Box::new([]),
    });

    let field_value = expression_builder
        .string_slice(
            &mut const_values,
            string_table.intern("green"),
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("field string should construct")
        .id();
    let record_value = expression_builder
        .struct_instance(
            vec![ConstructorField {
                name: field_path,
                slot: 0,
                authored_ordinal: None,
                value: expression_builder.own(field_value),
            }],
            struct_type_id,
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("const record should construct")
        .id();
    let record_name = string_table.intern("html_defaults");
    let declaration = make_test_variable(
        path_fork
            .try_intern_child(scope, record_name)
            .expect("test path fits"),
        record_value,
        &expression_builder,
    );
    let record_path = declaration.id;
    let context = constant_template_context(&scope, &[declaration], &path_fork);
    let mut constants =
        crate::compiler_frontend::ast::module_ast::environment::ResolvedConstantSet::default();
    constants.insert(
        context
            .top_level_declarations
            .declaration_id_by_path(&record_path)
            .expect("record declaration"),
    );
    let context = context.with_resolved_module_constants(std::rc::Rc::new(constants));
    let mut compatibility_cache = TypeCompatibilityCache::new();
    let mut type_interner = AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);

    let template = Template::new_const_required_with_type_interner(
        &mut token_stream,
        source_path,
        &context,
        &mut type_interner,
        &mut expression_builder,
        &mut const_values,
        TemplatePosition::Value,
        crate::compiler_frontend::ast::templates::tir::TemplateReceivingEvidence::infer(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("const-required template head should project const-record field values")
    .template;
    let folded = fold_template_in_context(
        &template,
        &context,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );

    assert_eq!(string_table.resolve(folded), "green");
}

#[test]
fn runtime_template_if_rejects_insert_leaking_from_conditional_body() {
    let error = parse_control_flow_template_after_composition_error(
        "[$html, if true:
            [in style: color: red;]
        ]",
    );

    assert_invalid_template_structure(
        &error,
        InvalidTemplateStructureReason::RuntimeControlFlowUnresolvedInsert,
    );
}

#[test]
fn runtime_template_loop_rejects_insert_leaking_from_body() {
    let error = parse_control_flow_template_after_composition_error(
        "[$html, loop 0 to 2 |i|:
            [in row: [i]]
        ]",
    );

    assert_invalid_template_structure(
        &error,
        InvalidTemplateStructureReason::RuntimeControlFlowUnresolvedInsert,
    );
}

#[test]
fn runtime_template_if_allows_unresolved_slot_receiver() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, context, _string_table) = parse_runtime_template_without_validation(
        "[if true:
            [from]
        ]",
        &mut expression_builder,
        &mut const_values,
    );

    let store = context.template_ir_store.borrow();
    validate_runtime_template_control_flow_slot_artifacts(&template, &store, &expression_builder)
        .expect("receiver from markers may remain inside runtime control flow");
}

#[test]
fn runtime_template_if_rejects_unresolved_insert() {
    let diagnostic = parse_template_error(
        "[$html, if true:
            [in style: color: red;]
        ]",
    );

    assert_invalid_template_structure(
        &diagnostic,
        InvalidTemplateStructureReason::RuntimeControlFlowUnresolvedInsert,
    );
}

#[test]
fn const_required_template_if_allows_unresolved_slot_wrapper() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, context, _string_table) = parse_const_required_template(
        "[$raw, if true:
            [from]
        ]",
        &mut expression_builder,
        &mut const_values,
    );

    let conditional = expect_conditional_node(&template, &context);

    assert!(
        body_node_contains_unresolved_slots(conditional_body_node(conditional, &context), &context),
        "const-required helper templates may keep slot structure for later composition"
    );
}

#[test]
fn const_required_template_if_folds_selected_body() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, context, mut string_table) = parse_const_required_template(
        "[if true:
            Visible
        ]",
        &mut expression_builder,
        &mut const_values,
    );

    let folded = fold_template_in_context(
        &template,
        &context,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );
    assert_eq!(string_table.resolve(folded).trim(), "Visible");
}

#[test]
fn const_required_template_if_inlines_same_file_source_const_bool() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let file_tokens = template_tokens_from_source(
        "[if show_banner:
        Visible
    ]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let source_path = file_tokens.source_path;
    let show_banner = string_table.intern("show_banner");
    let declaration = {
        let value = expression_builder
            .bool(&mut const_values, true, None, ValueMode::ImmutableOwned)
            .expect("bool literal should construct")
            .id();
        make_test_variable(
            path_fork
                .try_intern_child(source_path, show_banner)
                .expect("test path fits"),
            value,
            &expression_builder,
        )
    };
    let context = constant_template_context(&source_path, &[declaration], &path_fork);
    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");

    let template = Template::new_const_required(
        &mut token_stream,
        source_path,
        &context,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut path_fork,
    )
    .expect("const-required template if should inline source const bool")
    .template;
    let folded = fold_template_in_context(
        &template,
        &context,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );
    assert_eq!(string_table.resolve(folded).trim(), "Visible");
}

#[test]
fn const_required_template_if_inlines_imported_source_const_bool() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let file_tokens = template_tokens_from_source(
        "[if show_banner:
        Visible
    ]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let source_path = file_tokens.source_path;
    let show_banner = string_table.intern("show_banner");
    let flags_scope = path_fork
        .try_intern_portable_path("flags.moth", &mut string_table)
        .expect("test path fits");
    let imported_path = path_fork
        .try_intern_child(flags_scope, show_banner)
        .expect("test path fits");
    let declaration = {
        let value = expression_builder
            .bool(&mut const_values, true, None, ValueMode::ImmutableOwned)
            .expect("bool literal should construct")
            .id();
        make_test_variable(imported_path, value, &expression_builder)
    };
    let context =
        imported_const_template_context(&source_path, declaration, show_banner, &path_fork);
    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");

    let template = Template::new_const_required(
        &mut token_stream,
        source_path,
        &context,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut path_fork,
    )
    .expect("const-required template if should inline imported source const bool")
    .template;
    let folded = fold_template_in_context(
        &template,
        &context,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );
    assert_eq!(string_table.resolve(folded).trim(), "Visible");
}

#[test]
fn const_required_template_if_false_without_else_skips_shared_head_output() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let wrapper_scope = path_fork
        .try_intern_portable_path("main.moth/#const_template0", &mut string_table)
        .expect("test path fits");

    let card_file_tokens = template_tokens_from_source(
        "[:<card>[from]</card>]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let card_source_path = card_file_tokens.source_path;
    let card_context = new_constant_context(card_source_path, &path_fork);
    let canonical_owner = card_file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut card_tokens = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    card_tokens
        .set_position(card_file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let card_template = Template::new(
        &mut card_tokens,
        card_source_path,
        &card_context,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut path_fork,
    )
    .expect("card wrapper should parse");

    let card_name = string_table.intern("card");
    let declarations = vec![{
        let value = expression_builder
            .template(card_template, ValueMode::ImmutableOwned)
            .expect("card wrapper template should construct")
            .id();
        make_test_variable(
            path_fork
                .try_intern_child(wrapper_scope, card_name)
                .expect("test path fits"),
            value,
            &expression_builder,
        )
    }];

    let file_tokens = template_tokens_from_source(
        "[card, if false:
        Visible
    ]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let source_path = file_tokens.source_path;
    let mut context = constant_template_context(&source_path, &declarations, &path_fork);
    // Production scopes in one module share one module-local TIR store. Keep
    // the declaration fixture on that topology so the wrapper reference stays
    // resolvable without compatibility reconstruction.
    context.template_ir_store = card_context.template_ir_store.clone();
    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let template = Template::new_const_required(
        &mut token_stream,
        source_path,
        &context,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut path_fork,
    )
    .expect("const-required template if should parse")
    .template;

    let folded = fold_template_in_context(
        &template,
        &context,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );

    assert_eq!(string_table.resolve(folded), "");
}

#[test]
fn const_required_template_range_loop_folds_iteration_bindings() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, context, mut string_table) = parse_const_required_template(
        "[loop 0 through 3 |i, index|:
            [index]:[i];
        ]",
        &mut expression_builder,
        &mut const_values,
    );

    {
        assert_eq!(
            classify_template_from_effective_tir(
                &template,
                &context.template_ir_store,
                &expression_builder,
                &const_values,
                None,
            )
            .expect("const classification should succeed"),
            TemplateConstValueKind::RenderableString
        );
    }

    let folded = fold_template_in_context(
        &template,
        &context,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );

    assert_eq!(string_table.resolve(folded), "0:0;1:1;2:2;3:3;");
}

#[test]
fn const_required_template_range_loop_folds_expressions_with_iteration_bindings() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, context, mut string_table) = parse_const_required_template(
        "[loop 0 to 2 |i|:
            [i + 1];
        ]",
        &mut expression_builder,
        &mut const_values,
    );

    {
        assert_eq!(
            classify_template_from_effective_tir(
                &template,
                &context.template_ir_store,
                &expression_builder,
                &const_values,
                None,
            )
            .expect("const classification should succeed"),
            TemplateConstValueKind::RenderableString
        );
    }

    let folded = fold_template_in_context(
        &template,
        &context,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );

    assert_eq!(string_table.resolve(folded), "1;2;");
}

#[test]
fn const_required_template_loop_folds_a_literal_step() {
    // A literal `by` on an integer counter takes its own `I32` default during header parsing so
    // the const template can fold. Retaining it for body-root completion would leave a pending
    // literal at fold time and misreport the header as non-constant.
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, context, mut string_table) = parse_const_required_template(
        "[loop 0 to 3 by 1 |i|:
            a-[i];
        ]",
        &mut expression_builder,
        &mut const_values,
    );

    let folded = fold_template_in_context(
        &template,
        &context,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );

    assert_eq!(string_table.resolve(folded), "a-0;a-1;a-2;");
}

#[test]
fn const_required_template_loop_allows_nested_if_to_use_iteration_binding() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, context, mut string_table) = parse_const_required_template(
        "[$html, loop 0 to 2 |i|:
            [if true:
                [i]
            ]
        ]",
        &mut expression_builder,
        &mut const_values,
    );

    {
        assert_eq!(
            classify_template_from_effective_tir(
                &template,
                &context.template_ir_store,
                &expression_builder,
                &const_values,
                None,
            )
            .expect("const classification should succeed"),
            TemplateConstValueKind::RenderableString
        );
    }

    let folded = fold_template_in_context(
        &template,
        &context,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );

    assert_eq!(string_table.resolve(folded), "01");
}

#[test]
fn const_required_template_loop_allows_nested_if_condition_to_use_iteration_binding() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, context, mut string_table) = parse_const_required_template(
        "[loop 0 to 3 |i|:
            [if i is 1:
                [:T]
            ]
        ]",
        &mut expression_builder,
        &mut const_values,
    );

    {
        assert_eq!(
            classify_template_from_effective_tir(
                &template,
                &context.template_ir_store,
                &expression_builder,
                &const_values,
                None,
            )
            .expect("const classification should succeed"),
            TemplateConstValueKind::RenderableString
        );
    }

    let folded = fold_template_in_context(
        &template,
        &context,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );

    assert_eq!(string_table.resolve(folded), "T");
}

#[test]
fn const_required_template_loop_body_if_can_use_source_const_condition() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let file_tokens = template_tokens_from_source(
        "[$html, loop 0 to 2 |i|:
        [if show_item:
            [i]
        ]
    ]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let source_path = file_tokens.source_path;
    let show_item = string_table.intern("show_item");
    let declaration = {
        let value = expression_builder
            .bool(&mut const_values, true, None, ValueMode::ImmutableOwned)
            .expect("bool literal should construct")
            .id();
        make_test_variable(
            path_fork
                .try_intern_child(source_path, show_item)
                .expect("test path fits"),
            value,
            &expression_builder,
        )
    };
    let context = constant_template_context(&source_path, &[declaration], &path_fork);
    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");

    let template = Template::new_const_required(
        &mut token_stream,
        source_path,
        &context,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut path_fork,
    )
    .expect("nested const-required template if should inline source const bool")
    .template;
    let folded = fold_template_in_context(
        &template,
        &context,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );

    assert_eq!(string_table.resolve(folded), "01");
}

#[test]
fn const_required_template_collection_loop_folds_iteration_bindings() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, context, mut string_table) = parse_const_required_template(
        "[loop [\"Ada\", \"Bo\"] |name, index|:
            [index]-[name];
        ]",
        &mut expression_builder,
        &mut const_values,
    );

    let folded = fold_template_in_context(
        &template,
        &context,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );

    assert_eq!(string_table.resolve(folded), "0-Ada;1-Bo;");
}

/// Folds one const-required template through the same preparation and fold entry points as
/// production, returning the rendered text.
fn fold_const_required_template(source: &str) -> String {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, context, mut string_table) =
        parse_const_required_template(source, &mut expression_builder, &mut const_values);
    let folded = fold_template_in_context(
        &template,
        &context,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );
    string_table.resolve(folded).to_owned()
}

#[test]
fn const_required_template_collection_loop_follows_signed_steps() {
    // The second binding is the actual source index, so a stride reports the skipped positions
    // and a negative step starts at the last element. Numeric literal sources with item bindings
    // install their retained headers during const-template construction; the numeric forms are
    // covered by `const_required_template_collection_loop_folds_numeric_literal_source`.
    for (step, expected) in [
        (None, "0:a;1:b;2:c;3:d;4:e;"),
        (Some("by 2"), "0:a;2:c;4:e;"),
        (Some("by -2"), "4:e;2:c;0:a;"),
        (Some("by 7"), "0:a;"),
        (Some("by -7"), "4:e;"),
    ] {
        let authored_step = step.map_or_else(String::new, |step| format!(" {step}"));
        let source = format!(
            "[loop [\"a\", \"b\", \"c\", \"d\", \"e\"]{authored_step} |item, index|:
                [index]:[item];
            ]"
        );
        assert_eq!(
            fold_const_required_template(&source),
            expected,
            "collection loop with {authored_step:?}"
        );
    }
}

#[test]
fn const_required_template_collection_loop_folds_numeric_literal_source() {
    // A numeric literal source declares a pending item at parse time, so the header must install
    // from the body root before const folding can visit it.
    assert_eq!(
        fold_const_required_template(
            "[loop [10, 20] |item, index|:
                [index]:[item];
            ]"
        ),
        "0:10;1:20;"
    );
    assert_eq!(
        fold_const_required_template(
            "[loop [10, 20, 30, 40] by 2 |item, index|:
                [index]:[item];
            ]"
        ),
        "0:10;2:30;"
    );
}

#[test]
fn const_required_template_zero_iteration_loop_skips_shared_head_output() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let wrapper_scope = path_fork
        .try_intern_portable_path("main.moth/#const_template0", &mut string_table)
        .expect("test path fits");

    let card_file_tokens = template_tokens_from_source(
        "[:<card>[from]</card>]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let card_source_path = card_file_tokens.source_path;
    let card_context = new_constant_context(card_source_path, &path_fork);
    let canonical_owner = card_file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut card_tokens = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    card_tokens
        .set_position(card_file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let card_template = Template::new(
        &mut card_tokens,
        card_source_path,
        &card_context,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut path_fork,
    )
    .expect("card wrapper should parse");

    let card_name = string_table.intern("card");
    let declarations = vec![{
        let value = expression_builder
            .template(card_template, ValueMode::ImmutableOwned)
            .expect("card wrapper template should construct")
            .id();
        make_test_variable(
            path_fork
                .try_intern_child(wrapper_scope, card_name)
                .expect("test path fits"),
            value,
            &expression_builder,
        )
    }];

    let file_tokens = template_tokens_from_source(
        "[card, loop 0 to 0 |i|:
        [i]
    ]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let source_path = file_tokens.source_path;
    let context = constant_template_context(&source_path, &declarations, &path_fork)
        .with_template_ir_store(card_context.template_ir_store.clone());
    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let template = Template::new_const_required(
        &mut token_stream,
        source_path,
        &context,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut path_fork,
    )
    .expect("const-required zero loop should parse")
    .template;

    let folded = fold_template_in_context(
        &template,
        &context,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );

    assert_eq!(string_table.resolve(folded), "");
}

#[test]
fn const_required_template_loop_wraps_aggregate_once() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let wrapper_scope = path_fork
        .try_intern_portable_path("main.moth/#const_template0", &mut string_table)
        .expect("test path fits");

    let card_file_tokens = template_tokens_from_source(
        "[:<card>[from]</card>]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let card_source_path = card_file_tokens.source_path;
    let card_context = new_constant_context(card_source_path, &path_fork);
    let canonical_owner = card_file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut card_tokens = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    card_tokens
        .set_position(card_file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let card_template = Template::new(
        &mut card_tokens,
        card_source_path,
        &card_context,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut path_fork,
    )
    .expect("card wrapper should parse");
    let card_name = string_table.intern("card");
    let declarations = vec![{
        let value = expression_builder
            .template(card_template, ValueMode::ImmutableOwned)
            .expect("card wrapper template should construct")
            .id();
        make_test_variable(
            path_fork
                .try_intern_child(wrapper_scope, card_name)
                .expect("test path fits"),
            value,
            &expression_builder,
        )
    }];

    let file_tokens = template_tokens_from_source(
        "[card, loop 0 to 2 |i|:
        [i]
    ]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let source_path = file_tokens.source_path;
    let context = constant_template_context(&source_path, &declarations, &path_fork)
        .with_template_ir_store(card_context.template_ir_store.clone());
    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let template = Template::new_const_required(
        &mut token_stream,
        source_path,
        &context,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut path_fork,
    )
    .expect("const-required loop should parse")
    .template;

    let folded = fold_template_in_context(
        &template,
        &context,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );

    assert_eq!(string_table.resolve(folded), "<card>01</card>");
}

#[test]
fn const_required_template_conditional_loop_false_folds_to_no_output() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, context, mut string_table) = parse_const_required_template(
        "[loop false:
            Never
        ]",
        &mut expression_builder,
        &mut const_values,
    );

    let folded = fold_template_in_context(
        &template,
        &context,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );

    assert_eq!(string_table.resolve(folded), "");
}

#[test]
fn const_required_template_conditional_loop_true_is_rejected() {
    let diagnostic = parse_const_required_template_error(
        "[loop true:
            Never
        ]",
    );

    assert_invalid_template_structure(
        &diagnostic,
        InvalidTemplateStructureReason::TemplateConditionalLoopConstTrue,
    );
}

#[test]
fn const_required_template_conditional_loop_reports_runtime_condition() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut span_builder = ExtendedSpanBuilder::new();
    let file_tokens = template_tokens_from_source(
        "[loop keep_going:
        Never
    ]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let source_path = file_tokens.source_path;
    let mut context = new_constant_context(source_path, &path_fork);
    let mut type_environment = TypeEnvironment::new();
    let mut compatibility_cache = TypeCompatibilityCache::new();
    let mut type_interner = AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);
    let keep_going = string_table.intern("keep_going");

    context.add_var(
        Declaration {
            id: path_fork
                .try_intern_child(source_path, keep_going)
                .expect("test path fits"),
            type_id: builtin_type_ids::BOOL,
            type_syntax: None,
            value_mode: ValueMode::ImmutableOwned,
            value: DeclarationValue::Absent,
            binding_span: None,
            config_contract: None,
        },
        None,
        &path_fork,
    );

    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let diagnostic = Template::new_const_required_with_type_interner(
        &mut token_stream,
        source_path,
        &context,
        &mut type_interner,
        &mut expression_builder,
        &mut const_values,
        TemplatePosition::Value,
        crate::compiler_frontend::ast::templates::tir::TemplateReceivingEvidence::infer(),
        &mut string_table,
        &mut path_fork,
    )
    .expect_err("const-required conditional loop should reject runtime conditions");
    let diagnostic = expect_template_diagnostic(diagnostic);

    assert_invalid_template_structure(
        &diagnostic,
        InvalidTemplateStructureReason::TemplateLoopConditionNotConst,
    );
}

#[test]
fn const_required_template_loop_reports_non_const_collection_source() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut span_builder = ExtendedSpanBuilder::new();
    let file_tokens = template_tokens_from_source(
        "[loop items |item|:
        [item]
    ]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let source_path = file_tokens.source_path;
    let mut context = new_constant_context(source_path, &path_fork);
    let mut type_environment = TypeEnvironment::new();
    let collection_type_id =
        type_environment.intern_collection(type_environment.builtins().string, None);
    let mut compatibility_cache = TypeCompatibilityCache::new();
    let mut type_interner = AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);
    let items = string_table.intern("items");

    context.add_var(
        Declaration {
            id: path_fork
                .try_intern_child(source_path, items)
                .expect("test path fits"),
            type_id: collection_type_id,
            type_syntax: None,
            value_mode: ValueMode::ImmutableOwned,
            value: DeclarationValue::Absent,
            binding_span: None,
            config_contract: None,
        },
        None,
        &path_fork,
    );

    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let diagnostic = Template::new_const_required_with_type_interner(
        &mut token_stream,
        source_path,
        &context,
        &mut type_interner,
        &mut expression_builder,
        &mut const_values,
        TemplatePosition::Value,
        crate::compiler_frontend::ast::templates::tir::TemplateReceivingEvidence::infer(),
        &mut string_table,
        &mut path_fork,
    )
    .expect_err("const-required loop should reject runtime collection source");
    let diagnostic = expect_template_diagnostic(diagnostic);

    assert_invalid_template_structure(
        &diagnostic,
        InvalidTemplateStructureReason::TemplateLoopSourceNotConst,
    );
}

#[test]
fn const_required_template_parent_joined_context_keeps_retained_collection_rejected() {
    // A const-required template parsed inside another constant context joins that parent's numeric
    // domain instead of owning it, so template construction must not drain its retained positions.
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let file_tokens = template_tokens_from_source(
        "[loop [10, 20] |item|:
        [item]
    ]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let source_path = file_tokens.source_path;
    let context = new_constant_context(source_path, &path_fork).new_expression_policy_context();
    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let diagnostic = Template::new_const_required(
        &mut token_stream,
        source_path,
        &context,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut path_fork,
    )
    .expect_err("a parent-joined const template should keep its retained collection header");
    let diagnostic = expect_template_diagnostic(diagnostic);

    assert_invalid_template_structure(
        &diagnostic,
        InvalidTemplateStructureReason::TemplateLoopSourceNotConst,
    );
}

#[test]
fn const_required_template_loop_reports_non_const_body() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut span_builder = ExtendedSpanBuilder::new();
    let file_tokens = template_tokens_from_source(
        "[loop 0 to 1 |i|:
        [value]
    ]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let source_path = file_tokens.source_path;
    let mut context = new_constant_context(source_path, &path_fork);
    let mut type_environment = TypeEnvironment::new();
    let mut compatibility_cache = TypeCompatibilityCache::new();
    let mut type_interner = AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);
    let value = string_table.intern("value");

    context.add_var(
        Declaration {
            id: path_fork
                .try_intern_child(source_path, value)
                .expect("test path fits"),
            type_id: builtin_type_ids::STRING,
            type_syntax: None,
            value_mode: ValueMode::ImmutableOwned,
            value: DeclarationValue::Absent,
            binding_span: None,
            config_contract: None,
        },
        None,
        &path_fork,
    );

    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let diagnostic = Template::new_const_required_with_type_interner(
        &mut token_stream,
        source_path,
        &context,
        &mut type_interner,
        &mut expression_builder,
        &mut const_values,
        TemplatePosition::Value,
        crate::compiler_frontend::ast::templates::tir::TemplateReceivingEvidence::infer(),
        &mut string_table,
        &mut path_fork,
    )
    .expect_err("const-required loop should reject runtime body content");
    let diagnostic = expect_template_diagnostic(diagnostic);

    assert_invalid_template_structure(
        &diagnostic,
        InvalidTemplateStructureReason::TemplateLoopBodyNotConst,
    );
}

#[test]
fn const_required_template_if_prepares_a_foldable_view_from_body_tir_roots() {
    // Construction owns the single const preparation, so the outcome it carries is the contract.
    // Asserting `Foldable` rather than "parsing returned Ok" proves the selected body was read
    // through its module-local TIR root and classified, not merely accepted.
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let construction = const_required_construction(
        "[if true:
            Visible
        ]",
        &mut expression_builder,
        &mut const_values,
    );

    assert_eq!(
        construction.preparation.outcome,
        TemplatePreparationOutcome::Foldable,
        "a const-required conditional over its module-local TIR body root should prepare as foldable"
    );
}

#[test]
fn const_required_template_loop_prepares_a_foldable_view_from_its_body_tir_root() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let construction = const_required_construction(
        "[loop 0 to 1 |i|:
            [i]
        ]",
        &mut expression_builder,
        &mut const_values,
    );

    assert_eq!(
        construction.preparation.outcome,
        TemplatePreparationOutcome::Foldable,
        "a const-required loop over its module-local TIR body root should prepare as foldable"
    );
}

#[cfg(feature = "benchmark_counters")]
#[test]
fn const_required_construction_preparation_is_reused_by_folding() {
    use crate::compiler_frontend::instrumentation::{
        AstCounter, lock_counter_test, reset_ast_counters, test_read_ast_counter,
    };

    let _guard = lock_counter_test();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let file_tokens = template_tokens_from_source(
        "[if true:
        Visible
    ]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let source_path = file_tokens.source_path;
    let context = new_constant_context(source_path, &path_fork);
    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");

    reset_ast_counters();
    let construction = Template::new_const_required(
        &mut token_stream,
        source_path,
        &context,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut path_fork,
    )
    .expect("const-required template should parse");
    let template = construction.template;
    let prepared = construction.preparation;
    if !matches!(prepared.outcome, TemplatePreparationOutcome::Foldable) {
        panic!("const-required test template should be foldable");
    }

    let mut fold_context = context.new_tir_fold_context(
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );
    let store = context.template_ir_store.borrow();
    let reference = template.tir_reference;
    let view = TirView::with_minimum_phase(
        &store,
        reference.root,
        reference.phase,
        TemplateTirPhase::Composed,
        reference.context,
    )
    .expect("const-required construction view should remain valid for folding");
    // This counter test asserts only the folded text shape.
    let TemplateFoldResult { emission, .. } =
        fold_prepared_template(&prepared, view, &mut fold_context)
            .expect("returned const-required preparation should fold");

    assert!(matches!(emission, TemplateEmission::Output(_)));
    assert_eq!(
        test_read_ast_counter(AstCounter::TirPreparationAttempts),
        1,
        "const-required construction and folding should prepare the view once"
    );
}

#[test]
fn const_required_template_loop_reports_expansion_limit() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, context, mut string_table) = parse_const_required_template(
        "[loop 0 through 10000 |i|:
            [i]
        ]",
        &mut expression_builder,
        &mut const_values,
    );

    let mut fold_context = context.new_tir_fold_context(
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );
    let error = fold_template_with_fold_context(
        &template,
        &context.template_ir_store,
        &mut fold_context,
        crate::compiler_frontend::ast::templates::tir::TemplatePreparationMode::ConstRequired,
    )
    .expect_err("const loop should enforce expansion limit");
    let TemplateError::Diagnostic(error) = error else {
        panic!("const loop expansion limit should remain a source diagnostic");
    };
    let error = compact_template_diagnostic(error);

    assert_invalid_template_structure(
        &error,
        InvalidTemplateStructureReason::TemplateConstLoopExpansionLimitExceeded { limit: 10_000 },
    );
}

#[test]
fn const_required_template_loop_uses_configured_expansion_limit() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, context, mut string_table) = parse_const_required_template(
        "[loop 0 through 10000 |i|:
            [if false:
                hidden
            ]
        ]",
        &mut expression_builder,
        &mut const_values,
    );

    let mut fold_context = context.new_tir_fold_context(
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );
    fold_context.template_const_loop_iteration_limit = 10_001;

    let folded = fold_template_with_fold_context(
        &template,
        &context.template_ir_store,
        &mut fold_context,
        crate::compiler_frontend::ast::templates::tir::TemplatePreparationMode::ConstRequired,
    )
    .expect("configured const loop limit should allow the loop");
    drop(fold_context);

    assert_eq!(string_table.resolve(folded), "");
}

#[test]
fn const_required_template_option_capture_present_folds_then_branch() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let context_scope = path_fork
        .try_intern_portable_path("main.moth/#const_template0", &mut string_table)
        .expect("test path fits");
    let context = new_constant_context(context_scope, &path_fork);

    let mut type_environment = TypeEnvironment::new();
    let string_type_id = type_environment.builtins().string;
    let option_string_type_id = type_environment.intern_option(string_type_id);
    let capture_name = string_table.intern("name");
    let capture_path = path_fork
        .try_intern_child(context_scope, capture_name)
        .expect("test path fits");
    let present_value = expression_builder
        .string_slice(
            &mut const_values,
            string_table.intern("Priya"),
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("string literal should construct")
        .id();
    let scrutinee = expression_builder
        .coerced(expression_builder.own(present_value), option_string_type_id)
        .expect("option coercion should construct")
        .id();

    let template = const_required_option_capture_template_with_direct_tir(
        scrutinee,
        &mut expression_builder,
        capture_name,
        capture_path,
        string_type_id,
        &context,
        &mut string_table,
    );

    {
        let store = context.template_ir_store.borrow();
        prepare_const_required_view_directly(&template, &store, &expression_builder, &const_values)
            .expect("present const option capture should validate");
    }

    let folded = fold_template_in_context(
        &template,
        &context,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );

    assert_eq!(string_table.resolve(folded), "Hello Priya");
}

#[test]
fn const_required_template_option_capture_absent_has_structural_no_output() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let context_scope = path_fork
        .try_intern_portable_path("main.moth/#const_template0", &mut string_table)
        .expect("test path fits");
    let context = new_constant_context(context_scope, &path_fork);

    let mut type_environment = TypeEnvironment::new();
    let string_type_id = type_environment.builtins().string;
    let capture_name = string_table.intern("name");
    let capture_path = path_fork
        .try_intern_child(context_scope, capture_name)
        .expect("test path fits");
    let scrutinee = expression_builder
        .option_none_with_type_id(
            &mut const_values,
            string_type_id,
            &mut type_environment,
            None,
        )
        .expect("absent option should construct")
        .id();

    let template = const_required_option_capture_template_with_direct_tir(
        scrutinee,
        &mut expression_builder,
        capture_name,
        capture_path,
        string_type_id,
        &context,
        &mut string_table,
    );

    {
        let store = context.template_ir_store.borrow();
        prepare_const_required_view_directly(&template, &store, &expression_builder, &const_values)
            .expect("absent const option capture should validate");
    }

    let folded = fold_template_in_context(
        &template,
        &context,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );

    assert_eq!(string_table.resolve(folded), "");
}

#[test]
fn const_required_template_option_capture_inlines_present_source_const() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut span_builder = ExtendedSpanBuilder::new();
    let file_tokens = template_tokens_from_source(
        "[if maybe_name is |name|:Hello [name]]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let source_path = file_tokens.source_path;
    let maybe_name = string_table.intern("maybe_name");

    let mut type_environment = TypeEnvironment::new();
    let string_type_id = type_environment.builtins().string;
    let option_string_type_id = type_environment.intern_option(string_type_id);
    let present_value = expression_builder
        .string_slice(
            &mut const_values,
            string_table.intern("Priya"),
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("string literal should construct")
        .id();
    let declaration = {
        let value = expression_builder
            .coerced(expression_builder.own(present_value), option_string_type_id)
            .expect("option coercion should construct")
            .id();
        make_test_variable(
            path_fork
                .try_intern_child(source_path, maybe_name)
                .expect("test path fits"),
            value,
            &expression_builder,
        )
    };
    let context = constant_template_context(&source_path, &[declaration], &path_fork);
    let mut compatibility_cache = TypeCompatibilityCache::new();
    let mut type_interner = AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);

    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let template = Template::new_const_required_with_type_interner(
        &mut token_stream,
        source_path,
        &context,
        &mut type_interner,
        &mut expression_builder,
        &mut const_values,
        TemplatePosition::Value,
        crate::compiler_frontend::ast::templates::tir::TemplateReceivingEvidence::infer(),
        &mut string_table,
        &mut path_fork,
    )
    .expect("const-required option capture should inline present source const")
    .template;
    let folded = fold_template_in_context(
        &template,
        &context,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );

    assert_eq!(string_table.resolve(folded), "Hello Priya");
}

#[test]
fn const_required_template_option_capture_reports_runtime_scrutinee_diagnostic() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut span_builder = ExtendedSpanBuilder::new();
    let file_tokens = template_tokens_from_source(
        "[if maybe_name is |name|: [name]]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let source_path = file_tokens.source_path;
    let mut context = new_constant_context(source_path, &path_fork);

    let mut type_environment = TypeEnvironment::new();
    let maybe_name_type_id = type_environment.intern_option(type_environment.builtins().string);
    let maybe_name = string_table.intern("maybe_name");
    let declaration = Declaration {
        id: path_fork
            .try_intern_child(source_path, maybe_name)
            .expect("test path fits"),
        type_id: maybe_name_type_id,
        type_syntax: None,
        value_mode: ValueMode::ImmutableOwned,
        value: DeclarationValue::Absent,
        binding_span: None,
        config_contract: None,
    };
    context.add_var(declaration, None, &path_fork);

    let mut compatibility_cache = TypeCompatibilityCache::new();
    let mut type_interner = AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);
    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let diagnostic = Template::new_const_required_with_type_interner(
        &mut token_stream,
        source_path,
        &context,
        &mut type_interner,
        &mut expression_builder,
        &mut const_values,
        TemplatePosition::Value,
        crate::compiler_frontend::ast::templates::tir::TemplateReceivingEvidence::infer(),
        &mut string_table,
        &mut path_fork,
    )
    .expect_err("const-required option capture should be deferred");
    let diagnostic = expect_template_diagnostic(diagnostic);

    assert_invalid_template_structure(
        &diagnostic,
        InvalidTemplateStructureReason::TemplateOptionCaptureConstDeferred,
    );
}

#[test]
fn const_required_template_if_rejects_runtime_local_condition() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut span_builder = ExtendedSpanBuilder::new();
    let file_tokens = template_tokens_from_source(
        "[if show_banner: Visible]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let source_path = file_tokens.source_path;
    let mut context = new_constant_context(source_path, &path_fork);
    let show_banner = string_table.intern("show_banner");
    context.add_var(
        Declaration {
            id: path_fork
                .try_intern_child(source_path, show_banner)
                .expect("test path fits"),
            type_id: builtin_type_ids::BOOL,
            type_syntax: None,
            value_mode: ValueMode::ImmutableOwned,
            value: DeclarationValue::Absent,
            binding_span: None,
            config_contract: None,
        },
        None,
        &path_fork,
    );

    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let diagnostic = Template::new_const_required(
        &mut token_stream,
        source_path,
        &context,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut path_fork,
    )
    .expect_err("const-required template if should reject runtime local condition");
    let diagnostic = expect_template_diagnostic(diagnostic);

    assert_invalid_template_structure(
        &diagnostic,
        InvalidTemplateStructureReason::TemplateIfConditionNotConst,
    );
}

#[test]
fn const_required_template_if_validates_selector_through_tir_view_overlay() {
    let mut path_fork = PathInternerFork::empty();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (mut template, context, mut string_table) = parse_const_required_template(
        "[if true:
            Visible
        ]",
        &mut expression_builder,
        &mut const_values,
    );

    let mut store = context.template_ir_store.borrow_mut();
    let site_id = find_first_conditional_selector_site_id(&template, &store)
        .expect("parsed const-required conditional should have a selector site");

    let override_span = synthetic_source_span(99, 103);
    let runtime_condition = expression_builder
        .reference_with_type_id(
            path_fork
                .try_intern_portable_path("runtime_condition", &mut string_table)
                .expect("test path fits"),
            builtin_type_ids::BOOL,
            Some(override_span),
            ValueMode::ImmutableReference,
        )
        .expect("runtime condition reference should construct")
        .id();

    install_expression_overlay_on_template(&mut template, &mut store, site_id, runtime_condition);

    drop(store);
    let store = context.template_ir_store.borrow();
    let error =
        prepare_const_required_view_directly(&template, &store, &expression_builder, &const_values)
            .expect_err("TirView overlay should make the conditional selector non-const");
    let TemplateError::Diagnostic(error) = error else {
        panic!("non-const conditional should remain a source diagnostic");
    };
    let error = compact_template_diagnostic(error);

    assert_invalid_template_structure(
        &error,
        InvalidTemplateStructureReason::TemplateIfConditionNotConst,
    );
    assert!(matches!(
        error.first().expect("source diagnostic should have one record").primary_site(),
        SiteRef::Local(span) if span == override_span
    ));
}

#[test]
fn const_required_template_loop_validates_header_through_tir_view_overlay() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (mut template, context, _string_table) = parse_const_required_template(
        "[loop false:
            body
        ]",
        &mut expression_builder,
        &mut const_values,
    );

    let mut store = context.template_ir_store.borrow_mut();
    let site_id = find_first_loop_header_site_id(&template, &store)
        .expect("parsed const-required conditional loop should have a header site");

    let override_span = synthetic_source_span(99, 103);
    let const_true_condition = expression_builder
        .bool(
            &mut const_values,
            true,
            Some(override_span),
            ValueMode::ImmutableOwned,
        )
        .expect("const true condition should construct")
        .id();

    install_expression_overlay_on_template(
        &mut template,
        &mut store,
        site_id,
        const_true_condition,
    );

    drop(store);
    let store = context.template_ir_store.borrow();
    let error =
        prepare_const_required_view_directly(&template, &store, &expression_builder, &const_values)
            .expect_err("TirView overlay should turn the conditional loop into const true");
    let TemplateError::Diagnostic(error) = error else {
        panic!("non-const loop should remain a source diagnostic");
    };
    let error = compact_template_diagnostic(error);

    assert_invalid_template_structure(
        &error,
        InvalidTemplateStructureReason::TemplateConditionalLoopConstTrue,
    );
    assert!(matches!(
        error.first().expect("source diagnostic should have one record").primary_site(),
        SiteRef::Local(span) if span == override_span
    ));
}

#[test]
fn const_required_validation_reports_missing_effective_node_as_internal_error() {
    // A const-required template whose root node has been corrupted to reference
    // a non-existent node must propagate the missing-node error through the
    // internal-error lane instead of silently returning success.
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (mut template, context, _string_table) = parse_const_required_template(
        "[if true: body]",
        &mut expression_builder,
        &mut const_values,
    );
    let source_template_id = template.tir_reference.root;

    let malformed_template_id = {
        let store_handle = context.template_ir_store();
        let mut store = store_handle.borrow_mut();
        let mut malformed_template = store
            .get_template(source_template_id)
            .cloned()
            .expect("parsed template should exist in its registered store");
        malformed_template.root = TemplateIrNodeId::new(store.node_count() + 1);
        store.push_template(malformed_template)
    };
    template.tir_reference.root = malformed_template_id;

    let store = context.template_ir_store.borrow();
    let error =
        prepare_const_required_view_directly(&template, &store, &expression_builder, &const_values)
            .expect_err("missing root node should be an internal error, not a silent success");

    let TemplateError::Infrastructure(error) = error else {
        panic!("missing effective node should remain an infrastructure error");
    };
    let error = &error.primary;
    assert!(
        error.message.contains("does not exist in the module store"),
        "error message should mention missing node, got: {}",
        error.message
    );
}

#[test]
fn const_required_validation_ignores_referenced_child_expression_overlay() {
    let mut path_fork = PathInternerFork::empty();
    // The recursive template first evaluates a structurally const conditional, then
    // references itself with an expression overlay that would make the selector
    // runtime-only if imported. Structural transitions deliberately retain the
    // parent expression authority, so the referenced overlay is ignored and the
    // exact child view is a real cycle after the structural selector is checked.
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (valid_template, context, mut string_table) = parse_const_required_template(
        "[if true: body]",
        &mut expression_builder,
        &mut const_values,
    );

    let valid_conditional_root = {
        let store_handle = context.template_ir_store();
        let store = store_handle.borrow();
        store
            .get_template(valid_template.tir_reference.root)
            .expect("parsed const template should exist")
            .root
    };
    let const_context = valid_template.tir_reference.context;

    let non_const_context = {
        let mut store = context.template_ir_store.borrow_mut();
        let site_id = find_first_conditional_selector_site_id(&valid_template, &store)
            .expect("child conditional should have a selector site");

        let non_const_condition = expression_builder
            .reference_with_type_id(
                path_fork
                    .try_intern_portable_path("runtime_condition", &mut string_table)
                    .expect("test path fits"),
                builtin_type_ids::BOOL,
                None,
                ValueMode::ImmutableReference,
            )
            .expect("runtime condition reference should construct")
            .id();

        let overlay_id = store
            .allocate_expression_overlay(TirExpressionOverlay {
                overrides: vec![(site_id, non_const_condition)],
            })
            .expect("test overlay allocation");
        TemplateViewContext {
            expression_overlay: Some(overlay_id),
            slot_resolution: None,
        }
    };

    let location = None;
    let recursive_template_id = {
        let store_handle = context.template_ir_store();
        let mut store = store_handle.borrow_mut();
        let recursive_template_id = TemplateIrId::new(store.template_count());
        let recursive_root = recursive_template_id;

        let recursive_child_reference = TemplateTirChildReference::new(
            recursive_root,
            TemplateTirPhase::Finalized,
            non_const_context,
        );

        let mut builder = TemplateIrBuilder::new(&mut store);
        let recursive_child =
            builder.push_child_template_node_with_reference(recursive_child_reference, location);
        let root =
            builder.push_sequence_node(vec![valid_conditional_root, recursive_child], location);
        let built_template_id = builder.finish_template(
            root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            location,
        );
        assert_eq!(
            built_template_id, recursive_template_id,
            "recursive fixture must reference the template allocated next"
        );

        recursive_template_id
    };

    let recursive_template = Template {
        tir_reference: TemplateTirReference {
            root: recursive_template_id,
            phase: TemplateTirPhase::Finalized,
            context: const_context,
        },
        span: None,
        body_only_directive_span: None,
    };

    let store = context.template_ir_store.borrow();
    let error = prepare_const_required_view_directly(
        &recursive_template,
        &store,
        &expression_builder,
        &const_values,
    )
    .expect_err("exact-view child cycles must be InfrastructureFailure");
    let TemplateError::Infrastructure(error) = error else {
        panic!("exact-view child cycles must stay on the infrastructure lane, got {error:?}");
    };
    let error = &error.primary;
    assert_eq!(error.kind, InfrastructureFailureKind::Internal);
    assert!(
        error.message.contains("re-entered while still active"),
        "cycle error should name exact-view re-entry, got: {}",
        error.message
    );
    assert!(
        !error.message.contains("runtime_condition"),
        "structural validation must not import the child's expression overlay"
    );
}

#[test]
fn runtime_template_if_allows_unresolved_slot_through_tir_view() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, context, _string_table) = parse_runtime_template_without_validation(
        "[if true:\n            [from]\n        ]",
        &mut expression_builder,
        &mut const_values,
    );

    let store = context.template_ir_store.borrow();
    validate_runtime_template_control_flow_slot_artifacts(&template, &store, &expression_builder)
        .expect("receiver from markers may remain inside runtime control flow");
}

#[test]
fn runtime_template_if_rejects_unresolved_insert_through_tir_view() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, context, _string_table) = parse_runtime_template_without_validation(
        "[if true:\n            [in style: color: red;]\n        ]",
        &mut expression_builder,
        &mut const_values,
    );

    let store = context.template_ir_store.borrow();
    let expected_span = find_first_conditional_span(&template, &store)
        .expect("runtime conditional should have a stable source span");

    let error = validate_runtime_template_control_flow_slot_artifacts(
        &template,
        &store,
        &expression_builder,
    )
    .expect_err("TirView path should report the escaped insert in the conditional body");

    let TemplateError::Diagnostic(diagnostic) = error else {
        panic!("unresolved runtime insert should remain a source diagnostic");
    };
    let diagnostic = compact_template_diagnostic(diagnostic);
    assert_invalid_template_structure(
        &diagnostic,
        InvalidTemplateStructureReason::RuntimeControlFlowUnresolvedInsert,
    );
    assert!(matches!(
        diagnostic.first().expect("source diagnostic should have one record").primary_site(),
        SiteRef::Local(span) if span == expected_span
    ));
}

#[test]
fn runtime_template_if_allows_resolved_slot_through_tir_view_overlay() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (mut template, context, _string_table) = parse_runtime_template_without_validation(
        "[if true:\n            [from]\n        ]",
        &mut expression_builder,
        &mut const_values,
    );

    let mut store = context.template_ir_store.borrow_mut();
    let (occurrence_id, key) = find_first_slot_occurrence_id(&template, &store)
        .expect("parsed runtime conditional body should contain a slot occurrence");

    install_slot_resolution_overlay_on_template(
        &mut template,
        &mut store,
        occurrence_id,
        TirSlotResolution::missing(key),
    );

    drop(store);
    let store = context.template_ir_store.borrow();
    validate_runtime_template_control_flow_slot_artifacts(&template, &store, &expression_builder)
        .expect("resolved slot overlay should suppress the unresolved-slot artifact");
}

#[test]
fn runtime_validation_uses_nested_child_overlay_identity() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (mut child_template, context, _string_table) = parse_runtime_template_without_validation(
        "[if true:\n            [from]\n        ]",
        &mut expression_builder,
        &mut const_values,
    );

    {
        let mut store = context.template_ir_store.borrow_mut();
        let (occurrence_id, key) = find_first_slot_occurrence_id(&child_template, &store)
            .expect("nested runtime child should contain a slot occurrence");
        install_slot_resolution_overlay_on_template(
            &mut child_template,
            &mut store,
            occurrence_id,
            TirSlotResolution::missing(key),
        );
    }

    let location = None;
    let child_reference = TemplateTirChildReference::new(
        child_template.tir_reference.root,
        child_template.tir_reference.phase,
        child_template.tir_reference.context,
    );
    let parent_template_id = {
        let store_handle = context.template_ir_store();
        let mut store = store_handle.borrow_mut();
        let mut builder = TemplateIrBuilder::new(&mut store);
        let child_node = builder.push_child_template_node_with_reference(child_reference, location);
        let root = builder.push_sequence_node(vec![child_node], location);
        builder.finish_template(
            root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            location,
        )
    };
    let parent_context = TemplateViewContext::default();
    let parent_template = Template {
        tir_reference: TemplateTirReference {
            root: parent_template_id,
            phase: TemplateTirPhase::Finalized,
            context: parent_context,
        },
        span: None,
        body_only_directive_span: None,
    };

    let store = context.template_ir_store.borrow();
    validate_runtime_template_control_flow_slot_artifacts(
        &parent_template,
        &store,
        &expression_builder,
    )
    .expect("nested child validation should use the child's resolved-slot overlay");
}

#[test]
fn runtime_validation_reports_missing_root_node_as_internal_error() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (mut template, context, _string_table) = parse_runtime_template_without_validation(
        "[if true: body]",
        &mut expression_builder,
        &mut const_values,
    );
    let source_template_id = template.tir_reference.root;

    let malformed_template_id = {
        let store_handle = context.template_ir_store();
        let mut store = store_handle.borrow_mut();
        let mut malformed_template = store
            .get_template(source_template_id)
            .cloned()
            .expect("parsed template should exist in its registered store");
        malformed_template.root = TemplateIrNodeId::new(store.node_count() + 1);
        store.push_template(malformed_template)
    };
    template.tir_reference.root = malformed_template_id;

    let store = context.template_ir_store.borrow();
    let error = validate_runtime_template_control_flow_slot_artifacts(
        &template,
        &store,
        &expression_builder,
    )
    .expect_err("missing root node should be an internal error");

    assert_internal_template_error_contains(error, "does not exist in the store");
}

#[test]
fn runtime_validation_reports_missing_view_context_as_internal_error() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (mut template, context, _string_table) = parse_runtime_template_without_validation(
        "[if true: body]",
        &mut expression_builder,
        &mut const_values,
    );
    template.tir_reference.context = TemplateViewContext {
        expression_overlay: Some(TirExpressionOverlayId::new(999)),
        ..TemplateViewContext::default()
    };

    let store = context.template_ir_store.borrow();
    let error = validate_runtime_template_control_flow_slot_artifacts(
        &template,
        &store,
        &expression_builder,
    )
    .expect_err("missing view context should be an internal error");

    assert_internal_template_error_contains(error, "expression overlay");
}
