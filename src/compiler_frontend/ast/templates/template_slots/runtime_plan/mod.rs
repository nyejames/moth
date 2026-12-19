//! AST runtime slot application planning.
//!
//! WHAT: TIR-native runtime slot plan materialization that produces owned
//! handoff payloads for the AST/HIR boundary.
//!
//! WHY: HIR should only consume prepared source/site plans. The runtime slot
//! planner writes side-tables into the module-scoped TIR store, then returns
//! neutral owned handoff shapes defined in `runtime_handoff.rs`.

mod sites;
mod sources;
mod types;

use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::tir::{
    TemplateIrId, TemplateIrStore, TemplateSlotPlan, TirCopyState, TirSlotContributions,
    TirSlotSchema, convert_tir_tree_to_active_slot_plan, copy_tir_subtree_with_active_slot_plan,
    record_tir_copy_counters, resolve_supplied_guards_in_wrapper_tree,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::instrumentation::{AstCounter, add_ast_counter};
use crate::compiler_frontend::symbols::string_interning::StringTable;

pub(in crate::compiler_frontend::ast::templates) use sources::tir_contributions_need_runtime;
pub(crate) use types::{RuntimeSlotContributionSourceId, RuntimeSlotSiteId};

/// Materializes a TIR-native runtime slot plan from routed TIR contributions.
///
/// WHAT: when a wrapper application detects that the receiving wrapper's
///       fill content is non-const-evaluable (runtime), this function produces a
///       new TIR template entry whose `runtime_slot_plan` carries the
///       contribution sources and slot sites, starting from already-routed
///       TIR node IDs. A nested child template that owns its own runtime plan is
///       a leaf: only that plan may resolve markers inside its tree.
/// WHY: AST handoff materialization consumes this plan to produce owned
///      contribution sources and slot sites. HIR evaluates each source once
///      and replays it at every site, preserving structural no-output for
///      skipped conditional or zero-iteration contributions.
pub(in crate::compiler_frontend::ast::templates) fn materialize_tir_native_runtime_slot_plan(
    store: &mut TemplateIrStore,
    wrapper_template_id: TemplateIrId,
    schema: &TirSlotSchema,
    routed: &TirSlotContributions,
    string_table: &StringTable,
) -> Result<TemplateIrId, TemplateError> {
    let (wrapper_root, output) = store
        .get_template(wrapper_template_id)
        .map(|template| (template.root, template.output))
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "TIR-native runtime slot plan: wrapper template ID was not present in the store.",
            )
        })?;

    let templates_before = store.template_count();
    let nodes_before = store.node_count();

    // Resolve `if from` guards against this application's routed presence before the
    // wrapper tree is copied. The plan expresses contribution sources and sites, never a
    // presence test, and the handoff store is read-only after publication, so the
    // receiving application's routing fact must be applied here. A present guard keeps its
    // authored body; an absent one contributes the established structural no-output. The
    // layout that routed this application already proves whether any guard exists, so the
    // common guard-free application pays no extra walk.
    let wrapper_root = if schema.has_supplied_guards {
        resolve_supplied_guards_in_wrapper_tree(store, wrapper_root, routed)?
    } else {
        wrapper_root
    };

    let mut copy_state = TirCopyState::new();
    let mut scratch_copy_state = TirCopyState::new();

    // Copy the wrapper's TIR root as a scratch tree. No active slot plan is
    // passed so Slot nodes stay as Slot nodes for slot-site planning, then
    // get converted to RuntimeSlotSite nodes after the site plan is built.
    let scratch_tir_root =
        copy_tir_subtree_with_active_slot_plan(wrapper_root, None, store, &mut scratch_copy_state)?;

    let slot_plan_id = store.reserve_slot_plan();
    let sources = sources::build_tir_native_contribution_sources(
        schema,
        routed,
        string_table,
        store,
        &mut copy_state,
    )?;

    let slot_sites = sites::RuntimeWrapperSitePlanBuilder {
        sources: &sources,
        slot_plan_id,
        store,
    }
    .build_slot_sites(scratch_tir_root, output)?;

    let slot_plan = TemplateSlotPlan {
        contribution_sources: sources.into_iter().map(|source| source.source).collect(),
        slot_sites,
    };

    // Convert the scratch tree using the local site-plan slice before commit.
    copy_state.reset_runtime_slot_site_cursor(slot_plan_id);
    convert_tir_tree_to_active_slot_plan(
        scratch_tir_root,
        slot_plan_id,
        &slot_plan.slot_sites,
        store,
        &mut copy_state,
    )?;

    store.commit_slot_plan(slot_plan_id, slot_plan)?;

    let template_id = store.push_runtime_slot_derived_template(
        wrapper_template_id,
        scratch_tir_root,
        slot_plan_id,
    )?;
    store.remap_ordered_slot_fold_sources(template_id, &scratch_copy_state.ordered_capture_remaps);
    record_tir_copy_counters(store, templates_before, nodes_before, &copy_state);
    add_ast_counter(AstCounter::RuntimeSlotHandoffsMaterialized, 1);

    Ok(template_id)
}

#[cfg(test)]
#[path = "tests/materialize_tests.rs"]
mod materialize_tests;
