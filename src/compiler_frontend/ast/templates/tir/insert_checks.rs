//! Compatibility owed by a stored colon insert to its eventual receiver.
//!
//! The prepared view still has every authored operand. Selection can drop a
//! control or visit its body many times, so it cannot own this projection.
//! A completed child contributes its result type, not its implementation.

use super::overlays::TirSlotResolutionKind;
use super::{
    ConstructionOutput, TemplateIrNodeId, TemplateIrNodeKind as Node, TirView, is_layout_text,
};
use crate::compiler_frontend::ast::const_values::const_execution::{
    EagerOrderedPublication, standalone_template_budget,
};
use crate::compiler_frontend::ast::const_values::store::{
    ConstMemoryCharge, StagedValueBudget, StoredConstTemplate,
};
use crate::compiler_frontend::ast::const_values::{
    ConstValueId, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::{TemplateSegmentOrigin, TemplateType};
use crate::compiler_frontend::ast::templates::template_folding::TirFoldContext;
use crate::compiler_frontend::compiler_messages::{CompilerStage, OrderedConstructionRestriction};
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::folded_template::{InsertCheck, TemplateOccurrenceSite};
use crate::compiler_frontend::source::{FrozenIdentityHandle, SourceSpan};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use std::sync::Arc;

type Site = TemplateOccurrenceSite<Option<FrozenIdentityHandle>>;

// Project compilation can run the donor and consumer on different threads.
// Count only the receiver exclusively owned by the settlement test.
#[cfg(test)]
pub(crate) static TEST_MEMBERS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

#[derive(Default)]
pub(crate) struct InsertChecks {
    pub(crate) checks: Arc<[InsertCheck<TypeId>]>,
    pub(crate) sites: Arc<[Site]>,
}

/// Freeze an already charged range. The scratch vector and the immutable
/// slice overlap only during conversion. All later local copies share it.
pub(crate) fn freeze_range<T>(
    items: Vec<T>,
    budget: &mut EagerOrderedPublication,
) -> Result<Arc<[T]>, TemplateError> {
    if items.is_empty() {
        return Ok(Default::default());
    }
    let old = items.capacity() * std::mem::size_of::<T>();
    budget.charge_scratch(
        std::mem::size_of_val(items.as_slice()).saturating_add(std::mem::size_of::<[usize; 2]>()),
    )?;
    let shared = items.into();
    budget.release_scratch(old);
    Ok(shared)
}

pub(super) fn contract(constants: &ConstValueStore, value: ConstValueId) -> &StoredConstTemplate {
    let Some(ConstValuePayload::Template { template, .. }) = constants.payload(value) else {
        crate::compiler_bug!(
            CompilerStage::AstConstruction,
            "Stored insert lost its committed pattern"
        )
    };
    template
}

/// Return any new backing's refundable charge alongside the projected ranges.
pub(crate) fn project(
    view: &TirView<'_>,
    context: &TirFoldContext<'_>,
) -> Result<(InsertChecks, Option<ConstMemoryCharge>), TemplateError> {
    let template = view.root_template()?;
    if !matches!(template.kind, TemplateType::SlotInsert(_))
        || template.insert_route_source.whole_operand()
        || template.supplies_formatted_text()
    {
        return Ok((InsertChecks::default(), None));
    }
    let original = view
        .store()
        .insert_contract(view.root_ref())
        .map(|id| contract(context.const_values, id));
    if let Some(original) = original {
        let checks = &original.pattern().checks;
        let sites = original.sites();
        if sites.is_some() || checks.is_empty() {
            return Ok((
                InsertChecks {
                    checks: Arc::clone(checks),
                    sites: sites.map_or_else(Arc::default, |sites| Arc::clone(&sites.checks)),
                },
                None,
            ));
        }
    }

    let standalone;
    let work = match &context.template_work {
        Some(work) => work,
        None => {
            standalone = standalone_template_budget(context.const_values, template.span).1;
            &standalone
        }
    };
    let mut budget = EagerOrderedPublication::new(work, template.span);
    let (checks, sites) = if let Some(original) = original {
        // Generated imports already own their checks. Only the missing parallel sites
        // need backing, and they have no donor domain to carry forward.
        let checks = &original.pattern().checks;
        budget.charge_scratch(checks.len() * std::mem::size_of::<Site>())?;
        let mut sites = Vec::with_capacity(checks.len());
        for _ in checks.iter() {
            budget.step()?;
            sites.push(Site {
                span: None,
                owner: None,
            });
        }
        (Arc::clone(checks), freeze_range(sites, &mut budget)?)
    } else {
        let mut projection = Projection {
            expressions: context.expression_builder,
            strings: context.string_table,
            fixed: template.fixed_insert_lane.then_some(template.output),
            budget: &mut budget,
            checks: Vec::new(),
            sites: Vec::new(),
        };
        projection.node(view, template.root, false)?;
        (
            freeze_range(projection.checks, projection.budget)?,
            freeze_range(projection.sites, projection.budget)?,
        )
    };
    Ok((InsertChecks { checks, sites }, budget.into_memory_charge()))
}

struct Projection<'a> {
    expressions: &'a AstExpressionBuilder,
    strings: &'a StringTable,
    fixed: Option<ConstructionOutput>,
    budget: &'a mut EagerOrderedPublication,
    checks: Vec<InsertCheck<TypeId>>,
    sites: Vec<Site>,
}

impl Projection<'_> {
    fn push(&mut self, check: InsertCheck<TypeId>, site: Site) -> Result<(), TemplateError> {
        self.budget.push(&mut self.checks, check)?;
        self.budget.push(&mut self.sites, site)
    }

    fn record(
        &mut self,
        check: InsertCheck<TypeId>,
        span: Option<SourceSpan>,
    ) -> Result<(), TemplateError> {
        self.push(check, TemplateOccurrenceSite { span, owner: None })
    }

    fn node(
        &mut self,
        view: &TirView<'_>,
        id: TemplateIrNodeId,
        guard_body: bool,
    ) -> Result<(), TemplateError> {
        self.budget.step()?;
        let node = view.effective_node(id)?;
        let span = node.span;
        if node.escape_html {
            self.record(
                InsertCheck::Restricted {
                    restriction: OrderedConstructionRestriction::Formatter,
                    guard_body: false,
                },
                span,
            )?;
        }
        let present = node.present_payload_binding.is_some();
        match &node.kind {
            Node::Sequence { children } => {
                for &child in children {
                    self.node(view, child, false)?;
                }
            }
            Node::Text {
                text,
                origin,
                byte_len,
            } => {
                if *byte_len != 0
                    && (*origin != TemplateSegmentOrigin::Body
                        || !is_layout_text(self.strings.resolve(*text)))
                {
                    self.record(InsertCheck::Raw, span)?;
                }
            }
            Node::DynamicExpression {
                expression,
                site_id,
                ..
            } => {
                let expression =
                    match view.effective_expression_for_site(self.expressions, *site_id)? {
                        Some(effective) => effective,
                        None => self.expressions.view(*expression)?,
                    };
                self.record(
                    InsertCheck::Member {
                        ty: expression.value_type_id()?,
                        read: false,
                        present,
                    },
                    span,
                )?;
            }
            Node::ChildTemplate { reference } => {
                let child = view.structural_child(*reference)?;
                let template = child.root_template()?;
                if node.inherits_slot_contract && !template.is_receiver_application {
                    if let Some(restriction) = template.style.ordered_output_restriction() {
                        self.record(
                            InsertCheck::Restricted {
                                restriction,
                                guard_body,
                            },
                            template.span,
                        )?;
                    }
                    self.node(&child, template.root, false)?;
                } else {
                    self.record(
                        InsertCheck::Member {
                            ty: template.output.result_type(),
                            read: false,
                            present: false,
                        },
                        span,
                    )?;
                }
            }
            Node::Slot { placeholder } if !placeholder.closed => {
                if let Some(resolution) =
                    view.effective_slot_resolution(placeholder.occurrence_id)?
                {
                    if let TirSlotResolutionKind::Resolved { sources } = &resolution.kind {
                        for &source in sources {
                            let child = view.resolved_slot_source(source)?;
                            self.node(&child, child.root_template()?.root, false)?;
                        }
                    }
                } else if let Some(parameter) = placeholder.parameter {
                    self.record(
                        InsertCheck::Member {
                            ty: parameter.type_id,
                            read: true,
                            present,
                        },
                        span,
                    )?;
                } else {
                    let check = match self.fixed {
                        Some(output) => InsertCheck::Stream(output.pattern_output()),

                        None => InsertCheck::Collecting,
                    };
                    self.record(check, span)?;
                }
            }
            Node::SuppliedGuard { body, .. } => {
                self.record(InsertCheck::Control, span)?;
                self.node(view, *body, true)?;
            }
            Node::Conditional { body, .. } | Node::Loop { body, .. } => {
                // A slot-loop source already has its own H1 receiving lane. Only
                // its projected body values contribute to this destination.
                self.record(InsertCheck::Control, span)?;
                self.node(view, *body, false)?;
                if let Node::Loop {
                    aggregate_wrapper: Some(wrapper),
                    ..
                } = node.kind
                {
                    let aggregate = view.effective_node(wrapper)?;
                    if !matches!(&aggregate.kind, Node::Sequence { children } if matches!(children.as_slice(), [marker] if matches!(view.effective_node(*marker)?.kind, Node::AggregateOutput)))
                    {
                        self.record(
                            InsertCheck::Restricted {
                                restriction: OrderedConstructionRestriction::Wrapper,
                                guard_body: false,
                            },
                            aggregate.span,
                        )?;
                    }
                }
            }
            Node::Slot { .. } | Node::Provenance(_) | Node::AggregateOutput => {}
            Node::RetainedNumericIntake(_)
            | Node::InsertContribution { .. }
            | Node::RuntimeSlotSite { .. }
            | Node::RuntimeSlotContributionSource { .. } => {
                return Err(TemplateError::unlowered_construction().into());
            }
        }
        Ok(())
    }
}
