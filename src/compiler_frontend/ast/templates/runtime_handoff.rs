//! AST-owned runtime-template handoff exposed to HIR.
//!
//! HIR consumes finalized owned runtime-template handoff data.
//! HIR must not depend on TIR IDs, TIR stores, formatter views, slot routing internals, or
//! directive parsing.
//!
//! WHAT: owns the data shapes and structural walkers that form the AST/HIR boundary for
//! runtime templates and runtime slot applications.
//! WHY: the data shape is the AST/HIR boundary contract. Defining it outside the TIR module
//! keeps HIR independent of TIR-internal stores, views, and overlays while
//! keeping the handoff walkers co-located with the data they traverse.

use crate::compiler_frontend::ast::expressions::expression_store::ExprId;
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBranchSelector, TemplateLoopHeader,
};
use crate::compiler_frontend::ast::templates::template_slots::{
    RuntimeSlotContributionSourceId, RuntimeSlotSiteId,
};
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::folded_value::OwnedFoldedString;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
/// Owned runtime slot-application plan prepared for HIR lowering.
///
/// WHAT: mirrors the routed source/site shape of a runtime slot plan, replacing
/// all structural template references with owned runtime-template nodes.
/// WHY: this handoff shape keeps HIR independent of the AST-side slot-plan
/// indexing model while preserving slot source order, site order, and
/// repeated-source replay.
#[derive(Clone, Debug)]
pub struct OwnedRuntimeSlotApplicationHandoff {
    pub(crate) wrapper: OwnedRuntimeTemplateNode,
    pub(crate) contribution_sources: Vec<OwnedRuntimeSlotContributionSource>,
    pub(crate) slot_sites: Vec<OwnedRuntimeSlotSite>,
    /// A capture-only scope replays enclosing slots without owning another slot plan.
    pub(crate) inherits_slot_plan: bool,
}

/// Runtime template value materialized for a child-template boundary.
#[derive(Clone, Debug)]
pub struct OwnedRuntimeTemplateHandoff {
    pub(crate) body: OwnedRuntimeTemplateBody,
}

/// Runtime template body kind.
///
/// WHAT: distinguishes ordinary render trees from runtime slot applications.
/// WHY: HIR sends render bodies and slot application bodies through their
/// respective lowering paths without consulting structural template data.
#[derive(Clone, Debug)]
pub(crate) enum OwnedRuntimeTemplateBody {
    Render(OwnedRuntimeTemplateNode),
    RuntimeSlotApplication(Box<OwnedRuntimeSlotApplicationHandoff>),
}

/// AST-resolved role of a contribution relative to the destination element type.
/// Specialisation preserves the role even when a stored element becomes a collection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum OrderedContributionRole {
    StoreOne,
    SpliceElements,
}

/// Owned runtime-template node prepared for the AST/HIR boundary.
///
/// WHAT: a recursive render structure whose expression leaves are committed IDs
/// in the completed AST expression owner. No field carries TIR identity.
/// WHY: HIR consumes the render structure while borrowing the AST expressions,
/// after the AST has dropped its construction-only TIR data.
#[derive(Clone, Debug)]
pub(crate) enum OwnedRuntimeTemplateNode {
    /// Dependencies of this render position. HIR records them in the owning block without
    /// evaluating a value or emitting runtime work.
    Provenance(SyntheticInterfaceProvenance),

    Sequence {
        children: Vec<OwnedRuntimeTemplateNode>,
        #[allow(dead_code)] // Retained for deferred source-aware handoff diagnostics.
        span: Option<SourceSpan>,
    },

    /// Owned literal or structural string payload.
    ///
    /// WHAT: keeps plain text compact while carrying `Resource` and `SiteRoot`
    /// pieces as owned data across the AST/HIR handoff.
    /// WHY: runtime handoff crosses the donor TIR view, so it must preserve
    /// structural string identity without exposing TIR IDs or flattening URLs.
    Text {
        text: OwnedFoldedString,
    },

    /// Authored constant `String` value selected as output.
    ///
    /// WHAT: carries a slot occurrence's own compile-time fallback as owned
    /// structural text.
    /// WHY: selecting the fallback is an authored output decision, so an empty
    /// or whitespace-only constant still counts as emitted output for
    /// output-conditioned wrappers. Ordinary template `Text` keeps
    /// formatting-only whitespace outside that classification.
    ConstantText {
        text: OwnedFoldedString,
    },

    DynamicExpression {
        expression: ExprId,
        #[allow(dead_code)] // Retained for deferred source-aware handoff diagnostics.
        span: Option<SourceSpan>,
    },

    ChildTemplate {
        template: Box<OwnedRuntimeTemplateHandoff>,
        #[allow(dead_code)] // Retained for deferred source-aware handoff diagnostics.
        span: Option<SourceSpan>,
    },

    /// Root of an ordered value construction, not a text render tree.
    Ordered {
        collection_type: TypeId,
        element_type: TypeId,
        capacity_bound: Option<usize>,
        body: Box<OwnedRuntimeTemplateNode>,
    },

    /// Character rendering directly into the ordinary fixed collection layout.
    FixedText {
        collection_type: TypeId,
        // The root may carry an exact estimate. A nested view uses its proved
        // declared limit, not the estimate on its unapplied definition.
        capacity_bound: Option<usize>,
        body: Box<OwnedRuntimeTemplateNode>,
    },

    OrderedExpression {
        expression: ExprId,
        role: OrderedContributionRole,
        span: Option<SourceSpan>,
    },

    /// A completed slot default spliced from the module's constant store.
    OrderedConstant {
        value: crate::compiler_frontend::ast::const_values::store::ConstValueId,
        span: Option<SourceSpan>,
    },

    OrderedChild {
        child: Box<OwnedRuntimeTemplateNode>,
        role: OrderedContributionRole,
        requires_output: bool,
        span: Option<SourceSpan>,
    },

    /// Output-conditioned wrapper application around one child occurrence.
    ///
    /// WHAT: renders `child` into a local accumulator, then renders `wrapper`
    /// only when the child structurally emitted output. The wrapper uses
    /// `AggregateOutput` as the child-output splice point.
    /// WHY: this is the neutral AST/HIR boundary shape for
    /// `TirWrapperApplicationMode::IfChildEmits`. HIR gets owned nodes only,
    /// not TIR overlay IDs or AST template handles.
    ConditionalWrapper {
        child: Box<OwnedRuntimeTemplateNode>,
        wrapper: Box<OwnedRuntimeTemplateNode>,
        #[allow(dead_code)] // Retained for deferred source-aware handoff diagnostics.
        span: Option<SourceSpan>,
    },

    /// Runtime `if` with one effective selector and one lazily evaluated body.
    Conditional {
        selector: Box<TemplateBranchSelector>,
        body: Box<OwnedRuntimeTemplateNode>,
        span: Option<SourceSpan>,
    },

    Loop {
        header: TemplateLoopHeader,
        slot_source: Option<Box<OwnedRuntimeSlotLoopSource>>,
        body: Box<OwnedRuntimeTemplateNode>,
        aggregate_wrapper: Option<Box<OwnedRuntimeTemplateNode>>,
        #[allow(dead_code)] // Retained for deferred source-aware handoff diagnostics.
        span: Option<SourceSpan>,
    },

    /// First-entry evaluation and post-loop rendering are separate execution boundaries.
    LoopHead(Box<OwnedRuntimeLoopHead>),

    /// Replays the selected receiver inside its decorations, using already captured sources.
    LoopHeadReceiver,

    /// Distance to the lexical shared-head binding in the replay tree.
    LoopAggregate(usize),
    AggregateOutput,

    RuntimeSlotSite {
        site: RuntimeSlotSiteId,
        #[allow(dead_code)] // Retained for deferred source-aware handoff diagnostics.
        span: Option<SourceSpan>,
    },

    /// Planned runtime contribution spliced into a copied wrapper tree.
    RuntimeSlotContributionSource {
        source: RuntimeSlotContributionSourceId,
        #[allow(dead_code)] // Retained for deferred source-aware handoff diagnostics.
        span: Option<SourceSpan>,
    },

    /// Structural slot placeholder that survived as a runtime value.
    ///
    /// WHAT: mirrors a structural slot placeholder for wrapper-shaped templates
    /// that are used as ordinary runtime values. HIR rendering skips the
    /// placeholder and produces no output, matching the owned-handoff
    /// slot pass-through behavior.
    /// WHY: unresolved slot placeholders are not renderable chunks, but they
    /// are a valid structural no-output shape once wrapper composition has
    /// finished and the wrapper is treated as a value rather than a helper.
    Slot {
        #[allow(dead_code)] // Retained for deferred source-aware handoff diagnostics.
        span: Option<SourceSpan>,
    },
}

/// Owned ordered source construction for one slot loop.
#[derive(Clone, Debug)]
pub(crate) struct OwnedRuntimeSlotLoopSource {
    pub(crate) collection_type: TypeId,
    pub(crate) element_type: TypeId,
    pub(crate) source: OwnedRuntimeTemplateNode,
}

/// Owned source-accumulator plan for one runtime slot contribution.
#[derive(Clone, Debug)]
pub(crate) struct OwnedRuntimeSlotContributionSource {
    pub(crate) source: RuntimeSlotContributionSourceId,
    pub(crate) render_root: OwnedRuntimeTemplateNode,
}

/// Owned runtime slot-site plan for one wrapper placeholder occurrence.
///
/// The site render tree uses the same owned-node vocabulary as wrapper bodies.
/// Contribution splices are `RuntimeSlotContributionSource` nodes.
#[derive(Clone, Debug)]
pub(crate) struct OwnedRuntimeSlotSite {
    pub(crate) site: RuntimeSlotSiteId,
    pub(crate) render_root: OwnedRuntimeTemplateNode,
    pub(crate) span: Option<SourceSpan>,
}

/// The selected receiver and its authored capture order, independent of the replay tree.
#[derive(Clone, Debug)]
pub(crate) struct OwnedRuntimeLoopHead {
    /// None uses the character accumulator, even for a receiver producing rows of text.
    pub(crate) aggregate_element: Option<TypeId>,
    pub(crate) prefix: Vec<OwnedRuntimeTemplateNode>,
    pub(crate) receiver: Option<OwnedRuntimeLoopHeadReceiver>,
    pub(crate) replay: OwnedRuntimeTemplateNode,
}

#[derive(Clone, Debug)]
pub(crate) struct OwnedRuntimeLoopHeadReceiver {
    pub(crate) application: OwnedRuntimeSlotApplicationHandoff,
    pub(crate) capture_source_count: usize,
    pub(crate) aggregate_source: Option<RuntimeSlotContributionSourceId>,
}

impl OwnedRuntimeTemplateHandoff {
    pub(crate) fn visit_expression_ids(&self, visitor: &mut dyn FnMut(ExprId)) {
        let _ = walk_owned_runtime_template_handoff(self, &mut |node| {
            visit_node_expression_ids(node, visitor);
            Ok::<(), std::convert::Infallible>(())
        });
    }

    pub(crate) fn visit_expression_ids_mut(&mut self, visitor: &mut dyn FnMut(&mut ExprId)) {
        let _ = walk_owned_runtime_template_handoff_mut(self, &mut |node| {
            visit_node_expression_ids_mut(node, visitor);
            Ok::<(), std::convert::Infallible>(())
        });
    }
}

impl OwnedRuntimeSlotApplicationHandoff {
    pub(crate) fn visit_expression_ids(&self, visitor: &mut dyn FnMut(ExprId)) {
        let _ = walk_owned_runtime_slot_application_handoff(self, &mut |node| {
            visit_node_expression_ids(node, visitor);
            Ok::<(), std::convert::Infallible>(())
        });
    }

    pub(crate) fn visit_expression_ids_mut(&mut self, visitor: &mut dyn FnMut(&mut ExprId)) {
        let _ = walk_owned_runtime_slot_application_handoff_mut(self, &mut |node| {
            visit_node_expression_ids_mut(node, visitor);
            Ok::<(), std::convert::Infallible>(())
        });
    }
}

pub(crate) fn visit_node_expression_ids(
    node: &OwnedRuntimeTemplateNode,
    visitor: &mut dyn FnMut(ExprId),
) {
    match node {
        OwnedRuntimeTemplateNode::DynamicExpression { expression, .. }
        | OwnedRuntimeTemplateNode::OrderedExpression { expression, .. } => visitor(*expression),
        OwnedRuntimeTemplateNode::Conditional { selector, .. } => {
            visitor(selector.condition_expression())
        }
        OwnedRuntimeTemplateNode::Loop { header, .. } => match header {
            TemplateLoopHeader::Conditional { condition } => visitor(*condition),
            TemplateLoopHeader::Collection { iterable, step, .. } => {
                visitor(*iterable);
                if let Some(step) = step {
                    visitor(*step);
                }
            }
            TemplateLoopHeader::Range { range, .. } => {
                visitor(range.start);
                visitor(range.end);
                if let Some(step) = range.step {
                    visitor(step);
                }
            }
            TemplateLoopHeader::SlotCollection { .. } => {}
        },
        _ => {}
    }
}

fn visit_node_expression_ids_mut(
    node: &mut OwnedRuntimeTemplateNode,
    visitor: &mut dyn FnMut(&mut ExprId),
) {
    match node {
        OwnedRuntimeTemplateNode::DynamicExpression { expression, .. }
        | OwnedRuntimeTemplateNode::OrderedExpression { expression, .. } => visitor(expression),
        OwnedRuntimeTemplateNode::Conditional { selector, .. } => match selector.as_mut() {
            TemplateBranchSelector::Bool(expression) => visitor(expression),
            TemplateBranchSelector::OptionPresentCapture { scrutinee, .. } => visitor(scrutinee),
        },
        OwnedRuntimeTemplateNode::Loop { header, .. } => match header {
            TemplateLoopHeader::Conditional { condition } => visitor(condition),
            TemplateLoopHeader::Collection { iterable, step, .. } => {
                visitor(iterable);
                if let Some(step) = step {
                    visitor(step);
                }
            }
            TemplateLoopHeader::Range { range, .. } => {
                visitor(&mut range.start);
                visitor(&mut range.end);
                if let Some(step) = &mut range.step {
                    visitor(step);
                }
            }
            TemplateLoopHeader::SlotCollection { .. } => {}
        },
        _ => {}
    }
}

/// Walks every nested `OwnedRuntimeTemplateNode` in `handoff` and calls `callback` for each.
///
/// WHAT: centralizes the structural recursion over the AST/HIR runtime-template handoff so
/// annotation, metadata merge, and HIR normalization do not each duplicate the walk.
/// WHY: the handoff shape is the neutral AST/HIR boundary; keeping its walker co-located with
/// the data prevents three separate local copies from drifting out of sync.
///
/// `callback` is invoked on a node before the walk recurses into its children,
/// preserving document order. The callback may short-circuit the walk by
/// returning `Err`.
pub(crate) fn walk_owned_runtime_template_handoff<E>(
    handoff: &OwnedRuntimeTemplateHandoff,
    callback: &mut impl FnMut(&OwnedRuntimeTemplateNode) -> Result<(), E>,
) -> Result<(), E> {
    match &handoff.body {
        OwnedRuntimeTemplateBody::Render(node) => {
            walk_owned_runtime_template_node(node, callback)?;
        }

        OwnedRuntimeTemplateBody::RuntimeSlotApplication(handoff) => {
            walk_owned_runtime_slot_application_handoff(handoff, callback)?;
        }
    }

    Ok(())
}

/// Walks every nested `OwnedRuntimeTemplateNode` in `handoff` and calls `callback` for each.
///
/// See [`walk_owned_runtime_template_handoff`] for traversal order guarantees.
pub(crate) fn walk_owned_runtime_slot_application_handoff<E>(
    handoff: &OwnedRuntimeSlotApplicationHandoff,
    callback: &mut impl FnMut(&OwnedRuntimeTemplateNode) -> Result<(), E>,
) -> Result<(), E> {
    walk_owned_runtime_template_node(&handoff.wrapper, callback)?;

    for source in &handoff.contribution_sources {
        walk_owned_runtime_template_node(&source.render_root, callback)?;
    }

    for site in &handoff.slot_sites {
        walk_owned_runtime_template_node(&site.render_root, callback)?;
    }

    Ok(())
}

/// Walks every nested `OwnedRuntimeTemplateNode` in `node` and calls `callback` for each.
///
/// See [`walk_owned_runtime_template_handoff`] for traversal order guarantees.
pub(crate) fn walk_owned_runtime_template_node<E>(
    node: &OwnedRuntimeTemplateNode,
    callback: &mut impl FnMut(&OwnedRuntimeTemplateNode) -> Result<(), E>,
) -> Result<(), E> {
    callback(node)?;

    match node {
        OwnedRuntimeTemplateNode::Sequence { children, .. } => {
            for child in children {
                walk_owned_runtime_template_node(child, callback)?;
            }
        }

        OwnedRuntimeTemplateNode::ChildTemplate { template, .. } => {
            walk_owned_runtime_template_handoff(template, callback)?;
        }

        OwnedRuntimeTemplateNode::ConditionalWrapper { child, wrapper, .. } => {
            walk_owned_runtime_template_node(child, callback)?;
            walk_owned_runtime_template_node(wrapper, callback)?;
        }

        OwnedRuntimeTemplateNode::Conditional { body, .. }
        | OwnedRuntimeTemplateNode::Ordered { body, .. }
        | OwnedRuntimeTemplateNode::FixedText { body, .. }
        | OwnedRuntimeTemplateNode::OrderedChild { child: body, .. } => {
            walk_owned_runtime_template_node(body, callback)?;
        }

        OwnedRuntimeTemplateNode::Loop {
            slot_source,
            body,
            aggregate_wrapper,
            ..
        } => {
            if let Some(slot_source) = slot_source {
                walk_owned_runtime_template_node(&slot_source.source, callback)?;
            }
            walk_owned_runtime_template_node(body, callback)?;

            if let Some(aggregate_wrapper) = aggregate_wrapper {
                walk_owned_runtime_template_node(aggregate_wrapper, callback)?;
            }
        }

        OwnedRuntimeTemplateNode::LoopHead(head) => {
            for prefix in &head.prefix {
                walk_owned_runtime_template_node(prefix, callback)?;
            }
            if let Some(receiver) = &head.receiver {
                walk_owned_runtime_slot_application_handoff(&receiver.application, callback)?;
            }
            walk_owned_runtime_template_node(&head.replay, callback)?;
        }
        OwnedRuntimeTemplateNode::Text { .. }
        | OwnedRuntimeTemplateNode::ConstantText { .. }
        | OwnedRuntimeTemplateNode::DynamicExpression { .. }
        | OwnedRuntimeTemplateNode::OrderedExpression { .. }
        | OwnedRuntimeTemplateNode::OrderedConstant { .. }
        | OwnedRuntimeTemplateNode::Provenance(_)
        | OwnedRuntimeTemplateNode::LoopAggregate(_)
        | OwnedRuntimeTemplateNode::AggregateOutput
        | OwnedRuntimeTemplateNode::LoopHeadReceiver
        | OwnedRuntimeTemplateNode::RuntimeSlotSite { .. }
        | OwnedRuntimeTemplateNode::RuntimeSlotContributionSource { .. }
        | OwnedRuntimeTemplateNode::Slot { .. } => {}
    }

    Ok(())
}

/// Mutable variant of [`walk_owned_runtime_template_handoff`].
///
/// WHAT: same traversal order as the immutable walker, but allows the callback
/// to mutate each visited node. The callback may short-circuit the walk by
/// returning `Err`.
/// WHY: HIR normalization and the annotation pass need to mutate expressions inside the
/// owned handoff; sharing one mutable walker avoids duplicating the recursion alongside
/// the immutable copy.
pub(crate) fn walk_owned_runtime_template_handoff_mut<E>(
    handoff: &mut OwnedRuntimeTemplateHandoff,
    callback: &mut impl FnMut(&mut OwnedRuntimeTemplateNode) -> Result<(), E>,
) -> Result<(), E> {
    match &mut handoff.body {
        OwnedRuntimeTemplateBody::Render(node) => {
            walk_owned_runtime_template_node_mut(node, callback)?;
        }

        OwnedRuntimeTemplateBody::RuntimeSlotApplication(handoff) => {
            walk_owned_runtime_slot_application_handoff_mut(handoff, callback)?;
        }
    }

    Ok(())
}

/// Mutable variant of [`walk_owned_runtime_slot_application_handoff`].
pub(crate) fn walk_owned_runtime_slot_application_handoff_mut<E>(
    handoff: &mut OwnedRuntimeSlotApplicationHandoff,
    callback: &mut impl FnMut(&mut OwnedRuntimeTemplateNode) -> Result<(), E>,
) -> Result<(), E> {
    walk_owned_runtime_template_node_mut(&mut handoff.wrapper, callback)?;

    for source in &mut handoff.contribution_sources {
        walk_owned_runtime_template_node_mut(&mut source.render_root, callback)?;
    }

    for site in &mut handoff.slot_sites {
        walk_owned_runtime_template_node_mut(&mut site.render_root, callback)?;
    }

    Ok(())
}

/// Mutable variant of [`walk_owned_runtime_template_node`].
pub(crate) fn walk_owned_runtime_template_node_mut<E>(
    node: &mut OwnedRuntimeTemplateNode,
    callback: &mut impl FnMut(&mut OwnedRuntimeTemplateNode) -> Result<(), E>,
) -> Result<(), E> {
    callback(node)?;

    match node {
        OwnedRuntimeTemplateNode::Sequence { children, .. } => {
            for child in children {
                walk_owned_runtime_template_node_mut(child, callback)?;
            }
        }

        OwnedRuntimeTemplateNode::ChildTemplate { template, .. } => {
            walk_owned_runtime_template_handoff_mut(template, callback)?;
        }

        OwnedRuntimeTemplateNode::ConditionalWrapper { child, wrapper, .. } => {
            walk_owned_runtime_template_node_mut(child, callback)?;
            walk_owned_runtime_template_node_mut(wrapper, callback)?;
        }

        OwnedRuntimeTemplateNode::Conditional { body, .. }
        | OwnedRuntimeTemplateNode::Ordered { body, .. }
        | OwnedRuntimeTemplateNode::FixedText { body, .. }
        | OwnedRuntimeTemplateNode::OrderedChild { child: body, .. } => {
            walk_owned_runtime_template_node_mut(body, callback)?;
        }

        OwnedRuntimeTemplateNode::Loop {
            slot_source,
            body,
            aggregate_wrapper,
            ..
        } => {
            if let Some(slot_source) = slot_source {
                walk_owned_runtime_template_node_mut(&mut slot_source.source, callback)?;
            }
            walk_owned_runtime_template_node_mut(body, callback)?;

            if let Some(aggregate_wrapper) = aggregate_wrapper {
                walk_owned_runtime_template_node_mut(aggregate_wrapper, callback)?;
            }
        }

        OwnedRuntimeTemplateNode::LoopHead(head) => {
            for prefix in &mut head.prefix {
                walk_owned_runtime_template_node_mut(prefix, callback)?;
            }
            if let Some(receiver) = &mut head.receiver {
                walk_owned_runtime_slot_application_handoff_mut(
                    &mut receiver.application,
                    callback,
                )?;
            }
            walk_owned_runtime_template_node_mut(&mut head.replay, callback)?;
        }
        OwnedRuntimeTemplateNode::Text { .. }
        | OwnedRuntimeTemplateNode::ConstantText { .. }
        | OwnedRuntimeTemplateNode::DynamicExpression { .. }
        | OwnedRuntimeTemplateNode::OrderedExpression { .. }
        | OwnedRuntimeTemplateNode::OrderedConstant { .. }
        | OwnedRuntimeTemplateNode::Provenance(_)
        | OwnedRuntimeTemplateNode::LoopAggregate(_)
        | OwnedRuntimeTemplateNode::AggregateOutput
        | OwnedRuntimeTemplateNode::LoopHeadReceiver
        | OwnedRuntimeTemplateNode::RuntimeSlotSite { .. }
        | OwnedRuntimeTemplateNode::RuntimeSlotContributionSource { .. }
        | OwnedRuntimeTemplateNode::Slot { .. } => {}
    }

    Ok(())
}

#[cfg(test)]
#[path = "tests/runtime_handoff_tests.rs"]
mod tests;
