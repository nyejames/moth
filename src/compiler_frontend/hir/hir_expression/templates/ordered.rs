//! Lowers an ordered template as ordinary growable collection construction.

use crate::compiler_frontend::ast::expressions::expression_store::ExpressionView;
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::{
    OwnedRuntimeTemplateBody, OwnedRuntimeTemplateNode,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::external_packages::{CallTarget, ExternalFunctionId};
use crate::compiler_frontend::hir::expression_store::{HirConstructionFailure, HirValueRange};
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::hir_builder::HirBuilder;
use crate::compiler_frontend::hir::hir_expression::LoweredExpression;
use crate::compiler_frontend::hir::hir_statement::loop_lowering::LoopBodyEmitter;
use crate::compiler_frontend::hir::ids::{HirValueId, LocalId};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{HirStatementKind, HirWriteTarget};
use crate::compiler_frontend::source::SourceSpan;

#[derive(Clone, Copy)]
struct OrderedAccumulator {
    local: LocalId,
    collection_type: TypeId,
    element_type: TypeId,
}

impl HirBuilder<'_> {
    pub(super) fn lower_ordered_template_expression(
        &mut self,
        collection_type: TypeId,
        element_type: TypeId,
        body: &OwnedRuntimeTemplateNode,
        anchor: ExpressionView<'_>,
        span: &Option<SourceSpan>,
    ) -> Result<LoweredExpression, HirConstructionFailure> {
        let collection_type = self.lower_type_id(collection_type)?;
        let element_type = self.lower_type_id(element_type)?;
        let local = self.allocate_temp_local(collection_type, None)?;
        let region = self.current_region_or_error()?;
        let empty_kind =
            if collection_type == crate::compiler_frontend::datatypes::builtin_type_ids::STRING {
                HirExpressionKind::StringLiteral(String::new())
            } else {
                HirExpressionKind::Collection(HirValueRange::empty())
            };
        let empty =
            self.make_expression(span, empty_kind, collection_type, ValueKind::RValue, region)?;
        self.emit_statement_kind(
            HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(local),
                value: empty,
            },
            span,
        )?;

        let accumulator = OrderedAccumulator {
            local,
            collection_type,
            element_type,
        };
        self.append_ordered_template_node(body, accumulator, anchor)?;

        // Publish only on success. Copying here would duplicate stored referents.
        let region = self.current_region_or_error()?;
        let value = self.make_local_load_expression(local, collection_type, span, region)?;
        Ok(LoweredExpression {
            prelude: Vec::new(),
            value,
        })
    }

    fn append_ordered_template_node(
        &mut self,
        node: &OwnedRuntimeTemplateNode,
        accumulator: OrderedAccumulator,
        anchor: ExpressionView<'_>,
    ) -> Result<(), HirConstructionFailure> {
        match node {
            OwnedRuntimeTemplateNode::Sequence { children, .. } => {
                for child in children {
                    self.append_ordered_template_node(child, accumulator, anchor)?;
                    let current = self.current_block_id_or_error()?;
                    if self.block_has_explicit_terminator(current)? {
                        break;
                    }
                }
                Ok(())
            }
            OwnedRuntimeTemplateNode::Provenance(provenance) => {
                self.accumulate_block_provenance(provenance);
                Ok(())
            }
            OwnedRuntimeTemplateNode::OrderedExpression {
                expression,
                role,
                span,
            } => {
                let value =
                    self.lower_expression_value_to_current_block(anchor.bind(*expression)?)?;
                self.append_ordered_contribution(value, *role, accumulator, span)
            }
            OwnedRuntimeTemplateNode::OrderedChild { child, role, span } => {
                let mut lowered = match child.as_ref() {
                    OwnedRuntimeTemplateNode::ChildTemplate { template, .. } => self
                        .lower_runtime_template_expression_from_owned_handoff(
                            template, anchor, span,
                        )?,
                    node => self.lower_runtime_template_render_expression(node, anchor, span)?,
                };
                self.flush_expression_prelude(&mut lowered.prelude)?;
                self.append_ordered_contribution(lowered.value, *role, accumulator, span)
            }
            OwnedRuntimeTemplateNode::ChildTemplate { template, .. } => {
                // Only structural controls are roleless; independent children are values.
                let OwnedRuntimeTemplateBody::Render(OwnedRuntimeTemplateNode::Ordered {
                    body,
                    ..
                }) = &template.body
                else {
                    return Err(invalid_ordered_node());
                };
                self.append_ordered_template_node(body, accumulator, anchor)
            }
            OwnedRuntimeTemplateNode::Conditional {
                selector,
                body,
                span,
            } => self.lower_template_conditional(selector, anchor, span, |builder| {
                builder.append_ordered_template_node(body, accumulator, anchor)
            }),
            OwnedRuntimeTemplateNode::Loop {
                header,
                body,
                aggregate_wrapper: None,
                span,
            } => self.lower_template_loop(
                header,
                anchor,
                span,
                LoopBodyEmitter::repeating(|builder: &mut HirBuilder<'_>| {
                    builder.append_ordered_template_node(body, accumulator, anchor)
                }),
            ),
            _ => Err(invalid_ordered_node()),
        }
    }

    fn append_ordered_contribution(
        &mut self,
        value: HirValueId,
        role: OrderedContributionRole,
        accumulator: OrderedAccumulator,
        span: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        match role {
            OrderedContributionRole::StoreOne => self.emit_ordered_push(accumulator, value, span),
            OrderedContributionRole::SpliceElements => {
                let source_type = self.module.expressions.expression(value).ty;
                if source_type == crate::compiler_frontend::datatypes::builtin_type_ids::STRING
                    && accumulator.collection_type == source_type
                {
                    return self.append_template_chunk_to_accumulator(
                        value,
                        accumulator.local,
                        span,
                    );
                }
                self.lower_collection_splice_with_element_emitter(
                    value,
                    source_type,
                    accumulator.element_type,
                    span,
                    |builder, element| builder.emit_ordered_push(accumulator, element, span),
                )
            }
        }
    }

    fn emit_ordered_push(
        &mut self,
        accumulator: OrderedAccumulator,
        element: HirValueId,
        span: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let region = self.current_region_or_error()?;
        let receiver = self.make_expression(
            span,
            HirExpressionKind::Load(HirPlace::local(accumulator.local)),
            accumulator.collection_type,
            ValueKind::Place,
            region,
        )?;
        let mut push = self.lower_call_results_from_values(
            CallTarget::External(ExternalFunctionId::CollectionPushGrowable),
            &[receiver, element],
            Vec::new(),
            None,
            &[],
            span,
        )?;
        self.flush_expression_prelude(&mut push.prelude)
    }
}

fn invalid_ordered_node() -> HirConstructionFailure {
    InfrastructureFailure::hir_transformation(
        "A text render operation reached the ordered construction accumulator.",
    )
    .into()
}
