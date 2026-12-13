use super::super::ids::{TemplateIrId, TemplateIrNodeId, TemplateSlotPlanId};
use super::super::node::{TemplateIr, TemplateIrNode, TemplateIrNodeKind, TirSlotPlaceholder};
use super::super::overlays::{
    TemplateViewContext, TirSlotResolution, TirSlotResolutionOverlay, TirWrapperContext,
    TirWrapperContextOverlay,
};
use super::super::refs::{TemplateTirChildReference, TemplateWrapperReference};
use super::super::slot_plan::{
    TemplateSlotContributionSourcePlan, TemplateSlotPlan, TemplateSlotSitePlan,
    push_runtime_slot_contribution_source,
};
use super::super::store::{ControlFlowBodyKind, DerivedTemplateMetadata, TemplateIrStore};
use super::super::summary::TemplateIrSummary;
use super::super::tir_node_is_control_flow_root;
use super::super::view::TemplateTirPhase;
use super::builder::TemplateIrBuilder;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::templates::template::SlotKey;
use crate::compiler_frontend::ast::templates::template::{
    Style, TemplateSegmentOrigin, TemplateType,
};
use crate::compiler_frontend::ast::templates::template_control_flow::TemplateBranchSelector;
use crate::compiler_frontend::ast::templates::template_slots::{
    RuntimeSlotContributionSourceId, RuntimeSlotSiteId,
};
use crate::compiler_frontend::ast::templates::tir::copy_state::TirCopyState;
use crate::compiler_frontend::ast::templates::tir::ids::SlotOccurrenceId;
use crate::compiler_frontend::ast::templates::tir::slot_plan::convert_tir_tree_to_active_slot_plan;
use crate::compiler_frontend::ast::templates::tir::store::MalformedTirStore;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::value_mode::ValueMode;

fn build_finalized_tir_template(store: &mut TemplateIrStore) -> TemplateIrId {
    let mut builder = TemplateIrBuilder::new(store);
    let root = builder.push_sequence_node(vec![], None);
    builder.finish_template(
        root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    )
}

fn empty_sequence(store: &mut TemplateIrStore) -> TemplateIrNodeId {
    store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Sequence { children: vec![] },
        None,
    ))
}

fn runtime_slot_plan(render_root: TemplateIrNodeId) -> TemplateSlotPlan {
    TemplateSlotPlan {
        contribution_sources: vec![],
        slot_sites: vec![TemplateSlotSitePlan {
            output: crate::compiler_frontend::ast::templates::tir::ConstructionOutput::Text,
            site: RuntimeSlotSiteId(0),
            key: SlotKey::Default,
            render_root,
            span: None,
        }],
    }
}

fn bool_selector(
    expressions: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
) -> TemplateBranchSelector {
    TemplateBranchSelector::Bool(
        expressions
            .bool(const_values, true, None, ValueMode::ImmutableOwned)
            .expect("test bool should construct")
            .id(),
    )
}

#[test]
fn store_starts_empty() {
    let store = TemplateIrStore::new();
    assert_eq!(store.template_count(), 0);
    assert_eq!(store.node_count(), 0);
}

#[test]
fn push_returns_sequential_ids_per_collection() {
    let mut store = TemplateIrStore::new();
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();

    // Nodes allocate sequential TemplateIrNodeIds from their own index space.
    let node_a = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Text {
            text: string_table.intern("abc"),
            byte_len: 3,
            origin: TemplateSegmentOrigin::Body,
        },
        None,
    ));
    let node_b = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Sequence { children: vec![] },
        None,
    ));
    assert_eq!(node_a.index(), 0);
    assert_eq!(node_b.index(), 1);
    assert_eq!(store.node_count(), 2);

    // Templates allocate sequential TemplateIrIds from a separate index space.
    let template_a = store.push_template(TemplateIr::new(
        node_a,
        Style::default(),
        TemplateType::StringFunction,
        TemplateIrSummary::default(),
        None,
    ));
    let template_b = store.push_template(TemplateIr::new(
        node_a,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    ));
    assert_eq!(template_a.index(), 0);
    assert_eq!(template_b.index(), 1);
    assert_eq!(store.template_count(), 2);
}

#[test]
fn typed_retrieval_returns_stored_entry() {
    let mut store = TemplateIrStore::new();
    let mut string_table = StringTable::new();
    let _path_fork = PathInternerFork::empty();

    // Template: round-trips the root node id through get_template.
    let node_id = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Text {
            text: string_table.intern(""),
            byte_len: 0,
            origin: TemplateSegmentOrigin::Body,
        },
        None,
    ));
    let template_id = store.push_template(TemplateIr::new(
        node_id,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    ));
    let retrieved_template = store
        .get_template(template_id)
        .expect("template should exist");
    assert_eq!(retrieved_template.root, node_id);

    // Node: round-trips the exact node kind through get_node.
    let sequence_node_id = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Sequence { children: vec![] },
        None,
    ));
    let retrieved_node = store.get_node(sequence_node_id).expect("node should exist");
    assert!(matches!(
        retrieved_node.kind,
        TemplateIrNodeKind::Sequence { .. }
    ));

    // Wrapper set: round-trips effective wrapper refs through get_wrapper_set.
    let wrapper_root = build_finalized_tir_template(&mut store);
    let wrapper_set_id = store.push_wrapper_set(super::super::store::TemplateWrapperSet {
        wrappers: vec![TemplateWrapperReference::new(
            wrapper_root,
            TemplateTirPhase::Finalized,
            TemplateViewContext::default(),
        )],
    });
    let retrieved_wrapper_set = store
        .get_wrapper_set(wrapper_set_id)
        .expect("wrapper set should exist");
    assert_eq!(retrieved_wrapper_set.wrappers.len(), 1);
    assert_eq!(retrieved_wrapper_set.wrappers[0].root, wrapper_root);

    // Slot plan: round-trips the routing plan through get_slot_plan.
    let slot_plan_id = store.push_slot_plan(runtime_slot_plan(node_id));
    let retrieved_slot_plan = store
        .get_slot_plan(slot_plan_id)
        .expect("slot plan should exist");
    assert!(retrieved_slot_plan.contribution_sources.is_empty());
    assert_eq!(retrieved_slot_plan.slot_sites.len(), 1);
    assert_eq!(retrieved_slot_plan.slot_sites[0].site, RuntimeSlotSiteId(0));
    assert_eq!(retrieved_slot_plan.slot_sites[0].key, SlotKey::Default);
    assert_eq!(
        retrieved_slot_plan.slot_sites[0].render_root,
        TemplateIrNodeId::new(0)
    );
}

#[test]
fn out_of_bounds_lookup_returns_none() {
    let store = TemplateIrStore::new();
    assert!(
        store
            .get_template(super::super::ids::TemplateIrId::new(99))
            .is_none()
    );
    assert!(
        store
            .get_node(super::super::ids::TemplateIrNodeId::new(99))
            .is_none()
    );
    assert!(
        store
            .get_wrapper_set(super::super::ids::TemplateWrapperSetId::new(99))
            .is_none()
    );
    assert!(
        store
            .get_slot_plan(super::super::ids::TemplateSlotPlanId::new(99))
            .is_none()
    );
}

#[test]
fn push_or_reuse_wrapper_set_reuses_equivalent_empty_set() {
    let mut store = TemplateIrStore::new();

    let id_a = store.push_or_reuse_wrapper_set(&[]);
    let id_b = store.push_or_reuse_wrapper_set(&[]);

    assert_eq!(id_a, id_b, "empty wrapper vectors should be reused");
    assert_eq!(store.wrapper_set_count(), 1);
}

#[test]
fn push_or_reuse_wrapper_set_creates_new_for_different_lengths() {
    let mut store = TemplateIrStore::new();

    let wrapper_id = build_finalized_tir_template(&mut store);

    let id_a = store.push_or_reuse_wrapper_set(&[]);
    let id_b = store.push_or_reuse_wrapper_set(&[TemplateWrapperReference::new(
        wrapper_id,
        TemplateTirPhase::Finalized,
        TemplateViewContext::default(),
    )]);

    assert_ne!(
        id_a, id_b,
        "wrapper sets with different lengths should not be reused"
    );
    assert_eq!(store.wrapper_set_count(), 2);
}

#[test]
fn push_or_reuse_wrapper_set_reuses_same_template_id() {
    let mut store = TemplateIrStore::new();
    let template_id = build_finalized_tir_template(&mut store);

    let id_a = store.push_or_reuse_wrapper_set(&[TemplateWrapperReference::new(
        template_id,
        TemplateTirPhase::Finalized,
        TemplateViewContext::default(),
    )]);
    let id_b = store.push_or_reuse_wrapper_set(&[TemplateWrapperReference::new(
        template_id,
        TemplateTirPhase::Finalized,
        TemplateViewContext::default(),
    )]);

    assert_eq!(
        id_a, id_b,
        "wrapper sets referencing the same TemplateIrId should reuse one wrapper set"
    );
    assert_eq!(store.wrapper_set_count(), 1);
}

#[test]
fn push_or_reuse_wrapper_set_does_not_reuse_different_template_ids() {
    let mut store = TemplateIrStore::new();

    let wrapper_a = build_finalized_tir_template(&mut store);
    let wrapper_b = build_finalized_tir_template(&mut store);

    let id_a = store.push_or_reuse_wrapper_set(&[TemplateWrapperReference::new(
        wrapper_a,
        TemplateTirPhase::Finalized,
        TemplateViewContext::default(),
    )]);
    let id_b = store.push_or_reuse_wrapper_set(&[TemplateWrapperReference::new(
        wrapper_b,
        TemplateTirPhase::Finalized,
        TemplateViewContext::default(),
    )]);

    assert_ne!(
        id_a, id_b,
        "wrapper sets referencing different TemplateIrIds should not reuse"
    );
    assert_eq!(store.wrapper_set_count(), 2);
}

#[test]
fn reserved_slot_plan_is_invisible_until_commit() {
    let mut store = TemplateIrStore::new();
    let render_root = empty_sequence(&mut store);
    let reserved = store.reserve_slot_plan();

    assert!(
        store.get_slot_plan(reserved).is_none(),
        "a reserved plan must not be visible through ordinary lookup"
    );
    assert_eq!(store.slot_plan_index_count(), 1);

    store
        .commit_slot_plan(reserved, runtime_slot_plan(render_root))
        .expect("a reserved plan can be committed once");
    assert!(store.get_slot_plan(reserved).is_some());
}

#[test]
fn slot_plan_cannot_be_committed_twice() {
    let mut store = TemplateIrStore::new();
    let render_root = empty_sequence(&mut store);
    let reserved = store.reserve_slot_plan();
    store
        .commit_slot_plan(reserved, runtime_slot_plan(render_root))
        .expect("first commit should succeed");

    let error = store
        .commit_slot_plan(reserved, runtime_slot_plan(render_root))
        .expect_err("a committed plan cannot be committed again");
    assert!(error.message.contains("committed more than once"));
}

#[test]
fn checked_template_kind_write_rejects_missing_id() {
    let mut store = TemplateIrStore::new();
    let error = store
        .set_template_kind(TemplateIrId::new(3), TemplateType::String)
        .expect_err("missing templates cannot receive a kind write");
    assert!(error.message.contains("no template"));
}

#[test]
fn overlay_allocation_rejects_duplicate_and_out_of_range_keys() {
    let mut store = TemplateIrStore::new();
    let occurrence = store.next_child_template_occurrence_id();
    let duplicate = store.allocate_wrapper_context_overlay(TirWrapperContextOverlay {
        contexts: vec![
            (occurrence, TirWrapperContext::default()),
            (occurrence, TirWrapperContext::default()),
        ],
    });
    assert!(
        duplicate
            .expect_err("duplicate overlay keys must be rejected")
            .message
            .contains("duplicate child-template-occurrence")
    );

    let out_of_range = store.allocate_slot_resolution_overlay(TirSlotResolutionOverlay {
        resolutions: vec![(
            SlotOccurrenceId::new(0),
            TirSlotResolution::missing(SlotKey::Default),
        )],
    });
    assert!(
        out_of_range
            .expect_err("unallocated overlay keys must be rejected")
            .message
            .contains("out-of-range slot-occurrence")
    );
}

#[test]
fn slot_placeholder_lookup_uses_the_store_not_raw_vectors() {
    let mut store = TemplateIrStore::new();
    let occurrence = store.next_slot_occurrence_id();
    let placeholder = TirSlotPlaceholder::with_wrapper_sets(
        SlotKey::Default,
        occurrence,
        None,
        None,
        None,
        false,
    );
    store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Slot { placeholder },
        None,
    ));

    let found = store
        .slot_placeholder(occurrence)
        .expect("the store must find the unique slot occurrence");
    assert_eq!(found.occurrence_id, occurrence);
    assert_eq!(found.key, SlotKey::Default);
}

#[test]
fn control_flow_body_replacement_rejects_missing_owner() {
    let mut store = TemplateIrStore::new();
    let replacement = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Sequence { children: vec![] },
        None,
    ));
    let error = store
        .replace_control_flow_body(
            TemplateIrNodeId::new(99),
            ControlFlowBodyKind::LoopBody,
            replacement,
        )
        .expect_err("a missing control-flow node cannot receive a body");
    assert!(error.message.contains("no node"));
}

#[test]
fn slot_plan_commit_rejects_source_id_that_differs_from_index() {
    let mut store = TemplateIrStore::new();
    let render_root = empty_sequence(&mut store);
    let reserved = store.reserve_slot_plan();
    let error = store
        .commit_slot_plan(
            reserved,
            TemplateSlotPlan {
                contribution_sources: vec![TemplateSlotContributionSourcePlan {
                    output: crate::compiler_frontend::ast::templates::tir::ConstructionOutput::Text,
                    source: RuntimeSlotContributionSourceId(1),
                    target: SlotKey::Default,
                    render_root,
                    span: None,
                }],
                slot_sites: vec![],
            },
        )
        .expect_err("source IDs must match their vector index");
    assert!(error.message.contains("contribution source"));
    assert!(store.get_slot_plan(reserved).is_none());
}

#[test]
fn slot_plan_commit_rejects_site_id_that_differs_from_index() {
    let mut store = TemplateIrStore::new();
    let render_root = empty_sequence(&mut store);
    let reserved = store.reserve_slot_plan();
    let error = store
        .commit_slot_plan(
            reserved,
            TemplateSlotPlan {
                contribution_sources: vec![],
                slot_sites: vec![TemplateSlotSitePlan {
                    output: crate::compiler_frontend::ast::templates::tir::ConstructionOutput::Text,
                    site: RuntimeSlotSiteId(1),
                    key: SlotKey::Default,
                    render_root,
                    span: None,
                }],
            },
        )
        .expect_err("site IDs must match their vector index");
    assert!(error.message.contains("slot-plan site"));
    assert!(store.get_slot_plan(reserved).is_none());
}

#[test]
fn slot_plan_commit_rejects_missing_source_render_root() {
    let mut store = TemplateIrStore::new();
    let reserved = store.reserve_slot_plan();
    let error = store
        .commit_slot_plan(
            reserved,
            TemplateSlotPlan {
                contribution_sources: vec![TemplateSlotContributionSourcePlan {
                    output: crate::compiler_frontend::ast::templates::tir::ConstructionOutput::Text,
                    source: RuntimeSlotContributionSourceId(0),
                    target: SlotKey::Default,
                    render_root: TemplateIrNodeId::new(99),
                    span: None,
                }],
                slot_sites: vec![],
            },
        )
        .expect_err("source render roots must exist");
    assert!(error.message.contains("missing render root"));
    assert!(store.get_slot_plan(reserved).is_none());
}

#[test]
fn slot_plan_commit_rejects_missing_site_render_root() {
    let mut store = TemplateIrStore::new();
    let reserved = store.reserve_slot_plan();
    let error = store
        .commit_slot_plan(reserved, runtime_slot_plan(TemplateIrNodeId::new(99)))
        .expect_err("site render roots must exist");
    assert!(error.message.contains("missing render root"));
    assert!(store.get_slot_plan(reserved).is_none());
}

#[test]
fn conversion_failure_leaves_reserved_plan_invisible() {
    let mut store = TemplateIrStore::new();
    let occurrence = store.next_slot_occurrence_id();
    let slot = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Slot {
            placeholder: TirSlotPlaceholder::with_wrapper_sets(
                SlotKey::Default,
                occurrence,
                None,
                None,
                None,
                false,
            ),
        },
        None,
    ));
    let reserved = store.reserve_slot_plan();
    let mut copy_state = TirCopyState::new();

    convert_tir_tree_to_active_slot_plan(slot, reserved, &[], &mut store, &mut copy_state)
        .expect_err("conversion without matching sites must fail");
    assert!(store.get_slot_plan(reserved).is_none());
}

#[test]
fn active_slot_conversion_publishes_derived_child_and_rewrites_reference() {
    let mut store = TemplateIrStore::new();
    let span = None;
    let (child_template_id, child_root) = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let occurrence = builder.store.next_slot_occurrence_id();
        let slot = builder.push_tir_slot_placeholder_node(
            TirSlotPlaceholder::with_wrapper_sets(
                SlotKey::Default,
                occurrence,
                None,
                None,
                None,
                false,
            ),
            span,
        );
        let root = builder.push_sequence_node(vec![slot], span);
        let template_id = builder.finish_template(
            root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::empty(),
            span,
        );
        (template_id, root)
    };
    let wrapper_set = store.push_or_reuse_wrapper_set(&[]);
    store
        .set_conditional_child_wrapper_set(child_template_id, wrapper_set)
        .expect("child wrapper metadata should attach");

    let parent_root = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let child_node = builder.push_child_template_node_with_reference(
            TemplateTirChildReference::new(
                child_template_id,
                TemplateTirPhase::Composed,
                TemplateViewContext::default(),
            ),
            span,
        );
        builder.push_sequence_node(vec![child_node], span)
    };

    let render_root = empty_sequence(&mut store);
    let reserved = store.reserve_slot_plan();
    let slot_sites = vec![TemplateSlotSitePlan {
        output: crate::compiler_frontend::ast::templates::tir::ConstructionOutput::Text,
        site: RuntimeSlotSiteId(0),
        key: SlotKey::Default,
        render_root,
        span: None,
    }];
    let mut copy_state = TirCopyState::new();

    convert_tir_tree_to_active_slot_plan(
        parent_root,
        reserved,
        &slot_sites,
        &mut store,
        &mut copy_state,
    )
    .expect("active slot conversion should publish a derived child version");

    let parent_child_template_id = match &store
        .get_node(parent_root)
        .expect("parent root exists")
        .kind
    {
        TemplateIrNodeKind::Sequence { children } => match &store
            .get_node(children[0])
            .expect("parent child node exists")
            .kind
        {
            TemplateIrNodeKind::ChildTemplate { reference, .. } => reference.root,
            other => panic!("expected child-template node, got {other:?}"),
        },
        other => panic!("expected parent sequence root, got {other:?}"),
    };

    assert_ne!(
        parent_child_template_id, child_template_id,
        "slot conversion should publish a derived child template"
    );
    assert_eq!(
        store
            .get_template(child_template_id)
            .expect("original child exists")
            .root,
        child_root,
        "slot conversion must not replace the original child root"
    );
    assert_eq!(
        store
            .get_template(parent_child_template_id)
            .expect("derived child exists")
            .conditional_child_wrapper_set,
        Some(wrapper_set),
        "derived child must preserve wrapper side-table links"
    );
}

#[test]
fn reserved_plan_cannot_be_attached_to_a_template() {
    let mut store = TemplateIrStore::new();
    let template_id = build_finalized_tir_template(&mut store);
    let reserved = store.reserve_slot_plan();
    let error = store
        .attach_runtime_slot_plan(template_id, reserved)
        .expect_err("reserved plans are not attachable");
    assert!(error.message.contains("uncommitted"));
}

#[test]
fn reserved_plan_is_invisible_to_preparation_lookup() {
    let mut store = TemplateIrStore::new();
    let reserved = store.reserve_slot_plan();
    assert!(store.get_slot_plan(reserved).is_none());
    assert!(store.get_slot_plan(TemplateSlotPlanId::new(99)).is_none());
}

#[test]
fn control_flow_lookup_recognizes_a_control_flow_marker() {
    let mut store = TemplateIrStore::new();
    let plan = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: vec![],
        slot_sites: vec![],
    });
    let marker = push_runtime_slot_contribution_source(
        &mut store,
        plan,
        RuntimeSlotContributionSourceId(0),
        super::super::ContributionShape::Other,
        true,
        None,
    );

    assert_eq!(
        store
            .control_flow_node_id_in_subtree(marker)
            .expect("marker subtree lookup should succeed"),
        Some(marker),
        "a control-flow marker must report conditional emission to subtree consumers"
    );
}

#[test]
fn control_flow_lookup_recognizes_a_supplied_guard() {
    let mut store = TemplateIrStore::new();
    let body = empty_sequence(&mut store);
    let guard =
        TemplateIrBuilder::new(&mut store).push_supplied_guard_node(SlotKey::Default, body, None);

    assert_eq!(
        store
            .control_flow_node_id_in_subtree(guard)
            .expect("guard subtree lookup should succeed"),
        Some(guard),
        "a guard may emit nothing, so subtree consumers must see conditional output"
    );
}

#[test]
fn control_flow_classifier_recognizes_marker_rooted_child_template() {
    let mut store = TemplateIrStore::new();
    let plan = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: vec![],
        slot_sites: vec![],
    });
    let marker = push_runtime_slot_contribution_source(
        &mut store,
        plan,
        RuntimeSlotContributionSourceId(0),
        super::super::ContributionShape::Other,
        true,
        None,
    );
    let template_id = store.push_template(TemplateIr::new(
        marker,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    ));
    let occurrence_id = store.next_child_template_occurrence_id();
    let child = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::ChildTemplate {
            reference: TemplateTirChildReference::new(
                template_id,
                TemplateTirPhase::Parsed,
                TemplateViewContext::default(),
            ),
            occurrence_id,
        },
        None,
    ));

    assert!(
        tir_node_is_control_flow_root(&store, child)
            .expect("child-template control-flow classification should read"),
        "a marker-rooted child template must preserve conditional emission for recursive composition"
    );
}

#[test]
fn control_flow_lookup_reports_missing_node_as_error() {
    let store = TemplateIrStore::new();
    let error = store
        .control_flow_node_id_in_subtree(TemplateIrNodeId::new(99))
        .expect_err("missing nodes are compiler errors");
    assert!(error.message.contains("no node"));
}

#[test]
fn control_flow_lookup_reports_missing_forwarding_template_as_error() {
    let mut store = TemplateIrStore::new();
    let occurrence_id = store.next_child_template_occurrence_id();
    let child = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::ChildTemplate {
            reference: TemplateTirChildReference::new(
                TemplateIrId::new(99),
                TemplateTirPhase::Parsed,
                TemplateViewContext::default(),
            ),
            occurrence_id,
        },
        None,
    ));
    let sequence = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Sequence {
            children: vec![child],
        },
        None,
    ));
    let error = store
        .control_flow_node_id_in_subtree(sequence)
        .expect_err("missing forwarding templates are compiler errors");
    assert!(error.message.contains("no forwarding template"));
}

#[test]
fn control_flow_lookup_reports_cycle_as_error() {
    let mut store = TemplateIrStore::new();
    let sequence = empty_sequence(&mut store);
    MalformedTirStore::new(&mut store).set_node_kind(
        sequence,
        TemplateIrNodeKind::Sequence {
            children: vec![sequence],
        },
    );
    let error = store
        .control_flow_node_id_in_subtree(sequence)
        .expect_err("cycles are compiler errors");
    assert!(error.message.contains("cycle"));
}

#[test]
fn derived_publication_rejects_unknown_source() {
    let mut store = TemplateIrStore::new();
    let root = empty_sequence(&mut store);
    let error = store
        .push_structurally_derived_template(
            TemplateIrId::new(99),
            root,
            crate::compiler_frontend::ast::templates::tir::DerivedTemplateMetadata::preserve_source(
            ),
        )
        .expect_err("unknown sources cannot be derivation authority");
    assert!(error.message.contains("unknown source"));
}

#[test]
fn derived_publication_preserves_source_metadata() {
    let mut store = TemplateIrStore::new();
    let mut style = Style::default();
    style.skip_parent_child_wrappers = true;
    let source_root = empty_sequence(&mut store);
    let source = store.push_template(TemplateIr::new(
        source_root,
        style.clone(),
        TemplateType::StringFunction,
        TemplateIrSummary::default(),
        None,
    ));
    let wrapper_set = store.push_or_reuse_wrapper_set(&[TemplateWrapperReference::new(
        source,
        TemplateTirPhase::Finalized,
        TemplateViewContext::default(),
    )]);
    store
        .set_conditional_child_wrapper_set(source, wrapper_set)
        .expect("wrapper set should attach");
    let plan = store.push_slot_plan(runtime_slot_plan(source_root));
    store
        .attach_runtime_slot_plan(source, plan)
        .expect("committed plan should attach");

    let new_root = empty_sequence(&mut store);
    let derived = store
        .push_structurally_derived_template(
            source,
            new_root,
            crate::compiler_frontend::ast::templates::tir::DerivedTemplateMetadata::preserve_source(
            ),
        )
        .expect("known sources can be derived");
    let derived_template = store
        .get_template(derived)
        .expect("derived template exists");

    assert_eq!(derived_template.root, new_root);
    assert_eq!(derived_template.summary.text_byte_count, 0);
    assert!(derived_template.style.skip_parent_child_wrappers);
    assert_eq!(derived_template.kind, TemplateType::StringFunction);
    assert_eq!(
        derived_template.conditional_child_wrapper_set,
        Some(wrapper_set)
    );
    assert_eq!(derived_template.runtime_slot_plan, Some(plan));
}

#[test]
fn conditional_construction_allocates_one_selector_site_and_stores_its_body() {
    let mut store = TemplateIrStore::new();
    let body = empty_sequence(&mut store);

    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let selector = bool_selector(&mut expressions, &mut const_values);
    let mut builder = TemplateIrBuilder::new(&mut store);
    let node = builder.push_conditional_node(selector, body, None);
    let next_site_id = builder.store.next_expression_site_id();
    let TemplateIrNodeKind::Conditional {
        selector_site_id,
        body: stored_body,
        ..
    } = &builder.store.get_node(node).unwrap().kind
    else {
        panic!("expected a conditional");
    };
    assert_ne!(*selector_site_id, next_site_id);
    assert_eq!(*stored_body, body);
}

#[test]
fn derived_versions_keep_presence_only_payload_obligations() {
    // A formatted or copied version replaces its source's reference, so const preparation
    // only ever sees the version. Losing the source's discarded payloads would let a
    // const-invalid `$supplied` payload compile.
    let mut store = TemplateIrStore::new();
    let source = build_finalized_tir_template(&mut store);
    let first_payload = empty_sequence(&mut store);
    store.record_presence_only_payloads(source, &[first_payload]);

    let new_root = empty_sequence(&mut store);
    let derived = store
        .push_structurally_derived_template(
            source,
            new_root,
            DerivedTemplateMetadata::preserve_source(),
        )
        .expect("derivation should publish");
    assert_eq!(store.presence_only_payloads(derived), &[first_payload]);

    // A later application of the derived version keeps the inherited obligation first.
    let second_payload = empty_sequence(&mut store);
    store.record_presence_only_payloads(derived, &[second_payload]);
    assert_eq!(
        store.presence_only_payloads(derived),
        &[first_payload, second_payload]
    );
    assert_eq!(
        store.presence_only_payloads(source),
        &[first_payload],
        "recording on a version must not change its source"
    );
}
