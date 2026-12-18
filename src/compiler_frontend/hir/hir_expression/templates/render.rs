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
        parent: Option<RuntimeTemplateAppendContext<'_>>,
        span_ref: &Option<SourceSpan>,
    ) -> Result<LoweredExpression, HirConstructionFailure> {
        if let OwnedRuntimeTemplateNode::Ordered {
            collection_type,
            element_type,
            capacity_bound,
            body,
        } = node
        {
            let collection_type = self.lower_type_id(*collection_type)?;
            if let Some(bound) = capacity_bound
                && let Some(exact) = self.lower_exact_fixed_construction(
                    body,
                    anchor,
                    collection_type,
                    *bound,
                    parent,
                    span_ref,
                )?
            {
                return Ok(exact);
            }
            let bound = capacity_bound.or_else(|| {
                self.type_environment
                    .collection_fixed_capacity(collection_type)
            });
            let local = self.initialize_ordered_accumulator(collection_type, bound, span_ref)?;
            let context = parent.map_or_else(
                || RuntimeTemplateAppendContext::new(local, anchor),
                |context| context.with_target_accumulator(local),
            );
            self.append_ordered_slot_body(body, *element_type, context)?;
            return Ok(LoweredExpression {
                prelude: Vec::new(),
                value: self.finish_ordered_accumulator(local, collection_type, span_ref)?,
            });
        }

        if let OwnedRuntimeTemplateNode::FixedText {
            collection_type,
            capacity_bound,
            body,
            ..
        } = node
        {
            let collection_type = self.lower_type_id(*collection_type)?;
            if let Some(exact) = self.lower_exact_fixed_construction(
                body,
                anchor,
                collection_type,
                capacity_bound.unwrap_or_default(),
                parent,
                span_ref,
            )? {
                return Ok(exact);
            }
            let upper_bound = capacity_bound
                .or_else(|| self.type_environment.collection_fixed_capacity(collection_type))
                .ok_or_else(|| {
                    crate::compiler_frontend::compiler_errors::InfrastructureFailure::hir_transformation(
                        "Fixed text handoff is missing its declared collection capacity.",
                    )
                })?;
            let accumulator =
                self.initialize_ordered_accumulator(collection_type, Some(upper_bound), span_ref)?;
            self.append_owned_runtime_template_node_to_accumulator(
                body,
                parent.map_or_else(
                    || RuntimeTemplateAppendContext::new(accumulator, anchor),
                    |context| context.with_target_accumulator(accumulator),
                ),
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
            parent.map_or_else(
                || RuntimeTemplateAppendContext::new(accumulator, anchor),
                |context| context.with_target_accumulator(accumulator),
            ),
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
