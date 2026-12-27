//! Computes mandatory fixed-capacity evidence over one composed construction view.
//!
//! Proof reads resolved occurrences and known operand shapes. It never evaluates a
//! contribution, executes a body, or asks backend layout to establish source validity.

use super::construction_output::ConstructionOutput;
use super::expression_constness::{
    const_conditional_loop_condition_value, effective_branch_selector_for_view,
    effective_loop_header_for_view,
};
use super::expression_overlays::visit_loop_header_expression_sites;
use super::ids::TemplateIrNodeId;
use super::node::{TemplateIrNodeKind, TemplateLoopHeaderExpressionSites};
use super::overlays::TirSlotResolutionKind;
use super::view::TirView;
use crate::compiler_frontend::ast::const_values::required_calls::has_required_call;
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
use crate::compiler_frontend::ast::templates::styles::escape_html::html_expansion;
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateLoopHeader, constant_range_count, find_in_expression_templates,
};
use crate::compiler_frontend::ast::templates::template_folding::{
    TirCallExecution, TirFoldContext,
};
use crate::compiler_frontend::ast::templates::template_renderability::maximum_scalar_format_width;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::StringTable;

use rustc_hash::FxHashMap;

/// Only intake can defer bounds that depend on unexecuted source calls.
pub(in crate::compiler_frontend::ast) enum CapacityProofMode {
    Retained,
    Complete,
    Unevaluated,
}

pub(in crate::compiler_frontend::ast) struct CapacityProof {
    pub(in crate::compiler_frontend::ast) root_bound: Option<usize>,
    /// Includes nested fixed receivers even when the root is growable.
    pub(in crate::compiler_frontend::ast) deferred: bool,
}

pub(in crate::compiler_frontend::ast) fn prove_fixed_template_capacity(
    view: &TirView<'_>,
    types: &TypeEnvironment,
    expressions: &AstExpressionBuilder,
    constants: &ConstValueStore,
    strings: &StringTable,
    mode: CapacityProofMode,
) -> Result<CapacityProof, TemplateError> {
    let mut proof = Proof::new(types, expressions, constants, strings, mode);
    let (_, root_bound) = proof.template_with_capacity(view, Input::default())?;
    Ok(CapacityProof {
        root_bound,
        deferred: proof.deferred,
    })
}

/// Initializer selection lives in the fold rather than the ordinary
/// expression rewrite. Check the skipped body, never its contribution.
pub(super) fn prove_skipped_body(
    view: &TirView<'_>,
    body: TemplateIrNodeId,
    aggregate_wrapper: Option<TemplateIrNodeId>,
    context: &mut TirFoldContext<'_>,
) -> Result<(), TemplateError> {
    let Some(TirCallExecution::Initializer {
        types,
        checked_skips,
        ..
    }) = &mut context.required_call_rewriter
    else {
        return Ok(());
    };
    // A failure ends this fold. Only the first non-entry of the exact body
    // and head needs a static proof, even under a binding-dependent selector.
    if !checked_skips.insert((view.identity(), body, aggregate_wrapper)) {
        return Ok(());
    }
    let mut proof = Proof::new(
        types,
        context.expression_builder,
        context.const_values,
        context.string_table,
        CapacityProofMode::Unevaluated,
    );
    if let Some(wrapper) = aggregate_wrapper {
        proof.unrendered_loop_head(view, wrapper, Input::default())?;
    }
    proof.node(view, body, Input::default())?;
    Ok(())
}

// The runtime plan and the structural fold retain different source roots.
// Neither requires a visible slot occurrence to consume an argument.
fn application_sources<'a>(
    view: &TirView<'a>,
    structural: &'a [TemplateIrNodeId],
) -> Result<impl Iterator<Item = TemplateIrNodeId> + Clone + 'a, InfrastructureFailure> {
    let plan = view
        .root_template()?
        .runtime_slot_plan
        .map(|id| {
            view.store()
                .get_slot_plan(id)
                .ok_or_else(missing_proof_input)
        })
        .transpose()?;
    Ok(structural
        .iter()
        .copied()
        .chain(plan.into_iter().flat_map(|plan| {
            plan.contribution_sources
                .iter()
                .map(|source| source.render_root)
        })))
}

struct Proof<'a> {
    deferred: bool,
    mode: CapacityProofMode,
    captures: FxHashMap<TemplateIrNodeId, Bound>,
    types: &'a TypeEnvironment,
    expressions: &'a AstExpressionBuilder,
    constants: &'a ConstValueStore,
    strings: &'a StringTable,
}

#[derive(Clone, Copy, Default)]
struct Input<'a> {
    receiver_span: Option<SourceSpan>,
    aggregate: Option<&'a AggregateBound<'a>>,
    measure_escape: bool,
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
    Members(&'a [ConstValueId]),
    Text(&'a ConstStringValue),
}

impl<'a> KnownSequence<'a> {
    pub(super) fn from_expression(
        value: ExpressionView<'_>,
        constants: &'a ConstValueStore,
    ) -> Option<Self> {
        match uncoerced(value).operation() {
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
                ConstValuePayload::Collection(items) => return Some(Self::Members(items)),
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
            Self::Members(items) => items.is_empty(),
            Self::Text(text) => matches!(ConstTextCursor::default().next(text, strings), Ok(None)),
        }
    }

    fn bound(self, proof: &Proof<'_>, span: Option<SourceSpan>, measure_escape: bool) -> Bound {
        match self {
            Self::Items(length) => Bound::known(length, span),
            Self::Members(items) if measure_escape => {
                items.iter().fold(Bound::known(0, span), |total, &id| {
                    let member = match proof.constants.payload(id) {
                        Some(ConstValuePayload::Char(ch)) => {
                            Bound::literal(ch.encode_utf8(&mut [0; 4]), span)
                        }
                        _ => Bound::known(1, span),
                    };
                    total.add(member, span)
                })
            }
            Self::Members(items) => Bound::known(items.len(), span),
            Self::Text(text) => Bound::text(text, proof.strings, span),
        }
    }
}

#[derive(Clone, Copy)]
struct Bound {
    maximum: CapacityBound,
    /// Additional scalars on the next escape and on each later escape.
    /// Keeping these with the length preserves exact bounds across child
    /// templates, captures and loops without traversing their inputs again.
    escape_growth: usize,
    entities: usize,
    span: Option<SourceSpan>,
    // Selected empty text still counts as an emitted member; absent output does not.
    can_emit: bool,
    /// Running a required call may still settle an unknown bound.
    awaits_call: bool,
}

impl Bound {
    fn text(value: &ConstStringValue, strings: &StringTable, span: Option<SourceSpan>) -> Self {
        let run = |text| Self::literal(strings.resolve(text), span);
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

    fn literal(text: &str, span: Option<SourceSpan>) -> Self {
        let (escape_growth, entities) = html_expansion(text);
        Self {
            escape_growth,
            entities,
            ..Self::known(text.chars().count(), span)
        }
    }

    fn escaped(mut self) -> Self {
        if let CapacityBound::Known(length) = self.maximum {
            self.maximum = length
                .checked_add(self.escape_growth)
                .map_or(CapacityBound::Overflow, CapacityBound::Known);
            self.escape_growth = self.entities.saturating_mul(4);
        }
        self
    }

    fn known(length: usize, span: Option<SourceSpan>) -> Self {
        Self {
            maximum: CapacityBound::Known(length),
            // Unknown characters may all be double quotes.
            escape_growth: length.saturating_mul(5),
            entities: length,
            span,
            can_emit: length != 0,
            awaits_call: false,
        }
    }

    fn unknown(span: Option<SourceSpan>) -> Self {
        Self {
            maximum: CapacityBound::Unknown,
            escape_growth: 0,
            entities: 0,
            span,
            can_emit: true,
            awaits_call: false,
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
                escape_growth: self.escape_growth.saturating_add(other.escape_growth),
                entities: self.entities.saturating_add(other.entities),
                span,
                can_emit: false,
                awaits_call: false,
            },
        };
        Self {
            can_emit: self.can_emit || other.can_emit,
            awaits_call: self.awaits_call || other.awaits_call,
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
                escape_growth: self
                    .escape_growth
                    .saturating_mul(count.try_into().unwrap_or(usize::MAX)),
                entities: self
                    .entities
                    .saturating_mul(count.try_into().unwrap_or(usize::MAX)),
                awaits_call: self.awaits_call,
            },
            _ => self,
        }
    }
}

impl<'a> Proof<'a> {
    fn new(
        types: &'a TypeEnvironment,
        expressions: &'a AstExpressionBuilder,
        constants: &'a ConstValueStore,
        strings: &'a StringTable,
        mode: CapacityProofMode,
    ) -> Self {
        Self {
            deferred: false,
            captures: FxHashMap::default(),
            types,
            expressions,
            constants,
            strings,
            mode,
        }
    }

    // Unevaluated operands never enter the call rewriter. Their nested
    // template arguments still own their declared capacities.
    fn skipped_operand(
        &mut self,
        view: &TirView<'_>,
        value: ExpressionView<'_>,
    ) -> Result<(), TemplateError> {
        find_in_expression_templates(value, &mut |template| {
            let nested = view.nested_template_value(template.tir_reference)?;
            self.template(&nested, Input::default())?;
            Ok(None::<()>)
        })?;
        Ok(())
    }

    fn presence_only(&mut self, view: &TirView<'_>) -> Result<(), TemplateError> {
        let payloads = view.store().presence_only_payloads(view.root_ref());
        if !payloads.is_empty() {
            let previous = std::mem::replace(&mut self.mode, CapacityProofMode::Unevaluated);
            for &id in payloads {
                self.node(view, id, Input::default())?;
            }
            self.mode = previous;
        }
        Ok(())
    }

    // The wrapper is not applied. Its authored prefix and arguments still
    // have independent capacities, in their respective expression views.
    fn unrendered_loop_head(
        &mut self,
        view: &TirView<'_>,
        wrapper: TemplateIrNodeId,
        input: Input<'_>,
    ) -> Result<(), TemplateError> {
        if let Some(head) = view.store().loop_head(wrapper) {
            for &id in head.prefix {
                self.node(view, id, input)?;
            }
            let receiver = view.structural_child(head.reference)?;
            self.presence_only(&receiver)?;
            for source in application_sources(&receiver, head.sources)? {
                self.node(&receiver, source, input)?;
            }
        } else {
            // A head without a receiver is just the prefix and marker.
            self.node(view, wrapper, input)?;
        }
        Ok(())
    }

    fn template(&mut self, view: &TirView<'_>, input: Input<'_>) -> Result<Bound, TemplateError> {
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
        &mut self,
        view: &TirView<'_>,
        input: Input<'_>,
    ) -> Result<(Bound, Option<usize>), TemplateError> {
        let template = view.root_template()?;
        // Guard expansion may erase every use of a consumed argument. Prove
        // its source in the application view, then count it only at replay.
        self.presence_only(view)?;
        let sources =
            application_sources(view, view.store().retained_slot_sources(view.root_ref()))?;
        for source in sources.clone() {
            let bound = self.node(
                view,
                source,
                Input {
                    measure_escape: true,
                    ..input
                },
            )?;
            self.captures.insert(source, bound);
        }
        let output = self.node(view, template.root, input)?;
        for source in sources {
            self.captures.remove(&source);
        }
        let proven = self.complete(
            template.output,
            output,
            input.receiver_span.or(output.span).or(template.span),
        )?;
        Ok((output, proven))
    }

    /// Proves one completed construction against the fixed capacity of its output.
    fn complete(
        &mut self,
        output: ConstructionOutput,
        bound: Bound,
        span: Option<SourceSpan>,
    ) -> Result<Option<usize>, TemplateError> {
        let Some(capacity) = self.types.collection_fixed_capacity(output.result_type()) else {
            return Ok(None);
        };
        // The same selection completes nested rows and open patterns. Never
        // invoke a call to discover a bound: prove the completed pattern or
        // the closed membership instead, before it can leave the fold.
        if matches!(self.mode, CapacityProofMode::Retained)
            && matches!(bound.maximum, CapacityBound::Unknown)
            && bound.awaits_call
        {
            self.deferred = true;
            return Ok(None);
        }
        Ok(Some(bound.maximum.prove(capacity, span)?))
    }

    fn node(
        &mut self,
        view: &TirView<'_>,
        id: TemplateIrNodeId,
        input: Input<'_>,
    ) -> Result<Bound, TemplateError> {
        if let Some(&bound) = self.captures.get(&id) {
            return Ok(bound);
        }
        let node = view.effective_node(id)?;
        let span = node.span;
        let bound = match &node.kind {
            TemplateIrNodeKind::Sequence { children } => {
                let span = view.root_template()?.span.or(span);
                let mut total = Bound::known(0, span);
                let input = Input {
                    measure_escape: input.measure_escape || node.escape_html,
                    ..input
                };
                for &child in children {
                    total = total.add(self.node(view, child, input)?, span);
                }
                if node.escape_html {
                    total.escaped()
                } else {
                    total
                }
            }
            TemplateIrNodeKind::Text { text, .. } => {
                let text = self.strings.resolve(*text);
                Bound {
                    // The const reducer counts every retained text node as selected output.
                    can_emit: true,
                    ..if input.measure_escape {
                        Bound::literal(text, span)
                    } else {
                        Bound::known(text.chars().count(), span)
                    }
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
                if matches!(self.mode, CapacityProofMode::Unevaluated)
                    && !matches!(value.operation(), ExpressionOperationView::Template(_))
                {
                    self.skipped_operand(view, value)?;
                }
                let inline = view.store().renders_inline(node, *expression);
                if inline && view.store().is_skipped_inline_fold(value.id()) {
                    return Ok(Bound::known(0, span));
                }
                if store_one {
                    if let ExpressionOperationView::Template(template) =
                        uncoerced(value).operation()
                    {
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
                            ..self.sequence(view, value, input.measure_escape)?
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
            TemplateIrNodeKind::ChildTemplate { reference } => {
                let child = view.structural_child(*reference)?;
                let receiver_span = view.receiver_span(node, input.receiver_span)?;
                let (mut bound, _) = self.template_with_capacity(
                    &child,
                    Input {
                        receiver_span,
                        ..input
                    },
                )?;
                if node.ordered_role == Some(OrderedContributionRole::StoreOne)
                    && (bound.can_emit || !child.root_template()?.is_receiver_application)
                {
                    bound = Bound::known(1, span);
                }
                bound.at(receiver_span)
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
                if matches!(self.mode, CapacityProofMode::Unevaluated) {
                    self.skipped_operand(
                        view,
                        self.expressions.view(selector.condition_expression())?,
                    )?;
                }
                // A template if has one emitting arm and an empty other arm.
                if selector.skips_body(self.expressions, self.constants)? {
                    // A skipped contribution adds nothing here, but each
                    // fixed receiver it contains still has a static contract.
                    self.node(view, *body, input)?;
                    Bound::known(0, span)
                } else {
                    let body = self.node(view, *body, input)?;
                    if matches!(self.mode, CapacityProofMode::Retained)
                        && body.can_emit
                        && has_required_call(
                            selector.condition_expression(),
                            self.expressions,
                            view.store(),
                        )?
                    {
                        Bound {
                            awaits_call: true,
                            ..Bound::unknown(span)
                        }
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
                slot_source,
            } => {
                let effective =
                    effective_loop_header_for_view(view, self.expressions, header, *header_sites)?;
                let header = effective.as_ref().unwrap_or(header);
                if matches!(self.mode, CapacityProofMode::Unevaluated) {
                    visit_loop_header_expression_sites(header, header_sites, |_, id| {
                        self.skipped_operand(view, self.expressions.view(id)?)
                    })?;
                }
                let mut source_awaits = false;
                let count = match slot_source {
                    // The owned source construction bounds the elements, and the stride how
                    // many of them the loop visits.
                    Some(source) => {
                        let bound = self.node(view, source.source, input)?;
                        source_awaits = bound.awaits_call;
                        match bound.maximum {
                            CapacityBound::Known(length) => Some(length as u128),
                            // A value lane holds exactly one member.
                            _ => source.value_lane.then_some(1),
                        }
                        .map(|length| length.div_ceil(u128::from(source.step.get().unsigned_abs())))
                    }
                    None => self.loop_count(view, header)?,
                };
                if count == Some(0) {
                    if let Some(wrapper) = aggregate_wrapper {
                        self.unrendered_loop_head(view, *wrapper, input)?;
                    }
                    self.node(view, *body, input)?;
                    return Ok(Bound::known(0, span));
                }
                let body = self.node(
                    view,
                    *body,
                    Input {
                        measure_escape: input.measure_escape || aggregate_wrapper.is_some(),
                        ..input
                    },
                )?;
                let aggregate = match count {
                    Some(count) => body.repeat(count, span),
                    None => Bound {
                        awaits_call: body.awaits_call
                            || source_awaits
                            || self.header_awaits_call(view, header, header_sites)?,
                        ..Bound::unknown(span)
                    },
                };
                let head = aggregate_wrapper.and_then(|root| view.store().loop_head(root));
                // The loop is one complete argument, whichever reads its receiver keeps.
                if let Some(head) = &head {
                    self.complete(head.aggregate, aggregate, aggregate.span.or(span))?;
                }
                match aggregate_wrapper {
                    Some(wrapper) if aggregate.can_emit => self.node(
                        view,
                        *wrapper,
                        Input {
                            aggregate: Some(&AggregateBound {
                                marker: head.map(|head| head.marker),
                                bound: aggregate,
                                parent: input.aggregate,
                            }),
                            ..input
                        },
                    )?,
                    Some(wrapper) => {
                        self.unrendered_loop_head(view, *wrapper, input)?;
                        aggregate
                    }
                    None => aggregate,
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
                if !placeholder.closed
                    && let Some(resolution) =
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
                placeholder.default.map_or_else(
                    || Bound::known(0, span),
                    |value| Bound {
                        can_emit: true,
                        ..KnownSequence::from_constant(value, self.constants).map_or_else(
                            || Bound::unknown(span),
                            |s| s.bound(self, span, input.measure_escape),
                        )
                    },
                )
            }
            // An unresolved guard reaching the proof is absent.
            TemplateIrNodeKind::SuppliedGuard { .. } => Bound::known(0, span),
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
            TemplateIrNodeKind::RuntimeSlotContributionSource { plan, source } => {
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

    fn constant_bool(&self, condition: ExprId) -> Result<Option<bool>, TemplateError> {
        Ok(const_conditional_loop_condition_value(
            self.expressions.view(condition)?,
            self.constants,
        ))
    }

    fn loop_count(
        &mut self,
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
                // A literal with splices is a nested construction. Its ordered
                // roles already distinguish single members from whole sequences.
                let value = uncoerced(self.expressions.view(*iterable)?);
                let bound = match value.operation() {
                    ExpressionOperationView::Template(template) => self.template(
                        &view.nested_template_value(template.tir_reference)?,
                        Input::default(),
                    )?,
                    _ => self.sequence(view, value, false)?,
                };
                Ok(match bound.maximum {
                    CapacityBound::Known(length) => Some(length as u128),
                    _ => None,
                })
            }
            TemplateLoopHeader::SlotCollection { .. } => {
                crate::compiler_bug!(
                    CompilerStage::AstConstruction,
                    "A slot-loop header reached capacity proof without its owned source."
                )
            }
        }
    }

    fn formatted_expression(
        &mut self,
        view: &TirView<'_>,
        value: ExpressionView<'_>,
        input: Input<'_>,
    ) -> Result<Bound, TemplateError> {
        if let ExpressionOperationView::Template(template) = uncoerced(value).operation() {
            return self.template(&view.nested_template_value(template.tir_reference)?, input);
        }
        let type_id = value.value_type_id()?;
        let bound = if type_id == self.types.builtins().string
            || self.types.collection_element_type(type_id) == Some(self.types.builtins().char)
        {
            self.sequence(view, value, input.measure_escape)?
        } else {
            match maximum_scalar_format_width(type_id, self.types) {
                Some(_) if type_id == self.types.builtins().char && input.measure_escape => {
                    self.character(view, value)?
                }
                Some(width) => Bound {
                    escape_growth: 0,
                    entities: 0,
                    ..Bound::known(width, value.span())
                },
                None => self.unknown_value(view, value)?,
            }
        };
        // Interpolating a completed value selects it even when it is empty.
        Ok(Bound {
            can_emit: true,
            ..bound
        })
    }

    /// A known character has an exact replacement width. Only a required call
    /// can refine an unknown character before the capacity proof is due.
    fn character(
        &self,
        view: &TirView<'_>,
        value: ExpressionView<'_>,
    ) -> Result<Bound, TemplateError> {
        let known = match uncoerced(value).operation() {
            ExpressionOperationView::Constant(id) => Some(id),
            ExpressionOperationView::Reference(path) => self.constants.value_for_path(&path),
            _ => None,
        };
        if let Some(ConstValuePayload::Char(ch)) = known.and_then(|id| self.constants.payload(id)) {
            return Ok(Bound::literal(ch.encode_utf8(&mut [0; 4]), value.span()));
        }
        let pending = self.unknown_value(view, value)?;
        Ok(if pending.awaits_call {
            pending
        } else {
            Bound::known(1, value.span())
        })
    }

    fn sequence(
        &self,
        view: &TirView<'_>,
        value: ExpressionView<'_>,
        measure_escape: bool,
    ) -> Result<Bound, TemplateError> {
        let value = match value.operation() {
            ExpressionOperationView::Coerce { value, .. } => {
                return self.sequence(view, value, measure_escape);
            }
            _ => value,
        };
        let type_id = value.value_type_id()?;
        let span = value.span();
        if measure_escape
            && let ExpressionOperationView::Collection(items) = value.operation()
            && self.types.collection_element_type(type_id) == Some(self.types.builtins().char)
        {
            let mut bound = Bound::known(0, span);
            for item in items.iter() {
                bound = bound.add(self.character(view, item)?, span);
            }
            return Ok(bound);
        }
        if let Some(sequence) = KnownSequence::from_expression(value, self.constants) {
            return Ok(sequence.bound(self, span, measure_escape));
        }
        if let Some(length) = self.types.collection_fixed_capacity(type_id)
            && !(matches!(self.mode, CapacityProofMode::Retained)
                && has_required_call(value.id(), self.expressions, view.store())?)
        {
            return Ok(Bound::known(length, span));
        }
        self.unknown_value(view, value)
    }

    fn unknown_value(
        &self,
        view: &TirView<'_>,
        value: ExpressionView<'_>,
    ) -> Result<Bound, TemplateError> {
        Ok(Bound {
            awaits_call: matches!(self.mode, CapacityProofMode::Retained)
                && has_required_call(value.id(), self.expressions, view.store())?,
            ..Bound::unknown(value.span())
        })
    }

    fn header_awaits_call(
        &self,
        view: &TirView<'_>,
        header: &TemplateLoopHeader,
        header_sites: &TemplateLoopHeaderExpressionSites,
    ) -> Result<bool, TemplateError> {
        let mut awaits = false;
        if matches!(self.mode, CapacityProofMode::Retained) {
            visit_loop_header_expression_sites(header, header_sites, |_, id| {
                awaits = awaits || has_required_call(id, self.expressions, view.store())?;
                Ok::<_, TemplateError>(())
            })?;
        }
        Ok(awaits)
    }
}

/// The value a coercion wraps, such as the completed body of an optional value.
fn uncoerced(mut value: ExpressionView<'_>) -> ExpressionView<'_> {
    while let ExpressionOperationView::Coerce { value: inner, .. } = value.operation() {
        value = inner;
    }
    value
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
