//! Focused unit tests for runtime slot-site node authority.
//!
//! WHAT: protects plan-qualified contribution markers and slot defaults.
//!       Integration cases own visible output.
//! WHY: these facts live in the TIR store and cannot be inspected from
//!      rendered strings.

use super::super::types::RuntimeSlotContributionSourceDraft;
use super::RuntimeWrapperSitePlanBuilder;
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringValue, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::{SlotKey, Style, TemplateType};
use crate::compiler_frontend::ast::templates::template_slots::RuntimeSlotContributionSourceId;
use crate::compiler_frontend::ast::templates::tir::refs::TemplateTirChildReference;
use crate::compiler_frontend::ast::templates::tir::{
    ConstructionOutput, TemplateIrBuilder, TemplateIrId, TemplateIrNode, TemplateIrNodeId,
    TemplateIrNodeKind, TemplateIrStore, TemplateIrSummary, TemplateSlotContributionSourcePlan,
    TemplateSlotPlan, TemplateSlotPlanId, TemplateTirPhase, TemplateViewContext,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailureKind;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::symbols::string_interning::StringTable;

fn assert_authority_error<T>(result: Result<T, TemplateError>, context: &str, owner_marker: &str) {
    let error = match result {
        Ok(_) => panic!("{context} must fail"),
        Err(error) => error,
    };
    match error {
        TemplateError::DeferredConstruction(_) | TemplateError::DirectiveOperand(_) => {
            panic!("unexpected unresolved construction in prepared template test")
        }
        TemplateError::Budget(exhaustion) => {
            panic!("expected broken authority, got budget refusal: {exhaustion:?}")
        }
        TemplateError::Infrastructure(error) => {
            let error = &error.primary;
            assert_eq!(error.kind, InfrastructureFailureKind::Internal);
            assert!(
                error.message.contains(owner_marker),
                "{context} should be rejected by the {owner_marker} owner, got: {}",
                error.message,
            );
        }
        TemplateError::Diagnostic(_)
        | TemplateError::NonConstantReferenceInConstant(_)
        | TemplateError::Diagnostics(_) => {
            panic!("{context} must be an infrastructure error, not a user diagnostic",);
        }
    }
}

fn push_slot_plan(store: &mut TemplateIrStore) -> TemplateSlotPlanId {
    store.push_slot_plan(TemplateSlotPlan {
        contribution_sources: vec![],
        slot_sites: vec![],
    })
}

fn contribution_fill(store: &mut TemplateIrStore, plan: TemplateSlotPlanId) -> TemplateIrNodeId {
    store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::RuntimeSlotContributionSource {
            plan,
            source: RuntimeSlotContributionSourceId(0),
            control_flow: false,
        },
        None,
    ))
}

#[test]
fn slot_site_without_routed_source_carries_occurrence_default() {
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

    let wrapper_id = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let slot = builder.push_slot_node_with_default(SlotKey::Default, default, None);
        builder.finish_template(
            slot,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::empty(),
            None,
        )
    };
    let wrapper_root = store
        .get_template(wrapper_id)
        .expect("wrapper template exists")
        .root;
    let plan = push_slot_plan(&mut store);
    let sites = RuntimeWrapperSitePlanBuilder {
        sources: &[],
        slot_plan_id: plan,
        store: &mut store,
    }
    .build_slot_sites(wrapper_root, ConstructionOutput::Text)
    .expect("default-only wrapper should plan its site");

    assert_eq!(sites.len(), 1);
    match &store
        .get_node(sites[0].render_root)
        .expect("site render root exists")
        .kind
    {
        TemplateIrNodeKind::Slot { placeholder } => {
            assert_eq!(placeholder.key, SlotKey::Default);
            assert_eq!(
                placeholder.default,
                Some(default),
                "the site root must retain this occurrence's own fallback"
            );
        }
        _ => panic!("an unrouted default site must carry its occurrence fallback"),
    }
}

#[test]
fn routed_source_suppresses_slot_site_default() {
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

    let wrapper_id = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        let slot = builder.push_slot_node_with_default(SlotKey::Default, default, None);
        builder.finish_template(
            slot,
            Style::default(),
            TemplateType::String,
            TemplateIrSummary::empty(),
            None,
        )
    };
    let wrapper_root = store
        .get_template(wrapper_id)
        .expect("wrapper template exists")
        .root;
    let plan = push_slot_plan(&mut store);
    let source_root = contribution_fill(&mut store, plan);
    let sources = vec![RuntimeSlotContributionSourceDraft {
        source: TemplateSlotContributionSourcePlan {
            output: ConstructionOutput::Text,
            source: RuntimeSlotContributionSourceId(0),
            target: SlotKey::Default,
            render_root: source_root,
            span: None,
        },
        control_flow: false,
    }];
    let sites = RuntimeWrapperSitePlanBuilder {
        sources: &sources,
        slot_plan_id: plan,
        store: &mut store,
    }
    .build_slot_sites(wrapper_root, ConstructionOutput::Text)
    .expect("routed wrapper should plan its site");

    assert_eq!(sites.len(), 1);
    assert!(
        node_contains_contribution(sites[0].render_root, &store, plan),
        "a routed source must replace the occurrence default even when it emits empty"
    );
    assert!(
        !matches!(
            store
                .get_node(sites[0].render_root)
                .expect("site render root exists")
                .kind,
            TemplateIrNodeKind::Slot { .. }
        ),
        "the default fallback must not survive a routed contribution"
    );
}

fn node_contains_contribution(
    node_id: TemplateIrNodeId,
    store: &TemplateIrStore,
    plan: TemplateSlotPlanId,
) -> bool {
    node_contains_runtime_source(node_id, store, plan, RuntimeSlotContributionSourceId(0))
}

fn node_contains_runtime_source(
    node_id: TemplateIrNodeId,
    store: &TemplateIrStore,
    plan: TemplateSlotPlanId,
    source: RuntimeSlotContributionSourceId,
) -> bool {
    let Some(node) = store.get_node(node_id) else {
        return false;
    };

    match &node.kind {
        TemplateIrNodeKind::RuntimeSlotContributionSource {
            plan: marker_plan,
            source: marker_source,
            ..
        } => *marker_plan == plan && *marker_source == source,
        TemplateIrNodeKind::Sequence { children } => children
            .iter()
            .any(|child| node_contains_runtime_source(*child, store, plan, source)),
        TemplateIrNodeKind::Conditional { body, .. } => {
            node_contains_runtime_source(*body, store, plan, source)
        }
        TemplateIrNodeKind::Loop {
            body,
            aggregate_wrapper,
            ..
        } => {
            node_contains_runtime_source(*body, store, plan, source)
                || aggregate_wrapper.is_some_and(|wrapper| {
                    node_contains_runtime_source(wrapper, store, plan, source)
                })
        }
        TemplateIrNodeKind::ChildTemplate { reference } => {
            store.get_template(reference.root).is_some_and(|template| {
                node_contains_runtime_source(template.root, store, plan, source)
            })
        }
        _ => false,
    }
}

#[test]
fn missing_same_store_child_template_is_an_authority_error() {
    let mut store = TemplateIrStore::new();
    let same_store_missing_template = TemplateTirChildReference::new(
        TemplateIrId::new(99),
        TemplateTirPhase::Parsed,
        TemplateViewContext::default(),
    );
    let child_node = {
        let mut builder = TemplateIrBuilder::new(&mut store);
        builder.push_child_template_node_with_reference(same_store_missing_template, None)
    };
    let plan = push_slot_plan(&mut store);

    let result = RuntimeWrapperSitePlanBuilder {
        sources: &[],
        slot_plan_id: plan,
        store: &mut store,
    }
    .build_slot_sites(child_node, ConstructionOutput::Text);

    assert_authority_error(
        result,
        "missing same-store child template",
        "missing child template",
    );
}
