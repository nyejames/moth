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
    OwnedRuntimeSlotApplicationHandoff, OwnedRuntimeSlotContributionSource, OwnedRuntimeSlotSite,
    OwnedRuntimeTemplateBody, OwnedRuntimeTemplateHandoff, OwnedRuntimeTemplateNode,
};
use crate::compiler_frontend::ast::templates::template::{SlotKey, TemplateSegmentOrigin};
use crate::compiler_frontend::ast::templates::tir::construction_output::ConstructionOutput;
use crate::compiler_frontend::ast::templates::tir::preparation::{
    TemplatePreparation, TemplatePreparationOutcome,
};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::folded_value::{
    OwnedFoldedString, owned_folded_string_from_const_string, owned_folded_string_from_const_value,
};

use crate::compiler_frontend::ast::templates::template_slots::RuntimeSlotContributionSourceId;
use crate::compiler_frontend::ast::templates::tir::collect_tir_slot_schema_with_context;
use crate::compiler_frontend::ast::templates::tir::expression_constness::{
    effective_branch_selector_for_view, effective_loop_header_for_view,
};
use crate::compiler_frontend::ast::templates::tir::ids::{
    TemplateIrId, TemplateIrNodeId, TemplateSlotPlanId, TemplateWrapperSetId,
};
use crate::compiler_frontend::ast::templates::tir::node::{
    TemplateIr, TemplateIrNodeKind, TirSlotPlaceholder,
};
use crate::compiler_frontend::ast::templates::tir::overlays::{
    TirSlotResolutionKind, TirWrapperApplicationMode, TirWrapperContext,
};
use crate::compiler_frontend::ast::templates::tir::refs::{
    TemplateTirChildReference, TemplateWrapperReference,
};
use crate::compiler_frontend::ast::templates::tir::slot_plan::TemplateSlotPlan;
use crate::compiler_frontend::ast::templates::tir::view::{TirView, TirViewIdentity};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::instrumentation::{AstCounter, increment_ast_counter};
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use rustc_hash::FxHashMap;
use std::collections::HashSet;

/// Materializes a prepared runtime slot application from its exact view.
pub(crate) fn owned_runtime_slot_handoff_for_prepared_view(
    prepared: &TemplatePreparation,
    view: TirView<'_>,
    expressions: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    string_table: &StringTable,
    module_resources: Option<&ModuleResourceTable>,
) -> Result<Option<OwnedRuntimeSlotApplicationHandoff>, InfrastructureFailure> {
    validate_prepared_runtime(prepared, &view)?;
    let template_id = template_id_for_view(&view)?;
    let mut materializer =
        RuntimeHandoffMaterializer::new(expressions, const_values, string_table, module_resources);
    materializer.owned_runtime_slot_handoff_for_template(&view, template_id)
}

/// Materializes an ordinary runtime template from its prepared exact view.
pub(crate) fn owned_runtime_template_handoff_for_prepared_view(
    prepared: &TemplatePreparation,
    view: TirView<'_>,
    expressions: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    string_table: &StringTable,
    module_resources: Option<&ModuleResourceTable>,
) -> Result<OwnedRuntimeTemplateHandoff, InfrastructureFailure> {
    validate_prepared_runtime(prepared, &view)?;
    let template_id = template_id_for_view(&view)?;
    let mut materializer =
        RuntimeHandoffMaterializer::new(expressions, const_values, string_table, module_resources);
    materializer.owned_runtime_template_handoff_for_template(&view, template_id)
}

fn template_id_for_view(view: &TirView<'_>) -> Result<TemplateIrId, InfrastructureFailure> {
    let template_id = view.root_ref();
    view.root_template().map(|_| template_id).map_err(|_| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "TIR HIR handoff view materialization referenced a missing template.",
        )
    })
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

    fn owned_runtime_slot_handoff_for_template(
        &mut self,
        view: &TirView<'_>,
        id: TemplateIrId,
    ) -> Result<Option<OwnedRuntimeSlotApplicationHandoff>, InfrastructureFailure> {
        let template = self.get_template(view, id)?;
        if template.conditional_child_wrapper_set.is_some()
            || matches!(template.output, ConstructionOutput::FixedText(_))
        {
            // The general handoff owns the destination layout and any enclosing wrapper.
            return Ok(None);
        }
        let root = template.root;
        let Some(slot_plan_id) = template.runtime_slot_plan else {
            return Ok(None);
        };

        self.materialize_runtime_slot_application_by_parts(view, root, slot_plan_id, None)
            .map(Some)
    }

    fn owned_runtime_template_handoff_for_template(
        &mut self,
        view: &TirView<'_>,
        id: TemplateIrId,
    ) -> Result<OwnedRuntimeTemplateHandoff, InfrastructureFailure> {
        self.materialize_template(view, id, None, None)
    }

    fn materialize_template(
        &mut self,
        view: &TirView<'_>,
        id: TemplateIrId,
        active_slot_plan: Option<TemplateSlotPlanId>,
        injection: Option<(&SlotKey, &OwnedRuntimeTemplateNode)>,
    ) -> Result<OwnedRuntimeTemplateHandoff, InfrastructureFailure> {
        let identity = view.identity();
        if !self.active_views.insert(identity) {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!("TIR handoff: exact view {identity:?} re-entered while still active."),
            ));
        }

        let scoped = self.push_capture_owner(view, id);
        let result = self.materialize_template_body(view, id, active_slot_plan, injection);
        if scoped {
            self.capture_owners.pop();
        }
        self.active_views.remove(&identity);
        result
    }

    /// Captures are owned by an application occurrence, not just by a reusable
    /// authored source or by the runtime plan that contains the occurrence.
    fn push_capture_owner(&mut self, view: &TirView<'_>, id: TemplateIrId) -> bool {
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
        id: TemplateIrId,
        active_slot_plan: Option<TemplateSlotPlanId>,
        injection: Option<(&SlotKey, &OwnedRuntimeTemplateNode)>,
    ) -> Result<OwnedRuntimeTemplateHandoff, InfrastructureFailure> {
        let template = self.get_template(view, id)?;
        let span = template.span;
        let runtime_slot_plan = template.runtime_slot_plan;
        let conditional_child_wrapper_set = template.conditional_child_wrapper_set;
        let root = template.root;
        // A nested view may have been filled since the estimate on the
        // definition was recorded. The completed view proved its declared cap.
        let capacity_bound = template
            .capacity_bound
            .filter(|_| self.active_views.len() == 1);
        let output = template.output;
        if output.is_ordered() && runtime_slot_plan.is_none() {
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
                    self.stage_ordered_captures(view, id, active_slot_plan, injection)?;
                }
                let body =
                    self.materialize_node_with_injection(view, root, active_slot_plan, injection)?;
                match conditional_child_wrapper_set {
                    Some(set) => {
                        self.apply_conditional_wrappers_from_set(view, set, body, active_slot_plan)
                    }
                    None => Ok(body),
                }
            })();
            // Restore the enclosing scope before propagating a failed body.
            let captures = needs_capture_frame.then(|| {
                self.ordered_captures
                    .pop()
                    .expect("this body pushed a capture frame")
            });
            let wrapper = ordered_slot_root(body?, output, capacity_bound);
            let body = if let Some(captures) = captures {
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
            };
            return Ok(OwnedRuntimeTemplateHandoff { body });
        }

        let body = if let Some(slot_plan_id) = runtime_slot_plan {
            OwnedRuntimeTemplateBody::RuntimeSlotApplication(Box::new(
                self.materialize_runtime_slot_application_by_parts(
                    view,
                    root,
                    slot_plan_id,
                    injection,
                )?,
            ))
        } else {
            OwnedRuntimeTemplateBody::Render(self.materialize_node_with_injection(
                view,
                root,
                active_slot_plan,
                injection,
            )?)
        };

        let body = if let Some(wrapper_set_id) = conditional_child_wrapper_set {
            let child_handoff = match body {
                OwnedRuntimeTemplateBody::Render(node) => node,
                OwnedRuntimeTemplateBody::RuntimeSlotApplication(application) => {
                    OwnedRuntimeTemplateNode::ChildTemplate {
                        template: Box::new(OwnedRuntimeTemplateHandoff {
                            body: OwnedRuntimeTemplateBody::RuntimeSlotApplication(application),
                        }),
                        span,
                    }
                }
            };
            OwnedRuntimeTemplateBody::Render(self.apply_conditional_wrappers_from_set(
                view,
                wrapper_set_id,
                child_handoff,
                runtime_slot_plan.or(active_slot_plan),
            )?)
        } else {
            body
        };

        if let ConstructionOutput::FixedText(collection_type) = output {
            if self.active_views.len() == 1 && capacity_bound.is_none() {
                return Err(InfrastructureFailure::hir_transformation(
                    "Fixed text handoff is missing its capacity proof.",
                ));
            }
            let node = match body {
                OwnedRuntimeTemplateBody::Render(node) => node,
                OwnedRuntimeTemplateBody::RuntimeSlotApplication(application) => {
                    OwnedRuntimeTemplateNode::ChildTemplate {
                        template: Box::new(OwnedRuntimeTemplateHandoff {
                            body: OwnedRuntimeTemplateBody::RuntimeSlotApplication(application),
                        }),
                        span,
                    }
                }
            };
            return Ok(OwnedRuntimeTemplateHandoff {
                body: OwnedRuntimeTemplateBody::Render(OwnedRuntimeTemplateNode::FixedText {
                    collection_type,
                    capacity_bound,
                    body: Box::new(node),
                }),
            });
        }
        Ok(OwnedRuntimeTemplateHandoff { body })
    }

    fn materialize_control_body(
        &mut self,
        view: &TirView<'_>,
        body: TemplateIrNodeId,
        active_slot_plan: Option<TemplateSlotPlanId>,
        injection: Option<(&SlotKey, &OwnedRuntimeTemplateNode)>,
    ) -> Result<OwnedRuntimeTemplateNode, InfrastructureFailure> {
        let previous = self
            .capture_execution_boundary
            .replace(self.capture_owners.len());
        let result = self.materialize_node_with_injection(view, body, active_slot_plan, injection);
        self.capture_execution_boundary = previous;
        result
    }

    fn apply_conditional_wrappers_from_set(
        &mut self,
        view: &TirView<'_>,
        wrapper_set: TemplateWrapperSetId,
        child: OwnedRuntimeTemplateNode,
        active_slot_plan: Option<TemplateSlotPlanId>,
    ) -> Result<OwnedRuntimeTemplateNode, InfrastructureFailure> {
        let wrappers = view.store().get_wrapper_set(wrapper_set).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "TIR HIR handoff: conditional child wrapper set referenced by a template is missing.",
            )
        })?;
        self.apply_conditional_wrapper_templates_around_child_handoff(
            view,
            &wrappers.wrappers,
            child,
            active_slot_plan,
        )
    }

    fn materialize_runtime_slot_application_by_parts(
        &mut self,
        view: &TirView<'_>,
        wrapper_root: TemplateIrNodeId,
        slot_plan_id: TemplateSlotPlanId,
        injection: Option<(&SlotKey, &OwnedRuntimeTemplateNode)>,
    ) -> Result<OwnedRuntimeSlotApplicationHandoff, InfrastructureFailure> {
        let slot_plan = self.get_slot_plan(view, slot_plan_id)?;
        self.next_capture_source = self
            .next_capture_source
            .max(slot_plan.contribution_sources.len());
        let contribution_sources =
            self.materialize_contribution_sources(view, slot_plan, slot_plan_id)?;
        self.ordered_captures.push(OrderedCaptureFrame::default());
        let scoped = self
            .capture_owners
            .last()
            .is_none_or(|(owner, _)| *owner != view.root_ref())
            && self.push_capture_owner(view, view.root_ref());
        let application = (|| {
            self.stage_ordered_captures(view, view.root_ref(), Some(slot_plan_id), injection)?;
            let wrapper = self.materialize_node_with_injection(
                view,
                wrapper_root,
                Some(slot_plan_id),
                injection,
            )?;
            let slot_sites = self.materialize_slot_sites(view, slot_plan, slot_plan_id)?;
            let receiver = view.root_template()?;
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
    }

    fn stage_ordered_captures(
        &mut self,
        view: &TirView<'_>,
        template: TemplateIrId,
        active_slot_plan: Option<TemplateSlotPlanId>,
        injection: Option<(&SlotKey, &OwnedRuntimeTemplateNode)>,
    ) -> Result<(), InfrastructureFailure> {
        for &source in view.store().ordered_slot_fold_sources(template) {
            self.materialize_node_with_injection(view, source, active_slot_plan, injection)?;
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

    fn materialize_node(
        &mut self,
        view: &TirView<'_>,
        id: TemplateIrNodeId,
        active_slot_plan: Option<TemplateSlotPlanId>,
    ) -> Result<OwnedRuntimeTemplateNode, InfrastructureFailure> {
        self.materialize_node_with_injection(view, id, active_slot_plan, None)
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
                    let child = self.materialize_child_template_node_with_view(
                        reference.root,
                        view.nested_template_value(reference)?,
                        None,
                        None,
                        span,
                    )?;
                    return Ok(Some(child));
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

    /// Materializes one TIR node through the canonical handoff walker, with an
    /// optional inherited child injected at matching slot placeholders.
    ///
    /// WHAT: keeps ordinary node materialization and wrapper fill injection on
    ///       the same structural traversal, including conditionals, loops and
    ///       module-local child-template roots.
    /// WHY: wrapper target selection is layout-owned, so the handoff walker must
    ///      be able to replace every structural shape that schema discovery can
    ///      reach without creating a second, partial materializer.
    fn materialize_node_with_injection(
        &mut self,
        view: &TirView<'_>,
        id: TemplateIrNodeId,
        active_slot_plan: Option<TemplateSlotPlanId>,
        injection: Option<(&SlotKey, &OwnedRuntimeTemplateNode)>,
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
                let root = self.materialize_node_body(view, node, active_slot_plan, injection)?;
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
        self.materialize_node_body(view, node, active_slot_plan, injection)
    }

    fn materialize_node_body(
        &mut self,
        view: &TirView<'_>,
        node: &super::node::TemplateIrNode,
        active_slot_plan: Option<TemplateSlotPlanId>,
        injection: Option<(&SlotKey, &OwnedRuntimeTemplateNode)>,
    ) -> Result<OwnedRuntimeTemplateNode, InfrastructureFailure> {
        let owned_node = match &node.kind {
            TemplateIrNodeKind::Sequence { children } => {
                let mut owned_children = Vec::with_capacity(children.len());
                for child in children {
                    owned_children.push(self.materialize_node_with_injection(
                        view,
                        *child,
                        active_slot_plan,
                        injection,
                    )?);
                }

                Ok(OwnedRuntimeTemplateNode::Sequence {
                    children: owned_children,
                    span: node.span,
                })
            }

            TemplateIrNodeKind::Text { text, origin, .. } => {
                let value = self.string_table.resolve(*text);
                let text = OwnedFoldedString::Text(value.to_owned());
                // A retained zero-width node or a portable folded run is a selected
                // output piece. Only raw body layout uses whitespace as non-output.
                if value.is_empty() || *origin == TemplateSegmentOrigin::Head {
                    Ok(OwnedRuntimeTemplateNode::ConstantText { text })
                } else {
                    Ok(OwnedRuntimeTemplateNode::Text { text })
                }
            }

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
            TemplateIrNodeKind::ChildTemplate {
                reference,
                occurrence_id,
            } => {
                let wrapper_context = view.effective_wrapper_context(*occurrence_id)?;
                let child_handoff = self.materialize_child_template_node(
                    view,
                    reference,
                    active_slot_plan,
                    injection,
                    node.span,
                )?;
                let child_handoff = if node.is_head_receiver_application {
                    match child_handoff {
                        OwnedRuntimeTemplateNode::ChildTemplate { mut template, span } => {
                            match template.body {
                                OwnedRuntimeTemplateBody::Render(
                                    OwnedRuntimeTemplateNode::FixedText { body, .. },
                                ) => *body,
                                body => {
                                    template.body = body;
                                    OwnedRuntimeTemplateNode::ChildTemplate { template, span }
                                }
                            }
                        }
                        child => child,
                    }
                } else {
                    child_handoff
                };

                let child = match node.ordered_role {
                    Some(role) => OwnedRuntimeTemplateNode::OrderedChild {
                        child: Box::new(child_handoff),
                        role,
                        requires_output: role == OrderedContributionRole::StoreOne
                            && self
                                .get_template(view, reference.root)?
                                .is_receiver_application,
                        span: node.span,
                    },
                    None => child_handoff,
                };
                match wrapper_context {
                    Some(context) => self.apply_wrapper_context_overlay_to_child_handoff(
                        view,
                        context,
                        child,
                        active_slot_plan,
                    ),
                    None => Ok(child),
                }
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
                        span: node.span,
                    }
                } else {
                    self.materialize_control_body(view, *body, active_slot_plan, injection)?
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
                ..
            } => {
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
                        span: node.span,
                    }
                } else {
                    self.materialize_control_body(view, *body, active_slot_plan, injection)?
                };

                let aggregate_wrapper = if !inactive && let Some(wrapper_id) = aggregate_wrapper {
                    Some(Box::new(self.materialize_loop_aggregate(
                        view,
                        *wrapper_id,
                        active_slot_plan,
                        injection,
                    )?))
                } else {
                    None
                };

                Ok(OwnedRuntimeTemplateNode::Loop {
                    header,
                    body: Box::new(body_node),
                    aggregate_wrapper,
                    span: node.span,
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

            TemplateIrNodeKind::RuntimeSlotContributionSource { plan, source, .. } => {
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
                span: node.span,
            }),

            TemplateIrNodeKind::Slot { placeholder } => {
                let occurrence_closed = placeholder.closed;

                if !occurrence_closed {
                    if let Some((fill_target_key, child_handoff)) = injection
                        && placeholder.key == *fill_target_key
                    {
                        return self.apply_slot_wrapper_sets_to_injected_child(
                            view,
                            placeholder,
                            child_handoff.clone(),
                            active_slot_plan,
                        );
                    }

                    if let Some(resolution) =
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

            TemplateIrNodeKind::InsertContribution { template } => {
                let helper_view = view.structural_helper(*template)?;
                let helper_handoff =
                    self.materialize_template(&helper_view, *template, active_slot_plan, None)?;
                Ok(OwnedRuntimeTemplateNode::ChildTemplate {
                    template: Box::new(helper_handoff),
                    span: node.span,
                })
            }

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
        injection: Option<(&SlotKey, &OwnedRuntimeTemplateNode)>,
    ) -> Result<OwnedRuntimeTemplateNode, InfrastructureFailure> {
        if let Some(head) = view.store().loop_head(root) {
            let mut prefix = Vec::with_capacity(head.prefix.len());
            for &node in head.prefix {
                prefix.push(self.materialize_node_with_injection(
                    view,
                    node,
                    active_slot_plan,
                    injection,
                )?);
            }
            let (receiver, replay) = self.materialize_loop_receiver(
                view,
                head.receiver,
                head.marker,
                active_slot_plan,
                injection,
            )?;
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
        self.materialize_node_with_injection(view, root, active_slot_plan, injection)
    }

    fn materialize_loop_receiver(
        &mut self,
        view: &TirView<'_>,
        child: TemplateIrNodeId,
        marker: TemplateIrNodeId,
        active_slot_plan: Option<TemplateSlotPlanId>,
        injection: Option<(&SlotKey, &OwnedRuntimeTemplateNode)>,
    ) -> Result<
        (
            Option<OwnedRuntimeLoopHeadReceiver>,
            OwnedRuntimeTemplateNode,
        ),
        InfrastructureFailure,
    > {
        let node = view.effective_node(child)?;
        let TemplateIrNodeKind::ChildTemplate {
            reference,
            occurrence_id,
        } = &node.kind
        else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "A routed loop head must name a receiving child.",
            ));
        };
        let child_view = view.structural_child(*reference)?;
        let template = self.get_template(&child_view, reference.root)?;
        let Some(plan_id) = template.runtime_slot_plan else {
            self.loop_markers.push(marker);
            let replay = self.materialize_control_body(view, child, active_slot_plan, injection);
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
        let application = self.materialize_runtime_slot_application_by_parts(
            &child_view,
            template.root,
            plan_id,
            injection,
        )?;
        let mut replay = OwnedRuntimeTemplateNode::LoopHeadReceiver;
        increment_ast_counter(AstCounter::RuntimeSlotHandoffOwnedNodesMaterialized);
        if let Some(wrapper_set) = template.conditional_child_wrapper_set {
            replay = self.apply_conditional_wrappers_from_set(
                &child_view,
                wrapper_set,
                replay,
                Some(plan_id),
            )?;
        }
        if let Some(context) = view.effective_wrapper_context(*occurrence_id)? {
            replay = self.apply_wrapper_context_overlay_to_child_handoff(
                view,
                context,
                replay,
                active_slot_plan,
            )?;
        }
        Ok((
            Some(OwnedRuntimeLoopHeadReceiver {
                application,
                capture_source_count,
                aggregate_source,
            }),
            replay,
        ))
    }

    fn get_template<'store>(
        &self,
        view: &TirView<'store>,
        id: TemplateIrId,
    ) -> Result<&'store TemplateIr, InfrastructureFailure> {
        view.store().get_template(id).ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "TIR HIR handoff materialization referenced a missing template.",
            )
        })
    }

    /// Materializes a `ChildTemplate` node into an owned runtime handoff node.
    fn materialize_child_template_node(
        &mut self,
        view: &TirView<'_>,
        reference: &TemplateTirChildReference,
        active_slot_plan: Option<TemplateSlotPlanId>,
        injection: Option<(&SlotKey, &OwnedRuntimeTemplateNode)>,
        span: Option<SourceSpan>,
    ) -> Result<OwnedRuntimeTemplateNode, InfrastructureFailure> {
        let child_view = view.structural_child(*reference)?;
        self.materialize_child_template_node_with_view(
            reference.root,
            child_view,
            active_slot_plan,
            injection,
            span,
        )
    }

    fn materialize_child_template_node_with_view(
        &mut self,
        template_id: TemplateIrId,
        child_view: TirView<'_>,
        active_slot_plan: Option<TemplateSlotPlanId>,
        injection: Option<(&SlotKey, &OwnedRuntimeTemplateNode)>,
        span: Option<SourceSpan>,
    ) -> Result<OwnedRuntimeTemplateNode, InfrastructureFailure> {
        let handoff =
            self.materialize_template(&child_view, template_id, active_slot_plan, injection);

        Ok(OwnedRuntimeTemplateNode::ChildTemplate {
            template: Box::new(handoff?),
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
        if sources.is_empty() {
            return Ok(OwnedRuntimeTemplateNode::Slot { span });
        }

        if sources.len() == 1 {
            return self.materialize_resolved_slot_source(
                view,
                &sources[0],
                active_slot_plan,
                span,
            );
        }

        let mut children = Vec::with_capacity(sources.len());
        for source in sources {
            children.push(self.materialize_resolved_slot_source(
                view,
                source,
                active_slot_plan,
                span,
            )?);
        }

        Ok(OwnedRuntimeTemplateNode::Sequence { children, span })
    }

    /// Materializes one resolved slot source into an owned runtime handoff node.
    ///
    /// WHAT: enters the resolved source exactly once, then materializes that exact
    ///       view as the existing owned child-template handoff shape.
    /// WHY: slot-resolution overlays carry bare `TemplateIrId` sources. Their
    ///      phase and context are supplied by the active parent view, so a
    fn materialize_resolved_slot_source(
        &mut self,
        view: &TirView<'_>,
        source: &TemplateIrId,
        active_slot_plan: Option<TemplateSlotPlanId>,
        span: Option<SourceSpan>,
    ) -> Result<OwnedRuntimeTemplateNode, InfrastructureFailure> {
        let source_view = view.resolved_slot_source(*source)?;
        self.materialize_child_template_node_with_view(
            *source,
            source_view,
            active_slot_plan,
            None,
            span,
        )
    }
    /// Applies inherited wrapper context to an already materialized child handoff.
    ///
    /// WHAT: resolves the inherited wrapper set into module-local wrapper refs before wrapping the
    ///      child handoff. `IfChildEmits` becomes a neutral `ConditionalWrapper` node so HIR can
    ///      use its existing emitted-output guard without seeing TIR overlay state.
    /// WHY: this is the runtime-handoff analogue of
    ///      `apply_wrapper_context_overlay_to_child_emission` in `fold/wrappers.rs`.
    fn apply_wrapper_context_overlay_to_child_handoff(
        &mut self,
        view: &TirView<'_>,
        context: &TirWrapperContext,
        child_handoff: OwnedRuntimeTemplateNode,
        active_slot_plan: Option<TemplateSlotPlanId>,
    ) -> Result<OwnedRuntimeTemplateNode, InfrastructureFailure> {
        if context.skip_parent_child_wrappers {
            return Ok(child_handoff);
        }

        let Some(wrapper_set_ref) = context.inherited_wrapper_set else {
            return Ok(child_handoff);
        };

        let wrapper_set = view
            .store()
            .get_wrapper_set(wrapper_set_ref)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "TIR HIR handoff: inherited wrapper set referenced by overlay is missing.",
                )
            })?;

        match context.application_mode {
            TirWrapperApplicationMode::Always => self.apply_wrapper_templates_around_child_handoff(
                view,
                &wrapper_set.wrappers,
                child_handoff,
                active_slot_plan,
            ),

            TirWrapperApplicationMode::IfChildEmits => self
                .apply_conditional_wrapper_templates_around_child_handoff(
                    view,
                    &wrapper_set.wrappers,
                    child_handoff,
                    active_slot_plan,
                ),
        }
    }

    /// Wraps a child handoff node in each inherited wrapper template.
    ///
    /// WHAT: iterates wrappers forward (innermost-first), composing each
    ///       wrapper around the current wrapped child. The result is an owned
    ///       runtime node that represents wrapper-text-around-child.
    /// WHY: `TemplateWrapperSet::wrappers` is stored innermost-to-outermost, so
    ///      forward iteration yields the `outermost(innermost(child))` nesting
    ///      that mirrors `fold_conditional_child_wrappers_around_emission` and
    ///      the structural `wrap_tir_node_in_wrappers` order.
    fn apply_wrapper_templates_around_child_handoff(
        &mut self,
        view: &TirView<'_>,
        wrapper_references: &[TemplateWrapperReference],
        child_handoff: OwnedRuntimeTemplateNode,
        active_slot_plan: Option<TemplateSlotPlanId>,
    ) -> Result<OwnedRuntimeTemplateNode, InfrastructureFailure> {
        let mut current = child_handoff;
        for wrapper_reference in wrapper_references.iter() {
            current = self.apply_single_wrapper_template_around_child_handoff(
                view,
                *wrapper_reference,
                current,
                active_slot_plan,
            )?;
        }
        Ok(current)
    }

    /// Applies a slot occurrence's own child wrappers to injected child content.
    ///
    /// WHAT: wraps the injected child handoff in the slot's `child_wrapper_set`, then in
    ///       its `applied_child_wrapper_set` unless the placeholder skips parent wrappers.
    /// WHY: a wrapper template materialized with injection keeps its slot unresolved until
    ///      handoff, so the wrappers stored on that slot are applied only here. Direct-child
    ///      wrappers apply unconditionally because the enclosing conditional application
    ///      already owns structural no-output through `IfChildEmits`.
    fn apply_slot_wrapper_sets_to_injected_child(
        &mut self,
        view: &TirView<'_>,
        placeholder: &TirSlotPlaceholder,
        child_handoff: OwnedRuntimeTemplateNode,
        active_slot_plan: Option<TemplateSlotPlanId>,
    ) -> Result<OwnedRuntimeTemplateNode, InfrastructureFailure> {
        let mut current = child_handoff;

        if let Some(wrapper_set_id) = placeholder.child_wrapper_set {
            current = self.apply_wrapper_set_to_injected_child(
                view,
                wrapper_set_id,
                current,
                active_slot_plan,
            )?;
        }

        if !placeholder.skip_parent_child_wrappers
            && let Some(wrapper_set_id) = placeholder.applied_child_wrapper_set
        {
            current = self.apply_wrapper_set_to_injected_child(
                view,
                wrapper_set_id,
                current,
                active_slot_plan,
            )?;
        }

        Ok(current)
    }

    /// Materializes one slot-owned wrapper set around an injected child handoff.
    fn apply_wrapper_set_to_injected_child(
        &mut self,
        view: &TirView<'_>,
        wrapper_set_id: TemplateWrapperSetId,
        child_handoff: OwnedRuntimeTemplateNode,
        active_slot_plan: Option<TemplateSlotPlanId>,
    ) -> Result<OwnedRuntimeTemplateNode, InfrastructureFailure> {
        let wrapper_set = view
            .store()
            .get_wrapper_set(wrapper_set_id)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "TIR HIR handoff: slot-owned wrapper set referenced by injected content is missing.",
                )
            })?;

        self.apply_wrapper_templates_around_child_handoff(
            view,
            &wrapper_set.wrappers,
            child_handoff,
            active_slot_plan,
        )
    }

    /// Builds one output-conditioned wrapper node for an inherited wrapper set.
    ///
    /// WHAT: materializes all wrappers forward (innermost-first) around an
    ///       `AggregateOutput` marker, then pairs that wrapper tree with the
    ///       original child in `ConditionalWrapper`.
    /// WHY: `IfChildEmits` is a runtime structural condition. HIR already knows
    ///      how to append aggregate wrappers only when a source accumulator
    ///      emitted output, so the handoff should expose that neutral shape
    ///      instead of TIR overlay state. Forward consumption preserves the
    ///      innermost-to-outermost store order so the outermost wrapper is the
    ///      final layer around the marker.
    fn apply_conditional_wrapper_templates_around_child_handoff(
        &mut self,
        view: &TirView<'_>,
        wrapper_references: &[TemplateWrapperReference],
        child_handoff: OwnedRuntimeTemplateNode,
        active_slot_plan: Option<TemplateSlotPlanId>,
    ) -> Result<OwnedRuntimeTemplateNode, InfrastructureFailure> {
        if wrapper_references.is_empty() {
            return Ok(child_handoff);
        }

        let mut wrapper = OwnedRuntimeTemplateNode::AggregateOutput;
        for wrapper_reference in wrapper_references.iter() {
            wrapper = self.apply_single_wrapper_template_around_child_handoff(
                view,
                *wrapper_reference,
                wrapper,
                active_slot_plan,
            )?;
        }

        Ok(OwnedRuntimeTemplateNode::ConditionalWrapper {
            child: Box::new(child_handoff),
            wrapper: Box::new(wrapper),
            span: None,
        })
    }

    /// Materializes a wrapper around a child handoff using the given materializer.
    ///
    /// WHAT: consolidates wrapper materialization into one path that uses a
    ///       materializer reference for the module-local wrapper template.
    /// WHY: eliminates the duplicated `match fill_target_key` block while
    ///      preserving wrapper materialization semantics.
    fn materialize_wrapper_with_child(
        materializer: &mut RuntimeHandoffMaterializer,
        view: &TirView<'_>,
        wrapper_root: TemplateIrNodeId,
        fill_target_key: Option<SlotKey>,
        child_handoff: OwnedRuntimeTemplateNode,
        active_slot_plan: Option<TemplateSlotPlanId>,
    ) -> Result<OwnedRuntimeTemplateNode, InfrastructureFailure> {
        match fill_target_key {
            Some(fill_target_key) => materializer.materialize_node_with_injection(
                view,
                wrapper_root,
                active_slot_plan,
                Some((&fill_target_key, &child_handoff)),
            ),
            None => {
                let wrapper_content = materializer.materialize_node_with_injection(
                    view,
                    wrapper_root,
                    active_slot_plan,
                    None,
                )?;
                Ok(OwnedRuntimeTemplateNode::Sequence {
                    children: vec![wrapper_content, child_handoff],
                    span: None,
                })
            }
        }
    }

    /// Wraps one wrapper template around a child handoff node.
    ///
    /// WHAT: materializes the wrapper template's content, then either injects the
    ///       child at the wrapper's loose-fill slot or appends it after wrapper
    ///       content when the schema has no loose-fill target (slot-less or
    ///       named-only wrappers).
    ///       Runtime slot-plan wrappers are rejected because inherited child
    ///       wrappers must be ordinary render templates.
    /// WHY: this produces the same owned shape as TIR wrapper composition
    ///      without exposing TIR identity across the HIR boundary.
    fn apply_single_wrapper_template_around_child_handoff(
        &mut self,
        view: &TirView<'_>,
        wrapper_reference: TemplateWrapperReference,
        child_handoff: OwnedRuntimeTemplateNode,
        active_slot_plan: Option<TemplateSlotPlanId>,
    ) -> Result<OwnedRuntimeTemplateNode, InfrastructureFailure> {
        let wrapper_store = view.store();

        let (wrapper_root, has_runtime_slot_plan) = wrapper_store
            .get_template(wrapper_reference.root)
            .map(|template| (template.root, template.runtime_slot_plan.is_some()))
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    format!(
                        "TIR HIR handoff: wrapper template {} not found in the store.",
                        wrapper_reference.root
                    ),
                )
            })?;

        if has_runtime_slot_plan {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "TIR HIR handoff: inherited wrapper template declares a runtime slot plan.",
            ));
        }

        let schema = collect_tir_slot_schema_with_context(
            wrapper_store,
            wrapper_reference.root,
            wrapper_reference.context,
        )?;
        let fill_target_key = schema.loose_fill_target_key();

        let wrapper_view = view.wrapper(wrapper_reference)?;
        Self::materialize_wrapper_with_child(
            self,
            &wrapper_view,
            wrapper_root,
            fill_target_key,
            child_handoff,
            active_slot_plan,
        )
    }

    fn materialize_slot_default(
        &self,
        default: ConstValueId,
        output: ConstructionOutput,
        span: Option<SourceSpan>,
    ) -> Result<OwnedRuntimeTemplateNode, InfrastructureFailure> {
        if output.is_ordered() {
            return Ok(OwnedRuntimeTemplateNode::OrderedConstant {
                value: default,
                span,
            });
        }
        let text = if matches!(output, ConstructionOutput::FixedText(_)) {
            let text = crate::compiler_frontend::type_coercion::string::fold_constant_to_string(
                default,
                self.const_values,
                self.string_table,
            )?
            .ok_or_else(|| {
                InfrastructureFailure::hir_transformation(
                    "A fixed character slot default does not contain characters.",
                )
            })?;
            OwnedFoldedString::Text(text)
        } else {
            owned_folded_string_from_const_value(
                self.const_values,
                default,
                self.module_resources,
                self.string_table,
            )?
        };
        Ok(OwnedRuntimeTemplateNode::ConstantText { text })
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
