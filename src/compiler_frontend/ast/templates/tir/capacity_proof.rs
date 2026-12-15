//! Computes mandatory fixed-capacity evidence over one composed construction view.
//!
//! Proof reads resolved occurrences and known operand shapes. It never evaluates a
//! contribution, executes a body, or asks backend layout to establish source validity.

use super::expression_constness::{
    const_conditional_loop_condition_value, effective_branch_selector_for_view,
    effective_loop_header_for_view,
};
use super::ids::{TemplateIrNodeId, TemplateWrapperSetId};
use super::node::TemplateIrNodeKind;
use super::overlays::TirSlotResolutionKind;
use super::slot_layout::collect_tir_slot_schema_with_context;
use super::view::TirView;
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringPiece, ConstStringValue, ConstTextCursor, ConstValueId, ConstValuePayload,
    ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOperationView, ExpressionView,
};
use crate::compiler_frontend::ast::fixed_capacity::CapacityBound;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::template::SlotKey;
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateLoopHeader, constant_range_count,
};
use crate::compiler_frontend::ast::templates::template_renderability::maximum_scalar_format_width;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::StringTable;

pub(in crate::compiler_frontend::ast) fn prove_fixed_template_capacity(
    view: &TirView<'_>,
    types: &TypeEnvironment,
    expressions: &AstExpressionBuilder,
    constants: &ConstValueStore,
    strings: &StringTable,
    retained_initializer: bool,
) -> Result<Option<usize>, TemplateError> {
    let proof = Proof {
        types,
        expressions,
        constants,
        strings,
        retained_initializer,
    };
    Ok(proof.template_with_capacity(view, Input::default())?.1)
}

struct Proof<'a> {
    retained_initializer: bool,
    types: &'a TypeEnvironment,
    expressions: &'a AstExpressionBuilder,
    constants: &'a ConstValueStore,
    strings: &'a StringTable,
}

#[derive(Clone, Copy, Default)]
struct Input<'a> {
    receiver_span: Option<SourceSpan>,
    slot: Option<(&'a SlotKey, Bound)>,
    aggregate: Option<&'a AggregateBound<'a>>,
}

struct AggregateBound<'a> {
    marker: Option<TemplateIrNodeId>,
    bound: Bound,
    parent: Option<&'a Self>,
}

/// Selection only needs the first scalar, whereas capacity needs the full
/// length. Resolve the same sequence without counting a string just to test emptiness.
pub(super) enum KnownSequence<'a> {
    Items(usize),
    Text(&'a ConstStringValue),
}

impl<'a> KnownSequence<'a> {
    pub(super) fn from_expression(
        mut value: ExpressionView<'_>,
        constants: &'a ConstValueStore,
    ) -> Option<Self> {
        while let ExpressionOperationView::Coerce { value: inner, .. } = value.operation() {
            value = inner;
        }
        match value.operation() {
            ExpressionOperationView::Collection(items) => Some(Self::Items(items.len())),
            ExpressionOperationView::Constant(id) => Self::from_constant(id, constants),
            ExpressionOperationView::Reference(path) => {
                Self::from_constant(constants.value_for_path(&path)?, constants)
            }
            _ => None,
        }
    }

    fn from_constant(mut id: ConstValueId, constants: &'a ConstValueStore) -> Option<Self> {
        loop {
            match constants.payload(id)? {
                ConstValuePayload::Collection(items) => return Some(Self::Items(items.len())),
                ConstValuePayload::Coerced(inner) => id = *inner,
                ConstValuePayload::String(value)
                | ConstValuePayload::Template {
                    folded: Some(value),
                    ..
                } => return Some(Self::Text(value)),
                _ => return None,
            }
        }
    }

    pub(super) fn is_empty(&self, strings: &StringTable) -> bool {
        match self {
            Self::Items(length) => *length == 0,
            Self::Text(text) => matches!(ConstTextCursor::default().next(text, strings), Ok(None)),
        }
    }

    fn bound(self, strings: &StringTable, span: Option<SourceSpan>) -> Bound {
        match self {
            Self::Items(length) => Bound::known(length, span),
            Self::Text(text) => Bound::text(text, strings, span),
        }
    }
}

#[derive(Clone, Copy)]
struct Bound {
    maximum: CapacityBound,
    span: Option<SourceSpan>,
    // Selected empty text still activates child wrappers; absent output does not.
    can_emit: bool,
}

impl Bound {
    fn text(value: &ConstStringValue, strings: &StringTable, span: Option<SourceSpan>) -> Self {
        let run = |text| Self::known(strings.resolve(text).chars().count(), span);
        match value {
            ConstStringValue::Text(text) => run(*text),
            ConstStringValue::Pieces(pieces) => {
                let mut bound = Self::known(0, span);
                for piece in pieces {
                    let ConstStringPiece::Text(text) = piece else {
                        return Self::unknown(span);
                    };
                    bound = bound.add(run(*text), span);
                }
                bound
            }
        }
    }

    fn known(length: usize, span: Option<SourceSpan>) -> Self {
        Self {
            maximum: CapacityBound::Known(length),
            span,
            can_emit: length != 0,
        }
    }

    fn unknown(span: Option<SourceSpan>) -> Self {
        Self {
            maximum: CapacityBound::Unknown,
            span,
            can_emit: true,
        }
    }

    fn at(self, span: Option<SourceSpan>) -> Self {
        Self {
            span: span.or(self.span),
            ..self
        }
    }

    fn add(self, other: Self, span: Option<SourceSpan>) -> Self {
        use CapacityBound::{Known, Overflow, Unknown};
        let combined = match (self.maximum, other.maximum) {
            (Known(0), _) => other,
            (_, Known(0)) => self,
            (Overflow, _) | (Unknown, _) => self,
            (_, Overflow | Unknown) => other,
            (Known(left), Known(right)) => Self {
                maximum: left.checked_add(right).map_or(Overflow, Known),
                span,
                can_emit: false,
            },
        };
        Self {
            can_emit: self.can_emit || other.can_emit,
            ..combined
        }
    }

    fn repeat(self, count: u128, span: Option<SourceSpan>) -> Self {
        use CapacityBound::{Known, Overflow};
        match self.maximum {
            Known(length) => Self {
                maximum: (length as u128)
                    .checked_mul(count)
                    .and_then(|total| usize::try_from(total).ok())
                    .map_or(Overflow, Known),
                span,
                can_emit: self.can_emit && count != 0,
            },
            _ => self,
        }
    }
}

impl Proof<'_> {
    fn template(&self, view: &TirView<'_>, input: Input<'_>) -> Result<Bound, TemplateError> {
        // Nested values and resolved sources are independent constructions.
        Ok(self
            .template_with_capacity(
                view,
                Input {
                    receiver_span: None,
                    ..input
                },
            )?
            .0)
    }

    fn template_with_capacity(
        &self,
        view: &TirView<'_>,
        input: Input<'_>,
    ) -> Result<(Bound, Option<usize>), TemplateError> {
        let template = view.root_template()?;
        let output = self.node(view, template.root, input)?;
        let output = match template.conditional_child_wrapper_set {
            Some(set) if output.can_emit => self.wrappers(view, set, output, template.span)?,
            _ => output,
        };
        let Some(capacity) = self
            .types
            .collection_fixed_capacity(template.output.result_type())
        else {
            return Ok((output, None));
        };
        // The same selection completes nested rows and open patterns. Never
        // invoke a call to discover a bound: prove the completed pattern or
        // the closed membership instead, before it can leave the fold.
        if self.retained_initializer
            && matches!(output.maximum, CapacityBound::Unknown)
            && crate::compiler_frontend::ast::const_values::required_calls::has_required_call(
                super::refs::TemplateTirReference {
                    root: view.root_ref(),
                    phase: view.phase(),
                    context: view.context(),
                },
                self.expressions,
                view.store(),
            )?
        {
            return Ok((output, None));
        }
        let proven = output.maximum.prove(
            capacity,
            input.receiver_span.or(output.span).or(template.span),
        )?;
        Ok((output, Some(proven)))
    }

    fn node(
        &self,
        view: &TirView<'_>,
        id: TemplateIrNodeId,
        input: Input<'_>,
    ) -> Result<Bound, TemplateError> {
        let node = view.effective_node(id)?;
        let span = node.span;
        let bound = match &node.kind {
            TemplateIrNodeKind::Sequence { children } => {
                let span = view.root_template()?.span.or(span);
                let mut total = Bound::known(0, span);
                for &child in children {
                    total = total.add(self.node(view, child, input)?, span);
                }
                total
            }
            TemplateIrNodeKind::Text { text, .. } => {
                let text = self.strings.resolve(*text);
                Bound {
                    // The const reducer counts every retained text node as selected output.
                    can_emit: true,
                    ..Bound::known(text.chars().count(), span)
                }
            }
            TemplateIrNodeKind::Provenance(_) => Bound::known(0, span),
            TemplateIrNodeKind::DynamicExpression {
                expression,
                site_id,
                ..
            } => {
                let store_one = node.ordered_role == Some(OrderedContributionRole::StoreOne);
                let value = view
                    .effective_expression_for_site(self.expressions, *site_id)?
                    .unwrap_or(self.expressions.view(*expression)?);
                let inline = view.store().renders_inline(node, *expression);
                if inline && view.store().is_skipped_inline_fold(*expression) {
                    return Ok(Bound::known(0, span));
                }
                if store_one {
                    if let ExpressionOperationView::Template(template) = value.operation() {
                        let bound = self.template(
                            &view.nested_template_value(template.tir_reference)?,
                            input,
                        )?;
                        if inline && !bound.can_emit {
                            return Ok(bound);
                        }
                    }
                    return Ok(Bound::known(1, span));
                }
                if node.ordered_role == Some(OrderedContributionRole::SpliceElements) {
                    let bound = if let ExpressionOperationView::Template(template) =
                        value.operation()
                    {
                        self.template(&view.nested_template_value(template.tir_reference)?, input)?
                    } else {
                        Bound {
                            can_emit: true,
                            ..self.sequence(view, value)?
                        }
                    };
                    Bound {
                        span: span.or(value.span()),
                        ..bound
                    }
                } else {
                    self.formatted_expression(view, value, input)?
                }
            }
            TemplateIrNodeKind::ChildTemplate {
                reference,
                occurrence_id,
            } => {
                let child = view.structural_child(*reference)?;
                let receiver_span = view.receiver_span(node, input.receiver_span)?;
                let (mut bound, _) = self.template_with_capacity(
                    &child,
                    Input {
                        receiver_span,
                        ..input
                    },
                )?;
                let context = view.effective_wrapper_context(*occurrence_id)?;
                if node.ordered_role == Some(OrderedContributionRole::StoreOne)
                    && (bound.can_emit || !child.root_template()?.is_receiver_application)
                {
                    bound = Bound::known(1, span);
                }
                bound = bound.at(receiver_span);
                match context {
                    Some(context) if bound.can_emit && !context.skip_parent_child_wrappers => {
                        match context.inherited_wrapper_set {
                            Some(set) => self.wrappers(
                                view,
                                set,
                                bound,
                                view.root_template()?.span.or(span),
                            )?,
                            None => bound,
                        }
                    }
                    _ => bound,
                }
            }
            TemplateIrNodeKind::Conditional {
                selector,
                selector_site_id,
                body,
            } => {
                let effective = effective_branch_selector_for_view(
                    view,
                    self.expressions,
                    selector,
                    *selector_site_id,
                )?;
                let selector = effective.as_ref().unwrap_or(selector);
                // A template if has one emitting arm and an empty other arm.
                if selector.skips_body(self.expressions, self.constants)? {
                    Bound::known(0, span)
                } else {
                    let body = self.node(view, *body, input)?;
                    if self.retained_initializer && body.can_emit &&
                        crate::compiler_frontend::ast::const_values::required_calls::has_required_call(
                            selector.condition_expression(), self.expressions, view.store(),
                        )?
                    {
                        Bound::unknown(span)
                    } else {
                        body
                    }
                }
            }
            TemplateIrNodeKind::Loop {
                header,
                header_sites,
                body,
                aggregate_wrapper,
            } => {
                let effective =
                    effective_loop_header_for_view(view, self.expressions, header, *header_sites)?;
                let count = self.loop_count(view, effective.as_ref().unwrap_or(header))?;
                if count == Some(0) {
                    return Ok(Bound::known(0, span));
                }
                let body = self.node(view, *body, input)?;
                let aggregate =
                    count.map_or_else(|| Bound::unknown(span), |count| body.repeat(count, span));
                match aggregate_wrapper {
                    Some(wrapper) if aggregate.can_emit => self.node(
                        view,
                        *wrapper,
                        Input {
                            aggregate: Some(&AggregateBound {
                                marker: view.store().loop_head(*wrapper).map(|head| head.marker),
                                bound: aggregate,
                                parent: input.aggregate,
                            }),
                            ..input
                        },
                    )?,
                    _ => aggregate,
                }
            }
            TemplateIrNodeKind::AggregateOutput => {
                let mut current = input.aggregate;
                while let Some(frame) = current {
                    if frame.marker.is_none_or(|marker| marker == id) {
                        return Ok(frame.bound);
                    }
                    current = frame.parent;
                }
                Bound::unknown(span)
            }
            TemplateIrNodeKind::Slot { placeholder } => {
                if !placeholder.closed {
                    if let Some((key, bound)) = input.slot
                        && *key == placeholder.key
                    {
                        let mut bound = bound;
                        if let Some(set) = placeholder.child_wrapper_set {
                            bound = self.wrappers(view, set, bound, span)?;
                        }
                        if !placeholder.skip_parent_child_wrappers
                            && let Some(set) = placeholder.applied_child_wrapper_set
                        {
                            bound = self.wrappers(view, set, bound, span)?;
                        }
                        return Ok(bound);
                    }
                    if let Some(resolution) =
                        view.effective_slot_resolution(placeholder.occurrence_id)?
                    {
                        let mut bound = Bound::known(0, span);
                        if let TirSlotResolutionKind::Resolved { sources } = &resolution.kind {
                            for &source in sources {
                                bound = bound.add(
                                    self.template(&view.resolved_slot_source(source)?, input)?,
                                    span,
                                );
                            }
                        }
                        return Ok(bound);
                    }
                }
                placeholder.default.map_or_else(
                    || Bound::known(0, span),
                    |value| Bound {
                        can_emit: true,
                        ..KnownSequence::from_constant(value, self.constants)
                            .map_or_else(|| Bound::unknown(span), |s| s.bound(self.strings, span))
                    },
                )
            }
            TemplateIrNodeKind::SuppliedGuard { key, body } => {
                if input.slot.is_some_and(|(supplied, _)| supplied == key) {
                    self.node(view, *body, input)?
                } else {
                    Bound::known(0, span)
                }
            }
            TemplateIrNodeKind::RuntimeSlotSite { plan, site } => {
                let plan = view
                    .store()
                    .get_slot_plan(*plan)
                    .ok_or_else(missing_proof_input)?;
                let site = plan
                    .slot_sites
                    .get(site.0)
                    .ok_or_else(missing_proof_input)?;
                self.node(view, site.render_root, input)?.at(span)
            }
            TemplateIrNodeKind::RuntimeSlotContributionSource { plan, source, .. } => {
                let plan = view
                    .store()
                    .get_slot_plan(*plan)
                    .ok_or_else(missing_proof_input)?;
                let source = plan
                    .contribution_sources
                    .get(source.0)
                    .ok_or_else(missing_proof_input)?;
                self.node(view, source.render_root, input)?
            }
            // The marker has no members. Measure the payload at its routed sites.
            TemplateIrNodeKind::InsertContribution { .. } => Bound::known(0, span),
            TemplateIrNodeKind::RetainedNumericIntake(_) => {
                return Err(missing_proof_input().into());
            }
        };
        Ok(bound)
    }

    fn wrappers(
        &self,
        view: &TirView<'_>,
        set: TemplateWrapperSetId,
        mut child: Bound,
        applying_span: Option<SourceSpan>,
    ) -> Result<Bound, TemplateError> {
        let wrappers = view
            .store()
            .get_wrapper_set(set)
            .ok_or_else(missing_proof_input)?;
        for &wrapper in &wrappers.wrappers {
            let wrapped = view.wrapper(wrapper)?;
            let route = if let Some(schema) = view
                .store()
                .completed_slot_schema(wrapper.root, wrapper.context)
            {
                schema.wrapper_slot_routing()
            } else {
                collect_tir_slot_schema_with_context(view.store(), wrapper.root, wrapper.context)?
                    .wrapper_slot_routing()
            };
            let output = self.template(
                &wrapped,
                Input {
                    slot: route.loose_fill_target_key.as_ref().map(|key| (key, child)),
                    ..Input::default()
                },
            )?;
            child = if route.loose_fill_target_key.is_some() {
                output.at(applying_span)
            } else {
                child.add(output, applying_span).at(applying_span)
            };
        }
        Ok(child)
    }

    fn constant_bool(&self, condition: ExprId) -> Result<Option<bool>, TemplateError> {
        Ok(const_conditional_loop_condition_value(
            self.expressions.view(condition)?,
            self.constants,
        ))
    }

    fn loop_count(
        &self,
        view: &TirView<'_>,
        header: &TemplateLoopHeader,
    ) -> Result<Option<u128>, TemplateError> {
        match header {
            TemplateLoopHeader::Conditional { condition } => {
                Ok((self.constant_bool(*condition)? == Some(false)).then_some(0))
            }
            TemplateLoopHeader::Range { range, .. } => Ok(constant_range_count(
                range,
                self.expressions,
                self.constants,
            )?),
            TemplateLoopHeader::Collection { iterable, .. } => {
                let bound = self.sequence(view, self.expressions.view(*iterable)?)?;
                Ok(match bound.maximum {
                    CapacityBound::Known(length) => Some(length as u128),
                    _ => None,
                })
            }
        }
    }

    fn formatted_expression(
        &self,
        view: &TirView<'_>,
        value: ExpressionView<'_>,
        input: Input<'_>,
    ) -> Result<Bound, TemplateError> {
        if let ExpressionOperationView::Template(template) = value.operation() {
            return self.template(&view.nested_template_value(template.tir_reference)?, input);
        }
        let type_id = value.value_type_id()?;
        let bound = if type_id == self.types.builtins().string
            || self.types.collection_element_type(type_id) == Some(self.types.builtins().char)
        {
            self.sequence(view, value)?
        } else {
            maximum_scalar_format_width(type_id, self.types).map_or_else(
                || Bound::unknown(value.span()),
                |width| Bound::known(width, value.span()),
            )
        };
        // Interpolating a completed value selects it even when it is empty.
        Ok(Bound {
            can_emit: true,
            ..bound
        })
    }

    fn sequence(
        &self,
        view: &TirView<'_>,
        value: ExpressionView<'_>,
    ) -> Result<Bound, TemplateError> {
        let value = match value.operation() {
            ExpressionOperationView::Coerce { value, .. } => return self.sequence(view, value),
            _ => value,
        };
        let type_id = value.value_type_id()?;
        let span = value.span();
        if let Some(sequence) = KnownSequence::from_expression(value, self.constants) {
            return Ok(sequence.bound(self.strings, span));
        }
        if let Some(length) = self.types.collection_fixed_capacity(type_id)
            && !(self.retained_initializer
                && crate::compiler_frontend::ast::const_values::required_calls::has_required_call(
                    value.id(),
                    self.expressions,
                    view.store(),
                )?)
        {
            return Ok(Bound::known(length, span));
        }
        Ok(Bound::unknown(span))
    }
}

/// A nested fixed character receiver contributes text to its caller without
/// materialising a separate character collection. Its own bound still applies.
pub(super) fn prove_rendered_text(
    value: &ConstStringValue,
    strings: &StringTable,
    capacity: usize,
    span: Option<SourceSpan>,
) -> Result<usize, TemplateError> {
    Ok(Bound::text(value, strings, span)
        .maximum
        .prove(capacity, span)?)
}

fn missing_proof_input() -> InfrastructureFailure {
    InfrastructureFailure::internal(
        CompilerStage::AstConstruction,
        "Fixed capacity proof lost a composed TIR input.",
    )
}
