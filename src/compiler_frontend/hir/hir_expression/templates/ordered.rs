//! Lowers ordered construction with ordinary HIR operations and proven fixed append.

use super::append_context::{
    OrderedSlotOperand, RuntimeSlotSourceCapture, RuntimeTemplateAppendContext,
};
use super::slot_application::owned_runtime_template_node_guarantees_output;
use crate::compiler_frontend::ast::expressions::expression_store::ExpressionView;
use crate::compiler_frontend::ast::templates::runtime_handoff::OrderedContributionRole;
use crate::compiler_frontend::ast::templates::template_control_flow::TemplateLoopHeader;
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
pub(super) struct OrderedAccumulator {
    local: LocalId,
    collection_type: TypeId,
    pub(super) element_type: TypeId,
}

impl HirBuilder<'_> {
    pub(super) fn stage_ordered_slot_operand(
        &mut self,
        body: &OwnedRuntimeTemplateNode,
        context: RuntimeTemplateAppendContext<'_>,
    ) -> Result<OrderedSlotOperand, HirConstructionFailure> {
        let anchor = context.anchor;
        let (mut value, role) = match body {
            OwnedRuntimeTemplateNode::OrderedExpression {
                expression, role, ..
            } => (
                self.lower_expression_value_to_current_block(anchor.bind(*expression)?)?,
                *role,
            ),
            OwnedRuntimeTemplateNode::OrderedConstant { value, span } => {
                let mut lowered = self.lower_const_store_expression(*value, span)?;
                self.flush_expression_prelude(&mut lowered.prelude)?;
                (lowered.value, OrderedContributionRole::SpliceElements)
            }
            OwnedRuntimeTemplateNode::OrderedChild {
                child,
                role,
                span,
                requires_output: false,
            } => {
                let mut lowered = self.lower_ordered_child(
                    child,
                    anchor,
                    Some(context.for_nested_value(context.target_accumulator)),
                    span,
                )?;
                self.flush_expression_prelude(&mut lowered.prelude)?;
                (lowered.value, *role)
            }
            _ => return Err(invalid_ordered_node()),
        };
        if role == OrderedContributionRole::SpliceElements
            && let HirExpressionKind::Collection(members) =
                self.module.expressions.expression(value).kind
        {
            // Fresh membership is already known. Capture its members in authored
            // order so replay neither allocates another collection nor reads them again.
            let members = if self
                .module
                .expressions
                .values(members)
                .iter()
                .any(|&member| self.ordered_slot_operand_needs_capture(member))
            {
                let span = self.module.expressions.expression(value).span;
                let mut members = self.module.expressions.values(members).to_vec();
                let mut prelude = Vec::new();
                for member in &mut members {
                    self.capture_ordered_slot_operand(&mut prelude, member)?;
                }
                self.flush_expression_prelude(&mut prelude)?;
                self.module.expressions.append_values(&members, span)?
            } else {
                members
            };
            return Ok(OrderedSlotOperand::Members(members));
        }
        let mut prelude = Vec::new();
        self.capture_ordered_slot_operand(&mut prelude, &mut value)?;
        self.flush_expression_prelude(&mut prelude)?;
        Ok(OrderedSlotOperand::Value(value, role))
    }

    fn ordered_slot_operand_needs_capture(&self, value: HirValueId) -> bool {
        self.is_folded_aggregate_constructor(value)
            || self.aggregate_operand_capture(value).is_some()
    }

    fn is_folded_aggregate_constructor(&self, value: HirValueId) -> bool {
        let expression = self.module.expressions.expression(value);
        expression.value_kind == ValueKind::Const && expression.kind.is_aggregate_construction()
    }

    fn capture_ordered_slot_operand(
        &mut self,
        prelude: &mut Vec<HirStatement>,
        value: &mut HirValueId,
    ) -> Result<(), HirConstructionFailure> {
        if self.is_folded_aggregate_constructor(*value) {
            // A folded shape still allocates when HIR consumes its constructor.
            // Every occurrence of a routed member must refer to that same allocation.
            let span = self.module.expressions.expression(*value).span;
            let (_, captured) = self.stage_operand_value(prelude, *value, span)?;
            *value = captured;
            Ok(())
        } else {
            self.capture_aggregate_operands(prelude, std::iter::once(value))
        }
    }

    pub(super) fn append_ordered_slot_body(
        &mut self,
        body: &OwnedRuntimeTemplateNode,
        element_type: TypeId,
        context: RuntimeTemplateAppendContext<'_>,
    ) -> Result<(), HirConstructionFailure> {
        let element_type = self.lower_type_id(element_type)?;
        self.append_ordered_body(body, element_type, context)
    }

    pub(super) fn append_ordered_body(
        &mut self,
        body: &OwnedRuntimeTemplateNode,
        element_type: TypeId,
        context: RuntimeTemplateAppendContext<'_>,
    ) -> Result<(), HirConstructionFailure> {
        let local = context.target_accumulator;
        let accumulator = OrderedAccumulator {
            local,
            collection_type: self.local_type_id_or_error(local)?,
            element_type,
        };
        self.append_ordered_template_node(body, accumulator, context)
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
        parent: Option<RuntimeTemplateAppendContext<'_>>,
        span: &Option<SourceSpan>,
    ) -> Result<Option<LoweredExpression>, HirConstructionFailure> {
        // The direct value path has no emission bookkeeping. A stored inline
        // application must report selection even when the result is empty.
        if parent.is_some_and(|context| context.emitted_output.is_some())
            || !is_direct_member_sequence(body, anchor)?
        {
            return Ok(None);
        }
        let mut items = Vec::with_capacity(count);
        let mut prelude = Vec::new();
        self.lower_direct_member_sequence(body, anchor, &mut items, &mut prelude, parent, span)?;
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
        parent: Option<RuntimeTemplateAppendContext<'_>>,
        span: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        match node {
            OwnedRuntimeTemplateNode::Sequence {
                children,
                escape_html: false,
                ..
            } => {
                for child in children {
                    self.lower_direct_member_sequence(child, anchor, items, prelude, parent, span)?;
                }
            }
            OwnedRuntimeTemplateNode::ChildTemplate { template, .. }
                if let OwnedRuntimeTemplateBody::Render(child) = &template.body =>
            {
                self.lower_direct_member_sequence(child, anchor, items, prelude, parent, span)?;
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
                requires_output: false,
                span,
            } => {
                // A row is one member even when its own construction needs a loop.
                // Flush earlier members before lowering the child, which can emit CFG.
                self.flush_expression_prelude(prelude)?;
                let mut lowered = self.lower_ordered_child(
                    child,
                    anchor,
                    parent.map(|c| c.for_nested_value(c.target_accumulator)),
                    span,
                )?;
                prelude.append(&mut lowered.prelude);
                let (_, staged) = self.stage_operand_value(prelude, lowered.value, *span)?;
                items.push(staged);
            }
            OwnedRuntimeTemplateNode::Text {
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

    pub(super) fn append_ordered_template_node(
        &mut self,
        node: &OwnedRuntimeTemplateNode,
        accumulator: OrderedAccumulator,
        context: RuntimeTemplateAppendContext<'_>,
    ) -> Result<(), HirConstructionFailure> {
        let anchor = context.anchor;
        match node {
            OwnedRuntimeTemplateNode::Sequence {
                escape_html: true,
                span,
                ..
            } if accumulator.element_type == builtin_type_ids::CHAR => self
                .append_owned_runtime_template_node_to_accumulator(node, context, None, span)
                .map(|_| ()),
            OwnedRuntimeTemplateNode::Sequence {
                children,
                escape_html: false,
                ..
            } => {
                for child in children {
                    self.append_ordered_template_node(child, accumulator, context)?;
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
                self.begin_ordered_output(context, span)?;
                self.append_ordered_contribution(value, *role, accumulator, span)
            }
            OwnedRuntimeTemplateNode::OrderedConstant { value, span } => {
                let mut lowered = self.lower_const_store_expression(*value, span)?;
                self.flush_expression_prelude(&mut lowered.prelude)?;
                self.begin_ordered_output(context, span)?;
                self.append_ordered_contribution(
                    lowered.value,
                    OrderedContributionRole::SpliceElements,
                    accumulator,
                    span,
                )
            }
            OwnedRuntimeTemplateNode::RuntimeSlotSite { site, .. } => {
                let site = context
                    .slot_sites
                    .and_then(|sites| sites.get(site.0))
                    .ok_or_else(invalid_ordered_node)?;
                self.append_ordered_template_node(&site.render_root, accumulator, context)
            }
            OwnedRuntimeTemplateNode::RuntimeSlotContributionSource { source, span, .. } => {
                let capture = context
                    .source_capture(*source)
                    .ok_or_else(invalid_ordered_node)?;
                let (value, role) = match capture {
                    RuntimeSlotSourceCapture::NoOutput => return Ok(()),
                    RuntimeSlotSourceCapture::OrderedOperand(Some(OrderedSlotOperand::Value(
                        value,
                        role,
                    ))) => (value, role),
                    RuntimeSlotSourceCapture::OrderedOperand(Some(
                        OrderedSlotOperand::Members(members),
                    )) => {
                        self.begin_ordered_output(context, span)?;
                        return self.append_ordered_members(members, accumulator, span);
                    }
                    RuntimeSlotSourceCapture::InlineOrderedSource => {
                        let source = context
                            .slot_source(*source)
                            .ok_or_else(invalid_ordered_node)?;
                        let OwnedRuntimeTemplateNode::Ordered { body, .. } = &source.render_root
                        else {
                            return Err(invalid_ordered_node());
                        };
                        return self.append_ordered_template_node(body, accumulator, context);
                    }
                    RuntimeSlotSourceCapture::OrderedOperand(None) => {
                        return Err(invalid_ordered_node());
                    }
                    RuntimeSlotSourceCapture::Accumulator(source) => {
                        let source_type = self.local_type_id_or_error(source.accumulator)?;
                        let region = self.current_region_or_error()?;
                        let value = self.make_local_load_expression(
                            source.accumulator,
                            source_type,
                            span,
                            region,
                        )?;
                        if let (Some(emitted_output), Some(_)) =
                            (source.emitted_output, context.emitted_output())
                        {
                            return self.when_runtime_template_emitted(
                                emitted_output,
                                span,
                                |builder| {
                                    builder.begin_ordered_output(context, span)?;
                                    builder.append_ordered_contribution(
                                        value,
                                        OrderedContributionRole::SpliceElements,
                                        accumulator,
                                        span,
                                    )
                                },
                            );
                        }
                        (value, OrderedContributionRole::SpliceElements)
                    }
                };
                self.begin_ordered_output(context, span)?;
                self.append_ordered_contribution(value, role, accumulator, span)
            }
            OwnedRuntimeTemplateNode::Slot { .. } => Ok(()),
            OwnedRuntimeTemplateNode::OrderedChild {
                child,
                role,
                span,
                requires_output,
            } => {
                // An inline ordered splice can append its members in place without
                // constructing and then iterating a temporary collection.
                if *role == OrderedContributionRole::SpliceElements
                    && (context.emitted_output().is_some() || is_ordered_render(child))
                {
                    return self.append_ordered_template_node(child, accumulator, context);
                }
                let mut nested = context.for_nested_value(context.target_accumulator);
                // A guaranteed member needs no conditional append. Introducing
                // a join here also obscures the fresh row's ownership.
                if *requires_output
                    && !owned_runtime_template_node_guarantees_output(
                        child,
                        anchor,
                        context.slot_sites,
                    )
                {
                    nested.emitted_output =
                        Some(self.initialize_runtime_template_emitted_flag(span)?);
                }
                let mut lowered = self.lower_ordered_child(child, anchor, Some(nested), span)?;
                self.flush_expression_prelude(&mut lowered.prelude)?;
                let append = |builder: &mut Self| {
                    builder.begin_ordered_output(context, span)?;
                    builder.append_ordered_contribution(lowered.value, *role, accumulator, span)
                };
                match nested.emitted_output {
                    Some(emitted) => self.when_runtime_template_emitted(emitted, span, append),
                    None => append(self),
                }
            }
            OwnedRuntimeTemplateNode::LoopHeadReceiver => {
                let capture = context.loop_slot_capture.ok_or_else(invalid_ordered_node)?;
                self.replay_runtime_loop_slot_application(capture, context, &None)
                    .map(|_| ())
            }
            OwnedRuntimeTemplateNode::LoopAggregate(depth) => {
                let local = context
                    .aggregate_at(*depth)
                    .ok_or_else(invalid_ordered_node)?;
                self.append_ordered_capture(local, accumulator, context, &None)
            }
            OwnedRuntimeTemplateNode::Ordered { body, .. } => {
                self.append_ordered_template_node(body, accumulator, context)
            }
            OwnedRuntimeTemplateNode::ChildTemplate { template, span } => {
                if let OwnedRuntimeTemplateBody::Render(OwnedRuntimeTemplateNode::Ordered {
                    body,
                    ..
                }) = &template.body
                {
                    return self.append_ordered_template_node(body, accumulator, context);
                }
                if let OwnedRuntimeTemplateBody::RuntimeSlotApplication(application) =
                    &template.body
                {
                    return self
                        .append_runtime_slot_application_with_context(
                            application,
                            context,
                            None,
                            span,
                        )
                        .map(|_| ());
                }
                Err(invalid_ordered_node())
            }
            OwnedRuntimeTemplateNode::Conditional {
                selector,
                body,
                span,
            } => self.lower_template_conditional(selector, anchor, span, |builder| {
                builder.append_ordered_template_node(body, accumulator, context)
            }),
            OwnedRuntimeTemplateNode::Loop {
                header,
                slot_source,
                body,
                aggregate_wrapper: Some(wrapper),
                span,
            } => self
                .append_owned_runtime_template_loop(
                    header,
                    slot_source.as_deref(),
                    body,
                    Some(wrapper),
                    context,
                    super::render_append::LoopDestination::Ordered(accumulator),
                    span,
                )
                .map(|_| ()),
            OwnedRuntimeTemplateNode::Loop {
                header,
                slot_source,
                body,
                aggregate_wrapper: None,
                span,
            } => {
                let emitter = LoopBodyEmitter::repeating(|builder: &mut HirBuilder<'_>| {
                    builder.append_ordered_template_node(body, accumulator, context)
                });
                if let TemplateLoopHeader::SlotCollection { bindings } = header {
                    let slot_source = slot_source.as_deref().ok_or_else(invalid_ordered_node)?;
                    self.lower_slot_collection_loop_source(
                        slot_source,
                        bindings,
                        anchor,
                        Some(context),
                        span,
                        emitter,
                    )?;
                } else {
                    self.lower_template_loop(header, anchor, span, emitter)?;
                }
                Ok(())
            }
            _ => Err(invalid_ordered_node()),
        }
    }

    pub(super) fn append_ordered_capture(
        &mut self,
        local: LocalId,
        accumulator: OrderedAccumulator,
        context: RuntimeTemplateAppendContext<'_>,
        span: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let value = self.make_local_load_expression(
            local,
            self.local_type_id_or_error(local)?,
            span,
            self.current_region_or_error()?,
        )?;
        self.begin_ordered_output(context, span)?;
        self.append_ordered_contribution(
            value,
            OrderedContributionRole::SpliceElements,
            accumulator,
            span,
        )
    }

    fn begin_ordered_output(
        &mut self,
        context: RuntimeTemplateAppendContext<'_>,
        span: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        if let Some(flag) = context.emitted_output() {
            self.mark_runtime_template_output_emitted(flag, span)?;
        }
        Ok(())
    }

    pub(super) fn lower_ordered_child(
        &mut self,
        child: &OwnedRuntimeTemplateNode,
        anchor: ExpressionView<'_>,
        parent: Option<RuntimeTemplateAppendContext<'_>>,
        span: &Option<SourceSpan>,
    ) -> Result<LoweredExpression, HirConstructionFailure> {
        match child {
            OwnedRuntimeTemplateNode::ChildTemplate { template, .. } => match &template.body {
                OwnedRuntimeTemplateBody::Render(node) => {
                    self.lower_runtime_template_render_expression(node, anchor, parent, span)
                }
                OwnedRuntimeTemplateBody::RuntimeSlotApplication(application) => self
                    .lower_runtime_slot_application_in_context(application, anchor, parent, span),
            },
            node => self.lower_runtime_template_render_expression(node, anchor, parent, span),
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
                if let HirExpressionKind::Collection(members) =
                    self.module.expressions.expression(value).kind
                {
                    return self.append_ordered_members(members, accumulator, span);
                }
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

    fn append_ordered_members(
        &mut self,
        members: HirValueRange,
        accumulator: OrderedAccumulator,
        span: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        for index in 0..members.len() {
            let value = self.module.expressions.values(members)[index];
            self.emit_collection_append(accumulator.local, value, span)?;
        }
        Ok(())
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

pub(super) fn is_ordered_render(node: &OwnedRuntimeTemplateNode) -> bool {
    match node {
        OwnedRuntimeTemplateNode::Ordered { .. }
        | OwnedRuntimeTemplateNode::OrderedChild { .. }
        | OwnedRuntimeTemplateNode::OrderedExpression { .. }
        | OwnedRuntimeTemplateNode::OrderedConstant { .. } => true,
        OwnedRuntimeTemplateNode::ChildTemplate { template, .. } => match &template.body {
            OwnedRuntimeTemplateBody::Render(node) => {
                matches!(node, OwnedRuntimeTemplateNode::Ordered { .. })
            }
            OwnedRuntimeTemplateBody::RuntimeSlotApplication(application) => {
                matches!(
                    application.wrapper,
                    OwnedRuntimeTemplateNode::Ordered { .. }
                )
            }
        },
        _ => false,
    }
}

fn invalid_ordered_node() -> HirConstructionFailure {
    InfrastructureFailure::hir_transformation(
        "A text render operation reached the ordered construction accumulator.",
    )
    .into()
}

pub(super) fn sole_ordered_contribution(
    mut node: &OwnedRuntimeTemplateNode,
) -> &OwnedRuntimeTemplateNode {
    loop {
        node = match node {
            OwnedRuntimeTemplateNode::Sequence {
                children,
                escape_html: false,
                ..
            } => {
                let [child] = children.as_slice() else {
                    return node;
                };
                child
            }
            OwnedRuntimeTemplateNode::ChildTemplate { template, .. } => {
                let OwnedRuntimeTemplateBody::Render(child) = &template.body else {
                    return node;
                };
                child
            }
            OwnedRuntimeTemplateNode::Ordered { body, .. } => body,
            _ => return node,
        }
    }
}

fn is_direct_member_sequence(
    node: &OwnedRuntimeTemplateNode,
    anchor: ExpressionView<'_>,
) -> Result<bool, HirConstructionFailure> {
    Ok(match node {
        OwnedRuntimeTemplateNode::Sequence {
            children,
            escape_html: false,
            ..
        } => {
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
            requires_output: false,
            ..
        }
        | OwnedRuntimeTemplateNode::Text {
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
