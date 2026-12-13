//! Runtime slot application lowering.
//!
//! WHAT: consumes the finalized AST-owned handoff and lowers it with
//! ordinary string accumulators.
//! WHY: HIR should execute owned runtime slot-application metadata without
//! holding raw TIR IDs or rediscovering source-level `$slot` / `$in name: ...`
//! semantics.

use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::expressions::expression_store::{
    ExpressionOperationView, ExpressionView,
};
use crate::compiler_frontend::ast::templates::runtime_handoff::OwnedRuntimeLoopHeadReceiver;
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
    RuntimeLoopSlotCapture, RuntimeSlotSourceAccumulatorContext, RuntimeSlotSourceLocals,
    RuntimeTemplateAppendContext,
};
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
        let sources = self.initialize_runtime_slot_source_accumulators(
            handoff,
            append_context.anchor,
            span_ref,
        )?;
        self.append_runtime_slot_application_using_sources(
            handoff,
            append_context,
            aggregate_local,
            &sources,
            0,
            span_ref,
        )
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
                let source_locals = require_slot_source_locals(sources, source)?;
                self.append_runtime_slot_contribution_content(
                    source,
                    source_locals,
                    anchor,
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

        for source in &handoff.contribution_sources {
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
                RuntimeSlotSourceLocals {
                    accumulator,
                    emitted_output,
                },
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
            let source_locals = require_slot_source_locals(source_accumulators, source)?;
            self.append_runtime_slot_contribution_content(
                source,
                source_locals,
                anchor,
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
        anchor: ExpressionView<'_>,
        aggregate_local: Option<LocalId>,
        span_ref: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let append_context = match source_locals.emitted_output {
            Some(emitted_output) => {
                RuntimeTemplateAppendContext::new(source_locals.accumulator, anchor)
                    .with_emitted_output(emitted_output)
            }
            None => RuntimeTemplateAppendContext::new(source_locals.accumulator, anchor),
        };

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
            .with_runtime_slot_sites(source_accumulators, &handoff.slot_sites)
            .rejecting_unresolved_slots();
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
    accumulators.for_source(source.source).ok_or_else(|| {
        InfrastructureFailure::hir_transformation(
            "Runtime slot contribution referenced a source with no allocated accumulator.",
        )
        .into()
    })
}

fn owned_runtime_template_node_guarantees_output(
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

        // Runtime template control flow can structurally produce no output
        // after HIR evaluates its condition or iterable. Even when the body
        // shape is otherwise const-renderable, the slot wrapper must stay
        // guarded by the emitted-output flag.
        OwnedRuntimeTemplateNode::Provenance(_)
        | OwnedRuntimeTemplateNode::Conditional { .. }
        | OwnedRuntimeTemplateNode::Loop { .. }
        | OwnedRuntimeTemplateNode::LoopHead(_)
        | OwnedRuntimeTemplateNode::LoopHeadReceiver
        | OwnedRuntimeTemplateNode::Ordered { .. }
        | OwnedRuntimeTemplateNode::FixedText { .. }
        | OwnedRuntimeTemplateNode::OrderedExpression { .. }
        | OwnedRuntimeTemplateNode::OrderedChild { .. }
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
            owned_runtime_template_node_guarantees_output(
                &handoff.wrapper,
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
