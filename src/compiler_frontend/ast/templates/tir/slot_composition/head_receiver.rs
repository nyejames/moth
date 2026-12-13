//! Applies the single receiver selected by head intake to an authored fill.

use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::TemplateType;
use crate::compiler_frontend::ast::templates::tir::refs::TemplateWrapperReference;
use crate::compiler_frontend::ast::templates::tir::slot_layout::{
    TirSlotSchema, collect_tir_slot_schema_with_context,
};
use crate::compiler_frontend::ast::templates::tir::{
    TemplateIrNode, TemplateIrNodeId, TemplateIrNodeKind, TemplateIrStore, TemplateTirReference,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::InvalidTemplateStructureReason;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::instrumentation::{AstCounter, increment_ast_counter};
use crate::compiler_frontend::source::{SourceSpan, SourceSpanCover};
use rustc_hash::FxHashMap;

use super::contributions::route_tir_fill_nodes_against_schema;
use super::helpers::{
    WrapperApplicationInputs, compose_wrapper_application, internal_infrastructure_failure,
    rebuild_root_sequence,
};

/// Parser-owned receiver identity. The node ID survives formatting of its siblings.
#[derive(Debug)]
pub(in crate::compiler_frontend::ast::templates) struct HeadReceiver {
    pub(super) node: TemplateIrNodeId,
    schema: TirSlotSchema,
    pub(in crate::compiler_frontend::ast::templates) span: SourceSpanCover,
}

impl HeadReceiver {
    pub(in crate::compiler_frontend::ast::templates) fn new(
        node: TemplateIrNodeId,
        schema: TirSlotSchema,
        span: SourceSpanCover,
    ) -> Self {
        Self { node, schema, span }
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
) -> Result<Option<TirSlotSchema>, InfrastructureFailure> {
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
    let schema = collect_tir_slot_schema_with_context(store, reference.root, reference.context)?;
    Ok(schema.has_any_slots().then_some(schema))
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
    let fill = route_tir_fill_nodes_against_schema(
        store,
        &receiver.schema,
        &children[boundary + 1..],
        span,
        inputs.string_table,
    )?;
    let reference = compose_wrapper_application(
        store,
        inputs,
        reference,
        &receiver.schema,
        fill,
        &FxHashMap::default(),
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
