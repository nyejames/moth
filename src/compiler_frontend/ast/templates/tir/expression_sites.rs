//! Effective expression-site traversal over the paired TIR and expression owners.
//! Exact TIR identities and named structural transitions remain the authority for
//! overlays. Nested template values enter their independently retained view.

use crate::compiler_frontend::ast::const_values::required_calls::has_required_call;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionView,
};
use crate::compiler_frontend::ast::templates::template_control_flow::TemplateLoopHeader;
use crate::compiler_frontend::ast::templates::tir::TemplateIrNodeId;
use crate::compiler_frontend::ast::templates::tir::ids::TemplateSlotPlanId;
use crate::compiler_frontend::ast::templates::tir::node::{
    TemplateIrNodeKind, TemplateLoopHeaderExpressionSites, TirSlotPlaceholder,
};
use crate::compiler_frontend::ast::templates::tir::overlays::TirSlotResolutionKind;
use crate::compiler_frontend::ast::templates::tir::view::{TirView, TirViewIdentity};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use std::cell::Cell;
use std::collections::HashSet;

/// One item emitted by the structural payload walk in authored order.
///
/// WHAT: an expression payload, or the generated-failure inputs of a loop header emitted
///       between the header's operands and the loop body.
/// WHY: failure classification must classify a building template's runtime loop guards exactly
///      where HIR lowers them. A second expression-only walk could not place them in order.
pub(crate) enum TemplatePayload<'expressions> {
    Expression(ExpressionView<'expressions>),
    LoopFailure(LoopFailureSite),
    Retained(TemplateIrNodeId),
}

/// The generated-failure inputs of one structurally reachable loop header.
///
/// WHAT: copies the resolved header facts and effective expression IDs that decide whether the
///       loop lowers a zero-step, no-progress or ordinal failure, and where that failure is
///       labelled.
/// WHY: classification reads these from the same walk that resolves effective overlays, so the
///      pending failure facts of a building template match its later runtime handoff.
#[derive(Clone, Copy, Debug)]
pub(crate) enum LoopFailureSite {
    Range {
        domain: NumericScalar,
        fast_math: bool,
        has_index_binding: bool,
        start: ExprId,
        step: Option<ExprId>,
    },

    Collection {
        /// Present exactly when the header authored a step.
        step: Option<ExprId>,
    },
}

/// Walks expression payloads only. Loop generated failures stay invisible to callers that own
/// no failure semantics, such as type validation and dead-span collection.
pub(crate) fn walk_tir_view_expression_payloads<'expressions>(
    view: &TirView<'_>,
    expressions: &'expressions AstExpressionBuilder,
    visitor: &mut impl FnMut(ExpressionView<'expressions>) -> Result<(), InfrastructureFailure>,
) -> Result<(), InfrastructureFailure> {
    let mut payload_visitor = |payload| match payload {
        TemplatePayload::Expression(expression) => visitor(expression),
        TemplatePayload::LoopFailure(_) | TemplatePayload::Retained(_) => Ok(()),
    };
    let mut state = PayloadWalkState::new(expressions, &mut payload_visitor, true);
    walk_view(&mut state, view, None)
}

/// Inspect the routed sources before expansion can repeat or reorder them.
/// This is a dependency query, not execution: selectors and bodies stay intact.
pub(super) fn sources_have_required_call(
    view: &TirView<'_>,
    expressions: &AstExpressionBuilder,
    sources: impl Iterator<Item = TemplateIrNodeId>,
) -> Result<bool, InfrastructureFailure> {
    let found = Cell::new(false);
    let mut visitor = |payload| {
        if let TemplatePayload::Expression(expression) = payload
            && !found.get()
        {
            found.set(has_required_call(
                expression.id(),
                expressions,
                view.store(),
            )?);
        }
        Ok(())
    };
    let mut state = PayloadWalkState::new(expressions, &mut visitor, true);
    for source in sources {
        walk_node(&mut state, view, source, None)?;
        if found.get() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Walks expression payloads and loop generated-failure sites in authored order.
pub(crate) fn walk_tir_view_failure_payloads<'expressions>(
    view: &TirView<'_>,
    expressions: &'expressions AstExpressionBuilder,
    visitor: &mut impl FnMut(TemplatePayload<'expressions>) -> Result<(), InfrastructureFailure>,
) -> Result<(), InfrastructureFailure> {
    let mut state = PayloadWalkState::new(expressions, visitor, false);
    walk_view(&mut state, view, None)
}

/// Shared state for the effective render walk.
struct PayloadWalkState<'expressions, V> {
    expressions: &'expressions AstExpressionBuilder,
    visitor: V,
    /// Exact views already entered by this walk.
    ///
    /// Shared template values can be reached through a structural child, a slot plan and an
    /// expression operand. Entering each exact view once keeps payload order stable and avoids
    /// repeated traversal of the same structural tree.
    completed_views: HashSet<TirViewIdentity>,
    /// Validation and required-call discovery include structural sources.
    /// Runtime failure classification follows only the emitted tree and plans.
    include_structural_sources: bool,
}

impl<'expressions, V> PayloadWalkState<'expressions, V>
where
    V: FnMut(TemplatePayload<'expressions>) -> Result<(), InfrastructureFailure>,
{
    fn new(
        expressions: &'expressions AstExpressionBuilder,
        visitor: V,
        include_structural_sources: bool,
    ) -> Self {
        Self {
            expressions,
            visitor,
            completed_views: HashSet::new(),
            include_structural_sources,
        }
    }
}

fn effective<'expressions>(
    view: &TirView<'_>,
    expressions: &'expressions AstExpressionBuilder,
    site: super::ids::ExpressionSiteId,
    structural: ExprId,
) -> Result<ExpressionView<'expressions>, InfrastructureFailure> {
    match view.effective_expression_for_site(expressions, site)? {
        Some(expression) => Ok(expression),
        None => expressions.view(structural),
    }
}

/// Walks one template root through the effective render edges the runtime handoff materializes.
///
/// WHAT: follows a runtime slot plan's wrapper root, contribution sources and slot sites in
///       emitted order.
/// WHY: generated failures inside plan-owned render roots are not structural children, so a
///      root-only walk would let HIR discover work the AST never classified.
fn walk_view<'expressions, V>(
    state: &mut PayloadWalkState<'expressions, V>,
    view: &TirView<'_>,
    inherited_active_plan: Option<TemplateSlotPlanId>,
) -> Result<(), InfrastructureFailure>
where
    V: FnMut(TemplatePayload<'expressions>) -> Result<(), InfrastructureFailure>,
{
    if !state.completed_views.insert(view.identity()) {
        return Ok(());
    }

    let (root, runtime_slot_plan) = {
        let template = view.root_template()?;
        (template.root, template.runtime_slot_plan)
    };

    if let Some(slot_plan_id) = runtime_slot_plan {
        walk_node(state, view, root, Some(slot_plan_id))?;

        let slot_plan = view.store().get_slot_plan(slot_plan_id).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "TIR payload walk referenced a missing runtime slot plan.",
            )
        })?;
        for render_root in slot_plan.render_roots() {
            walk_node(state, view, render_root, Some(slot_plan_id))?;
        }
    } else {
        // A value slot inside an absent guard can disappear entirely.
        // Its captured argument still executes and needs its callee ready.
        if state.include_structural_sources {
            for &source in view.store().retained_slot_sources(view.root_ref()) {
                walk_node(state, view, source, inherited_active_plan)?;
            }
        }
        walk_node(state, view, root, inherited_active_plan)?;
    }

    Ok(())
}

/// Walks one effective node and its render children in emitted order.
fn walk_node<'expressions, V>(
    state: &mut PayloadWalkState<'expressions, V>,
    view: &TirView<'_>,
    node: TemplateIrNodeId,
    active_slot_plan: Option<TemplateSlotPlanId>,
) -> Result<(), InfrastructureFailure>
where
    V: FnMut(TemplatePayload<'expressions>) -> Result<(), InfrastructureFailure>,
{
    match &view.effective_node(node)?.kind {
        TemplateIrNodeKind::Sequence { children } => {
            for &child in children {
                walk_node(state, view, child, active_slot_plan)?;
            }
        }
        TemplateIrNodeKind::DynamicExpression {
            expression,
            site_id,
            ..
        } => {
            let expressions = state.expressions;
            visit_expression(view, expressions, *site_id, *expression, &mut state.visitor)?;
        }
        TemplateIrNodeKind::Conditional {
            selector,
            selector_site_id,
            body,
        } => {
            let expressions = state.expressions;
            visit_expression(
                view,
                expressions,
                *selector_site_id,
                selector.condition_expression(),
                &mut state.visitor,
            )?;
            walk_node(state, view, *body, active_slot_plan)?;
        }
        TemplateIrNodeKind::SuppliedGuard { body, .. } => {
            // A guard that reaches the runtime handoff is absent: composition replaces a
            // selected guard with its body. Its body therefore emits nothing and owns no
            // executable failure at this position, but validation still walks authored code.
            if state.include_structural_sources {
                walk_node(state, view, *body, active_slot_plan)?;
            }
        }
        TemplateIrNodeKind::Loop {
            header,
            header_sites,
            slot_source,
            body,
            aggregate_wrapper,
            ..
        } => {
            let expressions = state.expressions;
            if let Some(failure_site) =
                visit_loop_header(view, expressions, header, *header_sites, &mut state.visitor)?
            {
                (state.visitor)(TemplatePayload::LoopFailure(failure_site))?;
            }
            if let Some(slot_source) = slot_source {
                walk_node(state, view, slot_source.source, active_slot_plan)?;
            }
            walk_node(state, view, *body, active_slot_plan)?;
            if let Some(wrapper) = aggregate_wrapper {
                walk_node(state, view, *wrapper, active_slot_plan)?;
            }
        }
        TemplateIrNodeKind::ChildTemplate { reference } => {
            let child_view = view.structural_child(*reference)?;
            walk_view(state, &child_view, active_slot_plan)?;
        }
        TemplateIrNodeKind::InsertContribution { template } => {
            let helper_view = view.structural_helper(*template)?;
            walk_view(state, &helper_view, active_slot_plan)?;
        }
        TemplateIrNodeKind::Slot { placeholder } => {
            walk_slot(state, view, placeholder, active_slot_plan)?;
        }
        kind @ TemplateIrNodeKind::RetainedNumericIntake(_) => {
            (state.visitor)(TemplatePayload::Retained(node))?;
            if let Some((body, aggregate)) = kind.control_roots() {
                for root in std::iter::once(body).chain(aggregate) {
                    walk_node(state, view, root, active_slot_plan)?;
                }
            }
        }
        TemplateIrNodeKind::Text { .. }
        | TemplateIrNodeKind::AggregateOutput
        | TemplateIrNodeKind::RuntimeSlotSite { .. }
        | TemplateIrNodeKind::RuntimeSlotContributionSource { .. }
        | TemplateIrNodeKind::Provenance(_) => {}
    }
    Ok(())
}

/// Walks one slot occurrence: routed sources, then authored fallback.
fn walk_slot<'expressions, V>(
    state: &mut PayloadWalkState<'expressions, V>,
    view: &TirView<'_>,
    placeholder: &TirSlotPlaceholder,
    active_slot_plan: Option<TemplateSlotPlanId>,
) -> Result<(), InfrastructureFailure>
where
    V: FnMut(TemplatePayload<'expressions>) -> Result<(), InfrastructureFailure>,
{
    if placeholder.closed {
        // A closed occurrence keeps its authored fallback and accepts no routed content.
        return Ok(());
    }

    let Some(resolution) = view.effective_slot_resolution(placeholder.occurrence_id)? else {
        // An authored fallback is constant text, which owns no executable failure.
        return Ok(());
    };
    if let TirSlotResolutionKind::Resolved { sources } = &resolution.kind {
        for source in sources {
            let source_view = view.resolved_slot_source(*source)?;
            walk_view(state, &source_view, active_slot_plan)?;
        }
    }
    Ok(())
}

/// Emits one expression payload and returns its effective ID, which loop failure sites use to
/// label the generated failure at the position HIR lowers it.
fn visit_expression<'expressions>(
    view: &TirView<'_>,
    expressions: &'expressions AstExpressionBuilder,
    site: super::ids::ExpressionSiteId,
    structural: ExprId,
    visitor: &mut impl FnMut(TemplatePayload<'expressions>) -> Result<(), InfrastructureFailure>,
) -> Result<ExprId, InfrastructureFailure> {
    let expression = effective(view, expressions, site, structural)?;
    let id = expression.id();
    visitor(TemplatePayload::Expression(expression))?;
    Ok(id)
}

/// Visits loop header operands in evaluation order and returns the generated-failure inputs the
/// loop owns once those operands are evaluated. Conditional loops own none.
fn visit_loop_header<'expressions>(
    view: &TirView<'_>,
    expressions: &'expressions AstExpressionBuilder,
    header: &TemplateLoopHeader,
    sites: TemplateLoopHeaderExpressionSites,
    visitor: &mut impl FnMut(TemplatePayload<'expressions>) -> Result<(), InfrastructureFailure>,
) -> Result<Option<LoopFailureSite>, InfrastructureFailure> {
    match (header, sites) {
        (
            TemplateLoopHeader::Conditional { condition },
            TemplateLoopHeaderExpressionSites::Conditional { condition: site },
        ) => {
            visit_expression(view, expressions, site, *condition, visitor)?;
            Ok(None)
        }
        (
            TemplateLoopHeader::SlotCollection { .. },
            TemplateLoopHeaderExpressionSites::SlotCollection,
        ) => Ok(None),
        (
            TemplateLoopHeader::Collection { iterable, step, .. },
            TemplateLoopHeaderExpressionSites::Collection {
                iterable: site,
                step: step_site,
            },
        ) => {
            visit_expression(view, expressions, site, *iterable, visitor)?;
            let step = match (step, step_site) {
                (Some(step), Some(site)) => {
                    Some(visit_expression(view, expressions, site, *step, visitor)?)
                }
                (None, None) => None,
                _ => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "TIR expression walk found mismatched collection step site.",
                    ));
                }
            };
            Ok(Some(LoopFailureSite::Collection { step }))
        }
        (
            TemplateLoopHeader::Range { bindings, range },
            TemplateLoopHeaderExpressionSites::Range { start, end, step },
        ) => {
            let start_expression =
                visit_expression(view, expressions, start, range.start, visitor)?;
            visit_expression(view, expressions, end, range.end, visitor)?;
            let step_expression = match (step, range.step) {
                (Some(site), Some(expression)) => Some(visit_expression(
                    view,
                    expressions,
                    site,
                    expression,
                    visitor,
                )?),
                (None, None) => None,
                _ => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "TIR expression walk found mismatched range step site.",
                    ));
                }
            };
            Ok(Some(LoopFailureSite::Range {
                domain: range.domain,
                fast_math: range.fast_math,
                has_index_binding: bindings.index.is_some(),
                start: start_expression,
                step: step_expression,
            }))
        }
        _ => Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "TIR expression walk found mismatched loop-header expression sites.",
        )),
    }
}
