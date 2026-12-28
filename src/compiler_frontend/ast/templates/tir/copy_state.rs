//! Traversal state and instrumentation for TIR subtree copies.

use crate::compiler_frontend::ast::templates::tir::ids::TemplateIrNodeId;
use crate::compiler_frontend::ast::templates::tir::store::TemplateIrStore;
use crate::compiler_frontend::ast::templates::tir::summary::TemplateIrSummary;
use crate::compiler_frontend::instrumentation::{
    AstCounter, add_ast_counter, record_ast_counter_max,
};
use rustc_hash::FxHashMap;

/// Tracks the copied tree's shape and the new node IDs needed to rebase
/// ordered capture sources when publishing a derived template.
pub(crate) struct TirCopyState {
    pub(crate) summary: TemplateIrSummary,
    current_depth: usize,
    pub(crate) ordered_capture_remaps: FxHashMap<TemplateIrNodeId, TemplateIrNodeId>,
}

impl TirCopyState {
    /// Creates an empty copy state with zeroed counters.
    pub(crate) fn new() -> Self {
        Self {
            summary: TemplateIrSummary::empty(),
            current_depth: 0,
            ordered_capture_remaps: FxHashMap::default(),
        }
    }

    /// Records a text node and updates the running summary.
    pub(crate) fn record_text_node(&mut self, byte_len: usize) {
        self.summary.record_text_node(byte_len);
        self.update_depth();
    }

    /// Records a dynamic expression node.
    pub(crate) fn record_dynamic_expression(&mut self) {
        self.summary.record_dynamic_expression();
        self.update_depth();
    }

    /// Records a child template reference.
    pub(crate) fn record_child_template(&mut self) {
        self.summary.record_child_template();
        self.update_depth();
    }

    /// Records a slot placeholder.
    pub(crate) fn record_slot(&mut self, closed: bool) {
        self.summary.record_slot(closed);
        self.update_depth();
    }

    /// Records a plan-qualified contribution-source marker.
    pub(crate) fn record_runtime_slot_contribution_source(&mut self) {
        self.summary.record_runtime_slot_contribution_source();
        self.update_depth();
    }

    /// Records an existing `RuntimeSlotSite` node that is being copied from a
    /// finalized subtree.
    pub(crate) fn record_existing_runtime_slot_site(&mut self) {
        self.summary.record_runtime_slot_site();
        self.update_depth();
    }

    /// Records a named `in` contribution node.
    pub(crate) fn record_insert_contribution(&mut self) {
        self.summary.record_insert_contribution();
        self.update_depth();
    }

    /// Bumps depth tracking for the current node.
    pub(super) fn update_depth(&mut self) {
        if self.current_depth > self.summary.max_depth {
            self.summary.max_depth = self.current_depth;
        }
    }

    /// Enters a nested level.
    pub(crate) fn enter_depth(&mut self) {
        self.current_depth = self
            .current_depth
            .checked_add(1)
            .expect("TIR copy depth overflowed usize; this is a compiler bug");
    }

    /// Exits a nested level.
    pub(crate) fn exit_depth(&mut self) {
        assert!(
            self.current_depth > 0,
            "unmatched TIR copy exit_depth; this is a compiler bug"
        );
        self.current_depth -= 1;
    }
}

// -------------------------
//  Copy-pass instrumentation
// -------------------------

/// Records the templates, nodes, text and depth produced by one TIR copy pass.
pub(crate) fn record_tir_copy_counters(
    store: &TemplateIrStore,
    templates_before: usize,
    nodes_before: usize,
    state: &TirCopyState,
) {
    let templates_created = store.template_count() - templates_before;
    let nodes_created = store.node_count() - nodes_before;

    add_ast_counter(AstCounter::TirTemplatesCreated, templates_created);
    add_ast_counter(AstCounter::TirNodesCreated, nodes_created);
    add_ast_counter(
        AstCounter::TirTextNodesCreated,
        state.summary.text_node_count as usize,
    );
    add_ast_counter(
        AstCounter::TirTextBytesRecorded,
        state.summary.text_byte_count,
    );
    record_ast_counter_max(AstCounter::TirMaxDepth, state.summary.max_depth);
}
