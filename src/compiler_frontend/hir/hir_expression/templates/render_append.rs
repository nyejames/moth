//! Runtime-template append helpers.
//!
//! WHAT: appends AST-owned runtime-template nodes into a string accumulator and performs final
//! string coercion for dynamic chunks.
//! WHY: template control flow and aggregate wrapping share the same HIR concatenation semantics,
//! and runtime slot source/site plans use that path after AST routing and validation.

use crate::compiler_frontend::ast::ast_nodes::LoopBindings;
use crate::compiler_frontend::ast::const_values::store::{
    ConstStringPiece, ConstStringValue, ConstValuePayload,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    ExpressionOperationView, ExpressionView,
};
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBranchSelector, TemplateLoopHeader,
};
use crate::compiler_frontend::ast::templates::template_slots::{
    RuntimeSlotContributionSourceId, RuntimeSlotSiteId,
};
use crate::compiler_frontend::ast::templates::{
    OwnedRuntimeSlotApplicationHandoff, OwnedRuntimeSlotLoopSource, OwnedRuntimeTemplateBody,
    OwnedRuntimeTemplateHandoff, OwnedRuntimeTemplateNode,
};
use crate::compiler_frontend::builtins::casts::targets::BuiltinCastPolicyId;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::folded_value::{OwnedFoldedString, OwnedFoldedStringPiece};
use crate::compiler_frontend::hir::expression_store::{
    HirConstructionFailure, HirStringPieceRange,
};
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::hir_builder::{HirBuilder, LoopExitPolicy};
use crate::compiler_frontend::hir::hir_statement::loop_lowering::{
    LoopBodyEmitter, LoopFirstEntry,
};
use crate::compiler_frontend::hir::ids::{HirValueId, LocalId, RegionId};
use crate::compiler_frontend::hir::operators::{HirBinOp, HirUnaryOp};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{HirStatementKind, HirWriteTarget};
use crate::compiler_frontend::source::SourceSpan;

use super::append_context::{
    OrderedSlotOperand, RuntimeSlotSourceCapture, RuntimeSlotSourceLocals,
    RuntimeTemplateAppendContext,
};

/// Classifies append construction; runtime output flags still track actual selected-path output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RuntimeTemplateEmission {
    NoOutput,
    Output,
}

#[derive(Clone, Copy)]
pub(super) enum LoopDestination {
    Text(Option<LocalId>),
    Ordered(super::ordered::OrderedAccumulator),
}

impl<'a> HirBuilder<'a> {
    pub(super) fn initialize_runtime_template_accumulator(
        &mut self,
        span_ref: &Option<SourceSpan>,
    ) -> Result<LocalId, HirConstructionFailure> {
        let string_ty = builtin_type_ids::STRING;
        let accumulator = self.allocate_temp_local(string_ty, None)?;
        let region = self.current_region_or_error()?;
        let empty_string = self.make_expression(
            span_ref,
            HirExpressionKind::StringLiteral(String::new()),
            string_ty,
            ValueKind::Const,
            region,
        )?;

        self.emit_statement_kind(
            HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(accumulator),
                value: empty_string,
            },
            span_ref,
        )?;

        Ok(accumulator)
    }

    fn append_aggregate_local_to_accumulator(
        &mut self,
        aggregate: LocalId,
        accumulator: LocalId,
        span_ref: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let region = self.current_region_or_error()?;
        let aggregate_value = self.make_expression(
            span_ref,
            HirExpressionKind::Load(HirPlace::local(aggregate)),
            builtin_type_ids::STRING,
            ValueKind::Place,
            region,
        )?;

        self.append_template_chunk_to_accumulator(aggregate_value, accumulator, span_ref)
    }

    fn append_text_to_accumulator(
        &mut self,
        text: &OwnedFoldedString,
        accumulator: LocalId,
        span_ref: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let kind = match text {
            OwnedFoldedString::Text(text) => {
                if text.is_empty() {
                    return Ok(());
                }
                if self.local_type_id_or_error(accumulator)? != builtin_type_ids::STRING {
                    let region = self.current_region_or_error()?;
                    for scalar in text.chars() {
                        let element = self.make_expression(
                            span_ref,
                            HirExpressionKind::Char(scalar),
                            builtin_type_ids::CHAR,
                            ValueKind::Const,
                            region,
                        )?;
                        self.emit_collection_append(accumulator, element, span_ref)?;
                    }
                    return Ok(());
                }
                HirExpressionKind::StringLiteral(text.clone())
            }
            // Keep the entire run together so resource anchors stay in authored order.
            OwnedFoldedString::Pieces(pieces) => HirExpressionKind::StructuralString {
                pieces: self.hir_pieces_from_owned_pieces(pieces, span_ref)?,
            },
        };
        let region = self.current_region_or_error()?;
        let chunk = self.make_expression(
            span_ref,
            kind,
            builtin_type_ids::STRING,
            ValueKind::Const,
            region,
        )?;
        self.append_template_chunk_to_accumulator(chunk, accumulator, span_ref)
    }

    fn append_expression_to_accumulator(
        &mut self,
        expression: ExpressionView<'_>,
        append_context: RuntimeTemplateAppendContext<'_>,
        span_ref: &Option<SourceSpan>,
    ) -> Result<RuntimeTemplateEmission, HirConstructionFailure> {
        if let ExpressionOperationView::Constant(id) = expression.operation()
            && let Some(ConstValuePayload::String(ConstStringValue::Text(text))) =
                self.module_const_values.payload(id)
            && self.string_table.resolve(*text).is_empty()
        {
            // A completed empty interpolation is selected output, but adds no bytes.
            return Ok(RuntimeTemplateEmission::Output);
        }

        // An inline render keeps its structural emission state. Only the
        // completed value path below selects output regardless of its length.
        if let Some(emission) =
            self.append_runtime_template_expression_to_accumulator(expression, append_context)?
        {
            return Ok(emission);
        }

        let chunk = self.lower_expression_value_to_current_block(expression)?;
        self.append_template_chunk_to_accumulator(
            chunk,
            append_context.target_accumulator(),
            span_ref,
        )?;

        Ok(RuntimeTemplateEmission::Output)
    }

    fn append_unresolved_slot_node_to_accumulator(
        &mut self,
        append_context: RuntimeTemplateAppendContext<'_>,
    ) -> Result<RuntimeTemplateEmission, HirConstructionFailure> {
        if append_context.rejects_unresolved_slots() {
            return Err(InfrastructureFailure::hir_transformation("Runtime template slot application reached HIR with an unresolved slot placeholder. AST slot routing should have converted it to a runtime slot site before HIR lowering.").into());
        }

        Ok(RuntimeTemplateEmission::NoOutput)
    }

    // WHY: runtime templates hand HIR an owned tree of runtime-template nodes, keeping raw TIR
    // IDs and internal AST template-planning state outside HIR.
    pub(super) fn append_owned_runtime_template_node_to_accumulator(
        &mut self,
        node: &OwnedRuntimeTemplateNode,
        append_context: RuntimeTemplateAppendContext<'_>,
        aggregate_local: Option<LocalId>,
        span_ref: &Option<SourceSpan>,
    ) -> Result<RuntimeTemplateEmission, HirConstructionFailure> {
        match node {
            OwnedRuntimeTemplateNode::Sequence {
                children,
                escape_html: true,
                span,
            } => self.append_html_escaped_sequence_to_accumulator(
                children,
                append_context,
                aggregate_local,
                &span.or(*span_ref),
            ),

            OwnedRuntimeTemplateNode::Sequence { children, .. } => self
                .append_runtime_template_sequence(
                    children,
                    append_context,
                    aggregate_local,
                    span_ref,
                ),

            OwnedRuntimeTemplateNode::Provenance(provenance) => {
                self.accumulate_block_provenance(provenance);
                Ok(RuntimeTemplateEmission::NoOutput)
            }

            OwnedRuntimeTemplateNode::Text { text } => {
                self.append_text_to_accumulator(text, append_context.target_accumulator, span_ref)?;
                // Selecting text matters even when there were no bytes to append.
                self.mark_owned_runtime_template_output_if_needed(
                    RuntimeTemplateEmission::Output,
                    append_context,
                    span_ref,
                )?;
                Ok(RuntimeTemplateEmission::Output)
            }

            OwnedRuntimeTemplateNode::DynamicExpression { expression, .. } => {
                let emission = self.append_expression_to_accumulator(
                    append_context.anchor.bind(*expression)?,
                    append_context,
                    span_ref,
                )?;
                self.mark_owned_runtime_template_output_if_needed(
                    emission,
                    append_context,
                    span_ref,
                )?;
                Ok(emission)
            }

            OwnedRuntimeTemplateNode::ChildTemplate { template, .. } => {
                let emission = self.append_owned_runtime_template_child_to_accumulator(
                    template,
                    append_context,
                    aggregate_local,
                    span_ref,
                )?;
                self.mark_owned_runtime_template_output_if_needed(
                    emission,
                    append_context,
                    span_ref,
                )?;
                Ok(emission)
            }
            OwnedRuntimeTemplateNode::Conditional {
                selector,
                body,
                span,
            } => self.append_owned_runtime_template_conditional(
                selector,
                body,
                append_context,
                aggregate_local,
                span,
            ),

            OwnedRuntimeTemplateNode::Loop {
                header,
                slot_source,
                body,
                aggregate_wrapper,
                span,
            } => self.append_owned_runtime_template_loop(
                header,
                slot_source.as_deref(),
                body,
                aggregate_wrapper.as_deref(),
                append_context,
                LoopDestination::Text(aggregate_local),
                span,
            ),

            OwnedRuntimeTemplateNode::LoopHead(_) => {
                Err(InfrastructureFailure::hir_transformation(
                    "Owned runtime loop head appeared outside its loop aggregate.",
                )
                .into())
            }

            OwnedRuntimeTemplateNode::LoopHeadReceiver => {
                let capture = append_context.loop_slot_capture.ok_or_else(|| {
                    InfrastructureFailure::hir_transformation(
                        "Owned runtime loop receiver replay appeared without its capture.",
                    )
                })?;
                let emission =
                    self.replay_runtime_loop_slot_application(capture, append_context, span_ref)?;
                self.mark_owned_runtime_template_output_if_needed(
                    emission,
                    append_context,
                    span_ref,
                )?;
                Ok(emission)
            }
            OwnedRuntimeTemplateNode::AggregateOutput
            | OwnedRuntimeTemplateNode::LoopAggregate(_) => {
                let aggregate = match node {
                    OwnedRuntimeTemplateNode::LoopAggregate(depth) => {
                        append_context.aggregate_at(*depth)
                    }
                    _ => aggregate_local,
                };
                let Some(aggregate) = aggregate else {
                    return Err(InfrastructureFailure::hir_transformation("Owned runtime template aggregate output appeared outside an aggregate wrapper context.").into());
                };

                self.append_aggregate_local_to_accumulator(
                    aggregate,
                    append_context.target_accumulator,
                    span_ref,
                )?;
                self.mark_owned_runtime_template_output_if_needed(
                    RuntimeTemplateEmission::Output,
                    append_context,
                    span_ref,
                )?;
                Ok(RuntimeTemplateEmission::Output)
            }

            OwnedRuntimeTemplateNode::RuntimeSlotSite { site, .. } => {
                let emission =
                    self.append_runtime_slot_site_to_accumulator(*site, append_context)?;
                self.mark_owned_runtime_template_output_if_needed(
                    emission,
                    append_context,
                    span_ref,
                )?;
                Ok(emission)
            }

            OwnedRuntimeTemplateNode::RuntimeSlotContributionSource { source, .. } => {
                let emission = self.append_runtime_slot_source_to_accumulator(
                    *source,
                    append_context,
                    span_ref,
                )?;
                self.mark_owned_runtime_template_output_if_needed(
                    emission,
                    append_context,
                    span_ref,
                )?;
                Ok(emission)
            }

            OwnedRuntimeTemplateNode::Slot { .. } => {
                // Wrapper-shaped templates can reach HIR as runtime values when
                // they are not used as helpers. Their slot placeholders are
                // structural insertion points, not renderable chunks, so ordinary
                // rendering skips them. Inside an active runtime slot application
                // wrapper the placeholder should have been resolved to a site by AST
                // routing, so the reject policy raises an internal compiler error.
                self.append_unresolved_slot_node_to_accumulator(append_context)
            }

            OwnedRuntimeTemplateNode::FixedText { body, .. } => self
                .append_owned_runtime_template_node_to_accumulator(
                    body,
                    append_context,
                    aggregate_local,
                    span_ref,
                ),
            OwnedRuntimeTemplateNode::Ordered { .. }
            | OwnedRuntimeTemplateNode::OrderedExpression { .. }
            | OwnedRuntimeTemplateNode::OrderedConstant { .. }
            | OwnedRuntimeTemplateNode::OrderedChild { .. } => {
                Err(InfrastructureFailure::hir_transformation(
                    "An ordered construction reached the text-template append path.",
                )
                .into())
            }
        }
    }

    fn append_runtime_template_sequence(
        &mut self,
        children: &[OwnedRuntimeTemplateNode],
        append_context: RuntimeTemplateAppendContext<'_>,
        aggregate_local: Option<LocalId>,
        span_ref: &Option<SourceSpan>,
    ) -> Result<RuntimeTemplateEmission, HirConstructionFailure> {
        let mut emission = RuntimeTemplateEmission::NoOutput;
        for child in children {
            if self.append_owned_runtime_template_node_to_accumulator(
                child,
                append_context,
                aggregate_local,
                span_ref,
            )? == RuntimeTemplateEmission::Output
            {
                emission = RuntimeTemplateEmission::Output;
            }

            let current_block = self.current_block_id_or_error()?;
            if self.block_has_explicit_terminator(current_block)? {
                break;
            }
        }
        Ok(emission)
    }

    fn append_html_escaped_sequence_to_accumulator(
        &mut self,
        children: &[OwnedRuntimeTemplateNode],
        append_context: RuntimeTemplateAppendContext<'_>,
        aggregate_local: Option<LocalId>,
        span_ref: &Option<SourceSpan>,
    ) -> Result<RuntimeTemplateEmission, HirConstructionFailure> {
        // Only the text destination changes. Children still update the same output flag
        // and replay the same captures, so an absent body does not become selected output.
        let scratch = self.initialize_runtime_template_accumulator(span_ref)?;
        let emission = self.append_runtime_template_sequence(
            children,
            append_context.with_target_accumulator(scratch),
            aggregate_local,
            span_ref,
        )?;

        let current_block = self.current_block_id_or_error()?;
        if self.block_has_explicit_terminator(current_block)?
            || (emission == RuntimeTemplateEmission::NoOutput
                && append_context.emitted_output().is_none())
        {
            return Ok(emission);
        }

        let string_type = builtin_type_ids::STRING;
        let region = self.current_region_or_error()?;
        let operand = self.make_local_load_expression(scratch, string_type, span_ref, region)?;
        let escaped = self.make_expression(
            span_ref,
            HirExpressionKind::UnaryOp {
                op: HirUnaryOp::EscapeHtml,
                operand,
            },
            string_type,
            ValueKind::RValue,
            region,
        )?;
        self.append_template_chunk_to_accumulator(
            escaped,
            append_context.target_accumulator(),
            span_ref,
        )?;
        Ok(emission)
    }

    fn mark_owned_runtime_template_output_if_needed(
        &mut self,
        emission: RuntimeTemplateEmission,
        append_context: RuntimeTemplateAppendContext<'_>,
        span_ref: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        if emission == RuntimeTemplateEmission::Output
            && let Some(flag) = append_context.emitted_output()
        {
            self.mark_runtime_template_output_emitted(flag, span_ref)?;
        }

        Ok(())
    }

    fn append_owned_runtime_template_child_to_accumulator(
        &mut self,
        template: &OwnedRuntimeTemplateHandoff,
        append_context: RuntimeTemplateAppendContext<'_>,
        aggregate_local: Option<LocalId>,
        span_ref: &Option<SourceSpan>,
    ) -> Result<RuntimeTemplateEmission, HirConstructionFailure> {
        match &template.body {
            OwnedRuntimeTemplateBody::Render(node) => self
                .append_owned_runtime_template_node_to_accumulator(
                    node,
                    append_context,
                    aggregate_local,
                    span_ref,
                ),

            OwnedRuntimeTemplateBody::RuntimeSlotApplication(handoff) => self
                .append_runtime_slot_application_with_context(
                    handoff,
                    append_context,
                    aggregate_local,
                    span_ref,
                ),
        }
    }

    fn append_owned_runtime_template_conditional(
        &mut self,
        selector: &TemplateBranchSelector,
        body: &OwnedRuntimeTemplateNode,
        append_context: RuntimeTemplateAppendContext<'_>,
        aggregate_local: Option<LocalId>,
        span_ref: &Option<SourceSpan>,
    ) -> Result<RuntimeTemplateEmission, HirConstructionFailure> {
        self.lower_template_conditional(selector, append_context.anchor, span_ref, |builder| {
            builder.append_owned_runtime_template_node_to_accumulator(
                body,
                append_context,
                aggregate_local,
                span_ref,
            )?;
            Ok(())
        })?;

        // The branch callback owns emitted-output flag updates. Selection alone says
        // nothing about whether a runtime body produced structural output.
        Ok(if append_context.emitted_output().is_some() {
            RuntimeTemplateEmission::NoOutput
        } else {
            RuntimeTemplateEmission::Output
        })
    }

    pub(super) fn lower_template_conditional(
        &mut self,
        selector: &TemplateBranchSelector,
        anchor: ExpressionView<'_>,
        span: &Option<SourceSpan>,
        emit_body: impl FnOnce(&mut HirBuilder<'_>) -> Result<(), HirConstructionFailure>,
    ) -> Result<(), HirConstructionFailure> {
        match selector {
            TemplateBranchSelector::Bool(condition) => self.lower_if_with_body_emitters(
                anchor.bind(*condition)?,
                span,
                None,
                emit_body,
                |_| Ok(()),
            ),
            TemplateBranchSelector::Pattern { scrutinee, pattern } => self
                .append_runtime_pattern_template_branch(
                    anchor.bind(*scrutinee)?,
                    pattern,
                    span,
                    emit_body,
                ),
        }
    }

    /// The completed scratch collection of a source which is exactly one contribution.
    ///
    /// WHY: a capture is finished before its wrapper runs and nothing writes to it later, so
    /// the loop can read it in place. Splicing it into a second scratch collection adds
    /// another loop, which borrow analysis pays for in every combination of paths.
    fn captured_slot_source(
        &self,
        source: &OwnedRuntimeTemplateNode,
        context: Option<RuntimeTemplateAppendContext<'_>>,
        collection_type: TypeId,
    ) -> Result<Option<LocalId>, HirConstructionFailure> {
        let Some(context) = context else {
            return Ok(None);
        };
        let mut node = source;
        loop {
            node = match node {
                OwnedRuntimeTemplateNode::ChildTemplate { template, .. } => match &template.body {
                    OwnedRuntimeTemplateBody::Render(node) => node,
                    OwnedRuntimeTemplateBody::RuntimeSlotApplication(_) => return Ok(None),
                },
                OwnedRuntimeTemplateNode::Ordered {
                    capacity_bound: None,
                    body,
                    ..
                } => body,
                OwnedRuntimeTemplateNode::Sequence {
                    children,
                    escape_html: false,
                    ..
                } => match children.as_slice() {
                    [node] => node,
                    _ => return Ok(None),
                },
                OwnedRuntimeTemplateNode::RuntimeSlotSite { site, .. } => {
                    match context.slot_sites.and_then(|sites| sites.get(site.0)) {
                        Some(site) => &site.render_root,
                        None => return Ok(None),
                    }
                }
                OwnedRuntimeTemplateNode::RuntimeSlotContributionSource { source, .. } => {
                    let Some(RuntimeSlotSourceCapture::Accumulator(locals)) =
                        context.source_capture(*source)
                    else {
                        return Ok(None);
                    };
                    let captured_type = self.local_type_id_or_error(locals.accumulator)?;
                    return Ok((captured_type == collection_type).then_some(locals.accumulator));
                }
                _ => return Ok(None),
            };
        }
    }

    pub(super) fn lower_slot_collection_loop_source(
        &mut self,
        slot_source: &OwnedRuntimeSlotLoopSource,
        bindings: &LoopBindings,
        anchor: ExpressionView<'_>,
        parent: Option<RuntimeTemplateAppendContext<'_>>,
        span_ref: &Option<SourceSpan>,
        emitter: LoopBodyEmitter<
            '_,
            impl FnMut(&mut HirBuilder<'_>) -> Result<(), HirConstructionFailure>,
        >,
    ) -> Result<(), HirConstructionFailure> {
        let parent = parent.map(RuntimeTemplateAppendContext::without_output_tracking);
        let collection_type = self.lower_type_id(slot_source.collection_type)?;
        let source =
            match self.captured_slot_source(&slot_source.source, parent, collection_type)? {
                Some(captured) => {
                    let region = self.current_region_or_error()?;
                    self.make_local_load_expression(captured, collection_type, span_ref, region)?
                }
                None => {
                    let mut lowered =
                        self.lower_ordered_child(&slot_source.source, anchor, parent, span_ref)?;
                    self.flush_expression_prelude(&mut lowered.prelude)?;
                    lowered.value
                }
            };
        let element_type = self.lower_type_id(slot_source.element_type)?;
        self.lower_slot_collection_loop_from_value(
            bindings,
            source,
            (collection_type, element_type),
            slot_source.step,
            &span_ref.or(anchor.span()),
            emitter,
        )
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "a slot loop adds its owned source beside the shared loop append inputs"
    )]
    pub(super) fn append_owned_runtime_template_loop(
        &mut self,
        header: &TemplateLoopHeader,
        slot_source: Option<&OwnedRuntimeSlotLoopSource>,
        body: &OwnedRuntimeTemplateNode,
        aggregate_wrapper: Option<&OwnedRuntimeTemplateNode>,
        append_context: RuntimeTemplateAppendContext<'_>,
        destination: LoopDestination,
        span_ref: &Option<SourceSpan>,
    ) -> Result<RuntimeTemplateEmission, HirConstructionFailure> {
        let emitted_any_iteration = self.initialize_runtime_template_emitted_flag(span_ref)?;
        let (head, replay) = match aggregate_wrapper {
            Some(OwnedRuntimeTemplateNode::LoopHead(head)) => {
                (Some(head.as_ref()), Some(&head.replay))
            }
            _ => (None, aggregate_wrapper),
        };
        let aggregate_local = match destination {
            LoopDestination::Text(local) => local,
            LoopDestination::Ordered(_) => None,
        };
        let aggregate_element = head.and_then(|head| head.aggregate_element);
        let aggregate = if let Some(element) = aggregate_element {
            let element = self.lower_type_id(element)?;
            let ty = self.type_environment.intern_collection(element, None);
            self.initialize_ordered_accumulator(ty, None, span_ref)?
        } else {
            self.initialize_runtime_template_accumulator(span_ref)?
        };
        let prefix_capture = if head.is_some_and(|head| !head.prefix.is_empty()) {
            let accumulator = match destination {
                LoopDestination::Text(_) => {
                    self.initialize_runtime_template_accumulator(span_ref)?
                }
                LoopDestination::Ordered(output) => {
                    let ty = self
                        .type_environment
                        .intern_collection(output.element_type, None);
                    self.initialize_ordered_accumulator(ty, None, span_ref)?
                }
            };
            Some(RuntimeSlotSourceLocals {
                accumulator,
                emitted_output: Some(self.initialize_runtime_template_emitted_flag(span_ref)?),
            })
        } else {
            None
        };
        let slot_capture = head
            .and_then(|head| head.receiver.as_ref())
            .map(|receiver| {
                self.initialize_runtime_loop_slot_capture(
                    receiver,
                    aggregate,
                    append_context.anchor,
                    span_ref,
                )
            })
            .transpose()?;
        let mut emit_first_entry = |builder: &mut HirBuilder<'_>| {
            if let (
                Some(head),
                Some(RuntimeSlotSourceLocals {
                    accumulator,
                    emitted_output: Some(emitted),
                }),
            ) = (head, prefix_capture)
            {
                let prefix_context = append_context
                    .for_nested_value(accumulator)
                    .with_emitted_output(emitted);
                for node in &head.prefix {
                    match destination {
                        LoopDestination::Text(_) => {
                            builder.append_owned_runtime_template_node_to_accumulator(
                                node,
                                prefix_context,
                                aggregate_local,
                                span_ref,
                            )?;
                        }
                        LoopDestination::Ordered(output) => builder.append_ordered_body(
                            node,
                            output.element_type,
                            prefix_context,
                        )?,
                    }
                    if builder
                        .block_has_explicit_terminator(builder.current_block_id_or_error()?)?
                    {
                        return Ok(());
                    }
                }
            }
            if let Some(capture) = &slot_capture {
                builder.append_runtime_slot_contributions(
                    &capture.receiver.application,
                    &capture.sources,
                    append_context,
                    0..capture.receiver.capture_source_count,
                    span_ref,
                )?;
            }
            Ok(())
        };
        let needs_first_entry = prefix_capture.is_some()
            || slot_capture
                .as_ref()
                .is_some_and(|capture| capture.receiver.capture_source_count != 0);
        let emitter = LoopBodyEmitter {
            first_entry: needs_first_entry.then_some(&mut emit_first_entry as LoopFirstEntry<'_>),
            body: |builder: &mut HirBuilder<'_>| {
                let iteration_context = append_context
                    .for_nested_value(aggregate)
                    .with_emitted_output(emitted_any_iteration);
                if let Some(element) = aggregate_element {
                    return builder.append_ordered_slot_body(body, element, iteration_context);
                }
                builder.append_owned_runtime_template_node_to_accumulator(
                    body,
                    iteration_context,
                    aggregate_local,
                    span_ref,
                )?;
                Ok(())
            },
        };
        if let TemplateLoopHeader::SlotCollection { bindings } = header {
            let slot_source = slot_source.ok_or_else(|| {
                InfrastructureFailure::hir_transformation(
                    "A runtime slot loop lacked its ordered source construction.",
                )
            })?;
            self.lower_slot_collection_loop_source(
                slot_source,
                bindings,
                append_context.anchor,
                Some(append_context),
                span_ref,
                emitter,
            )?;
        } else {
            self.lower_template_loop(header, append_context.anchor, span_ref, emitter)?;
        }
        let binding = super::append_context::LoopAggregate {
            local: aggregate,
            parent: append_context.loop_aggregate,
        };
        let mut replay_context = append_context;
        if let Some(capture) = &slot_capture {
            replay_context = replay_context.with_loop_slot_capture(capture);
        } else if head.is_some() {
            replay_context.loop_aggregate = Some(&binding);
        }
        if let Some(wrapper) = replay {
            self.when_runtime_template_emitted(emitted_any_iteration, span_ref, |builder| {
                if let Some(prefix) = prefix_capture {
                    match destination {
                        LoopDestination::Text(_) => {
                            builder.append_captured_runtime_template_source(
                                prefix,
                                replay_context,
                                span_ref,
                            )?;
                        }
                        LoopDestination::Ordered(output) => {
                            let emitted = prefix
                                .emitted_output
                                .expect("a loop prefix tracks structural output");
                            builder.when_runtime_template_emitted(
                                emitted,
                                span_ref,
                                |builder| {
                                    builder.append_ordered_capture(
                                        prefix.accumulator,
                                        output,
                                        replay_context,
                                        span_ref,
                                    )
                                },
                            )?;
                        }
                    }
                }
                match destination {
                    LoopDestination::Text(_) => {
                        builder.append_owned_runtime_template_node_to_accumulator(
                            wrapper,
                            replay_context,
                            Some(aggregate),
                            span_ref,
                        )?;
                        Ok(())
                    }
                    LoopDestination::Ordered(output) => {
                        builder.append_ordered_template_node(wrapper, output, replay_context)
                    }
                }
            })?;
        }

        // The loop's emitted flag is runtime data: zero-iteration collection
        // loops and false conditional loops must not mark the surrounding
        // wrapper as emitted just because HIR built a loop CFG. The aggregate
        // append callback propagates output only on the runtime-emitted path.
        if append_context.emitted_output().is_some() {
            Ok(RuntimeTemplateEmission::NoOutput)
        } else {
            Ok(RuntimeTemplateEmission::Output)
        }
    }

    pub(super) fn lower_template_loop(
        &mut self,
        header: &TemplateLoopHeader,
        anchor: ExpressionView<'_>,
        span: &Option<SourceSpan>,
        emitter: LoopBodyEmitter<
            '_,
            impl FnMut(&mut HirBuilder<'_>) -> Result<(), HirConstructionFailure>,
        >,
    ) -> Result<(), HirConstructionFailure> {
        match header {
            TemplateLoopHeader::Conditional { condition } => self.lower_while_with_body_emitter(
                anchor.bind(*condition)?,
                LoopExitPolicy::Template,
                span,
                None,
                emitter,
            ),
            TemplateLoopHeader::Range { bindings, range } => {
                self.lower_range_loop_with_body_emitter(anchor, bindings, range, span, emitter)
            }
            TemplateLoopHeader::Collection {
                bindings,
                iterable,
                step,
            } => self.lower_collection_loop_with_body_emitter(
                bindings,
                anchor.bind(*iterable)?,
                *step,
                span,
                emitter,
            ),
            TemplateLoopHeader::SlotCollection { .. } => Err(InfrastructureFailure::internal(
                CompilerStage::HirConstruction,
                "A slot loop reached header dispatch instead of lowering its owned source.",
            )
            .into()),
        }
    }

    fn append_runtime_template_expression_to_accumulator(
        &mut self,
        expression: ExpressionView<'_>,
        append_context: RuntimeTemplateAppendContext<'_>,
    ) -> Result<Option<RuntimeTemplateEmission>, HirConstructionFailure> {
        let Some(candidate) = runtime_template_append_candidate_for_expression(expression) else {
            return Ok(None);
        };

        match candidate {
            RuntimeTemplateAppendCandidate::SlotApplication(handoff) => self
                .append_runtime_slot_application_with_context(
                    handoff,
                    append_context,
                    None,
                    &expression.span(),
                )
                .map(Some),

            RuntimeTemplateAppendCandidate::TemplateHandoff { handoff } => match &handoff.body {
                OwnedRuntimeTemplateBody::RuntimeSlotApplication(handoff) => self
                    .append_runtime_slot_application_with_context(
                        handoff,
                        append_context,
                        None,
                        &expression.span(),
                    )
                    .map(Some),

                OwnedRuntimeTemplateBody::Render(node) => self
                    .append_owned_runtime_template_node_to_accumulator(
                        node,
                        append_context,
                        None,
                        &expression.span(),
                    )
                    .map(Some),
            },
        }
    }

    fn append_runtime_slot_site_to_accumulator(
        &mut self,
        site_id: RuntimeSlotSiteId,
        append_context: RuntimeTemplateAppendContext<'_>,
    ) -> Result<RuntimeTemplateEmission, HirConstructionFailure> {
        let Some(slot_sites) = append_context.slot_sites else {
            return Err(InfrastructureFailure::hir_transformation(
                "Runtime slot site appeared outside an active runtime slot application.",
            )
            .into());
        };
        let Some(site) = slot_sites
            .get(site_id.0)
            .filter(|site| site.site == site_id)
        else {
            return Err(InfrastructureFailure::hir_transformation(
                "Runtime slot application wrapper referenced a missing slot site.",
            )
            .into());
        };

        self.append_owned_runtime_template_node_to_accumulator(
            &site.render_root,
            append_context,
            None,
            &site.span,
        )
    }

    fn append_runtime_slot_source_to_accumulator(
        &mut self,
        source_id: RuntimeSlotContributionSourceId,
        append_context: RuntimeTemplateAppendContext<'_>,
        span_ref: &Option<SourceSpan>,
    ) -> Result<RuntimeTemplateEmission, HirConstructionFailure> {
        if append_context.source_accumulators.is_none() {
            return Err(InfrastructureFailure::hir_transformation(
                "Runtime slot source appeared outside an active runtime slot application.",
            )
            .into());
        }
        let missing_source = || {
            HirConstructionFailure::from(InfrastructureFailure::hir_transformation(
                "Runtime slot site referenced a missing contribution source.",
            ))
        };
        let accumulator = append_context.target_accumulator();
        match append_context
            .source_capture(source_id)
            .ok_or_else(missing_source)?
        {
            RuntimeSlotSourceCapture::Accumulator(source_locals) => self
                .append_captured_runtime_template_source(source_locals, append_context, span_ref),
            // An ordered source in text output is one typed slot value.
            RuntimeSlotSourceCapture::NoOutput => Ok(RuntimeTemplateEmission::NoOutput),
            RuntimeSlotSourceCapture::OrderedOperand(Some(OrderedSlotOperand::Value(
                value,
                role,
            ))) => {
                match role {
                    OrderedContributionRole::StoreOne => {
                        self.append_template_chunk_to_accumulator(value, accumulator, span_ref)?
                    }
                    OrderedContributionRole::SpliceElements => {
                        self.append_ordered_lane_as_text(value, accumulator, span_ref)?
                    }
                }
                Ok(RuntimeTemplateEmission::Output)
            }
            RuntimeSlotSourceCapture::OrderedOperand(Some(OrderedSlotOperand::Members(
                members,
            ))) => {
                for index in 0..members.len() {
                    let value = self.module.expressions.values(members)[index];
                    self.append_template_chunk_to_accumulator(value, accumulator, span_ref)?;
                }
                Ok(RuntimeTemplateEmission::Output)
            }
            RuntimeSlotSourceCapture::OrderedOperand(None)
            | RuntimeSlotSourceCapture::InlineOrderedSource => Err(missing_source()),
        }
    }

    fn append_ordered_lane_as_text(
        &mut self,
        lane: HirValueId,
        accumulator: LocalId,
        span_ref: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let lane_type = self.module.expressions.expression(lane).ty;
        let element_type = self
            .type_environment
            .collection_element_type(lane_type)
            .ok_or_else(|| {
                InfrastructureFailure::hir_transformation(
                    "A typed slot value in text output lost its ordered lane.",
                )
            })?;
        self.lower_collection_splice_with_element_emitter(
            lane,
            lane_type,
            element_type,
            span_ref,
            |builder, element| {
                builder.append_template_chunk_to_accumulator(element, accumulator, span_ref)
            },
        )
    }

    fn append_captured_runtime_template_source(
        &mut self,
        source_locals: RuntimeSlotSourceLocals,
        append_context: RuntimeTemplateAppendContext<'_>,
        span_ref: &Option<SourceSpan>,
    ) -> Result<RuntimeTemplateEmission, HirConstructionFailure> {
        let source_type = self.local_type_id_or_error(source_locals.accumulator)?;
        if self
            .type_environment
            .collection_element_type(source_type)
            .is_some_and(|element| element != builtin_type_ids::CHAR)
        {
            let region = self.current_region_or_error()?;
            let lane = self.make_local_load_expression(
                source_locals.accumulator,
                source_type,
                span_ref,
                region,
            )?;
            self.append_ordered_lane_as_text(lane, append_context.target_accumulator(), span_ref)?;
        } else {
            self.append_aggregate_local_to_accumulator(
                source_locals.accumulator,
                append_context.target_accumulator(),
                span_ref,
            )?;
        }

        // Structural emission gates parent flags, not replay of the source buffer.
        let Some(parent_emitted_output) = append_context.emitted_output() else {
            return Ok(RuntimeTemplateEmission::Output);
        };

        if let Some(source_emitted_output) = source_locals.emitted_output {
            self.when_runtime_template_emitted(source_emitted_output, span_ref, |builder| {
                builder.mark_owned_runtime_template_output_if_needed(
                    RuntimeTemplateEmission::Output,
                    append_context,
                    span_ref,
                )
            })?;
        } else {
            // A source without a local tracker was proven to produce output, so
            // propagate that fact directly to the active parent tracker.
            self.mark_runtime_template_output_emitted(parent_emitted_output, span_ref)?;
        }

        Ok(RuntimeTemplateEmission::NoOutput)
    }

    pub(super) fn append_template_chunk_to_accumulator(
        &mut self,
        chunk: HirValueId,
        accumulator: LocalId,
        span_ref: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let string_ty = builtin_type_ids::STRING;
        let chunk_type = self.module.expressions.expression(chunk).ty;
        if self.local_type_id_or_error(accumulator)? != string_ty {
            if chunk_type == builtin_type_ids::CHAR {
                return self.emit_collection_append(accumulator, chunk, span_ref);
            }
            let (chunk, chunk_type) = if self.type_environment.collection_element_type(chunk_type)
                == Some(builtin_type_ids::CHAR)
            {
                (chunk, chunk_type)
            } else {
                let region = self.current_region_or_error()?;
                (
                    self.coerce_expression_to_string(chunk, span_ref, string_ty, region)?,
                    string_ty,
                )
            };
            return self.lower_collection_splice_with_element_emitter(
                chunk,
                chunk_type,
                builtin_type_ids::CHAR,
                span_ref,
                |builder, element| builder.emit_collection_append(accumulator, element, span_ref),
            );
        }
        if chunk_type != string_ty
            && self.type_environment.collection_element_type(chunk_type)
                == Some(builtin_type_ids::CHAR)
        {
            return self.lower_collection_splice_with_element_emitter(
                chunk,
                chunk_type,
                builtin_type_ids::CHAR,
                span_ref,
                |builder, element| {
                    builder.append_template_chunk_to_accumulator(element, accumulator, span_ref)
                },
            );
        }
        let region = self.current_region_or_error()?;
        let accumulated = self.make_expression(
            span_ref,
            HirExpressionKind::Load(HirPlace::local(accumulator)),
            string_ty,
            ValueKind::Place,
            region,
        )?;
        let chunk_as_string =
            self.coerce_expression_to_string(chunk, span_ref, string_ty, region)?;
        let next_value = self.make_expression(
            span_ref,
            HirExpressionKind::BinOp {
                left: accumulated,
                op: HirBinOp::StringAppend,
                right: chunk_as_string,
            },
            string_ty,
            ValueKind::RValue,
            region,
        )?;

        self.emit_statement_kind(
            HirStatementKind::Write {
                target: HirWriteTarget::AssignPlace(HirPlace::local(accumulator)),
                value: next_value,
            },
            span_ref,
        )
    }

    pub(super) fn coerce_expression_to_string(
        &mut self,
        expression: HirValueId,
        span_ref: &Option<SourceSpan>,
        string_ty: TypeId,
        region: RegionId,
    ) -> Result<HirValueId, HirConstructionFailure> {
        let expression_type = self.module.expressions.expression(expression).ty;
        if expression_type == builtin_type_ids::STRING {
            return Ok(expression);
        }

        if expression_type == self.type_environment.builtins().none {
            return self.make_expression(
                span_ref,
                HirExpressionKind::StringLiteral(String::new()),
                string_ty,
                ValueKind::Const,
                region,
            );
        }

        // Binary-float template chunks must use the Moth-owned formatter instead of target-native
        // stringification so casts and templates share one formatting contract.
        // Template chunk formatting is generated scaffolding: the `FormatFloat` stays spanless.
        if NumericScalar::from_type_id(expression_type, &self.type_environment)
            .is_some_and(NumericScalar::is_binary_float)
        {
            return self.emit_formatted_float_value(expression, span_ref);
        }
        if let Some(scale) = self.type_environment.number_scale(expression_type) {
            return self.make_expression(
                span_ref,
                HirExpressionKind::Cast {
                    source: expression,
                    policy: BuiltinCastPolicyId::NumericToString(NumericScalar::Number(scale)),
                },
                string_ty,
                ValueKind::RValue,
                region,
            );
        }

        // Fixed numeric chunks render through the same numeric text policy as explicit casts,
        // so a chunk never reaches `StringAppend` as a raw number. `Byte` is not numeric and
        // keeps the append path; template validation rejects it before lowering.
        if let Some(numeric) = NumericScalar::from_type_id(expression_type, &self.type_environment)
        {
            return self.make_expression(
                span_ref,
                HirExpressionKind::Cast {
                    source: expression,
                    policy: BuiltinCastPolicyId::NumericToString(numeric),
                },
                string_ty,
                ValueKind::RValue,
                region,
            );
        }

        let empty = self.make_expression(
            span_ref,
            HirExpressionKind::StringLiteral(String::new()),
            string_ty,
            ValueKind::Const,
            region,
        )?;

        self.make_expression(
            span_ref,
            HirExpressionKind::BinOp {
                left: empty,
                op: crate::compiler_frontend::hir::operators::HirBinOp::StringAppend,
                right: expression,
            },
            string_ty,
            ValueKind::RValue,
            region,
        )
    }

    // ------------------------
    //  Structural string composition
    // ------------------------

    /// Converts one ordered owned piece list into module-local HIR pieces.
    fn hir_pieces_from_owned_pieces(
        &mut self,
        pieces: &[OwnedFoldedStringPiece],
        span_ref: &Option<SourceSpan>,
    ) -> Result<HirStringPieceRange, HirConstructionFailure> {
        let mut hir_pieces = Vec::with_capacity(pieces.len());

        for piece in pieces {
            let hir_piece = match piece {
                OwnedFoldedStringPiece::Text(text) => {
                    ConstStringPiece::Text(self.string_table.intern(text.as_str()))
                }

                OwnedFoldedStringPiece::Resource(origin, depth) => ConstStringPiece::Resource(
                    self.intern_handoff_resource_origin(origin, span_ref)?,
                    *depth,
                ),

                OwnedFoldedStringPiece::SiteRoot(depth) => ConstStringPiece::SiteRoot(*depth),

                OwnedFoldedStringPiece::GeneratedLink(target, depth) => {
                    ConstStringPiece::GeneratedLink(
                        self.string_table.intern(target.as_str()),
                        *depth,
                    )
                }
            };

            hir_pieces.push(hir_piece);
        }

        self.module
            .expressions
            .append_string_pieces(&hir_pieces, *span_ref)
    }
}

enum RuntimeTemplateAppendCandidate<'a> {
    SlotApplication(&'a OwnedRuntimeSlotApplicationHandoff),
    TemplateHandoff {
        handoff: &'a OwnedRuntimeTemplateHandoff,
    },
}

fn runtime_template_append_candidate_for_expression(
    expression: ExpressionView<'_>,
) -> Option<RuntimeTemplateAppendCandidate<'_>> {
    match expression.operation() {
        ExpressionOperationView::RuntimeSlotApplication(handoff) => {
            Some(RuntimeTemplateAppendCandidate::SlotApplication(handoff))
        }
        ExpressionOperationView::RuntimeTemplate(handoff) => {
            Some(RuntimeTemplateAppendCandidate::TemplateHandoff { handoff })
        }
        // String-boundary coercions preserve append-mode template semantics.
        ExpressionOperationView::Coerce { value, .. } => {
            runtime_template_append_candidate_for_expression(value)
        }
        _ => None,
    }
}
