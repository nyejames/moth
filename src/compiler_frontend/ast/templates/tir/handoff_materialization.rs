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
    ConstStringValue, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExpressionOperationView,
};
use crate::compiler_frontend::ast::templates::runtime_handoff::{
    OwnedRuntimeLoopHead, OwnedRuntimeLoopHeadReceiver, OwnedRuntimeSlotApplicationHandoff,
    OwnedRuntimeSlotContributionSource, OwnedRuntimeSlotSite, OwnedRuntimeTemplateBody,
    OwnedRuntimeTemplateHandoff, OwnedRuntimeTemplateNode,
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

struct RuntimeHandoffMaterializer<'a> {
    active_views: HashSet<TirViewIdentity>,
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

        let result = self.materialize_template_body(view, id, active_slot_plan, injection);
        self.active_views.remove(&identity);
        result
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
        let capacity_bound = template.capacity_bound;
        let output = template.output;
        match output {
            ConstructionOutput::Text | ConstructionOutput::FixedText(_) => {}
            ConstructionOutput::Ordered {
                collection_type,
                element_type,
            } => {
                let body =
                    self.materialize_node_with_injection(view, root, active_slot_plan, injection)?;
                return Ok(OwnedRuntimeTemplateHandoff {
                    body: OwnedRuntimeTemplateBody::Render(OwnedRuntimeTemplateNode::Ordered {
                        collection_type,
                        element_type,
                        capacity_bound,
                        body: Box::new(body),
                    }),
                });
            }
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
            let capacity_bound = capacity_bound.ok_or_else(|| {
                InfrastructureFailure::hir_transformation(
                    "Fixed text handoff is missing its capacity proof.",
                )
            })?;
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
        let wrapper = self.materialize_node_with_injection(
            view,
            wrapper_root,
            Some(slot_plan_id),
            injection,
        )?;
        let contribution_sources =
            self.materialize_contribution_sources(view, slot_plan, slot_plan_id)?;
        let slot_sites = self.materialize_slot_sites(view, slot_plan, slot_plan_id)?;

        Ok(OwnedRuntimeSlotApplicationHandoff {
            wrapper,
            contribution_sources,
            slot_sites,
        })
    }

    fn materialize_contribution_sources(
        &mut self,
        view: &TirView<'_>,
        slot_plan: &TemplateSlotPlan,
        slot_plan_id: TemplateSlotPlanId,
    ) -> Result<Vec<OwnedRuntimeSlotContributionSource>, InfrastructureFailure> {
        let mut sources = Vec::with_capacity(slot_plan.contribution_sources.len());

        for source in &slot_plan.contribution_sources {
            sources.push(OwnedRuntimeSlotContributionSource {
                source: source.source,
                render_root: self.materialize_node(view, source.render_root, Some(slot_plan_id))?,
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
            sites.push(OwnedRuntimeSlotSite {
                site: site.site,
                render_root: self.materialize_node(view, site.render_root, Some(slot_plan_id))?,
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

                if let Some(role) = node.ordered_role {
                    Ok(OwnedRuntimeTemplateNode::OrderedExpression {
                        expression: effective_expression.id(),
                        role,
                        span: node.span,
                    })
                } else if let ExpressionOperationView::Template(template) =
                    effective_expression.operation()
                    && view
                        .store()
                        .stored_template_kind(template.tir_reference)
                        .is_none()
                {
                    // A direct interpolation is a nested render value, not an ordinary String.
                    // It keeps its own slot and expression view until decorators choose output.
                    let reference = template.tir_reference;
                    let child_view = view.nested_template_value(reference)?;
                    self.materialize_child_template_node_with_view(
                        reference.root,
                        child_view,
                        None,
                        None,
                        node.span,
                    )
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

                let child = if let Some(context) = wrapper_context {
                    self.apply_wrapper_context_overlay_to_child_handoff(
                        view,
                        context,
                        child_handoff,
                        active_slot_plan,
                    )?
                } else {
                    child_handoff
                };

                Ok(match node.ordered_role {
                    Some(role) => OwnedRuntimeTemplateNode::OrderedChild {
                        child: Box::new(child),
                        role,
                        span: node.span,
                    },
                    None => child,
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
                let body =
                    self.materialize_node_with_injection(view, *body, active_slot_plan, injection)?;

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
                let body_node =
                    self.materialize_node_with_injection(view, *body, active_slot_plan, injection)?;

                let aggregate_wrapper = if let Some(wrapper_id) = aggregate_wrapper {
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
                    header: match effective_loop_header_for_view(
                        view,
                        self.expressions,
                        header,
                        *header_sites,
                    )? {
                        Some(effective_header) => effective_header,
                        None => header.clone(),
                    },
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
                    let text = owned_folded_string_from_const_value(
                        self.const_values,
                        default,
                        self.module_resources,
                        self.string_table,
                    )?;

                    // A selected fallback is authored output even when it is empty or
                    // whitespace-only. Keep that provenance distinct from ordinary
                    // template text so HIR output classification and conditioned
                    // wrappers match constant composition.
                    return Ok(OwnedRuntimeTemplateNode::ConstantText { text });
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
        // Composition installs the marked receiver after its preserved ordinary prefix.
        if let TemplateIrNodeKind::Sequence { children } = &view.effective_node(root)?.kind
            && let Some((&child, prefix_nodes)) = children.split_last()
            && view.effective_node(child)?.is_head_receiver_application
        {
            let mut prefix = Vec::with_capacity(prefix_nodes.len());
            for &node in prefix_nodes {
                prefix.push(self.materialize_node_with_injection(
                    view,
                    node,
                    active_slot_plan,
                    injection,
                )?);
            }
            let (receiver, replay) =
                self.materialize_loop_receiver(view, child, active_slot_plan, injection)?;
            increment_ast_counter(AstCounter::RuntimeSlotHandoffOwnedNodesMaterialized);
            return Ok(OwnedRuntimeTemplateNode::LoopHead(Box::new(
                OwnedRuntimeLoopHead {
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
            let replay =
                self.materialize_node_with_injection(view, child, active_slot_plan, injection)?;
            return Ok((None, replay));
        };
        let plan = self.get_slot_plan(&child_view, plan_id)?;
        // The authored route ends at the synthetic body fill (or has no such source
        // when the receiving target consumes presence only).
        let mut capture_source_count = 0;
        for source in &plan.contribution_sources {
            if matches!(
                &child_view.effective_node(source.render_root)?.kind,
                TemplateIrNodeKind::AggregateOutput
            ) {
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
