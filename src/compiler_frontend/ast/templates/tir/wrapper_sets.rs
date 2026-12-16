//! TIR wrapper-set and wrapper-context overlay helpers.
//!
//! WHAT: owns wrapper-set equivalence, direct-child decorator composites,
//! conditional slot-wrapper composition, and wrapper-context overlay
//! construction. The overlays record inherited wrapper sets and `$fresh`
//! suppression for child-template occurrences on a template’s authoritative
//! structural root. A named insert is transparent at routing, so its
//! decoration travels with each routed child rather than the carrier.
//!
//! WHY: wrapper sets and wrapper-context overlays both describe how
//! `$before`/`$after` decorator wrappers apply to child-template boundaries.
//! Keeping set composition, wrapper-reference normalization, and overlay
//! construction in one module makes that boundary explicit without leaking
//! store internals into the template construction orchestrator.
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::tir::ConstructionOutput;

use crate::compiler_frontend::ast::templates::template::{SlotKey, Style, Template, TemplateType};
use crate::compiler_frontend::ast::templates::tir::contribution_shape::ContributionShape;
use crate::compiler_frontend::ast::templates::tir::ids::{
    ChildTemplateOccurrenceId, TemplateIrId, TemplateIrNodeId, TemplateWrapperSetId,
};
use crate::compiler_frontend::ast::templates::tir::node::{
    RetainedControlFlowRenderUnit, RetainedNumericIntakeRole, TemplateIr, TemplateIrNode,
    TemplateIrNodeKind, TirSlotPlaceholder,
};
use crate::compiler_frontend::ast::templates::tir::overlays::{
    TemplateViewContext, TirWrapperApplicationMode, TirWrapperContext, TirWrapperContextOverlay,
};
use crate::compiler_frontend::ast::templates::tir::refs::TemplateTirReference;
use crate::compiler_frontend::ast::templates::tir::refs::{
    TemplateTirChildReference, TemplateWrapperReference,
};
use crate::compiler_frontend::ast::templates::tir::store::TemplateIrStore;
use crate::compiler_frontend::ast::templates::tir::summary::summarize_existing_root;
use crate::compiler_frontend::ast::templates::tir::view::{TemplateTirPhase, validate_context};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::instrumentation::{
    AstCounter, add_ast_counter, increment_ast_counter,
};
use std::cell::RefCell;
use std::rc::Rc;

/// Returns true when two wrapper template ref vectors are equivalent.
///
/// WHAT: compares the two vectors element-wise using `TemplateWrapperReference`
/// equality. Two sets are equivalent exactly when the effective references and
/// their pending text-only conditions match in the same order.
///
/// Empty wrapper vectors are always equivalent, so control-flow children that
/// receive no inherited wrappers share one side-table entry.
///
/// WHY: wrapper-set reuse must never merge wrappers that differ in dynamic
/// behavior, formatter output, slot routing, or conditional semantics. Identity
/// comparison on all three fields is the safe, precise reuse authority; no
/// intermediate content representation is inspected.
pub(crate) fn wrapper_sets_are_equivalent(
    left: &[TemplateWrapperReference],
    right: &[TemplateWrapperReference],
) -> bool {
    left.len() == right.len() && left.iter().zip(right.iter()).all(|(l, r)| l == r)
}

/// Combines the placeholder wrapper sets that apply if a contribution emits output.
///
/// The child wrapper set respects `$fresh` on the contribution. The applied
/// wrapper set respects the placeholder's parent-skip flag. The existing set
/// order is preserved so runtime and folded paths build the same nesting.
pub(crate) fn conditional_wrapper_set_for_contribution(
    store: &mut TemplateIrStore,
    child_wrapper_set: Option<TemplateWrapperSetId>,
    applied_child_wrapper_set: Option<TemplateWrapperSetId>,
    skip_parent_child_wrappers: bool,
    shape: ContributionShape,
) -> Result<Option<TemplateWrapperSetId>, InfrastructureFailure> {
    let mut combined = Vec::new();

    if let Some(wrapper_set_id) = child_wrapper_set {
        let wrapper_set = store.get_wrapper_set(wrapper_set_id).ok_or_else(|| {
            InfrastructureFailure::internal(CompilerStage::AstConstruction,
                "TIR slot composition: conditional child wrapper set ID was not present in the store.",
            )
        })?;

        if !shape.skips_parent_child_wrappers() {
            combined.extend(wrapper_set.wrappers.iter().copied());
        }
    }

    if let Some(wrapper_set_id) = applied_child_wrapper_set {
        let wrapper_set = store.get_wrapper_set(wrapper_set_id).ok_or_else(|| {
            InfrastructureFailure::internal(CompilerStage::AstConstruction,
                "TIR slot composition: conditional applied wrapper set ID was not present in the store.",
            )
        })?;

        if !skip_parent_child_wrappers {
            combined.extend(wrapper_set.wrappers.iter().copied());
        }
    }

    if combined.is_empty() {
        Ok(None)
    } else {
        Ok(Some(store.push_or_reuse_wrapper_set(&combined)))
    }
}

/// Merges wrappers already attached to a control-flow template with a new set.
///
/// Additional wrappers are appended after existing wrappers to retain the
/// established innermost-to-outermost order.
pub(crate) fn merge_wrapper_sets(
    store: &mut TemplateIrStore,
    existing: Option<TemplateWrapperSetId>,
    additional: TemplateWrapperSetId,
) -> Result<TemplateWrapperSetId, InfrastructureFailure> {
    let mut combined = Vec::new();

    if let Some(existing_id) = existing {
        let existing_set = store.get_wrapper_set(existing_id).ok_or_else(|| {
            InfrastructureFailure::internal(CompilerStage::AstConstruction,
                "TIR slot composition: existing conditional wrapper set ID was not present in the store.",
            )
        })?;
        combined.extend(existing_set.wrappers.iter().copied());
    }

    let additional_set = store.get_wrapper_set(additional).ok_or_else(|| {
        InfrastructureFailure::internal(CompilerStage::AstConstruction,
            "TIR slot composition: additional conditional wrapper set ID was not present in the store.",
        )
    })?;
    combined.extend(additional_set.wrappers.iter().copied());

    Ok(store.push_or_reuse_wrapper_set(&combined))
}

/// Converts a wrapper `Template` into an effective module-local wrapper reference.
///
/// WHAT: extracts the template's TIR reference (root, phase, value context)
///       and validates its overlay and template identity in the active store.
/// WHY: wrapper references carry only module-local root, phase, and overlay
///      identity because every TIR value in this AST build uses one store.
///
/// Returns `Err` when the wrapper has no valid TIR identity or its overlay or
/// template entry is missing. These are internal invariant failures.
pub(crate) fn wrapper_reference_for_template(
    template: &Template,
    current_store: &TemplateIrStore,
) -> Result<TemplateWrapperReference, InfrastructureFailure> {
    let reference = &template.tir_reference;
    validate_context(
        current_store,
        reference.context,
        "wrapper-reference normalization",
    )?;
    current_store.get_template(reference.root).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "wrapper-reference normalization: template {} was missing from the current store.",
                reference.root
            ),
        )
    })?;

    Ok(TemplateWrapperReference::new(
        reference.root,
        reference.phase,
        reference.context,
    ))
}

// -------------------------
//  Direct-child decorator composite
// -------------------------

/// Composes the optional `$before` and `$after` edges into one direct-child wrapper.
///
/// WHAT: builds a `Sequence` of the original prefix and suffix template
///       references around exactly one compiler-created default-slot
///       placeholder. The prefix/suffix references keep their exact root,
///       phase and view context, so structural resources, formatting overlays
///       and named-slot routing are unchanged.
///
/// A prefix or suffix value may itself declare `$before`/`$after`, so its
/// reference context can carry a nested wrapper-context overlay for the
/// fixed children that decorator owns. Retaining that context on the
/// child edge lets the shared named-fill walk resolve the enclosing
/// application's named contributions without flattening the edge context.
/// WHY: direct-child wrapper machinery consumes one wrapper per occurrence.
///      Keeping the two decorator edges as one composite prevents a second
///      composition pipeline and gives the implicit child exactly one
///      insertion point.
///
/// The composite is published at `Composed`: its root is built directly from
/// already-composed prefix/suffix references and one compiler-created slot, so
/// no parser-owned composition remains. Wrapper sets hand this reference to
/// preparation and public projection, which require `Composed`-or-later
/// identity, and structural transitions only carry a wrapper's own context
/// dimensions from `Composed` onwards. Labeling it `Parsed` would understate
/// the finished root and discard named-fill context added to the composite.
///
/// Inferred owners may replace the provisional text root at its existing
/// identity. Forwarded slots and wrapper sets keep their authored attachment.
///
/// Returns `Err` when a referenced template, node or summary is missing from
/// the active store. Those are internal invariant failures.
pub(crate) fn compose_child_decorator_wrapper(
    store: &mut TemplateIrStore,
    before: Option<(TemplateWrapperReference, Option<OrderedContributionRole>)>,
    after: Option<(TemplateWrapperReference, Option<OrderedContributionRole>)>,
    output: ConstructionOutput,
    provisional: Option<TemplateIrId>,
) -> Result<TemplateWrapperReference, InfrastructureFailure> {
    let before_span = wrapper_reference_span(store, before.map(|(reference, _)| reference))?;
    let after_span = wrapper_reference_span(store, after.map(|(reference, _)| reference))?;
    let composite_span = before_span.or(after_span);

    let mut children = Vec::with_capacity(3);
    if let Some((before, role)) = before {
        children.push(push_wrapper_child_node(store, before, role, before_span));
    }

    let placeholder = TirSlotPlaceholder::with_wrapper_sets(
        SlotKey::Default,
        store.next_slot_occurrence_id(),
        None,
        None,
        None,
        false,
    );
    children.push(store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Slot { placeholder },
        None,
    )));

    if let Some((after, role)) = after {
        children.push(push_wrapper_child_node(store, after, role, after_span));
    }

    let root = store.push_node(TemplateIrNode::new(
        TemplateIrNodeKind::Sequence { children },
        composite_span,
    ));
    let summary = summarize_existing_root(store, root)?;
    let mut template = TemplateIr::new(
        root,
        Style::default(),
        TemplateType::String,
        summary,
        composite_span,
    );
    template.output = output;
    let template_id = if let Some(id) = provisional {
        *store.template_mut(id)? = template;
        store.settle_provisional_wrapper(id, output);
        id
    } else {
        store.push_template(template)
    };

    Ok(TemplateWrapperReference::new(
        template_id,
        TemplateTirPhase::Composed,
        TemplateViewContext::default(),
    ))
}

fn push_wrapper_child_node(
    store: &mut TemplateIrStore,
    reference: TemplateWrapperReference,
    role: Option<OrderedContributionRole>,
    span: Option<crate::compiler_frontend::source::SourceSpan>,
) -> TemplateIrNodeId {
    let occurrence_id = store.next_child_template_occurrence_id();
    let mut node = TemplateIrNode::new(
        TemplateIrNodeKind::ChildTemplate {
            reference: reference.into_structural_child_reference(),
            occurrence_id,
        },
        span,
    );
    node.ordered_role = role;
    store.push_node(node)
}

fn wrapper_reference_span(
    store: &TemplateIrStore,
    reference: Option<TemplateWrapperReference>,
) -> Result<Option<crate::compiler_frontend::source::SourceSpan>, InfrastructureFailure> {
    let Some(reference) = reference else {
        return Ok(None);
    };
    store
        .get_template(reference.root)
        .map(|template| template.span)
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "child decorator composition referenced a missing wrapper template.",
            )
        })
}

// -------------------------
//  Wrapper-context overlay construction
// -------------------------

/// An insert disappears during routing. Keep each decorated child as a single
/// output-conditioned contribution, with the insert's opt-out facing the receiver.
pub(crate) fn attach_insert_edges(
    store: &mut TemplateIrStore,
    insert: &mut TemplateTirReference,
    wrappers: &[TemplateWrapperReference],
    fresh: bool,
) -> Result<(), crate::compiler_frontend::ast::templates::error::TemplateError> {
    use super::slot_composition::schema::contribution_boundary;
    let root = store.template_mut(insert.root)?.root;
    let mut children = match &store.node_mut(root)?.kind {
        TemplateIrNodeKind::Sequence { children } => children.clone(),
        // Shared control heads route one aggregate even without decorators.
        _ => vec![root],
    };
    let mut set = None;
    let mut changed = false;
    for child in &mut children {
        let guard = match store.node_mut(*child)?.kind {
            TemplateIrNodeKind::SuppliedGuard { key, body } => Some((key, body)),
            _ => None,
        };
        let content = guard.map_or(*child, |(_, body)| body);
        let control = content == root;
        let skip_edges = match store.node_mut(content)?.kind {
            TemplateIrNodeKind::ChildTemplate { reference, .. } => {
                child_skips_parent_wrappers(store, &reference)?
            }
            _ if control || guard.is_some() => false,
            _ => continue,
        };
        let edges = if wrappers.is_empty() || skip_edges {
            None
        } else {
            Some(*set.get_or_insert_with(|| store.push_or_reuse_wrapper_set(wrappers)))
        };
        if !control && edges.is_none() && fresh == skip_edges {
            continue;
        }
        let edge = contribution_boundary(store, content, ConstructionOutput::Text, edges, fresh)?;
        if control {
            store.node_mut(edge)?.inherits_slot_contract = true;
        }
        *child = if let Some((key, _)) = guard {
            let span = store.node_mut(*child)?.span;
            store.push_node(TemplateIrNode::new(
                TemplateIrNodeKind::SuppliedGuard { key, body: edge },
                span,
            ))
        } else {
            edge
        };
        changed = true;
    }
    if changed {
        let span = store.node_mut(root)?.span;
        let root = store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Sequence { children },
            span,
        ));
        insert.root = store.push_structurally_derived_template(
            insert.root,
            root,
            super::DerivedTemplateMetadata::preserve_source(),
        )?;
    }
    Ok(())
}

/// Attaches a wrapper-context overlay to a template's TIR reference.
///
/// WHAT: walks the owning template's structural root, finds every
/// `ChildTemplate` occurrence, and records `$fresh` suppression or inherited
/// wrapper-set context. The resulting overlay is composed with the reference's
/// current view context so downstream `TirView` resolution applies wrappers at
/// child-template boundaries without mutating shared structural roots.
///
/// WHY: wrapper-context overlay construction is TIR-owned because wrapper-set
/// composition, overlay storage, and wrapper-reference validation already
/// live here. Moving the traversal out of the template construction orchestrator
/// keeps the orchestrator focused on ordering and lets the wrapper owner enforce
/// required authority and propagate failures.
///
/// Overlay rules:
/// - `$fresh` suppresses only the immediate parent's wrappers.
/// - Ordinary children use `Always`; structurally control-flow children use
///   `IfChildEmits`.
/// - Wrapper order is unchanged.
/// - No contexts means no wrapper overlay is attached.
///
/// Missing owning template, root node, traversed node, child store, child
/// template, or overlay composition failures return `InfrastructureFailure` instead of
/// silently skipping.
pub(crate) fn attach_wrapper_context_overlay(
    tir_reference: &mut TemplateTirReference,
    inherited_wrapper_refs: &[TemplateWrapperReference],
    store_handle: &Rc<RefCell<TemplateIrStore>>,
) -> Result<(), InfrastructureFailure> {
    // Validate ownership and read the root before mutating anything. Required
    // authority is proven before durable wrapper or overlay state is allocated.
    let root = {
        let store = store_handle.borrow();
        validate_context(
            &store,
            tir_reference.context,
            "wrapper-context current reference",
        )?;
        store
            .get_template(tir_reference.root)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    format!(
                        "wrapper-context overlay: owning template {} not found in store.",
                        tir_reference.root
                    ),
                )
            })?
            .root
    };

    increment_ast_counter(AstCounter::TemplateTirChildWrapperCalls);

    let mut pending_contexts = Vec::new();
    {
        let store = store_handle.borrow();
        collect_wrapper_contexts(&store, root, inherited_wrapper_refs, &mut pending_contexts)?;
    }

    if pending_contexts.is_empty() {
        return Ok(());
    }

    let applied_wrapper_count = pending_contexts
        .iter()
        .filter(|context| !context.skip_parent_child_wrappers)
        .count();
    add_ast_counter(
        AstCounter::TemplateTirChildWrapperHits,
        applied_wrapper_count,
    );

    // Every inherited context uses the same ordered wrapper references. Allocate
    // or reuse that set once, after the full structural walk has validated all
    // nodes and child references.
    let inherited_wrapper_set = if pending_contexts
        .iter()
        .any(|context| !context.skip_parent_child_wrappers)
    {
        let mut store = store_handle.borrow_mut();
        let wrapper_set_id = store.push_or_reuse_wrapper_set(inherited_wrapper_refs);
        Some(wrapper_set_id)
    } else {
        None
    };

    let contexts = pending_contexts
        .into_iter()
        .map(|context| {
            let inherited_wrapper_set = if context.skip_parent_child_wrappers {
                None
            } else {
                inherited_wrapper_set
            };

            (
                context.occurrence_id,
                TirWrapperContext {
                    inherited_wrapper_set,
                    skip_parent_child_wrappers: context.skip_parent_child_wrappers,
                    application_mode: context.application_mode,
                },
            )
        })
        .collect();

    let mut store = store_handle.borrow_mut();
    let wrapper_overlay_id =
        store.allocate_wrapper_context_overlay(TirWrapperContextOverlay { contexts })?;
    let wrapper_only_context = TemplateViewContext {
        expression_overlay: None,
        slot_resolution: None,
        wrapper_context: Some(wrapper_overlay_id),
    };
    let merged_context = tir_reference.context.merge(wrapper_only_context);

    tir_reference.context = merged_context;
    if !tir_reference.phase.is_at_least(TemplateTirPhase::Composed) {
        tir_reference.phase = TemplateTirPhase::Composed;
    }
    Ok(())
}

/// Validated occurrence context collected before wrapper-set allocation.
struct PendingWrapperContext {
    occurrence_id: ChildTemplateOccurrenceId,
    skip_parent_child_wrappers: bool,
    application_mode: TirWrapperApplicationMode,
}

/// Recursively collects wrapper contexts for child-template occurrences in the
/// structural tree rooted at `node_id`.
///
/// WHAT: traverses concrete and retained structural control-flow nodes plus
///       `Sequence` nodes to find `ChildTemplate` occurrences. Retained roles
///       expose their prepared body and, for loops, their aggregate wrapper.
///       For each occurrence, resolves the child template's metadata directly
///       from the module store and records `$fresh` suppression or inherited
///       wrapper-set context.
///
/// WHY: wrapper context belongs to the occurrence in the owning structural
///      tree. This traversal does not recurse into a child's own root — it only
///      walks the structural containers that surround child-template
///      occurrences. The store is borrowed immutably for the entire traversal
///      and no mutation occurs until `collect_wrapper_contexts` returns, so the
///      node kind can be matched directly without cloning child vectors into a
///      transient fact enum.
fn collect_wrapper_contexts(
    store: &TemplateIrStore,
    node_id: TemplateIrNodeId,
    inherited_wrapper_refs: &[TemplateWrapperReference],
    contexts: &mut Vec<PendingWrapperContext>,
) -> Result<(), InfrastructureFailure> {
    let node = store.get_node(node_id).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "wrapper-context overlay: traversed TIR node {} not found in store.",
                node_id
            ),
        )
    })?;

    match &node.kind {
        TemplateIrNodeKind::ChildTemplate {
            reference,
            occurrence_id,
        } => {
            if child_skips_parent_wrappers(store, reference)? {
                contexts.push(PendingWrapperContext {
                    occurrence_id: *occurrence_id,
                    skip_parent_child_wrappers: true,
                    application_mode: TirWrapperApplicationMode::Always,
                });
            } else if !inherited_wrapper_refs.is_empty() {
                contexts.push(PendingWrapperContext {
                    occurrence_id: *occurrence_id,
                    skip_parent_child_wrappers: false,
                    // A settled application may emit nothing even if its guard has already
                    // disappeared from the tree. An authored empty string still emits.
                    application_mode: TirWrapperApplicationMode::IfChildEmits,
                });
            }
        }
        TemplateIrNodeKind::Sequence { children } => {
            for child_id in children {
                collect_wrapper_contexts(store, *child_id, inherited_wrapper_refs, contexts)?;
            }
        }
        TemplateIrNodeKind::Conditional { body, .. }
        | TemplateIrNodeKind::SuppliedGuard { body, .. } => {
            collect_wrapper_contexts(store, *body, inherited_wrapper_refs, contexts)?;
        }
        TemplateIrNodeKind::Loop {
            body,
            aggregate_wrapper,
            ..
        } => {
            collect_wrapper_contexts(store, *body, inherited_wrapper_refs, contexts)?;
            if let Some(wrapper_id) = aggregate_wrapper {
                collect_wrapper_contexts(store, *wrapper_id, inherited_wrapper_refs, contexts)?;
            }
        }
        TemplateIrNodeKind::RetainedNumericIntake(role) if role.completes_into_control_flow() => {
            let (body, aggregate_wrapper) = match *role {
                RetainedNumericIntakeRole::ConditionalLoopCondition {
                    body, render_unit, ..
                }
                | RetainedNumericIntakeRole::LoopRange {
                    body, render_unit, ..
                }
                | RetainedNumericIntakeRole::LoopCollection {
                    body, render_unit, ..
                } => match render_unit {
                    Some(RetainedControlFlowRenderUnit::Ordered) => (body, None),
                    Some(RetainedControlFlowRenderUnit::Loop { aggregate_wrapper }) => {
                        (body, Some(aggregate_wrapper))
                    }
                    Some(RetainedControlFlowRenderUnit::Conditional) => {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            format!(
                                "wrapper-context overlay: retained loop position {node_id} has a conditional render unit.",
                            ),
                        ));
                    }
                    None => {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            format!(
                                "wrapper-context overlay: retained loop position {node_id} has no prepared render unit.",
                            ),
                        ));
                    }
                },
                RetainedNumericIntakeRole::ConditionalSelector {
                    body, render_unit, ..
                } => match render_unit {
                    Some(
                        RetainedControlFlowRenderUnit::Ordered
                        | RetainedControlFlowRenderUnit::Conditional,
                    ) => (body, None),
                    Some(RetainedControlFlowRenderUnit::Loop { .. }) => {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            format!(
                                "wrapper-context overlay: retained conditional position {node_id} has a loop render unit.",
                            ),
                        ));
                    }
                    None => {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            format!(
                                "wrapper-context overlay: retained conditional position {node_id} has no prepared render unit.",
                            ),
                        ));
                    }
                },
                RetainedNumericIntakeRole::Expression { .. } => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        format!(
                            "wrapper-context overlay: retained expression position {node_id} was reported as control flow.",
                        ),
                    ));
                }
            };

            collect_wrapper_contexts(store, body, inherited_wrapper_refs, contexts)?;
            if let Some(aggregate_wrapper) = aggregate_wrapper {
                collect_wrapper_contexts(
                    store,
                    aggregate_wrapper,
                    inherited_wrapper_refs,
                    contexts,
                )?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// `$fresh` affects this occurrence in the parent, not the child's own root.
fn child_skips_parent_wrappers(
    current_store: &TemplateIrStore,
    reference: &TemplateTirChildReference,
) -> Result<bool, InfrastructureFailure> {
    validate_context(
        current_store,
        reference.context,
        "wrapper-context child reference",
    )?;
    let child = current_store.get_template(reference.root).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            format!(
                "wrapper-context overlay: child template {} not found in current store.",
                reference.root
            ),
        )
    })?;
    Ok(child.style.skip_parent_child_wrappers)
}
