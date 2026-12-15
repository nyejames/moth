//! Runtime template append context shared by HIR template lowering modules.
//!
//! WHAT: stores the active append target plus the runtime slot source/site state
//! needed while appending AST-owned runtime-template handoff nodes.
//! WHY: render appending, slot application lowering, control-flow lowering, and aggregate
//! wrapping all share this state, but `render_append.rs` should remain focused on appending
//! owned runtime-template nodes.

use crate::compiler_frontend::ast::expressions::expression_store::ExpressionView;
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::runtime_handoff::OwnedRuntimeLoopHeadReceiver;
use crate::compiler_frontend::ast::templates::template_slots::RuntimeSlotContributionSourceId;
use crate::compiler_frontend::ast::templates::{
    OwnedRuntimeSlotApplicationHandoff, OwnedRuntimeSlotContributionSource, OwnedRuntimeSlotSite,
    OwnedRuntimeTemplateNode,
};
use crate::compiler_frontend::hir::expression_store::HirValueRange;
use crate::compiler_frontend::hir::ids::HirValueId;
use crate::compiler_frontend::hir::ids::LocalId;
use rustc_hash::FxHashMap;

/// Accumulator and optional emitted state owned by one runtime slot contribution source.
///
/// A missing emitted flag means the owned render root is already proven to produce output.
#[derive(Clone, Copy)]
pub(super) struct RuntimeSlotSourceLocals {
    pub(super) accumulator: LocalId,
    pub(super) emitted_output: Option<LocalId>,
}

#[derive(Clone, Copy)]
pub(super) enum OrderedSlotOperand {
    Value(HirValueId, OrderedContributionRole),
    Members(HirValueRange),
}

#[derive(Clone, Copy)]
pub(super) enum RuntimeSlotSourceCapture {
    Accumulator(RuntimeSlotSourceLocals),
    OrderedOperand(Option<OrderedSlotOperand>),
    NoOutput,
    InlineOrderedSource,
}

/// Source locals available while HIR lowers a runtime slot application wrapper.
///
/// WHAT: pairs each AST source ID with its accumulator and any required structural emitted flag.
/// WHY: repeated slot sites replay source bytes and propagate structural emission
/// separately without re-lowering authored contribution expressions. Guaranteed-output sources
/// need no per-source flag.
pub(super) struct RuntimeSlotSourceAccumulatorContext {
    locals_by_source: FxHashMap<RuntimeSlotContributionSourceId, RuntimeSlotSourceCapture>,
}

impl RuntimeSlotSourceAccumulatorContext {
    pub(super) fn new() -> Self {
        Self {
            locals_by_source: FxHashMap::default(),
        }
    }

    pub(super) fn insert(
        &mut self,
        id: RuntimeSlotContributionSourceId,
        capture: RuntimeSlotSourceCapture,
    ) {
        self.locals_by_source.insert(id, capture);
    }

    pub(super) fn for_source(
        &self,
        id: RuntimeSlotContributionSourceId,
    ) -> Option<RuntimeSlotSourceCapture> {
        self.locals_by_source.get(&id).copied()
    }

    pub(super) fn accumulator_for_source(
        &self,
        id: RuntimeSlotContributionSourceId,
    ) -> Option<RuntimeSlotSourceLocals> {
        match self.for_source(id)? {
            RuntimeSlotSourceCapture::Accumulator(locals) => Some(locals),
            RuntimeSlotSourceCapture::OrderedOperand(_)
            | RuntimeSlotSourceCapture::NoOutput
            | RuntimeSlotSourceCapture::InlineOrderedSource => None,
        }
    }
}

/// A loop suffix captures its receiving application's head contributions on first entry.
/// Its replay borrows these same source locals after the body aggregate is complete.
pub(super) struct RuntimeLoopSlotCapture<'a> {
    pub(super) receiver: &'a OwnedRuntimeLoopHeadReceiver,
    pub(super) sources: RuntimeSlotSourceAccumulatorContext,
}

/// Policy for unresolved `OwnedRuntimeTemplateNode::Slot` placeholders.
///
/// WHAT: distinguishes the two runtime contexts in which HIR can see a slot
/// placeholder. Standalone runtime templates (e.g. helpers that are not being
/// used as slot wrappers) legitimately contain missing structural slots, which
/// render as empty strings. Active runtime slot-application wrappers, by
/// contrast, should have had every placeholder resolved to a concrete site by
/// AST slot routing; an unresolved placeholder there is an internal compiler
/// invariant breach.
/// WHY: keeps the HIR append path explicit about which no-output behavior is
/// valid and which is a transformation bug.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RuntimeSlotPlaceholderPolicy {
    MissingSlotRendersEmpty,
    RejectUnresolvedSlot,
}

/// The constant prefix that a streaming ordered wrapper emits once, on first output.
pub(super) struct OrderedOutputPrefix<'a> {
    pub(super) nodes: &'a [&'a OwnedRuntimeTemplateNode],
    pub(super) suffix: &'a [&'a OwnedRuntimeTemplateNode],
    pub(super) control_owns_edges: std::cell::Cell<bool>,
    pub(super) parent: RuntimeTemplateAppendContext<'a>,
}

/// Lexical replay bindings. A nested receiver can consume both its own
/// aggregate and an enclosing one forwarded through a named slot.
pub(super) struct LoopAggregate<'a> {
    pub(super) local: LocalId,
    pub(super) parent: Option<&'a Self>,
}

/// Append target and bound expression owner plus optional runtime-slot state.
#[derive(Clone, Copy)]
pub(super) struct RuntimeTemplateAppendContext<'a> {
    // Nested handoffs share the root's validated domain without retaining AST IDs in HIR.
    pub(super) anchor: ExpressionView<'a>,
    pub(super) target_accumulator: LocalId,
    pub(super) emitted_output: Option<LocalId>,
    pub(super) ordered_prefix: Option<&'a OrderedOutputPrefix<'a>>,
    // This path is the sole render unit of the conditional wrapper.
    pub(super) ordered_whole: bool,
    pub(super) ordered_aggregate: Option<OrderedSlotOperand>,
    /// A loop's routed value can be consumed inside a nested row of another type.
    pub(super) loop_aggregate: Option<&'a LoopAggregate<'a>>,
    pub(super) source_accumulators: Option<&'a RuntimeSlotSourceAccumulatorContext>,
    pub(super) slot_sites: Option<&'a [OwnedRuntimeSlotSite]>,
    pub(super) slot_sources: Option<&'a [OwnedRuntimeSlotContributionSource]>,
    slot_parent: Option<&'a Self>,
    pub(super) loop_slot_capture: Option<&'a RuntimeLoopSlotCapture<'a>>,
    pub(super) slot_placeholder_policy: RuntimeSlotPlaceholderPolicy,
}

impl<'a> RuntimeTemplateAppendContext<'a> {
    pub(super) fn new(target_accumulator: LocalId, anchor: ExpressionView<'a>) -> Self {
        Self {
            target_accumulator,
            anchor,
            ordered_prefix: None,
            ordered_whole: false,
            emitted_output: None,
            ordered_aggregate: None,
            loop_aggregate: None,
            source_accumulators: None,
            slot_sites: None,
            slot_sources: None,
            slot_parent: None,
            loop_slot_capture: None,
            slot_placeholder_policy: RuntimeSlotPlaceholderPolicy::MissingSlotRendersEmpty,
        }
    }

    pub(super) fn aggregate_at(&self, depth: usize) -> Option<LocalId> {
        let mut binding = self.loop_aggregate?;
        for _ in 0..depth {
            binding = binding.parent?;
        }
        Some(binding.local)
    }

    pub(super) fn with_emitted_output(mut self, emitted_output: LocalId) -> Self {
        self.emitted_output = Some(emitted_output);
        self
    }

    pub(super) fn with_target_accumulator(mut self, target_accumulator: LocalId) -> Self {
        self.target_accumulator = target_accumulator;
        self
    }

    pub(super) fn for_nested_value(mut self, target: LocalId) -> Self {
        self.target_accumulator = target;
        self.ordered_aggregate = None;
        self.without_output_tracking()
    }

    pub(super) fn without_output_tracking(mut self) -> Self {
        self.emitted_output = None;
        self.ordered_prefix = None;
        self.ordered_whole = false;
        self
    }

    pub(super) fn with_runtime_slot_sites(
        mut self,
        source_accumulators: &'a RuntimeSlotSourceAccumulatorContext,
        handoff: &'a OwnedRuntimeSlotApplicationHandoff,
        parent: Option<&'a Self>,
    ) -> Self {
        self.source_accumulators = Some(source_accumulators);
        self.slot_parent = parent.filter(|_| handoff.inherits_slot_plan);
        self.slot_sites = if handoff.inherits_slot_plan {
            self.slot_parent.and_then(|parent| parent.slot_sites)
        } else {
            Some(&handoff.slot_sites)
        };
        self.slot_sources = Some(&handoff.contribution_sources);
        self
    }

    pub(super) fn source_capture(
        &self,
        id: RuntimeSlotContributionSourceId,
    ) -> Option<RuntimeSlotSourceCapture> {
        self.source_accumulators
            .and_then(|sources| sources.for_source(id))
            .or_else(|| {
                self.slot_parent
                    .and_then(|parent| parent.source_capture(id))
            })
    }

    pub(super) fn slot_source(
        &self,
        id: RuntimeSlotContributionSourceId,
    ) -> Option<&'a OwnedRuntimeSlotContributionSource> {
        self.slot_sources
            .and_then(|sources| {
                sources
                    .get(id.0)
                    .filter(|source| source.source == id)
                    .or_else(|| {
                        sources
                            .binary_search_by_key(&id.0, |source| source.source.0)
                            .ok()
                            .map(|index| &sources[index])
                    })
            })
            .or_else(|| self.slot_parent.and_then(|parent| parent.slot_source(id)))
    }

    pub(super) fn with_loop_slot_capture(
        mut self,
        capture: &'a RuntimeLoopSlotCapture<'a>,
    ) -> Self {
        self.loop_slot_capture = Some(capture);
        self
    }

    /// Enables strict rejection of unresolved slot placeholders.
    ///
    /// WHAT: produces a context where an `OwnedRuntimeTemplateNode::Slot` is
    /// treated as a compiler transformation error instead of rendering empty.
    /// WHY: active runtime slot-application wrappers must resolve every slot
    /// placeholder to a concrete site; callers constructing that wrapper context
    /// opt into the stricter policy.
    pub(super) fn rejecting_unresolved_slots(mut self) -> Self {
        self.slot_placeholder_policy = RuntimeSlotPlaceholderPolicy::RejectUnresolvedSlot;
        self
    }

    pub(super) fn rejects_unresolved_slots(&self) -> bool {
        self.slot_placeholder_policy == RuntimeSlotPlaceholderPolicy::RejectUnresolvedSlot
    }

    pub(super) fn target_accumulator(&self) -> LocalId {
        self.target_accumulator
    }

    pub(super) fn emitted_output(&self) -> Option<LocalId> {
        self.emitted_output
    }
}
