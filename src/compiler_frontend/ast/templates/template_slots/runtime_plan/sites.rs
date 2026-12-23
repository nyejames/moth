//! Runtime wrapper slot-site planning.
//!
//! WHAT: assigns stable IDs to concrete wrapper `from` occurrences and builds
//! one TIR render root per site from plan-qualified contribution markers.
//!
//! WHY: runtime applications must evaluate each source once while repeated slot
//! placeholders replay it. Every site renders a marker for each routed source,
//! so the source plan stays the only owner of the authored contribution.

use super::types::RuntimeSlotSiteId;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::tir::ConstructionOutput;
use crate::compiler_frontend::ast::templates::tir::{
    TemplateIrNode, TemplateIrNodeId, TemplateIrNodeKind, TemplateIrStore,
    TemplateSlotContributionSourcePlan, TemplateSlotPlanId, TemplateSlotSitePlan,
    TirSlotPlaceholder, TirSlotPlaceholderRef, TirSlotSchema, collect_tir_slot_placeholders,
    push_runtime_slot_contribution_source,
};
use crate::compiler_frontend::source::SourceSpan;

pub(super) struct RuntimeWrapperSitePlanBuilder<'a> {
    pub(super) sources: &'a [TemplateSlotContributionSourcePlan],
    pub(super) schema: &'a TirSlotSchema,
    pub(super) slot_plan_id: TemplateSlotPlanId,
    pub(super) store: &'a mut TemplateIrStore,
}

impl RuntimeWrapperSitePlanBuilder<'_> {
    pub(super) fn build_slot_sites(
        mut self,
        wrapper_tir_root: TemplateIrNodeId,
        output: ConstructionOutput,
    ) -> Result<Vec<TemplateSlotSitePlan>, TemplateError> {
        // The conversion cursor consumes these IDs in the same document order.
        let placeholders = collect_tir_slot_placeholders(self.store, wrapper_tir_root, output)?;

        let mut slot_sites = Vec::with_capacity(placeholders.len());
        for (site_index, placeholder) in placeholders.into_iter().enumerate() {
            let render_root = self.build_site_render_root(&placeholder);
            slot_sites.push(TemplateSlotSitePlan {
                site: RuntimeSlotSiteId(site_index),
                key: placeholder.key,
                output: placeholder.output,
                render_root,
                span: placeholder.span,
            });
        }

        Ok(slot_sites)
    }

    fn build_site_render_root(&mut self, placeholder: &TirSlotPlaceholderRef) -> TemplateIrNodeId {
        let mut fill_roots = Vec::new();

        for source in self.sources {
            if source.target != placeholder.key {
                continue;
            }
            fill_roots.push(push_runtime_slot_contribution_source(
                self.store,
                self.slot_plan_id,
                source.source,
                source.span,
            ));
        }

        // Routing owns presence: a source of this key suppresses the fallback even when
        // the source renders empty. Only an occurrence with no routed source carries
        // its own default into the site tree. A value's reads share one default instead.
        if fill_roots.is_empty()
            && let Some(default) = self.schema.fallback(&placeholder.key, placeholder.default)
        {
            let mut default_placeholder = TirSlotPlaceholder::new(
                placeholder.key,
                self.store.next_slot_occurrence_id(),
                Some(default),
            );
            // The plan selected this fallback, so no later injection may fill the
            // occurrence the site tree materializes.
            default_placeholder.closed = true;
            fill_roots.push(self.store.push_node(TemplateIrNode::new(
                TemplateIrNodeKind::Slot {
                    placeholder: default_placeholder,
                },
                placeholder.span,
            )));
        }

        collapse_render_roots(fill_roots, placeholder.span, self.store)
    }
}

fn collapse_render_roots(
    roots: Vec<TemplateIrNodeId>,
    span: Option<SourceSpan>,
    store: &mut TemplateIrStore,
) -> TemplateIrNodeId {
    match roots.len() {
        1 => roots[0],
        _ => store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Sequence { children: roots },
            span,
        )),
    }
}

#[cfg(test)]
#[path = "tests/sites_tests.rs"]
mod sites_tests;
