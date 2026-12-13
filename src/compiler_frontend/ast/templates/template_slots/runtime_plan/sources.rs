//! Runtime contribution source planning.
//!
//! WHAT: Detects whether routed contributions require runtime lowering and
//! converts routed TIR nodes into deterministic source plans.
//!
//! WHY: Source plans describe authored contribution work that HIR should lower
//! exactly once. Wrapper-local child-wrapper and `$fresh` behavior belongs to
//! site planning so repeated placeholders can replay the same source safely.

use super::super::RuntimeSlotPlanningServices;
use super::types::{RuntimeSlotContributionSourceDraft, RuntimeSlotContributionSourceId};
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::tir::{
    ContributionShape, TemplateIrNode, TemplateIrNodeKind, TemplateIrStore,
    TemplateSlotContributionSourcePlan, TirCopyState, TirSlotContributions, TirSlotSchema,
    classify_tir_contribution_node, copy_tir_subtree_with_active_slot_plan,
    tir_node_is_const_evaluable_value, tir_node_is_control_flow_root,
};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::symbols::string_interning::StringTable;
pub(in crate::compiler_frontend::ast::templates) fn tir_contributions_need_runtime(
    contributions: &TirSlotContributions,
    string_table: &StringTable,
    store: &TemplateIrStore,
    expressions: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    external_package_registry: Option<&ExternalPackageRegistry>,
) -> Result<bool, TemplateError> {
    for (_, node_id) in contributions.authored_nodes() {
        if !tir_node_is_const_evaluable_value(
            store,
            expressions,
            const_values,
            node_id,
            string_table,
            external_package_registry,
        )? {
            return Ok(true);
        }
    }

    Ok(false)
}

/// Builds contribution source drafts from TIR-native routed contributions.
///
/// Real nodes keep authored evaluation order, independent of the wrapper's site order.
/// A routed empty target still gets one neutral presence source so its occurrence defaults
/// do not run. Such a source has no authored work to order.
pub(in crate::compiler_frontend::ast::templates) fn build_tir_native_contribution_sources(
    schema: &TirSlotSchema,
    contributions: &TirSlotContributions,
    services: &RuntimeSlotPlanningServices<'_>,
    store: &mut TemplateIrStore,
    expressions: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    copy_state: &mut TirCopyState,
) -> Result<Vec<RuntimeSlotContributionSourceDraft>, TemplateError> {
    let mut sources = Vec::new();

    for (target, node_id) in contributions.authored_nodes() {
        let id = RuntimeSlotContributionSourceId(sources.len());
        let source_span = store
            .get_node(node_id)
            .map(|node| node.span)
            .ok_or_else(|| {
                crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "TIR runtime slot planning: contribution node was not present in the store.",
                )
            })?;

        // A contribution's own new slots must survive independently of the receiver's plan.
        let render_root = copy_tir_subtree_with_active_slot_plan(node_id, None, store, copy_state)?;
        let renders_wrapper_unconditionally = tir_node_is_const_evaluable_value(
            store,
            expressions,
            const_values,
            render_root,
            services.string_table,
            services.external_package_registry,
        )?;
        let shape = classify_tir_contribution_node(store, node_id)?;
        let control_flow = tir_node_is_control_flow_root(store, render_root)?;

        sources.push(RuntimeSlotContributionSourceDraft {
            source: TemplateSlotContributionSourcePlan {
                source: id,
                target: target.clone(),
                render_root,
                renders_wrapper_unconditionally,
                span: source_span,
            },
            shape,
            control_flow,
        });
    }

    for target in schema.ordered_slot_keys(services.string_table) {
        if contributions.slot_is_routed_empty(&target) {
            let render_root = store.push_node(TemplateIrNode::new(
                TemplateIrNodeKind::Sequence {
                    children: Vec::new(),
                },
                None,
            ));
            let id = RuntimeSlotContributionSourceId(sources.len());
            sources.push(RuntimeSlotContributionSourceDraft {
                source: TemplateSlotContributionSourcePlan {
                    source: id,
                    target,
                    render_root,
                    renders_wrapper_unconditionally: true,
                    span: None,
                },
                shape: ContributionShape::Other,
                control_flow: false,
            });
        }
    }

    Ok(sources)
}

#[cfg(test)]
#[path = "tests/sources_tests.rs"]
mod sources_tests;
