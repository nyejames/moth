//! Structural expansion of TIR slot placeholders.
//!
//! Slot schema and occurrence facts come from `tir/slot_layout.rs`. This
//! module rebuilds a receiving template's tree with routed contributions
//! spliced in place of `from` nodes, and resolves `if from` guards against the
//! same routing.

use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::{Style, TemplateType};
use crate::compiler_frontend::ast::templates::tir::node::RetainedControlFlowRenderUnit;
use crate::compiler_frontend::ast::templates::tir::overlays::TemplateViewContext;
use crate::compiler_frontend::ast::templates::tir::refs::{
    TemplateTirChildReference, TemplateTirReference,
};
use crate::compiler_frontend::ast::templates::tir::slot_layout::template_has_runtime_slot_plan;
use crate::compiler_frontend::ast::templates::tir::summary::summarize_existing_root;
use crate::compiler_frontend::ast::templates::tir::view::TemplateTirPhase;
use crate::compiler_frontend::ast::templates::tir::{
    ConstructionOutput, TemplateIr, TemplateIrId, TemplateIrNode, TemplateIrNodeId,
    TemplateIrNodeKind, TemplateIrStore,
};
use crate::compiler_frontend::compiler_messages::CompilerStage;

use rustc_hash::FxHashMap;

use super::contributions::{TirSlotContributions, TirSlotReplay};
use super::helpers::{internal_infrastructure_failure, rebuild_root_sequence};

type SlotSchemaResult<T> = Result<T, TemplateError>;

/// Which slot occurrences one expansion pass resolves.
///
/// WHAT: `All` replaces every routed occurrence and fixes every unrouted one, and
///       `GuardsOnly` resolves `if from` guards against the same routing while
///       leaving every slot untouched.
/// WHY: a runtime slot plan copies the receiving tree before the handoff store
///      becomes read-only, so the guards in that tree are the one composition fact
///      it must fix up front; slots stay open for the plan's own site planning.
#[derive(Clone, Copy)]
enum SlotExpansionScope<'a> {
    All(&'a TirSlotReplay<'a>),
    GuardsOnly(&'a TirSlotContributions),
}

/// Remaps from an ordered capture source to its expanded replacement.
///
/// A captured source keeps one identity per application, so every occurrence
/// that reaches it again reuses the first expansion.
type CaptureRemaps = FxHashMap<TemplateIrNodeId, TemplateIrNodeId>;

// Boundary ownership: a runtime slot plan treats its template as a leaf. Constant
// composition marks the individual placeholders it fixed closed, so this fill may
// still descend into a composed receiver to reach contribution-authored slots that
// belong to the enclosing template. `slot_layout::template_has_runtime_slot_plan`
// is the shared whole-template predicate.

pub(crate) fn expand_tir_slot_placeholders_into(
    store: &mut TemplateIrStore,
    wrapper_template_id: TemplateIrId,
    replay: &TirSlotReplay<'_>,
) -> SlotSchemaResult<(TemplateIrNodeId, CaptureRemaps)> {
    let Some(template) = store.get_template(wrapper_template_id) else {
        return Err(internal_infrastructure_failure(
            "TIR slot expansion: wrapper template ID was not present in the store.",
        ));
    };
    let root = template.root;
    let mut capture_remaps = CaptureRemaps::default();
    let root = expand_tir_slot_placeholders_from_node(
        store,
        root,
        &mut capture_remaps,
        SlotExpansionScope::All(replay),
    )?;
    Ok((root, capture_remaps))
}

/// Resolves the `if from` guards of one wrapper application before runtime planning.
///
/// WHAT: returns the wrapper root with every reachable guard replaced by its body when
///       the application routed content to the guard's key, and by an empty sequence when
///       it did not. Slots and nested template phases stay exactly as authored.
/// WHY: a runtime slot plan copies the wrapper tree before the handoff store becomes
///      read-only, so a guard left in that tree has no later resolution point. Presence is
///      the receiving application's routing fact, which only this composition boundary
///      owns, and the guard body is already a child-template edge the copied tree can
///      render.
pub(crate) fn resolve_supplied_guards_in_wrapper_tree(
    store: &mut TemplateIrStore,
    wrapper_root: TemplateIrNodeId,
    routed_contributions: &TirSlotContributions,
) -> SlotSchemaResult<TemplateIrNodeId> {
    expand_tir_slot_placeholders_from_node(
        store,
        wrapper_root,
        &mut CaptureRemaps::default(),
        SlotExpansionScope::GuardsOnly(routed_contributions),
    )
}

/// A sequence can splice replay IDs directly. Roots and captures need an owned edge.
enum SlotExpansion<'a> {
    Node(TemplateIrNodeId),
    Replay(&'a [TemplateIrNodeId]),
}

impl SlotExpansion<'_> {
    fn into_node(
        self,
        store: &mut TemplateIrStore,
        original: TemplateIrNodeId,
    ) -> TemplateIrNodeId {
        match self {
            Self::Node(id) => id,
            Self::Replay(nodes) => store.push_node(TemplateIrNode::new(
                TemplateIrNodeKind::Sequence {
                    children: nodes.to_vec(),
                },
                store.get_node(original).and_then(|node| node.span),
            )),
        }
    }
}

fn expand_tir_slot_placeholders_from_node(
    store: &mut TemplateIrStore,
    node_id: TemplateIrNodeId,
    capture_remaps: &mut CaptureRemaps,
    scope: SlotExpansionScope<'_>,
) -> SlotSchemaResult<TemplateIrNodeId> {
    Ok(expand_slot_edge(store, node_id, capture_remaps, scope)?.into_node(store, node_id))
}

fn expand_slot_edge<'a>(
    store: &mut TemplateIrStore,
    node_id: TemplateIrNodeId,
    capture_remaps: &mut CaptureRemaps,
    scope: SlotExpansionScope<'a>,
) -> SlotSchemaResult<SlotExpansion<'a>> {
    if let Some(&expanded) = capture_remaps.get(&node_id) {
        return Ok(SlotExpansion::Node(expanded));
    }
    let capture = store
        .get_node(node_id)
        .and_then(|node| node.ordered_slot_capture);
    let expansion = expand_slot_node_inner(store, node_id, capture_remaps, scope)?;
    if let Some(capture) = capture {
        let mut expanded = expansion.into_node(store, node_id);
        if expanded != node_id {
            // A selected guard can return an existing body (possibly another
            // capture). Give the outer source its own edge, not the body's identity.
            let mut source = TemplateIrNode::new(
                TemplateIrNodeKind::Sequence {
                    children: vec![expanded],
                },
                store.get_node(node_id).and_then(|node| node.span),
            );
            source.ordered_slot_capture = Some(capture);
            expanded = store.push_node(source);
        }
        capture_remaps.insert(node_id, expanded);
        return Ok(SlotExpansion::Node(expanded));
    }
    Ok(expansion)
}

/// Reborrow each edge by ID: recursive rewrites can grow the store but never
/// mutate this sequence. Copy its unchanged prefix only at the first replacement.
fn rewrite_slot_sequence(
    store: &mut TemplateIrStore,
    parent: TemplateIrNodeId,
    count: usize,
    capture_remaps: &mut CaptureRemaps,
    scope: SlotExpansionScope<'_>,
) -> SlotSchemaResult<TemplateIrNodeId> {
    let mut replacement: Option<Vec<TemplateIrNodeId>> = None;
    for index in 0..count {
        let child = store.sequence_children(parent)?[index];
        let expansion = expand_slot_edge(store, child, capture_remaps, scope)?;
        if matches!(expansion, SlotExpansion::Node(id) if id == child) {
            if let Some(children) = &mut replacement {
                children.push(child);
            }
            continue;
        }
        let children = if let Some(children) = &mut replacement {
            children
        } else {
            let mut children = Vec::with_capacity(count);
            children.extend_from_slice(&store.sequence_children(parent)?[..index]);
            replacement.insert(children)
        };
        match expansion {
            SlotExpansion::Replay(nodes) => children.extend_from_slice(nodes),
            SlotExpansion::Node(changed) => {
                // A selected guard can expose a sequence or another capture.
                if let Some(TemplateIrNode {
                    kind: TemplateIrNodeKind::Sequence { children: nested },
                    ordered_slot_capture: None,
                    escape_html: false,
                    ..
                }) = store.get_node(changed)
                {
                    children.extend_from_slice(nested);
                } else {
                    children.push(changed);
                }
            }
        }
    }
    match replacement {
        Some(children) => rebuild_root_sequence(store, parent, children),
        None => Ok(parent),
    }
}

fn expand_slot_node_inner<'a>(
    store: &mut TemplateIrStore,
    node_id: TemplateIrNodeId,
    capture_remaps: &mut CaptureRemaps,
    scope: SlotExpansionScope<'a>,
) -> SlotSchemaResult<SlotExpansion<'a>> {
    use SlotExpansion::{Node, Replay};

    let Some(node) = store.get_node(node_id) else {
        return Err(internal_infrastructure_failure(
            "TIR slot expansion: node ID was not present in the store.",
        ));
    };

    let span = node.span;
    match &node.kind {
        TemplateIrNodeKind::Sequence { children } => {
            rewrite_slot_sequence(store, node_id, children.len(), capture_remaps, scope).map(Node)
        }
        TemplateIrNodeKind::SuppliedGuard { key, body } => {
            let presence = match scope {
                SlotExpansionScope::All(replay) => replay.routes.slot_has_routed_presence(key),
                SlotExpansionScope::GuardsOnly(routes) => routes.slot_has_routed_presence(key),
            };
            if !presence {
                return Ok(Replay(&[]));
            }
            expand_tir_slot_placeholders_from_node(store, *body, capture_remaps, scope).map(Node)
        }

        TemplateIrNodeKind::Slot { placeholder } => {
            let SlotExpansionScope::All(replay) = scope else {
                return Ok(Node(node_id));
            };
            if placeholder.closed {
                return Ok(Node(node_id));
            }

            // Presence alone suppresses a fallback, even for an empty named insert.
            if !replay.routes.slot_has_routed_presence(&placeholder.key)
                && let Some(fallback) = replay
                    .schema
                    .fallback(&placeholder.key, placeholder.default)
            {
                // Fix only this occurrence. Other applications share the open original.
                let mut placeholder = placeholder.clone();
                placeholder.default = Some(fallback);
                placeholder.closed = true;
                return Ok(Node(store.push_node(TemplateIrNode::new(
                    TemplateIrNodeKind::Slot { placeholder },
                    span,
                ))));
            }
            Ok(Replay(replay.nodes_for_slot(&placeholder.key)))
        }

        TemplateIrNodeKind::ChildTemplate { reference } => {
            let child_template_id = reference.root;
            let Some(child_template) = store.get_template(child_template_id) else {
                return Err(internal_infrastructure_failure(
                    "TIR slot expansion: child template ID was not present in the store.",
                ));
            };

            // A runtime-plan child owns every occurrence; the edge is a leaf for every
            // scope. Constant composition marks only its own placeholders closed, so a
            // contribution-authored slot inside it remains open for this fill.
            if template_has_runtime_slot_plan(child_template) {
                return Ok(Node(node_id));
            }

            let reference = *reference;
            let (head, inherits, role) = (
                node.is_head_receiver_application,
                node.inherits_slot_contract,
                node.ordered_role,
            );
            let child_root = child_template.root;

            let expanded_child_root =
                expand_tir_slot_placeholders_from_node(store, child_root, capture_remaps, scope)?;
            // Selection can erase all the nodes of an open declaration. Applying
            // that child must still consume it, even when its node IDs didn't change.
            if expanded_child_root == child_root
                && store.slot_declarations(child_template_id).is_none()
            {
                return Ok(Node(node_id));
            }
            let expanded_child_template_id =
                store.push_applied_template(child_template_id, expanded_child_root)?;
            store.remap_ordered_slot_fold_sources(expanded_child_template_id, capture_remaps);

            // The derived template is a structural version of this same occurrence, so it
            // keeps the occurrence identity.
            let mut expanded = TemplateIrNode::new(
                TemplateIrNodeKind::ChildTemplate {
                    reference: reference.with_root(expanded_child_template_id),
                },
                span,
            );
            expanded.is_head_receiver_application = head;
            expanded.inherits_slot_contract = inherits;
            expanded.ordered_role = role;
            Ok(Node(store.push_node(expanded)))
        }

        TemplateIrNodeKind::Conditional { .. }
        | TemplateIrNodeKind::Loop { .. }
        | TemplateIrNodeKind::RetainedNumericIntake(_) => {
            // The caller remaps a changed capture onto a distinct outer edge.
            let node = TemplateIrNode {
                ordered_slot_capture: None,
                ..node.clone()
            };
            let expanded = rewrite_slot_control(store, node_id, node, |store, root| {
                expand_tir_slot_placeholders_from_node(store, root, capture_remaps, scope)
            })?;
            Ok(Node(expanded.unwrap_or(node_id)))
        }

        TemplateIrNodeKind::Text { .. }
        | TemplateIrNodeKind::DynamicExpression { .. }
        | TemplateIrNodeKind::InsertContribution { .. }
        | TemplateIrNodeKind::Provenance(_)
        | TemplateIrNodeKind::AggregateOutput
        | TemplateIrNodeKind::RuntimeSlotSite { .. }
        | TemplateIrNodeKind::RuntimeSlotContributionSource { .. } => Ok(Node(node_id)),
    }
}

/// Rewrite both roots in layout order. Keep the original position when
/// neither contains an affected slot, including scalar intake leaves.
fn rewrite_slot_control(
    store: &mut TemplateIrStore,
    source: TemplateIrNodeId,
    node: TemplateIrNode,
    mut rewrite: impl FnMut(
        &mut TemplateIrStore,
        TemplateIrNodeId,
    ) -> SlotSchemaResult<TemplateIrNodeId>,
) -> SlotSchemaResult<Option<TemplateIrNodeId>> {
    let Some((body, wrapper)) = node.kind.control_roots() else {
        return Ok(None);
    };
    let slot_source = node.kind.slot_source_root();
    let updated_body = rewrite(store, body)?;
    let updated_wrapper = wrapper.map(|root| rewrite(store, root)).transpose()?;
    let updated_slot_source = slot_source.map(|root| rewrite(store, root)).transpose()?;
    if body == updated_body && wrapper == updated_wrapper && slot_source == updated_slot_source {
        return Ok(None);
    }
    derive_slot_control_with_source(
        store,
        source,
        node,
        updated_body,
        updated_wrapper,
        updated_slot_source,
    )
    .map(Some)
}

/// Structural derivation preserves occurrence metadata and authored header
/// sites. A retained header needs its own installation, not a second operand.
pub(super) fn derive_slot_control(
    store: &mut TemplateIrStore,
    source: TemplateIrNodeId,
    node: TemplateIrNode,
    updated_body: TemplateIrNodeId,
    updated_wrapper: Option<TemplateIrNodeId>,
) -> SlotSchemaResult<TemplateIrNodeId> {
    let slot_source = node.kind.slot_source_root();
    derive_slot_control_with_source(
        store,
        source,
        node,
        updated_body,
        updated_wrapper,
        slot_source,
    )
}

fn derive_slot_control_with_source(
    store: &mut TemplateIrStore,
    source: TemplateIrNodeId,
    mut node: TemplateIrNode,
    updated_body: TemplateIrNodeId,
    updated_wrapper: Option<TemplateIrNodeId>,
    updated_slot_source: Option<TemplateIrNodeId>,
) -> SlotSchemaResult<TemplateIrNodeId> {
    match &mut node.kind {
        TemplateIrNodeKind::Conditional { body, .. } => *body = updated_body,
        TemplateIrNodeKind::Loop {
            body,
            aggregate_wrapper,
            slot_source,
            ..
        } => {
            *body = updated_body;
            *aggregate_wrapper = updated_wrapper;
            if let (Some(slot_source), Some(updated_slot_source)) =
                (slot_source.as_mut(), updated_slot_source)
            {
                slot_source.source = updated_slot_source;
            }
        }
        TemplateIrNodeKind::RetainedNumericIntake(role) => {
            let (body, unit) = role.control_parts_mut().unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::AstConstruction,
                    "deriving a retained control without a body"
                )
            });
            *body = updated_body;
            if matches!(unit, Some(RetainedControlFlowRenderUnit::Loop { .. })) {
                // Routing into an ordered slot removes only the identity wrapper.
                *unit = Some(match updated_wrapper {
                    Some(aggregate_wrapper) => {
                        RetainedControlFlowRenderUnit::Loop { aggregate_wrapper }
                    }
                    None => RetainedControlFlowRenderUnit::Ordered,
                });
            }
            let id = store.push_node(node);
            store.replicate_pending_numeric_intakes_for_copied_node(source, id)?;
            return Ok(id);
        }
        _ => crate::compiler_bug!(
            CompilerStage::AstConstruction,
            "only control positions are derived"
        ),
    }
    Ok(store.push_node(node))
}

/// Keep the original child identity inside a boundary that routes as one
/// contribution. The outer style belongs to the next receiving occurrence.
pub(super) fn contribution_boundary(
    store: &mut TemplateIrStore,
    content: TemplateIrNodeId,
    output: ConstructionOutput,
) -> SlotSchemaResult<TemplateIrNodeId> {
    let span = store.node_mut(content)?.span;
    let summary = summarize_existing_root(store, content)?;
    let mut template = TemplateIr::new(
        content,
        Style::default(),
        TemplateType::String,
        summary,
        span,
    );
    template.output = output;
    let root = store.push_template(template);
    Ok(store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::ChildTemplate {
            reference: TemplateTirChildReference::new(
                root,
                TemplateTirPhase::Composed,
                TemplateViewContext::default(),
            ),
        },
        span,
    )))
}

/// Routes a control-headed text insert as one aggregate contribution.
///
/// WHAT: wraps a control-flow insert root in a child boundary that inherits the
///       receiving slot contract, then republishes the insert over a one-child
///       sequence.
/// WHY: routing lifts an insert's children out of its root. A shared `if` or
///      `loop` head must reach the receiver as a single contribution, so its
///      branches and iterations stay together instead of being split apart.
pub(crate) fn route_control_insert_as_one_contribution(
    store: &mut TemplateIrStore,
    insert: &mut TemplateTirReference,
) -> SlotSchemaResult<()> {
    let root = store.template_mut(insert.root)?.root;
    if matches!(
        store.node_mut(root)?.kind,
        TemplateIrNodeKind::Sequence { .. } | TemplateIrNodeKind::SuppliedGuard { .. }
    ) {
        return Ok(());
    }
    let edge = contribution_boundary(store, root, ConstructionOutput::Text)?;
    store.node_mut(edge)?.inherits_slot_contract = true;
    let span = store.node_mut(root)?.span;
    let sequence = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Sequence {
            children: vec![edge],
        },
        span,
    ));
    insert.root = store.push_structurally_derived_template(insert.root, sequence)?;
    Ok(())
}
