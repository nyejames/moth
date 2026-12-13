//! TIR slot-plan handoff helpers.
//!
//! WHAT: owns the TIR-side representation of AST-prepared runtime slot
//! application plans.
//!
//! WHY: slot routing still belongs to AST template planning. TIR should carry
//! the already-routed source and site plans behind a typed side-table ID so
//! later folding and HIR handoff can consume slot applications without
//! rediscovering or re-routing slots.

use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::SlotKey;
use crate::compiler_frontend::ast::templates::template_slots::{
    RuntimeSlotContributionSourceId, RuntimeSlotSiteId,
};
use crate::compiler_frontend::ast::templates::tir::construction_output::ConstructionOutput;
use crate::compiler_frontend::ast::templates::tir::contribution_shape::ContributionShape;
use crate::compiler_frontend::ast::templates::tir::copy_state::TirCopyState;
use crate::compiler_frontend::ast::templates::tir::ids::{TemplateIrNodeId, TemplateSlotPlanId};
use crate::compiler_frontend::ast::templates::tir::node::{TemplateIrNode, TemplateIrNodeKind};
use crate::compiler_frontend::ast::templates::tir::slot_layout::template_has_runtime_slot_plan;
use crate::compiler_frontend::ast::templates::tir::store::TemplateIrStore;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::source::SourceSpan;

/// TIR side-table entry for a slot-routing plan.
///
/// WHAT: stores TIR-rendered contribution source plans and slot-site plans for
/// a runtime slot application. The wrapper plan itself is the owning
/// `TemplateIr` root that references this side-table entry through
/// `TemplateIr::runtime_slot_plan`.
/// WHY: AST handoff materialization turns this routed plan into the owned slot-application
///      handoff HIR consumes, without re-running slot routing.
#[derive(Clone, Debug)]
pub(crate) struct TemplateSlotPlan {
    /// TIR-rendered contribution source plans, one per runtime contribution.
    pub(crate) contribution_sources: Vec<TemplateSlotContributionSourcePlan>,

    /// TIR-rendered slot-site plans, one per wrapper placeholder occurrence.
    pub(crate) slot_sites: Vec<TemplateSlotSitePlan>,
}

/// TIR-side plan for one runtime slot contribution source.
///
/// WHAT: stores the source accumulator metadata plus a TIR root for the render
/// pieces that fill that accumulator.
/// WHY: source rendering is the next consumer-facing unit after routing. Keeping
/// it in TIR lets later HIR handoff avoid rebuilding render plans from AST
/// pieces.
#[derive(Clone, Debug)]
pub(crate) struct TemplateSlotContributionSourcePlan {
    pub(crate) source: RuntimeSlotContributionSourceId,
    pub(crate) target: SlotKey,
    pub(crate) output: ConstructionOutput,
    pub(crate) render_root: TemplateIrNodeId,
    pub(crate) span: Option<SourceSpan>,
}

/// TIR-side plan for one concrete runtime slot site.
///
/// WHAT: stores the site identity, slot key and a single TIR render root.
/// WHY: contribution splices are TIR nodes, including when they sit directly
///      in a site, so a parallel piece list would be a second representation.
#[derive(Clone, Debug)]
pub(crate) struct TemplateSlotSitePlan {
    pub(crate) site: RuntimeSlotSiteId,
    pub(crate) key: SlotKey,
    pub(crate) output: ConstructionOutput,
    pub(crate) render_root: TemplateIrNodeId,
    pub(crate) span: Option<SourceSpan>,
}

/// Borrowed render roots of one runtime slot plan, in traversal order.
///
/// WHAT: reports every contribution-source render root followed by every slot-site render root
///       as one iterator borrowing the plan's own storage.
/// WHY: readers that must visit the plan's roots (pending-intake detection, overlay collection
///      and TIR mutation walks) should not allocate a fresh root vector per read when the plan
///      already owns the roots.
pub(crate) fn runtime_slot_plan_roots<'store>(
    store: &'store TemplateIrStore,
    slot_plan_id: TemplateSlotPlanId,
) -> Result<impl Iterator<Item = TemplateIrNodeId> + 'store, InfrastructureFailure> {
    let slot_plan = store.get_slot_plan(slot_plan_id).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "TIR runtime slot-plan root lookup referenced a missing slot plan.",
        )
    })?;

    Ok(slot_plan
        .contribution_sources
        .iter()
        .map(|source| source.render_root)
        .chain(slot_plan.slot_sites.iter().map(|site| site.render_root)))
}

pub(super) fn convert_runtime_slot_site(
    plan: TemplateSlotPlanId,
    site: RuntimeSlotSiteId,
    store: &mut TemplateIrStore,
    copy_state: &mut TirCopyState,
    span: Option<SourceSpan>,
) -> TemplateIrNodeId {
    copy_state.record_runtime_slot_site(plan, site);

    store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::RuntimeSlotSite { plan, site },
        span,
    ))
}

/// Plants one plan-qualified contribution-source marker.
///
/// WHAT: constructs the only TIR splice representation used by runtime slot
///       site planning. The marker always carries the active slot plan and the
///       authored contribution facts it replaced.
/// WHY: a marker without a plan cannot be checked against its owning source
///      list, and nested plans may reuse the same local source index. The shape
///      and control-flow class travel on the marker because recursive named
///      composition can splice it into wrappers long after the source drafts
///      that knew the authored node are out of reach.
pub(crate) fn push_runtime_slot_contribution_source(
    store: &mut TemplateIrStore,
    plan: TemplateSlotPlanId,
    source: RuntimeSlotContributionSourceId,
    shape: ContributionShape,
    control_flow: bool,
    span: Option<SourceSpan>,
) -> TemplateIrNodeId {
    store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::RuntimeSlotContributionSource {
            plan,
            source,
            shape,
            control_flow,
        },
        span,
    ))
}

// ---------------------------------------------------------------------------
//  Slot-to-RuntimeSlotSite conversion
// ---------------------------------------------------------------------------

/// Converts `Slot` nodes in a TIR tree into `RuntimeSlotSite` nodes.
///
/// WHAT: walks the TIR tree starting at `root_node_id` in document order and
/// replaces each `Slot` node in-place with a `RuntimeSlotSite` node. The
/// matching site is found via the cursor in `copy_state`, which advances as each
/// slot is converted.
///
/// `ChildTemplate` nodes are recursed into so nested slots inside child
/// templates are converted in the same document-order pass. A child template
/// that already owns a runtime slot plan is a leaf: its slots belong to that
/// plan's sites, and this enclosing plan must not assign its own. Closed
/// placeholders are fixed fallbacks and stay as slot nodes. When a child
/// template has slots converted, its `TemplateIr.summary` is recomputed from
/// the converted tree.
///
/// WHY: after materializing a scratch wrapper tree with `Slot` nodes still
/// intact (for site-draft collection), this conversion replaces them with the
/// resolved `RuntimeSlotSite` nodes in-place, keeping the scratch tree as the
/// single source for the final wrapper tree.
///
/// Returns `true` when at least one `Slot` node was converted in this subtree.
pub(crate) fn convert_tir_tree_to_active_slot_plan(
    root_node_id: TemplateIrNodeId,
    slot_plan_id: TemplateSlotPlanId,
    slot_sites: &[TemplateSlotSitePlan],
    store: &mut TemplateIrStore,
    copy_state: &mut TirCopyState,
) -> Result<bool, TemplateError> {
    let node_kind = store
        .get_node(root_node_id)
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "TIR active-slot conversion: node ID was not present in the store.",
            )
        })?
        .kind
        .clone();

    let converted = match node_kind {
        // Composition resolves every guard against the receiving application's routed
        // presence before an active plan exists: the runtime plan's guard pass fixes the
        // wrapper tree, and constant expansion fixes the routed tree. A guard here means
        // one of those passes skipped a tree that this conversion then reached, which is
        // a compiler invariant violation rather than authored input.
        TemplateIrNodeKind::SuppliedGuard { .. } => {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "TIR active-slot conversion encountered an unresolved supplied guard.",
            )
            .into());
        }

        TemplateIrNodeKind::Slot { placeholder } => {
            if placeholder.closed {
                return Ok(false);
            }

            let site_id = copy_state
                .next_runtime_slot_site_for_key_in_sites(
                    slot_plan_id,
                    &placeholder.key,
                    slot_sites,
                )
                .ok_or_else(|| {
                    InfrastructureFailure::internal(CompilerStage::AstConstruction,
                        "TIR active-slot conversion: no matching site found for a slot placeholder.",
                    )
                })?;

            store.node_mut(root_node_id)?.kind = TemplateIrNodeKind::RuntimeSlotSite {
                plan: slot_plan_id,
                site: site_id,
            };

            true
        }

        TemplateIrNodeKind::Sequence { children } => {
            let mut any_converted = false;
            for child_id in children {
                any_converted |= convert_tir_tree_to_active_slot_plan(
                    child_id,
                    slot_plan_id,
                    slot_sites,
                    store,
                    copy_state,
                )?;
            }
            any_converted
        }

        TemplateIrNodeKind::ChildTemplate { reference, .. } => {
            let child_template_id = reference.root;

            let child_template = store.get_template(child_template_id).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "TIR active-slot conversion: child template ID was not present in the store.",
                )
            })?;

            // A runtime-plan child owns its own occurrences. This walk belongs to an
            // enclosing plan and must not assign its sites to occurrences inside that
            // application. A constant-composed child is not a leaf: its closed
            // placeholders are skipped individually and its open contribution slots
            // still belong to this plan.
            if template_has_runtime_slot_plan(child_template) {
                return Ok(false);
            }

            let child_root = child_template.root;

            let child_converted = convert_tir_tree_to_active_slot_plan(
                child_root,
                slot_plan_id,
                slot_sites,
                store,
                copy_state,
            )?;

            if child_converted {
                let child_root = store
                    .get_template(child_template_id)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(CompilerStage::AstConstruction,
                            "TIR active-slot conversion: child template ID was not present in the store.",
                        )
                    })?
                    .root;
                let derived_child_template_id = store.push_structurally_derived_template(
                    child_template_id,
                    child_root,
                    crate::compiler_frontend::ast::templates::tir::DerivedTemplateMetadata::preserve_source(),
                )?;
                store.replace_child_template_reference(root_node_id, derived_child_template_id)?;
            }

            child_converted
        }

        TemplateIrNodeKind::Conditional { body, .. } => {
            convert_tir_tree_to_active_slot_plan(body, slot_plan_id, slot_sites, store, copy_state)?
        }

        TemplateIrNodeKind::Loop {
            body,
            aggregate_wrapper,
            ..
        } => {
            let mut any_converted = convert_tir_tree_to_active_slot_plan(
                body,
                slot_plan_id,
                slot_sites,
                store,
                copy_state,
            )?;
            if let Some(aggregate_wrapper_id) = aggregate_wrapper {
                any_converted |= convert_tir_tree_to_active_slot_plan(
                    aggregate_wrapper_id,
                    slot_plan_id,
                    slot_sites,
                    store,
                    copy_state,
                )?;
            }
            any_converted
        }

        TemplateIrNodeKind::Text { .. }
        | TemplateIrNodeKind::DynamicExpression { .. }
        | TemplateIrNodeKind::AggregateOutput
        | TemplateIrNodeKind::InsertContribution { .. }
        | TemplateIrNodeKind::RuntimeSlotSite { .. }
        | TemplateIrNodeKind::RuntimeSlotContributionSource { .. } => false,
        // A retained position has no children to convert and keeps its authored position.
        TemplateIrNodeKind::RetainedNumericIntake(_) | TemplateIrNodeKind::Provenance(_) => false,
    };

    Ok(converted)
}
