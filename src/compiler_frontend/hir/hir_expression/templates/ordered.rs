//! Lowers ordered construction with ordinary HIR operations and proven fixed append.

use super::aggregate::RuntimeTemplateAggregateAppend;
use super::append_context::{
    OrderedOutputPrefix, OrderedSlotOperand, RuntimeSlotSourceCapture, RuntimeSlotSourceLocals,
    RuntimeTemplateAppendContext,
};
use super::slot_application::owned_runtime_template_node_guarantees_output;
use crate::compiler_frontend::ast::expressions::expression_store::{
    ExpressionOperationView, ExpressionView,
};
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
            OwnedRuntimeTemplateNode::Sequence { children, .. } => {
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

    pub(super) fn append_ordered_template_node(
        &mut self,
        node: &OwnedRuntimeTemplateNode,
        accumulator: OrderedAccumulator,
        context: RuntimeTemplateAppendContext<'_>,
    ) -> Result<(), HirConstructionFailure> {
        let anchor = context.anchor;
        match node {
            OwnedRuntimeTemplateNode::Sequence { children, .. } => {
                let mut context = context;
                if context.ordered_whole
                    && children
                        .iter()
                        .filter(|child| !matches!(child, OwnedRuntimeTemplateNode::Provenance(_)))
                        .nth(1)
                        .is_some()
                {
                    context.ordered_whole = false;
                }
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
                self.begin_ordered_output(accumulator, context, span)?;
                self.append_ordered_contribution(value, *role, accumulator, span)
            }
            OwnedRuntimeTemplateNode::OrderedConstant { value, span } => {
                let mut lowered = self.lower_const_store_expression(*value, span)?;
                self.flush_expression_prelude(&mut lowered.prelude)?;
                self.begin_ordered_output(accumulator, context, span)?;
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
                        self.begin_ordered_output(accumulator, context, span)?;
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
                            return self.append_runtime_template_aggregate_when_emitted(
                                RuntimeTemplateAggregateAppend {
                                    aggregate: source.accumulator,
                                    emitted_output,
                                    append_context: context,
                                },
                                span,
                                |builder, append, span| {
                                    builder.begin_ordered_output(
                                        accumulator,
                                        append.append_context,
                                        span,
                                    )?;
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
                self.begin_ordered_output(accumulator, context, span)?;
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
                if *requires_output && !self.ordered_guarantees_output(child, context) {
                    nested.emitted_output =
                        Some(self.initialize_runtime_template_emitted_flag(span)?);
                }
                let mut lowered = self.lower_ordered_child(child, anchor, Some(nested), span)?;
                self.flush_expression_prelude(&mut lowered.prelude)?;
                let append = |builder: &mut Self| {
                    builder.begin_ordered_output(accumulator, context, span)?;
                    builder.append_ordered_contribution(lowered.value, *role, accumulator, span)
                };
                match nested.emitted_output {
                    Some(emitted) => {
                        self.with_runtime_template_output_state(emitted, true, span, append)
                    }
                    None => append(self),
                }
            }
            OwnedRuntimeTemplateNode::ConditionalWrapper {
                child,
                wrapper,
                span,
            } => self.append_ordered_child_wrapper(child, wrapper, accumulator, context, span),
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
            OwnedRuntimeTemplateNode::AggregateOutput => {
                self.begin_ordered_output(accumulator, context, &None)?;
                match context.ordered_aggregate.ok_or_else(invalid_ordered_node)? {
                    OrderedSlotOperand::Value(value, role) => {
                        self.append_ordered_contribution(value, role, accumulator, &None)?;
                    }
                    OrderedSlotOperand::Members(members) => {
                        self.append_ordered_members(members, accumulator, &None)?;
                    }
                }
                Ok(())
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
                // A selected, guaranteed body can emit both edges inside its
                // branch. A skipped branch then needs no output-state join.
                if context.ordered_whole
                    && let Some(edges) = context.ordered_prefix
                    && builder.ordered_guarantees_output(body, context)
                {
                    edges.control_owns_edges.set(true);
                    builder.begin_ordered_output(accumulator, edges.parent, span)?;
                    builder.append_streaming_ordered_edges(
                        edges.nodes,
                        accumulator,
                        edges.parent,
                    )?;
                    builder.append_ordered_template_node(
                        body,
                        accumulator,
                        context.without_output_tracking(),
                    )?;
                    if builder
                        .block_has_explicit_terminator(builder.current_block_id_or_error()?)?
                    {
                        return Ok(());
                    }
                    return builder.append_streaming_ordered_edges(
                        edges.suffix,
                        accumulator,
                        edges.parent,
                    );
                }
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
                let always = context.ordered_prefix.is_some()
                    && self.ordered_guarantees_output(body, context);
                let whole = context
                    .ordered_prefix
                    .filter(|_| always && context.ordered_whole);
                let mut first = |builder: &mut HirBuilder<'_>| {
                    if let Some(edges) = whole {
                        builder.begin_ordered_output(accumulator, edges.parent, span)?;
                        return builder.append_streaming_ordered_edges(
                            edges.nodes,
                            accumulator,
                            edges.parent,
                        );
                    }
                    builder.begin_ordered_output(accumulator, context, span)
                };
                let mut exit = |builder: &mut HirBuilder<'_>| {
                    if let Some(edges) = whole {
                        builder.append_streaming_ordered_edges(
                            edges.suffix,
                            accumulator,
                            edges.parent,
                        )?;
                    }
                    Ok(())
                };
                if let Some(edges) = whole {
                    edges.control_owns_edges.set(true);
                }
                let body_context = if always {
                    context.without_output_tracking()
                } else {
                    // An inner loop can run once per outer iteration. It may
                    // trigger the prefix, but cannot close the outer group.
                    let mut body_context = context;
                    body_context.ordered_whole = false;
                    body_context
                };
                let emitter = LoopBodyEmitter {
                    first_entry: always.then_some(&mut first),
                    entered_exit: whole
                        .is_some_and(|edges| !edges.suffix.is_empty())
                        .then_some(&mut exit),
                    body: |builder: &mut HirBuilder<'_>| {
                        builder.append_ordered_template_node(body, accumulator, body_context)
                    },
                };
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

    fn append_ordered_child_wrapper(
        &mut self,
        child: &OwnedRuntimeTemplateNode,
        wrapper: &OwnedRuntimeTemplateNode,
        accumulator: OrderedAccumulator,
        mut context: RuntimeTemplateAppendContext<'_>,
        span: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let direct = match sole_ordered_contribution(child) {
            OwnedRuntimeTemplateNode::RuntimeSlotContributionSource { source, .. } => match context
                .source_capture(*source)
                .ok_or_else(invalid_ordered_node)?
            {
                RuntimeSlotSourceCapture::NoOutput => return Ok(()),
                RuntimeSlotSourceCapture::OrderedOperand(Some(operand)) => {
                    context.ordered_aggregate = Some(operand);
                    return self.append_ordered_template_node(wrapper, accumulator, context);
                }
                RuntimeSlotSourceCapture::Accumulator(locals) => {
                    return self.append_ordered_wrapper_from_accumulator(
                        wrapper,
                        accumulator,
                        locals,
                        context,
                        span,
                    );
                }
                RuntimeSlotSourceCapture::InlineOrderedSource => {
                    let source = context
                        .slot_source(*source)
                        .ok_or_else(invalid_ordered_node)?;
                    return self.append_ordered_child_wrapper(
                        &source.render_root,
                        wrapper,
                        accumulator,
                        context,
                        span,
                    );
                }
                RuntimeSlotSourceCapture::OrderedOperand(None) => {
                    return Err(invalid_ordered_node());
                }
            },
            operand @ (OwnedRuntimeTemplateNode::OrderedExpression { .. }
            | OwnedRuntimeTemplateNode::OrderedConstant { .. }
            | OwnedRuntimeTemplateNode::OrderedChild {
                role: OrderedContributionRole::StoreOne,
                requires_output: false,
                ..
            }) => Some(operand),
            _ => None,
        };
        // A single-use splice of an existing collection does not need a pinned
        // alias when the static prefix cannot change what that reference sees.
        let simple_splice = matches!(
            direct,
            Some(OwnedRuntimeTemplateNode::OrderedExpression {
                expression, role: OrderedContributionRole::SpliceElements, ..
            }) if context.anchor.bind(*expression).is_ok_and(|value|
                matches!(value.operation(), ExpressionOperationView::Reference(_)))
        );

        let mut edges = Vec::new();
        let mut insertion = None;
        if (direct.is_none() || simple_splice)
            && split_ordered_wrapper(wrapper, context.anchor, &mut edges, &mut insertion)
            && let Some(insertion) = insertion
        {
            let (before, after) = edges.split_at(insertion);
            if self.ordered_guarantees_output(child, context) {
                self.begin_ordered_output(accumulator, context, span)?;
                self.append_streaming_ordered_edges(before, accumulator, context)?;
                self.append_ordered_template_node(
                    child,
                    accumulator,
                    context.for_nested_value(accumulator.local),
                )?;
                if self.block_has_explicit_terminator(self.current_block_id_or_error()?)? {
                    return Ok(());
                }
                return self.append_streaming_ordered_edges(after, accumulator, context);
            }
            let flag = self.initialize_runtime_template_emitted_flag(span)?;
            let prefix = OrderedOutputPrefix {
                nodes: before,
                suffix: after,
                control_owns_edges: std::cell::Cell::new(false),
                parent: context,
            };
            let mut child_context = context.for_nested_value(accumulator.local);
            child_context.emitted_output = Some(flag);
            child_context.ordered_prefix = Some(&prefix);
            child_context.ordered_whole = true;
            self.append_ordered_template_node(child, accumulator, child_context)?;
            if prefix.control_owns_edges.get()
                || after.is_empty()
                || self.block_has_explicit_terminator(self.current_block_id_or_error()?)?
            {
                return Ok(());
            }
            return self.with_runtime_template_output_state(flag, true, span, |builder| {
                builder.append_streaming_ordered_edges(after, accumulator, context)
            });
        }

        if let Some(operand) = direct {
            // Keep the completed operand's identity and evaluate it before
            // any edge that could observe its effects.
            let operand = self.stage_ordered_slot_operand(operand, context)?;
            context.ordered_aggregate = Some(operand);
            return self.append_ordered_template_node(wrapper, accumulator, context);
        }

        // Prefixes that read dynamic state must still run after the child.
        let scratch_type = self
            .type_environment
            .intern_collection(accumulator.element_type, None);
        let aggregate = self.initialize_ordered_accumulator(scratch_type, None, span)?;
        let emitted_output = if self.ordered_guarantees_output(child, context) {
            None
        } else {
            Some(self.initialize_runtime_template_emitted_flag(span)?)
        };
        let scratch = OrderedAccumulator {
            local: aggregate,
            collection_type: scratch_type,
            element_type: accumulator.element_type,
        };
        let mut capture_context = context.for_nested_value(aggregate);
        capture_context.emitted_output = emitted_output;
        self.append_ordered_template_node(child, scratch, capture_context)?;
        if self.block_has_explicit_terminator(self.current_block_id_or_error()?)? {
            return Ok(());
        }
        self.append_ordered_wrapper_from_accumulator(
            wrapper,
            accumulator,
            RuntimeSlotSourceLocals {
                accumulator: aggregate,
                emitted_output,
            },
            context,
            span,
        )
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
        self.begin_ordered_output(accumulator, context, span)?;
        self.append_ordered_contribution(
            value,
            OrderedContributionRole::SpliceElements,
            accumulator,
            span,
        )
    }

    fn append_ordered_wrapper_from_accumulator(
        &mut self,
        wrapper: &OwnedRuntimeTemplateNode,
        accumulator: OrderedAccumulator,
        source: RuntimeSlotSourceLocals,
        context: RuntimeTemplateAppendContext<'_>,
        span: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        let append = |builder: &mut Self,
                      mut context: RuntimeTemplateAppendContext<'_>,
                      span: &Option<SourceSpan>| {
            let value = builder.make_local_load_expression(
                source.accumulator,
                builder.local_type_id_or_error(source.accumulator)?,
                span,
                builder.current_region_or_error()?,
            )?;
            context.ordered_aggregate = Some(OrderedSlotOperand::Value(
                value,
                OrderedContributionRole::SpliceElements,
            ));
            builder.append_ordered_template_node(wrapper, accumulator, context)
        };
        if let Some(emitted_output) = source.emitted_output {
            self.append_runtime_template_aggregate_when_emitted(
                RuntimeTemplateAggregateAppend {
                    aggregate: source.accumulator,
                    emitted_output,
                    append_context: context,
                },
                span,
                |builder, aggregate, span| append(builder, aggregate.append_context, span),
            )
        } else {
            append(self, context, span)
        }
    }

    fn ordered_guarantees_output(
        &self,
        node: &OwnedRuntimeTemplateNode,
        context: RuntimeTemplateAppendContext<'_>,
    ) -> bool {
        owned_runtime_template_node_guarantees_output(
            node,
            context.anchor,
            &self.module_const_values,
            self.string_table,
            context.slot_sites,
        )
    }

    fn append_streaming_ordered_edges(
        &mut self,
        edges: &[&OwnedRuntimeTemplateNode],
        accumulator: OrderedAccumulator,
        context: RuntimeTemplateAppendContext<'_>,
    ) -> Result<(), HirConstructionFailure> {
        // The first-emission gate already propagated the enclosing output.
        let context = context.for_nested_value(accumulator.local);
        for edge in edges {
            self.append_ordered_template_node(edge, accumulator, context)?;
            if self.block_has_explicit_terminator(self.current_block_id_or_error()?)? {
                break;
            }
        }
        Ok(())
    }

    fn begin_ordered_output(
        &mut self,
        accumulator: OrderedAccumulator,
        context: RuntimeTemplateAppendContext<'_>,
        span: &Option<SourceSpan>,
    ) -> Result<(), HirConstructionFailure> {
        if let Some(flag) = context.emitted_output() {
            if let Some(prefix) = context.ordered_prefix {
                return self.with_runtime_template_output_state(flag, false, span, |builder| {
                    builder.begin_ordered_output(accumulator, prefix.parent, span)?;
                    builder.append_streaming_ordered_edges(
                        prefix.nodes,
                        accumulator,
                        prefix.parent,
                    )?;
                    builder.mark_runtime_template_output_emitted(flag, span)
                });
            }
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

/// A prefix can move ahead of the rest of a streaming child only if it
/// cannot observe the child's effects.
fn split_ordered_wrapper<'a>(
    node: &'a OwnedRuntimeTemplateNode,
    anchor: ExpressionView<'_>,
    edges: &mut Vec<&'a OwnedRuntimeTemplateNode>,
    insertion: &mut Option<usize>,
) -> bool {
    match node {
        OwnedRuntimeTemplateNode::Sequence { children, .. } => children
            .iter()
            .all(|child| split_ordered_wrapper(child, anchor, edges, insertion)),
        OwnedRuntimeTemplateNode::Ordered { body, .. }
        | OwnedRuntimeTemplateNode::OrderedChild {
            child: body,
            role: OrderedContributionRole::SpliceElements,
            ..
        } => split_ordered_wrapper(body, anchor, edges, insertion),
        OwnedRuntimeTemplateNode::ChildTemplate { template, .. }
            if let OwnedRuntimeTemplateBody::Render(
                node @ OwnedRuntimeTemplateNode::Ordered { .. },
            ) = &template.body =>
        {
            split_ordered_wrapper(node, anchor, edges, insertion)
        }
        OwnedRuntimeTemplateNode::AggregateOutput => insertion.replace(edges.len()).is_none(),
        leaf => {
            if insertion.is_none()
                && !match leaf {
                    OwnedRuntimeTemplateNode::OrderedExpression { expression, .. } => {
                        anchor.bind(*expression).is_ok_and(|expression| {
                            matches!(expression.operation(), ExpressionOperationView::Constant(_))
                        })
                    }
                    OwnedRuntimeTemplateNode::OrderedConstant { .. }
                    | OwnedRuntimeTemplateNode::Provenance(_) => true,
                    _ => false,
                }
            {
                return false;
            }
            edges.push(leaf);
            true
        }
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
            OwnedRuntimeTemplateNode::Sequence { children, .. } => {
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
            requires_output: false,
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
