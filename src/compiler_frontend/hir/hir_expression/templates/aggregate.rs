//! Runtime template aggregate lowering.
//!
//! WHAT: appends aggregate wrapper output only when the source accumulator structurally emitted
//! output.
//! WHY: loop heads and conditional child wrappers both apply around aggregate output once, while
//! skipped branches and zero-output loops preserve structural no-output semantics. Conditional
//! child wrappers consume a TIR-derived owned wrapper node; the shared emitted-guard
//! infrastructure below is reused by both paths.

use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::hir::expression_store::HirConstructionFailure;
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::hir_builder::HirBuilder;
use crate::compiler_frontend::hir::ids::LocalId;
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::HirWriteTarget;
use crate::compiler_frontend::hir::terminators::HirTerminator;
use crate::compiler_frontend::source::SourceSpan;

use super::append_context::RuntimeTemplateAppendContext;

pub(super) struct RuntimeTemplateAggregateAppend<'context> {
    pub(super) aggregate: LocalId,
    pub(super) emitted_output: LocalId,
    pub(super) append_context: RuntimeTemplateAppendContext<'context>,
}

impl<'a> HirBuilder<'a> {
    pub(super) fn append_runtime_template_aggregate_when_emitted(
        &mut self,
        append: RuntimeTemplateAggregateAppend,
        span_ref: &Option<SourceSpan>,
        append_aggregate: impl FnOnce(
            &mut Self,
            RuntimeTemplateAggregateAppend,
            &Option<SourceSpan>,
        ) -> Result<(), HirConstructionFailure>,
    ) -> Result<(), HirConstructionFailure> {
        self.with_runtime_template_output_state(append.emitted_output, true, span_ref, |builder| {
            append_aggregate(builder, append, span_ref)
        })
    }

    pub(super) fn with_runtime_template_output_state(
        &mut self,
        flag: LocalId,
        emitted: bool,
        span_ref: &Option<SourceSpan>,
        append: impl FnOnce(&mut Self) -> Result<(), HirConstructionFailure>,
    ) -> Result<(), HirConstructionFailure> {
        let condition_block = self.current_block_id_or_error()?;
        let parent_region = self.current_region_or_error()?;
        let selected_region = self.create_child_region(parent_region);
        let skipped_region = self.create_child_region(parent_region);
        let selected_block = self.create_block(selected_region, span_ref, "template-gate-selected");
        let skipped_block = self.create_block(skipped_region, span_ref, "template-gate-skipped");
        let condition =
            self.make_local_load_expression(flag, builtin_type_ids::BOOL, span_ref, parent_region)?;
        let (then_block, else_block) = if emitted {
            (selected_block, skipped_block)
        } else {
            (skipped_block, selected_block)
        };

        self.emit_terminator(
            condition_block,
            HirTerminator::If {
                condition,
                then_block,
                else_block,
            },
            span_ref,
        )?;
        self.set_current_block(selected_block)?;
        append(self)?;

        let selected_tail = self.current_block_id_or_error()?;
        if self.block_has_explicit_terminator(selected_tail)? {
            self.set_current_block(skipped_block)?;
            return Ok(());
        }

        let merge_block = self.create_block(parent_region, span_ref, "template-gate-merge");
        self.emit_jump_to(
            selected_tail,
            merge_block,
            span_ref,
            "template-gate.selected.merge",
        )?;
        self.emit_jump_to(
            skipped_block,
            merge_block,
            span_ref,
            "template-gate.skipped.merge",
        )?;
        self.set_current_block(merge_block)?;
        Ok(())
    }

    pub(super) fn initialize_runtime_template_emitted_flag(
        &mut self,
        span_ref: &Option<SourceSpan>,
    ) -> Result<LocalId, HirConstructionFailure> {
        let flag = self.allocate_temp_local(builtin_type_ids::BOOL, None)?;
        let region = self.current_region_or_error()?;
        let false_value = self.make_expression(
            span_ref,
            HirExpressionKind::Bool(false),
            builtin_type_ids::BOOL,
            ValueKind::Const,
            region,
        )?;

        self.emit_statement_kind(
            crate::compiler_frontend::hir::statements::HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(flag),
                value: false_value,
            },
            span_ref,
        )?;

        Ok(flag)
    }

    pub(super) fn mark_runtime_template_output_emitted(
        &mut self,
        emitted_output: LocalId,
        span_ref: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let region = self.current_region_or_error()?;
        let true_value = self.make_expression(
            span_ref,
            HirExpressionKind::Bool(true),
            builtin_type_ids::BOOL,
            ValueKind::Const,
            region,
        )?;

        self.emit_statement_kind(
            crate::compiler_frontend::hir::statements::HirStatementKind::Write {
                target: HirWriteTarget::AssignPlace(HirPlace::local(emitted_output)),
                value: true_value,
            },
            span_ref,
        )
    }
}
