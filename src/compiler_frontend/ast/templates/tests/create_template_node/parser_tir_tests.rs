use super::*;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::templates::styles::markdown::markdown_formatter;
use crate::compiler_frontend::ast::templates::template::Template;
use crate::compiler_frontend::ast::templates::template::{
    SlotKey, Style, TemplateSegmentOrigin, TemplateType,
};
use crate::compiler_frontend::ast::templates::template_build_state::TemplateBuildState;
use crate::compiler_frontend::ast::templates::template_control_flow::TemplateControlFlowValidationMode;
use crate::compiler_frontend::ast::templates::template_head_parser::{
    TemplateHeadParseRequest, parse_template_head,
};
use crate::compiler_frontend::ast::templates::template_render_units::install_formatted_tir_reference_for_linear_template;
use crate::compiler_frontend::ast::templates::tir::{
    TemplateIrBuilder, TemplateIrId, TemplateIrNodeId, TemplateIrNodeKind, TemplateIrSummary,
    TemplateTirPhase, TemplateTirReference, TemplateViewContext,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::{ContextKind, ScopeContext, TopLevelDeclarationTable};
use crate::compiler_frontend::source::{SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

fn parse_template(
    source: &str,
    string_table: &mut StringTable,
    span_builder: &mut ExtendedSpanBuilder,
    path_fork: &mut PathInternerFork,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
) -> (Template, Rc<RefCell<TemplateIrStore>>) {
    let file_tokens = template_tokens_from_source(source, string_table, span_builder, path_fork);
    let source_path = file_tokens.source_path;
    let context = new_constant_context(source_path, path_fork);
    let template_ir_store = context.template_ir_store();
    let canonical_owner = file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut token_stream = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    token_stream
        .set_position(file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");

    let template = Template::new(
        &mut token_stream,
        source_path,
        &context,
        expression_builder,
        const_values,
        vec![],
        string_table,
        path_fork,
    )
    .expect("template should parse");

    (template, template_ir_store)
}

fn parse_const_required_template(
    source: &str,
    string_table: &mut StringTable,
    span_builder: &mut ExtendedSpanBuilder,
    path_fork: &mut PathInternerFork,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
) -> (Template, Rc<RefCell<TemplateIrStore>>) {
    let file_tokens = template_tokens_from_source(source, string_table, span_builder, path_fork);
    let source_path = file_tokens.source_path;
    let context = new_constant_context(source_path, path_fork);
    let template_ir_store = context.template_ir_store();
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
        expression_builder,
        const_values,
        vec![],
        string_table,
        path_fork,
    )
    .expect("const-required template should parse")
    .template;

    (template, template_ir_store)
}

fn tir_root_child_ids(template: &Template, store: &TemplateIrStore) -> Vec<TemplateIrNodeId> {
    let template_id = template.tir_reference.root;
    let template_ir = store
        .get_template(template_id)
        .expect("parser TIR template should exist");
    let root = store
        .get_node(template_ir.root)
        .expect("parser TIR root should exist");
    let children = match &root.kind {
        TemplateIrNodeKind::Sequence { children } => children,
        other => panic!("expected parser TIR sequence root, found {other:?}"),
    };

    children.to_owned()
}

fn parser_tir_texts(
    template: &Template,
    store: &TemplateIrStore,
    string_table: &StringTable,
) -> Vec<String> {
    tir_root_child_ids(template, store)
        .iter()
        .map(|child_id| parser_tir_text(*child_id, store, string_table))
        .collect()
}

fn parser_tir_text(
    node_id: TemplateIrNodeId,
    store: &TemplateIrStore,
    string_table: &StringTable,
) -> String {
    let node = store
        .get_node(node_id)
        .expect("parser TIR child should exist");
    match &node.kind {
        TemplateIrNodeKind::Text { text, .. } => string_table.resolve(*text).to_owned(),
        other => panic!("expected parser TIR text node, found {other:?}"),
    }
}

fn parser_tir_root_child_origins(
    template: &Template,
    store: &TemplateIrStore,
) -> Vec<TemplateSegmentOrigin> {
    tir_root_child_ids(template, store)
        .iter()
        .map(|child_id| {
            let node = store
                .get_node(*child_id)
                .expect("parser TIR child should exist");
            match &node.kind {
                TemplateIrNodeKind::Text { origin, .. }
                | TemplateIrNodeKind::DynamicExpression { origin, .. } => *origin,
                other => panic!("expected origin-carrying node, found {other:?}"),
            }
        })
        .collect()
}

#[test]
fn parser_tir_owns_contiguous_literal_body_text() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[:\nalpha\nbeta]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    assert_eq!(
        parser_tir_texts(&template, &store, &string_table),
        vec!["alpha\nbeta"],
        "simple finalized parser TIR should hold whitespace-normalized body text"
    );
}

#[test]
fn parser_tir_records_quoted_and_raw_markers_as_body_text() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[: \"quoted\" `raw` plain]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    assert_eq!(
        parser_tir_texts(&template, &store, &string_table),
        vec![" \"quoted\" `raw` plain"]
    );
}

#[test]
fn template_tir_folds_nested_child_as_child_template_boundary() {
    // A foldable nested child template remains a `ChildTemplate` TIR boundary because the
    // TIR formatter is authoritative for child-template output.
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[: before [: child] after]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    let children = tir_root_child_ids(&template, &store);
    assert_eq!(
        children.len(),
        3,
        "parser TIR root should keep leading text, child-template boundary, and trailing text"
    );
    assert_eq!(
        parser_tir_text(children[0], &store, &string_table),
        " before "
    );
    assert!(
        matches!(
            store
                .get_node(children[1])
                .expect("middle child node should exist")
                .kind,
            TemplateIrNodeKind::ChildTemplate { .. }
        ),
        "foldable nested child should remain a ChildTemplate TIR boundary"
    );
    assert_eq!(
        parser_tir_text(children[2], &store, &string_table),
        " after"
    );

    let rendered = folded_template_output("[: before [: child] after]");
    assert_eq!(
        rendered, " before  child after",
        "final folded output for a child-template boundary must match linear text"
    );
}

/// Returns the root node kind of a template's finalized parser TIR entry.
fn parser_tir_root_kind<'store>(
    template: &Template,
    store: &'store TemplateIrStore,
) -> &'store TemplateIrNodeKind {
    let template_id = template.tir_reference.root;
    let template_ir = store
        .get_template(template_id)
        .expect("parser TIR template should exist");

    &store
        .get_node(template_ir.root)
        .expect("parser TIR root should exist")
        .kind
}

/// Returns the kind of the control-flow root node, whether the template root
/// is the control-flow node directly or a `Sequence` wrapping a single
/// control-flow child.
///
/// WHAT: after render-unit preparation, refreshed control-flow templates
///       finalize with the `Conditional` or `Loop` node as the direct root.
///       Templates that still carry a prefix or were not refreshed keep a
///       `Sequence`-wrapped root. This helper abstracts over both shapes so
///       tests can assert on the control-flow node without knowing which
///       root shape the template took.
fn parser_tir_control_flow_root_kind<'store>(
    template: &Template,
    store: &'store TemplateIrStore,
) -> &'store TemplateIrNodeKind {
    match parser_tir_root_kind(template, store) {
        kind @ (TemplateIrNodeKind::Conditional { .. } | TemplateIrNodeKind::Loop { .. }) => kind,
        TemplateIrNodeKind::Sequence { children } => {
            assert_eq!(
                children.len(),
                1,
                "expected parser TIR root to have exactly one child, found {children:?}"
            );
            &store
                .get_node(children[0])
                .expect("parser TIR control-flow node should exist")
                .kind
        }
        other => panic!("expected parser TIR control-flow root, found {other:?}"),
    }
}

/// Returns the child node IDs of a sequence node, panicking if the node is not
/// a sequence.
fn sequence_child_ids(node_id: TemplateIrNodeId, store: &TemplateIrStore) -> Vec<TemplateIrNodeId> {
    match &store.get_node(node_id).expect("node should exist").kind {
        TemplateIrNodeKind::Sequence { children } => children.to_owned(),
        other => panic!("expected sequence node, found {other:?}"),
    }
}

/// Returns true when the TIR subtree rooted at `node_id` contains an
/// `AggregateOutput` marker node.
///
/// WHAT: loop aggregate wrappers are sequences of wrapper content with a
///       single internal aggregate-output marker. This helper lets tests assert
///       that the installed wrapper subtree carries the marker.
fn tir_subtree_contains_aggregate_output(
    node_id: TemplateIrNodeId,
    store: &TemplateIrStore,
) -> bool {
    let node = store.get_node(node_id).expect("node should exist");
    match &node.kind {
        TemplateIrNodeKind::AggregateOutput => true,
        TemplateIrNodeKind::RetainedNumericIntake(_) => false,
        TemplateIrNodeKind::Sequence { children } => children
            .iter()
            .any(|child_id| tir_subtree_contains_aggregate_output(*child_id, store)),
        TemplateIrNodeKind::SuppliedGuard { body, .. } => {
            tir_subtree_contains_aggregate_output(*body, store)
        }
        TemplateIrNodeKind::Text { .. } | TemplateIrNodeKind::DynamicExpression { .. } => false,
        other => panic!("unexpected node in aggregate wrapper subtree: {other:?}"),
    }
}

#[test]
fn template_tir_records_child_template_in_conditional_body() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[if true:before [:child] after]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    let body = match parser_tir_control_flow_root_kind(&template, &store) {
        TemplateIrNodeKind::Conditional { body, .. } => *body,
        other => panic!("expected parser TIR Conditional node, found {other:?}"),
    };

    let body_children = sequence_child_ids(body, &store);
    assert_eq!(body_children.len(), 3);
    assert!(matches!(
        store.get_node(body_children[0]).map(|n| &n.kind),
        Some(TemplateIrNodeKind::Text { .. })
    ));
    assert!(matches!(
        store.get_node(body_children[1]).map(|n| &n.kind),
        Some(TemplateIrNodeKind::ChildTemplate { .. })
    ));
    assert!(matches!(
        store.get_node(body_children[2]).map(|n| &n.kind),
        Some(TemplateIrNodeKind::Text { .. })
    ));
}

/// Finds the conditional body after render-unit preparation moves a shared
/// head prefix into it.
fn conditional_body_from_root(template: &Template, store: &TemplateIrStore) -> TemplateIrNodeId {
    let template_id = template.tir_reference.root;
    let template_ir = store
        .get_template(template_id)
        .expect("parser TIR template should exist");
    let root = store
        .get_node(template_ir.root)
        .expect("parser TIR root should exist");

    // After render-unit preparation, refreshed control-flow templates finalize
    // with the Conditional as the direct root. A Sequence-wrapped root remains
    // possible when the template has other root children.
    let conditional_node_id = match &root.kind {
        TemplateIrNodeKind::Conditional { .. } => template_ir.root,
        TemplateIrNodeKind::Sequence { children } => children
            .iter()
            .copied()
            .find(|id| {
                store
                    .get_node(*id)
                    .is_some_and(|node| matches!(node.kind, TemplateIrNodeKind::Conditional { .. }))
            })
            .expect("parser root should contain a Conditional node"),
        other => panic!("expected parser TIR Conditional or Sequence root, found {other:?}"),
    };

    match &store
        .get_node(conditional_node_id)
        .expect("Conditional node should exist")
        .kind
    {
        TemplateIrNodeKind::Conditional { body, .. } => *body,
        other => panic!("expected Conditional node, found {other:?}"),
    }
}

#[test]
fn conditional_body_tir_root_derives_shared_head_prefix_from_parser_tir() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[\"prefix\", if true:body]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    let body = conditional_body_from_root(&template, &store);

    // The conditional body root should carry the shared head prefix plus the body
    // text, proving the shared prefix still applies through the TIR-derived
    // body root.
    let body_children = sequence_child_ids(body, &store);
    let conditional_body_text = body_children
        .iter()
        .map(|child_id| parser_tir_text(*child_id, &store, &string_table))
        .collect::<Vec<_>>()
        .join("");
    assert_eq!(conditional_body_text, "prefixbody");

    // The head-prefix portion of the body root retains the parser-emitted TIR node.
    // The owner root is the `Conditional`, so the prefix lives only inside its selected
    // body.
    assert_eq!(
        parser_tir_text(body_children[0], &store, &string_table),
        "prefix",
        "conditional body root should start with the shared head-prefix text"
    );
}

#[test]
fn parser_tir_records_loop_node() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[loop true: body]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    let parent_template = store
        .get_template(template.tir_reference.root)
        .expect("parent parser TIR template should exist");
    assert!(parent_template.summary.has_control_flow);

    let (header, body, aggregate_wrapper) =
        match parser_tir_control_flow_root_kind(&template, &store) {
            TemplateIrNodeKind::Loop {
                header,
                body,
                aggregate_wrapper,
                ..
            } => (header, body, aggregate_wrapper),
            other => panic!("expected parser TIR Loop node, found {other:?}"),
        };

    assert!(matches!(
        header,
        crate::compiler_frontend::ast::templates::template_control_flow::TemplateLoopHeader::Conditional { .. }
    ));
    assert!(
        aggregate_wrapper.is_some(),
        "loop aggregate wrapper should be installed during render-unit preparation"
    );
    assert!(
        tir_subtree_contains_aggregate_output(aggregate_wrapper.unwrap(), &store),
        "installed aggregate wrapper subtree should contain the AggregateOutput marker"
    );

    let body_children = sequence_child_ids(*body, &store);
    assert_eq!(body_children.len(), 1);
    assert_eq!(
        parser_tir_text(body_children[0], &store, &string_table),
        " body"
    );
}

#[test]
fn template_tir_records_child_template_in_loop_body() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[loop true:before [:child] after]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    let loop_node = match parser_tir_control_flow_root_kind(&template, &store) {
        TemplateIrNodeKind::Loop { body, .. } => body,
        other => panic!("expected parser TIR Loop node, found {other:?}"),
    };

    let body_children = sequence_child_ids(*loop_node, &store);
    assert_eq!(body_children.len(), 3);
    assert!(matches!(
        store.get_node(body_children[0]).map(|n| &n.kind),
        Some(TemplateIrNodeKind::Text { .. })
    ));
    assert!(matches!(
        store.get_node(body_children[1]).map(|n| &n.kind),
        Some(TemplateIrNodeKind::ChildTemplate { .. })
    ));
    assert!(matches!(
        store.get_node(body_children[2]).map(|n| &n.kind),
        Some(TemplateIrNodeKind::Text { .. })
    ));
}

/// Returns the text content of a body root by reading its sequence text nodes.
/// Helper used for control-flow structure assertions only.
fn body_text(
    body: TemplateIrNodeId,
    store: &TemplateIrStore,
    string_table: &StringTable,
) -> String {
    sequence_child_ids(body, store)
        .iter()
        .map(|child_id| parser_tir_text(*child_id, store, string_table))
        .collect::<Vec<_>>()
        .join("")
}

#[test]
fn parser_tir_records_default_slot_placeholder() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[: before [$slot] after]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    let children = tir_root_child_ids(&template, &store);
    assert_eq!(children.len(), 3);
    assert_eq!(
        parser_tir_text(children[0], &store, &string_table),
        " before "
    );
    assert_eq!(
        parser_tir_text(children[2], &store, &string_table),
        " after"
    );

    let parent_template = store
        .get_template(template.tir_reference.root)
        .expect("parent parser TIR template should exist");
    assert_eq!(parent_template.summary.slot_count, 1);
    assert!(parent_template.summary.has_slots());

    let slot = match &store
        .get_node(children[1])
        .expect("parser TIR slot node should exist")
        .kind
    {
        TemplateIrNodeKind::Slot { placeholder } => placeholder,
        other => panic!("expected parser TIR Slot node, found {other:?}"),
    };
    assert_eq!(slot.key, SlotKey::Default);
}

#[test]
fn parser_tir_records_named_slot_placeholder() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[: before [$slot name] after]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    let children = tir_root_child_ids(&template, &store);
    assert_eq!(children.len(), 3);

    let slot = match &store
        .get_node(children[1])
        .expect("parser TIR slot node should exist")
        .kind
    {
        TemplateIrNodeKind::Slot { placeholder } => placeholder,
        other => panic!("expected parser TIR Slot node, found {other:?}"),
    };

    let expected_name = string_table.intern("name");
    assert_eq!(slot.key, SlotKey::Named(expected_name));
}

#[test]
fn parser_tir_records_positional_slot_placeholder() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[: before [$slot 1] after]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    let children = tir_root_child_ids(&template, &store);
    assert_eq!(children.len(), 3);

    let slot = match &store
        .get_node(children[1])
        .expect("parser TIR slot node should exist")
        .kind
    {
        TemplateIrNodeKind::Slot { placeholder } => placeholder,
        other => panic!("expected parser TIR Slot node, found {other:?}"),
    };

    assert_eq!(slot.key, SlotKey::Positional(1));
}

#[test]
fn parser_tir_records_string_literal_head_before_body_with_head_origin() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[\"head\": body]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    let children = tir_root_child_ids(&template, &store);
    assert_eq!(children.len(), 2);
    assert_eq!(parser_tir_text(children[0], &store, &string_table), "head");
    assert_eq!(parser_tir_text(children[1], &store, &string_table), " body");
    assert_eq!(
        parser_tir_root_child_origins(&template, &store),
        vec![TemplateSegmentOrigin::Head, TemplateSegmentOrigin::Body]
    );
}

#[test]
fn parser_tir_records_char_head_as_dynamic_expression_with_head_origin() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "['x': body]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    let children = tir_root_child_ids(&template, &store);
    assert_eq!(children.len(), 2);
    assert!(matches!(
        store
            .get_node(children[0])
            .expect("head child should exist")
            .kind,
        TemplateIrNodeKind::DynamicExpression {
            origin: TemplateSegmentOrigin::Head,
            ..
        }
    ));
    assert_eq!(parser_tir_text(children[1], &store, &string_table), " body");
}

// -------------------------
//  Inline-code anchors
// -------------------------

/// Returns the concatenated text of all root children, treating non-text nodes
/// as empty strings. Used when the exact structural mix of text and opaque
/// anchors is the behavior under test.
fn root_text_excluding_opaque_anchors(
    template: &Template,
    store: &TemplateIrStore,
    string_table: &StringTable,
) -> String {
    tir_root_child_ids(template, store)
        .iter()
        .map(
            |child_id| match &store.get_node(*child_id).expect("child should exist").kind {
                TemplateIrNodeKind::Text { text, .. } => string_table.resolve(*text).to_owned(),
                _ => String::new(),
            },
        )
        .collect::<Vec<_>>()
        .join("")
}

#[test]
fn formatter_inline_code_literal_preserves_code_markup_in_parser_tir() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[$md: `literal code`]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    let tir_reference = &template.tir_reference;
    assert_eq!(
        tir_reference.phase,
        TemplateTirPhase::Formatted,
        "explicit formatter inline-code bodies should install a Formatted TIR root"
    );

    let root_text = parser_tir_texts(&template, &store, &string_table).join("");
    assert_eq!(
        root_text, "<p> <code>literal code</code></p>",
        "literal inline-code spans must be preserved as formatted TIR text"
    );
}

#[test]
fn formatter_inline_code_preserves_span_for_authored_body_head_insert_anchor() {
    // Authored body `[value]` parses as a parser-TIR `ChildTemplate` boundary,
    // but the TIR formatter classifies head-expression inserts as
    // `DynamicExpression` anchors, so markdown inline code can pair across the
    // inserted scalar string through the TIR formatter path.
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let scope = path_fork
        .try_intern_portable_path("main.moth/#const_template0", &mut string_table)
        .expect("test path fits");
    let value_name = string_table.intern("value");
    let anchor = expression_builder
        .string_slice(
            &mut const_values,
            string_table.intern("ANCHOR"),
            None,
            ValueMode::ImmutableOwned,
        )
        .expect("test string slice should lower to an expression")
        .id();
    let declarations = vec![make_test_variable(
        path_fork
            .try_intern_child(scope, value_name)
            .expect("test path fits"),
        anchor,
        &expression_builder,
    )];

    let file_tokens = template_tokens_from_source(
        "[$md: `before [value] after`]",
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
    let context = constant_template_context(&source_path, &declarations, &path_fork);
    let template = Template::new(
        &mut token_stream,
        source_path,
        &context,
        &mut expression_builder,
        &mut const_values,
        vec![],
        &mut string_table,
        &mut path_fork,
    )
    .expect("markdown inline-code with body reference should parse");
    let store = context.template_ir_store();
    let store = store.borrow();

    let tir_reference = &template.tir_reference;
    assert_eq!(
        tir_reference.phase,
        TemplateTirPhase::Formatted,
        "explicit formatter inline-code bodies should install a Formatted TIR root"
    );

    let children = tir_root_child_ids(&template, &store);
    let child_template_position = children.iter().position(|child_id| {
        matches!(
            store.get_node(*child_id).expect("child should exist").kind,
            TemplateIrNodeKind::ChildTemplate { .. }
        )
    });
    assert!(
        child_template_position.is_some(),
        "authored body `[value]` must parse as a ChildTemplate boundary in parser TIR"
    );

    // Because the child-template anchor is a head-expression insert, the
    // inline-code span is preserved and the backticks become a paired `<code>`
    // wrapper around the inserted value.
    let root_text = root_text_excluding_opaque_anchors(&template, &store, &string_table);
    assert!(
        root_text.contains("<code>"),
        "head-insert inline-code span must emit <code> around the dynamic-expression boundary"
    );
    assert!(
        root_text.contains("before ") && root_text.contains(" after"),
        "inline-code wrapper must enclose the literal text around the head insert"
    );
}

#[test]
fn inline_code_head_insert_records_formatted_tir_phase() {
    // Markdown/head-insert inline-code surfaces install a module-local `Formatted`
    // TIR reference. The formatter classifies the head-expression insert as a
    // `DynamicExpression` anchor, so the formatted TIR root records the inline-code span.
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[$md:\nLiteral syntax `[\"[slot]\"]`\n]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    let tir_reference = &template.tir_reference;
    assert_eq!(
        tir_reference.phase,
        TemplateTirPhase::Formatted,
        "setup: inline-code markdown template must have a Formatted TIR reference"
    );
    // The head-expression insert remains a child-template boundary in the stored
    // TIR tree; the formatter only reclassifies it as an expression anchor for
    // the formatter pipeline, preserving inline-code span behavior.
    let parent_template = store
        .get_template(tir_reference.root)
        .expect("formatted TIR template should exist");
    assert!(
        parent_template.summary.child_template_count > 0,
        "setup: inline-code head insert must produce a child-template boundary in formatted TIR"
    );

    let rendered = folded_template_output("[$md:\nLiteral syntax `[\"[slot]\"]`\n]");
    assert_eq!(
        rendered, "<p>Literal syntax <code>[slot]</code></p>",
        "head-insert inline-code formatting must preserve the inline code span"
    );
}

#[test]
fn head_stringslice_records_formatted_tir_phase() {
    // Head-origin literal text is preserved unchanged by formatters, so the
    // module-local `Formatted` TIR root remains available.
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, _store) = parse_template(
        "[\"prefix\", $md: body]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );

    let reference = &template.tir_reference;
    assert_eq!(
        reference.phase,
        TemplateTirPhase::Formatted,
        "setup: head-stringslice markdown template must have a Formatted TIR reference"
    );
    let rendered = folded_template_output("[\"prefix\", $md: body]");
    assert_eq!(
        rendered, "prefix<p> body</p>",
        "head-stringslice formatted TIR root must preserve the head prefix before the formatted body"
    );
}

#[test]
fn style_before_wrapper_no_children_records_formatted_tir_phase() {
    // A `$before` wrapper with no body child templates is a no-op
    // wrapper; the formatted TIR root remains available.
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, _store) = parse_template(
        "[$md, $before [:<b>]: body text]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );

    let reference = &template.tir_reference;
    assert_eq!(
        reference.phase,
        TemplateTirPhase::Formatted,
        "setup: style-wrapper markdown template must have a Formatted TIR reference"
    );
    let rendered = folded_template_output("[$md, $before [:<b>]: body text]");
    assert_eq!(
        rendered, "<p> body text</p>",
        "style child-template wrappers with no body children must not change formatted output"
    );
}

#[test]
fn head_literal_text_keeps_its_prefix_before_formatted_body() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, _store) = parse_template(
        "[\"head\", $md:Body]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );

    let reference = &template.tir_reference;
    assert_eq!(
        reference.phase,
        TemplateTirPhase::Formatted,
        "setup: literal head with a markdown body must have a Formatted TIR reference"
    );
    assert_eq!(
        folded_template_output("[\"head\", $md:Body]"),
        "head<p>Body</p>",
        "markdown formatting must preserve the head prefix unchanged"
    );
}

#[test]
fn ordinary_children_preserve_completed_templates_and_expression_boundaries() {
    assert_eq!(
        folded_template_output("[:[[:nested]][(1) + 2][not false]]"),
        "nested3true"
    );
    assert_eq!(folded_template_output("[:   ]"), "   ");
    assert_eq!(folded_template_output("[:\n\n\n]"), "\n");
    assert_eq!(folded_template_output("[$raw:\n]"), "\n");
    for literal in ["[$md]", "[:]"] {
        let source = format!("[$code \"text\":{literal}]");
        assert!(folded_template_output(&source).contains(literal));
    }
}

#[test]
fn empty_structural_children_keep_presence_and_defaults() {
    let wrapper = r#"[:<p>[$slot t = "default"][$supplied t:!][$supplied k:]</p>]"#;
    assert_eq!(
        folded_wrapper_application(wrapper, "[wrapper:[$in t:][$in k:]]"),
        "<p>!</p>"
    );
    assert_eq!(
        folded_wrapper_application(r#"[:<p>[$slot = "default"]</p>]"#, "[wrapper:]"),
        "<p>default</p>"
    );
    assert_eq!(
        folded_template_output("[:before[if false:]after]"),
        "beforeafter"
    );
    assert_eq!(folded_template_output("[:[$slot][$slot name][$note:]]"), "");
    assert_eq!(folded_template_output(r#"[$before "x":]"#), "");
    assert_eq!(folded_template_output(r#"[$after "x":]"#), "");
}

/// Builds a `Template` handle whose TIR root is constructed directly in the
/// context's module store via `TemplateIrBuilder`, then attaches a `Parsed`
/// phase module-local TIR reference.
///
/// WHAT: lets formatter fixtures construct body-origin dynamic expressions
///       that source parsing cannot express narrowly.
/// WHY: these tests protect TIR-owned payload facts directly.
fn build_template_with_direct_tir_root(
    context: &ScopeContext,
    kind: TemplateType,
    style: Style,
    span: Option<SourceSpan>,
    build_root: impl FnOnce(
        &mut TemplateIrStore,
        &mut StringTable,
    ) -> (TemplateIrNodeId, TemplateIrSummary),
    string_table: &mut StringTable,
) -> Template {
    let template_id = {
        let store = context.template_ir_store();
        let mut store = store.borrow_mut();
        let (root, summary) = build_root(&mut store, string_table);
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.finish_template(root, style.clone(), kind.clone(), summary, span)
    };
    let context = TemplateViewContext::default();
    Template {
        tir_reference: TemplateTirReference {
            root: template_id,
            phase: TemplateTirPhase::Parsed,
            context,
        },
        span,
        body_only_directive_span: None,
    }
}

#[test]
fn pure_direct_dynamic_formatter_template_records_formatted_tir_phase() {
    // A body with only an ordinary dynamic-expression anchor and an explicit
    // formatter has no formatter-context-sensitive text, so the module-local
    // `Formatted` TIR root remains available. Source parsing cannot express a
    // body-origin dynamic expression, so the body TIR is constructed directly
    // via `TemplateIrBuilder`.
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let context = new_constant_context(
        path_fork
            .try_intern_portable_path("main.moth", &mut string_table)
            .expect("test path fits"),
        &path_fork,
    );
    let span = None;
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let body_expr = expression_builder
        .fixed_scalar(
            &mut const_values,
            FixedScalarValue::signed(FixedScalar::I32, 42).expect("test literal fits I32"),
            span,
            ValueMode::ImmutableOwned,
        )
        .expect("test literal should lower to an expression")
        .id();
    let style = Style {
        formatter: Some(markdown_formatter()),
        ..Style::default()
    };

    let mut template = build_template_with_direct_tir_root(
        &context,
        TemplateType::String,
        style.clone(),
        span,
        |store, _string_table| {
            let mut builder = TemplateIrBuilder::new(store);
            let body_node =
                builder.push_dynamic_expression_node(body_expr, TemplateSegmentOrigin::Body, span);
            let root = builder.push_sequence_node(vec![body_node], span);
            let summary = TemplateIrSummary {
                dynamic_expression_count: 1,
                max_depth: 1,
                ..TemplateIrSummary::default()
            };
            (root, summary)
        },
        &mut string_table,
    );

    let has_control_flow = {
        let store = context.template_ir_store.borrow();
        let template_root = store
            .get_template(template.tir_reference.root)
            .expect("template should exist in the store")
            .root;
        store
            .control_flow_node_id_in_subtree(template_root)
            .expect("control-flow lookup")
            .is_some()
    };
    let tir_reference = &mut template.tir_reference;
    install_formatted_tir_reference_for_linear_template(
        tir_reference,
        has_control_flow,
        &style,
        &context,
        &mut expression_builder,
        &mut const_values,
        &mut string_table,
    )
    .expect("formatted TIR reference installation should succeed");
}

#[test]
fn head_expression_folds_through_tir_formatter() {
    // Head-origin non-literal expressions are formatter-visible opaque anchors.
    // The TIR formatter owns that shape directly.
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, _store) = parse_template(
        "['x', $md:Body]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );

    let reference = &template.tir_reference;
    assert_eq!(
        reference.phase,
        TemplateTirPhase::Formatted,
        "setup: head-expression markdown template must have a Formatted TIR reference"
    );
    assert_eq!(
        folded_template_output("['x', $md:Body]"),
        "x<p>Body</p>",
        "head-expression output must fold correctly through the TIR formatter"
    );
    assert_eq!(folded_template_output("[$md:[42]Body]"), "<p>42Body</p>");
}

// -------------------------
//  $raw formatter boundary
// -------------------------

#[test]
fn raw_directive_preserves_whitespace_and_advances_through_formatter_adapter() {
    // `$raw` disables the default body-whitespace pass and has no formatter of
    // its own, but the render-unit formatter adapter still runs over the body
    // and advances the TIR reference to `Formatted`. The important behavior is
    // that the authored whitespace survives unchanged.
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[$raw:\n    Hello\n    World\n]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    let tir_reference = &template.tir_reference;
    assert_eq!(
        tir_reference.phase,
        TemplateTirPhase::Formatted,
        "$raw linear bodies advance through the formatter adapter even though no formatter runs"
    );

    let children = tir_root_child_ids(&template, &store);
    assert_eq!(
        children.len(),
        1,
        "$raw body should remain a single contiguous text node"
    );
    assert_eq!(
        parser_tir_text(children[0], &store, &string_table),
        "\n    Hello\n    World\n",
        "$raw parser TIR must preserve authored whitespace exactly"
    );

    // User-facing folded output is owned by the existing whitespace test; repeat
    // it here so the TIR phase assertion and the output assertion stay coupled.
    assert_eq!(
        folded_template_output("[$raw:\n    Hello\n    World\n]"),
        "\n    Hello\n    World\n"
    );
}

// -------------------------
//  Nested directive isolation
// -------------------------

/// Finds the first `ChildTemplate` node among the root children and returns the
/// referenced template ID. Panics if no child-template anchor exists.
fn first_child_template_id(
    template: &Template,
    store: &TemplateIrStore,
) -> crate::compiler_frontend::ast::templates::tir::TemplateIrId {
    tir_root_child_ids(template, store)
        .iter()
        .find_map(
            |child_id| match &store.get_node(*child_id).expect("child should exist").kind {
                TemplateIrNodeKind::ChildTemplate { reference, .. } => Some(reference.root),
                _ => None,
            },
        )
        .expect("root should contain a ChildTemplate node")
}

#[test]
fn parent_formatter_does_not_leak_into_nested_child_without_formatter() {
    // A `$md` parent must not format the body of a nested child template
    // that has no formatter of its own.
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[$md: outer [: <b>inner</b> ]]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    let parent_reference = &template.tir_reference;
    assert_eq!(
        parent_reference.phase,
        TemplateTirPhase::Formatted,
        "parent formatter should claim formatted phase"
    );

    let child_id = first_child_template_id(&template, &store);
    let child_template = store
        .get_template(child_id)
        .expect("nested child template should exist in the module-local store");
    assert!(
        child_template.style.formatter.is_none(),
        "nested child without its own formatter must not inherit the parent formatter"
    );

    let child_root_children = sequence_child_ids(child_template.root, &store);
    let child_body_text = child_root_children
        .iter()
        .map(|child_id| parser_tir_text(*child_id, &store, &string_table))
        .collect::<Vec<_>>()
        .join("");
    assert!(
        child_body_text.contains("<b>inner</b>"),
        "parent markdown formatter must not escape HTML inside the opaque child boundary"
    );
    assert!(
        !child_body_text.contains("&lt;b&gt;"),
        "parent markdown formatter must not escape HTML inside the opaque child boundary"
    );
}

#[test]
fn nested_child_with_own_formatter_is_formatted_independently() {
    // A nested child that redeclares `$md` must be formatted independently
    // through the TIR formatter path, not inherit the parent formatter state.
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[$md: outer [$md: <b>inner</b>]]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    let parent_reference = &template.tir_reference;
    assert_eq!(
        parent_reference.phase,
        TemplateTirPhase::Formatted,
        "parent formatter should claim formatted phase"
    );

    let child_id = first_child_template_id(&template, &store);
    let child_template = store
        .get_template(child_id)
        .expect("nested child template should exist in the module-local store");
    assert!(
        child_template.style.formatter.is_some(),
        "nested child with `$md` must carry its own formatter"
    );

    // The child root stores the child's own markdown-formatted output. The
    // parent markdown formatter treats the child as an opaque anchor, so the
    // final folded output must show the child HTML escaped by the child
    // formatter while the parent paragraph wrapper remains unescaped.
    let child_root_children = sequence_child_ids(child_template.root, &store);
    let child_body_text = child_root_children
        .iter()
        .map(|child_id| parser_tir_text(*child_id, &store, &string_table))
        .collect::<Vec<_>>()
        .join("");
    assert!(
        child_body_text.contains("&lt;b&gt;inner&lt;/b&gt;"),
        "child markdown formatter must independently escape HTML-sensitive characters"
    );
    assert!(
        !child_body_text.contains("<b>inner</b>"),
        "child markdown formatter must not leave raw HTML unescaped"
    );
}

#[test]
fn formatted_tir_reference_installs_formatted_output_for_simple_template() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[$md: body]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();
    let tir_reference = &template.tir_reference;

    assert_eq!(
        tir_reference.phase,
        TemplateTirPhase::Formatted,
        "linear render-unit preparation should install formatter output as a formatted TIR reference"
    );
    assert_eq!(
        parser_tir_texts(&template, &store, &string_table),
        vec!["<p> body</p>"],
        "formatted TIR output must reflect the formatted body, not the pre-format body text"
    );
}

#[test]
fn formatted_tir_reference_installs_with_opaque_body_child_template() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[$md: before [: child] after]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();
    let tir_reference = &template.tir_reference;

    assert_eq!(
        tir_reference.phase,
        TemplateTirPhase::Formatted,
        "explicit formatter body children are eligible for formatted TIR installation"
    );

    let parent_template = store
        .get_template(template.tir_reference.root)
        .expect("parent parser TIR template should exist");
    assert_eq!(parent_template.summary.child_template_count, 1);

    let children = tir_root_child_ids(&template, &store);
    assert_eq!(
        children.len(),
        3,
        "formatter output should preserve text around the opaque child anchor"
    );
    assert_eq!(
        parser_tir_text(children[0], &store, &string_table),
        "<p> before "
    );
    assert_eq!(
        parser_tir_text(children[2], &store, &string_table),
        " after</p>"
    );

    let child_template_id = match &store
        .get_node(children[1])
        .expect("middle child node should exist")
        .kind
    {
        TemplateIrNodeKind::ChildTemplate { reference, .. } => reference.root,
        other => {
            panic!("expected formatter output to preserve ChildTemplate node, found {other:?}")
        }
    };
    let child_template = store
        .get_template(child_template_id)
        .expect("referenced child parser TIR template should exist");
    assert_eq!(child_template.summary.text_node_count, 1);
}

#[test]
fn formatter_head_chain_composition_keeps_formatted_reference() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let shared_store = Rc::new(RefCell::new(TemplateIrStore::new()));

    let wrapper_scope = path_fork
        .try_intern_portable_path("main.moth/#const_template0", &mut string_table)
        .expect("test path fits");
    let wrapper_name = string_table.intern("wrapper");
    let wrapper_path = path_fork
        .try_intern_child(wrapper_scope, wrapper_name)
        .expect("test path fits");

    let wrapper_file_tokens = template_tokens_from_source(
        "[:<article>[$slot]</article>]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let wrapper_source_path = wrapper_file_tokens.source_path;
    let canonical_owner = wrapper_file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut wrapper_tokens = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    wrapper_tokens
        .set_position(wrapper_file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let wrapper_context = new_constant_context(wrapper_source_path, &path_fork)
        .with_template_ir_store(Rc::clone(&shared_store));
    let wrapper = Template::new(
        &mut wrapper_tokens,
        wrapper_source_path,
        &wrapper_context,
        &mut expression_builder,
        &mut const_values,
        vec![],
        &mut string_table,
        &mut path_fork,
    )
    .expect("head-chain wrapper should parse");

    let value = expression_builder
        .template(wrapper, ValueMode::ImmutableOwned)
        .expect("head-chain wrapper should convert to an expression")
        .id();
    let declaration = make_test_variable(wrapper_path, value, &expression_builder);

    let parent_file_tokens = template_tokens_from_source(
        "[wrapper, $md: body]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let parent_source_path = parent_file_tokens.source_path;
    let canonical_owner = parent_file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut parent_tokens = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    parent_tokens
        .set_position(parent_file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let parent_context = constant_template_context(&parent_source_path, &[declaration], &path_fork)
        .with_template_ir_store(Rc::clone(&shared_store));
    let template = Template::new(
        &mut parent_tokens,
        parent_source_path,
        &parent_context,
        &mut expression_builder,
        &mut const_values,
        vec![],
        &mut string_table,
        &mut path_fork,
    )
    .expect("formatted head-chain template should parse");

    let reference = &template.tir_reference;

    assert_eq!(
        reference.phase,
        TemplateTirPhase::Formatted,
        "formatted head-chain output should install a Formatted TIR reference"
    );

    let folded = fold_template_in_context(
        &template,
        &parent_context,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );
    assert_eq!(
        string_table.resolve(folded),
        "<article><p> body</p></article>",
        "head-chain composition should consume the formatted body without changing output shape"
    );
}

#[test]
fn positional_default_slot_before_wrappers_preserve_separator_whitespace() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let shared_store = Rc::new(RefCell::new(TemplateIrStore::new()));

    let wrapper_scope = path_fork
        .try_intern_portable_path("main.moth/#const_template0", &mut string_table)
        .expect("test path fits");
    let wrapper_name = string_table.intern("wrapper");
    let wrapper_path = path_fork
        .try_intern_child(wrapper_scope, wrapper_name)
        .expect("test path fits");

    let wrapper_file_tokens = template_tokens_from_source(
        "[:\n    [$before [:H: ]:[$slot 1]]\n    [$before [:R: ]:[$slot]]\n]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let wrapper_source_path = wrapper_file_tokens.source_path;
    let canonical_owner = wrapper_file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut wrapper_tokens = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    wrapper_tokens
        .set_position(wrapper_file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let wrapper_context = new_constant_context(wrapper_source_path, &path_fork)
        .with_template_ir_store(Rc::clone(&shared_store));
    let wrapper = Template::new(
        &mut wrapper_tokens,
        wrapper_source_path,
        &wrapper_context,
        &mut expression_builder,
        &mut const_values,
        vec![],
        &mut string_table,
        &mut path_fork,
    )
    .expect("slot wrapper should parse");

    let value = expression_builder
        .template(wrapper, ValueMode::ImmutableOwned)
        .expect("slot wrapper should convert to an expression")
        .id();
    let declaration = make_test_variable(wrapper_path, value, &expression_builder);

    let parent_file_tokens = template_tokens_from_source(
        "[wrapper:\n    [: First]\n    [: Second]\n    [: Third]\n]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let parent_source_path = parent_file_tokens.source_path;
    let canonical_owner = parent_file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut parent_tokens = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    parent_tokens
        .set_position(parent_file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let parent_context = constant_template_context(&parent_source_path, &[declaration], &path_fork)
        .with_template_ir_store(Rc::clone(&shared_store));
    let template = Template::new(
        &mut parent_tokens,
        parent_source_path,
        &parent_context,
        &mut expression_builder,
        &mut const_values,
        vec![],
        &mut string_table,
        &mut path_fork,
    )
    .expect("slot application should parse");

    let folded = fold_template_in_context(
        &template,
        &parent_context,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );

    assert_eq!(
        string_table.resolve(folded),
        "H:  First\n\nR:  Second\nR:  Third",
        "positional slot output and the first default-slot contribution both preserve their separators"
    );
}

#[test]
fn formatter_before_after_wrapper_composition_keeps_formatted_reference() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, _store) = parse_template(
        "[$md, $before [:<b>], $after [:</b>]: hello [:child] ]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );

    let reference = &template.tir_reference;

    assert!(
        reference.phase.is_at_least(TemplateTirPhase::Composed),
        "direct-child wrapper composition should still advance the derived TIR reference to at least Composed"
    );
    assert_eq!(
        reference.phase,
        TemplateTirPhase::Formatted,
        "child-wrapper composition should preserve Formatted phase when it consumes formatted output"
    );
    assert_eq!(
        folded_template_output("[$md, $before [:<b>], $after [:</b>]: hello [:child] ]"),
        "<p> hello <b>child</b> </p>",
        "direct-child wrappers should continue to apply only to the child-template anchor"
    );
}

#[test]
fn formatter_named_insert_installs_formatted_reference_and_preserves_routing() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let shared_store = Rc::new(RefCell::new(TemplateIrStore::new()));
    let scope = path_fork
        .try_intern_portable_path("main.moth/#const_template0", &mut string_table)
        .expect("test path fits");

    let wrapper_file_tokens = template_tokens_from_source(
        "[$md:title[$slot title]body[$slot]]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let wrapper_source_path = wrapper_file_tokens.source_path;
    let canonical_owner = wrapper_file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut wrapper_tokens = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    wrapper_tokens
        .set_position(wrapper_file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let wrapper_context = new_constant_context(wrapper_source_path, &path_fork)
        .with_template_ir_store(Rc::clone(&shared_store));
    let wrapper = Template::new(
        &mut wrapper_tokens,
        wrapper_source_path,
        &wrapper_context,
        &mut expression_builder,
        &mut const_values,
        vec![],
        &mut string_table,
        &mut path_fork,
    )
    .expect("formatted named-slot wrapper should parse");

    let wrapper_reference = &wrapper.tir_reference;
    assert_eq!(
        wrapper_reference.phase,
        TemplateTirPhase::Formatted,
        "explicit formatter named-slot receivers can install formatted TIR"
    );

    let insert_file_tokens = template_tokens_from_source(
        "[$md, $in title:Heading]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let insert_source_path = insert_file_tokens.source_path;
    let canonical_owner = insert_file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut insert_tokens = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    insert_tokens
        .set_position(insert_file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let insert_context = new_constant_context(insert_source_path, &path_fork)
        .with_template_ir_store(Rc::clone(&shared_store));
    let insert = Template::new(
        &mut insert_tokens,
        insert_source_path,
        &insert_context,
        &mut expression_builder,
        &mut const_values,
        vec![],
        &mut string_table,
        &mut path_fork,
    )
    .expect("formatted named insert should parse");

    let insert_reference = &insert.tir_reference;
    assert_eq!(
        insert_reference.phase,
        TemplateTirPhase::Formatted,
        "explicit formatter insert helpers can install formatted TIR"
    );

    let wrapper_value = expression_builder
        .template(wrapper, ValueMode::ImmutableOwned)
        .expect("wrapper template should convert to an expression")
        .id();
    let heading_value = expression_builder
        .template(insert, ValueMode::ImmutableOwned)
        .expect("heading insert should convert to an expression")
        .id();
    let declarations = vec![
        make_test_variable(
            path_fork
                .try_intern_child(scope, string_table.intern("wrapper"))
                .expect("test path fits"),
            wrapper_value,
            &expression_builder,
        ),
        make_test_variable(
            path_fork
                .try_intern_child(scope, string_table.intern("heading"))
                .expect("test path fits"),
            heading_value,
            &expression_builder,
        ),
    ];

    let parent_file_tokens = template_tokens_from_source(
        "[wrapper, heading:Body]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let parent_source_path = parent_file_tokens.source_path;
    let canonical_owner = parent_file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut parent_tokens = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    parent_tokens
        .set_position(parent_file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let parent_context = constant_template_context(&parent_source_path, &declarations, &path_fork)
        .with_template_ir_store(Rc::clone(&shared_store));
    let template = Template::new(
        &mut parent_tokens,
        parent_source_path,
        &parent_context,
        &mut expression_builder,
        &mut const_values,
        vec![],
        &mut string_table,
        &mut path_fork,
    )
    .expect("formatted named-slot application should parse");

    let folded = fold_template_in_context(
        &template,
        &parent_context,
        &mut string_table,
        &mut expression_builder,
        &mut const_values,
    );
    assert_eq!(
        string_table.resolve(folded),
        "<p>title</p><p>Heading</p><p>body</p>Body",
        "named insert routing should preserve the formatter output"
    );
}

#[test]
fn no_formatter_slot_receiver_does_not_claim_formatted_phase() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, _store) = parse_template(
        "[:before[$slot]after]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );

    let reference = &template.tir_reference;

    assert_eq!(
        reference.phase,
        TemplateTirPhase::Formatted,
        "no-formatter linear templates now reach Formatted through the TIR default-whitespace formatter"
    );
    assert_eq!(
        folded_template_output("[:before[$slot]after]"),
        "beforeafter",
        "missing default slot should continue to render as empty output"
    );
}

#[test]
fn no_formatter_before_after_wrapper_reaches_formatted_phase_through_tir() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, _store) = parse_template(
        "[$before [:<b>], $after [:</b>]: hello [:child] ]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );

    let reference = &template.tir_reference;

    assert!(
        reference.phase.is_at_least(TemplateTirPhase::Formatted),
        "no-formatter child-template roots with TIR-normalized wrappers should reach Formatted through the TIR formatter view"
    );
    assert_eq!(
        folded_template_output("[$before [:<b>], $after [:</b>]: hello [:child] ]"),
        " hello <b>child</b> ",
        "no-formatter direct-child wrappers should preserve existing folded output shape"
    );
}

#[test]
fn formatted_tir_reference_installs_formatted_conditional_body() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[$md, if true: body]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    let parent_template = store
        .get_template(template.tir_reference.root)
        .expect("parent parser TIR template should exist");

    assert!(
        parent_template.summary.has_control_flow,
        "owner parser TIR must record control-flow presence"
    );

    let conditional_body = match parser_tir_control_flow_root_kind(&template, &store) {
        TemplateIrNodeKind::Conditional { body, .. } => *body,
        other => panic!("expected parser TIR Conditional node, found {other:?}"),
    };

    let conditional_body_text = body_text(conditional_body, &store, &string_table);
    assert_eq!(
        conditional_body_text, "<p> body</p>",
        "render-unit preparation should install finalized formatter output into the conditional body node"
    );
}

#[test]
fn formatted_tir_reference_installs_formatted_loop_body() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[$md, loop true: body]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    let parent_template = store
        .get_template(template.tir_reference.root)
        .expect("parent parser TIR template should exist");
    assert!(parent_template.summary.has_control_flow);

    let (header, body, aggregate_wrapper) =
        match parser_tir_control_flow_root_kind(&template, &store) {
            TemplateIrNodeKind::Loop {
                header,
                body,
                aggregate_wrapper,
                ..
            } => (header, body, aggregate_wrapper),
            other => panic!("expected parser TIR Loop node, found {other:?}"),
        };

    assert!(matches!(
        header,
        crate::compiler_frontend::ast::templates::template_control_flow::TemplateLoopHeader::Conditional { .. }
    ));
    assert!(
        aggregate_wrapper.is_some(),
        "loop aggregate wrapper should be installed during render-unit preparation"
    );
    assert!(
        tir_subtree_contains_aggregate_output(aggregate_wrapper.unwrap(), &store),
        "installed aggregate wrapper subtree should contain the AggregateOutput marker"
    );

    assert_eq!(body_text(*body, &store, &string_table), "<p> body</p>");
    let body_span = store
        .get_node(*body)
        .expect("prepared loop body root should exist")
        .span
        .expect("prepared loop body root should retain an authored source span");
    assert_eq!(body_span.source(), SourceId::COMPILATION_ROOT);
    assert!(
        body_span
            .resolve_with(span_builder.resolver_for(SourceId::COMPILATION_ROOT))
            .end()
            > body_span
                .resolve_with(span_builder.resolver_for(SourceId::COMPILATION_ROOT))
                .start(),
        "prepared loop body span should cover authored bytes"
    );
}

#[test]
fn no_formatter_control_flow_owner_reaches_formatted_phase() {
    // No-formatter conditional and loop bodies run through the same TIR formatter
    // adapter used by explicit-formatter bodies (default-whitespace normalization
    // / `$raw` preservation). Their owning TIR references should reach the
    // owning `Formatted` phase while preserving normalized body output.
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();

    let (conditional_template, store) = parse_template(
        "[if true: body]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();
    let conditional_body = match parser_tir_control_flow_root_kind(&conditional_template, &store) {
        TemplateIrNodeKind::Conditional { body, .. } => body,
        other => panic!("expected parser TIR Conditional node, found {other:?}"),
    };
    assert_eq!(
        body_text(*conditional_body, &store, &string_table),
        " body",
        "no-formatter conditional body should preserve normalized output"
    );
    assert_eq!(
        conditional_template.tir_reference.phase,
        TemplateTirPhase::Formatted,
    );

    let (loop_template, store) = parse_template(
        "[loop true: body]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();
    let loop_node = match parser_tir_control_flow_root_kind(&loop_template, &store) {
        TemplateIrNodeKind::Loop { body, .. } => body,
        other => panic!("expected parser TIR Loop node, found {other:?}"),
    };
    assert_eq!(
        body_text(*loop_node, &store, &string_table),
        " body",
        "no-formatter loop body should preserve normalized output"
    );
    assert_eq!(
        loop_template.tir_reference.phase,
        TemplateTirPhase::Formatted,
    );

    let (raw_template, store) = parse_template(
        "[$raw, if true:\n    raw\n]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();
    let raw_conditional_body = match parser_tir_control_flow_root_kind(&raw_template, &store) {
        TemplateIrNodeKind::Conditional { body, .. } => body,
        other => panic!("expected parser TIR Conditional node, found {other:?}"),
    };
    assert_eq!(
        body_text(*raw_conditional_body, &store, &string_table),
        "\n    raw\n",
        "$raw conditional body should preserve authored whitespace"
    );
    assert_eq!(
        raw_template.tir_reference.phase,
        TemplateTirPhase::Formatted,
    );
}

// -------------------------
//  No-formatter default whitespace
// -------------------------

#[test]
fn default_whitespace_linear_records_formatted_tir_phase() {
    // Default template-body whitespace normalization is applied by the TIR
    // formatter adapter, so no-formatter linear bodies produce a formatted TIR
    // root.
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, _store) = parse_template(
        "[:\n    Hello\n    World\n]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );

    let reference = &template.tir_reference;
    assert_eq!(
        reference.phase,
        TemplateTirPhase::Formatted,
        "default-whitespace linear bodies should advance through the formatter adapter"
    );
    assert_eq!(
        folded_template_output("[:\n    Hello\n    World\n]"),
        "Hello\nWorld",
        "default-whitespace formatted TIR root must preserve normalized output"
    );
}

#[test]
fn parser_tir_records_finalized_child_template_as_child_template_node() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_const_required_template(
        "[:before[:child]after]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    let children = tir_root_child_ids(&template, &store);
    assert_eq!(children.len(), 3);
    assert_eq!(
        parser_tir_text(children[0], &store, &string_table),
        "before"
    );
    assert_eq!(parser_tir_text(children[2], &store, &string_table), "after");

    let child_template_id = match &store
        .get_node(children[1])
        .expect("middle child node should exist")
        .kind
    {
        TemplateIrNodeKind::ChildTemplate { reference, .. } => reference.root,
        other => panic!("expected ChildTemplate node for finalized child, found {other:?}"),
    };

    let child_template = store
        .get_template(child_template_id)
        .expect("referenced child parser TIR template should exist");
    assert_eq!(child_template.summary.text_node_count, 1);
    assert!(!child_template.summary.has_control_flow);

    let parent_template = store
        .get_template(template.tir_reference.root)
        .expect("parent parser TIR template should exist");
    assert_eq!(parent_template.summary.child_template_count, 1);
    assert_eq!(parent_template.summary.dynamic_expression_count, 0);
    assert_eq!(parent_template.summary.slot_count, 0);
    assert!(!parent_template.summary.has_control_flow);
    assert_eq!(parent_template.summary.max_depth, 1);
}

#[test]
fn parser_records_template_valued_head_as_structural_child_before_body_parse() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let shared_store = Rc::new(RefCell::new(TemplateIrStore::new()));

    let wrapper_scope = path_fork
        .try_intern_portable_path("main.moth/#const_template0", &mut string_table)
        .expect("test path fits");
    let wrapper_name = string_table.intern("wrapper");
    let wrapper_path = path_fork
        .try_intern_child(wrapper_scope, wrapper_name)
        .expect("test path fits");

    let wrapper_file_tokens = template_tokens_from_source(
        "[:head]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let wrapper_source_path = wrapper_file_tokens.source_path;
    let canonical_owner = wrapper_file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut wrapper_tokens = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    wrapper_tokens
        .set_position(wrapper_file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let wrapper_context = new_constant_context(wrapper_source_path, &path_fork)
        .with_template_ir_store(Rc::clone(&shared_store));
    let wrapper = Template::new(
        &mut wrapper_tokens,
        wrapper_source_path,
        &wrapper_context,
        &mut expression_builder,
        &mut const_values,
        vec![],
        &mut string_table,
        &mut path_fork,
    )
    .expect("wrapper template should parse");

    let value = expression_builder
        .template(wrapper.clone(), ValueMode::ImmutableOwned)
        .expect("wrapper template should convert to an expression")
        .id();
    let declaration = make_test_variable(wrapper_path, value, &expression_builder);
    let parent_file_tokens = template_tokens_from_source(
        "[wrapper: body]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let parent_source_path = parent_file_tokens.source_path;
    let canonical_owner = parent_file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut parent_tokens = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    parent_tokens
        .set_position(parent_file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let parent_context = ScopeContext::new_for_tests(
        ContextKind::Constant,
        parent_source_path,
        Rc::new(TopLevelDeclarationTable::new(vec![declaration], &path_fork)),
        Arc::new(ExternalPackageRegistry::default()),
        0,
    )
    .with_template_ir_store(Rc::clone(&shared_store));
    let mut type_environment = TypeEnvironment::new();
    let mut compatibility_cache = TypeCompatibilityCache::new();
    let mut type_interner = AstTypeInterner::new(&mut type_environment, &mut compatibility_cache);
    let mut build_state = TemplateBuildState::new();
    let mut construction_context = TemplateConstructionContext::new(
        Rc::clone(&shared_store),
        Some(parent_tokens.current_span()),
    );

    let opening_span = Some(parent_tokens.current_span());
    let _parsed_head = parse_template_head(
        &mut parent_tokens,
        TemplateHeadParseRequest {
            context: &parent_context,
            type_interner: &mut type_interner,
            build_state: &mut build_state,
            construction_context: &mut construction_context,
            control_flow_validation: TemplateControlFlowValidationMode::RuntimeCapable,
            string_table: &mut string_table,
            path_fork: &mut path_fork,
            expression_builder: &mut expression_builder,
            const_values: &mut const_values,
            opening_span,
            single_expression_child: false,
            position: TemplatePosition::Value,
        },
    )
    .expect("template-valued head should parse");

    let root_children = construction_context.root_children();
    assert_eq!(root_children.len(), 1);
    let store = shared_store.borrow();
    let child_node = store
        .get_node(root_children[0])
        .expect("parser head child should exist");
    match &child_node.kind {
        TemplateIrNodeKind::ChildTemplate { reference, .. } => {
            assert_eq!(reference.root, wrapper.tir_reference.root);
            assert_eq!(reference.phase, wrapper.tir_reference.phase);
            assert_eq!(reference.context, wrapper.tir_reference.context);
        }
        other => panic!(
            "template-valued head must be structural before render-unit preparation, found {other:?}"
        ),
    }
}

#[test]
fn parser_tir_records_template_valued_head_reference_as_child_template() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let shared_store = Rc::new(RefCell::new(TemplateIrStore::new()));

    let wrapper_scope = path_fork
        .try_intern_portable_path("main.moth/#const_template0", &mut string_table)
        .expect("test path fits");
    let wrapper_name = string_table.intern("wrapper");
    let wrapper_path = path_fork
        .try_intern_child(wrapper_scope, wrapper_name)
        .expect("test path fits");

    let wrapper_file_tokens = template_tokens_from_source(
        "[:head]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let wrapper_source_path = wrapper_file_tokens.source_path;
    let canonical_owner = wrapper_file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut wrapper_tokens = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    wrapper_tokens
        .set_position(wrapper_file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let wrapper_context = new_constant_context(wrapper_source_path, &path_fork)
        .with_template_ir_store(Rc::clone(&shared_store));
    let wrapper = Template::new(
        &mut wrapper_tokens,
        wrapper_source_path,
        &wrapper_context,
        &mut expression_builder,
        &mut const_values,
        vec![],
        &mut string_table,
        &mut path_fork,
    )
    .expect("wrapper template should parse");

    let value = expression_builder
        .template(wrapper, ValueMode::ImmutableOwned)
        .expect("wrapper template should convert to an expression")
        .id();
    let declaration = make_test_variable(wrapper_path, value, &expression_builder);

    let parent_file_tokens = template_tokens_from_source(
        "[wrapper: body]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let parent_source_path = parent_file_tokens.source_path;
    let canonical_owner = parent_file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut parent_tokens = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    parent_tokens
        .set_position(parent_file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let parent_context = ScopeContext::new_for_tests(
        ContextKind::Constant,
        parent_source_path,
        Rc::new(TopLevelDeclarationTable::new(vec![declaration], &path_fork)),
        Arc::new(ExternalPackageRegistry::default()),
        0,
    )
    .with_template_ir_store(Rc::clone(&shared_store));
    let parent = Template::new(
        &mut parent_tokens,
        parent_source_path,
        &parent_context,
        &mut expression_builder,
        &mut const_values,
        vec![],
        &mut string_table,
        &mut path_fork,
    )
    .expect("parent template should parse");
    let store = shared_store.borrow();
    let parent_child_ids = tir_root_child_ids(&parent, &store);
    assert_eq!(parent_child_ids.len(), 2);

    let child_template_id = match &store
        .get_node(parent_child_ids[0])
        .expect("head child node should exist")
        .kind
    {
        TemplateIrNodeKind::ChildTemplate { reference, .. } => reference.root,
        other => panic!("expected ChildTemplate head node, found {other:?}"),
    };

    let child_template = store
        .get_template(child_template_id)
        .expect("referenced child parser TIR template should exist");
    assert_eq!(child_template.summary.text_node_count, 1);

    let child_root_children = sequence_child_ids(child_template.root, &store);
    assert_eq!(child_root_children.len(), 1);
    assert_eq!(
        parser_tir_text(child_root_children[0], &store, &string_table),
        "head"
    );

    assert_eq!(
        parser_tir_text(parent_child_ids[1], &store, &string_table),
        " body"
    );
}

#[test]
fn parser_tir_skips_conditional_child_wrappers_for_fresh_control_flow_child() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (parent, store) = parse_template(
        "[$before [:wrap]: [$fresh, if true: body]]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    let parent_child_ids = tir_root_child_ids(&parent, &store);
    // The body starts with a leading space before the control-flow child template.
    assert_eq!(parent_child_ids.len(), 2);

    let child_template_id = match &store
        .get_node(parent_child_ids[1])
        .expect("parent child node should exist")
        .kind
    {
        TemplateIrNodeKind::ChildTemplate { reference, .. } => reference.root,
        other => panic!("expected ChildTemplate node, found {other:?}"),
    };

    let child_template = store
        .get_template(child_template_id)
        .expect("control-flow child parser TIR template should exist");
    assert!(
        child_template.conditional_child_wrapper_set.is_none(),
        "$fresh control-flow child should have no conditional wrapper set"
    );
    assert_eq!(
        child_template.summary.wrapper_count, 0,
        "$fresh control-flow child should have zero wrapper count"
    );
}

#[test]
fn no_prefix_if_finalizes_with_direct_conditional_root() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[if true: body]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    // After render-unit preparation refreshes the conditional body, the owner
    // root is the Conditional directly, not a Sequence wrapping it.
    assert!(
        matches!(
            parser_tir_root_kind(&template, &store),
            TemplateIrNodeKind::Conditional { .. }
        ),
        "no-prefix if should finalize with a direct Conditional root"
    );
}

#[test]
fn no_prefix_loop_finalizes_with_direct_loop_root() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[loop true: body]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    // After render-unit preparation refreshes the loop body, the owner root is
    // the Loop directly — not a Sequence wrapping it.
    assert!(
        matches!(
            parser_tir_root_kind(&template, &store),
            TemplateIrNodeKind::Loop { .. }
        ),
        "no-prefix loop should finalize with a direct Loop root"
    );
}

#[test]
fn linear_template_preserves_sequence_root_shape() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[: before [: child] after]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    // Linear templates (no control flow) always finalize with a Sequence root,
    // unaffected by the direct-control-flow-root optimization.
    assert!(
        matches!(
            parser_tir_root_kind(&template, &store),
            TemplateIrNodeKind::Sequence { .. }
        ),
        "linear template should finalize with a Sequence root"
    );
}

/// Reads the one parser-TIR `SuppliedGuard` child of a guard-only template body.
fn parser_tir_supplied_guard(
    template: &Template,
    store: &TemplateIrStore,
) -> (SlotKey, TemplateIrNodeId) {
    let children = tir_root_child_ids(template, store);
    assert_eq!(
        children.len(),
        1,
        "a guard-only body should record exactly one child"
    );
    match &store
        .get_node(children[0])
        .expect("parser TIR guard node should exist")
        .kind
    {
        TemplateIrNodeKind::SuppliedGuard { key, body } => (key.clone(), *body),
        other => panic!("expected parser TIR SuppliedGuard node, found {other:?}"),
    }
}

/// Reads the `ChildTemplate` edge a guard owns as its body.
fn parser_tir_guard_body_reference(
    body: TemplateIrNodeId,
    store: &TemplateIrStore,
) -> TemplateIrId {
    match &store
        .get_node(body)
        .expect("guard body edge should exist")
        .kind
    {
        TemplateIrNodeKind::ChildTemplate { reference, .. } => reference.root,
        other => panic!("expected a ChildTemplate guard body edge, found {other:?}"),
    }
}

/// Reads the text of a guard's own template root.
fn parser_tir_guard_body_text(
    guard_template_id: TemplateIrId,
    store: &TemplateIrStore,
    string_table: &StringTable,
) -> String {
    let guard_template = store
        .get_template(guard_template_id)
        .expect("guard template should exist");
    assert!(
        !matches!(guard_template.kind, TemplateType::Supplied(_)),
        "a guard's own template must keep an ordinary kind past the parent body"
    );
    let children = match &store
        .get_node(guard_template.root)
        .expect("guard template root should exist")
        .kind
    {
        TemplateIrNodeKind::Sequence { children } => children.to_owned(),
        other => panic!("expected a guard template Sequence root, found {other:?}"),
    };
    assert_eq!(children.len(), 1, "guard body should hold one root child");
    parser_tir_text(children[0], store, string_table)
}

#[test]
fn parser_tir_records_named_supplied_guard() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[:[$supplied title: disabled]]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    let (key, body) = parser_tir_supplied_guard(&template, &store);
    let expected_name = string_table.intern("title");
    assert_eq!(key, SlotKey::Named(expected_name));
    let reference = parser_tir_guard_body_reference(body, &store);
    assert_eq!(
        parser_tir_guard_body_text(reference, &store, &string_table),
        " disabled"
    );
}

#[test]
fn parser_tir_records_positional_supplied_guard() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[:[$supplied 1: one]]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    let (key, body) = parser_tir_supplied_guard(&template, &store);
    assert_eq!(key, SlotKey::Positional(1));
    let reference = parser_tir_guard_body_reference(body, &store);
    assert_eq!(
        parser_tir_guard_body_text(reference, &store, &string_table),
        " one"
    );
}

#[test]
fn parser_tir_records_default_supplied_guard() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[:[$supplied: any]]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    let (key, body) = parser_tir_supplied_guard(&template, &store);
    assert_eq!(key, SlotKey::Default);
    let reference = parser_tir_guard_body_reference(body, &store);
    assert_eq!(
        parser_tir_guard_body_text(reference, &store, &string_table),
        " any"
    );
}

#[test]
fn parser_tir_supplied_guard_keeps_authored_formatter() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let (template, store) = parse_template(
        "[:[$html, $supplied title:[\"<i>x</i>\"]]]",
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
        &mut expression_builder,
        &mut const_values,
    );
    let store = store.borrow();

    let (key, body) = parser_tir_supplied_guard(&template, &store);
    assert_eq!(key, SlotKey::Named(string_table.intern("title")));
    let guard_template_id = parser_tir_guard_body_reference(body, &store);
    let guard_template = store
        .get_template(guard_template_id)
        .expect("guard template should exist");
    assert_eq!(
        guard_template.style.id, "html",
        "the formatter sharing a guard head must format the guard body"
    );
}

#[test]
fn unresolved_supplied_guard_folds_to_no_output() {
    assert_eq!(
        folded_template_output("[:<button[$supplied disabled:[\" disabled\"]]>[$slot]</button>]"),
        "<button></button>",
        "an unresolved guard must not emit its wrappers or content"
    );
}

/// One composed source-level wrapper application plus the owners that inspect or fold it.
///
/// WHAT: pairs the parsed application template and its exact scope context with the string,
///       expression and constant owners that produced it.
/// WHY: folding only needs the text, but guard-placement tests must read the composed TIR that
///      lives behind the same context, so one setup serves both without a second parser path.
struct ComposedWrapperApplicationFixture {
    template: Template,
    context: ScopeContext,
    string_table: StringTable,
    expression_builder: AstExpressionBuilder,
    const_values: ConstValueStore,
}

/// Declares `wrapper_source` as `wrapper` and parses `application_source` around it.
///
/// WHAT: mirrors an authored `wrapper #= [...]` declaration followed by an
///       application `[wrapper: ...]` in one module.
/// WHY: source-level guard resolution needs the real wrapper-composition path,
///      not a hand-built TIR fixture.
fn composed_wrapper_application_fixture(
    wrapper_source: &str,
    application_source: &str,
) -> ComposedWrapperApplicationFixture {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut span_builder = ExtendedSpanBuilder::new();
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let shared_store = Rc::new(RefCell::new(TemplateIrStore::new()));

    let scope = path_fork
        .try_intern_portable_path("main.moth/#const_template0", &mut string_table)
        .expect("test path fits");
    let wrapper_name = string_table.intern("wrapper");
    let wrapper_path = path_fork
        .try_intern_child(scope, wrapper_name)
        .expect("test path fits");

    let wrapper_file_tokens = template_tokens_from_source(
        wrapper_source,
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let wrapper_source_path = wrapper_file_tokens.source_path;
    let wrapper_context = new_constant_context(wrapper_source_path, &path_fork)
        .with_template_ir_store(Rc::clone(&shared_store));
    let canonical_owner = wrapper_file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut wrapper_tokens = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    wrapper_tokens
        .set_position(wrapper_file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let wrapper = Template::new(
        &mut wrapper_tokens,
        wrapper_source_path,
        &wrapper_context,
        &mut expression_builder,
        &mut const_values,
        vec![],
        &mut string_table,
        &mut path_fork,
    )
    .expect("supplied wrapper declaration should parse");
    let wrapper_value = expression_builder
        .template(wrapper, ValueMode::ImmutableOwned)
        .expect("wrapper template should convert to an expression")
        .id();
    let declaration = make_test_variable(wrapper_path, wrapper_value, &expression_builder);

    let application_file_tokens = template_tokens_from_source(
        application_source,
        &mut string_table,
        &mut span_builder,
        &mut path_fork,
    );
    let application_source_path = application_file_tokens.source_path;
    let application_context =
        constant_template_context(&application_source_path, &[declaration], &path_fork)
            .with_template_ir_store(Rc::clone(&shared_store));
    let canonical_owner = application_file_tokens.canonical_owner();
    let canonical_range = canonical_owner
        .full_range()
        .expect("test token stream must expose canonical source range");
    let mut application_tokens = AstCursor::from_source_tokens(&canonical_owner, canonical_range)
        .expect("test token stream must expose an AST cursor");
    application_tokens
        .set_position(application_file_tokens.opener_index)
        .expect("test token stream position must remain in canonical range");
    let template = Template::new(
        &mut application_tokens,
        application_source_path,
        &application_context,
        &mut expression_builder,
        &mut const_values,
        vec![],
        &mut string_table,
        &mut path_fork,
    )
    .expect("supplied wrapper application should parse");

    ComposedWrapperApplicationFixture {
        template,
        context: application_context,
        string_table,
        expression_builder,
        const_values,
    }
}

/// Folds one composed wrapper application to its rendered text.
fn folded_wrapper_application(wrapper_source: &str, application_source: &str) -> String {
    let ComposedWrapperApplicationFixture {
        template,
        context,
        mut string_table,
        mut expression_builder,
        mut const_values,
    } = composed_wrapper_application_fixture(wrapper_source, application_source);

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
fn balanced_formatter_with_supplied_guard_renders_in_either_order() {
    for wrapper in [
        "[:[$code \"text\", $supplied title:[$not_a_directive]]]",
        "[:[$supplied title, $code \"text\":[$not_a_directive]]]",
    ] {
        assert_eq!(
            folded_wrapper_application(wrapper, "[wrapper:[$in title:]]"),
            "<code class='codeblock'>[$not_a_directive]</code>",
            "{wrapper}"
        );
    }
    for wrapper in [
        "[:[$css, $supplied title:.button[data-kind=\"cta\"] { color: red; }]]",
        "[:[$supplied title, $css:.button[data-kind=\"cta\"] { color: red; }]]",
    ] {
        assert_eq!(
            folded_wrapper_application(wrapper, "[wrapper:[$in title:]]"),
            ".button[data-kind=\"cta\"] { color: red; }",
            "{wrapper}"
        );
    }
}

#[test]
fn supplied_guard_resolves_when_head_referenced_wrapper_is_applied() {
    let rendered = folded_wrapper_application(
        "[:<button[$supplied disabled:[\" disabled\"]]>[$slot]</button>]",
        "[wrapper:[$in disabled:] Go]",
    );

    assert_eq!(
        rendered, "<button disabled> Go</button>",
        "a present guard must emit its body once before the slot content"
    );
    assert_eq!(
        rendered.matches(" disabled").count(),
        1,
        "one guard occurrence emits its body once"
    );
}

#[test]
fn supplied_guard_stays_absent_without_contribution() {
    let rendered = folded_wrapper_application(
        "[:<button[$supplied disabled:[\" disabled\"]]>[$slot]</button>]",
        "[wrapper:Go]",
    );

    assert_eq!(
        rendered, "<button>Go</button>",
        "an absent guard must emit nothing"
    );
}

#[test]
fn supplied_guard_emits_body_once_for_repeated_contributions() {
    let rendered = folded_wrapper_application(
        "[:<button[$supplied disabled:[\" disabled\"]]>[$slot]</button>]",
        "[wrapper:[$in disabled:][$in disabled:] Go]",
    );

    assert_eq!(
        rendered, "<button disabled> Go</button>",
        "the body emits once regardless of contribution count"
    );
}

#[test]
fn supplied_guard_keeps_named_slot_concatenation() {
    let rendered = folded_wrapper_application(
        "[:<b[$supplied disabled:[\" disabled\"]]>[$slot disabled]</b>]",
        "[wrapper:[$in disabled:X][$in disabled:Y]]",
    );

    assert_eq!(
        rendered, "<b disabled>XY</b>",
        "ordinary named-slot occurrences keep concatenating contributions"
    );
}

#[test]
fn supplied_guard_positional_key_tracks_loose_content() {
    let rendered =
        folded_wrapper_application("[:<p[$supplied 1:[\" one\"]]></p>]", "[wrapper: body]");

    assert_eq!(
        rendered, "<p one></p>",
        "loose content routes presence to a positional guard key"
    );
}

#[test]
fn supplied_guard_default_key_tracks_loose_content() {
    let rendered =
        folded_wrapper_application("[:<p[$supplied:[\" any\"]]></p>]", "[wrapper: body]");

    assert_eq!(
        rendered, "<p any></p>",
        "loose content routes presence to a default guard key"
    );
}

/// Counts unresolved guard nodes and open slot occurrences for one key in a composed tree.
///
/// WHAT: walks the composed TIR through sequences, child templates, insert contributions,
///       conditional and loop bodies and guard bodies.
/// WHY: a guard authored in contribution content must not be resolved by the receiver it fills,
///      and rendered output cannot show that difference because both an unresolved guard and an
///      unfilled slot emit nothing.
fn unresolved_composition_counts(
    template: &Template,
    context: &ScopeContext,
    key: StringId,
) -> (usize, usize) {
    fn walk(
        store: &TemplateIrStore,
        node_id: TemplateIrNodeId,
        key: StringId,
        guards: &mut usize,
        slots: &mut usize,
        visited_templates: &mut Vec<TemplateIrId>,
    ) {
        let Some(node) = store.get_node(node_id) else {
            return;
        };
        match &node.kind {
            TemplateIrNodeKind::SuppliedGuard {
                key: guard_key,
                body,
            } => {
                if *guard_key == SlotKey::Named(key) {
                    *guards += 1;
                }
                walk(store, *body, key, guards, slots, visited_templates);
            }
            TemplateIrNodeKind::Slot { placeholder } => {
                if !placeholder.closed && placeholder.key == SlotKey::Named(key) {
                    *slots += 1;
                }
            }
            TemplateIrNodeKind::Sequence { children } => {
                for child_id in children {
                    walk(store, *child_id, key, guards, slots, visited_templates);
                }
            }
            TemplateIrNodeKind::ChildTemplate { reference, .. } => {
                if visited_templates.contains(&reference.root) {
                    return;
                }
                visited_templates.push(reference.root);
                if let Some(child) = store.get_template(reference.root) {
                    walk(store, child.root, key, guards, slots, visited_templates);
                }
            }
            TemplateIrNodeKind::InsertContribution { template } => {
                if let Some(contribution) = store.get_template(*template) {
                    walk(
                        store,
                        contribution.root,
                        key,
                        guards,
                        slots,
                        visited_templates,
                    );
                }
            }
            TemplateIrNodeKind::Conditional { body, .. } => {
                walk(store, *body, key, guards, slots, visited_templates);
            }
            TemplateIrNodeKind::Loop {
                body,
                aggregate_wrapper,
                ..
            } => {
                walk(store, *body, key, guards, slots, visited_templates);
                if let Some(wrapper_id) = aggregate_wrapper {
                    walk(store, *wrapper_id, key, guards, slots, visited_templates);
                }
            }
            _ => {}
        }
    }

    let store = context.template_ir_store.borrow();
    let mut guards = 0;
    let mut slots = 0;
    let mut visited_templates = Vec::new();
    if let Some(template_ir) = store.get_template(template.tir_reference.root) {
        walk(
            &store,
            template_ir.root,
            key,
            &mut guards,
            &mut slots,
            &mut visited_templates,
        );
    }
    (guards, slots)
}

#[test]
fn supplied_guard_in_contribution_body_mirrors_slot_reachability() {
    // The receiver declares `disabled` and the application routes it, but the guard and the
    // slot are authored inside the contribution body. Contribution content belongs to the
    // enclosing composition, so neither may be resolved by the receiver that it fills.
    let wrapper = "[:<div data-x=\"[$slot disabled]\">[$slot]</div>]";
    let guard_insert = "[wrapper:[$in disabled: [$supplied disabled:GUARD]]]";
    let slot_insert = "[wrapper:[$in disabled: [$slot disabled]]]";
    let guard_loose = "[wrapper:[$in disabled:][$supplied disabled:GUARD]]";
    let slot_loose = "[wrapper:[$in disabled:][$slot disabled]]";

    for (guard_source, slot_source, placement) in [
        (guard_insert, slot_insert, "insert body"),
        (guard_loose, slot_loose, "loose contribution"),
    ] {
        let mut guard_fixture = composed_wrapper_application_fixture(wrapper, guard_source);
        let guard_key = guard_fixture.string_table.intern("disabled");
        let (guard_count, guard_slots) = unresolved_composition_counts(
            &guard_fixture.template,
            &guard_fixture.context,
            guard_key,
        );
        assert_eq!(
            (guard_count, guard_slots),
            (1, 0),
            "a guard in a {placement} must stay unresolved for the enclosing composition even \
             when the receiver routed its key"
        );

        let mut slot_fixture = composed_wrapper_application_fixture(wrapper, slot_source);
        let slot_key = slot_fixture.string_table.intern("disabled");
        let (slot_guards, slot_count) =
            unresolved_composition_counts(&slot_fixture.template, &slot_fixture.context, slot_key);
        assert_eq!(
            (slot_guards, slot_count),
            (0, 0),
            "a slot authored in a {placement} is a declaration, not receiver content, so the \
             receiver must not splice or fill it"
        );

        let guard_rendered = folded_wrapper_application(wrapper, guard_source);
        let slot_rendered = folded_wrapper_application(wrapper, slot_source);
        assert_eq!(
            guard_rendered, slot_rendered,
            "a guard in a {placement} must render exactly like a slot in the same position"
        );
        assert!(
            !guard_rendered.contains("GUARD"),
            "the receiver's routed presence must not select a contribution-authored guard body"
        );
    }
}
