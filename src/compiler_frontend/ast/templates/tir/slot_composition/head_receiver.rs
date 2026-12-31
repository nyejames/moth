//! Applies the single receiver selected by head intake to an authored fill.

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::numeric_known_shape::{KnownShape, KnownShapeId};
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::{SlotKey, TemplateType};
use crate::compiler_frontend::ast::templates::tir::{
    ConstructionOutput, RoutedSlotArgument, TirSlotSchema, collect_tir_slot_schema,
};
use crate::compiler_frontend::ast::templates::tir::{
    TemplateIrNode, TemplateIrNodeId, TemplateIrNodeKind, TemplateIrStore, TemplateTirReference,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::InvalidTemplateStructureReason;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::instrumentation::{AstCounter, increment_ast_counter};
use crate::compiler_frontend::source::{SourceSpan, SourceSpanCover};
use rustc_hash::FxHashSet;
use std::rc::Rc;

use super::contributions::route_tir_fill_nodes_against_schema;
use super::helpers::{
    WrapperApplicationInputs, compose_wrapper_application, internal_infrastructure_failure,
    rebuild_root_sequence,
};

/// One positional boundary rule for authored intake and completed TIR routing.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct LooseSlotCursor {
    next: usize,
    pending: Option<usize>,
}

#[derive(Clone, Copy)]
pub(crate) enum SlotContributionPart {
    Separate,
    Run,
    Layout,
}

impl LooseSlotCursor {
    pub(super) fn select(&mut self, part: SlotContributionPart) -> usize {
        use SlotContributionPart::*;
        if !matches!(part, Separate)
            && let Some(index) = self.pending
        {
            return index;
        }
        let index = self.next;
        if !matches!(part, Layout) {
            self.next += 1;
            self.pending = matches!(part, Run).then_some(index);
        }
        index
    }

    pub(super) fn argument_at(
        schema: &TirSlotSchema,
        position: usize,
    ) -> Option<RoutedSlotArgument> {
        let argument = schema.routed_argument(schema.loose_target_at(position)?)?;
        Some(argument.as_whole(true))
    }
}

/// The intake walk can settle slot identities before its enclosing numeric
/// output is concrete. A nested, independently typed slot keeps its own type.
#[derive(Clone, Debug)]
enum IntakeSchema {
    Ready(Rc<TirSlotSchema>),
    Pending {
        schema: Rc<TirSlotSchema<Option<ConstructionOutput>>>,
        shape: KnownShapeId,
        boundary: usize,
    },
}

/// A receiver's schema and current boundary, also lent to an immediate structural body.
#[derive(Clone, Debug)]
pub(crate) struct SlotIntakeCursor {
    schema: IntakeSchema,
    loose: LooseSlotCursor,
    inherited: Option<SlotKey>,
}

impl SlotIntakeCursor {
    fn loose_key(&self, part: SlotContributionPart) -> Option<SlotKey> {
        self.inherited.or_else(|| {
            let mut loose = self.loose;
            let index = loose.select(part);
            match &self.schema {
                IntakeSchema::Ready(schema) => schema.loose_target_at(index),
                IntakeSchema::Pending { schema, .. } => schema.loose_target_at(index),
            }
        })
    }

    fn settled(&self, key: SlotKey) -> Option<RoutedSlotArgument> {
        match &self.schema {
            IntakeSchema::Ready(schema) => schema.routed_argument(key),
            IntakeSchema::Pending { schema, .. } => schema.settled_argument(key),
        }
    }

    pub(crate) fn argument(&self, part: SlotContributionPart) -> Option<RoutedSlotArgument> {
        // A lent argument is one child of an insert body or a shared control.
        self.settled(self.loose_key(part)?)
            .map(|argument| argument.as_whole(self.inherited.is_none()))
    }

    fn consumes(&self, key: SlotKey) -> bool {
        match &self.schema {
            IntakeSchema::Ready(schema) => schema.has_value_consumer(&key),
            IntakeSchema::Pending { schema, .. } => schema.has_value_consumer(&key),
        }
    }

    pub(in crate::compiler_frontend::ast::templates) fn consumes_named(
        &self,
        key: SlotKey,
    ) -> bool {
        self.inherited.is_none() && self.consumes(key)
    }

    pub(in crate::compiler_frontend::ast::templates) fn keeps_loose_slots(
        &self,
        part: SlotContributionPart,
    ) -> bool {
        self.loose_key(part).is_none_or(|key| self.consumes(key))
    }

    pub(crate) fn named(&self, key: SlotKey) -> Option<RoutedSlotArgument> {
        // A lent argument supplies its payload type, not the outer schema.
        if self.inherited.is_some() {
            return None;
        }
        self.settled(key)
    }

    fn pending(&self, key: SlotKey) -> Option<KnownShapeId> {
        let IntakeSchema::Pending { schema, shape, .. } = &self.schema else {
            return None;
        };
        schema
            .receiving_type(&key)?
            .output
            .is_none()
            .then_some(*shape)
    }

    pub(in crate::compiler_frontend::ast::templates) fn pending_named(
        &self,
        key: SlotKey,
    ) -> Option<(KnownShapeId, bool)> {
        if self.inherited.is_some() {
            return None;
        }
        self.pending(key).map(|shape| (shape, self.consumes(key)))
    }

    pub(in crate::compiler_frontend::ast::templates) fn pending_argument(
        &self,
        part: SlotContributionPart,
    ) -> Option<KnownShapeId> {
        self.pending(self.loose_key(part)?)
    }

    pub(in crate::compiler_frontend::ast::templates) fn pending_member(
        &self,
        scope: &ScopeContext,
    ) -> Option<KnownShapeId> {
        let shape = self.pending_argument(SlotContributionPart::Separate)?;
        match scope.numeric_state().shape(shape) {
            KnownShape::Collection { element, .. } => Some(element),
            _ => None,
        }
    }

    /// A fresh child of a nested ordered receiver occupies one row. A shared
    /// control or explicit insert instead borrows the whole argument.
    pub(in crate::compiler_frontend::ast::templates) fn pending_child(
        &self,
        scope: &ScopeContext,
    ) -> Option<Self> {
        let member = self.pending_member(scope)?;
        let mut child = self.for_loose_argument(SlotContributionPart::Separate)?;
        if let IntakeSchema::Pending { shape, .. } = &mut child.schema
            && matches!(
                scope.numeric_state().shape(member),
                KnownShape::Collection { .. }
            )
        {
            *shape = member;
        }
        Some(child)
    }

    pub(in crate::compiler_frontend::ast::templates) fn for_loose_argument(
        &self,
        part: SlotContributionPart,
    ) -> Option<Self> {
        Some(self.for_key(self.loose_key(part)?))
    }

    /// Intake for a receiver whose schema is already complete.
    pub(in crate::compiler_frontend::ast::templates) fn ready(schema: Rc<TirSlotSchema>) -> Self {
        Self {
            schema: IntakeSchema::Ready(schema),
            loose: LooseSlotCursor::default(),
            inherited: None,
        }
    }

    pub(in crate::compiler_frontend::ast::templates) fn for_key(&self, key: SlotKey) -> Self {
        Self {
            inherited: Some(key),
            ..self.clone()
        }
    }
}

/// Only a receiver with conditional value sites can suppress forwarded slots.
/// Record ranges into the existing intake roots, never copies of payloads.
#[derive(Debug, Default)]
struct GuardedFills {
    present: FxHashSet<SlotKey>,
    ends: Vec<(usize, SlotKey)>,
}

/// Parser-owned receiver identity. The node ID survives formatting of its siblings.
#[derive(Debug)]
pub(in crate::compiler_frontend::ast::templates) struct HeadReceiver {
    pub(in crate::compiler_frontend::ast::templates) node: TemplateIrNodeId,
    pub(in crate::compiler_frontend::ast::templates) intake: SlotIntakeCursor,
    pub(in crate::compiler_frontend::ast::templates) loop_aggregate: Option<ConstructionOutput>,
    pub(in crate::compiler_frontend::ast::templates) span: SourceSpanCover,
    guarded: Option<Box<GuardedFills>>,
}

impl HeadReceiver {
    pub(in crate::compiler_frontend::ast::templates) fn new(
        node: TemplateIrNodeId,
        schema: impl Into<Rc<TirSlotSchema>>,
        span: SourceSpanCover,
    ) -> Self {
        let schema = schema.into();
        Self {
            node,
            guarded: schema.has_guarded_consumers().then(Box::default),
            intake: SlotIntakeCursor::ready(schema),
            loop_aggregate: None,
            span,
        }
    }

    pub(in crate::compiler_frontend::ast::templates) fn pending(
        node: TemplateIrNodeId,
        schema: TirSlotSchema<Option<ConstructionOutput>>,
        shape: KnownShapeId,
        boundary: usize,
        span: SourceSpanCover,
    ) -> Self {
        Self {
            node,
            guarded: schema.has_guarded_consumers().then(Box::default),
            intake: SlotIntakeCursor {
                schema: IntakeSchema::Pending {
                    schema: Rc::new(schema),
                    shape,
                    boundary,
                },
                loose: LooseSlotCursor::default(),
                inherited: None,
            },
            loop_aggregate: None,
            span,
        }
    }

    pub(in crate::compiler_frontend::ast::templates) fn pending_boundary(
        &self,
    ) -> Option<(usize, KnownShapeId)> {
        match self.intake.schema {
            IntakeSchema::Pending {
                boundary, shape, ..
            } => Some((boundary, shape)),
            IntakeSchema::Ready(_) => None,
        }
    }

    pub(in crate::compiler_frontend::ast::templates) fn record_argument(
        &mut self,
        part: SlotContributionPart,
        roots: usize,
    ) {
        if self.guarded.is_some()
            && let Some(key) = self.intake.loose_key(part)
        {
            self.record_fill(key, roots);
        }
        self.intake.loose.select(part);
    }

    pub(in crate::compiler_frontend::ast::templates) fn record_fill(
        &mut self,
        key: SlotKey,
        roots: usize,
    ) {
        if let Some(fills) = &mut self.guarded {
            fills.present.insert(key);
            if roots > fills.ends.last().map_or(0, |&(end, _)| end) {
                fills.ends.push((roots, key));
            }
        }
    }

    /// Wait for every sibling, including later empty inserts, before deciding
    /// whether an argument exposes a slot. Hidden values still own their effects.
    pub(in crate::compiler_frontend::ast::templates) fn project_slots<T>(
        &mut self,
        roots: &mut Vec<T>,
    ) {
        let Some(fills) = self.guarded.take() else {
            return;
        };
        let present = |key| fills.present.contains(&key);
        let mut ends = fills.ends.into_iter();
        let (mut index, mut end, mut live) = (0, 0, true);
        roots.retain(|_| {
            if index == end {
                // Loop bodies survive independently of their routed aggregate.
                let Some((next, key)) = ends.next() else {
                    return true;
                };
                end = next;
                live = match &self.intake.schema {
                    IntakeSchema::Ready(schema) => schema.replays_slot(key, present),
                    IntakeSchema::Pending { schema, .. } => schema.replays_slot(key, present),
                };
            }
            index += 1;
            live
        });
    }

    /// Owns the positional advance for one contiguous run of authored body text.
    pub(in crate::compiler_frontend::ast::templates) fn route_body_text(
        &mut self,
        layout: bool,
    ) -> bool {
        if self.intake.loose.pending.is_some() {
            return true;
        }
        if layout
            || !self
                .intake
                .argument(SlotContributionPart::Run)
                .is_some_and(|argument| argument.for_raw_text().output().is_text())
        {
            return false;
        }
        self.record_argument(SlotContributionPart::Run, 0);
        true
    }

    pub(in crate::compiler_frontend::ast::templates) fn second_receiver_error(
        first: SourceSpanCover,
        span: SourceSpanCover,
    ) -> TemplateError {
        templates::invalid_template_structure(
            InvalidTemplateStructureReason::SecondHeadReceiver,
            span.anchor,
        )
        .with_local_primary_span_end(span.end)
        .with_local_label_cover(first, LabelDraftMessage::EarlierTemplateHeadItem)
        .into()
    }
}

pub(in crate::compiler_frontend::ast::templates) fn open_receiver_schema(
    store: &TemplateIrStore,
    reference: TemplateTirReference,
) -> Result<Option<Rc<TirSlotSchema>>, InfrastructureFailure> {
    let template = store.get_template(reference.root).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "Head receiver referenced an absent template.",
        )
    })?;
    if matches!(
        template.kind,
        TemplateType::SlotInsert(_) | TemplateType::SlotDefinition(_)
    ) {
        return Ok(None);
    }
    if let Some(schema) = store.completed_slot_schema(reference.root, reference.context) {
        return Ok(schema.has_any_slots().then(|| Rc::clone(schema)));
    }
    let schema = collect_tir_slot_schema(store, reference.root)?;
    Ok(schema.has_any_slots().then(|| Rc::new(schema)))
}

pub(in crate::compiler_frontend::ast::templates) fn reject_direct_slot_spread(
    receiver: Option<SourceSpanCover>,
    spread: SourceSpan,
) -> Result<(), TemplateError> {
    if receiver.is_some() {
        return Err(templates::invalid_template_structure(
            InvalidTemplateStructureReason::SpreadInSlotArgument,
            Some(spread),
        )
        .into());
    }
    Ok(())
}

pub(in crate::compiler_frontend::ast::templates) fn apply_head_receiver(
    store: &mut TemplateIrStore,
    root: TemplateIrNodeId,
    receiver: Option<&HeadReceiver>,
    loop_body: Option<&mut TemplateIrNodeId>,
    inputs: &mut WrapperApplicationInputs<'_>,
    environment: &mut TypeEnvironment,
    scope: &ScopeContext,
) -> Result<TemplateIrNodeId, TemplateError> {
    let Some(receiver) = receiver else {
        return Ok(root);
    };
    let Some(TemplateIrNode {
        kind: TemplateIrNodeKind::Sequence { children },
        ..
    }) = store.get_node(root)
    else {
        return Err(internal_infrastructure_failure(
            "A routed head must be a sequence.",
        ));
    };
    let boundary = children
        .iter()
        .position(|node| *node == receiver.node)
        .ok_or_else(|| {
            internal_infrastructure_failure(
                "The authored head receiver was absent after formatting.",
            )
        })?;
    let Some(TemplateIrNode {
        kind: TemplateIrNodeKind::ChildTemplate { reference },
        span,
        ..
    }) = store.get_node(receiver.node)
    else {
        return Err(internal_infrastructure_failure(
            "The head receiver is not a template child.",
        ));
    };
    let span = *span;
    let reference = *reference;
    let mut output = Vec::with_capacity(boundary + 1);
    output.extend_from_slice(&children[..boundary]);
    // The loop candidate appends its marker after all authored arguments.
    let typed_aggregate = receiver
        .loop_aggregate
        .map(|output| (children[children.len() - 1], output));
    // Intake may have preceded the receiver's declaration completion. The
    // completed view owns guard and overlay facts for actual composition.
    let IntakeSchema::Ready(intake) = &receiver.intake.schema else {
        return Err(internal_infrastructure_failure(
            "A head reached composition before numeric completion.",
        ));
    };
    let schema = store
        .completed_slot_schema(reference.root, reference.context)
        .unwrap_or(intake)
        .clone();
    let mut fill = route_tir_fill_nodes_against_schema(
        store,
        &schema,
        &children[boundary + 1..],
        span,
        inputs.string_table,
    )?;
    fill.check_required_calls = (scope.stages_expression_calls()
        || loop_body.is_none() && !inputs.allow_runtime_plans && scope.in_required_declaration())
        && !scope.in_discarded_payload();
    fill.application_span = span;
    let late_aggregate = fill.type_arguments(
        store,
        inputs.expressions,
        environment,
        inputs.const_values,
        scope,
        inputs.string_table,
        loop_body.filter(|_| typed_aggregate.is_none()),
    )?;
    let aggregate = typed_aggregate.or(late_aggregate);
    let reference =
        compose_wrapper_application(store, inputs, reference, &schema, fill, aggregate)?;
    let mut application =
        TemplateIrNode::new(TemplateIrNodeKind::ChildTemplate { reference }, span);
    application.is_head_receiver_application = true;
    output.push(store.push_node(application));
    increment_ast_counter(AstCounter::TemplateTirHeadReceiverApplications);
    rebuild_root_sequence(store, root, output)
}
