//! Copied TIR subtree identity tests.
//!
//! Protects the invariant that an independent subtree copy remaps every
//! expression-bearing site: dynamic expressions, conditional selectors and loop
//! headers. Overlay authority must not alias the source tree.

use super::super::copy_state::TirCopyState;
use super::super::ids::{ExpressionSiteId, TemplateIrNodeId};
use super::super::node::{TemplateIrNode, TemplateIrNodeKind, TemplateLoopHeaderExpressionSites};
use super::super::overlays::{
    TemplateViewContext, TirExpressionOverlay, TirSlotResolution, TirSlotResolutionKind,
    TirSlotResolutionOverlay,
};
use super::super::refs::TemplateTirChildReference;
use super::super::slot_plan::{
    TemplateSlotContributionSourcePlan, TemplateSlotPlan, TemplateSlotSitePlan,
};
use super::super::store::TemplateIrStore;
use super::super::subtree_copy::{
    CopyIdentityScope, copy_tir_subtree_with_active_slot_plan, record_copied_identity,
};
use super::super::summary::TemplateIrSummary;
use super::builder::TemplateIrBuilder;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::expressions::expression_store::{AstExpressionBuilder, ExprId};
use crate::compiler_frontend::ast::templates::template::{
    SlotKey, Style, TemplateSegmentOrigin, TemplateType,
};
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBranchSelector, TemplateLoopHeader,
};
use crate::compiler_frontend::ast::templates::template_slots::{
    RuntimeSlotContributionSourceId, RuntimeSlotSiteId,
};
use crate::compiler_frontend::ast::templates::tir::view::{TemplateTirPhase, TirView};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::value_mode::ValueMode;
use rustc_hash::FxHashMap;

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

fn text_node(
    store: &mut TemplateIrStore,
    string_table: &mut StringTable,
    text: &str,
) -> TemplateIrNodeId {
    let text_id = string_table.intern(text);
    let byte_len = string_table.resolve(text_id).len();
    let mut builder = TemplateIrBuilder::new(store);
    builder.push_text_node(text_id, byte_len, TemplateSegmentOrigin::Body, None)
}

#[test]
fn copied_conditional_and_loop_expression_sites_are_independent() {
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut string_table = StringTable::new();

    let conditional_body = text_node(&mut store, &mut string_table, "conditional");
    let loop_body = text_node(&mut store, &mut string_table, "loop");
    let mut builder = TemplateIrBuilder::new(&mut store);
    let conditional_root = builder.push_conditional_node(
        TemplateBranchSelector::Bool(bool_expression(&mut expressions, &mut const_values, true)),
        conditional_body,
        None,
    );
    let loop_root = builder.push_loop_node(
        TemplateLoopHeader::Conditional {
            condition: bool_expression(&mut expressions, &mut const_values, true),
        },
        loop_body,
        None,
        None,
    );
    let source_root = builder.push_sequence_node(vec![conditional_root, loop_root], None);
    let _template = builder.finish_template(
        source_root,
        Style::default(),
        TemplateType::String,
        TemplateIrSummary::default(),
        None,
    );

    let source_selector = match &store
        .get_node(conditional_root)
        .expect("source conditional should exist")
        .kind
    {
        TemplateIrNodeKind::Conditional {
            selector_site_id, ..
        } => *selector_site_id,
        other => panic!("expected Conditional, found {other:?}"),
    };
    let source_header_sites = match &store
        .get_node(loop_root)
        .expect("source loop should exist")
        .kind
    {
        TemplateIrNodeKind::Loop { header_sites, .. } => *header_sites,
        other => panic!("expected Loop, found {other:?}"),
    };

    let mut copy_state = TirCopyState::new();
    let copied_root =
        copy_tir_subtree_with_active_slot_plan(source_root, None, &mut store, &mut copy_state)
            .expect("independent subtree copy should succeed");

    let copied_children = match &store
        .get_node(copied_root)
        .expect("copied sequence should exist")
        .kind
    {
        TemplateIrNodeKind::Sequence { children } => children.clone(),
        other => panic!("expected copied Sequence, found {other:?}"),
    };
    assert_eq!(copied_children.len(), 2);

    let copied_selector = match &store
        .get_node(copied_children[0])
        .expect("copied conditional should exist")
        .kind
    {
        TemplateIrNodeKind::Conditional {
            selector_site_id, ..
        } => *selector_site_id,
        other => panic!("expected copied Conditional, found {other:?}"),
    };
    let copied_header_sites = match &store
        .get_node(copied_children[1])
        .expect("copied loop should exist")
        .kind
    {
        TemplateIrNodeKind::Loop { header_sites, .. } => *header_sites,
        other => panic!("expected copied Loop, found {other:?}"),
    };

    assert_ne!(
        copied_selector, source_selector,
        "copied conditional selector site must not alias the source site"
    );
    assert_ne!(
        copied_header_sites, source_header_sites,
        "copied loop header sites must not alias the source sites"
    );
    match (source_header_sites, copied_header_sites) {
        (
            TemplateLoopHeaderExpressionSites::Conditional {
                condition: source_condition,
            },
            TemplateLoopHeaderExpressionSites::Conditional {
                condition: copied_condition,
            },
        ) => {
            assert_ne!(
                copied_condition, source_condition,
                "copied loop condition site must not alias the source site"
            );
        }
        other => panic!("expected conditional loop header sites, found {other:?}"),
    }
}

#[test]
fn copied_child_remaps_retained_expression_and_slot_context() {
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut string_table = StringTable::new();

    let source_template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let text = string_table.intern("source");
        let text_node =
            builder.push_text_node(text, "source".len(), TemplateSegmentOrigin::Body, None);
        builder.finish_template(
            text_node,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::empty(),
            None,
        )
    };

    let (child_template, source_expression_site, source_slot_occurrence) = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let expression_site = builder.store.next_expression_site_id();
        let expression = builder
            .store
            .push_node(super::super::node::TemplateIrNode::new(
                TemplateIrNodeKind::DynamicExpression {
                    expression: bool_expression(&mut expressions, &mut const_values, true),
                    origin: TemplateSegmentOrigin::Body,
                    site_id: expression_site,
                },
                None,
            ));
        let slot = builder.push_slot_node(SlotKey::Default, None);
        let root = builder.push_sequence_node(vec![expression, slot], None);
        let slot_occurrence = match &builder.store.get_node(slot).expect("slot exists").kind {
            TemplateIrNodeKind::Slot { placeholder } => placeholder.occurrence_id,
            other => panic!("expected slot node, got {other:?}"),
        };
        let child_template = builder.finish_template(
            root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::empty(),
            None,
        );
        (child_template, expression_site, slot_occurrence)
    };

    let child_context = {
        let override_expression = bool_expression(&mut expressions, &mut const_values, false);
        let expression_overlay = store
            .allocate_expression_overlay(TirExpressionOverlay {
                overrides: vec![(source_expression_site, override_expression)],
            })
            .expect("expression overlay should allocate");
        let slot_overlay = store
            .allocate_slot_resolution_overlay(TirSlotResolutionOverlay {
                resolutions: vec![(
                    source_slot_occurrence,
                    TirSlotResolution::resolved(SlotKey::Default, vec![source_template]),
                )],
            })
            .expect("slot overlay should allocate");
        TemplateViewContext {
            expression_overlay: Some(expression_overlay),
            slot_resolution: Some(slot_overlay),
        }
    };

    let parent_root = store.push_node(super::super::node::TemplateIrNode::new(
        TemplateIrNodeKind::ChildTemplate {
            reference: TemplateTirChildReference::new(
                child_template,
                TemplateTirPhase::Composed,
                child_context,
            ),
        },
        None,
    ));

    let mut copy_state = TirCopyState::new();
    let copied_root =
        copy_tir_subtree_with_active_slot_plan(parent_root, None, &mut store, &mut copy_state)
            .expect("contextual child copy should succeed");
    let (reference, child_root) = match &store
        .get_node(copied_root)
        .expect("copied root exists")
        .kind
    {
        TemplateIrNodeKind::ChildTemplate { reference } => {
            let child_root = store
                .get_template(reference.root)
                .expect("copied child template exists")
                .root;
            (reference, child_root)
        }
        other => panic!("expected copied child node, got {other:?}"),
    };
    let child_view = TirView::new(&store, reference.root, reference.phase, reference.context)
        .expect("copied child view should construct");
    let child_children = match &child_view
        .effective_node(child_root)
        .expect("child root exists")
        .kind
    {
        TemplateIrNodeKind::Sequence { children } => children,
        other => panic!("expected copied child sequence, got {other:?}"),
    };
    let copied_expression_site = match &child_view
        .effective_node(child_children[0])
        .expect("copied expression exists")
        .kind
    {
        TemplateIrNodeKind::DynamicExpression { site_id, .. } => *site_id,
        other => panic!("expected copied dynamic expression, got {other:?}"),
    };
    let copied_slot_occurrence = match &child_view
        .effective_node(child_children[1])
        .expect("copied slot exists")
        .kind
    {
        TemplateIrNodeKind::Slot { placeholder } => placeholder.occurrence_id,
        other => panic!("expected copied slot, got {other:?}"),
    };

    assert_ne!(copied_expression_site, source_expression_site);
    assert_ne!(copied_slot_occurrence, source_slot_occurrence);
    assert!(
        child_view
            .effective_expression_for_site(&expressions, copied_expression_site)
            .expect("copied expression overlay lookup should succeed")
            .is_some()
    );
    assert!(
        child_view
            .effective_slot_resolution(copied_slot_occurrence)
            .expect("copied slot overlay lookup should succeed")
            .is_some()
    );
}

#[test]
fn copied_context_preserves_overrides_of_slot_sources_reached_from_descendant_reference_contexts() {
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();

    let source_override = bool_expression(&mut expressions, &mut const_values, false);
    let foreign_override = bool_expression(&mut expressions, &mut const_values, true);

    let source_node;
    let source_template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        source_node = builder.push_dynamic_expression_node(
            bool_expression(&mut expressions, &mut const_values, true),
            TemplateSegmentOrigin::Body,
            None,
        );
        builder.finish_template(
            source_node,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::empty(),
            None,
        )
    };
    let source_site = match &store
        .get_node(source_node)
        .expect("slot source dynamic node should exist")
        .kind
    {
        TemplateIrNodeKind::DynamicExpression { site_id, .. } => *site_id,
        other => panic!("expected DynamicExpression, found {other:?}"),
    };

    let foreign_node;
    let _foreign_template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        foreign_node = builder.push_dynamic_expression_node(
            bool_expression(&mut expressions, &mut const_values, true),
            TemplateSegmentOrigin::Body,
            None,
        );
        builder.finish_template(
            foreign_node,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::empty(),
            None,
        )
    };
    let foreign_site = match &store
        .get_node(foreign_node)
        .expect("foreign dynamic node should exist")
        .kind
    {
        TemplateIrNodeKind::DynamicExpression { site_id, .. } => *site_id,
        other => panic!("expected DynamicExpression, found {other:?}"),
    };

    // The slot lives inside the referenced template, while the reference context
    // resolves it to an unchanged source template.
    let (inner_template, slot_occurrence) = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let slot = builder.push_slot_node(SlotKey::Default, None);
        let slot_occurrence = match &builder
            .store
            .get_node(slot)
            .expect("slot node should exist")
            .kind
        {
            TemplateIrNodeKind::Slot { placeholder } => placeholder.occurrence_id,
            other => panic!("expected Slot, found {other:?}"),
        };
        let template = builder.finish_template(
            slot,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::empty(),
            None,
        );
        (template, slot_occurrence)
    };
    let slot_resolution_overlay = store
        .allocate_slot_resolution_overlay(TirSlotResolutionOverlay {
            resolutions: vec![(
                slot_occurrence,
                TirSlotResolution::resolved(SlotKey::Default, vec![source_template]),
            )],
        })
        .expect("slot-resolution overlay should allocate");

    let expression_overlay = store
        .allocate_expression_overlay(TirExpressionOverlay {
            overrides: vec![
                (source_site, source_override),
                (foreign_site, foreign_override),
            ],
        })
        .expect("expression overlay should allocate");
    let source_root = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.push_child_template_node_with_reference(
            TemplateTirChildReference::new(
                inner_template,
                TemplateTirPhase::Composed,
                TemplateViewContext {
                    expression_overlay: Some(expression_overlay),
                    slot_resolution: Some(slot_resolution_overlay),
                },
            ),
            None,
        )
    };

    let mut copy_state = TirCopyState::new();
    let copied_root =
        copy_tir_subtree_with_active_slot_plan(source_root, None, &mut store, &mut copy_state)
            .expect("context-rebasing copy should succeed");
    let copied_reference = match &store
        .get_node(copied_root)
        .expect("copied root should exist")
        .kind
    {
        TemplateIrNodeKind::ChildTemplate { reference } => reference,
        other => panic!("expected copied child node, got {other:?}"),
    };
    let copied_overrides = store
        .expression_overlay(
            copied_reference
                .context
                .expression_overlay
                .expect("copied reference must keep the expression dimension"),
        )
        .expect("copied expression overlay should exist")
        .overrides
        .clone();
    let override_for = |site_id| {
        copied_overrides
            .iter()
            .find(|(candidate, _)| *candidate == site_id)
            .map(|(_, expression)| *expression)
    };

    assert_eq!(
        override_for(source_site),
        Some(source_override),
        "a slot source reached through a descendant reference context keeps its original site override"
    );
    assert!(
        override_for(foreign_site).is_none(),
        "a template that no reachable slot source names must not keep its override"
    );

    // The copied reference must resolve the copied slot occurrence to the same
    // unchanged source template.
    let copied_slot_overlay = store
        .slot_resolution_overlay(
            copied_reference
                .context
                .slot_resolution
                .expect("copied reference must keep the slot-resolution dimension"),
        )
        .expect("copied slot-resolution overlay should exist");
    assert_eq!(copied_slot_overlay.resolutions.len(), 1);
    assert_ne!(
        copied_slot_overlay.resolutions[0].0, slot_occurrence,
        "the copied overlay must name the copied slot occurrence"
    );
    let resolved_sources = match &copied_slot_overlay.resolutions[0].1.kind {
        TirSlotResolutionKind::Resolved { sources } => sources,
        other => panic!("expected resolved slot source, found {other:?}"),
    };
    assert_eq!(resolved_sources.as_slice(), &[source_template]);
}

#[test]
fn copied_child_retains_runtime_slot_plan_roots() {
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut string_table = StringTable::new();

    let retained_override = bool_expression(&mut expressions, &mut const_values, false);
    let dropped_override = bool_expression(&mut expressions, &mut const_values, true);

    let source_site = store.next_expression_site_id();
    let source_root_node = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::DynamicExpression {
            expression: bool_expression(&mut expressions, &mut const_values, true),
            origin: TemplateSegmentOrigin::Body,
            site_id: source_site,
        },
        None,
    ));
    let site_site = store.next_expression_site_id();
    let site_root_node = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::DynamicExpression {
            expression: bool_expression(&mut expressions, &mut const_values, true),
            origin: TemplateSegmentOrigin::Body,
            site_id: site_site,
        },
        None,
    ));
    let dropped_site = store.next_expression_site_id();
    let _unrelated_node = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::DynamicExpression {
            expression: bool_expression(&mut expressions, &mut const_values, true),
            origin: TemplateSegmentOrigin::Body,
            site_id: dropped_site,
        },
        None,
    ));

    // A retained plan keeps its original render roots across a copy, so their
    // sites stay addressable through the copied template.
    let slot_plan = store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: vec![TemplateSlotContributionSourcePlan {
            output: crate::compiler_frontend::ast::templates::tir::ConstructionOutput::Text,
            source: RuntimeSlotContributionSourceId(0),
            target: SlotKey::Default,
            render_root: source_root_node,
            span: None,
        }],
        slot_sites: vec![TemplateSlotSitePlan {
            output: crate::compiler_frontend::ast::templates::tir::ConstructionOutput::Text,
            site: RuntimeSlotSiteId(0),
            key: SlotKey::Default,
            render_root: site_root_node,
            span: None,
        }],
    });

    let plan_owner_root = text_node(&mut store, &mut string_table, "wrapper");
    let plan_owner_template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.finish_template(
            plan_owner_root,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::empty(),
            None,
        )
    };
    store
        .attach_runtime_slot_plan(plan_owner_template, slot_plan)
        .expect("runtime slot plan should attach");

    let expression_overlay = store
        .allocate_expression_overlay(TirExpressionOverlay {
            overrides: vec![
                (source_site, retained_override),
                (site_site, retained_override),
                (dropped_site, dropped_override),
            ],
        })
        .expect("expression overlay should allocate");
    let context = TemplateViewContext {
        expression_overlay: Some(expression_overlay),
        slot_resolution: None,
    };
    let source_root = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.push_child_template_node_with_reference(
            TemplateTirChildReference::new(
                plan_owner_template,
                TemplateTirPhase::Composed,
                context,
            ),
            None,
        )
    };

    let mut copy_state = TirCopyState::new();
    let copied_root =
        copy_tir_subtree_with_active_slot_plan(source_root, None, &mut store, &mut copy_state)
            .expect("plan-root copy should succeed");

    let copied_reference = match &store
        .get_node(copied_root)
        .expect("copied root should exist")
        .kind
    {
        TemplateIrNodeKind::ChildTemplate { reference } => *reference,
        other => panic!("expected copied child node, got {other:?}"),
    };
    let copied_plan_owner = copied_reference.root;
    assert_eq!(
        store
            .get_template(copied_plan_owner)
            .expect("copied plan owner template should exist")
            .runtime_slot_plan,
        Some(slot_plan),
        "the copy must retain the shared plan"
    );
    let copied_plan = store
        .get_slot_plan(slot_plan)
        .expect("retained slot plan should exist");
    assert_eq!(
        copied_plan.contribution_sources[0].render_root, source_root_node,
        "a retained contribution-source root must keep its original TIR root"
    );
    assert_eq!(
        copied_plan.slot_sites[0].render_root, site_root_node,
        "a retained slot-site root must keep its original TIR root"
    );

    let copied_overrides = store
        .expression_overlay(
            copied_reference
                .context
                .expression_overlay
                .expect("rebased context must keep the expression dimension"),
        )
        .expect("copied expression overlay should exist")
        .overrides
        .clone();
    let override_for = |site_id| {
        copied_overrides
            .iter()
            .find(|(candidate, _)| *candidate == site_id)
            .map(|(_, expression)| *expression)
    };

    assert_eq!(
        override_for(source_site),
        Some(retained_override),
        "a retained contribution-source root keeps its original site override"
    );
    assert_eq!(
        override_for(site_site),
        Some(retained_override),
        "a retained slot-site root keeps its original site override"
    );
    assert!(
        override_for(dropped_site).is_none(),
        "an unreferenced site must not keep its override"
    );
}

#[test]
fn copied_context_rebases_every_copy_of_a_reused_template() {
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();

    let overridden = bool_expression(&mut expressions, &mut const_values, false);

    let shared_node;
    let shared_template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        shared_node = builder.push_dynamic_expression_node(
            bool_expression(&mut expressions, &mut const_values, true),
            TemplateSegmentOrigin::Body,
            None,
        );
        builder.finish_template(
            shared_node,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::empty(),
            None,
        )
    };
    let shared_site = match &store
        .get_node(shared_node)
        .expect("shared dynamic node should exist")
        .kind
    {
        TemplateIrNodeKind::DynamicExpression { site_id, .. } => *site_id,
        other => panic!("expected DynamicExpression, found {other:?}"),
    };

    let expression_overlay = store
        .allocate_expression_overlay(TirExpressionOverlay {
            overrides: vec![(shared_site, overridden)],
        })
        .expect("expression overlay should allocate");
    let context = TemplateViewContext {
        expression_overlay: Some(expression_overlay),
        slot_resolution: None,
    };
    let source_root = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let first = builder.push_child_template_node_with_reference(
            TemplateTirChildReference::new(shared_template, TemplateTirPhase::Composed, context),
            None,
        );
        let second = builder.push_child_template_node_with_reference(
            TemplateTirChildReference::new(shared_template, TemplateTirPhase::Composed, context),
            None,
        );
        builder.push_sequence_node(vec![first, second], None)
    };

    let mut copy_state = TirCopyState::new();
    let copied_root =
        copy_tir_subtree_with_active_slot_plan(source_root, None, &mut store, &mut copy_state)
            .expect("context-rebasing copy should succeed");

    let copied_children = match &store
        .get_node(copied_root)
        .expect("copied root should exist")
        .kind
    {
        TemplateIrNodeKind::Sequence { children } => children.clone(),
        other => panic!("expected copied sequence, got {other:?}"),
    };
    assert_eq!(copied_children.len(), 2);

    let mut copied_sites = Vec::new();
    let mut total_overrides = Vec::new();
    for child in &copied_children {
        let (reference, copied_template) = match &store
            .get_node(*child)
            .expect("copied child node should exist")
            .kind
        {
            TemplateIrNodeKind::ChildTemplate { reference } => (reference, reference.root),
            other => panic!("expected copied child node, got {other:?}"),
        };
        let copied_template_root = store
            .get_template(copied_template)
            .expect("copied child template should exist")
            .root;
        let copied_site = match &store
            .get_node(copied_template_root)
            .expect("copied dynamic node should exist")
            .kind
        {
            TemplateIrNodeKind::DynamicExpression { site_id, .. } => *site_id,
            other => panic!("expected copied DynamicExpression, found {other:?}"),
        };
        let copied_overrides = store
            .expression_overlay(
                reference
                    .context
                    .expression_overlay
                    .expect("copied reference must keep the expression dimension"),
            )
            .expect("copied expression overlay should exist")
            .overrides
            .clone();
        assert_eq!(
            copied_overrides,
            vec![(copied_site, overridden)],
            "the copied reference overlay must map its fresh site to the override"
        );
        copied_sites.push(copied_site);
        total_overrides.extend(copied_overrides);
    }
    assert_ne!(copied_sites[0], copied_sites[1]);
    assert!(copied_sites.iter().all(|site_id| *site_id != shared_site));
    assert_eq!(total_overrides.len(), 2);
    assert!(
        total_overrides
            .iter()
            .all(|(site_id, expression)| *site_id != shared_site && *expression == overridden),
        "every fresh copy of a reused source site keeps the override"
    );
}

#[test]
fn copy_depth_exceeds_the_old_u16_boundary_without_wrapping() {
    let mut state = TirCopyState::new();
    let beyond_u16 = usize::from(u16::MAX) + 1;
    for _ in 0..beyond_u16 {
        state.enter_depth();
    }
    state.record_text_node(1);
    assert_eq!(state.summary.max_depth, beyond_u16);
}

#[test]
fn scope_lookup_selects_record_ranges_across_nested_scopes() {
    let source = ExpressionSiteId::new(0);
    let other_source = ExpressionSiteId::new(1);
    let mut identities = FxHashMap::default();

    // A recording pass numbers every copied identity in recording order, and a
    // scope owns the half-open record range it was active for. The root records
    // before and after a nested copy and again after a sibling copy, so a shared
    // identity's destinations interleave with descendant scopes instead of
    // arriving in ascending scope order.
    let root_scope = CopyIdentityScope {
        start_record: 0,
        end_record: 6,
    };
    let first_child_scope = CopyIdentityScope {
        start_record: 1,
        end_record: 2,
    };
    let sibling_scope = CopyIdentityScope {
        start_record: 3,
        end_record: 5,
    };
    let grandchild_scope = CopyIdentityScope {
        start_record: 4,
        end_record: 5,
    };
    let empty_scope = CopyIdentityScope {
        start_record: 6,
        end_record: 7,
    };

    record_copied_identity(&mut identities, 0, source, ExpressionSiteId::new(10));
    record_copied_identity(&mut identities, 1, source, ExpressionSiteId::new(11));
    record_copied_identity(&mut identities, 2, source, ExpressionSiteId::new(12));
    record_copied_identity(&mut identities, 3, source, ExpressionSiteId::new(13));
    record_copied_identity(&mut identities, 4, source, ExpressionSiteId::new(14));
    record_copied_identity(&mut identities, 5, source, ExpressionSiteId::new(15));
    record_copied_identity(&mut identities, 2, other_source, ExpressionSiteId::new(20));

    let selected = |identity: ExpressionSiteId, scope: CopyIdentityScope| {
        identities
            .get(&identity)
            .expect("recorded source identity should have destinations")
            .iter_in_scope(scope)
            .map(ExpressionSiteId::index)
            .collect::<Vec<_>>()
    };

    assert_eq!(
        selected(source, root_scope),
        vec![10, 11, 12, 13, 14, 15],
        "a root scope must include every nested copy of a reused source identity in record order"
    );
    assert_eq!(
        selected(source, first_child_scope),
        vec![11],
        "a nested scope must select only its own copy"
    );
    assert_eq!(
        selected(source, sibling_scope),
        vec![13, 14],
        "a sibling scope must select its own copies and those of its descendants"
    );
    assert_eq!(
        selected(source, grandchild_scope),
        vec![14],
        "a grandchild scope must not select its parent's copies"
    );
    assert_eq!(
        selected(source, empty_scope),
        Vec::<usize>::new(),
        "a scope that recorded nothing must select nothing"
    );
    assert_eq!(
        selected(
            source,
            CopyIdentityScope {
                start_record: 5,
                end_record: 6,
            }
        ),
        vec![15],
        "a range start is inclusive and a range end is exclusive"
    );
    assert_eq!(
        selected(
            source,
            CopyIdentityScope {
                start_record: 6,
                end_record: 6,
            }
        ),
        Vec::<usize>::new(),
        "an empty range must select nothing"
    );

    assert_eq!(
        selected(other_source, root_scope),
        vec![20],
        "a scoped lookup must not leak destinations across source identities"
    );
    assert_eq!(
        selected(other_source, first_child_scope),
        Vec::<usize>::new(),
        "a single-destination identity recorded outside the range stays excluded"
    );
}

#[test]
fn shared_identity_recorded_after_nested_scopes_appends_in_record_order() {
    // A parent that records a shared identity after every nested copy used to
    // force an ordered insertion at the front of the destination list: the
    // parent's scope number is lower than each child's while its records arrive
    // later, so the insertion shifted every earlier destination and made the
    // pass quadratic in the number of copies. Record order is now list order, so
    // the same interleaving appends, and the root slice still covers both the
    // parent's and every child's copies.
    const NESTED_COPIES: usize = 1024;

    let source = ExpressionSiteId::new(0);
    let mut identities = FxHashMap::default();
    let mut child_scopes = Vec::with_capacity(NESTED_COPIES);
    let root_start = 0;
    let mut record = root_start;

    for index in 0..NESTED_COPIES {
        let child_start = record;
        record_copied_identity(
            &mut identities,
            record,
            source,
            ExpressionSiteId::new(index),
        );
        record += 1;
        child_scopes.push(CopyIdentityScope {
            start_record: child_start,
            end_record: record,
        });

        // The enclosing scope records the same source after the nested copy
        // finishes; under scope-sorted insertion this landed in front of every
        // earlier destination.
        record_copied_identity(
            &mut identities,
            record,
            source,
            ExpressionSiteId::new(NESTED_COPIES + index),
        );
        record += 1;
    }

    let selected = |scope: CopyIdentityScope| {
        identities
            .get(&source)
            .expect("the shared source identity should have destinations")
            .iter_in_scope(scope)
            .map(ExpressionSiteId::index)
            .collect::<Vec<_>>()
    };

    let root_scope = CopyIdentityScope {
        start_record: root_start,
        end_record: record,
    };
    let all_copies = selected(root_scope);
    assert_eq!(all_copies.len(), NESTED_COPIES * 2);
    assert!(
        all_copies.starts_with(&[0, NESTED_COPIES, 1, NESTED_COPIES + 1]),
        "the root selection stays in the order the copies were recorded"
    );
    assert_eq!(
        all_copies.last().copied(),
        Some(NESTED_COPIES * 2 - 1),
        "the root selection must include the last enclosing-scope copy"
    );

    for (index, scope) in child_scopes.iter().copied().enumerate() {
        assert_eq!(
            selected(scope),
            vec![index],
            "each nested scope must select exactly its own destination"
        );
    }
}

#[test]
fn copied_context_rebases_shared_site_across_nested_and_enclosing_scopes() {
    let mut store = TemplateIrStore::new();
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();

    let overridden = bool_expression(&mut expressions, &mut const_values, false);

    // The source site is used inside the child template and again by the root
    // node after the child reference. Copying the root therefore records the
    // shared identity once inside the nested template scope and once again in
    // the enclosing scope afterwards.
    let shared_node;
    let shared_template = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        shared_node = builder.push_dynamic_expression_node(
            bool_expression(&mut expressions, &mut const_values, true),
            TemplateSegmentOrigin::Body,
            None,
        );
        builder.finish_template(
            shared_node,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::empty(),
            None,
        )
    };
    let shared_site = match &store
        .get_node(shared_node)
        .expect("shared dynamic node should exist")
        .kind
    {
        TemplateIrNodeKind::DynamicExpression { site_id, .. } => *site_id,
        other => panic!("expected DynamicExpression, found {other:?}"),
    };

    let expression_overlay = store
        .allocate_expression_overlay(TirExpressionOverlay {
            overrides: vec![(shared_site, overridden)],
        })
        .expect("expression overlay should allocate");
    let reference_context = TemplateViewContext {
        expression_overlay: Some(expression_overlay),
        slot_resolution: None,
    };

    let parent_site_node = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::DynamicExpression {
            expression: bool_expression(&mut expressions, &mut const_values, true),
            origin: TemplateSegmentOrigin::Body,
            site_id: shared_site,
        },
        None,
    ));
    let source_root = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let child = builder.push_child_template_node_with_reference(
            TemplateTirChildReference::new(
                shared_template,
                TemplateTirPhase::Composed,
                reference_context,
            ),
            None,
        );
        builder.push_sequence_node(vec![child, parent_site_node], None)
    };

    let mut copy_state = TirCopyState::new();
    let copied_root =
        copy_tir_subtree_with_active_slot_plan(source_root, None, &mut store, &mut copy_state)
            .expect("context-rebasing copy should succeed");

    let copied_children = match &store
        .get_node(copied_root)
        .expect("copied root should exist")
        .kind
    {
        TemplateIrNodeKind::Sequence { children } => children.clone(),
        other => panic!("expected copied sequence, got {other:?}"),
    };
    assert_eq!(copied_children.len(), 2);
    let copied_reference = match &store
        .get_node(copied_children[0])
        .expect("copied child node should exist")
        .kind
    {
        TemplateIrNodeKind::ChildTemplate { reference } => *reference,
        other => panic!("expected copied child node, got {other:?}"),
    };
    let copied_parent_site = match &store
        .get_node(copied_children[1])
        .expect("copied enclosing node should exist")
        .kind
    {
        TemplateIrNodeKind::DynamicExpression { site_id, .. } => *site_id,
        other => panic!("expected copied enclosing DynamicExpression, got {other:?}"),
    };
    assert_ne!(
        copied_parent_site, shared_site,
        "the enclosing scope must mint a fresh site for its copy"
    );

    let copied_child_root = store
        .get_template(copied_reference.root)
        .expect("copied child template should exist")
        .root;
    let copied_child_site = match &store
        .get_node(copied_child_root)
        .expect("copied child dynamic node should exist")
        .kind
    {
        TemplateIrNodeKind::DynamicExpression { site_id, .. } => *site_id,
        other => panic!("expected copied child DynamicExpression, got {other:?}"),
    };
    let child_overrides = store
        .expression_overlay(
            copied_reference
                .context
                .expression_overlay
                .expect("copied reference context must keep the expression dimension"),
        )
        .expect("copied child expression overlay should exist")
        .overrides
        .clone();
    assert_eq!(
        child_overrides,
        vec![(copied_child_site, overridden)],
        "the nested scope must rebase only its own copy"
    );
    assert_ne!(copied_child_site, shared_site);
    assert_ne!(
        copied_child_site, copied_parent_site,
        "the nested scope must not absorb the enclosing scope's copy"
    );
}

#[test]
fn copied_supplied_guard_records_control_flow_in_the_copy_summary() {
    let mut store = TemplateIrStore::new();
    let body = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Sequence { children: vec![] },
        None,
    ));
    let guard = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::SuppliedGuard {
            key: SlotKey::Default,
            body,
        },
        None,
    ));

    let mut copy_state = TirCopyState::new();
    let copied = copy_tir_subtree_with_active_slot_plan(guard, None, &mut store, &mut copy_state)
        .expect("guard subtree copy should succeed");

    assert!(
        matches!(
            store.get_node(copied).map(|node| &node.kind),
            Some(TemplateIrNodeKind::SuppliedGuard { key: SlotKey::Default, body: copied_body })
                if *copied_body != body
        ),
        "the copy must be a guard on the same key with its own body"
    );
    // Derived fills publish this summary, so it must match `summarize_existing_root`.
    assert!(
        copy_state.summary.has_control_flow(),
        "a copied guard makes output conditional, like a recomputed guard summary"
    );
}
