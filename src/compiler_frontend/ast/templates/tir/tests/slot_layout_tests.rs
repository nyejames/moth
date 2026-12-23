//! Slot-layout walk invariants.
//!
//! Schema keys, placeholder occurrence order, loose-fill target and structural
//! `has_slots` come from one cycle-guarded walk. Missing authority and cycles
//! are `InfrastructureFailure`.

use super::super::construction_output::ConstructionOutput;
use super::super::ids::{TemplateIrId, TemplateIrNodeId};
use super::super::node::{TemplateIr, TemplateIrNode, TemplateIrNodeKind};
use super::super::overlays::TemplateViewContext;
use super::super::refs::TemplateTirChildReference;
use super::super::slot_layout::{
    IntakeRoot, IntakeRootEntry, TemplateSite, TirSlotSchema, collect_intake_schema,
    collect_tir_slot_layout, collect_tir_slot_layout_from_root,
};
use super::super::slot_plan::{TemplateSlotPlan, TemplateSlotSitePlan};
use super::super::store::{MalformedTirStore, TemplateIrStore};
use super::super::summary::TemplateIrSummary;
use super::super::view::TemplateTirPhase;
use super::builder::TemplateIrBuilder;
use crate::compiler_frontend::ast::templates::template::{SlotKey, Style, TemplateType};
use crate::compiler_frontend::ast::templates::template_slots::RuntimeSlotSiteId;
use crate::compiler_frontend::ast::templates::tir::slot_layout::TirSlotReceivingType;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::source::{FrozenIdentityHandle, LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::string_interning::StringTable;

fn finish_string_template(
    builder: &mut TemplateIrBuilder<'_>,
    root: TemplateIrNodeId,
) -> super::super::ids::TemplateIrId {
    builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    )
}

#[test]
fn layout_rejects_a_missing_root_node() {
    let store = TemplateIrStore::new();
    let missing = TemplateIrNodeId::new(42);

    let error = collect_tir_slot_layout_from_root(&store, missing, ConstructionOutput::Text)
        .expect_err("missing root must fail");
    let message = format!("{error:?}");
    assert!(
        message.contains("missing node"),
        "unexpected error: {message}"
    );
}

#[test]
fn layout_rejects_a_missing_child_template() {
    let mut store = TemplateIrStore::new();
    let reference = TemplateTirChildReference::new(
        TemplateIrId::new(99),
        TemplateTirPhase::Parsed,
        TemplateViewContext::default(),
    );
    let child_node = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::ChildTemplate { reference },
        None,
    ));
    let parent = store.push_template(TemplateIr::new(
        child_node,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::empty(),
        None,
    ));

    let error =
        collect_tir_slot_layout(&store, parent).expect_err("missing child template must fail");
    let message = format!("{error:?}");
    assert!(
        message.contains("missing child template"),
        "unexpected error: {message}"
    );
}

#[test]
fn layout_rejects_a_child_template_with_a_missing_root() {
    let mut store = TemplateIrStore::new();
    let missing_root = TemplateIrNodeId::new(99);
    let child_template = store.push_template(TemplateIr::new(
        missing_root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::empty(),
        None,
    ));
    let reference = TemplateTirChildReference::new(
        child_template,
        TemplateTirPhase::Parsed,
        TemplateViewContext::default(),
    );
    let child_node = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::ChildTemplate { reference },
        None,
    ));
    let parent = store.push_template(TemplateIr::new(
        child_node,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::empty(),
        None,
    ));

    let error = collect_tir_slot_layout(&store, parent).expect_err("missing child root must fail");
    let message = format!("{error:?}");
    assert!(
        message.contains("missing root node"),
        "unexpected error: {message}"
    );
}

#[test]
fn layout_rejects_a_node_cycle() {
    let mut store = TemplateIrStore::new();
    let sequence = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Sequence { children: vec![] },
        None,
    ));
    MalformedTirStore::new(&mut store).set_node_kind(
        sequence,
        TemplateIrNodeKind::Sequence {
            children: vec![sequence],
        },
    );
    let template = store.push_template(TemplateIr::new(
        sequence,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::empty(),
        None,
    ));

    let error = collect_tir_slot_layout(&store, template).expect_err("node cycle must fail");
    let message = format!("{error:?}");
    assert!(
        message.contains("node cycle"),
        "unexpected error: {message}"
    );
}

#[test]
fn layout_rejects_a_template_cycle() {
    let mut store = TemplateIrStore::new();
    let child_node = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Sequence { children: vec![] },
        None,
    ));
    let first = store.push_template(TemplateIr::new(
        child_node,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::empty(),
        None,
    ));
    let reference = TemplateTirChildReference::new(
        first,
        TemplateTirPhase::Parsed,
        TemplateViewContext::default(),
    );
    let cycle_node = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::ChildTemplate { reference },
        None,
    ));
    MalformedTirStore::new(&mut store).set_template_root(first, cycle_node);

    let error = collect_tir_slot_layout(&store, first).expect_err("template cycle must fail");
    let message = format!("{error:?}");
    assert!(
        message.contains("template cycle"),
        "unexpected error: {message}"
    );
}

#[test]
fn layout_records_unique_keys_every_occurrence() {
    let mut store = TemplateIrStore::new();
    let mut builder = TemplateIrBuilder::new(&mut store);

    let first = builder.push_slot_node(SlotKey::Default, None);
    let second = builder.push_slot_node(SlotKey::Default, None);
    let root = builder.push_sequence_node(vec![first, second], None);
    let template_id = finish_string_template(&mut builder, root);

    let layout = collect_tir_slot_layout(&store, template_id).expect("legal layout");

    assert!(layout.schema.has_any_slots());
    assert!(layout.schema.has_default_slot);
    assert_eq!(layout.schema.loose_target_at(0), Some(SlotKey::Default));
    assert_eq!(layout.placeholders.len(), 2);
    assert_eq!(layout.placeholders[0].key, SlotKey::Default);
    assert_eq!(layout.placeholders[1].key, SlotKey::Default);
    assert_eq!(layout.placeholders[0].span, None);
    assert_eq!(layout.placeholders[1].span, None);
    assert_ne!(
        layout.placeholders[0].occurrence_id,
        layout.placeholders[1].occurrence_id
    );
}

#[test]
fn layout_allows_shared_child_templates_as_a_dag() {
    let mut store = TemplateIrStore::new();
    let mut builder = TemplateIrBuilder::new(&mut store);

    let child_slot = builder.push_slot_node(SlotKey::Default, None);
    let child_template = finish_string_template(&mut builder, child_slot);
    let first_ref = builder.push_child_template_node(child_template, None);
    let second_ref = builder.push_child_template_node(child_template, None);
    let root = builder.push_sequence_node(vec![first_ref, second_ref], None);
    let parent = finish_string_template(&mut builder, root);

    let layout = collect_tir_slot_layout(&store, parent).expect("shared child is a DAG");

    assert!(layout.schema.has_any_slots());
    assert_eq!(
        layout.placeholders.len(),
        2,
        "each child reference is a replay occurrence"
    );
}

#[test]
fn layout_does_not_route_through_a_fixed_runtime_plan_child() {
    let mut store = TemplateIrStore::new();
    let tone = StringTable::new().intern("tone");
    let key = SlotKey::Named(tone);
    let (child, parent, render_root) = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let child_root = builder.push_slot_node(key, None);
        let child = finish_string_template(&mut builder, child_root);
        let child_edge = builder.push_child_template_node(child, None);
        let outer_slot = builder.push_slot_node(SlotKey::Default, None);
        let parent_root = builder.push_sequence_node(vec![child_edge, outer_slot], None);
        let parent = finish_string_template(&mut builder, parent_root);
        (child, parent, builder.push_sequence_node(Vec::new(), None))
    };
    let open = collect_tir_slot_layout(&store, parent).expect("unplanned child layout");
    assert!(open.schema.named_slots.contains(&tone));
    assert_eq!(open.placeholders.len(), 2);

    let plan = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: Vec::new(),
        slot_sites: vec![TemplateSlotSitePlan {
            output: crate::compiler_frontend::ast::templates::tir::ConstructionOutput::Text,
            site: RuntimeSlotSiteId(0),
            key,
            render_root,
            span: None,
        }],
    });
    store
        .attach_runtime_slot_plan(child, plan)
        .expect("committed child plan");

    let fixed = collect_tir_slot_layout(&store, parent).expect("fixed child layout");
    assert!(!fixed.schema.named_slots.contains(&tone));
    assert_eq!(fixed.schema.loose_target_at(0), Some(SlotKey::Default));
    let [remaining] = fixed.placeholders.as_slice() else {
        panic!("the parent must have only its own default slot");
    };
    assert_eq!(remaining.key, SlotKey::Default);
}

#[test]
fn layout_types_keys_at_their_enclosing_construction() {
    use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
    use crate::compiler_frontend::datatypes::ids::builtin_type_ids;

    let mut types = TypeEnvironment::new();
    let element_type =
        builtin_type_ids::fixed_scalar(moth_lexical::numeric::fixed_scalar::FixedScalar::I32);
    let ordered = ConstructionOutput::Ordered {
        collection_type: types.intern_collection(element_type, None),
        element_type,
    };
    let fixed =
        ConstructionOutput::FixedText(types.intern_collection(builtin_type_ids::CHAR, Some(8)));
    let mut store = TemplateIrStore::new();
    let mut b = TemplateIrBuilder::new(&mut store);
    let positional = SlotKey::Positional(1);
    let guard = SlotKey::Positional(2);
    let fixed_key = SlotKey::Positional(3);
    let text_key = SlotKey::Default;
    let authored_span = |start| {
        use crate::compiler_frontend::source::{LocalSpan, SourceId, SourceSpan};
        Some(SourceSpan::new(
            SourceId::from_index(1),
            LocalSpan::exact_inline(start, 4).unwrap(),
        ))
    };
    let first_span = authored_span(10);
    let later_span = authored_span(40);
    let one = b.push_slot_node(positional, first_span);
    let two = b.push_slot_node(positional, None);
    let empty = b.push_sequence_node(Vec::new(), None);
    let guard_body = b.push_supplied_guard_node(guard, empty, None);
    let text_slot = b.push_slot_node(text_key, None);
    let text_id = finish_string_template(&mut b, text_slot);
    let text_child = b.push_child_template_node(text_id, None);
    let fixed_slot = b.push_slot_node(fixed_key, None);
    let mut fixed_template = TemplateIr::new(
        fixed_slot,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::empty(),
        None,
    );
    fixed_template.output = fixed;
    let fixed_id = b.store.push_template(fixed_template);
    let fixed_child = b.push_child_template_node(fixed_id, None);
    let root = b.push_sequence_node(vec![one, two, guard_body, text_child, fixed_child], None);
    // The guard borrows the unresolved output. An independent value consumer
    // of its key still supplies the exact child contract, in either order.
    let fixed_guard = b.push_supplied_guard_node(fixed_key, empty, None);
    for roots in [[fixed_guard, root], [root, fixed_guard]] {
        let pending = collect_intake_schema(
            &store,
            roots.map(|id| IntakeRootEntry {
                root: IntakeRoot::Node(id),
                target: None,
            }),
        )
        .unwrap();
        assert!(pending.conflict().is_none());
        assert!(pending.has_value_consumer(&positional));
        assert!(pending.settled_argument(positional).is_none());
        assert_eq!(
            pending.receiving_type(&positional).unwrap().span,
            first_span
        );
        assert!(!pending.has_value_consumer(&guard));
        assert_eq!(pending.loose_target_at(1), Some(guard));
        let selected = pending.settled_argument(fixed_key).unwrap();
        assert!(selected.consumes_value());
        assert_eq!(selected.output(), fixed);
        assert_eq!(
            pending.settled_argument(text_key).unwrap().output(),
            ConstructionOutput::Text
        );
    }
    let schema = collect_tir_slot_layout_from_root(&store, root, ordered)
        .unwrap()
        .schema;
    for (key, output) in [
        (positional, ordered),
        (guard, ordered),
        (fixed_key, fixed),
        (text_key, ConstructionOutput::Text),
    ] {
        assert_eq!(schema.receiving_type(&key).unwrap().output, output);
    }
    assert!(schema.has_value_consumer(&positional));
    assert!(!schema.has_value_consumer(&guard));
    assert!(schema.conflict().is_none());

    let mut b = TemplateIrBuilder::new(&mut store);
    let slot = b.push_slot_node(positional, later_span);
    let template = finish_string_template(&mut b, slot);
    let child = b.push_child_template_node(template, None);
    let conflicted = b.push_sequence_node(vec![root, child], None);
    let conflict = collect_tir_slot_layout_from_root(&store, conflicted, ordered)
        .unwrap()
        .schema
        .conflict()
        .unwrap();
    assert_eq!(conflict.earlier.output, ordered);
    assert_eq!(conflict.later.output, ConstructionOutput::Text);
    assert_eq!(conflict.earlier.span, first_span);
    assert_eq!(conflict.later.span, later_span);
}

#[test]
fn value_consumers_set_the_contract_regardless_of_guard_output_or_order() {
    use crate::compiler_frontend::datatypes::ids::builtin_type_ids;

    let key = SlotKey::Default;
    let fixed = ConstructionOutput::FixedText(builtin_type_ids::STRING);
    let text = ConstructionOutput::Text;
    let mut guards = super::super::TirSlotSchema::default();
    guards.record_key(&key, text, None, false);
    guards.record_key(&key, fixed, None, false);
    assert!(guards.conflict().is_some());
    guards.record_key(&key, fixed, None, true);
    assert!(guards.conflict().is_none());
    assert_eq!(guards.receiving_type(&key).unwrap().output, fixed);

    let mut slot_first = super::super::TirSlotSchema::default();
    slot_first.record_key(&key, fixed, None, true);
    slot_first.record_key(&key, text, None, false);
    assert!(slot_first.conflict().is_none());
    assert_eq!(slot_first.receiving_type(&key).unwrap().output, fixed);
}

#[test]
fn layout_guard_ancestry_tracks_live_consumers() {
    let mut string_table = StringTable::new();
    let outer = SlotKey::Named(string_table.intern("outer"));
    let inner = SlotKey::Named(string_table.intern("inner"));
    let branch_a = SlotKey::Named(string_table.intern("branch_a"));
    let branch_b = SlotKey::Named(string_table.intern("branch_b"));
    let nested_key = SlotKey::Named(string_table.intern("nested_key"));
    let outer_key = SlotKey::Named(string_table.intern("outer_key"));
    let either_key = SlotKey::Named(string_table.intern("either_key"));
    let mixed_key = SlotKey::Named(string_table.intern("mixed_key"));
    let unconditional_key = SlotKey::Named(string_table.intern("unconditional_key"));
    let guard_only = SlotKey::Named(string_table.intern("guard_only"));
    let same_guard_key = SlotKey::Named(string_table.intern("same_guard_key"));
    let child_key = SlotKey::Named(string_table.intern("child_key"));
    let unconsumed = SlotKey::Named(string_table.intern("unconsumed"));

    let mut store = TemplateIrStore::new();
    let mut builder = TemplateIrBuilder::new(&mut store);
    let empty = builder.push_sequence_node(Vec::new(), None);
    let guard_only_node = builder.push_supplied_guard_node(guard_only, empty, None);

    let nested_slot = builder.push_slot_node(nested_key, None);
    let inner_guard = builder.push_supplied_guard_node(inner, nested_slot, None);
    let outer_slot = builder.push_slot_node(outer_key, None);
    let same_guard_slot = builder.push_slot_node(same_guard_key, None);
    let repeated_outer_guard = builder.push_supplied_guard_node(outer, same_guard_slot, None);
    let outer_body =
        builder.push_sequence_node(vec![inner_guard, outer_slot, repeated_outer_guard], None);
    let outer_guard = builder.push_supplied_guard_node(outer, outer_body, None);

    let either_a_slot = builder.push_slot_node(either_key, None);
    let either_a_guard = builder.push_supplied_guard_node(branch_a, either_a_slot, None);
    let either_b_slot = builder.push_slot_node(either_key, None);
    let either_b_guard = builder.push_supplied_guard_node(branch_b, either_b_slot, None);

    let mixed_guarded_slot = builder.push_slot_node(mixed_key, None);
    let mixed_guard = builder.push_supplied_guard_node(outer, mixed_guarded_slot, None);
    let mixed_slot = builder.push_slot_node(mixed_key, None);
    let unconditional_slot = builder.push_slot_node(unconditional_key, None);

    let child_slot = builder.push_slot_node(child_key, None);
    let child_template = finish_string_template(&mut builder, child_slot);
    let child_node = builder.push_child_template_node(child_template, None);
    let child_guard = builder.push_supplied_guard_node(outer, child_node, None);

    let root = builder.push_sequence_node(
        vec![
            guard_only_node,
            outer_guard,
            either_a_guard,
            either_b_guard,
            mixed_guard,
            mixed_slot,
            unconditional_slot,
            child_guard,
        ],
        None,
    );
    let template = finish_string_template(&mut builder, root);
    let schema = collect_tir_slot_layout(&store, template).unwrap().schema;

    assert!(schema.has_guarded_consumers());
    assert!(schema.has_value_consumer(&nested_key));
    assert!(schema.has_value_consumer(&child_key));
    assert!(!schema.has_value_consumer(&guard_only));
    assert!(schema.receiving_type(&guard_only).is_some());
    assert!(!schema.replays_slot(unconsumed, |_| true));
    assert!(!schema.replays_slot(guard_only, |_| true));
    assert!(schema.replays_slot(unconditional_key, |_| false));
    assert!(schema.replays_slot(mixed_key, |_| false));
    assert!(!schema.replays_slot(nested_key, |_| false));
    assert!(!schema.replays_slot(nested_key, |key| key == outer));
    assert!(schema.replays_slot(nested_key, |key| key == outer || key == inner));
    assert!(schema.replays_slot(outer_key, |key| key == outer));
    assert!(!schema.replays_slot(outer_key, |_| false));
    assert!(!schema.replays_slot(outer_key, |key| key == inner));
    assert!(schema.replays_slot(same_guard_key, |key| key == outer));
    assert!(!schema.replays_slot(same_guard_key, |_| false));
    assert!(!schema.replays_slot(either_key, |_| false));
    assert!(schema.replays_slot(either_key, |key| key == branch_a));
    assert!(schema.replays_slot(either_key, |key| key == branch_b));
    assert!(!schema.replays_slot(either_key, |key| key == outer));
    assert!(schema.replays_slot(child_key, |key| key == outer));
    assert!(!schema.replays_slot(child_key, |_| false));

    let pending: super::super::TirSlotSchema<Option<ConstructionOutput>> = collect_intake_schema(
        &store,
        [IntakeRootEntry {
            root: IntakeRoot::Node(root),
            target: None,
        }],
    )
    .unwrap();
    assert!(pending.has_guarded_consumers());
    assert!(pending.has_value_consumer(&nested_key));
    assert!(!pending.has_value_consumer(&guard_only));
    assert!(!pending.replays_slot(nested_key, |_| false));
    assert!(pending.replays_slot(nested_key, |key| key == outer || key == inner));
    assert!(pending.replays_slot(unconditional_key, |_| false));
    assert!(!pending.replays_slot(guard_only, |_| true));
    assert!(pending.replays_slot(child_key, |key| key == outer));
    assert!(pending.settled_argument(nested_key).is_none());
}

#[test]
fn layout_without_guarded_value_consumers_reports_no_guarded_consumers() {
    let mut string_table = StringTable::new();
    let flag = SlotKey::Named(string_table.intern("flag"));
    let plain = SlotKey::Named(string_table.intern("plain"));

    let mut store = TemplateIrStore::new();
    let mut builder = TemplateIrBuilder::new(&mut store);
    let empty = builder.push_sequence_node(Vec::new(), None);
    let guard = builder.push_supplied_guard_node(flag, empty, None);
    let slot = builder.push_slot_node(plain, None);
    let root = builder.push_sequence_node(vec![guard, slot], None);
    let template = finish_string_template(&mut builder, root);
    let schema = collect_tir_slot_layout(&store, template).unwrap().schema;

    assert!(!schema.has_guarded_consumers());
    assert!(!schema.has_value_consumer(&flag));
    assert!(!schema.replays_slot(flag, |_| true));
    assert!(schema.replays_slot(plain, |_| false));
}

#[test]
fn pending_intake_guard_markers_track_ancestry_without_synthesizing_slots() {
    use crate::compiler_frontend::source::{LocalSpan, SourceId, SourceSpan};

    let mut string_table = StringTable::new();
    let outer = SlotKey::Named(string_table.intern("outer"));
    let inner = SlotKey::Named(string_table.intern("inner"));
    let key = SlotKey::Named(string_table.intern("key"));
    let after_key = SlotKey::Named(string_table.intern("after_key"));
    let slot_span = Some(SourceSpan::new(
        SourceId::from_index(1),
        LocalSpan::exact_inline(10, 4).unwrap(),
    ));

    let mut store = TemplateIrStore::new();
    let mut builder = TemplateIrBuilder::new(&mut store);
    let slot = builder.push_slot_node(key, slot_span);
    let after_slot = builder.push_slot_node(after_key, None);

    let schema: super::super::TirSlotSchema<Option<ConstructionOutput>> = collect_intake_schema(
        &store,
        [
            IntakeRootEntry {
                root: IntakeRoot::EnterGuard(outer),
                target: None,
            },
            IntakeRootEntry {
                root: IntakeRoot::EnterGuard(inner),
                target: None,
            },
            IntakeRootEntry {
                root: IntakeRoot::Node(slot),
                target: None,
            },
            IntakeRootEntry {
                root: IntakeRoot::LeaveGuard,
                target: None,
            },
            IntakeRootEntry {
                root: IntakeRoot::Node(after_slot),
                target: None,
            },
            IntakeRootEntry {
                root: IntakeRoot::LeaveGuard,
                target: None,
            },
        ],
    )
    .unwrap();

    assert!(schema.has_guarded_consumers());
    assert!(schema.has_value_consumer(&key));
    assert!(schema.receiving_type(&key).is_some());
    assert_eq!(schema.receiving_type(&key).unwrap().span, slot_span);
    assert!(schema.settled_argument(key).is_none());
    assert!(
        schema.receiving_type(&outer).is_none() && schema.receiving_type(&inner).is_none(),
        "guard markers must not synthesize guard slot declarations"
    );
    assert!(!schema.replays_slot(key, |_| false));
    assert!(!schema.replays_slot(key, |key| key == outer));
    assert!(schema.replays_slot(key, |key| key == outer || key == inner));
    assert!(!schema.replays_slot(key, |key| key == inner));
    assert!(schema.replays_slot(after_key, |key| key == outer));
    assert!(!schema.replays_slot(after_key, |_| false));
    assert!(!schema.replays_slot(after_key, |key| key == inner));
}

fn layout_test_span(source: usize, start: u32, length: u32) -> SourceSpan {
    SourceSpan::new(
        SourceId::from_index(source),
        LocalSpan::exact_inline(start, length).unwrap(),
    )
}

#[test]
fn restore_receiver_keeps_guard_ancestry_and_drops_guard_conflicts() {
    let mut string_table = StringTable::new();
    let tone = SlotKey::Named(string_table.intern("tone"));
    let outer = SlotKey::Named(string_table.intern("outer"));
    let fresh = SlotKey::Named(string_table.intern("fresh"));

    let mut store = TemplateIrStore::new();
    let owner = store.site_owners().register(&FrozenIdentityHandle::new());
    let restored = ConstructionOutput::FixedText(builtin_type_ids::STRING);
    let new_span = layout_test_span(1, 30, 4);
    let site = TemplateSite {
        span: Some(new_span),
        owner: Some(owner),
    };
    let template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let slot = builder.push_slot_node(tone, None);
        let guard = builder.push_supplied_guard_node(outer, slot, None);
        let root = builder.push_sequence_node(vec![guard], None);
        finish_string_template(&mut builder, root)
    };
    let mut schema = collect_tir_slot_layout(&store, template).unwrap().schema;
    assert!(schema.has_guarded_consumers());
    assert!(schema.replays_slot(tone, |key| key == outer));
    assert!(
        !schema.replays_slot(tone, |_| false),
        "a guarded receiver must not replay when its guard is absent"
    );

    let authored_condition = schema.receiver_replay_condition(&tone);
    schema.restore_receiver(
        &tone,
        TirSlotReceivingType::new(restored, site, true),
        authored_condition.as_deref(),
    );
    let receiving = schema.receiving_type(&tone).unwrap();
    assert_eq!(receiving.output, restored);
    assert_eq!(receiving.site().span, Some(new_span));
    assert_eq!(receiving.site().owner, Some(owner));
    assert!(schema.has_value_consumer(&tone));
    assert!(
        schema.replays_slot(tone, |key| key == outer),
        "restoring a receiver keeps its published guard ancestry"
    );
    assert!(
        !schema.replays_slot(tone, |_| false),
        "restoring a receiver keeps its guard from replaying when absent"
    );
    assert!(schema.has_guarded_consumers());

    schema.restore_receiver(
        &fresh,
        TirSlotReceivingType::new(
            ConstructionOutput::Text,
            TemplateSite {
                span: None,
                owner: None,
            },
            true,
        ),
        None,
    );
    assert!(schema.has_any_slots());
    assert!(schema.has_value_consumer(&fresh));
    assert!(schema.receiving_type(&fresh).is_some());

    let mut conflicted = TirSlotSchema::<ConstructionOutput>::default();
    conflicted.record_receiver(
        &tone,
        TirSlotReceivingType::new(
            ConstructionOutput::Text,
            TemplateSite {
                span: Some(layout_test_span(1, 0, 4)),
                owner: None,
            },
            false,
        ),
    );
    conflicted.record_receiver(
        &tone,
        TirSlotReceivingType::new(
            restored,
            TemplateSite {
                span: Some(layout_test_span(1, 10, 4)),
                owner: None,
            },
            false,
        ),
    );
    assert!(conflicted.conflict().is_some());
    conflicted.restore_receiver(&tone, TirSlotReceivingType::new(restored, site, true), None);
    assert!(
        conflicted.conflict().is_none(),
        "restoring a value consumer drops the guard conflict recorded for its key"
    );
    assert!(conflicted.has_value_consumer(&tone));
    let receiving = conflicted.receiving_type(&tone).unwrap();
    assert_eq!(receiving.output, restored);
    assert_eq!(receiving.site().span, Some(new_span));
    assert_eq!(receiving.site().owner, Some(owner));
}
