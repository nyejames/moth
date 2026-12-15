//! Lowers the finalised AST slot application into text or ordered accumulators.
//! The handoff owns routing and source order, so HIR can stage each source once
//! without retaining TIR IDs or interpreting `$slot` and `$in` again.

use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::expressions::expression_store::{
    ExpressionOperationView, ExpressionView,
};
use crate::compiler_frontend::ast::templates::runtime_handoff::{
    OrderedContributionRole, OwnedRuntimeLoopHeadReceiver,
};
use crate::compiler_frontend::ast::templates::template_slots::RuntimeSlotContributionSourceId;
use crate::compiler_frontend::ast::templates::{
    OwnedRuntimeSlotApplicationHandoff, OwnedRuntimeSlotContributionSource, OwnedRuntimeSlotSite,
    OwnedRuntimeTemplateBody, OwnedRuntimeTemplateHandoff, OwnedRuntimeTemplateNode,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::folded_value::{OwnedFoldedString, OwnedFoldedStringPiece};
use crate::compiler_frontend::hir::expression_store::HirConstructionFailure;
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::hir_builder::HirBuilder;
use crate::compiler_frontend::hir::hir_expression::LoweredExpression;
use crate::compiler_frontend::hir::ids::LocalId;
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::StringTable;

use super::append_context::{
    RuntimeLoopSlotCapture, RuntimeSlotSourceAccumulatorContext, RuntimeSlotSourceCapture,
    RuntimeSlotSourceLocals, RuntimeTemplateAppendContext,
};
use super::ordered::{is_ordered_render, sole_ordered_contribution};
use super::render_append::RuntimeTemplateEmission;

impl<'a> HirBuilder<'a> {
    /// WHAT: lowers a runtime slot application after AST has already routed the wrapper,
    /// contribution sources, and slot-site render plan into owned data.
    /// WHY: this is the direct HIR entry point for the final expression variant. It keeps slot
    /// lowering on the same accumulator path as the owned runtime template handoff without
    /// exposing TIR identities.
    pub(crate) fn lower_runtime_slot_application_template_expression(
        &mut self,
        handoff: &OwnedRuntimeSlotApplicationHandoff,
        anchor: ExpressionView<'_>,
        span_ref: &Option<SourceSpan>,
    ) -> Result<LoweredExpression, HirConstructionFailure> {
        self.lower_runtime_slot_application_in_context(handoff, anchor, None, span_ref)
    }

    pub(super) fn lower_runtime_slot_application_in_context(
        &mut self,
        handoff: &OwnedRuntimeSlotApplicationHandoff,
        anchor: ExpressionView<'_>,
        parent: Option<RuntimeTemplateAppendContext<'_>>,
        span_ref: &Option<SourceSpan>,
    ) -> Result<LoweredExpression, HirConstructionFailure> {
        if let OwnedRuntimeTemplateNode::Ordered {
            collection_type,
            capacity_bound,
            ..
        } = &handoff.wrapper
        {
            let collection_type = self.lower_type_id(*collection_type)?;
            let bound = capacity_bound.or_else(|| {
                self.type_environment
                    .collection_fixed_capacity(collection_type)
            });
            let local = self.initialize_ordered_accumulator(collection_type, bound, span_ref)?;
            let context = parent.map_or_else(
                || RuntimeTemplateAppendContext::new(local, anchor),
                |parent| parent.for_nested_value(local),
            );
            self.append_runtime_slot_application_with_context(handoff, context, None, span_ref)?;
            return Ok(LoweredExpression {
                prelude: Vec::new(),
                value: self.finish_ordered_accumulator(local, collection_type, span_ref)?,
            });
        }
        let output_accumulator = self.initialize_runtime_template_accumulator(span_ref)?;
        let append_context = RuntimeTemplateAppendContext::new(output_accumulator, anchor);
        self.append_runtime_slot_application_with_context(handoff, append_context, None, span_ref)?;

        let region = self.current_region_or_error()?;
        let value = self.make_expression(
            span_ref,
            HirExpressionKind::Copy(HirPlace::local(output_accumulator)),
            builtin_type_ids::STRING,
            ValueKind::RValue,
            region,
        )?;

        Ok(LoweredExpression {
            prelude: vec![],
            value,
        })
    }

    // WHAT: Appends an AST-owned runtime slot application into an existing template output
    // accumulator. WHY: slot applications inside template loops must participate in the same
    // append-mode emission bookkeeping as nested runtime template `if` / `loop` bodies.
    pub(super) fn append_runtime_slot_application_with_context(
        &mut self,
        handoff: &OwnedRuntimeSlotApplicationHandoff,
        append_context: RuntimeTemplateAppendContext<'_>,
        aggregate_local: Option<LocalId>,
        span_ref: &Option<SourceSpan>,
    ) -> Result<RuntimeTemplateEmission, HirConstructionFailure> {
        let mut sources = self.initialize_runtime_slot_source_accumulators(
            handoff,
            append_context.anchor,
            span_ref,
        )?;
        for source in &handoff.contribution_sources {
            if matches!(
                sources.for_source(source.source),
                Some(
                    RuntimeSlotSourceCapture::InlineOrderedSource
                        | RuntimeSlotSourceCapture::NoOutput
                )
            ) {
                continue;
            }
            if let Some(RuntimeSlotSourceCapture::OrderedOperand(None)) =
                sources.for_source(source.source)
            {
                let OwnedRuntimeTemplateNode::Ordered { body, .. } = &source.render_root else {
                    return Err(invalid_slot_source());
                };
                let operand = self.stage_ordered_slot_operand(
                    body,
                    append_context.with_runtime_slot_sites(
                        &sources,
                        handoff,
                        Some(&append_context),
                    ),
                )?;
                sources.insert(
                    source.source,
                    RuntimeSlotSourceCapture::OrderedOperand(Some(operand)),
                );
            } else {
                let locals = require_slot_source_locals(&sources, source)?;
                self.append_runtime_slot_contribution_content(
                    source,
                    locals,
                    append_context
                        .for_nested_value(locals.accumulator)
                        .with_runtime_slot_sites(&sources, handoff, Some(&append_context)),
                    aggregate_local,
                    span_ref,
                )?;
            }
            if self.block_has_explicit_terminator(self.current_block_id_or_error()?)? {
                return Ok(RuntimeTemplateEmission::NoOutput);
            }
        }
        self.append_runtime_slot_wrapper(handoff, append_context, &sources, span_ref)
    }

    pub(super) fn replay_runtime_loop_slot_application(
        &mut self,
        capture: &RuntimeLoopSlotCapture<'_>,
        append_context: RuntimeTemplateAppendContext<'_>,
        span_ref: &Option<SourceSpan>,
    ) -> Result<RuntimeTemplateEmission, HirConstructionFailure> {
        if let Some(sources) = &capture.sources {
            self.append_runtime_slot_application_using_sources(
                &capture.receiver.application,
                append_context,
                Some(capture.aggregate),
                sources,
                capture.receiver.capture_source_count,
                span_ref,
            )
        } else {
            self.append_runtime_slot_application_with_context(
                &capture.receiver.application,
                append_context,
                Some(capture.aggregate),
                span_ref,
            )
        }
    }

    fn append_runtime_slot_application_using_sources(
        &mut self,
        handoff: &OwnedRuntimeSlotApplicationHandoff,
        append_context: RuntimeTemplateAppendContext<'_>,
        aggregate_local: Option<LocalId>,
        source_accumulators: &RuntimeSlotSourceAccumulatorContext,
        head_source_count: usize,
        span_ref: &Option<SourceSpan>,
    ) -> Result<RuntimeTemplateEmission, HirConstructionFailure> {
        self.append_runtime_slot_contributions(
            handoff,
            source_accumulators,
            append_context.anchor,
            aggregate_local,
            head_source_count,
            span_ref,
        )?;

        // An applied wrapper owns its own body. Only its child decorators are
        // conditioned on source emission; a selected guard need not print a source.
        if self.block_has_explicit_terminator(self.current_block_id_or_error()?)? {
            return Ok(RuntimeTemplateEmission::NoOutput);
        }
        self.append_runtime_slot_wrapper(handoff, append_context, source_accumulators, span_ref)
    }

    pub(super) fn initialize_runtime_loop_slot_capture<'handoff>(
        &mut self,
        receiver: &'handoff OwnedRuntimeLoopHeadReceiver,
        aggregate: LocalId,
        anchor: ExpressionView<'_>,
        span_ref: &Option<SourceSpan>,
    ) -> Result<RuntimeLoopSlotCapture<'handoff>, HirConstructionFailure> {
        let handoff = &receiver.application;
        let sources = if receiver.capture_source_count == 0 {
            None
        } else {
            Some(self.initialize_runtime_slot_source_accumulators(handoff, anchor, span_ref)?)
        };
        Ok(RuntimeLoopSlotCapture {
            receiver,
            sources,
            aggregate,
        })
    }

    pub(super) fn capture_runtime_loop_slot_sources(
        &mut self,
        capture: &RuntimeLoopSlotCapture<'_>,
        anchor: ExpressionView<'_>,
        span_ref: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        if let Some(sources) = &capture.sources {
            for source in &capture.receiver.application.contribution_sources
                [..capture.receiver.capture_source_count]
            {
                if matches!(
                    sources.for_source(source.source),
                    Some(RuntimeSlotSourceCapture::NoOutput)
                ) {
                    continue;
                }
                let source_locals = require_slot_source_locals(sources, source)?;
                self.append_runtime_slot_contribution_content(
                    source,
                    source_locals,
                    RuntimeTemplateAppendContext::new(source_locals.accumulator, anchor)
                        .with_runtime_slot_sites(sources, &capture.receiver.application, None),
                    None,
                    span_ref,
                )?;
                if self.block_has_explicit_terminator(self.current_block_id_or_error()?)? {
                    break;
                }
            }
        }
        Ok(())
    }

    fn initialize_runtime_slot_source_accumulators(
        &mut self,
        handoff: &OwnedRuntimeSlotApplicationHandoff,
        anchor: ExpressionView<'_>,
        span_ref: &Option<SourceSpan>,
    ) -> Result<RuntimeSlotSourceAccumulatorContext, HirConstructionFailure> {
        let mut context = RuntimeSlotSourceAccumulatorContext::new();

        let can_delay_splice = matches!(&handoff.wrapper, OwnedRuntimeTemplateNode::Ordered { body, .. }
            if ordered_source_has_no_effects(body, anchor));
        let last_effectful_source = can_delay_splice
            .then(|| {
                handoff
                    .contribution_sources
                    .iter()
                    .rposition(|source| !ordered_source_has_no_effects(&source.render_root, anchor))
            })
            .flatten();
        for (position, source) in handoff.contribution_sources.iter().enumerate() {
            if let OwnedRuntimeTemplateNode::Ordered {
                element_type, body, ..
            } = &source.render_root
            {
                if matches!(body.as_ref(), OwnedRuntimeTemplateNode::Sequence { children, .. } if children.is_empty())
                {
                    // A normalized skipped inline render is an empty tree, not
                    // a selected collection with zero members.
                    context.insert(source.source, RuntimeSlotSourceCapture::NoOutput);
                    continue;
                }
                let direct_operand = match body.as_ref() {
                    OwnedRuntimeTemplateNode::OrderedConstant { .. } => true,
                    OwnedRuntimeTemplateNode::OrderedExpression {
                        expression, role, ..
                    } => {
                        *role == OrderedContributionRole::StoreOne
                            || anchor.bind(*expression).is_ok_and(|expression| {
                                matches!(
                                    expression.operation(),
                                    ExpressionOperationView::Collection(_)
                                        | ExpressionOperationView::Constant(_)
                                )
                            })
                    }
                    OwnedRuntimeTemplateNode::OrderedChild { role, .. } => {
                        *role == OrderedContributionRole::StoreOne
                    }
                    _ => false,
                };
                if direct_operand {
                    context.insert(
                        source.source,
                        RuntimeSlotSourceCapture::OrderedOperand(None),
                    );
                    continue;
                }
                // A read-only suffix can stream across reads. An effectful
                // final source can stream only across a static receiver: even
                // a single slot may follow a read of the state it changes.
                let read_only = last_effectful_source.is_none_or(|last| last < position);
                if (read_only || position + 1 == handoff.contribution_sources.len())
                    && can_delay_splice
                    && handoff.contribution_sources[position + 1..]
                        .iter()
                        .all(|later| {
                            unconditional_source_occurrences(
                                &later.render_root,
                                source.source,
                                &handoff.slot_sites,
                                anchor,
                                true,
                            ) == Some(0)
                        })
                    && unconditional_source_occurrences(
                        &handoff.wrapper,
                        source.source,
                        &handoff.slot_sites,
                        anchor,
                        read_only,
                    ) == Some(1)
                {
                    context.insert(source.source, RuntimeSlotSourceCapture::InlineOrderedSource);
                    continue;
                }
                let can_replay_splice = matches!(
                    body.as_ref(),
                    OwnedRuntimeTemplateNode::OrderedExpression { .. }
                ) && can_delay_splice
                    && last_effectful_source.is_none_or(|last| last <= position);
                if can_replay_splice {
                    context.insert(
                        source.source,
                        RuntimeSlotSourceCapture::OrderedOperand(None),
                    );
                    continue;
                }
                // A capture is temporary, independent of the wrapper's fixed output proof.
                let element_type = self.lower_type_id(*element_type)?;
                let scratch_type = self.type_environment.intern_collection(element_type, None);
                let accumulator =
                    self.initialize_ordered_accumulator(scratch_type, None, span_ref)?;
                let emitted_output = if owned_runtime_template_node_guarantees_output(
                    body,
                    anchor,
                    &self.module_const_values,
                    self.string_table,
                    Some(&handoff.slot_sites),
                ) {
                    None
                } else {
                    Some(self.initialize_runtime_template_emitted_flag(span_ref)?)
                };
                context.insert(
                    source.source,
                    RuntimeSlotSourceCapture::Accumulator(RuntimeSlotSourceLocals {
                        accumulator,
                        emitted_output,
                    }),
                );
                continue;
            }
            let guarantees_output = owned_runtime_template_node_guarantees_output(
                &source.render_root,
                anchor,
                &self.module_const_values,
                self.string_table,
                None,
            );
            let accumulator = self.initialize_runtime_template_accumulator(span_ref)?;
            let emitted_output = if guarantees_output {
                None
            } else {
                Some(self.initialize_runtime_template_emitted_flag(span_ref)?)
            };
            context.insert(
                source.source,
                RuntimeSlotSourceCapture::Accumulator(RuntimeSlotSourceLocals {
                    accumulator,
                    emitted_output,
                }),
            );
        }

        Ok(context)
    }

    fn append_runtime_slot_contributions(
        &mut self,
        handoff: &OwnedRuntimeSlotApplicationHandoff,
        source_accumulators: &RuntimeSlotSourceAccumulatorContext,
        anchor: ExpressionView<'_>,
        aggregate_local: Option<LocalId>,
        head_source_count: usize,
        span_ref: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        for source in &handoff.contribution_sources[head_source_count..] {
            if matches!(
                source_accumulators.for_source(source.source),
                Some(RuntimeSlotSourceCapture::NoOutput)
            ) {
                continue;
            }
            let source_locals = require_slot_source_locals(source_accumulators, source)?;
            self.append_runtime_slot_contribution_content(
                source,
                source_locals,
                RuntimeTemplateAppendContext::new(source_locals.accumulator, anchor)
                    .with_runtime_slot_sites(source_accumulators, handoff, None),
                aggregate_local,
                span_ref,
            )?;
            if self.block_has_explicit_terminator(self.current_block_id_or_error()?)? {
                break;
            }
        }

        Ok(())
    }

    fn append_runtime_slot_contribution_content(
        &mut self,
        source: &OwnedRuntimeSlotContributionSource,
        source_locals: RuntimeSlotSourceLocals,
        append_context: RuntimeTemplateAppendContext<'_>,
        aggregate_local: Option<LocalId>,
        span_ref: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let append_context = match source_locals.emitted_output {
            Some(emitted_output) => append_context.with_emitted_output(emitted_output),
            None => append_context,
        };
        if let OwnedRuntimeTemplateNode::Ordered {
            element_type, body, ..
        } = &source.render_root
        {
            return self.append_ordered_slot_body(body, *element_type, append_context);
        }

        self.append_owned_runtime_template_node_to_accumulator(
            &source.render_root,
            append_context,
            aggregate_local,
            span_ref,
        )?;

        Ok(())
    }

    fn append_runtime_slot_wrapper(
        &mut self,
        handoff: &OwnedRuntimeSlotApplicationHandoff,
        append_context: RuntimeTemplateAppendContext<'_>,
        source_accumulators: &RuntimeSlotSourceAccumulatorContext,
        span_ref: &Option<SourceSpan>,
    ) -> Result<RuntimeTemplateEmission, HirConstructionFailure> {
        let wrapper_context = append_context
            .with_runtime_slot_sites(source_accumulators, handoff, Some(&append_context))
            .rejecting_unresolved_slots();
        if let OwnedRuntimeTemplateNode::Ordered {
            element_type, body, ..
        } = &handoff.wrapper
        {
            self.append_ordered_slot_body(body, *element_type, wrapper_context)?;
            return Ok(RuntimeTemplateEmission::Output);
        }
        let emission = self.append_owned_runtime_template_node_to_accumulator(
            &handoff.wrapper,
            wrapper_context,
            None,
            span_ref,
        )?;

        if append_context.emitted_output().is_some() && emission == RuntimeTemplateEmission::Output
        {
            return Ok(RuntimeTemplateEmission::NoOutput);
        }

        Ok(emission)
    }
}

fn require_slot_source_locals(
    accumulators: &RuntimeSlotSourceAccumulatorContext,
    source: &OwnedRuntimeSlotContributionSource,
) -> Result<RuntimeSlotSourceLocals, HirConstructionFailure> {
    accumulators
        .accumulator_for_source(source.source)
        .ok_or_else(invalid_slot_source)
}

fn invalid_slot_source() -> HirConstructionFailure {
    InfrastructureFailure::hir_transformation(
        "Runtime slot contribution referenced a source with no allocated capture.",
    )
    .into()
}

// Membership can be spliced during replay only if no later authored code can
// change it. Otherwise capture the membership eagerly, not the whole referent.
fn ordered_source_has_no_effects(
    node: &OwnedRuntimeTemplateNode,
    anchor: ExpressionView<'_>,
) -> bool {
    match node {
        OwnedRuntimeTemplateNode::Sequence { children, .. } => children
            .iter()
            .all(|child| ordered_source_has_no_effects(child, anchor)),
        OwnedRuntimeTemplateNode::Ordered { body, .. }
        | OwnedRuntimeTemplateNode::OrderedChild { child: body, .. } => {
            ordered_source_has_no_effects(body, anchor)
        }
        OwnedRuntimeTemplateNode::Conditional { selector, body, .. } => {
            anchor
                .bind(selector.condition_expression())
                .is_ok_and(ordered_operand_has_no_effects)
                && ordered_source_has_no_effects(body, anchor)
        }
        OwnedRuntimeTemplateNode::ConditionalWrapper { child, wrapper, .. } => {
            ordered_source_has_no_effects(child, anchor)
                && ordered_source_has_no_effects(wrapper, anchor)
        }
        OwnedRuntimeTemplateNode::ChildTemplate { template, .. } => {
            matches!(&template.body, OwnedRuntimeTemplateBody::Render(node) if ordered_source_has_no_effects(node, anchor))
        }
        OwnedRuntimeTemplateNode::OrderedExpression { expression, .. } => anchor
            .bind(*expression)
            .is_ok_and(ordered_operand_has_no_effects),
        OwnedRuntimeTemplateNode::RuntimeSlotSite { .. }
        | OwnedRuntimeTemplateNode::RuntimeSlotContributionSource { .. }
        | OwnedRuntimeTemplateNode::OrderedConstant { .. }
        | OwnedRuntimeTemplateNode::Slot { .. }
        | OwnedRuntimeTemplateNode::Provenance(_)
        | OwnedRuntimeTemplateNode::AggregateOutput => true,
        _ => false,
    }
}

fn ordered_operand_has_no_effects(expression: ExpressionView<'_>) -> bool {
    match expression.operation() {
        ExpressionOperationView::Constant(_) | ExpressionOperationView::Reference(_) => true,
        ExpressionOperationView::Collection(items) => {
            items.iter().all(ordered_operand_has_no_effects)
        }
        _ => false,
    }
}

fn unconditional_source_occurrences(
    node: &OwnedRuntimeTemplateNode,
    sought: RuntimeSlotContributionSourceId,
    sites: &[OwnedRuntimeSlotSite],
    anchor: ExpressionView<'_>,
    allow_reads: bool,
) -> Option<usize> {
    let count = |child| unconditional_source_occurrences(child, sought, sites, anchor, allow_reads);
    match node {
        OwnedRuntimeTemplateNode::Sequence { children, .. } => children
            .iter()
            .try_fold(0, |total, child| Some(total + count(child)?)),
        OwnedRuntimeTemplateNode::Ordered { body, .. }
        | OwnedRuntimeTemplateNode::OrderedChild { child: body, .. } => count(body),
        OwnedRuntimeTemplateNode::ChildTemplate { template, .. } => {
            let OwnedRuntimeTemplateBody::Render(node) = &template.body else {
                return None;
            };
            count(node)
        }
        OwnedRuntimeTemplateNode::Conditional { selector, body, .. } => (allow_reads
            && anchor
                .bind(selector.condition_expression())
                .is_ok_and(ordered_operand_has_no_effects)
            && count(body)? == 0)
            .then_some(0),
        OwnedRuntimeTemplateNode::ConditionalWrapper { child, wrapper, .. } => {
            (count(wrapper)? == 0).then_some(())?;
            count(child)
        }
        OwnedRuntimeTemplateNode::RuntimeSlotSite { site, .. } => {
            count(&sites.get(site.0)?.render_root)
        }
        OwnedRuntimeTemplateNode::RuntimeSlotContributionSource { source, .. } => {
            Some(usize::from(*source == sought))
        }
        OwnedRuntimeTemplateNode::OrderedExpression { expression, .. } if !allow_reads => anchor
            .bind(*expression)
            .is_ok_and(|value| matches!(value.operation(), ExpressionOperationView::Constant(_)))
            .then_some(0),
        leaf => ordered_source_has_no_effects(leaf, anchor).then_some(0),
    }
}

pub(super) fn owned_runtime_template_node_guarantees_output(
    node: &OwnedRuntimeTemplateNode,
    anchor: ExpressionView<'_>,
    const_values: &ConstValueStore,
    string_table: &StringTable,
    slot_sites: Option<&[OwnedRuntimeSlotSite]>,
) -> bool {
    match node {
        OwnedRuntimeTemplateNode::Sequence { children, .. } => children.iter().any(|child| {
            owned_runtime_template_node_guarantees_output(
                child,
                anchor,
                const_values,
                string_table,
                slot_sites,
            )
        }),

        OwnedRuntimeTemplateNode::Text { text, .. } => match text {
            OwnedFoldedString::Text(text) => !text.trim().is_empty(),
            OwnedFoldedString::Pieces(pieces) => pieces.iter().any(|piece| match piece {
                OwnedFoldedStringPiece::Text(text) => !text.trim().is_empty(),
                OwnedFoldedStringPiece::Resource(_) | OwnedFoldedStringPiece::SiteRoot => true,
            }),
        },

        OwnedRuntimeTemplateNode::ConstantText { .. } => true,

        OwnedRuntimeTemplateNode::AggregateOutput => true,

        OwnedRuntimeTemplateNode::DynamicExpression { expression, .. } => {
            // Store construction validates every handoff leaf before this read-only query.
            let expression = anchor
                .bind(*expression)
                .expect("validated runtime handoff leaf");
            dynamic_expression_guarantees_output(expression, const_values, string_table, slot_sites)
        }

        OwnedRuntimeTemplateNode::ChildTemplate { template, .. } => {
            runtime_template_handoff_guarantees_output(
                template,
                anchor,
                const_values,
                string_table,
                slot_sites,
            )
        }

        OwnedRuntimeTemplateNode::OrderedExpression { .. }
        | OwnedRuntimeTemplateNode::OrderedConstant { .. }
        | OwnedRuntimeTemplateNode::OrderedChild {
            role: OrderedContributionRole::StoreOne,
            ..
        } => true,

        OwnedRuntimeTemplateNode::Ordered { body, .. }
        | OwnedRuntimeTemplateNode::OrderedChild { child: body, .. } => {
            owned_runtime_template_node_guarantees_output(
                body,
                anchor,
                const_values,
                string_table,
                slot_sites,
            )
        }

        OwnedRuntimeTemplateNode::ConditionalWrapper { child, wrapper, .. }
            if is_ordered_render(child) =>
        {
            owned_runtime_template_node_guarantees_output(
                child,
                anchor,
                const_values,
                string_table,
                slot_sites,
            ) && owned_runtime_template_node_guarantees_output(
                wrapper,
                anchor,
                const_values,
                string_table,
                slot_sites,
            )
        }

        // Runtime template control flow can structurally produce no output
        // after HIR evaluates its condition or iterable. Even when the body
        // shape is otherwise const-renderable, the slot wrapper must stay
        // guarded by the emitted-output flag.
        OwnedRuntimeTemplateNode::Provenance(_)
        | OwnedRuntimeTemplateNode::Conditional { .. }
        | OwnedRuntimeTemplateNode::Loop { .. }
        | OwnedRuntimeTemplateNode::LoopHead(_)
        | OwnedRuntimeTemplateNode::LoopHeadReceiver
        | OwnedRuntimeTemplateNode::FixedText { .. }
        | OwnedRuntimeTemplateNode::ConditionalWrapper { .. } => false,

        // A slot site answers for its resolved render root, not for the slot
        // mechanism. An occurrence that still carries its own constant default
        // guarantees that fallback output even when every routed contribution is
        // conditional and currently empty. A site whose root is a contribution
        // marker or conditional wrapper keeps the no-output guarantee false.
        OwnedRuntimeTemplateNode::RuntimeSlotSite { site, .. } => slot_sites
            .and_then(|sites| sites.get(site.0))
            .filter(|stored| stored.site == *site)
            .is_some_and(|stored| {
                owned_runtime_template_node_guarantees_output(
                    &stored.render_root,
                    anchor,
                    const_values,
                    string_table,
                    slot_sites,
                )
            }),

        OwnedRuntimeTemplateNode::RuntimeSlotContributionSource { .. }
        | OwnedRuntimeTemplateNode::Slot { .. } => false,
    }
}

fn dynamic_expression_guarantees_output(
    expression: ExpressionView<'_>,
    const_values: &ConstValueStore,
    string_table: &StringTable,
    slot_sites: Option<&[OwnedRuntimeSlotSite]>,
) -> bool {
    match expression.operation() {
        ExpressionOperationView::Template(_) => false,
        ExpressionOperationView::RuntimeTemplate(handoff) => {
            runtime_template_handoff_guarantees_output(
                handoff,
                expression,
                const_values,
                string_table,
                slot_sites,
            )
        }
        ExpressionOperationView::RuntimeSlotApplication(handoff) => {
            owned_runtime_template_node_guarantees_output(
                &handoff.wrapper,
                expression,
                const_values,
                string_table,
                Some(handoff.slot_sites.as_slice()),
            )
        }
        ExpressionOperationView::Coerce { value, .. } => {
            dynamic_expression_guarantees_output(value, const_values, string_table, slot_sites)
        }
        _ => true,
    }
}

fn runtime_template_handoff_guarantees_output(
    handoff: &OwnedRuntimeTemplateHandoff,
    anchor: ExpressionView<'_>,
    const_values: &ConstValueStore,
    string_table: &StringTable,
    slot_sites: Option<&[OwnedRuntimeSlotSite]>,
) -> bool {
    match &handoff.body {
        OwnedRuntimeTemplateBody::Render(node) => owned_runtime_template_node_guarantees_output(
            node,
            anchor,
            const_values,
            string_table,
            slot_sites,
        ),
        OwnedRuntimeTemplateBody::RuntimeSlotApplication(handoff) => {
            // A transparent ordered relay emits exactly when its sole source
            // does. Do not add a first-output branch at every forwarded edge.
            let root = if let OwnedRuntimeTemplateNode::Ordered { body, .. } = &handoff.wrapper
                && let OwnedRuntimeTemplateNode::RuntimeSlotContributionSource { source, .. } =
                    sole_ordered_contribution(body)
                && let [input] = handoff.contribution_sources.as_slice()
                && input.source == *source
            {
                &input.render_root
            } else {
                &handoff.wrapper
            };
            owned_runtime_template_node_guarantees_output(
                root,
                anchor,
                const_values,
                string_table,
                Some(handoff.slot_sites.as_slice()),
            )
        }
    }
}

#[cfg(test)]
#[path = "tests/slot_application_tests.rs"]
mod slot_application_tests;
