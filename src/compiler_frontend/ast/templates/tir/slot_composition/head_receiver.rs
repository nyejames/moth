//! Applies the single receiver selected by head intake to an authored fill.

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::TemplateType;
use crate::compiler_frontend::ast::templates::tir::refs::TemplateWrapperReference;
use crate::compiler_frontend::ast::templates::tir::{
    ConstructionOutput, RoutedSlotArgument, TirSlotSchema, collect_tir_slot_schema_with_context,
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
use rustc_hash::FxHashMap;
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
        schema.routed_argument(schema.loose_target_at(position)?)
    }
}

/// A receiver's schema and current boundary, also lent to an immediate structural body.
#[derive(Clone, Debug)]
pub(crate) struct SlotIntakeCursor {
    schema: Rc<TirSlotSchema>,
    loose: LooseSlotCursor,
    inherited: Option<RoutedSlotArgument>,
}

impl SlotIntakeCursor {
    pub(crate) fn argument(&self, part: SlotContributionPart) -> Option<RoutedSlotArgument> {
        self.inherited.or_else(|| {
            let mut loose = self.loose;
            LooseSlotCursor::argument_at(&self.schema, loose.select(part))
        })
    }

    pub(crate) fn named(
        &self,
        key: crate::compiler_frontend::ast::templates::template::SlotKey,
    ) -> Option<RoutedSlotArgument> {
        // A lent argument supplies its payload type, not the outer schema.
        if self.inherited.is_some() {
            return None;
        }
        self.schema.routed_argument(key)
    }

    pub(crate) fn for_argument(&self, argument: RoutedSlotArgument) -> Self {
        Self {
            inherited: Some(argument),
            ..self.clone()
        }
    }
}

/// Parser-owned receiver identity. The node ID survives formatting of its siblings.
#[derive(Debug)]
pub(in crate::compiler_frontend::ast::templates) struct HeadReceiver {
    pub(in crate::compiler_frontend::ast::templates) node: TemplateIrNodeId,
    pub(in crate::compiler_frontend::ast::templates) intake: SlotIntakeCursor,
    pub(in crate::compiler_frontend::ast::templates) loop_aggregate: Option<ConstructionOutput>,
    pub(in crate::compiler_frontend::ast::templates) span: SourceSpanCover,
}

impl HeadReceiver {
    pub(in crate::compiler_frontend::ast::templates) fn new(
        node: TemplateIrNodeId,
        schema: impl Into<Rc<TirSlotSchema>>,
        span: SourceSpanCover,
    ) -> Self {
        Self {
            node,
            intake: SlotIntakeCursor {
                schema: schema.into(),
                loose: LooseSlotCursor::default(),
                inherited: None,
            },
            loop_aggregate: None,
            span,
        }
    }

    pub(in crate::compiler_frontend::ast::templates) fn record_argument(
        &mut self,
        part: SlotContributionPart,
    ) {
        self.intake.loose.select(part);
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
                .is_some_and(|argument| argument.output().is_text())
        {
            return false;
        }
        self.intake.loose.select(SlotContributionPart::Run);
        true
    }

    pub(in crate::compiler_frontend::ast::templates) fn second_receiver_error(
        &self,
        span: SourceSpanCover,
    ) -> TemplateError {
        templates::invalid_template_structure(
            InvalidTemplateStructureReason::SecondHeadReceiver,
            span.anchor,
        )
        .with_local_primary_span_end(span.end)
        .with_local_label_cover(self.span, LabelDraftMessage::EarlierTemplateHeadItem)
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
    let schema = collect_tir_slot_schema_with_context(store, reference.root, reference.context)?;
    Ok(schema.has_any_slots().then(|| Rc::new(schema)))
}

pub(in crate::compiler_frontend::ast::templates) fn reject_direct_slot_spread(
    receiver: Option<&HeadReceiver>,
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
    inputs: &WrapperApplicationInputs<'_>,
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
        kind: TemplateIrNodeKind::ChildTemplate { reference, .. },
        span,
        ..
    }) = store.get_node(receiver.node)
    else {
        return Err(internal_infrastructure_failure(
            "The head receiver is not a template child.",
        ));
    };
    let span = *span;
    let reference =
        TemplateWrapperReference::new(reference.root, reference.phase, reference.context);
    let mut output = Vec::with_capacity(boundary + 1);
    output.extend_from_slice(&children[..boundary]);
    // The loop candidate appends its marker after all authored arguments.
    let aggregate = receiver
        .loop_aggregate
        .map(|output| (children[children.len() - 1], output));
    // Intake may have preceded the receiver's declaration completion. The
    // completed view owns guard and overlay facts for actual composition.
    let schema = store
        .completed_slot_schema(reference.root, reference.context)
        .unwrap_or(&receiver.intake.schema)
        .clone();
    let mut fill = route_tir_fill_nodes_against_schema(
        store,
        &schema,
        &children[boundary + 1..],
        span,
        inputs.string_table,
    )?;
    fill.check_required_calls = (scope.stages_expression_calls()
        || aggregate.is_none() && !inputs.allow_runtime_plans && scope.in_required_declaration())
        && !scope.in_discarded_payload();
    fill.type_arguments(
        store,
        inputs.expressions,
        environment,
        scope,
        inputs.string_table,
    )?;
    let reference = compose_wrapper_application(
        store,
        inputs,
        reference,
        &schema,
        fill,
        &FxHashMap::default(),
        aggregate,
    )?;
    let occurrence_id = store.next_child_template_occurrence_id();
    let mut application = TemplateIrNode::new(
        TemplateIrNodeKind::ChildTemplate {
            reference,
            occurrence_id,
        },
        span,
    );
    application.is_head_receiver_application = true;
    output.push(store.push_node(application));
    increment_ast_counter(AstCounter::TemplateTirHeadReceiverApplications);
    rebuild_root_sequence(store, root, output)
}
