//! Tests for TIR slot routing, expansion and receiver application.
//!
//! Schema and occurrence facts are owned by `slot_layout`. These tests pin
//! routing buckets, placeholder expansion and composed child identity.

use super::super::ids::{TemplateIrId, TemplateIrNodeId};
use super::super::node::{TemplateIr, TemplateIrNode, TemplateIrNodeKind};
use super::super::overlays::{TemplateViewContext, TirExpressionOverlay, TirSlotResolutionOverlay};
use super::super::preparation::{TemplatePreparationMode, TemplatePreparationOutcome};
use super::super::prepare_tir_view;
use super::super::refs::TemplateTirChildReference;
use super::super::slot_composition::contributions::route_tir_fill_nodes_against_schema;
use super::super::slot_composition::helpers::children_of_node;
use super::super::slot_composition::{
    HeadReceiver, TirSlotContributions, WrapperApplicationInputs, apply_head_receiver,
};
use super::super::slot_layout::{TirSlotSchema, collect_tir_slot_layout, collect_tir_slot_schema};
use super::super::slot_plan::{TemplateSlotPlan, TemplateSlotSitePlan};
use super::super::store::TemplateIrStore;
use super::super::summary::{TemplateIrSummary, summarize_existing_root};
use super::super::view::{TemplateTirPhase, TirView};
use super::builder::TemplateIrBuilder;
use super::support::expand_tir_slot_placeholders;
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringValue, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::expression_store::{AstExpressionBuilder, ExprId};
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::{
    SlotKey, Style, TemplateSegmentOrigin, TemplateType,
};
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBranchSelector, TemplateLoopHeader,
};
use crate::compiler_frontend::ast::templates::template_slots::RuntimeSlotSiteId;
use crate::compiler_frontend::ast::{ContextKind, ScopeContext, TopLevelDeclarationTable};
use crate::compiler_frontend::compiler_errors::InfrastructureFailureKind;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::InvalidTemplateSlotView;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::compiler_messages::{DiagnosticBag, InvalidTemplateSlotReason};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::value_mode::ValueMode;

fn slot_summary(slot_count: u32) -> TemplateIrSummary {
    TemplateIrSummary {
        slot_count,
        ..TemplateIrSummary::default()
    }
}

fn bool_expression(
    expressions: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    value: bool,
) -> ExprId {
    expressions
        .bool(const_values, value, None, ValueMode::ImmutableOwned)
        .expect("test bool should construct")
        .id()
}

fn build_single_slot_template(store: &mut TemplateIrStore, key: SlotKey) -> TemplateIrId {
    let mut builder = TemplateIrBuilder::new(store);
    let slot_node = builder.push_slot_node(key, None);
    builder.finish_template(
        slot_node,
        Style::default(),
        TemplateType::String,
        slot_summary(1),
        None,
    )
}

fn build_slot_insert_template(
    store: &mut TemplateIrStore,
    target: SlotKey,
    text: &str,
    string_table: &mut StringTable,
) -> TemplateIrId {
    let text_id = string_table.intern(text);
    let byte_len = string_table.resolve(text_id).len();

    let mut builder = TemplateIrBuilder::new(store);
    let root = builder.push_text_node(text_id, byte_len, TemplateSegmentOrigin::Body, None);

    builder.finish_template(
        root,
        Style::default(),
        TemplateType::SlotInsert(target),
        TemplateIrSummary::default(),
        None,
    )
}

fn build_text_node(
    store: &mut TemplateIrStore,
    string_table: &mut StringTable,
    text: &str,
    origin: TemplateSegmentOrigin,
) -> TemplateIrNodeId {
    let text_id = string_table.intern(text);
    let byte_len = string_table.resolve(text_id).len();

    let mut builder = TemplateIrBuilder::new(store);
    builder.push_text_node(text_id, byte_len, origin, None)
}

fn build_child_template_node(
    store: &mut TemplateIrStore,
    string_table: &mut StringTable,
) -> TemplateIrNodeId {
    let text_id = string_table.intern("child");
    let byte_len = string_table.resolve(text_id).len();

    let mut builder = TemplateIrBuilder::new(store);
    let root = builder.push_text_node(text_id, byte_len, TemplateSegmentOrigin::Body, None);
    let child_template_id = builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );

    builder.push_child_template_node(child_template_id, None)
}

fn build_fill_template(store: &mut TemplateIrStore, nodes: Vec<TemplateIrNodeId>) -> TemplateIrId {
    let mut builder = TemplateIrBuilder::new(store);
    let root = builder.push_sequence_node(nodes, None);

    builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    )
}

/// Builds a template whose root is a sequence of the given child nodes.
fn build_template_with_children(
    store: &mut TemplateIrStore,
    children: Vec<TemplateIrNodeId>,
) -> TemplateIrId {
    let child_template_count = children
        .iter()
        .filter(|&&child_id| {
            store
                .get_node(child_id)
                .is_some_and(|node| matches!(node.kind, TemplateIrNodeKind::ChildTemplate { .. }))
        })
        .count() as u32;

    let mut builder = TemplateIrBuilder::new(store);
    let root = builder.push_sequence_node(children, None);

    builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary {
            child_template_count,
            ..TemplateIrSummary::default()
        },
        None,
    )
}

/// Builds a `ChildTemplate` node referencing an existing template.
fn build_child_template_node_for_template(
    store: &mut TemplateIrStore,
    template_id: TemplateIrId,
) -> TemplateIrNodeId {
    let mut builder = TemplateIrBuilder::new(store);
    builder.push_child_template_node(template_id, None)
}
fn build_wrapper_with_slots(store: &mut TemplateIrStore, keys: Vec<SlotKey>) -> TemplateIrId {
    let mut builder = TemplateIrBuilder::new(store);

    let slot_nodes: Vec<TemplateIrNodeId> = keys
        .into_iter()
        .map(|key| builder.push_slot_node(key, None))
        .collect();

    let slot_count = slot_nodes.len();
    let root = builder.push_sequence_node(slot_nodes, None);

    builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        slot_summary(u32::try_from(slot_count).unwrap_or(u32::MAX)),
        None,
    )
}

fn assert_invalid_template_slot_reason(error: TemplateError, expected: InvalidTemplateSlotReason) {
    let TemplateError::Diagnostic(error) = error else {
        panic!("authored slot failure should remain a source diagnostic");
    };
    let diagnostic = compact_bag_for_test(DiagnosticBag::from(error), None);
    let facts = diagnostic
        .first()
        .expect("slot error should compact to one record")
        .family_view::<InvalidTemplateSlotView>()
        .expect("slot error should retain typed facts");
    assert_eq!(facts.reason, expected);
}

fn assert_internal_authority_error(error: &TemplateError, expected_message: &str) {
    let TemplateError::Infrastructure(error) = error else {
        panic!("malformed composition authority should remain an infrastructure error");
    };
    let error = &error.primary;

    assert_eq!(error.kind, InfrastructureFailureKind::Internal);
    assert!(
        error.message.contains(expected_message),
        "expected infrastructure message containing {expected_message:?}, got {:?}",
        error.message
    );
}

// -------------------------
//  Expansion Test Helpers
// -------------------------

/// Returns the root node ID of a template.
fn template_root_node_id(template_id: TemplateIrId, store: &TemplateIrStore) -> TemplateIrNodeId {
    store
        .get_template(template_id)
        .expect("template should exist in store")
        .root
}

#[track_caller]
fn template_children(template_id: TemplateIrId, store: &TemplateIrStore) -> &[TemplateIrNodeId] {
    store
        .sequence_children(template_root_node_id(template_id, store))
        .expect("expected a template with a sequence root")
}

/// Returns the text content of a Text node, if the node is a Text node.
fn text_node_text(
    node_id: TemplateIrNodeId,
    store: &TemplateIrStore,
    string_table: &StringTable,
) -> Option<String> {
    let node = store.get_node(node_id)?;

    match &node.kind {
        TemplateIrNodeKind::Text { text, .. } => Some(string_table.resolve(*text).to_owned()),
        _ => None,
    }
}

/// Builds a wrapper template containing a sequence of the given slot keys.
fn build_wrapper_with_slot_sequence(
    store: &mut TemplateIrStore,
    keys: Vec<SlotKey>,
) -> TemplateIrId {
    let mut builder = TemplateIrBuilder::new(store);

    let slot_nodes: Vec<TemplateIrNodeId> = keys
        .into_iter()
        .map(|key| builder.push_slot_node(key, None))
        .collect();

    let slot_count = slot_nodes.len();
    let root = builder.push_sequence_node(slot_nodes, None);

    builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        slot_summary(u32::try_from(slot_count).unwrap_or(u32::MAX)),
        None,
    )
}

/// Builds a wrapper template with alternating Text and Slot children.
fn build_text_slot_text_wrapper(
    store: &mut TemplateIrStore,
    string_table: &mut StringTable,
    key: SlotKey,
) -> TemplateIrId {
    build_text_slot_text_wrapper_with_markers(store, string_table, key, "before", "after")
}

/// Builds a wrapper template with alternating Text and Slot children, using
/// caller-supplied marker text so distinct wrappers can be told apart.
///
/// WHY: identical wrappers cannot prove the innermost-to-outermost wrapping
///      order; distinct before/after markers expose which layer is innermost.
fn build_text_slot_text_wrapper_with_markers(
    store: &mut TemplateIrStore,
    string_table: &mut StringTable,
    key: SlotKey,
    before: &str,
    after: &str,
) -> TemplateIrId {
    let mut builder = TemplateIrBuilder::new(store);

    let before_text_id = string_table.intern(before);
    let before_text_len = string_table.resolve(before_text_id).len();
    let before_text = builder.push_text_node(
        before_text_id,
        before_text_len,
        TemplateSegmentOrigin::Body,
        None,
    );

    let slot_node = builder.push_slot_node(key, None);

    let after_text_id = string_table.intern(after);
    let after_text_len = string_table.resolve(after_text_id).len();
    let after_text = builder.push_text_node(
        after_text_id,
        after_text_len,
        TemplateSegmentOrigin::Body,
        None,
    );

    let root = builder.push_sequence_node(vec![before_text, slot_node, after_text], None);

    builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        slot_summary(1),
        None,
    )
}

/// Builds a TIR template whose root is a single Text node.
fn build_single_text_template(
    store: &mut TemplateIrStore,
    string_table: &mut StringTable,
    text: &str,
) -> TemplateIrId {
    let mut builder = TemplateIrBuilder::new(store);
    let text_id = string_table.intern(text);
    let text_len = string_table.resolve(text_id).len();
    let root = builder.push_text_node(text_id, text_len, TemplateSegmentOrigin::Body, None);

    builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    )
}

#[test]
fn schema_from_default_slot_only() {
    let mut store = TemplateIrStore::new();
    let template_id = build_single_slot_template(&mut store, SlotKey::Default);

    let schema =
        collect_tir_slot_schema(&store, template_id).expect("schema extraction should succeed");

    assert!(schema.has_default_slot);
    assert!(schema.named_slots.is_empty());
    assert!(schema.positional_slots.is_empty());
    assert!(schema.has_any_slots());
}

#[test]
fn schema_from_named_slots() {
    let mut string_table = StringTable::new();
    let name_alpha = string_table.intern("alpha");
    let name_beta = string_table.intern("beta");

    let mut store = TemplateIrStore::new();
    let mut builder = TemplateIrBuilder::new(&mut store);

    let alpha_slot = builder.push_slot_node(SlotKey::Named(name_alpha), None);
    let beta_slot = builder.push_slot_node(SlotKey::Named(name_beta), None);
    let root = builder.push_sequence_node(vec![alpha_slot, beta_slot], None);
    let template_id = builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );

    let schema =
        collect_tir_slot_schema(&store, template_id).expect("schema extraction should succeed");

    assert!(!schema.has_default_slot);
    assert_eq!(
        schema.named_slots,
        [name_alpha, name_beta].into_iter().collect()
    );
    assert!(schema.positional_slots.is_empty());
    assert!(schema.has_any_slots());
}

#[test]
fn schema_from_positional_slots() {
    let mut store = TemplateIrStore::new();
    let mut builder = TemplateIrBuilder::new(&mut store);

    let slot_0 = builder.push_slot_node(SlotKey::Positional(0), None);
    let slot_1 = builder.push_slot_node(SlotKey::Positional(1), None);
    let slot_2 = builder.push_slot_node(SlotKey::Positional(2), None);
    let root = builder.push_sequence_node(vec![slot_0, slot_1, slot_2], None);
    let template_id = builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );

    let schema =
        collect_tir_slot_schema(&store, template_id).expect("schema extraction should succeed");

    assert!(!schema.has_default_slot);
    assert!(schema.named_slots.is_empty());
    assert_eq!(schema.positional_slots, [0, 1, 2]);
    assert!(schema.has_any_slots());
}

#[test]
fn schema_from_mixed_slot_types() {
    let mut string_table = StringTable::new();
    let name_id = string_table.intern("title");

    let mut store = TemplateIrStore::new();
    let mut builder = TemplateIrBuilder::new(&mut store);

    let default_slot = builder.push_slot_node(SlotKey::Default, None);
    let named_slot = builder.push_slot_node(SlotKey::Named(name_id), None);
    let positional_slot = builder.push_slot_node(SlotKey::Positional(0), None);
    let root = builder.push_sequence_node(vec![default_slot, named_slot, positional_slot], None);
    let template_id = builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );

    let schema =
        collect_tir_slot_schema(&store, template_id).expect("schema extraction should succeed");

    assert!(schema.has_default_slot);
    assert_eq!(schema.named_slots, [name_id].into_iter().collect());
    assert_eq!(schema.positional_slots, [0]);
    assert!(schema.has_any_slots());
}

#[test]
fn schema_from_nested_child_template_containing_slot() {
    let mut string_table = StringTable::new();
    let name_id = string_table.intern("child_slot");

    let mut store = TemplateIrStore::new();
    let mut builder = TemplateIrBuilder::new(&mut store);

    let child_slot = builder.push_slot_node(SlotKey::Named(name_id), None);
    let child_template_id = builder.finish_template(
        child_slot,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );

    let child_reference = builder.push_child_template_node(child_template_id, None);
    let root = builder.push_sequence_node(vec![child_reference], None);
    let parent_template_id = builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );

    let schema = collect_tir_slot_schema(&store, parent_template_id)
        .expect("schema extraction should succeed");

    assert!(!schema.has_default_slot);
    assert_eq!(schema.named_slots, [name_id].into_iter().collect());
    assert!(schema.positional_slots.is_empty());
    assert!(schema.has_any_slots());
}

#[test]
fn schema_from_conditional_containing_slot() {
    let mut string_table = StringTable::new();
    let name_id = string_table.intern("branch_slot");

    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut builder = TemplateIrBuilder::new(&mut store);

    let conditional_body_slot = builder.push_slot_node(SlotKey::Named(name_id), None);
    let conditional = builder.push_conditional_node(
        TemplateBranchSelector::Bool(bool_expression(&mut expressions, &mut const_values, true)),
        conditional_body_slot,
        None,
    );
    let template_id = builder.finish_template(
        conditional,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );

    let schema =
        collect_tir_slot_schema(&store, template_id).expect("schema extraction should succeed");

    assert!(!schema.has_default_slot);
    assert_eq!(schema.named_slots, [name_id].into_iter().collect());
    assert!(schema.positional_slots.is_empty());
    assert!(schema.has_any_slots());
}

#[test]
fn schema_from_loop_containing_slot() {
    let mut string_table = StringTable::new();
    let name_id = string_table.intern("loop_slot");

    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut builder = TemplateIrBuilder::new(&mut store);

    let body_slot = builder.push_slot_node(SlotKey::Named(name_id), None);
    let loop_node = builder.push_loop_node(
        TemplateLoopHeader::Conditional {
            condition: bool_expression(&mut expressions, &mut const_values, true),
        },
        body_slot,
        None,
        None,
    );
    let template_id = builder.finish_template(
        loop_node,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );

    let schema =
        collect_tir_slot_schema(&store, template_id).expect("schema extraction should succeed");

    assert!(!schema.has_default_slot);
    assert_eq!(schema.named_slots, [name_id].into_iter().collect());
    assert!(schema.positional_slots.is_empty());
    assert!(schema.has_any_slots());
}

#[test]
fn loose_fill_target_prefers_positional_slot_after_default_in_conditional_body() {
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut builder = TemplateIrBuilder::new(&mut store);

    let default_slot = builder.push_slot_node(SlotKey::Default, None);
    let positional_slot = builder.push_slot_node(SlotKey::Positional(2), None);
    let body = builder.push_sequence_node(vec![default_slot, positional_slot], None);
    let root = builder.push_conditional_node(
        TemplateBranchSelector::Bool(bool_expression(&mut expressions, &mut const_values, true)),
        body,
        None,
    );
    let template_id = builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::empty(),
        None,
    );

    let schema =
        collect_tir_slot_schema(&store, template_id).expect("schema extraction should succeed");

    assert!(schema.has_default_slot);
    assert!(schema.named_slots.is_empty());
    assert_eq!(schema.positional_slots, [2]);
    assert!(schema.has_any_slots());

    assert_eq!(
        schema.loose_target_at(0),
        Some(SlotKey::Positional(2)),
        "positional loose fill should win even when default appears first in the body"
    );
}

#[test]
fn loose_fill_target_prefers_aggregate_positional_slot_after_loop_body_default() {
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut builder = TemplateIrBuilder::new(&mut store);

    let body_default_slot = builder.push_slot_node(SlotKey::Default, None);
    let aggregate_positional_slot = builder.push_slot_node(SlotKey::Positional(1), None);
    let aggregate_wrapper = builder.push_sequence_node(vec![aggregate_positional_slot], None);
    let root = builder.push_loop_node(
        TemplateLoopHeader::Conditional {
            condition: bool_expression(&mut expressions, &mut const_values, true),
        },
        body_default_slot,
        Some(aggregate_wrapper),
        None,
    );
    let template_id = builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::empty(),
        None,
    );

    let schema =
        collect_tir_slot_schema(&store, template_id).expect("schema extraction should succeed");

    assert!(schema.has_default_slot);
    assert!(schema.named_slots.is_empty());
    assert_eq!(schema.positional_slots, [1]);
    assert!(schema.has_any_slots());

    assert_eq!(
        schema.loose_target_at(0),
        Some(SlotKey::Positional(1)),
        "aggregate-wrapper slots must participate in positional loose-fill selection"
    );
}

#[test]
fn repeated_default_slots_are_valid_replay_sites() {
    let mut store = TemplateIrStore::new();
    let mut builder = TemplateIrBuilder::new(&mut store);

    let first_default = builder.push_slot_node(SlotKey::Default, None);
    let second_default = builder.push_slot_node(SlotKey::Default, None);
    let root = builder.push_sequence_node(vec![first_default, second_default], None);
    let template_id = builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );

    let schema =
        collect_tir_slot_schema(&store, template_id).expect("repeated default slots are valid");
    assert!(schema.has_default_slot);
    assert_eq!(
        schema.ordered_slot_keys(&StringTable::new()),
        vec![SlotKey::Default]
    );

    let placeholders = collect_tir_slot_layout(&store, template_id)
        .expect("placeholder layout should list every occurrence")
        .placeholders;
    assert_eq!(placeholders.len(), 2);
    assert!(
        placeholders
            .iter()
            .all(|placeholder| placeholder.key == SlotKey::Default)
    );
}

#[test]
fn expansion_keeps_defaulted_occurrence_without_routed_content() {
    let mut string_table = StringTable::new();
    let mut store = TemplateIrStore::new();
    let mut const_values = ConstValueStore::default();
    let default = const_values
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Text(string_table.intern("fallback"))),
            None,
        )
        .expect("test default inserts");

    let (wrapper_id, root) = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let slot = builder.push_slot_node_with_default(SlotKey::Default, default, None);
        let template_id = builder.finish_template(
            slot,
            Style::default(),
            TemplateType::String,
            slot_summary(1),
            None,
        );
        (template_id, slot)
    };

    let expanded =
        expand_tir_slot_placeholders(&mut store, wrapper_id, &TirSlotContributions::default())
            .expect("default-only expansion should succeed");

    assert_ne!(
        expanded, root,
        "an unrouted default must be closed on a derived occurrence"
    );
    let TemplateIrNodeKind::Slot { placeholder } =
        &store.get_node(expanded).expect("expanded root exists").kind
    else {
        panic!("expanded default occurrence must remain a slot");
    };
    assert!(
        placeholder.closed,
        "the application must fix the unrouted default occurrence"
    );
    assert_eq!(placeholder.default, Some(default));

    let layout = collect_tir_slot_layout(&store, wrapper_id)
        .expect("the shared receiver keeps its authored occurrence open");
    assert_eq!(layout.placeholders.len(), 1);
    assert_eq!(layout.placeholders[0].default, Some(default));
}

#[test]
fn explicit_empty_contribution_replaces_occurrence_default() {
    let mut string_table = StringTable::new();
    let mut store = TemplateIrStore::new();
    let mut const_values = ConstValueStore::default();
    let default = const_values
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Text(string_table.intern("fallback"))),
            None,
        )
        .expect("test default inserts");

    let (wrapper_id, root) = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let slot = builder.push_slot_node_with_default(SlotKey::Default, default, None);
        let template_id = builder.finish_template(
            slot,
            Style::default(),
            TemplateType::String,
            slot_summary(1),
            None,
        );
        (template_id, slot)
    };
    let empty_node = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Text {
            text: string_table.intern(""),
            byte_len: 0,
            origin: TemplateSegmentOrigin::Body,
        },
        None,
    ));
    let mut routed = TirSlotContributions::default();
    routed.extend_nodes(&SlotKey::Default, [empty_node]);

    let expanded = expand_tir_slot_placeholders(&mut store, wrapper_id, &routed)
        .expect("explicit empty contribution should expand");

    assert_ne!(expanded, root);
    let TemplateIrNodeKind::Sequence { children } =
        &store.get_node(expanded).expect("expanded root exists").kind
    else {
        panic!("expanded occurrence must be a contribution sequence");
    };
    assert_eq!(
        children,
        &vec![empty_node],
        "an explicitly empty routed contribution suppresses the default"
    );
}

#[test]
fn explicit_empty_named_contribution_replaces_occurrence_default() {
    let mut string_table = StringTable::new();
    let mut store = TemplateIrStore::new();
    let mut const_values = ConstValueStore::default();
    let name = string_table.intern("title");
    let default = const_values
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Text(
                string_table.intern("Title fallback"),
            )),
            None,
        )
        .expect("test default inserts");

    let (wrapper_id, root) = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let slot = builder.push_slot_node_with_default(SlotKey::Named(name), default, None);
        let template_id = builder.finish_template(
            slot,
            Style::default(),
            TemplateType::String,
            slot_summary(1),
            None,
        );
        (template_id, slot)
    };

    // `[in title:]` routes the named target with no content. Presence must
    // survive routing even though the node list is empty.
    let mut routed = TirSlotContributions::default();
    routed.extend_nodes(&SlotKey::Named(name), []);

    let expanded = expand_tir_slot_placeholders(&mut store, wrapper_id, &routed)
        .expect("explicit empty named contribution should expand");

    assert_ne!(
        expanded, root,
        "an explicitly empty named contribution must replace the named default"
    );
    let TemplateIrNodeKind::Sequence { children } =
        &store.get_node(expanded).expect("expanded root exists").kind
    else {
        panic!("expanded named occurrence must be a contribution sequence");
    };
    assert!(
        children.is_empty(),
        "the named default must be suppressed by routed presence alone"
    );
}

#[test]
fn ordered_slot_keys_returns_deterministic_order() {
    let mut string_table = StringTable::new();
    let name_z = string_table.intern("zulu");
    let name_a = string_table.intern("alpha");

    let mut store = TemplateIrStore::new();
    let mut builder = TemplateIrBuilder::new(&mut store);

    let named_z = builder.push_slot_node(SlotKey::Named(name_z), None);
    let positional_2 = builder.push_slot_node(SlotKey::Positional(2), None);
    let default_slot = builder.push_slot_node(SlotKey::Default, None);
    let named_a = builder.push_slot_node(SlotKey::Named(name_a), None);
    let positional_0 = builder.push_slot_node(SlotKey::Positional(0), None);
    let root = builder.push_sequence_node(
        vec![named_z, positional_2, default_slot, named_a, positional_0],
        None,
    );
    let template_id = builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );

    let schema =
        collect_tir_slot_schema(&store, template_id).expect("schema extraction should succeed");

    let ordered = schema.ordered_slot_keys(&string_table);
    assert_eq!(
        ordered,
        vec![
            SlotKey::Default,
            SlotKey::Positional(0),
            SlotKey::Positional(2),
            SlotKey::Named(name_a),
            SlotKey::Named(name_z),
        ]
    );
}

#[test]
fn routed_argument_finds_only_declared_targets() {
    let mut string_table = StringTable::new();
    let known_name = string_table.intern("known");

    let mut schema = TirSlotSchema::default();
    for key in [
        SlotKey::Default,
        SlotKey::Named(known_name),
        SlotKey::Positional(1),
    ] {
        schema.record_key(
            &key,
            super::super::construction_output::ConstructionOutput::Text,
            None,
            true,
        );
    }

    assert!(schema.routed_argument(SlotKey::Default).is_some());
    assert!(schema.routed_argument(SlotKey::Named(known_name)).is_some());
    assert!(schema.routed_argument(SlotKey::Positional(1)).is_some());

    let unknown_name = string_table.intern("unknown");
    assert!(
        schema
            .routed_argument(SlotKey::Named(unknown_name))
            .is_none()
    );
    assert!(schema.routed_argument(SlotKey::Positional(0)).is_none());

    let no_default_schema = TirSlotSchema::default();
    assert!(
        no_default_schema
            .routed_argument(SlotKey::Default)
            .is_none()
    );
}

#[test]
fn skipped_node_kinds_do_not_contribute_to_schema() {
    let mut string_table = StringTable::new();
    let text_id = string_table.intern("literal");

    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();

    // Push the aggregate node directly via the store so the builder borrow is
    // not active while mutating the store through a second path.
    let aggregate_node = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::AggregateOutput,
        None,
    ));

    let mut builder = TemplateIrBuilder::new(&mut store);

    let text_len = string_table.resolve(text_id).len();
    let text_node = builder.push_text_node(text_id, text_len, TemplateSegmentOrigin::Body, None);
    let expression = expressions
        .string_slice(&mut const_values, text_id, None, ValueMode::ImmutableOwned)
        .expect("test string literal should construct")
        .id();
    let dynamic_node =
        builder.push_dynamic_expression_node(expression, TemplateSegmentOrigin::Body, None);
    let root = builder.push_sequence_node(vec![text_node, dynamic_node, aggregate_node], None);
    let template_id = builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );

    let schema =
        collect_tir_slot_schema(&store, template_id).expect("schema extraction should succeed");

    assert!(!schema.has_default_slot);
    assert!(schema.named_slots.is_empty());
    assert!(schema.positional_slots.is_empty());
    assert!(!schema.has_any_slots());
}

// -------------------------
//  Routing Tests
// -------------------------

/// Routes a fill template against a wrapper's slot layout.
///
/// WHY: mirrors receiver application. The layout comes from the wrapper, the
/// fill children come from the fill root, and routing runs through the shared
/// schema router, so the tests exercise the production path.
fn route_fill_against_wrapper(
    store: &TemplateIrStore,
    wrapper_template_id: TemplateIrId,
    fill_template_id: TemplateIrId,
    string_table: &StringTable,
) -> Result<TirSlotContributions, TemplateError> {
    let layout = collect_tir_slot_layout(store, wrapper_template_id)?;
    let fill = store
        .get_template(fill_template_id)
        .expect("fixture fill template exists");
    let fill_children = children_of_node(store, &fill.root)?;
    let fill_span = fill.span;
    route_tir_fill_nodes_against_schema(
        store,
        &layout.schema,
        fill_children,
        fill_span,
        string_table,
    )
}

/// Exercises every explicit-insert target branch and its exact routed bucket.
#[test]
fn route_explicit_insert_to_each_target_slot_key() {
    let mut string_table = StringTable::new();
    let name = string_table.intern("title");
    let mut store = TemplateIrStore::new();

    // Named target: the body node fills the named bucket and leaves the
    // default and positional buckets untouched.
    {
        let wrapper = build_single_slot_template(&mut store, SlotKey::Named(name));
        let insert_template = build_slot_insert_template(
            &mut store,
            SlotKey::Named(name),
            "insert",
            &mut string_table,
        );
        let insert_node = {
            let mut builder = TemplateIrBuilder::new(&mut store);
            builder.push_insert_contribution_node(insert_template, None)
        };
        let fill = build_fill_template(&mut store, vec![insert_node]);

        let routed = route_fill_against_wrapper(&store, wrapper, fill, &string_table)
            .expect("named-target routing should succeed");

        let insert_body_node = template_root_node_id(insert_template, &store);
        assert_eq!(
            routed
                .replay_buckets(&TirSlotSchema::default())
                .nodes_for_slot(&SlotKey::Named(name)),
            &[insert_body_node]
        );
        assert!(
            routed
                .replay_buckets(&TirSlotSchema::default())
                .nodes_for_slot(&SlotKey::Default)
                .is_empty(),
            "named insert must not spill into the default bucket"
        );
        assert!(
            routed
                .replay_buckets(&TirSlotSchema::default())
                .nodes_for_slot(&SlotKey::Positional(0))
                .is_empty(),
            "named insert must not spill into a positional bucket"
        );
        assert_eq!(
            collect_tir_slot_schema(&store, wrapper)
                .expect("wrapper schema")
                .named_slots,
            [name].into_iter().collect()
        );
        assert!(
            collect_tir_slot_schema(&store, wrapper)
                .expect("wrapper schema")
                .positional_slots
                .is_empty()
        );
        assert!(
            collect_tir_slot_schema(&store, wrapper)
                .expect("wrapper schema")
                .routed_argument(SlotKey::Default)
                .is_none()
        );
        assert!(
            !collect_tir_slot_schema(&store, wrapper)
                .expect("wrapper schema")
                .has_default_slot
        );
    }

    // Default target: the body node fills the default bucket and leaves the
    // named and positional buckets untouched.
    {
        let wrapper = build_single_slot_template(&mut store, SlotKey::Default);
        let insert_template =
            build_slot_insert_template(&mut store, SlotKey::Default, "insert", &mut string_table);
        let insert_node = {
            let mut builder = TemplateIrBuilder::new(&mut store);
            builder.push_insert_contribution_node(insert_template, None)
        };
        let fill = build_fill_template(&mut store, vec![insert_node]);

        let routed = route_fill_against_wrapper(&store, wrapper, fill, &string_table)
            .expect("default-target routing should succeed");

        let insert_body_node = template_root_node_id(insert_template, &store);
        assert_eq!(
            routed
                .replay_buckets(&TirSlotSchema::default())
                .nodes_for_slot(&SlotKey::Default),
            &[insert_body_node]
        );
        assert!(
            routed
                .replay_buckets(&TirSlotSchema::default())
                .named_nodes
                .is_empty(),
            "default insert must not spill into a named bucket"
        );
        assert!(
            routed
                .replay_buckets(&TirSlotSchema::default())
                .positional_nodes
                .is_empty(),
            "default insert must not spill into a positional bucket"
        );
        assert!(
            collect_tir_slot_schema(&store, wrapper)
                .expect("wrapper schema")
                .has_default_slot
        );
        assert!(
            collect_tir_slot_schema(&store, wrapper)
                .expect("wrapper schema")
                .named_slots
                .is_empty()
        );
        assert!(
            collect_tir_slot_schema(&store, wrapper)
                .expect("wrapper schema")
                .positional_slots
                .is_empty()
        );
    }

    // Positional target: the body node fills positional slot 0 and leaves the
    // default bucket untouched. Positional slot 1 is not declared by this
    // wrapper, so it rejects that target.
    {
        let wrapper = build_single_slot_template(&mut store, SlotKey::Positional(0));
        let insert_template = build_slot_insert_template(
            &mut store,
            SlotKey::Positional(0),
            "insert",
            &mut string_table,
        );
        let insert_node = {
            let mut builder = TemplateIrBuilder::new(&mut store);
            builder.push_insert_contribution_node(insert_template, None)
        };
        let fill = build_fill_template(&mut store, vec![insert_node]);

        let routed = route_fill_against_wrapper(&store, wrapper, fill, &string_table)
            .expect("positional-target routing should succeed");

        let insert_body_node = template_root_node_id(insert_template, &store);
        assert_eq!(
            routed
                .replay_buckets(&TirSlotSchema::default())
                .nodes_for_slot(&SlotKey::Positional(0)),
            &[insert_body_node]
        );
        assert!(
            routed
                .replay_buckets(&TirSlotSchema::default())
                .nodes_for_slot(&SlotKey::Default)
                .is_empty(),
            "positional insert must not spill into the default bucket"
        );
        assert!(
            !collect_tir_slot_schema(&store, wrapper)
                .expect("wrapper schema")
                .has_default_slot
        );
        assert!(
            collect_tir_slot_schema(&store, wrapper)
                .expect("wrapper schema")
                .named_slots
                .is_empty()
        );
        assert_eq!(
            collect_tir_slot_schema(&store, wrapper)
                .expect("wrapper schema")
                .positional_slots,
            [0]
        );
    }
}

#[test]
fn route_missing_loose_node_produces_internal_error() {
    let string_table = StringTable::new();
    let mut store = TemplateIrStore::new();
    let wrapper = build_single_slot_template(&mut store, SlotKey::Default);
    let missing_node = TemplateIrNodeId::new(store.node_count() + 100);
    let fill = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let root = builder.push_sequence_node(vec![missing_node], None);
        builder.finish_template(
            root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };

    let error = route_fill_against_wrapper(&store, wrapper, fill, &string_table)
        .expect_err("missing loose nodes must not be treated as ordinary content");

    assert_internal_authority_error(&error, "fill template child node ID");
}

#[test]
fn route_missing_insert_body_node_produces_internal_error() {
    let string_table = StringTable::new();
    let mut store = TemplateIrStore::new();
    let wrapper = build_single_slot_template(&mut store, SlotKey::Default);
    let missing_node = TemplateIrNodeId::new(store.node_count() + 100);
    let insert_template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let root = builder.push_sequence_node(vec![missing_node], None);
        builder.finish_template(
            root,
            Style::default(),
            TemplateType::SlotInsert(SlotKey::Default),
            TemplateIrSummary::default(),
            None,
        )
    };
    let insert_node = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.push_insert_contribution_node(insert_template, None)
    };
    let fill = build_fill_template(&mut store, vec![insert_node]);

    let error = route_fill_against_wrapper(&store, wrapper, fill, &string_table)
        .expect_err("missing insert body nodes must fail routing");

    assert_internal_authority_error(&error, "insert contribution child node ID");
}

#[test]
fn route_loose_content_to_positional_slots() {
    let mut string_table = StringTable::new();

    let mut store = TemplateIrStore::new();
    let wrapper = build_wrapper_with_slots(
        &mut store,
        vec![SlotKey::Positional(3), SlotKey::Positional(1)],
    );

    let first_child = build_child_template_node(&mut store, &mut string_table);
    let second_child = build_child_template_node(&mut store, &mut string_table);
    let fill = build_fill_template(&mut store, vec![first_child, second_child]);

    let routed = route_fill_against_wrapper(&store, wrapper, fill, &string_table)
        .expect("routing should succeed");

    // Route the authored chunks to ascending declared keys, not declaration order
    // or a dense sequence of indices.
    assert_eq!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .nodes_for_slot(&SlotKey::Positional(1)),
        &[first_child]
    );
    assert_eq!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .nodes_for_slot(&SlotKey::Positional(3)),
        &[second_child]
    );
    assert!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .nodes_for_slot(&SlotKey::Default)
            .is_empty(),
        "a positional-only wrapper has no default bucket"
    );
    assert!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .named_nodes
            .is_empty()
    );
}

#[test]
fn route_loose_content_to_default_slot_after_positional_exhaustion() {
    let mut string_table = StringTable::new();

    let mut store = TemplateIrStore::new();
    let wrapper =
        build_wrapper_with_slots(&mut store, vec![SlotKey::Positional(0), SlotKey::Default]);

    let leading_text = build_text_node(
        &mut store,
        &mut string_table,
        "before",
        TemplateSegmentOrigin::Body,
    );
    let child = build_child_template_node(&mut store, &mut string_table);
    let trailing_text = build_text_node(
        &mut store,
        &mut string_table,
        "after",
        TemplateSegmentOrigin::Body,
    );
    let fill = build_fill_template(&mut store, vec![leading_text, child, trailing_text]);

    let routed = route_fill_against_wrapper(&store, wrapper, fill, &string_table)
        .expect("routing should succeed");

    // Positional slots fill first in authored order; once they are exhausted
    // the remaining chunks flow into the default slot, preserving order.
    assert_eq!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .nodes_for_slot(&SlotKey::Positional(0)),
        &[leading_text]
    );
    assert_eq!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .nodes_for_slot(&SlotKey::Default),
        &[child, trailing_text]
    );
    assert!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .named_nodes
            .is_empty()
    );
    assert!(
        collect_tir_slot_schema(&store, wrapper)
            .expect("wrapper schema")
            .has_default_slot
    );
    assert_eq!(
        collect_tir_slot_schema(&store, wrapper)
            .expect("wrapper schema")
            .positional_slots,
        [0]
    );
}

#[test]
fn route_loose_whitespace_after_head_fill_to_next_child_contribution() {
    let mut string_table = StringTable::new();

    let mut store = TemplateIrStore::new();
    let wrapper =
        build_wrapper_with_slots(&mut store, vec![SlotKey::Positional(0), SlotKey::Default]);

    let head_fill = build_text_node(
        &mut store,
        &mut string_table,
        "head fill",
        TemplateSegmentOrigin::Head,
    );
    let separator = build_text_node(
        &mut store,
        &mut string_table,
        " ",
        TemplateSegmentOrigin::Body,
    );
    let child = build_child_template_node(&mut store, &mut string_table);
    let fill = build_fill_template(&mut store, vec![head_fill, separator, child]);

    let routed = route_fill_against_wrapper(&store, wrapper, fill, &string_table)
        .expect("routing should succeed");

    // A head-origin contribution opens a new positional chunk, so a following
    // body whitespace separator is carried with the next body contribution and
    // never absorbed as trailing positional content.
    assert_eq!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .nodes_for_slot(&SlotKey::Positional(0)),
        &[head_fill],
        "whitespace after a head contribution must not become trailing positional content"
    );
    assert_eq!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .nodes_for_slot(&SlotKey::Default),
        &[separator, child],
        "the separator before the body child belongs to the body contribution"
    );
    assert!(
        collect_tir_slot_schema(&store, wrapper)
            .expect("wrapper schema")
            .has_default_slot
    );
    assert!(
        collect_tir_slot_schema(&store, wrapper)
            .expect("wrapper schema")
            .named_slots
            .is_empty()
    );
    assert_eq!(
        collect_tir_slot_schema(&store, wrapper)
            .expect("wrapper schema")
            .positional_slots,
        [0]
    );
}

#[test]
fn route_loose_content_to_default_slot_only() {
    let mut string_table = StringTable::new();

    let mut store = TemplateIrStore::new();
    let wrapper = build_single_slot_template(&mut store, SlotKey::Default);

    let text = build_text_node(
        &mut store,
        &mut string_table,
        "body",
        TemplateSegmentOrigin::Body,
    );
    let child = build_child_template_node(&mut store, &mut string_table);
    let fill = build_fill_template(&mut store, vec![text, child]);

    let routed = route_fill_against_wrapper(&store, wrapper, fill, &string_table)
        .expect("routing should succeed");

    // With only a default slot, every authored loose chunk flows straight into
    // the default bucket in authored order.
    assert_eq!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .nodes_for_slot(&SlotKey::Default),
        &[text, child]
    );
    assert!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .positional_nodes
            .is_empty(),
        "a default-only wrapper has no positional buckets"
    );
    assert!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .named_nodes
            .is_empty()
    );
    assert!(
        collect_tir_slot_schema(&store, wrapper)
            .expect("wrapper schema")
            .has_default_slot
    );
    assert!(
        collect_tir_slot_schema(&store, wrapper)
            .expect("wrapper schema")
            .positional_slots
            .is_empty()
    );
}

#[test]
fn unknown_insert_target_produces_diagnostic() {
    let mut string_table = StringTable::new();
    let unknown_name = string_table.intern("unknown");

    let mut store = TemplateIrStore::new();
    let wrapper = build_single_slot_template(&mut store, SlotKey::Default);
    let insert_template = build_slot_insert_template(
        &mut store,
        SlotKey::Named(unknown_name),
        "insert",
        &mut string_table,
    );

    let mut builder = TemplateIrBuilder::new(&mut store);
    let insert_node = builder.push_insert_contribution_node(insert_template, None);
    let fill = build_fill_template(&mut store, vec![insert_node]);

    // The wrapper has a valid default slot, so only the unknown insert target
    // can own this rejection.
    let error = route_fill_against_wrapper(&store, wrapper, fill, &string_table)
        .expect_err("unknown insert target should produce an error");

    assert_invalid_template_slot_reason(
        error,
        InvalidTemplateSlotReason::InsertTargetsUnknownNamedSlot,
    );
}

#[test]
fn loose_content_without_default_or_positional_slots_produces_diagnostic() {
    let mut string_table = StringTable::new();
    let name = string_table.intern("only_named");

    let mut store = TemplateIrStore::new();
    let wrapper = build_single_slot_template(&mut store, SlotKey::Named(name));

    let text = build_text_node(
        &mut store,
        &mut string_table,
        "loose",
        TemplateSegmentOrigin::Body,
    );
    let fill = build_fill_template(&mut store, vec![text]);

    // Meaningful loose content with no default or positional target is a
    // diagnostic rather than discardable formatting whitespace.
    let error = route_fill_against_wrapper(&store, wrapper, fill, &string_table)
        .expect_err("loose content with no default slot should produce an error");

    assert_invalid_template_slot_reason(
        error,
        InvalidTemplateSlotReason::LooseContentWithoutDefaultSlot,
    );
}

#[test]
fn named_only_slots_discard_loose_whitespace_around_insert_contributions() {
    let mut string_table = StringTable::new();
    let name = string_table.intern("title");

    let mut store = TemplateIrStore::new();
    let wrapper = build_single_slot_template(&mut store, SlotKey::Named(name));
    let insert_template = build_slot_insert_template(
        &mut store,
        SlotKey::Named(name),
        "insert",
        &mut string_table,
    );

    let leading_whitespace = build_text_node(
        &mut store,
        &mut string_table,
        "\n    ",
        TemplateSegmentOrigin::Body,
    );
    let trailing_whitespace = build_text_node(
        &mut store,
        &mut string_table,
        "\n",
        TemplateSegmentOrigin::Body,
    );
    let mut builder = TemplateIrBuilder::new(&mut store);
    let insert_node = builder.push_insert_contribution_node(insert_template, None);
    let fill = build_fill_template(
        &mut store,
        vec![leading_whitespace, insert_node, trailing_whitespace],
    );

    let routed = route_fill_against_wrapper(&store, wrapper, fill, &string_table)
        .expect("formatting whitespace should not require a default slot");

    // A named-only wrapper discards formatting whitespace around an explicit
    // insert and routes only the insert body, without needing a default slot.
    let insert_body_node = template_root_node_id(insert_template, &store);
    assert_eq!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .nodes_for_slot(&SlotKey::Named(name)),
        &[insert_body_node]
    );
    assert!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .nodes_for_slot(&SlotKey::Default)
            .is_empty(),
        "the discarded whitespace must not create a default bucket"
    );
    assert!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .nodes_for_slot(&SlotKey::Positional(0))
            .is_empty(),
        "the discarded whitespace must not create a positional bucket"
    );
    assert!(
        !collect_tir_slot_schema(&store, wrapper)
            .expect("wrapper schema")
            .has_default_slot
    );
    assert_eq!(
        collect_tir_slot_schema(&store, wrapper)
            .expect("wrapper schema")
            .named_slots,
        [name].into_iter().collect()
    );
    assert!(
        collect_tir_slot_schema(&store, wrapper)
            .expect("wrapper schema")
            .positional_slots
            .is_empty()
    );
}

#[test]
fn explicit_insert_discards_preceding_body_whitespace_before_following_text() {
    let mut string_table = StringTable::new();
    let name = string_table.intern("title");

    let mut store = TemplateIrStore::new();
    let wrapper =
        build_wrapper_with_slots(&mut store, vec![SlotKey::Named(name), SlotKey::Default]);
    let insert_template = build_slot_insert_template(
        &mut store,
        SlotKey::Named(name),
        "insert",
        &mut string_table,
    );

    let leading_whitespace = build_text_node(
        &mut store,
        &mut string_table,
        " ",
        TemplateSegmentOrigin::Body,
    );
    let following_text = build_text_node(
        &mut store,
        &mut string_table,
        " Body",
        TemplateSegmentOrigin::Body,
    );
    let mut builder = TemplateIrBuilder::new(&mut store);
    let insert_node = builder.push_insert_contribution_node(insert_template, None);
    let fill = build_fill_template(
        &mut store,
        vec![leading_whitespace, insert_node, following_text],
    );

    let routed = route_fill_against_wrapper(&store, wrapper, fill, &string_table)
        .expect("formatting whitespace before an insert is not loose content");

    // The formatting space before the insert must not merge with the authored
    // text after it, which would render both spaces.
    let insert_body_node = template_root_node_id(insert_template, &store);
    assert_eq!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .nodes_for_slot(&SlotKey::Named(name)),
        &[insert_body_node]
    );
    assert_eq!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .nodes_for_slot(&SlotKey::Default),
        &[following_text]
    );
}

#[test]
fn explicit_insert_discards_trailing_body_whitespace_after_preceding_text() {
    let mut string_table = StringTable::new();
    let name = string_table.intern("title");

    let mut store = TemplateIrStore::new();
    let wrapper =
        build_wrapper_with_slots(&mut store, vec![SlotKey::Named(name), SlotKey::Default]);
    let insert_template = build_slot_insert_template(
        &mut store,
        SlotKey::Named(name),
        "insert",
        &mut string_table,
    );

    let preceding_text = build_text_node(
        &mut store,
        &mut string_table,
        " Body ",
        TemplateSegmentOrigin::Body,
    );
    let trailing_whitespace = build_text_node(
        &mut store,
        &mut string_table,
        " ",
        TemplateSegmentOrigin::Body,
    );
    let mut builder = TemplateIrBuilder::new(&mut store);
    let insert_node = builder.push_insert_contribution_node(insert_template, None);
    let fill = build_fill_template(
        &mut store,
        vec![preceding_text, insert_node, trailing_whitespace],
    );

    let routed = route_fill_against_wrapper(&store, wrapper, fill, &string_table)
        .expect("formatting whitespace after an insert is not loose content");

    // The formatting run after the insert must not merge backward into the
    // authored text before it, which would render an extra trailing space.
    let insert_body_node = template_root_node_id(insert_template, &store);
    assert_eq!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .nodes_for_slot(&SlotKey::Named(name)),
        &[insert_body_node]
    );
    assert_eq!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .nodes_for_slot(&SlotKey::Default),
        &[preceding_text]
    );
}

#[test]
fn extra_loose_content_beyond_positional_capacity_produces_diagnostic() {
    let mut string_table = StringTable::new();

    let mut store = TemplateIrStore::new();
    let wrapper = build_single_slot_template(&mut store, SlotKey::Positional(0));

    let first_child = build_child_template_node(&mut store, &mut string_table);
    let second_child = build_child_template_node(&mut store, &mut string_table);
    let fill = build_fill_template(&mut store, vec![first_child, second_child]);

    // One positional slot accepts the first chunk, leaving the second chunk
    // without a target or default fallback.
    let error = route_fill_against_wrapper(&store, wrapper, fill, &string_table)
        .expect_err("extra loose content should produce an error");

    assert_invalid_template_slot_reason(
        error,
        InvalidTemplateSlotReason::ExtraLooseContentWithoutDefaultSlot,
    );
}

#[test]
fn empty_fill_template_with_slots_wrapper_routes_to_empty_contributions() {
    let string_table = StringTable::new();

    let mut store = TemplateIrStore::new();
    let wrapper = build_single_slot_template(&mut store, SlotKey::Default);
    let fill = build_fill_template(&mut store, vec![]);

    let routed = route_fill_against_wrapper(&store, wrapper, fill, &string_table)
        .expect("routing should succeed");

    // An empty fill against a default-slot wrapper discovers the slot schema
    // and routes nothing into every bucket.
    assert!(
        collect_tir_slot_schema(&store, wrapper)
            .expect("wrapper schema")
            .has_default_slot
    );
    assert!(
        collect_tir_slot_schema(&store, wrapper)
            .expect("wrapper schema")
            .named_slots
            .is_empty()
    );
    assert!(
        collect_tir_slot_schema(&store, wrapper)
            .expect("wrapper schema")
            .positional_slots
            .is_empty()
    );
    assert!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .nodes_for_slot(&SlotKey::Default)
            .is_empty()
    );
    assert!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .named_nodes
            .is_empty()
    );
    assert!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .positional_nodes
            .is_empty()
    );
}

#[test]
fn mixed_explicit_inserts_and_loose_content_are_bucketed() {
    let mut string_table = StringTable::new();
    let name = string_table.intern("title");

    let mut store = TemplateIrStore::new();
    let wrapper =
        build_wrapper_with_slots(&mut store, vec![SlotKey::Named(name), SlotKey::Default]);

    let insert_template = build_slot_insert_template(
        &mut store,
        SlotKey::Named(name),
        "insert",
        &mut string_table,
    );

    let mut builder = TemplateIrBuilder::new(&mut store);
    let insert_node = builder.push_insert_contribution_node(insert_template, None);
    let loose_text = build_text_node(
        &mut store,
        &mut string_table,
        "body",
        TemplateSegmentOrigin::Body,
    );
    let loose_child = build_child_template_node(&mut store, &mut string_table);
    let fill = build_fill_template(&mut store, vec![insert_node, loose_text, loose_child]);

    // Explicit inserts and loose content in one fill are routed to disjoint
    // buckets: the insert body fills its named target, and authored loose
    // content fills the default slot in authored order.
    let routed = route_fill_against_wrapper(&store, wrapper, fill, &string_table)
        .expect("routing should succeed");

    let insert_body_node = template_root_node_id(insert_template, &store);
    assert_eq!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .nodes_for_slot(&SlotKey::Named(name)),
        &[insert_body_node]
    );
    assert_eq!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .nodes_for_slot(&SlotKey::Default),
        &[loose_text, loose_child]
    );
    assert!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .positional_nodes
            .is_empty(),
        "a named+default wrapper has no positional buckets"
    );
    assert!(
        collect_tir_slot_schema(&store, wrapper)
            .expect("wrapper schema")
            .has_default_slot
    );
    assert_eq!(
        collect_tir_slot_schema(&store, wrapper)
            .expect("wrapper schema")
            .named_slots,
        [name].into_iter().collect()
    );
    assert!(
        collect_tir_slot_schema(&store, wrapper)
            .expect("wrapper schema")
            .positional_slots
            .is_empty()
    );
}

// -------------------------
//  Expansion Tests
// -------------------------

/// Exercises all three slot-key replacement branches in declaration order.
#[test]
fn expand_routes_each_slot_key_branch_to_its_contribution() {
    let mut string_table = StringTable::new();
    let name = string_table.intern("title");
    let mut store = TemplateIrStore::new();

    let wrapper = build_wrapper_with_slot_sequence(
        &mut store,
        vec![
            SlotKey::Default,
            SlotKey::Named(name),
            SlotKey::Positional(0),
        ],
    );

    let default_contribution = build_single_text_template(&mut store, &mut string_table, "filled");
    let named_contribution = build_single_text_template(&mut store, &mut string_table, "heading");
    let positional_contribution =
        build_single_text_template(&mut store, &mut string_table, "first");
    let default_node = template_root_node_id(default_contribution, &store);
    let named_node = template_root_node_id(named_contribution, &store);
    let positional_node = template_root_node_id(positional_contribution, &store);

    let mut routed = TirSlotContributions::default();
    routed.extend_nodes(&SlotKey::Default, [default_node]);
    routed.extend_nodes(&SlotKey::Named(name), [named_node]);
    routed.extend_nodes(&SlotKey::Positional(0), [positional_node]);

    let expanded_root = expand_tir_slot_placeholders(&mut store, wrapper, &routed)
        .expect("expansion should succeed");

    let children = store
        .sequence_children(expanded_root)
        .expect("expanded root should be a sequence");
    assert_eq!(
        children,
        [default_node, named_node, positional_node],
        "each slot must splice only its exact contribution in declaration order"
    );
}

#[test]
fn missing_slot_renders_as_empty() {
    let mut string_table = StringTable::new();
    let name = string_table.intern("missing");
    let mut store = TemplateIrStore::new();

    let wrapper = build_wrapper_with_slot_sequence(&mut store, vec![SlotKey::Named(name)]);

    let routed = TirSlotContributions::default();

    let expanded_root = expand_tir_slot_placeholders(&mut store, wrapper, &routed)
        .expect("expansion should succeed");

    // Removing the only placeholder leaves an empty sequence at the wrapper root.
    match &store
        .get_node(expanded_root)
        .expect("expanded root should exist")
        .kind
    {
        TemplateIrNodeKind::Sequence { children } => {
            assert!(
                children.is_empty(),
                "missing slot should expand to an empty Sequence node"
            );
        }
        other => panic!("expected empty Sequence root for a missing slot, found {other:?}"),
    }
}

#[test]
fn repeated_slot_replays_same_contributions() {
    let mut string_table = StringTable::new();
    let mut store = TemplateIrStore::new();

    let wrapper =
        build_wrapper_with_slot_sequence(&mut store, vec![SlotKey::Default, SlotKey::Default]);
    let contribution = build_single_text_template(&mut store, &mut string_table, "shared");
    let contribution_node_id = template_root_node_id(contribution, &store);

    let mut routed = TirSlotContributions::default();
    routed.extend_nodes(&SlotKey::Default, [contribution_node_id]);

    let expanded_root = expand_tir_slot_placeholders(&mut store, wrapper, &routed)
        .expect("expansion should succeed");

    let root_children = store
        .sequence_children(expanded_root)
        .expect("expanded root should be a sequence");
    assert_eq!(
        root_children.len(),
        2,
        "two default slots should splice the same contribution twice"
    );

    for &child_id in root_children {
        assert_eq!(
            text_node_text(child_id, &store, &string_table),
            Some("shared".to_owned())
        );
        assert_eq!(child_id, contribution_node_id);
    }
}

/// Proves the nested child-template clone/reuse decision in one parent tree.
#[test]
fn nested_child_template_clone_vs_reuse_by_slot_presence() {
    let mut string_table = StringTable::new();
    let name = string_table.intern("inner");
    let mut store = TemplateIrStore::new();

    let slot_bearing_child =
        build_wrapper_with_slot_sequence(&mut store, vec![SlotKey::Named(name)]);
    let slot_less_child = build_single_text_template(&mut store, &mut string_table, "no slots");

    let parent_wrapper = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let slot_child_ref = builder.push_child_template_node(slot_bearing_child, None);
        let no_slot_child_ref = builder.push_child_template_node(slot_less_child, None);
        let root = builder.push_sequence_node(vec![slot_child_ref, no_slot_child_ref], None);
        builder.finish_template(
            root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };

    let contribution = build_single_text_template(&mut store, &mut string_table, "inner text");
    let contribution_node_id = template_root_node_id(contribution, &store);

    let mut routed = TirSlotContributions::default();
    routed.extend_nodes(&SlotKey::Named(name), [contribution_node_id]);

    let expanded_root = expand_tir_slot_placeholders(&mut store, parent_wrapper, &routed)
        .expect("expansion should succeed");

    let parent_children = store
        .sequence_children(expanded_root)
        .expect("expanded root should be a sequence");
    assert_eq!(
        parent_children.len(),
        2,
        "parent should keep both child template references in order"
    );

    // With-slots child: expansion clones it into a new expanded template entry
    // and splices the contribution into the cloned root.
    let expanded_slot_child_template_id = match &store
        .get_node(parent_children[0])
        .expect("slot-bearing child node should exist")
        .kind
    {
        TemplateIrNodeKind::ChildTemplate { reference } => reference.root,
        other => panic!("expected ChildTemplate node for slot-bearing child, found {other:?}"),
    };
    assert_ne!(
        expanded_slot_child_template_id, slot_bearing_child,
        "slot-bearing child should clone into a new expanded template entry"
    );
    let expanded_slot_child_children = template_children(expanded_slot_child_template_id, &store);
    assert_eq!(expanded_slot_child_children.len(), 1);
    assert!(
        matches!(
            &store
                .get_node(expanded_slot_child_children[0])
                .expect("expanded slot child node should exist")
                .kind,
            TemplateIrNodeKind::Text { .. }
        ),
        "inner slot contribution should be spliced into the cloned child root"
    );
    assert_eq!(
        text_node_text(expanded_slot_child_children[0], &store, &string_table),
        Some("inner text".to_owned())
    );

    // Without-slots child: expansion leaves the reference unchanged because
    // the child has no slot composition work.
    let unchanged_child_template_id = match &store
        .get_node(parent_children[1])
        .expect("slot-less child node should exist")
        .kind
    {
        TemplateIrNodeKind::ChildTemplate { reference } => reference.root,
        other => panic!("expected ChildTemplate node for slot-less child, found {other:?}"),
    };
    assert_eq!(
        unchanged_child_template_id, slot_less_child,
        "slot-less child should keep its original template ID"
    );
}

/// Nested slot expansion must keep the child's view identity and slot plan.
#[test]
fn nested_child_slot_expansion_preserves_phase_context_and_slot_plan() {
    let mut string_table = StringTable::new();
    let name = string_table.intern("inner");
    let mut store = TemplateIrStore::new();

    let slot_bearing_child =
        build_wrapper_with_slot_sequence(&mut store, vec![SlotKey::Named(name)]);
    let slot_plan_id = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: vec![],
        slot_sites: vec![],
    });
    {
        let child_template = store
            .template_mut(slot_bearing_child)
            .expect("slot-bearing child should exist");
        child_template.runtime_slot_plan = Some(slot_plan_id);
    }

    let expression_overlay = store
        .allocate_expression_overlay(TirExpressionOverlay::default())
        .expect("test overlay allocation");
    let slot_overlay = store
        .allocate_slot_resolution_overlay(TirSlotResolutionOverlay::default())
        .expect("test overlay allocation");
    let source_context = TemplateViewContext {
        expression_overlay: Some(expression_overlay),
        slot_resolution: Some(slot_overlay),
    };
    let source_phase = TemplateTirPhase::Composed;

    let parent_wrapper = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let child_ref = builder.push_child_template_node_with_reference(
            TemplateTirChildReference::new(slot_bearing_child, source_phase, source_context),
            None,
        );
        let root = builder.push_sequence_node(vec![child_ref], None);
        builder.finish_template(
            root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };

    let contribution = build_single_text_template(&mut store, &mut string_table, "inner text");
    let contribution_node_id = template_root_node_id(contribution, &store);
    let mut routed = TirSlotContributions::default();
    routed.extend_nodes(&SlotKey::Named(name), [contribution_node_id]);

    let expanded_root = expand_tir_slot_placeholders(&mut store, parent_wrapper, &routed)
        .expect("expansion should succeed");
    let parent_children = store
        .sequence_children(expanded_root)
        .expect("expanded root should be a sequence");
    assert_eq!(parent_children.len(), 1);

    let expanded_reference = match &store
        .get_node(parent_children[0])
        .expect("expanded child node should exist")
        .kind
    {
        TemplateIrNodeKind::ChildTemplate { reference } => *reference,
        other => panic!("expected ChildTemplate after expansion, found {other:?}"),
    };
    let expanded_template = store
        .get_template(expanded_reference.root)
        .expect("expanded child template should exist");

    assert_eq!(
        expanded_reference.phase, source_phase,
        "derived child must keep the source phase"
    );
    assert_eq!(
        expanded_reference.context, source_context,
        "derived child must keep the source context"
    );
    assert_eq!(
        expanded_template.runtime_slot_plan,
        Some(slot_plan_id),
        "derived child must keep the source runtime slot plan"
    );
}

#[test]
fn receiver_application_clears_source_view_context() {
    let mut string_table = StringTable::new();
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let wrapper = build_wrapper_with_slot_sequence(&mut store, vec![SlotKey::Default]);
    let expression_overlay = store
        .allocate_expression_overlay(TirExpressionOverlay::default())
        .expect("expression overlay");
    let slot_overlay = store
        .allocate_slot_resolution_overlay(TirSlotResolutionOverlay::default())
        .expect("slot overlay");
    let context = TemplateViewContext {
        expression_overlay: Some(expression_overlay),
        slot_resolution: Some(slot_overlay),
    };
    let receiver_node = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.push_child_template_node_with_reference(
            TemplateTirChildReference::new(wrapper, TemplateTirPhase::Parsed, context),
            None,
        )
    };
    let fill = build_text_node(
        &mut store,
        &mut string_table,
        "fill",
        TemplateSegmentOrigin::Body,
    );
    let caller_root = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.push_sequence_node(vec![receiver_node, fill], None)
    };

    let composed_root = apply_receiver_at(
        &mut store,
        &mut expressions,
        &const_values,
        caller_root,
        Some(0),
        &string_table,
        false,
    )
    .expect("receiver application should compose");
    let composed_children =
        children_of_node(&store, &composed_root).expect("composed root children should resolve");
    let composed_child_reference = expect_child_template_reference(composed_children[0], &store);

    assert_eq!(composed_child_reference.phase, TemplateTirPhase::Composed);
    assert_eq!(
        composed_child_reference.context,
        TemplateViewContext::default()
    );
    assert_eq!(composed_child_reference.context.expression_overlay, None);
    assert_eq!(composed_child_reference.context.slot_resolution, None);
    let composed_view = TirView::new(
        &store,
        composed_child_reference.root,
        composed_child_reference.phase,
        composed_child_reference.context,
    )
    .expect("receiver application should create an exact view");
    assert!(
        composed_view
            .expression_overlay()
            .expect("expression overlay lookup")
            .is_none()
    );
    assert!(
        composed_view
            .slot_resolution_overlay()
            .expect("slot overlay lookup")
            .is_none()
    );
}

#[test]
fn conditional_with_slot_in_body_is_expanded() {
    let mut string_table = StringTable::new();
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();

    let body_slot = {
        let mut slot_builder = TemplateIrBuilder::new(&mut store);
        slot_builder.push_slot_node(SlotKey::Default, None)
    };

    let mut builder = TemplateIrBuilder::new(&mut store);
    let conditional = builder.push_conditional_node(
        TemplateBranchSelector::Bool(bool_expression(&mut expressions, &mut const_values, true)),
        body_slot,
        None,
    );
    let wrapper = builder.finish_template(
        conditional,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );

    let contribution = build_single_text_template(&mut store, &mut string_table, "branch body");

    let mut routed = TirSlotContributions::default();
    routed.extend_nodes(
        &SlotKey::Default,
        [template_root_node_id(contribution, &store)],
    );

    let expanded_root = expand_tir_slot_placeholders(&mut store, wrapper, &routed)
        .expect("expansion should succeed");

    let expanded_conditional_body = match &store
        .get_node(expanded_root)
        .expect("root should exist")
        .kind
    {
        TemplateIrNodeKind::Conditional { body, .. } => *body,
        other => panic!("expected Conditional root, found {other:?}"),
    };

    let conditional_body_children = store
        .sequence_children(expanded_conditional_body)
        .expect("conditional body should be a sequence");
    assert_eq!(conditional_body_children.len(), 1);
    assert!(
        matches!(
            &store
                .get_node(conditional_body_children[0])
                .expect("conditional body child node should exist")
                .kind,
            TemplateIrNodeKind::Text { .. }
        ),
        "conditional body slot should be spliced into the body sequence"
    );
    assert_eq!(
        text_node_text(conditional_body_children[0], &store, &string_table),
        Some("branch body".to_owned())
    );
}

#[test]
fn loop_with_slots_in_body_is_expanded() {
    let mut string_table = StringTable::new();
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();

    let mut builder = TemplateIrBuilder::new(&mut store);
    let body_slot = builder.push_slot_node(SlotKey::Default, None);
    let loop_node = builder.push_loop_node(
        TemplateLoopHeader::Conditional {
            condition: bool_expression(&mut expressions, &mut const_values, true),
        },
        body_slot,
        None,
        None,
    );
    let wrapper = builder.finish_template(
        loop_node,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );

    let contribution = build_single_text_template(&mut store, &mut string_table, "iteration");

    let mut routed = TirSlotContributions::default();
    routed.extend_nodes(
        &SlotKey::Default,
        [template_root_node_id(contribution, &store)],
    );

    let expanded_root = expand_tir_slot_placeholders(&mut store, wrapper, &routed)
        .expect("expansion should succeed");

    let expanded_loop = match &store
        .get_node(expanded_root)
        .expect("root should exist")
        .kind
    {
        TemplateIrNodeKind::Loop { body, .. } => *body,
        other => panic!("expected Loop root, found {other:?}"),
    };

    let body_children = store
        .sequence_children(expanded_loop)
        .expect("loop body should be a sequence");
    assert_eq!(body_children.len(), 1);
    assert!(
        matches!(
            &store
                .get_node(body_children[0])
                .expect("loop body child node should exist")
                .kind,
            TemplateIrNodeKind::Text { .. }
        ),
        "loop body slot should be spliced into the body sequence"
    );
    assert_eq!(
        text_node_text(body_children[0], &store, &string_table),
        Some("iteration".to_owned())
    );
}

#[test]
fn no_slots_in_wrapper_returns_original_root() {
    let mut string_table = StringTable::new();
    let mut store = TemplateIrStore::new();

    let leaf = build_single_text_template(&mut store, &mut string_table, "plain");
    let first = template_root_node_id(leaf, &store);
    let second = build_text_node(
        &mut store,
        &mut string_table,
        "second",
        TemplateSegmentOrigin::Body,
    );
    let sequence = build_template_with_children(&mut store, vec![first, second]);
    let routed = TirSlotContributions::default();
    for wrapper in [leaf, sequence] {
        let original_root = template_root_node_id(wrapper, &store);
        let expanded_root = expand_tir_slot_placeholders(&mut store, wrapper, &routed)
            .expect("expansion should succeed");
        assert_eq!(
            expanded_root, original_root,
            "wrapper with no slots should return the original root node ID"
        );
    }
}

#[test]
fn expand_preserves_non_slot_nodes() {
    let mut string_table = StringTable::new();
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();

    let text_id = string_table.intern("literal");
    let text_len = string_table.resolve(text_id).len();

    let text_node = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Text {
            text: text_id,
            byte_len: text_len,
            origin: TemplateSegmentOrigin::Body,
        },
        None,
    ));

    let aggregate_node = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::AggregateOutput,
        None,
    ));

    let expression = expressions
        .string_slice(&mut const_values, text_id, None, ValueMode::ImmutableOwned)
        .expect("test string literal should construct")
        .id();
    let site_id = store.next_expression_site_id();
    let dynamic_node = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::DynamicExpression {
            expression,
            origin: TemplateSegmentOrigin::Body,
            site_id,
        },
        None,
    ));

    let runtime_slot_plan_id = store.push_slot_plan(
        crate::compiler_frontend::ast::templates::tir::slot_plan::TemplateSlotPlan {
            contribution_sources: vec![],
            slot_sites: vec![],
        },
    );

    let runtime_slot_site_id =
        crate::compiler_frontend::ast::templates::template_slots::RuntimeSlotSiteId(0);
    let runtime_slot_site = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::RuntimeSlotSite {
            plan: runtime_slot_plan_id,
            site: runtime_slot_site_id,
        },
        None,
    ));

    let slot_node = {
        let mut slot_builder = TemplateIrBuilder::new(&mut store);
        slot_builder.push_slot_node(SlotKey::Default, None)
    };

    let root = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Sequence {
            children: vec![
                text_node,
                aggregate_node,
                slot_node,
                dynamic_node,
                runtime_slot_site,
            ],
        },
        None,
    ));

    let wrapper = store.push_template(TemplateIr::new(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    ));

    let contribution = build_single_text_template(&mut store, &mut string_table, "only slot");
    let contribution_node = template_root_node_id(contribution, &store);

    let mut routed = TirSlotContributions::default();
    routed.extend_nodes(&SlotKey::Default, [contribution_node]);

    let expanded_root = expand_tir_slot_placeholders(&mut store, wrapper, &routed)
        .expect("expansion should succeed");

    let child_ids = store
        .sequence_children(expanded_root)
        .expect("expanded root should be a sequence");
    assert_eq!(
        child_ids,
        [
            text_node,
            aggregate_node,
            contribution_node,
            dynamic_node,
            runtime_slot_site
        ],
        "expansion must preserve every non-slot node identity and splice the exact contribution"
    );
    let kind = |index: usize| {
        &store
            .get_node(child_ids[index])
            .expect("root child node should exist")
            .kind
    };
    assert!(matches!(kind(0), TemplateIrNodeKind::Text { .. }));
    assert!(matches!(kind(1), TemplateIrNodeKind::AggregateOutput));
    assert!(
        matches!(kind(2), TemplateIrNodeKind::Text { .. }),
        "slot contribution should be spliced between surrounding non-slot nodes without a nested sequence"
    );
    assert!(matches!(
        kind(3),
        TemplateIrNodeKind::DynamicExpression { .. }
    ));
    assert!(matches!(
        kind(4),
        TemplateIrNodeKind::RuntimeSlotSite { .. }
    ));
    assert_eq!(
        text_node_text(child_ids[2], &store, &string_table),
        Some("only slot".to_owned())
    );
}

// -------------------------
//  Head receiver application
// -------------------------

fn receiver_test_scope() -> ScopeContext {
    let mut paths = PathInternerFork::empty();
    let path = paths
        .try_intern_portable_path("slot_composition.moth", &mut StringTable::new())
        .unwrap();
    ScopeContext::new_for_tests(
        ContextKind::Function,
        path,
        std::rc::Rc::new(TopLevelDeclarationTable::new(vec![], &paths)),
        std::sync::Arc::new(ExternalPackageRegistry::default()),
        0,
    )
}

fn apply_receiver_at(
    store: &mut TemplateIrStore,
    expressions: &mut AstExpressionBuilder,
    const_values: &ConstValueStore,
    root: TemplateIrNodeId,
    receiver_index: Option<usize>,
    string_table: &StringTable,
    allow_runtime_plans: bool,
) -> Result<TemplateIrNodeId, TemplateError> {
    let receiver = receiver_index.map(|index| {
        let child = store
            .sequence_children(root)
            .expect("root should be a sequence")[index];
        let reference = expect_child_template_reference(child, store);
        let layout = collect_tir_slot_layout(store, reference.root).expect("receiver layout");
        HeadReceiver::new(child, layout.schema, None.into())
    });
    apply_head_receiver(
        store,
        root,
        receiver.as_ref(),
        None,
        &mut WrapperApplicationInputs {
            expressions,
            const_values,
            string_table,
            allow_runtime_plans,
            external_package_registry: None,
        },
        &mut TypeEnvironment::new(),
        &receiver_test_scope(),
    )
}

/// A single receiver routes head and body fill to its default slot in source order.
/// The root keeps the independent child boundary where the receiver was applied.
#[test]
fn single_receiver_routes_head_and_body_fill_in_authored_order() {
    let mut string_table = StringTable::new();
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();

    let wrapper = build_wrapper_with_slot_sequence(&mut store, vec![SlotKey::Default]);
    let wrapper_node = build_child_template_node_for_template(&mut store, wrapper);
    let head_fill = build_text_node(
        &mut store,
        &mut string_table,
        "head fill",
        TemplateSegmentOrigin::Head,
    );
    let body_fill = build_text_node(
        &mut store,
        &mut string_table,
        "body fill",
        TemplateSegmentOrigin::Body,
    );

    let template_id =
        build_template_with_children(&mut store, vec![wrapper_node, head_fill, body_fill]);

    let root_node_id = template_root_node_id(template_id, &store);
    let composed_root = apply_receiver_at(
        &mut store,
        &mut expressions,
        &const_values,
        root_node_id,
        Some(0),
        &string_table,
        false,
    )
    .expect("composition should succeed");

    let composed_children = store
        .sequence_children(composed_root)
        .expect("composed root should be a sequence");
    assert_eq!(
        composed_children.len(),
        1,
        "composed root should contain only the resolved wrapper"
    );

    let resolved_wrapper_template_id = expect_child_template_id(composed_children[0], &store);
    let resolved_wrapper_children = template_children(resolved_wrapper_template_id, &store);
    assert_eq!(
        resolved_wrapper_children,
        [head_fill, body_fill],
        "wrapper default slot should receive the exact head and body fill nodes in authored order"
    );
    assert_eq!(
        text_node_text(resolved_wrapper_children[0], &store, &string_table),
        Some("head fill".to_owned()),
        "the head contribution reaches the slot first"
    );
    assert_eq!(
        text_node_text(resolved_wrapper_children[1], &store, &string_table),
        Some("body fill".to_owned()),
        "the body contribution follows the head contribution in the same slot"
    );
}

#[test]
fn shared_child_dag_replays_one_application_at_each_structural_occurrence() {
    let mut string_table = StringTable::new();
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();

    let slot_wrapper = build_wrapper_with_slot_sequence(&mut store, vec![SlotKey::Default]);
    let first_slot_wrapper_node = build_child_template_node_for_template(&mut store, slot_wrapper);
    let second_slot_wrapper_node = build_child_template_node_for_template(&mut store, slot_wrapper);
    let shared_child_wrapper = build_template_with_children(
        &mut store,
        vec![first_slot_wrapper_node, second_slot_wrapper_node],
    );
    let contribution = build_single_text_template(&mut store, &mut string_table, "shared");
    let contribution_node = build_child_template_node_for_template(&mut store, contribution);

    let receiver_node = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.push_child_template_node_with_reference(
            TemplateTirChildReference::new(
                shared_child_wrapper,
                TemplateTirPhase::Parsed,
                TemplateViewContext::default(),
            ),
            None,
        )
    };
    let caller_root = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.push_sequence_node(vec![receiver_node, contribution_node], None)
    };

    let composed_root = apply_receiver_at(
        &mut store,
        &mut expressions,
        &const_values,
        caller_root,
        Some(0),
        &string_table,
        false,
    )
    .expect("shared child DAG application should succeed");
    let composed_children =
        children_of_node(&store, &composed_root).expect("composed root children should resolve");
    assert_eq!(composed_children.len(), 1);
    let applied_reference = expect_child_template_reference(composed_children[0], &store);
    assert_eq!(applied_reference.context.slot_resolution, None);
    let applied_children = template_children(applied_reference.root, &store);
    assert_eq!(applied_children.len(), 2);
    for &child_id in applied_children {
        let child_reference = expect_child_template_reference(child_id, &store);
        assert_eq!(
            template_children(child_reference.root, &store),
            [contribution_node],
            "one routed contribution must replay at every shared structural occurrence"
        );
    }
}

#[cfg(feature = "benchmark_counters")]
#[test]
fn head_receiver_application_consumes_its_collected_layout() {
    use crate::compiler_frontend::instrumentation::{
        AstCounter, reset_ast_counters, test_read_ast_counter,
    };

    let mut string_table = StringTable::new();
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let wrapper = build_wrapper_with_slot_sequence(&mut store, vec![SlotKey::Default]);
    let wrapper_node = build_child_template_node_for_template(&mut store, wrapper);
    let fill = build_text_node(
        &mut store,
        &mut string_table,
        "fill",
        TemplateSegmentOrigin::Body,
    );
    let template_id = build_template_with_children(&mut store, vec![wrapper_node, fill]);

    let root_node_id = template_root_node_id(template_id, &store);
    reset_ast_counters();
    apply_receiver_at(
        &mut store,
        &mut expressions,
        &const_values,
        root_node_id,
        Some(0),
        &string_table,
        false,
    )
    .expect("head receiver application should succeed");

    assert_eq!(
        test_read_ast_counter(AstCounter::TirSlotSchemaWalks),
        1,
        "one receiver should collect its slot layout once"
    );
}

#[test]
fn composed_wrapper_published_summary_matches_the_expanded_tree() {
    let mut string_table = StringTable::new();
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();

    let wrapper = build_text_slot_text_wrapper(&mut store, &mut string_table, SlotKey::Default);
    let wrapper_node = build_child_template_node_for_template(&mut store, wrapper);
    let fill = build_text_node(
        &mut store,
        &mut string_table,
        "fill body",
        TemplateSegmentOrigin::Body,
    );
    let template_id = build_template_with_children(&mut store, vec![wrapper_node, fill]);

    let root_node_id = template_root_node_id(template_id, &store);
    let composed_root = apply_receiver_at(
        &mut store,
        &mut expressions,
        &const_values,
        root_node_id,
        Some(0),
        &string_table,
        false,
    )
    .expect("composition should succeed");
    let composed_children = store
        .sequence_children(composed_root)
        .expect("composed root should be a sequence");
    let resolved_wrapper_id = expect_child_template_id(composed_children[0], &store);
    let published = store
        .get_template(resolved_wrapper_id)
        .expect("composed wrapper exists");
    let recomputed =
        summarize_existing_root(&store, published.root).expect("composed wrapper root is finite");

    assert_eq!(
        published.summary.text_byte_count,
        recomputed.text_byte_count
    );
    assert_eq!(
        published.summary.text_node_count,
        recomputed.text_node_count
    );
    assert_eq!(published.summary.max_depth, recomputed.max_depth);
    assert_eq!(published.summary.slot_count, 0);
    assert!(
        published.summary.text_byte_count >= "fill body".len(),
        "composed wrapper summary must include contributed fill text"
    );
    assert!(published.summary.max_depth >= 1);
}

#[test]
fn receiver_application_with_missing_root_reports_infrastructure_error() {
    let string_table = StringTable::new();
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let missing_root = TemplateIrNodeId::new(99);

    let wrapper = build_wrapper_with_slot_sequence(&mut store, vec![SlotKey::Default]);
    let wrapper_node = build_child_template_node_for_template(&mut store, wrapper);
    let layout = collect_tir_slot_layout(&store, wrapper).unwrap();
    let receiver = HeadReceiver::new(wrapper_node, layout.schema, None.into());
    let error = apply_head_receiver(
        &mut store,
        missing_root,
        Some(&receiver),
        None,
        &mut WrapperApplicationInputs {
            expressions: &mut expressions,
            const_values: &const_values,
            string_table: &string_table,
            allow_runtime_plans: false,
            external_package_registry: None,
        },
        &mut TypeEnvironment::new(),
        &receiver_test_scope(),
    )
    .expect_err("missing receiver root authority must fail");

    assert_internal_authority_error(&error, "routed head must be a sequence");
}

/// An independently applied inner receiver reaches the outer slot as one child.
#[test]
fn explicit_nesting_preserves_inner_fill_order_and_outer_edges() {
    let mut string_table = StringTable::new();
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();

    let inner_wrapper = build_wrapper_with_slot_sequence(&mut store, vec![SlotKey::Default]);
    let inner_wrapper_node = build_child_template_node_for_template(&mut store, inner_wrapper);

    let outer_wrapper =
        build_text_slot_text_wrapper(&mut store, &mut string_table, SlotKey::Default);
    let outer_wrapper_children = template_children(outer_wrapper, &store).to_vec();
    let outer_wrapper_node = build_child_template_node_for_template(&mut store, outer_wrapper);

    let first_fill = build_text_node(
        &mut store,
        &mut string_table,
        "first fill",
        TemplateSegmentOrigin::Body,
    );
    let second_fill = build_text_node(
        &mut store,
        &mut string_table,
        "second fill",
        TemplateSegmentOrigin::Body,
    );

    let inner_application = build_template_with_children(
        &mut store,
        vec![inner_wrapper_node, first_fill, second_fill],
    );
    let inner_root = template_root_node_id(inner_application, &store);
    let inner_composed = apply_receiver_at(
        &mut store,
        &mut expressions,
        &const_values,
        inner_root,
        Some(0),
        &string_table,
        false,
    )
    .expect("the inner application composes independently");
    let inner_child = store
        .sequence_children(inner_composed)
        .expect("inner composed root should be a sequence")[0];
    let template_id =
        build_template_with_children(&mut store, vec![outer_wrapper_node, inner_child]);

    let root_node_id = template_root_node_id(template_id, &store);
    let composed_root = apply_receiver_at(
        &mut store,
        &mut expressions,
        &const_values,
        root_node_id,
        Some(0),
        &string_table,
        false,
    )
    .expect("composition should succeed");

    let composed_children = store
        .sequence_children(composed_root)
        .expect("composed root should be a sequence");
    assert_eq!(
        composed_children.len(),
        1,
        "outer wrapper should be the only root child"
    );

    let outer_resolved_id = expect_child_template_id(composed_children[0], &store);
    let outer_children = template_children(outer_resolved_id, &store);
    assert_eq!(
        outer_children.len(),
        3,
        "outer wrapper should keep before/after text around the slot holding the resolved inner"
    );
    assert_eq!(
        outer_children[0], outer_wrapper_children[0],
        "outer wrapper preserves its exact leading text node"
    );
    let inner_resolved_id = expect_child_template_id(outer_children[1], &store);
    assert_eq!(
        outer_children[2], outer_wrapper_children[2],
        "outer wrapper preserves its exact trailing text node"
    );

    let inner_children = template_children(inner_resolved_id, &store);
    assert_eq!(
        inner_children,
        [first_fill, second_fill],
        "inner receiver collects the exact body fill nodes in authored order"
    );
    assert_eq!(
        text_node_text(inner_children[0], &store, &string_table),
        Some("first fill".to_owned()),
        "the first body fill keeps its authored position"
    );
    assert_eq!(
        text_node_text(inner_children[1], &store, &string_table),
        Some("second fill".to_owned()),
        "the second body fill keeps its authored position"
    );
}

#[test]
fn receiver_without_fill_closes_its_original_slots() {
    let string_table = StringTable::new();
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();

    let wrapper = build_wrapper_with_slot_sequence(&mut store, vec![SlotKey::Default]);
    let wrapper_node = build_child_template_node_for_template(&mut store, wrapper);

    let template_id = build_template_with_children(&mut store, vec![wrapper_node]);
    let original_root = template_root_node_id(template_id, &store);

    let composed_root = apply_receiver_at(
        &mut store,
        &mut expressions,
        &const_values,
        original_root,
        Some(0),
        &string_table,
        false,
    )
    .expect("composition should succeed");

    let children = store
        .sequence_children(composed_root)
        .expect("composed root should be a sequence");
    let reference = expect_child_template_reference(children[0], &store);
    let layout = collect_tir_slot_layout(&store, reference.root).expect("composed receiver layout");
    assert!(
        !layout.schema.has_any_slots(),
        "applying with absent fill closes all slots owned by the receiver"
    );
}

#[test]
fn receiver_with_named_slots() {
    let mut string_table = StringTable::new();
    let name = string_table.intern("title");

    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();

    let wrapper = build_wrapper_with_slot_sequence(&mut store, vec![SlotKey::Named(name)]);
    let wrapper_node = build_child_template_node_for_template(&mut store, wrapper);

    let insert_template = build_slot_insert_template(
        &mut store,
        SlotKey::Named(name),
        "insert",
        &mut string_table,
    );
    let insert_body = template_root_node_id(insert_template, &store);
    let mut builder = TemplateIrBuilder::new(&mut store);
    let insert_node = builder.push_insert_contribution_node(insert_template, None);

    let template_id = build_template_with_children(&mut store, vec![wrapper_node, insert_node]);

    let root_node_id = template_root_node_id(template_id, &store);
    let composed_root = apply_receiver_at(
        &mut store,
        &mut expressions,
        &const_values,
        root_node_id,
        Some(0),
        &string_table,
        false,
    )
    .expect("composition should succeed");

    let composed_children = store
        .sequence_children(composed_root)
        .expect("composed root should be a sequence");
    assert_eq!(composed_children.len(), 1);

    let resolved_wrapper_template_id = expect_child_template_id(composed_children[0], &store);
    let resolved_wrapper_children = template_children(resolved_wrapper_template_id, &store);
    assert_eq!(
        resolved_wrapper_children,
        [insert_body],
        "named-slot routing should splice the exact insert body node"
    );

    // Slot expansion places the insert helper's body content directly into the
    // wrapper's slot; the InsertContribution marker is resolved during routing.
    assert_eq!(
        text_node_text(insert_body, &store, &string_table),
        Some("insert".to_owned())
    );
}

#[test]
fn mixed_head_text_and_receiver() {
    let mut string_table = StringTable::new();
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();

    let head_text = build_text_node(
        &mut store,
        &mut string_table,
        "head text",
        TemplateSegmentOrigin::Head,
    );

    let wrapper = build_wrapper_with_slot_sequence(&mut store, vec![SlotKey::Default]);
    let wrapper_node = build_child_template_node_for_template(&mut store, wrapper);

    let body_text = build_text_node(
        &mut store,
        &mut string_table,
        "body fill",
        TemplateSegmentOrigin::Body,
    );

    let template_id =
        build_template_with_children(&mut store, vec![head_text, wrapper_node, body_text]);

    let root_node_id = template_root_node_id(template_id, &store);
    let composed_root = apply_receiver_at(
        &mut store,
        &mut expressions,
        &const_values,
        root_node_id,
        Some(1),
        &string_table,
        false,
    )
    .expect("composition should succeed");

    let composed_children = store
        .sequence_children(composed_root)
        .expect("composed root should be a sequence");
    assert_eq!(
        composed_children.len(),
        2,
        "head text and resolved wrapper should remain"
    );

    assert_eq!(
        composed_children[0], head_text,
        "the exact head text node should appear before the resolved wrapper"
    );

    let resolved_wrapper_template_id = expect_child_template_id(composed_children[1], &store);
    let resolved_wrapper_children = template_children(resolved_wrapper_template_id, &store);
    assert_eq!(
        resolved_wrapper_children,
        [body_text],
        "the exact body node should fill the wrapper after the root head text"
    );
}

#[test]
fn template_head_boundary_still_routes_body_structural_children_as_fill() {
    let mut string_table = StringTable::new();
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();

    let receiver = build_wrapper_with_slots(&mut store, vec![SlotKey::Default]);
    let receiver_node = build_child_template_node_for_template(&mut store, receiver);
    let body_child = build_child_template_node(&mut store, &mut string_table);

    let (_, original_root) = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let root = builder.push_sequence_node(vec![receiver_node, body_child], None);
        let summary = TemplateIrSummary {
            child_template_count: 2,
            head_node_count: 1,
            ..TemplateIrSummary::default()
        };
        let template_id =
            builder.finish_template(root, Style::default(), TemplateType::String, summary, None);
        (template_id, root)
    };

    let composed = apply_receiver_at(
        &mut store,
        &mut expressions,
        &const_values,
        original_root,
        Some(0),
        &string_table,
        false,
    )
    .expect("the head receiver should resolve its body structural fill");

    assert_ne!(
        composed, original_root,
        "a head receiver with body fill must compose into a derived root"
    );
    let composed_children = store
        .sequence_children(composed)
        .expect("composed root should be a sequence");
    assert_eq!(composed_children.len(), 1);
    let resolved_reference = expect_child_template_reference(composed_children[0], &store);
    assert_eq!(
        template_children(resolved_reference.root, &store),
        [body_child],
        "the body structural child must fill the head receiver's default slot"
    );
}

/// Asserts that a node is a `ChildTemplate` reference and returns the template ID.
fn expect_child_template_id(node_id: TemplateIrNodeId, store: &TemplateIrStore) -> TemplateIrId {
    expect_child_template_reference(node_id, store).root
}

fn expect_child_template_reference(
    node_id: TemplateIrNodeId,
    store: &TemplateIrStore,
) -> TemplateTirChildReference {
    let node = store.get_node(node_id).expect("node should exist");

    match &node.kind {
        TemplateIrNodeKind::ChildTemplate { reference } => *reference,
        other => panic!("expected ChildTemplate node, found {other:?}"),
    }
}

#[test]
fn expanding_an_insert_keeps_the_inserted_contribution_slots_open() {
    let mut string_table = StringTable::new();
    let mut store = TemplateIrStore::new();
    let tone = string_table.intern("tone");
    let body = string_table.intern("body");

    let contribution_template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let slot = builder.push_slot_node(SlotKey::Named(tone), None);
        builder.finish_template(
            slot,
            Style::default(),
            TemplateType::String,
            slot_summary(1),
            None,
        )
    };
    let contribution_node =
        build_child_template_node_for_template(&mut store, contribution_template);
    let insert_template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let root = builder.push_sequence_node(vec![contribution_node], None);
        builder.finish_template(
            root,
            Style::default(),
            TemplateType::SlotInsert(SlotKey::Named(body)),
            TemplateIrSummary::default(),
            None,
        )
    };
    let insert_application = build_child_template_node_for_template(&mut store, insert_template);

    let receiver = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let slot = builder.push_slot_node(SlotKey::Named(body), None);
        let tail = builder.push_text_node(
            string_table.intern("tail"),
            4,
            TemplateSegmentOrigin::Body,
            None,
        );
        let root = builder.push_sequence_node(vec![slot, tail], None);
        builder.finish_template(
            root,
            Style::default(),
            TemplateType::String,
            slot_summary(1),
            None,
        )
    };

    let layout = collect_tir_slot_layout(&store, receiver).expect("receiver layout");
    let routed = route_tir_fill_nodes_against_schema(
        &store,
        &layout.schema,
        &[insert_application],
        None,
        &string_table,
    )
    .expect("insert routing should succeed");
    let expanded = expand_tir_slot_placeholders(&mut store, receiver, &routed)
        .expect("insert expansion should succeed");

    let children = store
        .sequence_children(expanded)
        .expect("expanded receiver should expose children");
    let inserted_child_root = children
        .iter()
        .find_map(|child_id| {
            let child = store.get_node(*child_id)?;
            match &child.kind {
                TemplateIrNodeKind::ChildTemplate { reference } => Some(reference.root),
                _ => None,
            }
        })
        .expect("the contribution child template must remain in the expanded receiver");

    let layout = collect_tir_slot_layout(&store, inserted_child_root)
        .expect("the inserted contribution layout should resolve");
    assert_eq!(inserted_child_root, contribution_template);
    assert!(
        layout.schema.named_slots.contains(&tone),
        "the inserted contribution's own slot name must stay open"
    );
}

#[test]
fn runtime_receiver_composes_named_insert_and_runtime_contribution() {
    let mut string_table = StringTable::new();
    let name = string_table.intern("row_style");
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();

    let fixed_template = build_single_text_template(&mut store, &mut string_table, "fixed");
    let fixed_node = build_child_template_node_for_template(&mut store, fixed_template);
    let receiver_template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let named_slot = builder.push_slot_node(SlotKey::Named(name), None);
        let default_slot = builder.push_slot_node(SlotKey::Default, None);
        let root = builder.push_sequence_node(vec![fixed_node, named_slot, default_slot], None);
        builder.finish_template(
            root,
            Style::default(),
            TemplateType::String,
            slot_summary(2),
            None,
        )
    };

    let insert_text_id = string_table.intern("background: red;");
    let insert_text_len = string_table.resolve(insert_text_id).len();
    let insert_template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let root = builder.push_text_node(
            insert_text_id,
            insert_text_len,
            TemplateSegmentOrigin::Body,
            None,
        );
        builder.finish_template(
            root,
            Style::default(),
            TemplateType::SlotInsert(SlotKey::Named(name)),
            TemplateIrSummary::default(),
            None,
        )
    };
    let runtime_child_template = build_runtime_contribution_template(&mut store, &mut string_table);
    let caller_root = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let receiver_node = builder.push_child_template_node_with_reference(
            TemplateTirChildReference::new(
                receiver_template,
                TemplateTirPhase::Composed,
                TemplateViewContext::default(),
            ),
            None,
        );
        let separator_id = string_table.intern("");
        let body_separator =
            builder.push_text_node(separator_id, 0, TemplateSegmentOrigin::Body, None);
        let insert_node = builder.push_insert_contribution_node(insert_template, None);
        let runtime_node = builder.push_child_template_node_with_reference(
            TemplateTirChildReference::new(
                runtime_child_template,
                TemplateTirPhase::Composed,
                TemplateViewContext::default(),
            ),
            None,
        );
        builder.push_sequence_node(
            vec![receiver_node, body_separator, insert_node, runtime_node],
            None,
        )
    };

    let composed_root = apply_receiver_at(
        &mut store,
        &mut expressions,
        &const_values,
        caller_root,
        Some(0),
        &string_table,
        true,
    )
    .expect("the runtime receiver should compose");
    let composed_children =
        children_of_node(&store, &composed_root).expect("composed root children should resolve");
    assert_eq!(composed_children.len(), 1);
    let receiver_reference = expect_child_template_reference(composed_children[0], &store);
    let derived = store
        .get_template(receiver_reference.root)
        .expect("derived receiver template should exist");
    let plan_id = derived
        .runtime_slot_plan
        .expect("a runtime contribution must select the runtime plan path");
    let plan = store
        .get_slot_plan(plan_id)
        .expect("the derived runtime slot plan should exist");
    assert!(
        plan.contribution_sources
            .iter()
            .any(|source| source.target == SlotKey::Named(name)),
        "the named insert must become a Named(row_style) runtime contribution source"
    );
    assert!(
        plan.slot_sites
            .iter()
            .any(|site| site.key == SlotKey::Named(name)),
        "the runtime plan must retain the named row_style slot site"
    );

    let view = TirView::new(
        &store,
        receiver_reference.root,
        receiver_reference.phase,
        receiver_reference.context,
    )
    .expect("composed receiver view should construct");
    let prepared = prepare_tir_view(
        &view,
        &expressions,
        &const_values,
        TemplatePreparationMode::Value,
        None,
    )
    .expect("the runtime receiver view should prepare");
    assert!(
        matches!(prepared.outcome, TemplatePreparationOutcome::Runtime(_)),
        "a runtime slot application must prepare as runtime, not fold"
    );
}

#[test]
fn supplied_guard_schema_and_presence_by_key() {
    let mut strings = StringTable::new();
    let name = strings.intern("title");
    let text = strings.intern("body");
    for key in [
        SlotKey::Default,
        SlotKey::Positional(1),
        SlotKey::Named(name),
    ] {
        for presence in 0..3 {
            let mut store = TemplateIrStore::new();
            let (template, body, contribution) = {
                let mut builder = TemplateIrBuilder::new(&mut store);
                let text_node = builder.push_text_node(text, 4, TemplateSegmentOrigin::Body, None);
                let child = builder.finish_template(
                    text_node,
                    Style::default(),
                    TemplateType::String,
                    TemplateIrSummary::default(),
                    None,
                );
                let body = builder.push_child_template_node(child, None);
                let guard = builder.push_supplied_guard_node(key, body, None);
                let template = builder.finish_template(
                    guard,
                    Style::default(),
                    TemplateType::String,
                    TemplateIrSummary::default(),
                    None,
                );
                (template, body, text_node)
            };
            let schema = collect_tir_slot_schema(&store, template).unwrap();
            assert!(schema.has_any_slots());
            assert!(schema.routed_argument(key).is_some());
            let mut routed = TirSlotContributions::default();
            match presence {
                1 => routed.extend_nodes(&key, []),
                2 => routed.extend_nodes(&key, [contribution]),
                _ => {}
            }
            let expanded = expand_tir_slot_placeholders(&mut store, template, &routed).unwrap();
            if presence == 0 {
                assert!(
                    matches!(&store.get_node(expanded).unwrap().kind, TemplateIrNodeKind::Sequence { children } if children.is_empty())
                );
            } else {
                assert_eq!(expanded, body);
            }
        }
    }
}

#[test]
fn supplied_guard_ignores_occurrence_default_and_expands_its_body() {
    let mut strings = StringTable::new();
    let mut store = TemplateIrStore::new();
    let mut values = ConstValueStore::default();
    let text = strings.intern("fallback");
    let default = values
        .insert_resolved(
            builtin_type_ids::STRING,
            ConstValuePayload::String(ConstStringValue::Text(text)),
            None,
        )
        .unwrap();
    let (template, contribution) = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let slot = builder.push_slot_node(SlotKey::Default, None);
        let child = builder.finish_template(
            slot,
            Style::default(),
            TemplateType::String,
            slot_summary(1),
            None,
        );
        let body = builder.push_child_template_node(child, None);
        let guard = builder.push_supplied_guard_node(SlotKey::Default, body, None);
        let sibling = builder.push_slot_node_with_default(SlotKey::Default, default, None);
        let root = builder.push_sequence_node(vec![guard, sibling], None);
        let template = builder.finish_template(
            root,
            Style::default(),
            TemplateType::String,
            slot_summary(2),
            None,
        );
        let contribution = builder.push_text_node(text, 8, TemplateSegmentOrigin::Body, None);
        (template, contribution)
    };
    let absent =
        expand_tir_slot_placeholders(&mut store, template, &TirSlotContributions::default())
            .unwrap();
    let TemplateIrNodeKind::Sequence { children } = &store.get_node(absent).unwrap().kind else {
        panic!("sequence expected")
    };
    assert_eq!(children.len(), 1);
    assert!(
        matches!(&store.get_node(children[0]).unwrap().kind, TemplateIrNodeKind::Slot { placeholder } if placeholder.closed)
    );
    let layout = collect_tir_slot_layout(&store, template).unwrap();
    let routed = route_tir_fill_nodes_against_schema(
        &store,
        &layout.schema,
        &[contribution],
        None,
        &strings,
    )
    .unwrap();
    let present = expand_tir_slot_placeholders(&mut store, template, &routed).unwrap();
    let TemplateIrNodeKind::Sequence { children } = &store.get_node(present).unwrap().kind else {
        panic!("sequence expected")
    };
    let TemplateIrNodeKind::ChildTemplate { reference } =
        &store.get_node(children[0]).unwrap().kind
    else {
        panic!("child expected")
    };
    let body_root = store.get_template(reference.root).unwrap().root;
    assert!(
        matches!(&store.get_node(body_root).unwrap().kind, TemplateIrNodeKind::Sequence { children } if children == &vec![contribution])
    );
}

#[test]
fn supplied_guard_discards_presence_only_payloads() {
    let mut string_table = StringTable::new();
    let flag_key = SlotKey::Named(string_table.intern("flag"));
    let body_key = SlotKey::Named(string_table.intern("body"));

    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();

    // The receiver tests `flag` only with `if from`; `body` keeps a real `from`
    // occurrence, so only the flag payload may be discarded.
    let guard_body = build_single_text_template(&mut store, &mut string_table, "guard body");
    let guard_body_node = build_child_template_node_for_template(&mut store, guard_body);
    let wrapper = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let guard = builder.push_supplied_guard_node(flag_key, guard_body_node, None);
        let slot = builder.push_slot_node(body_key, None);
        let root = builder.push_sequence_node(vec![guard, slot], None);
        builder.finish_template(
            root,
            Style::default(),
            TemplateType::String,
            slot_summary(2),
            None,
        )
    };

    let discarded_insert =
        build_slot_insert_template(&mut store, flag_key, "discarded payload", &mut string_table);
    let rendered_insert =
        build_slot_insert_template(&mut store, body_key, "rendered payload", &mut string_table);
    let discarded_payload = template_root_node_id(discarded_insert, &store);
    let rendered_payload = template_root_node_id(rendered_insert, &store);

    let wrapper_node = build_child_template_node_for_template(&mut store, wrapper);
    let discarded_insert_node =
        build_child_template_node_for_template(&mut store, discarded_insert);
    let rendered_insert_node = build_child_template_node_for_template(&mut store, rendered_insert);
    let application = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let root = builder.push_sequence_node(
            vec![wrapper_node, discarded_insert_node, rendered_insert_node],
            None,
        );
        builder.finish_template(
            root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary {
                head_node_count: 1,
                ..TemplateIrSummary::default()
            },
            None,
        )
    };

    let layout = collect_tir_slot_layout(&store, wrapper).unwrap();
    assert!(
        !layout.schema.has_value_consumer(&flag_key),
        "a guard-only key must not have a value consumer"
    );
    assert!(
        layout.schema.has_value_consumer(&body_key),
        "an ordinary `from` occurrence must have a value consumer"
    );

    let mut routed = route_tir_fill_nodes_against_schema(
        &store,
        &layout.schema,
        &[discarded_insert_node, rendered_insert_node],
        None,
        &string_table,
    )
    .unwrap();
    assert_eq!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .nodes_for_slot(&flag_key),
        &[discarded_payload],
        "routing must still bucket the guard-only payload before composition discards it"
    );
    assert_eq!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .nodes_for_slot(&body_key),
        &[rendered_payload]
    );

    let discarded = routed.discard_presence_only_payloads(&layout.schema);

    assert_eq!(
        discarded,
        vec![discarded_payload],
        "the discarded payload must be handed back for const validation"
    );

    assert!(
        routed.slot_has_routed_presence(&flag_key),
        "discarding the payload must keep the guard's routed presence"
    );
    assert!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .nodes_for_slot(&flag_key)
            .is_empty(),
        "no contribution node may survive for a guard-only key"
    );
    assert_eq!(
        routed
            .replay_buckets(&TirSlotSchema::default())
            .nodes_for_slot(&body_key),
        &[rendered_payload],
        "a value-consumed key keeps its routed payload"
    );

    let application_root = template_root_node_id(application, &store);
    let composed_root = apply_receiver_at(
        &mut store,
        &mut expressions,
        &const_values,
        application_root,
        Some(0),
        &string_table,
        false,
    )
    .expect("guard-only application should compose");

    let mut texts = Vec::new();
    let mut remaining_guards = 0;
    let mut visited_templates = Vec::new();
    collect_reachable_texts_and_guards(
        &store,
        composed_root,
        &string_table,
        &mut texts,
        &mut remaining_guards,
        &mut visited_templates,
    );
    assert_eq!(
        texts,
        ["guard body", "rendered payload"],
        "only the guard body and the value-consumed payload may reach the composed tree"
    );
    assert_eq!(remaining_guards, 0, "composition must resolve the guard");
}

/// Builds a contribution template whose root only the runtime plan path can materialize.
///
/// WHAT: attaches a one-site runtime slot plan to the template root.
/// WHY: runtime-path tests must not depend on expression fixtures; preparation already treats a
///      runtime-plan tree as non-const, exactly like a runtime function call.
fn build_runtime_contribution_template(
    store: &mut TemplateIrStore,
    string_table: &mut StringTable,
) -> TemplateIrId {
    let runtime_text = string_table.intern("runtime");
    let runtime_text_len = string_table.resolve(runtime_text).len();
    let render_root = {
        let mut builder = TemplateIrBuilder::new(store);
        builder.push_text_node(
            runtime_text,
            runtime_text_len,
            TemplateSegmentOrigin::Body,
            None,
        )
    };
    let plan = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: vec![],
        slot_sites: vec![TemplateSlotSitePlan {
            output: crate::compiler_frontend::ast::templates::tir::ConstructionOutput::Text,
            site: RuntimeSlotSiteId(0),
            key: SlotKey::Default,
            render_root,
            span: None,
        }],
    });
    let template = {
        let mut builder = TemplateIrBuilder::new(store);
        let site = builder.store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::RuntimeSlotSite {
                plan,
                site: RuntimeSlotSiteId(0),
            },
            None,
        ));
        builder.finish_template(
            site,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::default(),
            None,
        )
    };
    store
        .attach_runtime_slot_plan(template, plan)
        .expect("the runtime contribution plan should attach to its template");
    template
}

/// Builds a non-const boolean expression for a runtime `if` selector.
fn runtime_bool_expression(
    expressions: &mut AstExpressionBuilder,
    string_table: &mut StringTable,
) -> ExprId {
    let mut path_fork = PathInternerFork::empty();
    let scope = path_fork
        .try_intern_portable_path("main.moth", string_table)
        .expect("test path fits");
    let name = string_table.intern("runtime_flag");
    let name = path_fork
        .try_intern_child(scope, name)
        .expect("test path fits");
    expressions
        .function_call_with_typed_arguments(name, Vec::new(), vec![builtin_type_ids::BOOL], None)
        .expect("runtime selector expression should construct")
        .id()
}

/// Builds an `in disabled:` insert template carrying either an empty or a runtime `if` body.
fn build_disabled_insert_template(
    store: &mut TemplateIrStore,
    string_table: &mut StringTable,
    expressions: &mut AstExpressionBuilder,
    runtime_if_body: bool,
) -> TemplateIrId {
    let disabled = string_table.intern("disabled");
    let mut builder = TemplateIrBuilder::new(store);
    let root = if runtime_if_body {
        let selector =
            TemplateBranchSelector::Bool(runtime_bool_expression(expressions, string_table));
        let body = builder.push_sequence_node(vec![], None);
        builder.push_conditional_node(selector, body, None)
    } else {
        builder.push_sequence_node(vec![], None)
    };
    builder.finish_template(
        root,
        Style::default(),
        TemplateType::SlotInsert(SlotKey::Named(disabled)),
        TemplateIrSummary::default(),
        None,
    )
}

/// Collects text nodes and unresolved guards reachable from one template root.
fn collect_reachable_texts_and_guards(
    store: &TemplateIrStore,
    node_id: TemplateIrNodeId,
    string_table: &StringTable,
    texts: &mut Vec<String>,
    guards: &mut usize,
    visited_templates: &mut Vec<TemplateIrId>,
) {
    let Some(node) = store.get_node(node_id) else {
        return;
    };
    match &node.kind {
        TemplateIrNodeKind::Sequence { children } => {
            for child_id in children {
                collect_reachable_texts_and_guards(
                    store,
                    *child_id,
                    string_table,
                    texts,
                    guards,
                    visited_templates,
                );
            }
        }
        TemplateIrNodeKind::Text { text, .. } => {
            texts.push(string_table.resolve(*text).to_owned());
        }
        TemplateIrNodeKind::SuppliedGuard { body, .. } => {
            *guards += 1;
            collect_reachable_texts_and_guards(
                store,
                *body,
                string_table,
                texts,
                guards,
                visited_templates,
            );
        }
        TemplateIrNodeKind::ChildTemplate { reference } => {
            if visited_templates.contains(&reference.root) {
                return;
            }
            visited_templates.push(reference.root);
            if let Some(template) = store.get_template(reference.root) {
                collect_reachable_texts_and_guards(
                    store,
                    template.root,
                    string_table,
                    texts,
                    guards,
                    visited_templates,
                );
            }
        }
        TemplateIrNodeKind::Conditional { body, .. } => {
            collect_reachable_texts_and_guards(
                store,
                *body,
                string_table,
                texts,
                guards,
                visited_templates,
            );
        }
        TemplateIrNodeKind::Loop {
            body,
            aggregate_wrapper,
            ..
        } => {
            collect_reachable_texts_and_guards(
                store,
                *body,
                string_table,
                texts,
                guards,
                visited_templates,
            );
            if let Some(aggregate_wrapper_id) = aggregate_wrapper {
                collect_reachable_texts_and_guards(
                    store,
                    *aggregate_wrapper_id,
                    string_table,
                    texts,
                    guards,
                    visited_templates,
                );
            }
        }
        _ => {}
    }
}

#[test]
fn supplied_guard_resolves_on_runtime_plan_path_by_routed_presence() {
    // 0 = no `in disabled:`, 1 = explicit empty insert, 2 = insert with a runtime `if` body.
    for presence in 0..3 {
        let mut string_table = StringTable::new();
        let mut expressions = AstExpressionBuilder::new().unwrap();
        let const_values = ConstValueStore::default();
        let mut store = TemplateIrStore::new();
        let disabled = string_table.intern("disabled");
        let open_text = string_table.intern("<button");
        let close_text = string_table.intern(">");
        let end_text = string_table.intern("</button>");
        let guard_text = string_table.intern(" disabled");

        let receiver = {
            let mut builder = TemplateIrBuilder::new(&mut store);
            let guard_text_node = builder.push_text_node(
                guard_text,
                " disabled".len(),
                TemplateSegmentOrigin::Body,
                None,
            );
            let guard_body = builder.finish_template(
                guard_text_node,
                Style::default(),
                TemplateType::String,
                TemplateIrSummary::default(),
                None,
            );
            let guard_body_edge = builder.push_child_template_node_with_reference(
                TemplateTirChildReference::new(
                    guard_body,
                    TemplateTirPhase::Composed,
                    TemplateViewContext::default(),
                ),
                None,
            );
            let guard =
                builder.push_supplied_guard_node(SlotKey::Named(disabled), guard_body_edge, None);
            let open = builder.push_text_node(
                open_text,
                "<button".len(),
                TemplateSegmentOrigin::Body,
                None,
            );
            let close =
                builder.push_text_node(close_text, ">".len(), TemplateSegmentOrigin::Body, None);
            let end = builder.push_text_node(
                end_text,
                "</button>".len(),
                TemplateSegmentOrigin::Body,
                None,
            );
            let slot = builder.push_slot_node(SlotKey::Default, None);
            let root = builder.push_sequence_node(vec![open, guard, close, slot, end], None);
            builder.finish_template(
                root,
                Style::default(),
                TemplateType::String,
                slot_summary(2),
                None,
            )
        };
        let runtime_contribution =
            build_runtime_contribution_template(&mut store, &mut string_table);
        let insert = (presence > 0).then(|| {
            build_disabled_insert_template(
                &mut store,
                &mut string_table,
                &mut expressions,
                presence == 2,
            )
        });
        let caller_root = {
            let mut builder = TemplateIrBuilder::new(&mut store);
            let receiver_node = builder.push_child_template_node_with_reference(
                TemplateTirChildReference::new(
                    receiver,
                    TemplateTirPhase::Composed,
                    TemplateViewContext::default(),
                ),
                None,
            );
            let mut children = vec![receiver_node];
            if let Some(insert_template) = insert {
                children.push(builder.push_insert_contribution_node(insert_template, None));
            }
            children.push(builder.push_child_template_node_with_reference(
                TemplateTirChildReference::new(
                    runtime_contribution,
                    TemplateTirPhase::Composed,
                    TemplateViewContext::default(),
                ),
                None,
            ));
            builder.push_sequence_node(children, None)
        };

        let composed_root = apply_receiver_at(
            &mut store,
            &mut expressions,
            &const_values,
            caller_root,
            Some(0),
            &string_table,
            true,
        )
        .expect("a runtime-receiving wrapper application should compose");
        let composed_children = children_of_node(&store, &composed_root)
            .expect("composed root children should resolve");
        assert_eq!(composed_children.len(), 1);
        let receiver_reference = expect_child_template_reference(composed_children[0], &store);
        let derived = store
            .get_template(receiver_reference.root)
            .expect("the derived receiver template should exist");
        assert!(
            derived.runtime_slot_plan.is_some(),
            "a runtime contribution must select the runtime plan path"
        );

        let mut texts = Vec::new();
        let mut guards = 0;
        let mut visited_templates = Vec::new();
        collect_reachable_texts_and_guards(
            &store,
            derived.root,
            &string_table,
            &mut texts,
            &mut guards,
            &mut visited_templates,
        );
        let disabled_count = texts
            .iter()
            .filter(|text| text.as_str() == " disabled")
            .count();
        assert_eq!(
            disabled_count,
            usize::from(presence > 0),
            "routed presence ({presence}) must select the guard body exactly once"
        );
        assert_eq!(
            guards, 0,
            "the runtime plan path must resolve every guard before copying the wrapper tree"
        );
    }
}
