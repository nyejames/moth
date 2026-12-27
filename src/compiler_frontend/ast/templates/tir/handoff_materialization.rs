//! Owned runtime-template handoff materialization from TIR.
//!
//! WHAT: builds an owned, recursive runtime-template tree from an exact `TirView`
//! for the AST-to-HIR boundary.
//!
//! WHY: HIR should consume finalized runtime template metadata without holding
//! raw `TemplateIrId`, `TemplateIrNodeId`, or `TemplateSlotPlanId` values. This
//! module keeps those IDs internal to AST/TIR traversal and returns the neutral
//! owned handoff shapes defined in `runtime_handoff.rs` that HIR lowering
//! consumes directly.

use crate::compiler_frontend::ast::const_values::store::{
    ConstStringValue, ConstValueId, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExpressionOperationView, ExpressionView,
};
use crate::compiler_frontend::ast::templates::runtime_handoff::{
    OrderedContributionRole, OwnedRuntimeLoopHead, OwnedRuntimeLoopHeadReceiver,
    OwnedRuntimeSlotApplicationHandoff, OwnedRuntimeSlotContributionSource,
    OwnedRuntimeSlotLoopSource, OwnedRuntimeSlotSite, OwnedRuntimeTemplateBody,
    OwnedRuntimeTemplateHandoff, OwnedRuntimeTemplateNode,
};
use crate::compiler_frontend::ast::templates::styles::escape_html::{
    html_expansion, push_escaped_html_text,
};
use crate::compiler_frontend::ast::templates::tir::construction_output::ConstructionOutput;
use crate::compiler_frontend::ast::templates::tir::preparation::{
    TemplatePreparation, TemplatePreparationOutcome,
};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::folded_value::{
    OwnedFoldedString, OwnedFoldedStringPiece, owned_folded_string_from_const_string,
    owned_folded_string_from_const_value, resolve_const_value,
};
use crate::compiler_frontend::type_coercion::string::{
    fold_constant_to_string, fold_lane_to_string, lane_string_member,
};

use crate::compiler_frontend::ast::templates::template_slots::RuntimeSlotContributionSourceId;
use crate::compiler_frontend::ast::templates::tir::expression_constness::{
    effective_branch_selector_for_view, effective_loop_header_for_view,
};
use crate::compiler_frontend::ast::templates::tir::ids::{
    TemplateIrId, TemplateIrNodeId, TemplateSlotPlanId,
};
use crate::compiler_frontend::ast::templates::tir::node::{TemplateIr, TemplateIrNodeKind};
use crate::compiler_frontend::ast::templates::tir::overlays::TirSlotResolutionKind;
use crate::compiler_frontend::ast::templates::tir::slot_plan::TemplateSlotPlan;
use crate::compiler_frontend::ast::templates::tir::view::{TirView, TirViewIdentity};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::instrumentation::{AstCounter, increment_ast_counter};
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use rustc_hash::FxHashMap;
use std::collections::HashSet;

/// Neutral payload selected by the prepared root, not the first runtime reason.
#[derive(Debug)]
pub(crate) enum PreparedRuntimeHandoff {
    RuntimeTemplate(OwnedRuntimeTemplateHandoff),
    RuntimeSlotApplication(OwnedRuntimeSlotApplicationHandoff),
}

/// A direct application owns its captures. Fixed text needs the enclosing
/// template to retain its destination layout.
pub(crate) fn owned_runtime_handoff_for_prepared_view(
    prepared: &TemplatePreparation,
    view: TirView<'_>,
    expressions: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    string_table: &StringTable,
    module_resources: Option<&ModuleResourceTable>,
) -> Result<PreparedRuntimeHandoff, InfrastructureFailure> {
    validate_prepared_runtime(prepared, &view)?;
    let template = view.root_template()?;
    let mut materializer =
        RuntimeHandoffMaterializer::new(expressions, const_values, string_table, module_resources);

    if let Some(slot_plan_id) = template.runtime_slot_plan
        && !matches!(template.output, ConstructionOutput::FixedText(_))
    {
        let application = materializer.materialize_runtime_slot_application_by_parts(
            &view,
            template,
            slot_plan_id,
        )?;
        return Ok(PreparedRuntimeHandoff::RuntimeSlotApplication(application));
    }

    let handoff = materializer.materialize_template(&view, template, None)?;
    Ok(PreparedRuntimeHandoff::RuntimeTemplate(handoff))
}

fn validate_prepared_runtime(
    prepared: &TemplatePreparation,
    view: &TirView<'_>,
) -> Result<(), InfrastructureFailure> {
    if prepared.identity != view.identity() {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "TIR runtime handoff preparation root/phase/context identity does not match the supplied view.",
        ));
    }

    if !matches!(prepared.outcome, TemplatePreparationOutcome::Runtime(_)) {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "TIR runtime handoff received a non-runtime preparation outcome.",
        ));
    }

    Ok(())
}

fn ordered_slot_root(
    root: OwnedRuntimeTemplateNode,
    output: ConstructionOutput,
    capacity_bound: Option<usize>,
) -> OwnedRuntimeTemplateNode {
    match output {
        ConstructionOutput::Ordered {
            collection_type,
            element_type,
        } => OwnedRuntimeTemplateNode::Ordered {
            collection_type,
            element_type,
            capacity_bound,
            body: Box::new(root),
        },
        _ => root,
    }
}

/// A mixed runtime render can still contain a completed text body. Specialise that
/// body without another fold so targets that already support the text need no unary op.
fn escape_completed_text_children(children: &mut [OwnedRuntimeTemplateNode]) -> bool {
    fn visit_text(
        node: &mut OwnedRuntimeTemplateNode,
        visit: &mut impl FnMut(&mut OwnedFoldedString),
    ) -> bool {
        match node {
            OwnedRuntimeTemplateNode::Text { text } => {
                visit(text);
                true
            }
            OwnedRuntimeTemplateNode::Provenance(_) => true,
            OwnedRuntimeTemplateNode::Sequence {
                children,
                escape_html: false,
                ..
            } => children.iter_mut().all(|child| visit_text(child, visit)),
            OwnedRuntimeTemplateNode::ChildTemplate { template, .. } => match &mut template.body {
                OwnedRuntimeTemplateBody::Render(body) => visit_text(body, visit),
                _ => false,
            },
            _ => false,
        }
    }

    // First prove the whole sequence is completed before modifying any part of it.
    // A runtime value or a slot replay must remain inside the single runtime operation.
    if !children
        .iter_mut()
        .all(|child| visit_text(child, &mut |_| {}))
    {
        return false;
    }
    for child in children {
        visit_text(child, &mut escape_completed_text);
    }
    true
}

fn escape_completed_text(text: &mut OwnedFoldedString) {
    fn encode(text: &mut String) {
        let (expansion, _) = html_expansion(text);
        if expansion != 0 {
            let mut escaped = String::with_capacity(text.len() + expansion);
            push_escaped_html_text(&mut escaped, text);
            *text = escaped;
        }
    }

    match text {
        OwnedFoldedString::Text(text) => encode(text),
        OwnedFoldedString::Pieces(pieces) => {
            for piece in pieces {
                match piece {
                    OwnedFoldedStringPiece::Text(text) => encode(text),
                    OwnedFoldedStringPiece::Resource(_, depth)
                    | OwnedFoldedStringPiece::SiteRoot(depth)
                    | OwnedFoldedStringPiece::GeneratedLink(_, depth) => *depth += 1,
                }
            }
        }
    }
}

#[derive(Default)]
struct OrderedCaptureFrame {
    minimum_owner: usize,
    ids: FxHashMap<(usize, TemplateIrNodeId), RuntimeSlotContributionSourceId>,
    inherited_sources: Vec<OwnedRuntimeSlotContributionSource>,
}

struct RuntimeHandoffMaterializer<'a> {
    active_views: HashSet<TirViewIdentity>,
    ordered_captures: Vec<OrderedCaptureFrame>,
    capture_owners: Vec<(TemplateIrId, usize)>,
    next_capture_owner: usize,
    next_capture_source: usize,
    capture_execution_boundary: Option<usize>,
    loop_markers: Vec<TemplateIrNodeId>,
    expressions: &'a AstExpressionBuilder,
    const_values: &'a ConstValueStore,
    string_table: &'a StringTable,
    module_resources: Option<&'a ModuleResourceTable>,
}

impl<'a> RuntimeHandoffMaterializer<'a> {
    fn new(
        expressions: &'a AstExpressionBuilder,
        const_values: &'a ConstValueStore,
        string_table: &'a StringTable,
        module_resources: Option<&'a ModuleResourceTable>,
    ) -> Self {
        Self {
            active_views: HashSet::new(),
            ordered_captures: Vec::new(),
            capture_owners: Vec::new(),
            next_capture_owner: 0,
            next_capture_source: 0,
            capture_execution_boundary: None,
            loop_markers: Vec::new(),
            expressions,
            const_values,
            string_table,
            module_resources,
        }
    }

    fn materialize_template(
        &mut self,
        view: &TirView<'_>,
        template: &TemplateIr,
        active_slot_plan: Option<TemplateSlotPlanId>,
    ) -> Result<OwnedRuntimeTemplateHandoff, InfrastructureFailure> {
        let identity = view.identity();
        if !self.active_views.insert(identity) {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("TIR handoff: exact view {identity:?} re-entered while still active."),
            ));
        }

        let scoped = self.push_capture_owner(view);
        let result = self.materialize_template_body(view, template, active_slot_plan);
        if scoped {
            self.capture_owners.pop();
        }
        self.active_views.remove(&identity);
        result
    }

    /// Captures are owned by an application occurrence, not just by a reusable
    /// authored source or by the runtime plan that contains the occurrence.
    fn push_capture_owner(&mut self, view: &TirView<'_>) -> bool {
        let id = view.root_ref();
        if view.store().ordered_slot_fold_sources(id).is_empty() {
            return false;
        }
        self.capture_owners.push((id, self.next_capture_owner));
        self.next_capture_owner += 1;
        true
    }

    fn materialize_template_body(
        &mut self,
        view: &TirView<'_>,
        template: &TemplateIr,
        active_slot_plan: Option<TemplateSlotPlanId>,
    ) -> Result<OwnedRuntimeTemplateHandoff, InfrastructureFailure> {
        let id = view.root_ref();
        let span = template.span;
        let runtime_slot_plan = template.runtime_slot_plan;
        let root = template.root;
        // A nested view may have been filled since the estimate on the
        // definition was recorded. The completed view proved its declared cap.
        let capacity_bound = template
            .capacity_bound
            .filter(|_| self.active_views.len() == 1);
        let output = template.output;
        let body = if let Some(slot_plan_id) = runtime_slot_plan {
            OwnedRuntimeTemplateBody::RuntimeSlotApplication(Box::new(
                self.materialize_runtime_slot_application_by_parts(view, template, slot_plan_id)?,
            ))
        } else if output.is_ordered() || !view.store().ordered_slot_fold_sources(id).is_empty() {
            let local_owner = self.capture_execution_boundary.and_then(|start| {
                let &(owner, serial) = self.capture_owners.get(start..)?.last()?;
                (owner == id).then_some(serial)
            });
            let needs_capture_frame = (self.ordered_captures.is_empty() || local_owner.is_some())
                && !view.store().ordered_slot_fold_sources(id).is_empty();
            if needs_capture_frame {
                self.ordered_captures.push(OrderedCaptureFrame {
                    minimum_owner: local_owner.unwrap_or_default(),
                    ..OrderedCaptureFrame::default()
                });
            }
            let body = (|| {
                if !self.ordered_captures.is_empty() {
                    self.stage_ordered_captures(view, id, active_slot_plan)?;
                }
                self.materialize_node(view, root, active_slot_plan)
            })();
            // Restore the enclosing scope before propagating a failed body.
            let captures = needs_capture_frame.then(|| {
                self.ordered_captures.pop().unwrap_or_else(|| {
                    crate::compiler_bug!(
                        CompilerStage::AstConstruction,
                        "missing capture frame for template {id}"
                    )
                })
            });
            let wrapper = ordered_slot_root(body?, output, capacity_bound);
            if let Some(captures) = captures {
                OwnedRuntimeTemplateBody::RuntimeSlotApplication(Box::new(
                    OwnedRuntimeSlotApplicationHandoff {
                        wrapper,
                        contribution_sources: captures.inherited_sources,
                        slot_sites: Vec::new(),
                        inherits_slot_plan: !self.ordered_captures.is_empty(),
                    },
                ))
            } else {
                OwnedRuntimeTemplateBody::Render(wrapper)
            }
        } else {
            OwnedRuntimeTemplateBody::Render(self.materialize_node(view, root, active_slot_plan)?)
        };

        let ConstructionOutput::FixedText(collection_type) = output else {
            return Ok(OwnedRuntimeTemplateHandoff { body });
        };
        // The fixed bound operates on a render node, not on the slot application itself.
        let node = match body {
            OwnedRuntimeTemplateBody::Render(node) => node,
            body @ OwnedRuntimeTemplateBody::RuntimeSlotApplication(_) => {
                OwnedRuntimeTemplateNode::ChildTemplate {
                    template: Box::new(OwnedRuntimeTemplateHandoff { body }),
                    span,
                }
            }
        };
        if self.active_views.len() == 1 && capacity_bound.is_none() {
            return Err(InfrastructureFailure::hir_transformation(
                "Fixed text handoff is missing its capacity proof.",
            ));
        }
        let node = OwnedRuntimeTemplateNode::FixedText {
            collection_type,
            capacity_bound,
            body: Box::new(node),
        };
        Ok(OwnedRuntimeTemplateHandoff {
            body: OwnedRuntimeTemplateBody::Render(node),
        })
    }

    fn materialize_control_body(
        &mut self,
        view: &TirView<'_>,
        body: TemplateIrNodeId,
        active_slot_plan: Option<TemplateSlotPlanId>,
    ) -> Result<OwnedRuntimeTemplateNode, InfrastructureFailure> {
        let previous = self
            .capture_execution_boundary
            .replace(self.capture_owners.len());
        let result = self.materialize_node(view, body, active_slot_plan);
        self.capture_execution_boundary = previous;
        result
    }

    fn materialize_runtime_slot_application_by_parts(
        &mut self,
        view: &TirView<'_>,
        receiver: &TemplateIr,
        slot_plan_id: TemplateSlotPlanId,
    ) -> Result<OwnedRuntimeSlotApplicationHandoff, InfrastructureFailure> {
        let slot_plan = self.get_slot_plan(view, slot_plan_id)?;
        // A runtime slot application sets `inherits_slot_plan: false`, so HIR
        // cannot resolve its source IDs through any enclosing application.
        // Isolate the capture stack and source counter while materializing both
        // its contribution sources and its body so nested captures stay local.
        let saved_captures = std::mem::take(&mut self.ordered_captures);
        let saved_owners = std::mem::take(&mut self.capture_owners);
        let saved_boundary = self.capture_execution_boundary.take();
        let saved_next_source = std::mem::replace(
            &mut self.next_capture_source,
            slot_plan.contribution_sources.len(),
        );
        let result = (|| {
            let contribution_sources =
                self.materialize_contribution_sources(view, slot_plan, slot_plan_id)?;
            self.ordered_captures.push(OrderedCaptureFrame::default());
            let scoped = self.push_capture_owner(view);
            let application = (|| {
                self.stage_ordered_captures(view, view.root_ref(), Some(slot_plan_id))?;
                let wrapper = self.materialize_node(view, receiver.root, Some(slot_plan_id))?;
                let slot_sites = self.materialize_slot_sites(view, slot_plan, slot_plan_id)?;
                let bound = receiver
                    .capacity_bound
                    .filter(|_| self.active_views.len() <= 1);
                let wrapper = ordered_slot_root(wrapper, receiver.output, bound);

                Ok(OwnedRuntimeSlotApplicationHandoff {
                    wrapper,
                    contribution_sources,
                    slot_sites,
                    inherits_slot_plan: false,
                })
            })();
            if scoped {
                self.capture_owners.pop();
            }
            let captures = self
                .ordered_captures
                .pop()
                .expect("this slot application pushed a capture frame");
            let mut application = application?;
            application
                .contribution_sources
                .extend(captures.inherited_sources);
            Ok(application)
        })();
        self.ordered_captures = saved_captures;
        self.capture_owners = saved_owners;
        self.capture_execution_boundary = saved_boundary;
        self.next_capture_source = saved_next_source;
        result
    }

    fn stage_ordered_captures(
        &mut self,
        view: &TirView<'_>,
        template: TemplateIrId,
        active_slot_plan: Option<TemplateSlotPlanId>,
    ) -> Result<(), InfrastructureFailure> {
        for &source in view.store().ordered_slot_fold_sources(template) {
            self.materialize_node(view, source, active_slot_plan)?;
        }
        Ok(())
    }

    fn materialize_contribution_sources(
        &mut self,
        view: &TirView<'_>,
        slot_plan: &TemplateSlotPlan,
        slot_plan_id: TemplateSlotPlanId,
    ) -> Result<Vec<OwnedRuntimeSlotContributionSource>, InfrastructureFailure> {
        let mut sources = Vec::with_capacity(slot_plan.contribution_sources.len());

        for source in &slot_plan.contribution_sources {
            let root = self.materialize_node(view, source.render_root, Some(slot_plan_id))?;
            sources.push(OwnedRuntimeSlotContributionSource {
                source: source.source,
                render_root: ordered_slot_root(root, source.output, None),
            });
        }

        Ok(sources)
    }

    fn materialize_slot_sites(
        &mut self,
        view: &TirView<'_>,
        slot_plan: &TemplateSlotPlan,
        slot_plan_id: TemplateSlotPlanId,
    ) -> Result<Vec<OwnedRuntimeSlotSite>, InfrastructureFailure> {
        let mut sites = Vec::with_capacity(slot_plan.slot_sites.len());

        for site in &slot_plan.slot_sites {
            let root = if let TemplateIrNodeKind::Slot { placeholder } =
                &view.effective_node(site.render_root)?.kind
                && let Some(default) = placeholder.default
            {
                self.materialize_slot_default(default, site.output, site.span)?
            } else {
                self.materialize_node(view, site.render_root, Some(slot_plan_id))?
            };
            sites.push(OwnedRuntimeSlotSite {
                site: site.site,
                render_root: root,
                span: site.span,
            });
        }

        Ok(sites)
    }

    fn materialize_inline_render(
        &mut self,
        view: &TirView<'_>,
        mut expression: ExpressionView<'_>,
        ordered: bool,
        span: Option<SourceSpan>,
    ) -> Result<Option<OwnedRuntimeTemplateNode>, InfrastructureFailure> {
        // Transparent interpolation and normalization must not seal an inline
        // render into a completed value before its parent tests for output.
        loop {
            match expression.operation() {
                ExpressionOperationView::Coerce { value, .. } if ordered => expression = value,
                ExpressionOperationView::Template(template)
                    if view
                        .store()
                        .stored_template_kind(template.tir_reference)
                        .is_none() =>
                {
                    let reference = template.tir_reference;
                    return self
                        .materialize_child_template_node(
                            view.nested_template_value(reference)?,
                            None,
                            span,
                        )
                        .map(Some);
                }
                ExpressionOperationView::RuntimeTemplate(handoff) if ordered => {
                    return Ok(Some(OwnedRuntimeTemplateNode::ChildTemplate {
                        template: Box::new(handoff.clone()),
                        span,
                    }));
                }
                ExpressionOperationView::RuntimeSlotApplication(handoff) if ordered => {
                    return Ok(Some(OwnedRuntimeTemplateNode::ChildTemplate {
                        template: Box::new(OwnedRuntimeTemplateHandoff {
                            body: OwnedRuntimeTemplateBody::RuntimeSlotApplication(Box::new(
                                handoff.clone(),
                            )),
                        }),
                        span,
                    }));
                }
                _ => return Ok(None),
            }
        }
    }

    /// Materializes one TIR node through the canonical handoff walker.
    ///
    /// WHAT: keeps ordinary node materialization on one structural traversal,
    ///       including conditionals, loops and module-local child-template roots.
    /// WHY: one walker keeps capture staging and slot-site ownership checks
    ///      identical for every structural shape.
    fn materialize_node(
        &mut self,
        view: &TirView<'_>,
        id: TemplateIrNodeId,
        active_slot_plan: Option<TemplateSlotPlanId>,
    ) -> Result<OwnedRuntimeTemplateNode, InfrastructureFailure> {
        let node = view.effective_node(id)?;
        if matches!(node.kind, TemplateIrNodeKind::AggregateOutput)
            && let Some(depth) = self
                .loop_markers
                .iter()
                .rev()
                .position(|marker| *marker == id)
        {
            increment_ast_counter(AstCounter::RuntimeSlotHandoffOwnedNodesMaterialized);
            return Ok(OwnedRuntimeTemplateNode::LoopAggregate(depth));
        }
        if let Some((identity, output)) = node.ordered_slot_capture
            && let Some(owner) = self
                .capture_owners
                .iter()
                .rev()
                .find_map(|&(template, owner)| {
                    view.store()
                        .ordered_slot_fold_sources(template)
                        .iter()
                        .any(|source| {
                            view.store()
                                .get_node(*source)
                                .and_then(|source| source.ordered_slot_capture)
                                .is_some_and(|(authored, _)| identity == authored)
                        })
                        .then_some(owner)
                })
            && let Some(frame_index) = self
                .ordered_captures
                .iter()
                .rposition(|frame| owner >= frame.minimum_owner)
        {
            let key = (owner, identity);
            let source = if let Some(&source) = self.ordered_captures[frame_index].ids.get(&key) {
                source
            } else {
                // Lower children first: a capture can consume an earlier inherited
                // capture as well as this application's authored slot sources.
                let root = self.materialize_node_body(view, node, active_slot_plan)?;
                let source = RuntimeSlotContributionSourceId(self.next_capture_source);
                self.next_capture_source += 1;
                let frame = &mut self.ordered_captures[frame_index];
                frame.ids.insert(key, source);
                frame
                    .inherited_sources
                    .push(OwnedRuntimeSlotContributionSource {
                        source,
                        render_root: ordered_slot_root(root, output, None),
                    });
                source
            };
            return Ok(OwnedRuntimeTemplateNode::RuntimeSlotContributionSource {
                source,
                span: node.span,
            });
        }
        self.materialize_node_body(view, node, active_slot_plan)
    }

    fn materialize_node_body(
        &mut self,
        view: &TirView<'_>,
        node: &super::node::TemplateIrNode,
        active_slot_plan: Option<TemplateSlotPlanId>,
    ) -> Result<OwnedRuntimeTemplateNode, InfrastructureFailure> {
        let owned_node = match &node.kind {
            TemplateIrNodeKind::Sequence { children } => {
                let mut owned_children = Vec::with_capacity(children.len());
                for child in children {
                    owned_children.push(self.materialize_node(view, *child, active_slot_plan)?);
                }

                let escape_html =
                    node.escape_html && !escape_completed_text_children(&mut owned_children);
                Ok(OwnedRuntimeTemplateNode::Sequence {
                    children: owned_children,
                    escape_html,
                    span: node.span,
                })
            }

            TemplateIrNodeKind::Text { text, .. } => Ok(OwnedRuntimeTemplateNode::Text {
                text: OwnedFoldedString::Text(self.string_table.resolve(*text).to_owned()),
            }),

            TemplateIrNodeKind::DynamicExpression {
                expression,
                origin: _,
                site_id,
            } => {
                let effective_expression = view
                    .effective_expression_for_site(self.expressions, *site_id)?
                    .unwrap_or(self.expressions.view(*expression)?);

                let inline = view.store().renders_inline(node, *expression);
                if inline
                    && view
                        .store()
                        .is_skipped_inline_fold(effective_expression.id())
                {
                    if let Some(facts) = effective_expression.occurrence_facts()
                        && !facts.provenance.is_empty()
                    {
                        return Ok(OwnedRuntimeTemplateNode::Provenance(
                            facts.provenance.clone(),
                        ));
                    }
                    Ok(OwnedRuntimeTemplateNode::Sequence {
                        children: Vec::new(),
                        escape_html: false,
                        span: node.span,
                    })
                } else if inline
                    && let Some(child) = self.materialize_inline_render(
                        view,
                        effective_expression,
                        node.ordered_role.is_some(),
                        node.span,
                    )?
                {
                    Ok(match node.ordered_role {
                        Some(role) => OwnedRuntimeTemplateNode::OrderedChild {
                            child: Box::new(child),
                            role,
                            requires_output: role == OrderedContributionRole::StoreOne,
                            span: node.span,
                        },
                        None => child,
                    })
                } else if let Some(role) = node.ordered_role {
                    Ok(OwnedRuntimeTemplateNode::OrderedExpression {
                        expression: effective_expression.id(),
                        role,
                        span: node.span,
                    })
                } else if let ExpressionOperationView::Constant(id) =
                    effective_expression.operation()
                    && let Some(ConstValuePayload::String(value @ ConstStringValue::Pieces(_))) =
                        self.const_values.payload(id)
                {
                    let resources = self.module_resources.ok_or_else(|| {
                        InfrastructureFailure::internal(CompilerStage::AstConstruction,
                            "TIR runtime handoff reached a structural string without the issuing module resource table.",
                        )
                    })?;
                    let text =
                        owned_folded_string_from_const_string(value, resources, self.string_table)?;
                    Ok(OwnedRuntimeTemplateNode::Text { text })
                } else {
                    Ok(OwnedRuntimeTemplateNode::DynamicExpression {
                        expression: effective_expression.id(),
                        span: node.span,
                    })
                }
            }
            TemplateIrNodeKind::ChildTemplate { reference } => {
                let child_view = view.structural_child(*reference)?;
                let child_template = child_view.root_template()?;
                let handoff =
                    self.materialize_template(&child_view, child_template, active_slot_plan)?;
                let child_handoff = match handoff.body {
                    OwnedRuntimeTemplateBody::Render(OwnedRuntimeTemplateNode::FixedText {
                        body,
                        ..
                    }) if node.is_head_receiver_application => *body,
                    _ => OwnedRuntimeTemplateNode::ChildTemplate {
                        template: Box::new(handoff),
                        span: node.span,
                    },
                };

                Ok(match node.ordered_role {
                    Some(role) => OwnedRuntimeTemplateNode::OrderedChild {
                        child: Box::new(child_handoff),
                        role,
                        requires_output: role == OrderedContributionRole::StoreOne
                            && child_template.is_receiver_application,
                        span: node.span,
                    },
                    None => child_handoff,
                })
            }

            TemplateIrNodeKind::Conditional {
                selector,
                selector_site_id,
                body,
            } => {
                let effective_selector = effective_branch_selector_for_view(
                    view,
                    self.expressions,
                    selector.as_ref(),
                    *selector_site_id,
                )?;
                let selector = effective_selector.unwrap_or_else(|| selector.as_ref().clone());
                let body = if selector.skips_body(self.expressions, self.const_values)? {
                    OwnedRuntimeTemplateNode::Sequence {
                        children: Vec::new(),
                        escape_html: false,
                        span: node.span,
                    }
                } else {
                    self.materialize_control_body(view, *body, active_slot_plan)?
                };

                Ok(OwnedRuntimeTemplateNode::Conditional {
                    selector: Box::new(selector),
                    body: Box::new(body),
                    span: node.span,
                })
            }

            TemplateIrNodeKind::Loop {
                header,
                header_sites,
                body,
                aggregate_wrapper,
                slot_source,
            } => {
                let step_provenance = slot_source
                    .as_ref()
                    .map(|source| &source.step_provenance)
                    .filter(|provenance| !provenance.is_empty())
                    .cloned();
                let slot_source = slot_source
                    .as_ref()
                    .map(|slot_source| {
                        let source =
                            self.materialize_node(view, slot_source.source, active_slot_plan)?;
                        Ok::<_, InfrastructureFailure>(OwnedRuntimeSlotLoopSource {
                            collection_type: slot_source.collection_type,
                            element_type: slot_source.element_type,
                            source,
                            step: slot_source.step,
                        })
                    })
                    .transpose()?
                    .map(Box::new);
                let header =
                    effective_loop_header_for_view(view, self.expressions, header, *header_sites)?
                        .unwrap_or_else(|| header.clone());
                // Header evaluation remains observable. Neither the entry
                // captures nor the body have a runtime site on a zero trip.
                let inactive =
                    header.skips_body(self.expressions, self.const_values, self.string_table)?;
                let body_node = if inactive {
                    OwnedRuntimeTemplateNode::Sequence {
                        children: Vec::new(),
                        escape_html: false,
                        span: node.span,
                    }
                } else {
                    self.materialize_control_body(view, *body, active_slot_plan)?
                };

                let aggregate_wrapper = if !inactive && let Some(wrapper_id) = aggregate_wrapper {
                    Some(Box::new(self.materialize_loop_aggregate(
                        view,
                        *wrapper_id,
                        active_slot_plan,
                    )?))
                } else {
                    None
                };

                let owned_loop = OwnedRuntimeTemplateNode::Loop {
                    header,
                    slot_source,
                    body: Box::new(body_node),
                    aggregate_wrapper,
                    span: node.span,
                };
                // The owned loop keeps only the step's value, so its dependencies travel beside it.
                Ok(match step_provenance {
                    Some(provenance) => OwnedRuntimeTemplateNode::Sequence {
                        children: vec![
                            OwnedRuntimeTemplateNode::Provenance(provenance),
                            owned_loop,
                        ],
                        escape_html: false,
                        span: node.span,
                    },
                    None => owned_loop,
                })
            }

            TemplateIrNodeKind::AggregateOutput => Ok(OwnedRuntimeTemplateNode::AggregateOutput),

            TemplateIrNodeKind::RuntimeSlotSite { plan, site } => {
                if Some(*plan) != active_slot_plan {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "TIR HIR handoff materialization found a runtime slot site outside its owning slot application.",
                    ));
                }

                let slot_plan = self.get_slot_plan(view, *plan)?;
                let Some(stored) = slot_plan.slot_sites.get(site.0) else {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "TIR HIR handoff materialization found an out-of-range runtime slot site.",
                    ));
                };
                if stored.site != *site {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "TIR HIR handoff materialization found a slot site whose stored identity does not match its index.",
                    ));
                }

                Ok(OwnedRuntimeTemplateNode::RuntimeSlotSite {
                    site: *site,
                    span: node.span,
                })
            }

            TemplateIrNodeKind::RuntimeSlotContributionSource { plan, source } => {
                if Some(*plan) != active_slot_plan {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "TIR HIR handoff materialization found a runtime slot contribution marker outside its owning slot application.",
                    ));
                }
                let slot_plan = self.get_slot_plan(view, *plan)?;
                let Some(stored) = slot_plan.contribution_sources.get(source.0) else {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "TIR HIR handoff materialization found an out-of-range runtime slot contribution source.",
                    ));
                };
                if stored.source != *source {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "TIR HIR handoff materialization found a contribution source whose stored identity does not match its index.",
                    ));
                }

                Ok(OwnedRuntimeTemplateNode::RuntimeSlotContributionSource {
                    source: *source,
                    span: node.span,
                })
            }

            TemplateIrNodeKind::Provenance(provenance) => {
                Ok(OwnedRuntimeTemplateNode::Provenance(provenance.clone()))
            }

            // An unresolved guard has no routed presence, so it never emits at runtime.
            // Composition replaces a selected guard with its body before handoff, so a guard
            // reaching this materializer can only mean the absent case.
            TemplateIrNodeKind::SuppliedGuard { .. } => Ok(OwnedRuntimeTemplateNode::Sequence {
                children: Vec::new(),
                escape_html: false,
                span: node.span,
            }),

            TemplateIrNodeKind::Slot { placeholder } => {
                if !placeholder.closed
                    && let Some(resolution) =
                        view.effective_slot_resolution(placeholder.occurrence_id)?
                {
                    if let TirSlotResolutionKind::Resolved { sources } = &resolution.kind {
                        return self.materialize_resolved_slot_sources(
                            view,
                            sources,
                            node.span,
                            active_slot_plan,
                        );
                    }

                    // `Missing` records routed presence with no content, so it suppresses
                    // the occurrence default exactly like an explicitly empty source.
                    return Ok(OwnedRuntimeTemplateNode::Slot { span: node.span });
                }

                if let Some(default) = placeholder.default {
                    return self.materialize_slot_default(
                        default,
                        view.root_template()?.output,
                        node.span,
                    );
                }

                Ok(OwnedRuntimeTemplateNode::Slot { span: node.span })
            }

            TemplateIrNodeKind::InsertContribution { template } => self
                .materialize_child_template_node(
                    view.structural_helper(*template)?,
                    active_slot_plan,
                    node.span,
                ),

            // A retained position is unfinished compiler scratch: body-root numeric completion
            // installs its value before any template reaches the runtime handoff.
            TemplateIrNodeKind::RetainedNumericIntake(_) => Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "TIR HIR handoff materialization reached a retained numeric intake position; \
                 body-root completion must install every retained value before handoff.",
            )),
        }?;

        increment_ast_counter(AstCounter::RuntimeSlotHandoffOwnedNodesMaterialized);
        Ok(owned_node)
    }

    fn materialize_loop_aggregate(
        &mut self,
        view: &TirView<'_>,
        root: TemplateIrNodeId,
        active_slot_plan: Option<TemplateSlotPlanId>,
    ) -> Result<OwnedRuntimeTemplateNode, InfrastructureFailure> {
        if let Some(head) = view.store().loop_head(root) {
            let mut prefix = Vec::with_capacity(head.prefix.len());
            for &node in head.prefix {
                prefix.push(self.materialize_node(view, node, active_slot_plan)?);
            }
            let (receiver, replay) =
                self.materialize_loop_receiver(view, head.receiver, head.marker, active_slot_plan)?;
            increment_ast_counter(AstCounter::RuntimeSlotHandoffOwnedNodesMaterialized);
            return Ok(OwnedRuntimeTemplateNode::LoopHead(Box::new(
                OwnedRuntimeLoopHead {
                    aggregate_element: match head.aggregate {
                        ConstructionOutput::Ordered { element_type, .. } => Some(element_type),
                        _ => None,
                    },
                    prefix,
                    receiver,
                    replay,
                },
            )));
        }
        self.materialize_node(view, root, active_slot_plan)
    }

    fn materialize_loop_receiver(
        &mut self,
        view: &TirView<'_>,
        child: TemplateIrNodeId,
        marker: TemplateIrNodeId,
        active_slot_plan: Option<TemplateSlotPlanId>,
    ) -> Result<
        (
            Option<OwnedRuntimeLoopHeadReceiver>,
            OwnedRuntimeTemplateNode,
        ),
        InfrastructureFailure,
    > {
        let node = view.effective_node(child)?;
        let TemplateIrNodeKind::ChildTemplate { reference } = &node.kind else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "A routed loop head must name a receiving child.",
            ));
        };
        let child_view = view.structural_child(*reference)?;
        let template = child_view.root_template()?;
        let Some(plan_id) = template.runtime_slot_plan else {
            self.loop_markers.push(marker);
            let replay = self.materialize_control_body(view, child, active_slot_plan);
            self.loop_markers.pop();
            return Ok((None, replay?));
        };
        let plan = self.get_slot_plan(&child_view, plan_id)?;
        // The authored route ends at the synthetic body fill (or has no such source
        // when the receiving target consumes presence only).
        let mut capture_source_count = 0;
        let mut aggregate_source = None;
        for source in &plan.contribution_sources {
            if source.render_root == marker {
                aggregate_source = Some(source.source);
                break;
            }
            capture_source_count += 1;
        }
        let application =
            self.materialize_runtime_slot_application_by_parts(&child_view, template, plan_id)?;
        let replay = OwnedRuntimeTemplateNode::LoopHeadReceiver;
        increment_ast_counter(AstCounter::RuntimeSlotHandoffOwnedNodesMaterialized);
        Ok((
            Some(OwnedRuntimeLoopHeadReceiver {
                application,
                capture_source_count,
                aggregate_source,
            }),
            replay,
        ))
    }

    fn materialize_child_template_node(
        &mut self,
        view: TirView<'_>,
        active_slot_plan: Option<TemplateSlotPlanId>,
        span: Option<SourceSpan>,
    ) -> Result<OwnedRuntimeTemplateNode, InfrastructureFailure> {
        let handoff = self.materialize_template(&view, view.root_template()?, active_slot_plan)?;
        Ok(OwnedRuntimeTemplateNode::ChildTemplate {
            template: Box::new(handoff),
            span,
        })
    }

    fn materialize_resolved_slot_sources(
        &mut self,
        view: &TirView<'_>,
        sources: &[TemplateIrId],
        span: Option<SourceSpan>,
        active_slot_plan: Option<TemplateSlotPlanId>,
    ) -> Result<OwnedRuntimeTemplateNode, InfrastructureFailure> {
        // A resolved source inherits the current phase and context.
        let mut materialize = |source| {
            self.materialize_child_template_node(
                view.resolved_slot_source(source)?,
                active_slot_plan,
                span,
            )
        };
        match sources {
            [] => Ok(OwnedRuntimeTemplateNode::Slot { span }),
            [source] => materialize(*source),
            _ => Ok(OwnedRuntimeTemplateNode::Sequence {
                children: sources
                    .iter()
                    .copied()
                    .map(materialize)
                    .collect::<Result<_, _>>()?,
                escape_html: false,
                span,
            }),
        }
    }

    fn materialize_slot_default(
        &self,
        default: ConstValueId,
        output: ConstructionOutput,
        span: Option<SourceSpan>,
    ) -> Result<OwnedRuntimeTemplateNode, InfrastructureFailure> {
        // Only an unfilled occurrence reaches here, so only a selected default is recorded.
        let (_, _, provenance) = resolve_const_value(self.const_values, default)?;
        let record_selection = |node| {
            if provenance.is_empty() {
                node
            } else {
                OwnedRuntimeTemplateNode::Sequence {
                    children: vec![OwnedRuntimeTemplateNode::Provenance(provenance), node],
                    escape_html: false,
                    span,
                }
            }
        };
        if output.is_ordered() {
            return Ok(record_selection(
                OwnedRuntimeTemplateNode::OrderedConstant {
                    value: default,
                    span,
                },
            ));
        }
        // A typed default is stored in its ordered lane, which a text read renders.
        let members = match self.const_values.payload(default) {
            Some(ConstValuePayload::Collection(members)) => Some(members.as_slice()),
            _ => None,
        };
        let string = members.map_or(Some(default), |members| {
            lane_string_member(members, self.const_values)
        });
        let text = if matches!(output, ConstructionOutput::FixedText(_)) || string.is_none() {
            let text = match members {
                Some(members) => {
                    fold_lane_to_string(members, self.const_values, self.string_table)?
                }
                None => fold_constant_to_string(default, self.const_values, self.string_table)?,
            }
            .ok_or_else(|| {
                InfrastructureFailure::hir_transformation(
                    "A text slot default does not contain renderable values.",
                )
            })?;
            OwnedFoldedString::Text(text)
        } else {
            owned_folded_string_from_const_value(
                self.const_values,
                string.unwrap_or(default),
                self.module_resources,
                self.string_table,
            )?
        };
        Ok(record_selection(OwnedRuntimeTemplateNode::Text { text }))
    }

    fn get_slot_plan<'store>(
        &self,
        view: &TirView<'store>,
        id: TemplateSlotPlanId,
    ) -> Result<&'store TemplateSlotPlan, InfrastructureFailure> {
        view.store().get_slot_plan(id).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "TIR HIR handoff materialization referenced a missing slot plan.",
            )
        })
    }
}
