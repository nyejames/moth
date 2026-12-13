//! Runtime-template render lowering through the inline accumulator path.
//!
//! WHAT: appends every AST-owned render handoff node directly into the enclosing CFG.
//! WHY: control-flow nodes already preserve lazy evaluation while using the same string
//!      accumulator as ordinary template content.

use crate::compiler_frontend::ast::expressions::expression_store::ExpressionView;
use crate::compiler_frontend::ast::templates::OwnedRuntimeTemplateNode;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::hir::expression_store::HirConstructionFailure;
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::hir_builder::HirBuilder;
use crate::compiler_frontend::hir::hir_expression::LoweredExpression;
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::source::SourceSpan;

use super::append_context::RuntimeTemplateAppendContext;

impl<'a> HirBuilder<'a> {
    // WHAT: Lowers a render handoff by appending its AST-owned node inline.
    // WHY: one entry preserves the same accumulator semantics for ordinary content and lazy
    //      conditional or loop nodes.
    pub(super) fn lower_runtime_template_render_expression(
        &mut self,
        node: &OwnedRuntimeTemplateNode,
        anchor: ExpressionView<'_>,
        span_ref: &Option<SourceSpan>,
    ) -> Result<LoweredExpression, HirConstructionFailure> {
        if let OwnedRuntimeTemplateNode::Ordered {
            collection_type,
            element_type,
            capacity_bound,
            body,
        } = node
        {
            return self.lower_ordered_template_expression(
                *collection_type,
                *element_type,
                *capacity_bound,
                body,
                anchor,
                span_ref,
            );
        }

        if let OwnedRuntimeTemplateNode::FixedText {
            collection_type,
            capacity_bound,
            body,
        } = node
        {
            let collection_type = self.lower_type_id(*collection_type)?;
            if let Some(exact) = self.lower_exact_fixed_construction(
                body,
                anchor,
                collection_type,
                *capacity_bound,
                span_ref,
            )? {
                return Ok(exact);
            }
            let accumulator = self.initialize_ordered_accumulator(
                collection_type,
                Some(*capacity_bound),
                span_ref,
            )?;
            self.append_owned_runtime_template_node_to_accumulator(
                body,
                RuntimeTemplateAppendContext::new(accumulator, anchor),
                None,
                span_ref,
            )?;
            let value = self.finish_ordered_accumulator(accumulator, collection_type, span_ref)?;
            return Ok(LoweredExpression {
                prelude: Vec::new(),
                value,
            });
        }

        let accumulator = self.initialize_runtime_template_accumulator(span_ref)?;
        self.append_owned_runtime_template_node_to_accumulator(
            node,
            RuntimeTemplateAppendContext::new(accumulator, anchor),
            None,
            span_ref,
        )?;

        let region = self.current_region_or_error()?;
        let value = self.make_expression(
            span_ref,
            HirExpressionKind::Copy(HirPlace::local(accumulator)),
            builtin_type_ids::STRING,
            ValueKind::RValue,
            region,
        )?;

        Ok(LoweredExpression {
            prelude: vec![],
            value,
        })
    }
}
