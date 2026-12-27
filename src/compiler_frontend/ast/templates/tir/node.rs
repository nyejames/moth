//! TIR node types.
//!
//! WHAT: defines `TemplateIr`, `TemplateIrNode`, and `TemplateIrNodeKind` — the
//! core data shapes of the Template IR. A template owns a root node ID; nodes
//! form a tree via child references back into the store.
//!
//! WHY: the AST template pipeline needs one structural owner for content,
//! control flow, slots, and formatting. Typed TIR nodes let folding, formatting,
//! and HIR preparation work from that stable representation without rebuilding
//! content trees on demand.
//!
//! ## Ownership contract
//!
//! TIR nodes are owned by `TemplateIrStore`. They do not own HIR or backend
//! data. Node children are `Copy` IDs that index back into the store, keeping
//! the tree cheap to traverse and clone.
//!
//! ## Semantic parity constraint
//!
//! TIR must preserve user-visible template semantics. Behaviour changes are out
//! of scope unless they are bug fixes with regression tests.
//!
//! ## No feature flag
//!
//! TIR types and the production route are implemented directly without a
//! feature flag.

use crate::compiler_frontend::ast::const_values::store::ConstValueId;
use crate::compiler_frontend::ast::expressions::expression_store::ExprId;
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::template::{
    SlotKey, SlotParameter, Style, TemplateSegmentOrigin, TemplateType,
};
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBranchSelector, TemplateLoopHeader,
};
use crate::compiler_frontend::ast::templates::template_slots::{
    RuntimeSlotContributionSourceId, RuntimeSlotSiteId,
};
use crate::compiler_frontend::ast::templates::tir::construction_output::ConstructionOutput;
use crate::compiler_frontend::ast::templates::tir::ids::{
    ExpressionSiteId, SlotOccurrenceId, TemplateIrId, TemplateIrNodeId, TemplateSlotPlanId,
};
use crate::compiler_frontend::ast::templates::tir::refs::TemplateTirChildReference;
use crate::compiler_frontend::ast::templates::tir::slot_layout::{
    TemplateSite, TirSlotReceivingType,
};
use crate::compiler_frontend::ast::templates::tir::summary::TemplateIrSummary;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringId;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use std::num::NonZeroI64;

// -------------------------
//  Top-Level Template IR
// -------------------------

/// A top-level template entry in the TIR store.
///
/// WHAT: connects a root node, style, kind, summary metadata, and source span.
/// WHY: TIR templates are the authoritative internal representation after parsing.
/// Each template is a thin handle; the body tree lives in `TemplateIrNode` entries
/// owned by the store.
#[derive(Clone, Debug)]
pub(crate) struct TemplateIr {
    /// Root node of this template's body tree.
    pub(crate) root: TemplateIrNodeId,

    /// Style directive configuration (e.g., `$md`, `$raw`).
    pub(crate) style: Style,

    /// High-level template classification (string, string-function, slot, etc.).
    pub(crate) kind: TemplateType,

    pub(crate) insert_route_source: InsertRouteSource,

    /// Summary metadata for capacity planning and quick shape queries.
    pub(crate) summary: TemplateIrSummary,

    pub(crate) span: Option<SourceSpan>,
    /// Where a rebuilt stored template was declared. `None` means `span`.
    pub(crate) declaration_site: Option<super::slot_layout::TemplateSite>,
    /// AST-prepared runtime slot application plan, when this template is the
    /// wrapper output for a runtime slot application.
    ///
    /// WHAT: references a `TemplateSlotPlan` side-table entry. Runtime slot site
    /// nodes inside this template also carry the same plan ID so each site ID is
    /// anchored to the plan that owns it.
    /// WHY: routing remains AST-owned. AST handoff materialization turns this TIR-local plan into
    ///      owned runtime metadata for HIR without exposing TIR IDs.
    pub(crate) runtime_slot_plan: Option<TemplateSlotPlanId>,

    /// Construction result: text or a typed ordered collection.
    ///
    /// Default `Text`. Copied by every derived template. Decided once at
    /// construction before interpolation types are committed.
    pub(crate) output: ConstructionOutput,

    /// Inline applications retain structural absence, including when a row
    /// is stored. An ordinary construction instead materialises a value.
    pub(crate) is_receiver_application: bool,

    /// Bound established for this completed fixed construction.
    pub(crate) capacity_bound: Option<usize>,
}

/// How one insert template supplies its slot, recorded once on its TIR root.
///
/// A projected text body carries folded text for character receivers. Only same-module
/// projections can recover its original operands for a selected ordered slot. A typed body
/// keeps its completed contributions and a whole operand keeps its value, so their rebuilt
/// templates route directly.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) enum InsertRouteSource {
    #[default]
    Authored,
    /// `[in key, value]` supplies its one operand as a whole argument, in every module.
    WholeOperand,
    LocalProjection {
        authored: TemplateIrId,
    },
    ImportedText,
}

impl InsertRouteSource {
    /// Whether this insert supplies exactly one whole operand rather than body content.
    pub(crate) fn whole_operand(self) -> bool {
        matches!(self, Self::WholeOperand)
    }

    /// Text uses the folded projection. Ordered arguments require local
    /// operands; imported text has no such retained representation.
    pub(super) fn for_receiver(self, id: TemplateIrId, ordered: bool) -> Option<TemplateIrId> {
        match (ordered, self) {
            (true, Self::ImportedText) => None,
            (true, Self::LocalProjection { authored }) => Some(authored),
            _ => Some(id),
        }
    }
}

impl TemplateIr {
    /// Whether this insert supplies text only a character receiver can read: a formatter
    /// must see it, or it was published as that text.
    pub(crate) fn supplies_formatted_text(&self) -> bool {
        !self.insert_route_source.whole_operand()
            && (matches!(self.insert_route_source, InsertRouteSource::ImportedText)
                || self.style.ordered_output_restriction().is_some())
    }

    /// Creates a top-level TIR template with no slot plan attached.
    ///
    /// WHAT: stores the root node, style, kind, summary, and source span.
    /// WHY: the `runtime_slot_plan` side-table link is attached later by
    ///      slot-plan materialization.
    pub(crate) fn new(
        root: TemplateIrNodeId,
        style: Style,
        kind: TemplateType,
        summary: TemplateIrSummary,
        span: Option<SourceSpan>,
    ) -> Self {
        Self {
            root,
            style,
            kind,
            summary,
            insert_route_source: InsertRouteSource::Authored,
            span,
            declaration_site: None,
            runtime_slot_plan: None,
            output: ConstructionOutput::Text,
            is_receiver_application: false,
            capacity_bound: None,
        }
    }
}

// -------------------------
//  Template IR Node
// -------------------------

/// A single node in a template body tree.
///
/// WHAT: pairs a `TemplateIrNodeKind` with a source span.
/// WHY: every node carries its exact authored range for diagnostics, and the kind
/// enum determines what the node represents (text, expression, slot, etc.).
#[derive(Clone, Debug)]
pub(crate) struct TemplateIrNode {
    /// Discriminant and payload for this node.
    pub(crate) kind: TemplateIrNodeKind,

    /// Exact source span for diagnostics and source-map output.
    pub(crate) span: Option<SourceSpan>,
    pub(crate) ordered_role: Option<OrderedContributionRole>,
    /// For direct head spreads the node's authored span is the spread operator.
    pub(crate) authored_spread: bool,
    /// An ordinary head stores a completed member. Head arguments after
    /// a receiver are routed contributions, like body interpolations.
    pub(crate) ordinary_head_item: bool,
    /// A head expression that composes text, even if its value is not yet folded.
    pub(crate) is_head_text_operand: bool,
    pub(crate) is_head_receiver_application: bool,
    /// A control or guard body owns its scratch, but its slots receive into the parent's output.
    pub(crate) inherits_slot_contract: bool,
    /// A sequence whose selected text is encoded after composition, not at supply sites.
    pub(crate) escape_html: bool,
    /// One authored ordered payload, independent of the node versions that replay it.
    pub(crate) ordered_slot_capture: Option<(TemplateIrNodeId, ConstructionOutput)>,
    /// Set on the expression of a direct interpolation: the hidden capture its present
    /// payload binds if the receiver can't take the option itself.
    pub(crate) present_payload_binding: Option<PathId>,
}

// Every text run and expression of a template is one node.
const _: () = assert!(size_of::<TemplateIrNode>() <= 128);

impl TemplateIrNode {
    pub(super) fn escaped_body(children: Vec<TemplateIrNodeId>, span: Option<SourceSpan>) -> Self {
        let mut node = Self::new(TemplateIrNodeKind::Sequence { children }, span);
        node.escape_html = true;
        node
    }

    /// Creates a TIR node with the given structural kind and source span.
    pub(crate) fn new(kind: TemplateIrNodeKind, span: Option<SourceSpan>) -> Self {
        Self {
            kind,
            span,
            ordered_role: None,
            authored_spread: false,
            ordinary_head_item: false,
            is_head_text_operand: false,
            is_head_receiver_application: false,
            inherits_slot_contract: false,
            escape_html: false,
            ordered_slot_capture: None,
            present_payload_binding: None,
        }
    }
}

/// The stride of a slot loop which authored no `by`.
pub(crate) const FORWARD_SLOT_STEP: NonZeroI64 = NonZeroI64::new(1).unwrap();

/// One slot loop's TIR-local source identity.
#[derive(Clone, Debug)]
pub(crate) struct TirSlotLoopSource {
    pub(crate) key: SlotKey,
    /// Child-template node representing the ordered `[T]` source construction.
    pub(crate) source: TemplateIrNodeId,
    pub(crate) collection_type: TypeId,
    pub(crate) element_type: TypeId,
    /// The source is one value slot's lane, so the body runs at most once over a
    /// hidden item which only its predicate reads.
    pub(crate) value_lane: bool,
    /// The signed source stride, resolved under the wrapper declaration's visibility.
    pub(crate) step: NonZeroI64,
    /// Dependencies of the constants the step read. Fold and handoff position them beside the loop.
    pub(crate) step_provenance: SyntheticInterfaceProvenance,
}

// -------------------------
//  Template IR Node Kind
// -------------------------

/// Structural variant for a TIR node.
///
/// WHAT: enumerates every kind of structural element a template body can contain.
/// WHY: text, expressions, child templates, and slot placeholders each need a
/// distinct structural role. TIR node kinds give each role its own variant so
/// folding, formatting, and HIR lowering can dispatch cleanly.
///
/// ## Design notes
///
/// - `Sequence` may use a typed range into a store-owned side vector if clone
///   pressure becomes measurable.
/// - `DynamicExpression` retains a committed ID in the paired phase expression
///   owner. TIR does not own expression resolution or recursive expression data.
#[derive(Clone, Debug)]
pub(crate) enum TemplateIrNodeKind {
    /// Ordered sequence of child nodes (the common case for template bodies).
    Sequence { children: Vec<TemplateIrNodeId> },

    /// Selected synthetic-interface facts, independent of output or runtime work.
    Provenance(SyntheticInterfaceProvenance),

    /// Literal interned text.
    Text {
        /// Interned text content.
        text: StringId,

        /// UTF-8 byte length of this interned text segment.
        byte_len: usize,

        /// Origin classification for diagnostics and formatting.
        origin: TemplateSegmentOrigin,
    },

    /// Runtime or compile-time expression splice.
    DynamicExpression {
        expression: ExprId,
        origin: TemplateSegmentOrigin,
        /// Document-order site ID assigned when this node is emitted.
        ///
        /// WHAT: a per-store counter assigns this ID in construction order so
        /// expression overlays can address this splice site deterministically.
        /// WHY: stable site keys let later overlay phases map effective
        /// expressions to the correct splice without relying on traversal order.
        site_id: ExpressionSiteId,
    },

    /// Opaque child template reference.
    ChildTemplate {
        /// Module-local view identity for the referenced child template.
        ///
        /// WHAT: carries the root, phase, and view context needed to build a
        /// precise [`TirView`](super::view::TirView) when this child is folded.
        /// WHY: a bare `TemplateIrId` is not enough for precise folding or
        /// traversal keys that include phase and overlay context.
        reference: TemplateTirChildReference,
    },

    /// Structural slot placeholder awaiting composition.
    Slot { placeholder: TirSlotPlaceholder },

    /// Unresolved `if from` presence guard.
    ///
    /// WHAT: pairs the receiving slot key with the authored guard body, a
    /// [`TemplateIrNodeKind::ChildTemplate`] edge to a template that owns the
    /// guard's style and formatter. Slot composition replaces the whole node with
    /// the recursively expanded body when the key has routed presence, and with an
    /// empty sequence when it does not.
    /// WHY: presence is a routing fact owned by the receiving application, so the
    /// guard must stay a slot-adjacent composition placeholder until that
    /// application composes. It has no occurrence identity, closed flag or overlay:
    /// a guard never survives resolution, never appears in an HIR/runtime handoff
    /// payload, and is not a conditional or a value predicate. The body is present
    /// so schema collection, validation, overlays and subtree copies see the
    /// authored content exactly once.
    SuppliedGuard {
        key: SlotKey,
        body: TemplateIrNodeId,
    },

    /// Content supplied by a named `in` insert.
    InsertContribution { template: TemplateIrId },

    /// One conditional selector and its selected body.
    Conditional {
        /// Boxed so its expression payload does not widen every TIR node.
        selector: Box<TemplateBranchSelector>,

        /// Stable site key for the selector's effective expression.
        selector_site_id: ExpressionSiteId,

        /// Body evaluated when the selector matches.
        body: TemplateIrNodeId,
    },

    /// Loop with a body node and optional aggregate wrapper.
    ///
    /// The wrapper consumes the completed text or ordered aggregate at each
    /// `AggregateOutput` marker. A presence-only receiver needs no marker.
    /// WHY: representing wrapper contents directly in TIR lets folding reuse the existing
    ///      node walker rather than a separate fold path.
    Loop {
        header: TemplateLoopHeader,

        /// Document-order expression-site IDs for the loop header's expressions.
        ///
        /// WHAT: mirrors the `TemplateLoopHeader` shape with one
        /// `ExpressionSiteId` per expression-bearing position (condition,
        /// range start/end/optional step, collection iterable).
        /// WHY: stable site keys let later overlay phases address each
        /// loop-header expression deterministically without relying on
        /// traversal order. The IDs share the same document-order counter
        /// as `DynamicExpression` and conditional-selector site IDs.
        header_sites: TemplateLoopHeaderExpressionSites,

        /// Body node executed once for each loop iteration.
        body: TemplateIrNodeId,

        /// Optional wrapper subtree surrounding the loop aggregate output.
        ///
        /// WHAT: see variant-level documentation above.
        /// WHY: keeping the wrapper reference inline lets the fold path replace
        /// the nested `AggregateOutput` marker without a separate render plan.
        aggregate_wrapper: Option<TemplateIrNodeId>,

        /// Slot-driven loop source child and resolved receiving type.
        ///
        /// WHAT: absent for conditional, range and ordinary collection loops. Present for a
        ///       `loop from` slot loop; `source` is a child-template node whose template output
        ///       is the ordered collection that contains the key's slot occurrence.
        /// WHY: the shared `TemplateLoopHeader` stays free of TIR IDs. Existing owners traverse
        ///      this child for schema, composition, capture, folding and handoff, and runtime
        ///      handoff lowers it once into the collection value the ordinary loop iterates.
        slot_source: Option<Box<TirSlotLoopSource>>,
    },

    /// Marker for the position of the loop aggregate output inside an
    /// `aggregate_wrapper` subtree.
    ///
    /// WHAT: a leaf that the TIR fold path replaces with the per-loop aggregate
    /// string after the body has been folded.
    /// WHY: the aggregate wrapper is a first-class TIR subtree.
    AggregateOutput,

    /// Runtime slot site placeholder resolved by AST planning.
    RuntimeSlotSite {
        /// Runtime slot plan that owns this site.
        ///
        /// WHAT: anchors the site ID to the AST-prepared plan so later phases
        /// can resolve which slots are available and how they map to arguments.
        /// WHY: runtime slot routing is still AST-owned; TIR carries only a
        /// stable plan handle until the handoff to HIR/runtime metadata.
        plan: TemplateSlotPlanId,

        /// Site identity within the runtime slot plan.
        site: RuntimeSlotSiteId,
    },

    /// Planned runtime contribution spliced into a copied wrapper tree.
    ///
    /// WHAT: marks the position where a runtime slot-site plan should emit an
    /// already-routed contribution source. Every marker is qualified with the
    /// slot plan that owns the source ID.
    /// WHY: nested plans may reuse the same local source index. Preparation
    /// proves the marker belongs to the active plan before handoff strips the
    /// AST-local plan identity.
    RuntimeSlotContributionSource {
        plan: TemplateSlotPlanId,
        source: RuntimeSlotContributionSourceId,
    },

    /// Payload-free position of one numeric-dependent template position.
    ///
    /// WHAT: marks where a retained numeric intake belongs, carrying the payload shape this
    ///       position completes into and the sites/routes that shape needs.
    /// WHY: a non-constraining formatting consumer states no numeric expectation, and a pending
    ///      numeric origin has no selected type, so parse-time TIR must not hold a payload (or a
    ///      fabricated type) for the position. Carrying the position as a node keeps the
    ///      completed value in authored document order through render-unit preparation,
    ///      receiver application, formatting and subtree copies, and body-root completion
    ///      replaces this node with the exact payload shape its role names.
    RetainedNumericIntake(RetainedNumericIntakeRole),
}

// -------------------------
//  Retained Numeric Intake Positions
// -------------------------

/// Prepared render-unit shape retained until a numeric control-flow header completes.
///
/// The role owns its body root. This enum marks a prepared conditional body or
/// carries the loop's aggregate wrapper without duplicating that body identity.
#[derive(Clone, Copy, Debug)]
pub(crate) enum RetainedControlFlowRenderUnit {
    /// The ordered control retains its original body and has no text aggregate wrapper.
    Ordered,
    /// The retained role's body was composed as a conditional render unit.
    Conditional,
    /// The retained role's loop body was formatted and has this aggregate wrapper.
    Loop { aggregate_wrapper: TemplateIrNodeId },
}

/// Payload shape of one retained numeric intake position.
///
/// WHAT: the shape the position completes into, together with the document-order expression
///       sites and routes that shape needs at completion time.
/// WHY: the retained fragment itself stays in the store's intake table (untyped scratch), so the
///      position needs no type and no expression while it waits for completion; whatever the
///      completed node cannot be built without travels here instead of in a payload.

#[derive(Clone, Debug)]
pub(crate) enum RetainedNumericIntakeRole {
    /// An expression waiting on body-root completion and its authored receiving contract.
    Expression {
        expression_site: ExpressionSiteId,
        origin: TemplateSegmentOrigin,
        output: Option<ConstructionOutput>,
        /// Boxed because few positions have one and every node pays for the largest kind.
        routed_argument: Option<Box<super::RoutedSlotArgument>>,
        receiver_witness: Option<SourceSpan>,
        text_body_interpolation: bool,
    },

    /// A conditional loop header whose boolean condition is retained: completion installs the
    /// whole `Loop` node in place, so the position keeps the allocated header site and its current
    /// body root. Shared render preparation may replace that root with the formatted render unit.
    ConditionalLoopCondition {
        header_sites: TemplateLoopHeaderExpressionSites,
        body: TemplateIrNodeId,
        render_unit: Option<RetainedControlFlowRenderUnit>,
    },

    /// A range loop header with at least one retained operand: each retained operand completes
    /// through its own intake record (or, for a bound counter, through the counter's own recipe),
    /// and the owning body root installs the finished `RangeLoopSpec` once. The position keeps the
    /// allocated header sites and its current body root; the bindings, range end kind and any
    /// capture pattern live in store rows, so no AST payload waits inside TIR. Shared render
    /// preparation may replace that root with the formatted render unit.
    LoopRange {
        header_sites: TemplateLoopHeaderExpressionSites,
        body: TemplateIrNodeId,
        render_unit: Option<RetainedControlFlowRenderUnit>,
    },

    /// A collection loop header whose iterable expression is retained: completion installs the
    /// whole `Loop` node in place, so the position keeps the allocated iterable expression site
    /// and its current body root. The concrete loop bindings live in a store row, so no AST payload
    /// waits inside TIR; shared render preparation may replace that root with the formatted unit.
    LoopCollection {
        header_sites: TemplateLoopHeaderExpressionSites,
        body: TemplateIrNodeId,
        render_unit: Option<RetainedControlFlowRenderUnit>,
    },

    /// A conditional branch whose selector is retained: completion installs the `Conditional` node
    /// in place, so the position keeps the allocated selector site, the branch shape and its
    /// current body root. Shared render preparation may replace that root with the composed unit.
    ConditionalSelector {
        selector_site_id: ExpressionSiteId,
        body: TemplateIrNodeId,
        kind: TemplateBranchSelectorKind,
        render_unit: Option<RetainedControlFlowRenderUnit>,
    },
}

/// Which branch selector shape one retained conditional position completes into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TemplateBranchSelectorKind {
    /// A boolean condition.
    Bool,
    /// A pattern predicate whose parsed pattern travels in the store's selector row.
    Pattern,
}

impl RetainedNumericIntakeRole {
    pub(crate) fn required_const_rejection(
        &self,
    ) -> crate::compiler_frontend::compiler_messages::InvalidTemplateStructureReason {
        use crate::compiler_frontend::compiler_messages::InvalidTemplateStructureReason;
        match self {
            Self::Expression { .. } => {
                InvalidTemplateStructureReason::RuntimeValueInConstTemplateHead
            }
            Self::ConditionalLoopCondition { .. } => {
                InvalidTemplateStructureReason::TemplateLoopConditionNotConst
            }
            Self::LoopRange { .. } => {
                InvalidTemplateStructureReason::TemplateLoopRangeBoundsNotConst
            }
            Self::LoopCollection { .. } => {
                InvalidTemplateStructureReason::TemplateLoopSourceNotConst
            }
            Self::ConditionalSelector {
                kind: TemplateBranchSelectorKind::Bool,
                ..
            } => InvalidTemplateStructureReason::TemplateIfConditionNotConst,
            Self::ConditionalSelector {
                kind: TemplateBranchSelectorKind::Pattern,
                ..
            } => InvalidTemplateStructureReason::TemplatePatternSubjectNotConst,
        }
    }

    /// Header inference defers the selector or loop operands, not the authored body.
    pub(super) fn control_parts(
        &self,
    ) -> Option<(TemplateIrNodeId, Option<RetainedControlFlowRenderUnit>)> {
        match self {
            Self::Expression { .. } => None,
            Self::ConditionalLoopCondition {
                body, render_unit, ..
            }
            | Self::LoopRange {
                body, render_unit, ..
            }
            | Self::LoopCollection {
                body, render_unit, ..
            }
            | Self::ConditionalSelector {
                body, render_unit, ..
            } => Some((*body, *render_unit)),
        }
    }

    pub(super) fn control_parts_mut(
        &mut self,
    ) -> Option<(
        &mut TemplateIrNodeId,
        &mut Option<RetainedControlFlowRenderUnit>,
    )> {
        match self {
            Self::Expression { .. } => None,
            Self::ConditionalLoopCondition {
                body, render_unit, ..
            }
            | Self::LoopRange {
                body, render_unit, ..
            }
            | Self::LoopCollection {
                body, render_unit, ..
            }
            | Self::ConditionalSelector {
                body, render_unit, ..
            } => Some((body, render_unit)),
        }
    }

    /// Whether this position completes into a control-flow owner node.
    ///
    /// WHY: placement readers (template root selection, head-prefix extraction, contribution shape)
    ///      must treat a retained control-flow position exactly like the `Loop`/`Conditional` node
    ///      it becomes, before body-root completion installs that node.
    pub(crate) fn completes_into_control_flow(&self) -> bool {
        self.control_parts().is_some()
    }
}

impl TemplateIrNodeKind {
    /// Visit the body before the aggregate, regardless of header readiness.
    /// Supplied guards have a separate presence policy; expressions are leaves.
    pub(in crate::compiler_frontend::ast::templates) fn slot_source_root(
        &self,
    ) -> Option<TemplateIrNodeId> {
        match self {
            Self::Loop { slot_source, .. } => slot_source.as_ref().map(|source| source.source),
            _ => None,
        }
    }

    pub(in crate::compiler_frontend::ast::templates) fn control_roots(
        &self,
    ) -> Option<(TemplateIrNodeId, Option<TemplateIrNodeId>)> {
        match self {
            Self::Conditional { body, .. } => Some((*body, None)),
            Self::Loop {
                body,
                aggregate_wrapper,
                ..
            } => Some((*body, *aggregate_wrapper)),
            Self::RetainedNumericIntake(role) => {
                let (body, render_unit) = role.control_parts()?;
                let aggregate_wrapper = match render_unit {
                    Some(RetainedControlFlowRenderUnit::Loop { aggregate_wrapper }) => {
                        Some(aggregate_wrapper)
                    }
                    _ => None,
                };
                Some((body, aggregate_wrapper))
            }
            _ => None,
        }
    }
}

// -------------------------
//  TIR Slot Placeholder
// -------------------------

/// One authored slot occurrence with its own fallback.
#[derive(Clone, Debug)]
pub(crate) struct TirSlotPlaceholder {
    /// The hidden item of an optional read which contributes its present payload. It
    /// accompanies the node's `present_payload_binding`.
    pub(crate) read_item: Option<PathId>,

    /// Routing key shared by occurrences with the same name or position.
    pub(crate) key: SlotKey,

    /// Stable occurrence ID for this slot placeholder.
    pub(crate) occurrence_id: SlotOccurrenceId,

    /// Routing splices an insert's children into another tree. Keep the published
    /// receiver and donor site reachable after the insert root is no longer an ancestor.
    pub(super) published_insert: Option<ConstValueId>,

    /// Compile-time fallback authored on this exact occurrence and checked against its receiver.
    ///
    /// Composition and folding use this constant only if no routed contribution
    /// reaches the occurrence. Portable text projection owns its folded string
    /// before the module's constant store is released.
    /// WHY: defaults belong to occurrences, not slot keys. Repeated occurrences of one
    /// key may carry different fallbacks, so the value cannot live on `TirSlotSchema`.
    /// Reads of one typed value share a default instead, which the schema collects.
    pub(crate) default: Option<ConstValueId>,

    /// The typed value this occurrence reads. A collecting occurrence has none.
    pub(crate) parameter: Option<SlotParameter>,

    /// Whether this exact occurrence is fixed by the application that composed it.
    ///
    /// WHAT: set when constant composition consumed this
    ///       occurrence with no routed contribution and an authored fallback. The
    ///       fallback stays on the placeholder, but no enclosing application may
    ///       route content into it. Occurrences without a fallback are removed
    ///       instead of closed.
    /// WHY: closure belongs to the occurrence, not the template or its key. Embedding
    ///      it in the placeholder makes it survive node clones and subtree copies and
    ///      keeps repeated occurrences of one key independently open or closed.
    pub(crate) closed: bool,
}

impl TirSlotPlaceholder {
    /// The contract this occurrence records for its key.
    ///
    /// `output` is what surrounds the occurrence. A published insert keeps its donor's
    /// contract, and a typed read declares its own.
    pub(super) fn receiver<T: From<ConstructionOutput>>(
        &self,
        store: &super::TemplateIrStore,
        output: T,
        span: Option<SourceSpan>,
    ) -> TirSlotReceivingType<T> {
        if let Some(receiver) = self.published_receiver(store) {
            return receiver.map_output(T::from);
        }
        let site = TemplateSite { span, owner: None };
        match self.parameter {
            None => TirSlotReceivingType::new(output, site, true),
            Some(parameter) => TirSlotReceivingType::for_value(
                parameter.lane.into(),
                parameter,
                self.default,
                site,
            ),
        }
    }

    pub(super) fn published_receiver(
        &self,
        store: &super::TemplateIrStore,
    ) -> Option<TirSlotReceivingType> {
        let root = store.rebuilt_const_template_root(self.published_insert?)?;
        store
            .completed_slot_schema(root, Default::default())?
            .receiving_type(&self.key)
    }

    /// Creates an open slot placeholder for one authored occurrence.
    pub(crate) fn new(
        key: SlotKey,
        occurrence_id: SlotOccurrenceId,
        default: Option<ConstValueId>,
    ) -> Self {
        Self {
            key,
            occurrence_id,
            published_insert: None,
            read_item: None,
            default,
            parameter: None,
            closed: false,
        }
    }
}

// -------------------------
//  Loop Header Expression Sites
// -------------------------

/// TIR-local expression-site IDs for the expressions inside a `TemplateLoopHeader`.
///
/// WHAT: mirrors the `TemplateLoopHeader` enum shape, carrying one
/// `ExpressionSiteId` per expression-bearing position in the header.
/// WHY: overlay phases need stable keys for each loop-header expression site
/// (condition, range bounds, collection iterable) so they can address effective
/// expressions deterministically without relying on traversal order.
/// The IDs are allocated from the same document-order counter as
/// `DynamicExpression` and branch-selector site IDs.
///
/// ## Ownership contract
///
/// This type is TIR-local. It is not pushed into the AST-owned
/// `TemplateLoopHeader`, HIR handoff shapes, or backend data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TemplateLoopHeaderExpressionSites {
    /// `while (condition)` loop: one expression site for the condition.
    Conditional { condition: ExpressionSiteId },

    /// `for (item in start..end[ step])` loop: sites for start, end, and the
    /// optional step expression.
    Range {
        start: ExpressionSiteId,
        end: ExpressionSiteId,
        step: Option<ExpressionSiteId>,
    },

    /// `for (item in iterable[ by step])` loop: one expression site for the
    /// iterable and one for the optional step.
    Collection {
        iterable: ExpressionSiteId,
        step: Option<ExpressionSiteId>,
    },

    /// Slot loop: the source is a TIR child construction with no header expression.
    SlotCollection,
}
