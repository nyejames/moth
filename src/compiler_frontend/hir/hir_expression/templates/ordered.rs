//! Lowers ordered construction with ordinary HIR operations and proven fixed append.

use crate::compiler_frontend::ast::expressions::expression_store::ExpressionView;
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::{
    OwnedRuntimeTemplateBody, OwnedRuntimeTemplateNode,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::datatypes::ids::{TypeId, builtin_type_ids};
use crate::compiler_frontend::external_packages::ExternalFunctionId;
use crate::compiler_frontend::folded_value::OwnedFoldedString;
use crate::compiler_frontend::hir::expression_store::{HirConstructionFailure, HirValueRange};
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::hir_builder::HirBuilder;
use crate::compiler_frontend::hir::hir_expression::LoweredExpression;
use crate::compiler_frontend::hir::hir_side_table::HirLocalOriginKind;
use crate::compiler_frontend::hir::hir_statement::loop_lowering::LoopBodyEmitter;
use crate::compiler_frontend::hir::ids::{HirValueId, LocalId};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{HirStatement, HirStatementKind, HirWriteTarget};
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
        capacity_bound: Option<usize>,
        body: &OwnedRuntimeTemplateNode,
        anchor: ExpressionView<'_>,
        span: &Option<SourceSpan>,
    ) -> Result<LoweredExpression, HirConstructionFailure> {
        let collection_type = self.lower_type_id(collection_type)?;
        let element_type = self.lower_type_id(element_type)?;
        if let Some(bound) = capacity_bound
            && let Some(exact) =
                self.lower_exact_fixed_construction(body, anchor, collection_type, bound, span)?
        {
            return Ok(exact);
        }
        let local = self.initialize_ordered_accumulator(collection_type, capacity_bound, span)?;
        let accumulator = OrderedAccumulator {
            local,
            collection_type,
            element_type,
        };
        self.append_ordered_template_node(body, accumulator, anchor)?;

        // Publish only on success. Copying here would duplicate stored referents.
        let value = self.finish_ordered_accumulator(local, collection_type, span)?;
        Ok(LoweredExpression {
            prelude: Vec::new(),
            value,
        })
    }

    pub(super) fn initialize_ordered_accumulator(
        &mut self,
        collection_type: TypeId,
        capacity_bound: Option<usize>,
        span: &Option<SourceSpan>,
    ) -> Result<LocalId, HirConstructionFailure> {
        let local = match capacity_bound {
            Some(upper_bound) => self.allocate_compiler_local(
                collection_type,
                None,
                HirLocalOriginKind::CompilerFixedConstruction { upper_bound },
                true,
                None,
                None,
            )?,
            None => self.allocate_temp_local(collection_type, None)?,
        };
        let region = self.current_region_or_error()?;
        let empty =
            if collection_type == crate::compiler_frontend::datatypes::builtin_type_ids::STRING {
                HirExpressionKind::StringLiteral(String::new())
            } else {
                HirExpressionKind::Collection(HirValueRange::empty())
            };
        let value =
            self.make_expression(span, empty, collection_type, ValueKind::RValue, region)?;
        self.emit_statement_kind(
            HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(local),
                value,
            },
            span,
        )?;
        Ok(local)
    }

    pub(super) fn finish_ordered_accumulator(
        &mut self,
        accumulator: LocalId,
        collection_type: TypeId,
        span: &Option<SourceSpan>,
    ) -> Result<HirValueId, HirConstructionFailure> {
        let region = self.current_region_or_error()?;
        let value = self.make_local_load_expression(accumulator, collection_type, span, region)?;
        if self
            .type_environment
            .collection_fixed_capacity(collection_type)
            .is_none()
        {
            return Ok(value);
        }
        // Publish fresh membership once. The construction local is inaccessible afterwards.
        let result = self.allocate_temp_local(collection_type, None)?;
        self.emit_statement_kind(
            HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(result),
                value,
            },
            span,
        )?;
        self.make_local_load_expression(result, collection_type, span, region)
    }

    pub(super) fn lower_exact_fixed_construction(
        &mut self,
        body: &OwnedRuntimeTemplateNode,
        anchor: ExpressionView<'_>,
        collection_type: TypeId,
        count: usize,
        span: &Option<SourceSpan>,
    ) -> Result<Option<LoweredExpression>, HirConstructionFailure> {
        if !is_direct_member_sequence(body, anchor)? {
            return Ok(None);
        }
        let mut items = Vec::with_capacity(count);
        let mut prelude = Vec::new();
        self.lower_direct_member_sequence(body, anchor, &mut items, &mut prelude, span)?;
        let items = self.module.expressions.append_values(&items, *span)?;
        let region = self.current_region_or_error()?;
        let value = self.make_expression(
            span,
            HirExpressionKind::Collection(items),
            collection_type,
            ValueKind::RValue,
            region,
        )?;
        Ok(Some(LoweredExpression { prelude, value }))
    }

    fn lower_direct_member_sequence(
        &mut self,
        node: &OwnedRuntimeTemplateNode,
        anchor: ExpressionView<'_>,
        items: &mut Vec<HirValueId>,
        prelude: &mut Vec<HirStatement>,
        span: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        match node {
            OwnedRuntimeTemplateNode::Sequence { children, .. } => {
                for child in children {
                    self.lower_direct_member_sequence(child, anchor, items, prelude, span)?;
                }
            }
            OwnedRuntimeTemplateNode::ChildTemplate { template, .. }
                if let OwnedRuntimeTemplateBody::Render(child) = &template.body =>
            {
                self.lower_direct_member_sequence(child, anchor, items, prelude, span)?;
            }
            OwnedRuntimeTemplateNode::Provenance(provenance) => {
                self.accumulate_block_provenance(provenance);
            }
            OwnedRuntimeTemplateNode::OrderedExpression { expression, .. }
            | OwnedRuntimeTemplateNode::DynamicExpression { expression, .. } => {
                let operand = anchor.bind(*expression)?;
                let value = self.lower_child_expression_for_parent(prelude, operand)?;
                let value = self.read_operand_value(value)?;
                let (_, staged) = self.stage_operand_value(prelude, value, operand.span())?;
                items.push(staged);
            }
            OwnedRuntimeTemplateNode::OrderedChild {
                child,
                role: OrderedContributionRole::StoreOne,
                span,
            } => {
                // A row is one member even when its own construction needs a loop.
                // Flush earlier members before lowering the child, which can emit CFG.
                self.flush_expression_prelude(prelude)?;
                let mut lowered = self.lower_ordered_child(child, anchor, span)?;
                prelude.append(&mut lowered.prelude);
                let (_, staged) = self.stage_operand_value(prelude, lowered.value, *span)?;
                items.push(staged);
            }
            OwnedRuntimeTemplateNode::Text {
                text: OwnedFoldedString::Text(text),
            }
            | OwnedRuntimeTemplateNode::ConstantText {
                text: OwnedFoldedString::Text(text),
            } => {
                let region = self.current_region_or_error()?;
                for scalar in text.chars() {
                    items.push(self.make_expression(
                        span,
                        HirExpressionKind::Char(scalar),
                        builtin_type_ids::CHAR,
                        ValueKind::Const,
                        region,
                    )?);
                }
            }
            _ => return Err(invalid_ordered_node()),
        }
        Ok(())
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
                let mut lowered = self.lower_ordered_child(child, anchor, span)?;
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

    fn lower_ordered_child(
        &mut self,
        child: &OwnedRuntimeTemplateNode,
        anchor: ExpressionView<'_>,
        span: &Option<SourceSpan>,
    ) -> Result<LoweredExpression, HirConstructionFailure> {
        match child {
            OwnedRuntimeTemplateNode::ChildTemplate { template, .. } => {
                self.lower_runtime_template_expression_from_owned_handoff(template, anchor, span)
            }
            node => self.lower_runtime_template_render_expression(node, anchor, span),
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
            OrderedContributionRole::StoreOne => {
                self.emit_collection_append(accumulator.local, value, span)
            }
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
                    |builder, element| {
                        builder.emit_collection_append(accumulator.local, element, span)
                    },
                )
            }
        }
    }

    pub(super) fn emit_collection_append(
        &mut self,
        accumulator: LocalId,
        element: HirValueId,
        span: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let region = self.current_region_or_error()?;
        let receiver = self.make_expression(
            span,
            HirExpressionKind::Load(HirPlace::local(accumulator)),
            self.local_type_id_or_error(accumulator)?,
            ValueKind::Place,
            region,
        )?;
        let operation = if matches!(
            self.side_table.local_origin_kind(accumulator),
            Some(HirLocalOriginKind::CompilerFixedConstruction { .. }),
        ) {
            ExternalFunctionId::CollectionAppendProven
        } else {
            ExternalFunctionId::CollectionPushGrowable
        };
        let args = self
            .module
            .expressions
            .append_values(&[receiver, element], *span)?;
        self.emit_generated_collection_call(operation, args, Vec::new(), *span, *span)
    }
}

fn invalid_ordered_node() -> HirConstructionFailure {
    InfrastructureFailure::hir_transformation(
        "A text render operation reached the ordered construction accumulator.",
    )
    .into()
}

fn is_direct_member_sequence(
    node: &OwnedRuntimeTemplateNode,
    anchor: ExpressionView<'_>,
) -> Result<bool, HirConstructionFailure> {
    Ok(match node {
        OwnedRuntimeTemplateNode::Sequence { children, .. } => {
            for child in children {
                if !is_direct_member_sequence(child, anchor)? {
                    return Ok(false);
                }
            }
            true
        }
        OwnedRuntimeTemplateNode::OrderedExpression {
            role: OrderedContributionRole::StoreOne,
            ..
        }
        | OwnedRuntimeTemplateNode::OrderedChild {
            role: OrderedContributionRole::StoreOne,
            ..
        }
        | OwnedRuntimeTemplateNode::Text {
            text: OwnedFoldedString::Text(_),
        }
        | OwnedRuntimeTemplateNode::ConstantText {
            text: OwnedFoldedString::Text(_),
        }
        | OwnedRuntimeTemplateNode::Provenance(_) => true,
        OwnedRuntimeTemplateNode::DynamicExpression { expression, .. } => {
            anchor.bind(*expression)?.value_type_id()? == builtin_type_ids::CHAR
        }
        OwnedRuntimeTemplateNode::ChildTemplate { template, .. }
            if let OwnedRuntimeTemplateBody::Render(child) = &template.body =>
        {
            is_direct_member_sequence(child, anchor)?
        }
        _ => false,
    })
}
