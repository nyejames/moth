//! Slot-layout walk invariants.
//!
//! Schema keys, placeholder occurrence order, loose-fill target and structural
//! `has_slots` come from one cycle-guarded walk. Missing authority and cycles
//! are `InfrastructureFailure`.

use std::rc::Rc;

use super::super::construction_output::ConstructionOutput;
use super::super::ids::{TemplateIrId, TemplateIrNodeId};
use super::super::node::{TemplateIr, TemplateIrNode, TemplateIrNodeKind, TirSlotPlaceholder};
use super::super::overlays::{
    TemplateViewContext, TirWrapperApplicationMode, TirWrapperContext, TirWrapperContextOverlay,
};
use super::super::refs::{
    TemplateTirChildReference, TemplateTirReference, TemplateWrapperReference,
};
use super::super::slot_layout::{
    IntakeRoot, IntakeRootEntry, TemplateSite, TirSlotSchema, collect_intake_schema,
    collect_tir_slot_layout, collect_tir_slot_layout_from_root,
    collect_tir_slot_layout_with_context, collect_tir_slot_schema_with_context,
};
use super::super::slot_plan::{TemplateSlotPlan, TemplateSlotSitePlan};
use super::super::store::{MalformedTirStore, TemplateIrStore};
use super::super::summary::TemplateIrSummary;
use super::super::view::TemplateTirPhase;
use super::builder::TemplateIrBuilder;
use crate::compiler_frontend::ast::templates::template::{SlotKey, Style, TemplateType};
use crate::compiler_frontend::ast::templates::template_slots::RuntimeSlotSiteId;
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
    let occurrence_id = store.next_child_template_occurrence_id();
    let child_node = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::ChildTemplate {
            reference,
            occurrence_id,
        },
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
    let occurrence_id = store.next_child_template_occurrence_id();
    let child_node = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::ChildTemplate {
            reference,
            occurrence_id,
        },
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
    let occurrence_id = store.next_child_template_occurrence_id();
    let cycle_node = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::ChildTemplate {
            reference,
            occurrence_id,
        },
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
    assert_eq!(
        layout.schema.loose_fill_target_key(),
        Some(SlotKey::Default)
    );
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
    assert_eq!(fixed.schema.loose_fill_target_key(), Some(SlotKey::Default));
    let [remaining] = fixed.placeholders.as_slice() else {
        panic!("the parent must have only its own default slot");
    };
    assert_eq!(remaining.key, SlotKey::Default);
}

#[test]
fn layout_includes_named_inherited_wrapper_slots_from_exact_contexts() {
    let mut store = TemplateIrStore::new();
    let mut string_table = StringTable::new();
    let row_style = string_table.intern("row_style");
    let deep_style = string_table.intern("deep_style");

    fn empty_template(store: &mut TemplateIrStore) -> TemplateIrId {
        let root = store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Sequence { children: vec![] },
            None,
        ));
        store.push_template(TemplateIr::new(
            root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::empty(),
            None,
        ))
    }

    // A wrapper nested inside another wrapper's fixed-child overlay. Its named
    // occurrence must remain addressable through the outermost reference.
    let deep_fixed_template = empty_template(&mut store);
    let deep_named_template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let named = builder.push_slot_node(SlotKey::Named(deep_style), None);
        finish_string_template(&mut builder, named)
    };
    let deep_wrapper_set = store.push_or_reuse_wrapper_set(&[TemplateWrapperReference::new(
        deep_named_template,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )]);
    let deep_occurrence = store.next_child_template_occurrence_id();
    let deep_overlay = store
        .allocate_wrapper_context_overlay(TirWrapperContextOverlay {
            contexts: vec![(
                deep_occurrence,
                TirWrapperContext {
                    inherited_wrapper_set: Some(deep_wrapper_set),
                    skip_parent_child_wrappers: false,
                    application_mode: TirWrapperApplicationMode::IfChildEmits,
                },
            )],
        })
        .expect("deep wrapper-context overlay allocation");
    let deep_context = TemplateViewContext {
        wrapper_context: Some(deep_overlay),
        ..TemplateViewContext::default()
    };
    let deep_fixed_child = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::ChildTemplate {
            reference: TemplateTirChildReference::new(
                deep_fixed_template,
                TemplateTirPhase::Composed,
                deep_context,
            ),
            occurrence_id: deep_occurrence,
        },
        None,
    ));

    // The inherited wrapper declares a named target plus default and positional
    // targets. Only the named target is addressable through the inheritance.
    let decorate_template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let named = builder.push_slot_node(SlotKey::Named(row_style), None);
        let default = builder.push_slot_node(SlotKey::Default, None);
        let positional = builder.push_slot_node(SlotKey::Positional(0), None);
        let root =
            builder.push_sequence_node(vec![named, default, positional, deep_fixed_child], None);
        finish_string_template(&mut builder, root)
    };
    let inherited_wrapper_set = store.push_or_reuse_wrapper_set(&[TemplateWrapperReference::new(
        decorate_template,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )]);

    let prefix_fixed_template = empty_template(&mut store);
    let top_occurrence = store.next_child_template_occurrence_id();
    let top_overlay = store
        .allocate_wrapper_context_overlay(TirWrapperContextOverlay {
            contexts: vec![(
                top_occurrence,
                TirWrapperContext {
                    inherited_wrapper_set: Some(inherited_wrapper_set),
                    skip_parent_child_wrappers: false,
                    application_mode: TirWrapperApplicationMode::Always,
                },
            )],
        })
        .expect("top wrapper-context overlay allocation");
    let top_context = TemplateViewContext {
        wrapper_context: Some(top_overlay),
        ..TemplateViewContext::default()
    };
    let prefix_root = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::ChildTemplate {
            reference: TemplateTirChildReference::new(
                prefix_fixed_template,
                TemplateTirPhase::Composed,
                TemplateViewContext::default(),
            ),
            occurrence_id: top_occurrence,
        },
        None,
    ));
    let prefix_template = store.push_template(TemplateIr::new(
        prefix_root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::empty(),
        None,
    ));

    let layout = collect_tir_slot_layout_with_context(&store, prefix_template, top_context)
        .expect("context-aware layout should resolve");
    assert!(layout.schema.named_slots.contains(&row_style));
    assert!(
        layout.schema.named_slots.contains(&deep_style),
        "nested fixed-child wrapper contexts must contribute their named targets"
    );
    let schema_only = collect_tir_slot_schema_with_context(&store, prefix_template, top_context)
        .expect("the schema-only walk must see named targets behind fixed children");
    assert!(schema_only.named_slots.contains(&row_style));
    assert!(schema_only.named_slots.contains(&deep_style));
    assert_eq!(schema_only.loose_fill_target_key(), None);
    assert!(
        !layout.schema.has_default_slot,
        "an inherited wrapper's default slot stays owned by the fixed child"
    );
    assert!(
        layout.schema.positional_slots.is_empty(),
        "an inherited wrapper's positional slots stay owned by the fixed child"
    );
    assert!(
        layout.placeholders.is_empty(),
        "inherited named occurrences are not structural placeholders"
    );

    let without_context = collect_tir_slot_layout(&store, prefix_template)
        .expect("template-only layout should resolve");
    assert!(
        without_context.schema.named_slots.is_empty(),
        "template-only layout must not invent inherited context targets"
    );

    let occurrence_id = store.next_child_template_occurrence_id();
    let nested_reference = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::ChildTemplate {
            reference: TemplateTirChildReference::new(
                prefix_template,
                TemplateTirPhase::Composed,
                top_context,
            ),
            occurrence_id,
        },
        None,
    ));
    let nested_layout =
        collect_tir_slot_layout_from_root(&store, nested_reference, ConstructionOutput::Text)
            .expect("nested reference layout should resolve");
    assert!(
        nested_layout.schema.named_slots.contains(&row_style)
            && nested_layout.schema.named_slots.contains(&deep_style),
        "a child reference's exact context must contribute the same named targets"
    );
    assert_eq!(
        store
            .wrapper_context_overlay(top_overlay)
            .expect("top overlay must remain present")
            .contexts[0]
            .1
            .inherited_wrapper_set,
        Some(inherited_wrapper_set),
        "layout collection must not rewrite the reference context"
    );
    let preserved_deep_context = &store
        .wrapper_context_overlay(deep_overlay)
        .expect("nested overlay must remain present")
        .contexts[0]
        .1;
    assert!(
        !preserved_deep_context.skip_parent_child_wrappers
            && preserved_deep_context.application_mode == TirWrapperApplicationMode::IfChildEmits,
        "layout collection must preserve nested context flags and application mode"
    );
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
fn layout_replays_named_slots_after_a_guarded_wrapper_reference() {
    let mut string_table = StringTable::new();
    let row_key = SlotKey::Named(string_table.intern("row"));
    let deep_key = SlotKey::Named(string_table.intern("deep"));
    let inner = SlotKey::Named(string_table.intern("inner"));
    let outer = SlotKey::Named(string_table.intern("outer"));

    let mut store = TemplateIrStore::new();
    // The wrapper's guarded self-reference also checks that overlapping wrapper
    // references stop at the active visit instead of recursing.
    let wrapper_template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let row = builder.push_slot_node(row_key, None);
        let deep = builder.push_slot_node(deep_key, None);
        let self_child = builder.push_child_template_node_with_reference(
            TemplateTirChildReference::new(
                TemplateIrId::new(0),
                TemplateTirPhase::Composed,
                TemplateViewContext::default(),
            ),
            None,
        );
        let body = builder.push_sequence_node(vec![deep, self_child], None);
        let inner_guard = builder.push_supplied_guard_node(inner, body, None);
        let root = builder.push_sequence_node(vec![row, inner_guard], None);
        finish_string_template(&mut builder, root)
    };
    assert_eq!(wrapper_template, TemplateIrId::new(0));

    let wrapper_set = store.push_or_reuse_wrapper_set(&[TemplateWrapperReference::new(
        wrapper_template,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )]);
    let [guarded_placeholder, unguarded_placeholder] = std::array::from_fn(|_| {
        let occurrence_id = store.next_slot_occurrence_id();
        let placeholder = TirSlotPlaceholder::with_wrapper_sets(
            SlotKey::Default,
            occurrence_id,
            None,
            None,
            Some(wrapper_set),
            false,
        );
        store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Slot { placeholder },
            None,
        ))
    });
    let template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let guarded = builder.push_supplied_guard_node(outer, guarded_placeholder, None);
        let root = builder.push_sequence_node(vec![guarded, unguarded_placeholder], None);
        finish_string_template(&mut builder, root)
    };
    let schema = collect_tir_slot_layout(&store, template).unwrap().schema;

    assert!(schema.has_guarded_consumers());
    assert!(schema.has_value_consumer(&row_key));
    assert!(schema.has_value_consumer(&deep_key));
    assert!(
        schema.replays_slot(row_key, |_| false),
        "the later unguarded wrapper occurrence must not be suppressed by the guarded visit"
    );
    assert!(!schema.replays_slot(deep_key, |_| false));
    assert!(!schema.replays_slot(deep_key, |key| key == outer));
    assert!(
        schema.replays_slot(deep_key, |key| key == inner),
        "the unguarded wrapper occurrence replays its inner guard without the outer guard"
    );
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
    schema.restore_receiver(&tone, restored, true, authored_condition.as_deref(), site);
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
        ConstructionOutput::Text,
        true,
        None,
        TemplateSite {
            span: None,
            owner: None,
        },
    );
    assert!(schema.has_any_slots());
    assert!(schema.has_value_consumer(&fresh));
    assert!(schema.receiving_type(&fresh).is_some());

    let mut conflicted = TirSlotSchema::<ConstructionOutput>::default();
    conflicted.record_key_at(
        &tone,
        ConstructionOutput::Text,
        TemplateSite {
            span: Some(layout_test_span(1, 0, 4)),
            owner: None,
        },
        false,
    );
    conflicted.record_key_at(
        &tone,
        restored,
        TemplateSite {
            span: Some(layout_test_span(1, 10, 4)),
            owner: None,
        },
        false,
    );
    assert!(conflicted.conflict().is_some());
    conflicted.restore_receiver(&tone, restored, true, None, site);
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

#[test]
fn harvested_named_slots_keep_the_wrapper_receiver_site() {
    let mut string_table = StringTable::new();
    let tone = SlotKey::Named(string_table.intern("tone"));
    let donor_declaration = Some(layout_test_span(2, 0, 4));
    let donor_receiver = Some(layout_test_span(2, 10, 4));
    let consumer_reference = Some(layout_test_span(1, 30, 4));
    let owner_handle = FrozenIdentityHandle::new();

    let mut store = TemplateIrStore::new();
    let owner = store.site_owners().register(&owner_handle);
    let wrapper_template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let slot = builder.push_slot_node(tone, consumer_reference);
        finish_string_template(&mut builder, slot)
    };
    store
        .template_mut(wrapper_template)
        .expect("wrapper template exists")
        .declaration_site = Some(TemplateSite {
        span: donor_declaration,
        owner: Some(owner),
    });
    let mut completed = TirSlotSchema::default();
    completed.record_key_at(
        &tone,
        ConstructionOutput::Text,
        TemplateSite {
            span: donor_receiver,
            owner: Some(owner),
        },
        true,
    );
    store.remember_completed_slot_schema(
        TemplateTirReference {
            root: wrapper_template,
            phase: TemplateTirPhase::Composed,
            context: TemplateViewContext::default(),
        },
        Rc::new(completed),
    );
    let wrapper_set = store.push_or_reuse_wrapper_set(&[TemplateWrapperReference::new(
        wrapper_template,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )]);
    let placeholder = TirSlotPlaceholder::with_wrapper_sets(
        SlotKey::Default,
        store.next_slot_occurrence_id(),
        None,
        None,
        Some(wrapper_set),
        false,
    );
    let consumer_root = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Slot { placeholder },
        None,
    ));
    let consumer = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        finish_string_template(&mut builder, consumer_root)
    };
    let schema = collect_tir_slot_layout(&store, consumer).unwrap().schema;
    let harvested = schema
        .receiving_type(&tone)
        .expect("the wrapper's named slot is harvested");
    assert_eq!(
        harvested.site().span,
        donor_receiver,
        "an imported named slot must label its donor receiver, never the consumer reference"
    );
    let harvested_owner = harvested
        .site()
        .owner
        .expect("the harvested named slot keeps its donor owner");
    assert_eq!(store.site_owners().handle(harvested_owner), owner_handle);
}

#[test]
fn harvested_wrapper_merges_completed_named_receiver_contracts() {
    let mut string_table = StringTable::new();
    let flag = SlotKey::Named(string_table.intern("flag"));
    let hidden = SlotKey::Named(string_table.intern("hidden"));
    let tone = SlotKey::Named(string_table.intern("tone"));
    let donor_flag = Some(layout_test_span(2, 0, 4));
    let donor_hidden = Some(layout_test_span(2, 10, 4));
    let donor_tone = Some(layout_test_span(2, 20, 4));
    let local_tone = Some(layout_test_span(1, 5, 4));
    let owner_handle = FrozenIdentityHandle::new();

    let mut store = TemplateIrStore::new();
    let owner = store.site_owners().register(&owner_handle);
    let wrapper_template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let empty = builder.push_sequence_node(Vec::new(), None);
        let guard = builder.push_supplied_guard_node(flag, empty, None);
        let root = builder.push_sequence_node(vec![guard], None);
        finish_string_template(&mut builder, root)
    };
    let mut completed = TirSlotSchema::default();
    completed.record_key_at(
        &flag,
        ConstructionOutput::Text,
        TemplateSite {
            span: donor_flag,
            owner: Some(owner),
        },
        true,
    );
    completed.record_key_at(
        &hidden,
        ConstructionOutput::Text,
        TemplateSite {
            span: donor_hidden,
            owner: Some(owner),
        },
        true,
    );
    completed.record_key_at(
        &tone,
        ConstructionOutput::FixedText(builtin_type_ids::STRING),
        TemplateSite {
            span: donor_tone,
            owner: Some(owner),
        },
        true,
    );
    store.remember_completed_slot_schema(
        TemplateTirReference {
            root: wrapper_template,
            phase: TemplateTirPhase::Composed,
            context: TemplateViewContext::default(),
        },
        Rc::new(completed),
    );
    let wrapper_set = store.push_or_reuse_wrapper_set(&[TemplateWrapperReference::new(
        wrapper_template,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )]);
    let local_tone_slot = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.push_slot_node(tone, local_tone)
    };
    let placeholder = TirSlotPlaceholder::with_wrapper_sets(
        SlotKey::Default,
        store.next_slot_occurrence_id(),
        None,
        None,
        Some(wrapper_set),
        false,
    );
    let consumer_root = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let placeholder_slot = builder.push_tir_slot_placeholder_node(placeholder, None);
        builder.push_sequence_node(vec![local_tone_slot, placeholder_slot], None)
    };
    let consumer = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        finish_string_template(&mut builder, consumer_root)
    };
    let schema = collect_tir_slot_layout(&store, consumer).unwrap().schema;

    let harvested_flag = schema
        .receiving_type(&flag)
        .expect("the guard-only node is harvested");
    assert!(
        harvested_flag.consumes_value(),
        "a published receiver stays a value consumer even when the rebuilt tree kept only its guard"
    );
    assert_eq!(harvested_flag.output, ConstructionOutput::Text);
    assert_eq!(harvested_flag.site().span, donor_flag);
    assert_eq!(harvested_flag.site().owner, Some(owner));
    assert!(schema.replays_slot(flag, |_| false));

    let harvested_hidden = schema
        .receiving_type(&hidden)
        .expect("a receiver selected away entirely is still harvested");
    assert!(harvested_hidden.consumes_value());
    assert_eq!(harvested_hidden.output, ConstructionOutput::Text);
    assert_eq!(harvested_hidden.site().span, donor_hidden);
    assert_eq!(harvested_hidden.site().owner, Some(owner));

    let conflict = schema
        .conflict()
        .expect("a completed receiver contract still conflicts with an enclosing occurrence");
    assert_eq!(conflict.earlier.output, ConstructionOutput::Text);
    assert_eq!(conflict.earlier.span, local_tone);
    assert_eq!(
        conflict.later.output,
        ConstructionOutput::FixedText(builtin_type_ids::STRING)
    );
    assert_eq!(conflict.later.span, donor_tone);
    assert_eq!(conflict.later.site().owner, Some(owner));
}

#[test]
fn harvested_named_slots_inside_an_inherited_guard_child_keep_the_wrapper_receiver_site() {
    let mut string_table = StringTable::new();
    let show = SlotKey::Named(string_table.intern("show"));
    let data = SlotKey::Named(string_table.intern("data"));
    let donor_declaration = Some(layout_test_span(2, 0, 4));
    let donor_receiver = Some(layout_test_span(2, 10, 4));
    let consumer_reference = Some(layout_test_span(1, 30, 4));
    let owner_handle = FrozenIdentityHandle::new();

    let mut store = TemplateIrStore::new();
    let owner = store.site_owners().register(&owner_handle);
    let wrapper_template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let data_slot = builder.push_slot_node(data, consumer_reference);
        let guard_child_template = finish_string_template(&mut builder, data_slot);
        let mut edge = TemplateIrNode::new(
            TemplateIrNodeKind::ChildTemplate {
                reference: TemplateTirChildReference::new(
                    guard_child_template,
                    TemplateTirPhase::Finalized,
                    TemplateViewContext::default(),
                ),
                occurrence_id: builder.store.next_child_template_occurrence_id(),
            },
            consumer_reference,
        );
        edge.inherits_slot_contract = true;
        let guard_edge = builder.store.push_node(edge);
        let guard = builder.push_supplied_guard_node(show, guard_edge, None);
        let root = builder.push_sequence_node(vec![guard], None);
        finish_string_template(&mut builder, root)
    };
    store
        .template_mut(wrapper_template)
        .expect("wrapper template exists")
        .declaration_site = Some(TemplateSite {
        span: donor_declaration,
        owner: Some(owner),
    });
    let mut completed = TirSlotSchema::default();
    completed.record_key_at(
        &show,
        ConstructionOutput::Text,
        TemplateSite {
            span: donor_declaration,
            owner: Some(owner),
        },
        false,
    );
    completed.restore_receiver(
        &data,
        ConstructionOutput::Text,
        true,
        Some(&[vec![show]]),
        TemplateSite {
            span: donor_receiver,
            owner: Some(owner),
        },
    );
    store.remember_completed_slot_schema(
        TemplateTirReference {
            root: wrapper_template,
            phase: TemplateTirPhase::Composed,
            context: TemplateViewContext::default(),
        },
        Rc::new(completed),
    );
    let wrapper_set = store.push_or_reuse_wrapper_set(&[TemplateWrapperReference::new(
        wrapper_template,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )]);
    let placeholder = TirSlotPlaceholder::with_wrapper_sets(
        SlotKey::Default,
        store.next_slot_occurrence_id(),
        None,
        None,
        Some(wrapper_set),
        false,
    );
    let consumer_root = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.push_tir_slot_placeholder_node(placeholder, None)
    };
    let consumer = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        finish_string_template(&mut builder, consumer_root)
    };
    let schema = collect_tir_slot_layout(&store, consumer).unwrap().schema;

    let harvested_data = schema
        .receiving_type(&data)
        .expect("the guard child's named slot is harvested");
    assert!(harvested_data.consumes_value());
    assert_eq!(
        harvested_data.site().span,
        donor_receiver,
        "an inherited-contract guard child keeps its wrapper's donor receiver site"
    );
    assert_eq!(harvested_data.site().owner, Some(owner));
    assert!(
        !schema.replays_slot(data, |_| false),
        "the guard child's slot keeps the guard ancestry recorded from nodes"
    );
    assert!(schema.replays_slot(data, |key| key == show));
}

#[test]
fn harvested_wrapper_does_not_conflict_with_its_own_reconstructed_occurrence() {
    let mut string_table = StringTable::new();
    let tone = SlotKey::Named(string_table.intern("tone"));
    let donor_receiver = Some(layout_test_span(2, 10, 4));
    let consumer_reference = Some(layout_test_span(1, 30, 4));
    let owner_handle = FrozenIdentityHandle::new();

    let mut store = TemplateIrStore::new();
    let owner = store.site_owners().register(&owner_handle);
    let wrapper_template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let slot = builder.push_slot_node(tone, consumer_reference);
        finish_string_template(&mut builder, slot)
    };
    let mut completed = TirSlotSchema::default();
    completed.record_key_at(
        &tone,
        ConstructionOutput::FixedText(builtin_type_ids::STRING),
        TemplateSite {
            span: donor_receiver,
            owner: Some(owner),
        },
        true,
    );
    store.remember_completed_slot_schema(
        TemplateTirReference {
            root: wrapper_template,
            phase: TemplateTirPhase::Composed,
            context: TemplateViewContext::default(),
        },
        Rc::new(completed),
    );
    let wrapper_set = store.push_or_reuse_wrapper_set(&[TemplateWrapperReference::new(
        wrapper_template,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )]);
    let placeholder = TirSlotPlaceholder::with_wrapper_sets(
        SlotKey::Default,
        store.next_slot_occurrence_id(),
        None,
        None,
        Some(wrapper_set),
        false,
    );
    let consumer_root = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.push_tir_slot_placeholder_node(placeholder, None)
    };
    let consumer = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        finish_string_template(&mut builder, consumer_root)
    };
    let schema = collect_tir_slot_layout(&store, consumer).unwrap().schema;

    assert!(
        schema.conflict().is_none(),
        "a rebuilt wrapper's structural occurrence must not conflict with its own contract"
    );
    let harvested = schema
        .receiving_type(&tone)
        .expect("the wrapper's named slot is harvested");
    assert_eq!(
        harvested.output,
        ConstructionOutput::FixedText(builtin_type_ids::STRING),
        "the completed receiver contract owns the wrapper's output"
    );
    assert_eq!(harvested.site().span, donor_receiver);
    assert_eq!(harvested.site().owner, Some(owner));
}

#[test]
fn nested_rebuilt_wrapper_inherits_the_enclosing_receiver_site() {
    let mut string_table = StringTable::new();
    let tone = SlotKey::Named(string_table.intern("tone"));
    let task = SlotKey::Named(string_table.intern("task"));
    let donor_tone = Some(layout_test_span(2, 10, 4));
    let donor_task = Some(layout_test_span(2, 20, 4));
    let consumer_reference = Some(layout_test_span(1, 30, 4));
    let owner_handle = FrozenIdentityHandle::new();

    let mut store = TemplateIrStore::new();
    let owner = store.site_owners().register(&owner_handle);
    let inner_template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let slot = builder.push_slot_node(tone, consumer_reference);
        finish_string_template(&mut builder, slot)
    };
    let mut inner_completed = TirSlotSchema::default();
    inner_completed.record_key_at(
        &tone,
        ConstructionOutput::FixedText(builtin_type_ids::STRING),
        TemplateSite {
            span: None,
            owner: None,
        },
        true,
    );
    store.remember_completed_slot_schema(
        TemplateTirReference {
            root: inner_template,
            phase: TemplateTirPhase::Composed,
            context: TemplateViewContext::default(),
        },
        Rc::new(inner_completed),
    );
    let inner_set = store.push_or_reuse_wrapper_set(&[TemplateWrapperReference::new(
        inner_template,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )]);
    let outer_template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let task_slot = builder.push_slot_node(task, consumer_reference);
        let nested_placeholder = TirSlotPlaceholder::with_wrapper_sets(
            SlotKey::Default,
            builder.store.next_slot_occurrence_id(),
            None,
            None,
            Some(inner_set),
            false,
        );
        let nested = builder.push_tir_slot_placeholder_node(nested_placeholder, consumer_reference);
        let root = builder.push_sequence_node(vec![task_slot, nested], None);
        finish_string_template(&mut builder, root)
    };
    let mut outer_completed = TirSlotSchema::default();
    outer_completed.record_key_at(
        &task,
        ConstructionOutput::Text,
        TemplateSite {
            span: donor_task,
            owner: Some(owner),
        },
        true,
    );
    outer_completed.record_key_at(
        &tone,
        ConstructionOutput::FixedText(builtin_type_ids::STRING),
        TemplateSite {
            span: donor_tone,
            owner: Some(owner),
        },
        true,
    );
    store.remember_completed_slot_schema(
        TemplateTirReference {
            root: outer_template,
            phase: TemplateTirPhase::Composed,
            context: TemplateViewContext::default(),
        },
        Rc::new(outer_completed),
    );
    let outer_set = store.push_or_reuse_wrapper_set(&[TemplateWrapperReference::new(
        outer_template,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    )]);
    let placeholder = TirSlotPlaceholder::with_wrapper_sets(
        SlotKey::Default,
        store.next_slot_occurrence_id(),
        None,
        None,
        Some(outer_set),
        false,
    );
    let consumer_root = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.push_tir_slot_placeholder_node(placeholder, None)
    };
    let consumer = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        finish_string_template(&mut builder, consumer_root)
    };
    let schema = collect_tir_slot_layout(&store, consumer).unwrap().schema;

    assert!(
        schema.conflict().is_none(),
        "the nested rebuilt wrapper agrees with the enclosing contract"
    );
    let harvested_tone = schema
        .receiving_type(&tone)
        .expect("the nested wrapper's named slot is harvested");
    assert_eq!(
        harvested_tone.output,
        ConstructionOutput::FixedText(builtin_type_ids::STRING)
    );
    assert_eq!(
        harvested_tone.site().span,
        donor_tone,
        "a nested wrapper rebuilt without its own site labels the enclosing donor receiver"
    );
    assert_eq!(harvested_tone.site().owner, Some(owner));
    let harvested_task = schema
        .receiving_type(&task)
        .expect("the enclosing wrapper's named slot is harvested");
    assert_eq!(harvested_task.site().span, donor_task);
}
