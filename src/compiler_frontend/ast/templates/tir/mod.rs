//! AST-local Template IR for one module-scoped template store.
//!
//! `TemplateIrStore` owns the TIR arenas, overlay payloads and occurrence
//! counters. Typed IDs and durable references index that store. HIR receives
//! only folded values or neutral owned runtime data, never TIR.
//!
//! ## View contract
//!
//! `TirViewIdentity` is the complete read identity:
//!
//! ```text
//! root + phase + TemplateViewContext
//! ```
//!
//! `TemplateViewContext` carries `expression_overlay`, `slot_resolution`, and
//! `wrapper_context` by value. `TirView` is the sole structural read surface
//! and owns structural-child, wrapper, resolved-source, helper, and
//! nested-value transitions.
//!
//! ## Construction
//!
//! `construction_context.rs` records authored positions. `construction_output.rs`
//! establishes a receiver from declared types or early text evidence. When the
//! receiver is unresolved, template completion joins contribution evidence.
//! `numeric_intake.rs` holds recipes that need replay before their expressions
//! and roles can be installed. Published output contracts are always resolved.
//!
//! ## Phase and final reducers
//!
//! ```text
//! Parsed -> Composed -> Formatted -> Finalized
//! ```
//!
//! `preparation.rs` performs the exhaustive semantic preparation for an exact
//! view. `fold_prepared_template` is the sole prepared constant-fold entry.
//! `handoff_materialization.rs` builds prepared owned runtime handoffs for the
//! neutral `runtime_handoff` payloads consumed by HIR.
//!
//! ## Module map
//!
//! | Module | Responsibility |
//! |---|---|
//! | `ids.rs` | Typed module-local IDs for TIR arenas and occurrences |
//! | `refs.rs` | Thin durable root/phase/context references |
//! | `overlays.rs` | Value-carried view context and overlay payloads |
//! | `view.rs` | Exact `TirView` identity, reads, and structural/nested-value transitions |
//! | `store.rs` | One module-scoped store for TIR arenas, overlays, and side tables |
//! | `store/control_flow.rs` | Checked control-flow lookup and body mutation |
//! | `store/slot_plans.rs` | Slot-plan reservation, commit validation and lookup |
//! | `store/overlays.rs` | Checked overlay allocation |
//! | `node.rs` | TIR roots and structural node kinds |
//! | `summary.rs` | Cheap shape and capacity metadata |
//! | `construction_context.rs` | Parser-facing emission and authored contribution evidence |
//! | `construction_output.rs` | Early receiver selection and completed contribution roles |
//! | `render_unit.rs` | Construct branch and aggregate render-unit roots |
//! | `formatter_view.rs` | Adapt formatter input/output to TIR views |
//! | `slot_layout.rs` | One cycle-guarded slot-schema and placeholder-occurrence walk |
//! | `slot_composition/` | Apply receiving wrappers and route slot contributions |
//! | `slot_plan.rs` | Store-owned runtime slot site and source plans |
//! | `wrapper_sets.rs` | Compose wrapper sets and build wrapper contexts |
//! | `contribution_shape.rs` | Share child and control-flow contribution decisions |
//! | `copy_state.rs` and `subtree_copy.rs` | Copy module-local derived subtrees for runtime slot planning |
//! | `expression_constness.rs` | Shared expression constness, exact branch/loop overlay payload selection and the narrow runtime-contribution structural query |
//! | `expression_sites.rs` | Walk expression payloads through exact TIR views and nested expression values |
//! | `numeric_intake.rs` | Retained numeric template intakes, their pending items and authored install positions |
//! | `expression_overlays.rs` | Collect structural/effective expression overlays and precedence |
//! | `preparation.rs` | Sole exhaustive semantic preparation owner |
//! | `fold/` | Prepared fold entries, the insertion-aware reducer, control flow, wrappers and estimates |
//! | `handoff_materialization.rs` | Build prepared owned runtime-handoff payloads |
//! | `tests/` | Focused TIR invariant tests |
//!
//! Only this module selects the narrow `pub(crate)` surface used by the AST
//! template stages.

// -------------------------
//  Submodules
// -------------------------

mod contribution_shape;
mod copy_state;
mod expression_constness;
mod expression_overlays;
mod expression_sites;
mod ids;
mod numeric_intake;
mod subtree_copy;

mod construction_context;
mod construction_output;
mod fold;
mod formatter_view;
mod handoff_materialization;
mod node;
mod overlays;
mod preparation;
pub(crate) mod public_const_rebuild;
pub(crate) mod refs;
mod render_unit;
mod slot_composition;
mod slot_layout;
mod slot_plan;
mod store;
mod summary;
mod view;
mod wrapper_sets;

#[cfg(test)]
mod tests;

// -------------------------
//  Re-exports
// -------------------------

pub(crate) use ids::{
    ExpressionSiteId, NumericTemplateIntakeSiteId, SlotOccurrenceId, TemplateIrId,
    TemplateIrNodeId, TemplateSlotPlanId, TemplateWrapperSetId,
};

pub(crate) use numeric_intake::{
    ClaimedTemplateOperand, NumericTemplateIntakePosition, PendingNumericTemplateIntake,
    RangeOperandSlot,
};

pub(crate) use expression_overlays::{
    OrdinaryTemplateCalls, ReachableExpressionRoot,
    collect_effective_tir_expression_overlay_payloads, collect_reachable_expression_sites,
    replace_expression_overlay_entries,
};
pub(crate) use expression_sites::{
    LoopFailureSite, TemplatePayload, walk_tir_view_expression_payloads,
    walk_tir_view_failure_payloads,
};

#[cfg(test)]
pub(crate) use node::TemplateLoopHeaderExpressionSites;
pub(crate) use node::{
    RetainedControlFlowRenderUnit, RetainedNumericIntakeRole, TemplateIr, TemplateIrNode,
    TemplateIrNodeKind,
};
#[cfg(test)]
pub(crate) use store::MalformedTirStore;
pub(crate) use store::{
    ControlFlowBodyKind, DerivedCount, DerivedTemplateMetadata, TemplateIrStore,
};
pub(crate) use summary::{TemplateIrSummary, summarize_existing_root};

pub(crate) use refs::{TemplateTirReference, TemplateWrapperReference};
pub(crate) use view::{TirView, TirViewIdentity};
pub(crate) use wrapper_sets::{
    attach_insert_edges, attach_wrapper_context_overlay, compose_child_decorator_wrapper,
    conditional_wrapper_set_for_contribution, wrapper_reference_for_template,
};

pub(crate) use overlays::TemplateViewContext;
#[cfg(test)]
pub(crate) use overlays::{
    TirExpressionOverlay, TirExpressionOverlayId, TirSlotResolution, TirSlotResolutionOverlay,
    TirWrapperApplicationMode, TirWrapperContext, TirWrapperContextOverlay,
};
#[cfg(test)]
pub(crate) use store::TemplateWrapperSet;

#[cfg(test)]
pub(crate) use tests::builder::TemplateIrBuilder;

pub(crate) use contribution_shape::{
    ContributionShape, classify_tir_contribution_node, tir_node_is_control_flow_root,
};

pub(crate) use node::TirSlotPlaceholder;
#[cfg(test)]
pub(crate) use slot_layout::collect_tir_slot_layout;
#[cfg(test)]
pub(crate) use slot_layout::collect_tir_slot_layout_from_root;
pub(crate) use slot_layout::{
    RoutedSlotArgument, TirSlotPlaceholderRef, TirSlotSchema, WrapperSlotRouting,
    collect_tir_slot_layout_with_context, collect_tir_slot_placeholders,
    collect_tir_slot_schema_with_context,
};

pub(super) use slot_composition::{
    HeadReceiver, WrapperApplicationInputs, apply_head_receiver, open_receiver_schema,
    reject_direct_slot_spread, rewrite_slot_control,
};
pub(crate) use slot_composition::{
    SlotContributionPart, SlotIntakeCursor, TirSlotContributions,
    apply_slot_wrapper_sets_to_deferred_fill, attach_conditional_wrapper_set,
    fill_direct_child_wrapper_names_into, fill_named_slots_in_wrapper_root,
    fill_named_slots_in_wrapper_template, fill_wrapper_tree_named_contexts,
    resolve_supplied_guards_in_wrapper_tree, stored_insert_contribution_templates,
};

pub(in crate::compiler_frontend::ast) use capacity_proof::{
    CapacityProofMode, prove_fixed_template_capacity,
};
pub(crate) use construction_context::{
    ConstructionContribution, ContributionEvidence, TemplateConstructionContext,
};
mod capacity_proof;
pub(crate) use construction_output::{
    BodyReceiverEvidence, ConstructionOutput, ContributionPosition, StructuralInsertOperand,
    TemplateReceivingEvidence, body_receiver_evidence, collection_receiver_output,
    complete_structural_insert, construction_establishes_text, control_shares_receiver,
    head_opens_own_receiver, is_layout_text, named_insert_head_target, resolve_construction_output,
    spread_operand_error,
};

pub(crate) use copy_state::{TirCopyState, record_tir_copy_counters};
pub(crate) use subtree_copy::{
    copy_tir_subtree_with_active_slot_plan,
    copy_tir_subtree_with_active_slot_plan_and_retained_wrapper_context,
};

pub(crate) use expression_constness::tir_node_is_const_evaluable_value;

pub(crate) use fold::{
    FoldedConstTemplatePiece, TemplateFoldOutcome, fold_prepared_const_template_pattern,
    fold_prepared_live_template, fold_prepared_root_slot, fold_prepared_template,
};
pub(crate) use handoff_materialization::{
    owned_runtime_slot_handoff_for_prepared_view, owned_runtime_template_handoff_for_prepared_view,
};
pub(crate) use preparation::{
    RuntimeTemplateReason, TemplatePreparation, TemplatePreparationFacts, TemplatePreparationMode,
    TemplatePreparationOutcome, prepare_tir_view, prepare_tir_view_with_source_scope,
    prepare_tir_view_with_source_scope_and_bindings, refresh_kind_from_preparation,
};

#[cfg(test)]
pub(crate) use formatter_view::format_tir_template;

pub(in crate::compiler_frontend::ast::templates) use construction_context::InferredStructuralChild;

pub(in crate::compiler_frontend::ast::templates) use render_unit::{
    build_conditional_body_candidate_root_from_tir_nodes, format_tir_body_root,
    head_prefix_tir_nodes, prepare_loop_aggregate_wrapper, run_tir_formatter_with_warnings,
    sequence_children,
};

pub(crate) use slot_plan::{
    TemplateSlotContributionSourcePlan, TemplateSlotPlan, TemplateSlotSitePlan,
    convert_tir_tree_to_active_slot_plan, push_runtime_slot_contribution_source,
};

pub(crate) use view::{TemplateTirPhase, finalized_tir_view_for_template};
