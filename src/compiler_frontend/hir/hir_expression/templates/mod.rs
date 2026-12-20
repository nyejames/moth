//! Runtime-template lowering entry points for HIR expression construction.
//!
//! WHAT: routes finalized AST runtime templates through the inline accumulator path.
//! WHY: AST owns template composition, foldability, and runtime handoff preparation. HIR only
//! lowers the owned runtime surface that remains after those decisions are complete.
//!
//! Submodule map:
//! - `append_context`: shared append target and runtime slot source/site context.
//! - `render`: dispatches owned render roots to the appropriate accumulator.
//! - `render_append`: text appending, string coercion and shared template control flow.
//! - `ordered`: constructs ordinary `[T]` values in authored order.
//! - `pattern_capture`: template pattern selection and capture lowering.
//! - `aggregate`: shared aggregate wrapping after a loop or child emitted output.
//! - `slot_application`: AST-planned runtime slots lowered through slot accumulators.

use crate::compiler_frontend::ast::expressions::expression_store::ExpressionView;
use crate::compiler_frontend::ast::templates::{
    OwnedRuntimeTemplateBody, OwnedRuntimeTemplateHandoff,
};
use crate::compiler_frontend::hir::expression_store::HirConstructionFailure;
use crate::compiler_frontend::hir::hir_builder::HirBuilder;
use crate::compiler_frontend::source::SourceSpan;

use super::LoweredExpression;

mod aggregate;
mod append_context;
mod ordered;
mod pattern_capture;
mod render;
mod render_append;
mod slot_application;

impl<'a> HirBuilder<'a> {
    // WHAT: Dispatches a runtime template that has already been materialized
    // into the neutral AST-owned handoff shape.
    // WHY: runtime templates cross the AST/HIR boundary as owned TIR-derived
    // handoff payloads after AST finalization replaces raw template expressions.
    pub(crate) fn lower_runtime_template_expression_from_owned_handoff(
        &mut self,
        handoff: &OwnedRuntimeTemplateHandoff,
        anchor: ExpressionView<'_>,
        span_ref: &Option<SourceSpan>,
    ) -> Result<LoweredExpression, HirConstructionFailure> {
        match &handoff.body {
            OwnedRuntimeTemplateBody::RuntimeSlotApplication(handoff) => {
                self.lower_runtime_slot_application_template_expression(handoff, anchor, span_ref)
            }

            OwnedRuntimeTemplateBody::Render(node) => {
                self.lower_runtime_template_render_expression(node, anchor, None, span_ref)
            }
        }
    }
}
