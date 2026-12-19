use super::*;
use crate::compiler_frontend::ast::ast_nodes::Declaration;
use crate::compiler_frontend::ast::ast_nodes::DeclarationValue;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::templates::template_build_state::TemplateBuildState;
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBodyParseMode, TemplateControlFlowValidationMode, TemplateLoopHeader,
    TemplateLoopHeaderDraft,
};
use crate::compiler_frontend::ast::templates::template_head_parser::{
    TemplateHeadParseRequest, parse_template_head,
};
use crate::compiler_frontend::ast::templates::tir::{
    ConstructionOutput, TemplateConstructionContext,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_messages::InvalidTemplateStructureReason;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations::UnknownValueNameView;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::{
    InvalidTemplateStructureCode, InvalidTemplateStructureView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::type_coercion::compatibility::TypeCompatibilityCache;
use crate::compiler_frontend::value_mode::ValueMode;

#[test]
fn template_option_capture_binding_is_scoped_to_selected_body() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let file_tokens = template_tokens_from_source(
        "[:
    [if maybe_name is |name|:
        [name]
    ]
    [name]
]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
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
    let mut context = runtime_template_context(
        &source_path.clone(),
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
        &mut path_fork,
    );

    let mut type_environment = TypeEnvironment::new();
    let maybe_name_type_id = type_environment.intern_option(type_environment.builtins().string);
    let mut compatibility_cache = TypeCompatibilityCache::new();
    let mut type_interner = AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);

    let maybe_name = string_table.intern("maybe_name");
    let capture_name = string_table.intern("name");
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

    let diagnostic = Template::new_with_type_interner(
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
    .expect_err("option-present capture should not escape its selected body");
    let diagnostic = expect_template_diagnostic(diagnostic);

    let diagnostic = diagnostic
        .first()
        .expect("unknown-name failure should compact to one record");
    assert_eq!(diagnostic.descriptor().code, "MOTH-RULE-0034");
    let facts = diagnostic
        .family_view::<UnknownValueNameView>()
        .expect("unknown-value-name failure should retain typed facts");
    assert_eq!(facts.name, capture_name);
}

#[test]
fn match_style_template_if_is_rejected() {
    let diagnostic = parse_template_error("[if true is: Visible]");

    let facts = diagnostic
        .first()
        .expect("invalid structure failure should compact to one record")
        .family_view::<InvalidTemplateStructureView>()
        .expect("invalid structure should retain typed facts");
    assert_eq!(
        facts.reason,
        InvalidTemplateStructureCode::TemplateMatchStyleControlFlowUnsupported
    );
}

#[test]
fn template_loop_composition_formats_body_without_repeating_shared_head_prefix() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, context, string_table) = parse_control_flow_template_after_composition(
        "[..\"prefix\", $md, loop 0 to 3 |i|:
            # Item
        ]",
        &mut expression_builder,
        &mut const_values,
    );

    let loop_node = expect_loop_node(&template, &context);

    assert_body_node_static_contains(
        loop_aggregate_wrapper_node(loop_node, &context),
        &context,
        &string_table,
        &expression_builder,
        &const_values,
        "prefix",
    );
    assert_body_node_static_contains(
        loop_body_node(loop_node, &context),
        &context,
        &string_table,
        &expression_builder,
        &const_values,
        "<h1>Item</h1>",
    );
    assert_body_node_static_excludes(
        loop_body_node(loop_node, &context),
        &context,
        &string_table,
        &expression_builder,
        &const_values,
        "prefix",
    );
}

fn assert_slot_loop_source_parts(
    template: &Template,
    context: &ScopeContext,
    expected_key: SlotKey,
    expected_item: bool,
    expected_index: bool,
) {
    let loop_node = expect_loop_node(template, context);
    let store = context.template_ir_store.borrow();
    let node = store.get_node(loop_node).expect("loop node should exist");
    let TemplateIrNodeKind::Loop {
        header,
        slot_source,
        ..
    } = &node.kind
    else {
        panic!("expected Loop node");
    };
    let TemplateLoopHeader::SlotCollection { bindings } = header else {
        panic!("expected a slot-collection loop header");
    };
    assert_eq!(bindings.item.is_some(), expected_item);
    assert_eq!(bindings.index.is_some(), expected_index);

    let source = slot_source
        .as_ref()
        .expect("slot loop should carry a TIR-local source child");
    assert_eq!(source.key, expected_key);
    if let Some(item) = bindings.item.as_ref() {
        assert_eq!(item.type_id, source.element_type);
    }
    let TemplateIrNodeKind::ChildTemplate { reference, .. } = &store
        .get_node(source.source)
        .expect("source child node should exist")
        .kind
    else {
        panic!("expected a ChildTemplate source node");
    };
    let source_template = store
        .get_template(reference.root)
        .expect("source child template should exist");
    assert_eq!(
        source_template.output,
        ConstructionOutput::Ordered {
            collection_type: source.collection_type,
            element_type: source.element_type,
        }
    );
    let TemplateIrNodeKind::Sequence { children } = &store
        .get_node(source_template.root)
        .expect("source root should exist")
        .kind
    else {
        panic!("expected a sequence source root");
    };
    assert_eq!(children.len(), 1);
    let TemplateIrNodeKind::Slot { placeholder } = &store
        .get_node(children[0])
        .expect("source slot node should exist")
        .kind
    else {
        panic!("expected one slot placeholder inside the source root");
    };
    assert_eq!(placeholder.key, expected_key);
    assert!(
        placeholder.default.is_none(),
        "a slot loop source occurrence has no fallback default"
    );
}

fn assert_slot_loop_diagnostic(
    source: &str,
    reason: InvalidTemplateStructureReason,
    expected_text: &str,
) {
    let diagnostic = parse_template_error(source);
    assert_invalid_template_structure(&diagnostic, reason);
    let view = diagnostic
        .first()
        .expect("slot-loop diagnostic should compact to one record");
    let SiteRef::Local(span) = view.primary_site() else {
        panic!("slot-loop diagnostic should retain a local source span");
    };
    let range = span
        .local()
        .inline_range()
        .expect("short slot-loop diagnostic span should be inline");
    assert_eq!(
        &source[range.start() as usize..range.end() as usize],
        expected_text
    );
}

#[test]
fn control_flow_suffix_slot_loop_default_key_parses() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, context, _string_table) = parse_runtime_template_without_validation(
        "[loop from [String] |item|:[item]]",
        &mut expression_builder,
        &mut const_values,
    );

    assert_slot_loop_source_parts(&template, &context, SlotKey::Default, true, false);
}

#[test]
fn control_flow_suffix_slot_loop_named_key_parses() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, context, mut string_table) = parse_runtime_template_without_validation(
        "[loop from rows [String] |row, index|:[row][index]]",
        &mut expression_builder,
        &mut const_values,
    );
    let key = SlotKey::Named(string_table.intern("rows"));

    assert_slot_loop_source_parts(&template, &context, key, true, true);
}

#[test]
fn control_flow_suffix_slot_loop_positional_key_parses() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, context, _string_table) = parse_runtime_template_without_validation(
        "[loop from 1 [String] |label|:[label]]",
        &mut expression_builder,
        &mut const_values,
    );

    assert_slot_loop_source_parts(&template, &context, SlotKey::Positional(1), true, false);
}

#[test]
fn control_flow_suffix_slot_loop_diagnostics_have_expected_reasons_and_spans() {
    for (source, reason, expected) in [
        (
            "[loop from [] |item|:[item]]",
            InvalidTemplateStructureReason::SlotLoopMissingCollectionType,
            "[]",
        ),
        (
            "[loop from rows [String = I32] |row|:[row]]",
            InvalidTemplateStructureReason::SlotLoopMapSource,
            "[String = I32]",
        ),
        (
            "[loop from rows [4 String] |row|:[row]]",
            InvalidTemplateStructureReason::SlotLoopFixedCapacitySource,
            "[4 String]",
        ),
        (
            "[loop from rows [String] = \"fallback\" |row|:[row]]",
            InvalidTemplateStructureReason::SlotLoopFallbackNotAllowed,
            "=",
        ),
        (
            "[loop from rows [String] by 2 |row|:[row]]",
            InvalidTemplateStructureReason::SlotLoopStepNotSupported,
            "by",
        ),
    ] {
        assert_slot_loop_diagnostic(source, reason, expected);
    }
}

#[test]
fn control_flow_suffix_ordinary_loop_over_from_binding_is_unchanged() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let file_tokens = template_tokens_from_source(
        "[loop from |x|:[x]]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let source_path = file_tokens.source_path;
    let mut context = new_constant_context(source_path, &path_fork);
    let mut type_environment = TypeEnvironment::new();
    let collection_type =
        type_environment.intern_collection(type_environment.builtins().string, None);
    let mut compatibility_cache = TypeCompatibilityCache::new();
    let mut type_interner = AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);
    let from_name = string_table.intern("from");
    context.add_var(
        Declaration {
            id: path_fork
                .try_intern_child(source_path, from_name)
                .expect("test path fits"),
            type_id: collection_type,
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
        .expect("test token stream should start at the template opener");
    let mut build_state = TemplateBuildState::new();
    let mut construction_context = TemplateConstructionContext::new(
        context.template_ir_store.clone(),
        Some(token_stream.current_span()),
    );
    construction_context.set_output(ConstructionOutput::Text);
    let opening_span = Some(token_stream.current_span());
    let parsed_head = parse_template_head(
        &mut token_stream,
        TemplateHeadParseRequest {
            context: &context,
            type_interner: &mut type_interner,
            expression_builder: &mut expression_builder,
            const_values: &mut const_values,
            build_state: &mut build_state,
            construction_context: &mut construction_context,
            control_flow_validation: TemplateControlFlowValidationMode::RuntimeCapable,
            string_table: &mut string_table,
            path_fork: &mut path_fork,
            opening_span,
            single_expression_child: false,
            position: TemplatePosition::Value,
        },
    )
    .expect("ordinary loop over a declared `from` binding should still parse");

    let TemplateBodyParseMode::Loop(input) = parsed_head.body_mode else {
        panic!("ordinary loop over `from` should keep its loop body mode");
    };
    let TemplateLoopHeaderDraft::Concrete(TemplateLoopHeader::Collection { bindings, .. }) =
        &input.header
    else {
        panic!("ordinary loop over `from` should keep its collection header");
    };
    assert!(bindings.item.is_some());
    assert!(bindings.index.is_none());
}
