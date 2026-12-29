//! Branch and loop reduction for prepared TIR folds.

use crate::compiler_frontend::ast::ast_nodes::RangeLoopSpec;
use crate::compiler_frontend::ast::const_eval::{
    BindingFold, ConstStringRequirement, ConstantFoldError, ConstantFoldOutcome,
    ConstantFoldRefusalReason, FoldRequirement, FoldServices, concrete_payload_text, constant_fold,
    fold_expression_with_bindings,
};
use crate::compiler_frontend::ast::const_values::const_execution::{
    TirCollectionCapture, TirOrderedValue,
};
use crate::compiler_frontend::ast::const_values::store::PlainTextCursor;
use crate::compiler_frontend::ast::const_values::{
    ConstValueId, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    ExprId, ExpressionOperationView,
};
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template_control_flow::{
    AuthoredBindingTest, BindingTest,
};
use crate::compiler_frontend::ast::templates::template_control_flow::{
    ConstCollectionCursor, ConstRangeCursor, TemplateBindingValue, TemplateBranchSelector,
    TemplateFoldBinding, TemplateLoopHeader, build_collection_iteration_bindings,
    build_range_iteration_bindings, const_collection_items, const_collection_step,
};
use crate::compiler_frontend::ast::templates::template_folding::{
    FoldInterrupt, FoldStep, FoldedCondition, OrderedTemplateItems, TemplateEmission,
    TemplateFoldResult, TirFoldContext, TirSiteInputs, fold_condition_with_provenance,
    resolve_fold_bindings_in_expression, selected_pattern_captures_with_provenance,
};
use crate::compiler_frontend::ast::templates::tir::construction_output::ConstructionOutput;
use crate::compiler_frontend::ast::templates::tir::ids::{ExpressionSiteId, TemplateIrNodeId};
use crate::compiler_frontend::ast::templates::tir::node::{
    TemplateIrNodeKind, TemplateLoopHeaderExpressionSites, TirSlotLoopSource,
};
use crate::compiler_frontend::ast::templates::tir::store::TemplateIrStore;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, InvalidTemplateStructureReason, SlotLoopOperation,
};
use crate::compiler_frontend::datatypes::builtin_type_ids;

use crate::compiler_frontend::folded_template::{BindingRead, LocalLeaves};
use crate::compiler_frontend::instrumentation::{AstCounter, add_ast_counter};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringId;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use crate::compiler_frontend::value_mode::ValueMode;

use super::super::capacity_proof::prove_skipped_body;
use super::estimate::{
    FoldEstimateMode, bounded_output_estimate, estimate_loop_aggregate_bytes,
    estimate_tir_node_output_bytes, estimated_collection_iteration_count,
    estimated_range_iteration_count, record_tir_fold_output_estimate_miss,
    record_tir_fold_output_intern,
};
use super::reducer::{
    FoldInsertion, FoldOutputState, FoldTraversalInput, FoldedConstTemplatePiece, ProjectedOutput,
    SlotFoldReplay, build_emission_from_buffer, capture_slot_sources, charge_template_iteration,
    complete_test_constant, expression_provenance, fold_slot_loop_source, fold_tir_node,
    fold_tir_node_into_buffer, fold_tir_sequence, prove_folded_capacity,
};
use super::wrappers::{
    append_template_result_to_buffer, fold_tir_aggregate_wrapper,
    reject_guard_across_skipped_wrapper,
};

fn range_operand_provenance(
    range: &RangeLoopSpec,
    fold_context: &TirFoldContext<'_>,
) -> Result<SyntheticInterfaceProvenance, TemplateError> {
    let expressions = &*fold_context.expression_builder;
    let start = expression_provenance(expressions.view(range.start)?);
    let end = expression_provenance(expressions.view(range.end)?);
    let step = range
        .step
        .map(|step| expressions.view(step).map(expression_provenance))
        .transpose()?;
    Ok(SyntheticInterfaceProvenance::union_all(
        [Some(start), Some(end), step].into_iter().flatten(),
    ))
}

/// One range header's resolved bounds and the refusal that kept them dynamic.
///
/// WHAT: `spec` replaces the authored bounds when resolution changed at least one operand, while
///       `refusal` reports an operation that refused to produce a constant operand.
struct ResolvedRangeOperands {
    spec: Option<RangeLoopSpec>,
    refusal: Option<ConstantFoldRefusalReason>,
}

fn resolve_range_constant_operands(
    range: &RangeLoopSpec,
    fold_context: &mut TirFoldContext<'_>,
) -> FoldStep<ResolvedRangeOperands> {
    let start = resolve_loop_constant_operand(range.start, fold_context)?;
    let end = resolve_loop_constant_operand(range.end, fold_context)?;
    let step = range
        .step
        .map(|step| resolve_loop_constant_operand(step, fold_context))
        .transpose()?;

    let ResolvedLoopOperand {
        expression: start,
        refusal: start_refusal,
    } = start;
    let ResolvedLoopOperand {
        expression: end,
        refusal: end_refusal,
    } = end;
    let (step, step_refusal) = step.map_or((None, None), |resolved| {
        (resolved.expression, resolved.refusal)
    });
    let refusal = start_refusal.or(end_refusal).or(step_refusal);
    if refusal.is_some() {
        return Ok(ResolvedRangeOperands {
            spec: None,
            refusal,
        });
    }

    let start_unchanged = start.is_none_or(|id| id == range.start);
    let end_unchanged = end.is_none_or(|id| id == range.end);
    let step_unchanged = match (range.step, step) {
        (None, _) => true,
        (Some(before), Some(after)) => before == after,
        (Some(_), None) => true,
    };
    if start_unchanged && end_unchanged && step_unchanged {
        return Ok(ResolvedRangeOperands {
            spec: None,
            refusal: None,
        });
    }

    let mut resolved = range.clone();
    if let Some(start) = start {
        resolved.start = start;
    }
    if let Some(end) = end {
        resolved.end = end;
    }
    if let Some(step) = step {
        resolved.step = Some(step);
    }
    Ok(ResolvedRangeOperands {
        spec: Some(resolved),
        refusal: None,
    })
}

/// One resolved loop-header operand.
struct ResolvedLoopOperand {
    /// A replacement expression, or `None` when the operand is already the folded form it needs.
    expression: Option<ExprId>,
    refusal: Option<ConstantFoldRefusalReason>,
}

fn resolve_loop_constant_operand(
    expression: ExprId,
    fold_context: &mut TirFoldContext<'_>,
) -> FoldStep<ResolvedLoopOperand> {
    let resolved = resolve_fold_bindings_in_expression(expression, fold_context)?;
    if let Some(reason) = resolved.refusal {
        return Ok(ResolvedLoopOperand {
            expression: None,
            refusal: Some(reason),
        });
    }
    let resolved = resolved.expression;
    if let Some(substituted) = resolve_source_constant_references(resolved, fold_context)? {
        return Ok(ResolvedLoopOperand {
            expression: Some(substituted),
            refusal: None,
        });
    }
    // A registered Core call in an operand folds through the shared engine like any other
    // operand, so a refusal keeps the whole loop dynamic instead of failing as non-constant.
    match constant_fold(
        resolved,
        fold_context.expression_builder,
        fold_context.const_values,
        FoldServices::new(
            &mut *fold_context.string_table,
            fold_context.source_scope,
            fold_context.external_package_registry,
        ),
        FoldRequirement::Opportunistic,
    ) {
        Ok(ConstantFoldOutcome::Folded(expression)) => Ok(ResolvedLoopOperand {
            expression: Some(expression),
            refusal: None,
        }),
        Ok(ConstantFoldOutcome::Refused { reason, .. }) => Ok(ResolvedLoopOperand {
            expression: None,
            refusal: Some(reason),
        }),
        Ok(ConstantFoldOutcome::NotConstant(_)) => Ok(ResolvedLoopOperand {
            expression: None,
            refusal: None,
        }),
        Err(
            ConstantFoldError::Diagnostic(diagnostic)
            | ConstantFoldError::NumericFailure(diagnostic),
        ) if diagnostic.code() != "MOTH-SYNTAX-0037" => Ok(ResolvedLoopOperand {
            expression: None,
            refusal: None,
        }),
        Err(error) => Err(error.into()),
    }
}

/// WHAT: folds module-constant references inside a loop-header operand through
/// the atomic store, preserving the authored span and value mode.
/// WHY: loop bounds and steps may name module constants; the const cursors only accept
/// folded numeric roots, so source constants must resolve before cursor entry.
fn resolve_source_constant_references(
    expression: ExprId,
    fold_context: &mut TirFoldContext<'_>,
) -> Result<Option<ExprId>, TemplateError> {
    if !source_constant_tree_is_numeric(expression, fold_context)? {
        return Ok(None);
    }
    let mut paths = Vec::new();
    collect_source_constant_paths(expression, fold_context, &mut paths)?;
    if paths.is_empty() {
        return Ok(None);
    }
    paths.sort();
    paths.dedup();
    let (root_span, root_mode) = {
        let view = fold_context.expression_builder.view(expression)?;
        (view.span(), view.value_mode())
    };
    let mut substitutions = Vec::with_capacity(paths.len());
    for path in paths {
        let Some(value) = fold_context.source_scope.and_then(|scope| {
            scope.resolved_module_constant_value(&path, fold_context.const_values)
        }) else {
            return Ok(None);
        };
        let Some(metadata) = fold_context.const_values.metadata(value) else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "TIR fold: module constant is missing const metadata.",
            )
            .into());
        };
        let replacement = fold_context.expression_builder.constant(
            value,
            metadata.type_id,
            root_span,
            root_mode,
        )?;
        // WHY: a substituted module constant reference carries the constant's synthetic provenance,
        //      as the baseline cloned declaration expression did. Template folding reads it from the
        //      occurrence, so it must survive substitution.
        let provenance = metadata.synthetic_interface_provenance.clone();
        let replacement = fold_context
            .expression_builder
            .with_synthetic_interface_provenance(replacement, provenance)?;
        substitutions.push((path, replacement.id()));
    }
    let substituted = fold_expression_with_bindings(
        expression,
        fold_context.expression_builder,
        fold_context.const_values,
        fold_context.string_table,
        BindingFold::strict(
            fold_context.source_scope,
            fold_context.external_package_registry,
        ),
        |path| {
            substitutions
                .iter()
                .find(|(candidate, _)| *candidate == path)
                .map(|(_, replacement)| *replacement)
        },
    )?
    .expression;
    let folded = if matches!(
        fold_context
            .expression_builder
            .view(substituted)?
            .operation(),
        ExpressionOperationView::Constant(_)
    ) {
        substituted
    } else {
        match constant_fold(
            substituted,
            fold_context.expression_builder,
            fold_context.const_values,
            FoldServices::new(
                &mut *fold_context.string_table,
                fold_context.source_scope,
                fold_context.external_package_registry,
            ),
            FoldRequirement::Opportunistic,
        )? {
            ConstantFoldOutcome::Folded(id) => id,
            ConstantFoldOutcome::NotConstant(_) | ConstantFoldOutcome::Refused { .. } => {
                return Ok(None);
            }
        }
    };
    let folded = fold_context.expression_builder.own(folded);
    let expression = fold_context.expression_builder.own(expression);
    Ok(Some(
        fold_context
            .expression_builder
            .preserve_authored_metadata(folded, expression)?
            .id(),
    ))
}

/// WHAT: gates source-constant folding to operator trees whose leaves are all
/// numeric constants or resolvable module-constant references.
/// WHY: the gate inspects the operator tree in place, so refusing a tree needs no
/// RPN rebuild.
fn source_constant_tree_is_numeric(
    expression: ExprId,
    fold_context: &TirFoldContext<'_>,
) -> Result<bool, TemplateError> {
    enum Gate {
        Constant(ConstValueId),
        Reference(PathId),
        Unary(ExprId),
        Binary(ExprId, ExprId),
        Other,
    }
    let gate = {
        let view = fold_context.expression_builder.view(expression)?;
        match view.operation() {
            ExpressionOperationView::Constant(id) => Gate::Constant(id),
            ExpressionOperationView::Reference(path) => Gate::Reference(path),
            ExpressionOperationView::Coerce { value, .. }
            | ExpressionOperationView::NumericUnary { operand: value, .. }
            | ExpressionOperationView::LogicalNot { operand: value, .. } => Gate::Unary(value.id()),
            ExpressionOperationView::NumericBinary { left, right, .. }
            | ExpressionOperationView::LogicalBinary { left, right, .. }
            | ExpressionOperationView::Compare { left, right, .. } => {
                Gate::Binary(left.id(), right.id())
            }
            _ => Gate::Other,
        }
    };
    match gate {
        Gate::Constant(id) => Ok(constant_tree_is_numeric(id, fold_context.const_values)),
        Gate::Reference(path) => Ok(fold_context
            .source_scope
            .and_then(|scope| {
                scope.resolved_module_constant_value(&path, fold_context.const_values)
            })
            .is_some_and(|value| constant_tree_is_numeric(value, fold_context.const_values))),
        Gate::Unary(child) => source_constant_tree_is_numeric(child, fold_context),
        Gate::Binary(left, right) => Ok(source_constant_tree_is_numeric(left, fold_context)?
            && source_constant_tree_is_numeric(right, fold_context)?),
        Gate::Other => Ok(false),
    }
}

fn constant_tree_is_numeric(id: ConstValueId, constants: &ConstValueStore) -> bool {
    match constants.payload(id) {
        Some(ConstValuePayload::Number(_)) | Some(ConstValuePayload::FixedScalar(_)) => true,
        Some(ConstValuePayload::Coerced(inner)) => constant_tree_is_numeric(*inner, constants),
        _ => false,
    }
}

fn collect_source_constant_paths(
    expression: ExprId,
    fold_context: &TirFoldContext<'_>,
    paths: &mut Vec<PathId>,
) -> Result<(), TemplateError> {
    let view = fold_context.expression_builder.view(expression)?;
    if let ExpressionOperationView::Reference(path) = view.operation() {
        paths.push(path);
        return Ok(());
    }
    let mut children = Vec::new();
    view.visit_children(|child| children.push(child.id()));
    for child in children {
        collect_source_constant_paths(child, fold_context, paths)?;
    }
    Ok(())
}

/// Retains a test on the slot-loop item or capture at `level` with its projected body.
/// A present capture binds the payload as the next lexical level.
#[allow(
    clippy::too_many_arguments,
    reason = "the retained test and the fold owners are independent inputs at this TIR boundary."
)]
fn project_binding_test(
    read: BindingRead<LocalLeaves>,
    test: AuthoredBindingTest,
    body_id: TemplateIrNodeId,
    node_span: Option<SourceSpan>,
    output_state: &mut FoldOutputState,
    fold_context: &mut TirFoldContext<'_>,
    fold_input: &FoldTraversalInput<'_, '_>,
    insertion: FoldInsertion<'_>,
) -> FoldStep<()> {
    let test = match test {
        BindingTest::Is(value) => BindingTest::Is(value),
        BindingTest::Present(capture) => BindingTest::Present(capture),
        BindingTest::ChoiceTag(tag) => {
            let variant = fold_context
                .eager_ordered_types
                .and_then(|types| types.variants_for(tag.type_id))
                .and_then(|variants| variants.get(tag.variant))
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::ConstantEvaluation,
                        "A choice test lost the choice its pattern names.",
                    )
                })?;
            // Slot-capture predicates support only tags of variants without a payload.
            if !variant.payload.is_empty() {
                return Err(TemplateError::from(templates::invalid_template_structure(
                    InvalidTemplateStructureReason::SlotCaptureUnsupportedOperation {
                        operation: SlotLoopOperation::Condition,
                    },
                    node_span,
                ))
                .into());
            }
            BindingTest::ChoiceTag(tag)
        }
        BindingTest::Equals { value, negated } => {
            let Some(value) =
                complete_test_constant(value, output_state, fold_context, fold_input)?
            else {
                return Ok(());
            };
            BindingTest::Equals { value, negated }
        }
    };
    let mut body_state = FoldOutputState::for_output(
        output_state.construction_output(),
        0,
        fold_context,
        fold_input,
    );
    let open_levels = fold_context.open_slot_loops;
    let mut captured = Vec::new();
    if let BindingTest::Present((path, _)) = &test {
        let path = *path;
        captured.push(TemplateFoldBinding {
            path,
            value: TemplateBindingValue::LoopItem { level: open_levels },
        });
        fold_context.open_slot_loops = open_levels + 1;
    }
    let previous_bindings = fold_context.push_bindings(captured)?;
    let body_result = fold_tir_node_into_buffer(
        body_id,
        &mut body_state,
        fold_context,
        fold_input,
        insertion,
    );
    fold_context.open_slot_loops = open_levels;
    fold_context.restore_bindings(previous_bindings);
    body_result?;
    output_state.merge_provenance(&body_state.provenance)?;
    if let Some(constant) = test.constant() {
        output_state.merge_provenance(&constant.provenance)?;
    }
    if let Some(reason) = body_state.refusal.take() {
        output_state.refusal = Some(reason);
        return Ok(());
    }
    let body = body_state.projection_pieces.take().unwrap_or_default();
    output_state.append_binding_test(read, test, body, node_span)?;
    Ok(())
}

#[allow(
    clippy::too_many_arguments,
    reason = "The selector, site, body, span and fold owners are independent inputs at this TIR boundary."
)]
pub(super) fn fold_tir_conditional_with_insertion(
    selector: &TemplateBranchSelector,
    selector_site_id: ExpressionSiteId,
    body_id: TemplateIrNodeId,
    node_span: Option<SourceSpan>,
    output_state: &mut FoldOutputState,
    fold_context: &mut TirFoldContext<'_>,
    fold_input: &FoldTraversalInput<'_, '_>,
    insertion: FoldInsertion<'_>,
) -> FoldStep<()> {
    let effective_expression = fold_input
        .effective_expression_for_site(&*fold_context.expression_builder, selector_site_id)?
        .unwrap_or_else(|| selector.condition_expression());

    // A test on an open slot loop's binding is the consumer's to decide.
    if fold_input.projects_pattern()
        && fold_context.open_slot_loops != 0
        && let Some((read, test)) = selector.binding_test(
            effective_expression,
            fold_context.expression_builder,
            fold_context.const_values,
        )?
        && let Some(level) = fold_context.open_item_level(read.subject)
    {
        return project_binding_test(
            read.at(level),
            test,
            body_id,
            node_span,
            output_state,
            fold_context,
            fold_input,
            insertion,
        );
    }

    match selector {
        TemplateBranchSelector::Bool(_) => {
            let condition = fold_condition_with_provenance(
                effective_expression,
                node_span,
                InvalidTemplateStructureReason::TemplateIfConditionNotConst,
                fold_context,
            )?;
            let (selected, condition_provenance) = match condition {
                FoldedCondition::Selected { value, provenance } => (value, provenance),
                FoldedCondition::Refused { reason, provenance } => {
                    output_state.merge_provenance(&provenance)?;
                    output_state.refusal = Some(reason);
                    return Ok(());
                }
            };
            output_state.record_selected_provenance(&condition_provenance)?;

            if selected {
                fold_tir_node_into_buffer(
                    body_id,
                    output_state,
                    fold_context,
                    fold_input,
                    insertion,
                )
            } else {
                prove_skipped_body(fold_input.view, body_id, None, fold_context)
                    .map_err(FoldInterrupt::from)
            }
        }
        TemplateBranchSelector::Pattern { pattern, .. } => {
            output_state.record_selected_provenance(expression_provenance(
                fold_context.expression_builder.view(effective_expression)?,
            ))?;
            let effective_expression = if !matches!(
                fold_context.required_call_rewriter.as_ref(),
                Some(crate::compiler_frontend::ast::templates::template_folding::TirCallExecution::Body(_))
            ) {
                let resolved = resolve_fold_bindings_in_expression(effective_expression, fold_context)?;
                if let Some(refusal) = resolved.refusal {
                    output_state.refusal = Some(refusal);
                    return Ok(());
                }
                let Some(materialized) = super::reducer::materialize_selected_subject(
                    resolved.expression, output_state, fold_context, fold_input,
                )? else {
                    return Ok(());
                };
                materialized
            } else {
                effective_expression
            };
            let (captures, capture_provenance) = selected_pattern_captures_with_provenance(
                effective_expression,
                pattern,
                fold_input.view.store(),
                fold_context,
            )?;
            output_state.record_selected_provenance(&capture_provenance)?;
            let Some(captures) = captures else {
                return prove_skipped_body(fold_input.view, body_id, None, fold_context)
                    .map_err(FoldInterrupt::from);
            };

            let previous_bindings_len = fold_context.push_bindings(captures)?;
            let result = fold_tir_node_into_buffer(
                body_id,
                output_state,
                fold_context,
                fold_input,
                insertion,
            );
            fold_context.restore_bindings(previous_bindings_len);
            result
        }
    }
}

/// The executor retains a live witness; host folding retains immutable item expressions.
enum TirCollectionSource {
    Live(TirCollectionCapture),
    Folded(Vec<ExprId>),
    Text(StringId, PlainTextCursor),
}

/// Binds the scalar at `index` of a captured text as one iteration's `Char` item.
fn text_scalar_binding(
    text: StringId,
    cursor: &mut PlainTextCursor,
    index: usize,
    fold_context: &mut TirFoldContext<'_>,
    loop_span: Option<SourceSpan>,
) -> FoldStep<TemplateBindingValue> {
    let scalar = cursor
        .seek(fold_context.string_table.resolve(text), index)
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "TIR fold: text cursor left its captured source.",
            )
        })?;
    let value = fold_context
        .const_values
        .insert_resolved(
            builtin_type_ids::CHAR,
            ConstValuePayload::Char(scalar),
            loop_span,
        )
        .map_err(TemplateError::from)?;
    let expression = fold_context.expression_builder.constant(
        value,
        builtin_type_ids::CHAR,
        loop_span,
        crate::compiler_frontend::value_mode::ValueMode::ImmutableOwned,
    )?;
    Ok(TemplateBindingValue::Folded(expression.id()))
}

/// Folds a TIR loop node, including its aggregate wrapper.
#[allow(
    clippy::too_many_arguments,
    reason = "loop folding keeps authored header and effective header sites, body and aggregate-wrapper identities, mutable output and fold owners, traversal input, loop span and insertion routing separate"
)]
pub(super) fn fold_tir_loop(
    header: &TemplateLoopHeader,
    header_sites: TemplateLoopHeaderExpressionSites,
    body_id: TemplateIrNodeId,
    aggregate_wrapper: Option<TemplateIrNodeId>,
    slot_source: Option<&TirSlotLoopSource>,
    output_state: &mut FoldOutputState,
    fold_context: &mut TirFoldContext<'_>,
    fold_input: &FoldTraversalInput<'_, '_>,
    loop_span: Option<SourceSpan>,
    insertion: FoldInsertion<'_>,
) -> FoldStep<()> {
    let store = fold_input.view.store();
    let stream = output_state.is_ordered() && aggregate_wrapper.is_none();
    let head = aggregate_wrapper.and_then(|root| store.loop_head(root));
    let aggregate_output = head.as_ref().map_or(
        super::super::construction_output::ConstructionOutput::Text,
        |head| head.aggregate,
    );
    if aggregate_output.is_ordered() && fold_context.template_output_limits.is_none() {
        return super::reducer::with_standalone_ordered_budget(
            fold_context,
            loop_span,
            true,
            |fold_context| {
                fold_tir_loop(
                    header,
                    header_sites,
                    body_id,
                    aggregate_wrapper,
                    slot_source,
                    output_state,
                    fold_context,
                    fold_input,
                    loop_span,
                    insertion,
                )
            },
        );
    }
    let body_estimate = if stream || aggregate_output.is_ordered() {
        0
    } else {
        estimate_tir_node_output_bytes(
            store,
            body_id,
            fold_context.string_table,
            FoldEstimateMode::Structural,
        )?
    };

    // First entry, not first emission, owns the authored prefix and arguments.
    // Keep inherited captures for replay: those can consume the completed aggregate.
    let mut entered = false;
    let mut captured = None;
    let mut enter = |context: &mut TirFoldContext<'_>,
                     output: &mut FoldOutputState|
     -> FoldStep<()> {
        if entered {
            return Ok(());
        }
        entered = true;
        if let Some(head) = &head
            && (!head.prefix.is_empty() || !head.sources.is_empty())
        {
            let child = fold_input.view.structural_child(head.reference)?;
            let mut prefix =
                FoldOutputState::for_output(child.root_template()?.output, 0, context, fold_input);
            fold_tir_sequence(head.prefix, &mut prefix, context, fold_input, insertion)?;
            output.merge_provenance(&prefix.provenance)?;
            if prefix.refusal.is_some() {
                output.refusal = prefix.refusal;
                return Ok(());
            }
            let mut replay = SlotFoldReplay::new(fold_input.slot_replay);
            capture_slot_sources(
                head.sources,
                &mut replay,
                output,
                context,
                &fold_input.with_view(&child),
            )?;
            captured = Some((build_emission_from_buffer(prefix, 0, context), replay));
        }
        Ok(())
    };

    let (mut aggregate_state, estimated_aggregate) = match header {
        TemplateLoopHeader::Conditional { condition } => {
            let site_id = match header_sites {
                TemplateLoopHeaderExpressionSites::Conditional { condition } => condition,
                _ => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "TIR fold: loop header/header_sites shape mismatch (Conditional).",
                    )
                    .into());
                }
            };

            let effective_condition = fold_input
                .effective_expression_for_site(&*fold_context.expression_builder, site_id)?;
            let condition_ref = effective_condition.unwrap_or(*condition);
            output_state.record_selected_provenance(expression_provenance(
                fold_context.expression_builder.view(condition_ref)?,
            ))?;

            let condition = fold_condition_with_provenance(
                condition_ref,
                loop_span,
                InvalidTemplateStructureReason::TemplateLoopConditionNotConst,
                fold_context,
            )?;
            let condition_value = match condition {
                FoldedCondition::Selected { value, provenance } => {
                    output_state.record_selected_provenance(&provenance)?;
                    value
                }
                FoldedCondition::Refused { reason, provenance } => {
                    output_state.merge_provenance(&provenance)?;
                    output_state.refusal = Some(reason);
                    return Ok(());
                }
            };
            if !condition_value {
                return prove_skipped_body(
                    fold_input.view,
                    body_id,
                    aggregate_wrapper,
                    fold_context,
                )
                .map_err(FoldInterrupt::from);
            }

            return Err(templates::invalid_template_structure(
                InvalidTemplateStructureReason::TemplateConditionalLoopConstTrue,
                fold_context
                    .expression_builder
                    .view(condition_ref)?
                    .span()
                    .or(loop_span),
            )
            .into());
        }

        TemplateLoopHeader::Range { bindings, range } => {
            let (start_site, end_site, step_site) = match header_sites {
                TemplateLoopHeaderExpressionSites::Range { start, end, step } => (start, end, step),
                _ => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "TIR fold: loop header/header_sites shape mismatch (Range).",
                    )
                    .into());
                }
            };

            let effective_start = fold_input
                .effective_expression_for_site(&*fold_context.expression_builder, start_site)?;
            let effective_end = fold_input
                .effective_expression_for_site(&*fold_context.expression_builder, end_site)?;
            let effective_step = step_site
                .map(|site_id| {
                    fold_input
                        .effective_expression_for_site(&*fold_context.expression_builder, site_id)
                })
                .transpose()?
                .flatten();
            let has_override =
                effective_start.is_some() || effective_end.is_some() || effective_step.is_some();

            let estimated_iterations =
                estimated_range_iteration_count(fold_context.template_const_loop_iteration_limit);
            let estimated_aggregate = bounded_output_estimate(
                estimate_loop_aggregate_bytes(body_estimate, estimated_iterations),
                fold_context.template_output_limits.as_ref(),
            );
            let mut aggregate_state = FoldOutputState::for_output(
                aggregate_output,
                estimated_aggregate,
                fold_context,
                fold_input,
            );

            let effective_range;
            let range_ref: &RangeLoopSpec = if has_override {
                let mut range = range.as_ref().clone();
                if let Some(expression) = effective_start {
                    range.start = expression;
                }
                if let Some(expression) = effective_end {
                    range.end = expression;
                }
                if let Some(expression) = effective_step {
                    range.step = Some(expression);
                }
                effective_range = range;
                &effective_range
            } else {
                range.as_ref()
            };
            // The authored step position is the inner header's own expression span. Operand
            // substitution replaces that expression with a fold-binding value whose span names
            // the outer binding, so the diagnostic anchor is read before resolution.
            let authored_step_span = range
                .step
                .map(|id| fold_context.expression_builder.view(id))
                .transpose()?
                .and_then(|step| step.span())
                .or(loop_span);
            let resolved_operands = resolve_range_constant_operands(range_ref, fold_context)?;
            if let Some(reason) = resolved_operands.refusal {
                output_state.refusal = Some(reason);
                return Ok(());
            }
            let range_ref = resolved_operands.spec.as_ref().unwrap_or(range_ref);
            let mut cursor = ConstRangeCursor::new(
                range_ref,
                &*fold_context.expression_builder,
                &*fold_context.const_values,
                fold_context.template_const_loop_iteration_limit,
                loop_span,
                authored_step_span,
            )?;
            let range_provenance = range_operand_provenance(range_ref, fold_context)?;
            output_state.record_selected_provenance(&range_provenance)?;

            while let Some(counter) = cursor.next_counter()? {
                let iteration_output = if stream {
                    &mut *output_state
                } else {
                    &mut aggregate_state
                };
                add_ast_counter(AstCounter::TemplateFoldLoopIterations, 1);
                let iteration_bindings = build_range_iteration_bindings(
                    bindings,
                    counter,
                    cursor.iteration_count() - 1,
                    &range_provenance,
                    fold_context.expression_builder,
                    fold_context.const_values,
                )?;
                enter(fold_context, iteration_output)?;
                if iteration_output.refusal.is_some() {
                    break;
                }
                fold_tir_loop_iteration(
                    body_id,
                    iteration_bindings,
                    fold_context,
                    iteration_output,
                    fold_input,
                    insertion,
                )?;
                if iteration_output.refusal.is_some() {
                    break;
                }
            }

            (aggregate_state, estimated_aggregate)
        }

        TemplateLoopHeader::Collection {
            bindings,
            iterable,
            step,
        } => {
            let (iterable_site, step_site) = match header_sites {
                TemplateLoopHeaderExpressionSites::Collection { iterable, step } => {
                    (iterable, step)
                }
                _ => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "TIR fold: loop header/header_sites shape mismatch (Collection).",
                    )
                    .into());
                }
            };

            let effective_iterable = fold_input
                .effective_expression_for_site(&*fold_context.expression_builder, iterable_site)?;
            let iterable_ref = effective_iterable.unwrap_or(*iterable);
            output_state.record_selected_provenance(expression_provenance(
                fold_context.expression_builder.view(iterable_ref)?,
            ))?;
            // Capture the live source before resolving the step. The host-only path still
            // extracts immutable expressions, but the executor must not freeze unvisited edges.
            let (mut source, source_len, resolved_iterable_provenance) = if let Some(rewriter) =
                fold_context
                    .required_call_rewriter
                    .as_mut()
                    .and_then(|execution| execution.body_rewriter())
            {
                let capture = rewriter
                    .capture_collection(
                        iterable_ref,
                        bindings.item.is_some(),
                        TirSiteInputs {
                            expression_builder: fold_context.expression_builder,
                            const_values: fold_context.const_values,
                            string_table: fold_context.string_table,
                            source_scope: fold_context.source_scope,
                            bindings: &fold_context.bindings,
                        },
                    )?
                    .ok_or(FoldInterrupt::Transferred)?;
                let len = capture.len;
                let provenance =
                    expression_provenance(fold_context.expression_builder.view(iterable_ref)?)
                        .union(&capture.provenance);
                (TirCollectionSource::Live(capture), len, provenance)
            } else {
                let resolved = resolve_fold_bindings_in_expression(iterable_ref, fold_context)?;
                if let Some(reason) = resolved.refusal {
                    output_state.refusal = Some(reason);
                    return Ok(());
                }
                let resolved_iterable = resolved.expression;
                let view = fold_context.expression_builder.view(resolved_iterable)?;
                let mut provenance = expression_provenance(view).clone();
                let text = if view.success_types() == [builtin_type_ids::STRING] {
                    let id = match view.operation() {
                        ExpressionOperationView::Constant(id) => Some(id),
                        ExpressionOperationView::Reference(path) => {
                            fold_context.const_values.value_for_path(&path)
                        }
                        _ => None,
                    };
                    if let Some(id) = id
                        && let Some(payload) = fold_context.const_values.payload(id)
                    {
                        if let Some(metadata) = fold_context.const_values.metadata(id) {
                            provenance = provenance.union(&metadata.synthetic_interface_provenance);
                        }
                        match concrete_payload_text(
                            payload,
                            fold_context.expression_builder.view(iterable_ref)?.span(),
                            ConstStringRequirement::CharacterObservation,
                            fold_context.string_table,
                        ) {
                            Ok(text) => text,
                            Err(diagnostic) => {
                                output_state.refusal =
                                    Some(ConstantFoldRefusalReason::StructuralTextUnavailable(
                                        diagnostic,
                                    ));
                                return Ok(());
                            }
                        }
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(text) = text {
                    let len = fold_context.string_table.resolve(text).chars().count();
                    (
                        TirCollectionSource::Text(text, PlainTextCursor::default()),
                        len,
                        provenance,
                    )
                } else {
                    let items = const_collection_items(
                        resolved_iterable,
                        fold_context.expression_builder,
                        &*fold_context.const_values,
                    )?;
                    let len = items.len();
                    (TirCollectionSource::Folded(items), len, provenance)
                }
            };
            output_state.record_selected_provenance(&resolved_iterable_provenance)?;
            // The authored step position is the header's own expression span. Substitution
            // replaces that expression with a fold-binding value whose span names the source
            // binding, so the diagnostic anchor is read before resolution.
            let authored_step_span = (*step)
                .map(|id| fold_context.expression_builder.view(id))
                .transpose()?
                .and_then(|step| step.span())
                .or(loop_span);
            let step_ref = match (*step, step_site) {
                (None, None) => None,
                (Some(original), Some(step_site)) => Some(
                    fold_input
                        .effective_expression_for_site(
                            &*fold_context.expression_builder,
                            step_site,
                        )?
                        .unwrap_or(original),
                ),
                _ => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "TIR fold: collection-loop header/site step shape mismatch.",
                    )
                    .into());
                }
            };
            let step = match step_ref {
                // The omitted step is the independent signed `+1` default, not a source-typed
                // value.
                None => 1,
                Some(step_ref) => {
                    output_state.record_selected_provenance(expression_provenance(
                        fold_context.expression_builder.view(step_ref)?,
                    ))?;
                    let resolved = resolve_loop_constant_operand(step_ref, fold_context)?;
                    if let Some(reason) = resolved.refusal {
                        output_state.refusal = Some(reason);
                        return Ok(());
                    }
                    let resolved_step = resolved.expression.unwrap_or(step_ref);
                    let resolved_span = fold_context.expression_builder.view(resolved_step)?.span();
                    output_state.record_selected_provenance(expression_provenance(
                        fold_context.expression_builder.view(resolved_step)?,
                    ))?;
                    const_collection_step(
                        resolved_step,
                        &*fold_context.expression_builder,
                        &*fold_context.const_values,
                        resolved_span.or(loop_span),
                    )?
                }
            };

            // The step sign selects the start index and the zero-step check runs before the
            // empty-source check, so an empty source still rejects a const-known zero step.
            let mut cursor = ConstCollectionCursor::new(
                source_len,
                step,
                fold_context.template_const_loop_iteration_limit,
                authored_step_span,
                loop_span,
            )?;
            // The reservation follows visited iterations, not source indices, so a stride over a
            // long source stays proportional to the output it can produce.
            let estimated_iterations = estimated_collection_iteration_count(
                source_len,
                step,
                fold_context.template_const_loop_iteration_limit,
            );
            let estimated_aggregate = bounded_output_estimate(
                estimate_loop_aggregate_bytes(body_estimate, estimated_iterations),
                fold_context.template_output_limits.as_ref(),
            );
            let mut aggregate_state = FoldOutputState::for_output(
                aggregate_output,
                estimated_aggregate,
                fold_context,
                fold_input,
            );

            while let Some(index) = cursor.next_index()? {
                let item = match &mut source {
                    TirCollectionSource::Live(_) | TirCollectionSource::Text(..)
                        if bindings.item.is_none() =>
                    {
                        None
                    }
                    TirCollectionSource::Live(capture) => {
                        let item = fold_context
                            .required_call_rewriter
                            .as_mut()
                            .and_then(|execution| execution.body_rewriter())
                            .ok_or_else(|| {
                                InfrastructureFailure::internal(
                                    CompilerStage::AstConstruction,
                                    "TIR fold: collection capture lost its executor.",
                                )
                            })?
                            .collection_item(
                                capture,
                                index,
                                loop_span,
                                &resolved_iterable_provenance,
                                TirSiteInputs {
                                    expression_builder: fold_context.expression_builder,
                                    const_values: fold_context.const_values,
                                    string_table: fold_context.string_table,
                                    source_scope: fold_context.source_scope,
                                    bindings: &[],
                                },
                            )?;
                        output_state.record_selected_provenance(&item.provenance)?;
                        Some(TemplateBindingValue::Live(item))
                    }
                    TirCollectionSource::Text(text, cursor) => Some(text_scalar_binding(
                        *text,
                        cursor,
                        index,
                        fold_context,
                        loop_span,
                    )?),
                    TirCollectionSource::Folded(items) => {
                        let item = *items.get(index).ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::AstConstruction,
                                "TIR fold: const collection index left the captured source.",
                            )
                        })?;
                        let resolved_item =
                            resolve_fold_bindings_in_expression(item, fold_context)?.expression;
                        let resolved_item = if resolved_item != item {
                            let item_provenance =
                                expression_provenance(fold_context.expression_builder.view(item)?);
                            let combined = expression_provenance(
                                fold_context.expression_builder.view(resolved_item)?,
                            )
                            .union(item_provenance);
                            fold_context
                                .expression_builder
                                .with_synthetic_interface_provenance(
                                    fold_context.expression_builder.own(resolved_item),
                                    combined,
                                )?
                                .id()
                        } else {
                            resolved_item
                        };
                        output_state.record_selected_provenance(expression_provenance(
                            fold_context.expression_builder.view(resolved_item)?,
                        ))?;
                        Some(TemplateBindingValue::Folded(resolved_item))
                    }
                };
                add_ast_counter(AstCounter::TemplateFoldLoopIterations, 1);
                let iteration_bindings = build_collection_iteration_bindings(
                    bindings,
                    item,
                    index,
                    &resolved_iterable_provenance,
                    fold_context.expression_builder,
                    fold_context.const_values,
                )?;
                let iteration_output = if stream {
                    &mut *output_state
                } else {
                    &mut aggregate_state
                };
                enter(fold_context, iteration_output)?;
                if iteration_output.refusal.is_some() {
                    break;
                }
                fold_tir_loop_iteration(
                    body_id,
                    iteration_bindings,
                    fold_context,
                    iteration_output,
                    fold_input,
                    insertion,
                )?;
                if iteration_output.refusal.is_some() {
                    break;
                }
            }

            (aggregate_state, estimated_aggregate)
        }
        TemplateLoopHeader::SlotCollection { bindings } => {
            let slot_source = slot_source.ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::ConstantEvaluation,
                    "TIR fold: slot loop header lost its TIR source.",
                )
            })?;
            // Positioned, so a published pattern keeps the step's dependencies beside its loop.
            output_state.record_selected_provenance(&slot_source.step_provenance)?;
            let reads_text = ConstructionOutput::Ordered {
                collection_type: slot_source.collection_type,
                element_type: slot_source.element_type,
            }
            .slot_loop_source(slot_source.value_lane)
            .is_text();
            if fold_input.projects_pattern() {
                let source_result =
                    fold_slot_loop_source(slot_source.source, fold_context, fold_input)?;
                let TemplateFoldResult {
                    emission: source_emission,
                    provenance: source_provenance,
                    projection_pieces: source_projection,
                    refusal: source_refusal,
                } = source_result;
                output_state.merge_provenance(&source_provenance)?;
                if let Some(reason) = source_refusal {
                    output_state.refusal = Some(reason);
                    return Ok(());
                }
                // A pattern observes no text: a text source keeps its pieces for the
                // application which visits them.
                if !reads_text && !matches!(source_emission, TemplateEmission::Collection { .. }) {
                    return Err(templates::invalid_template_structure(
                        InvalidTemplateStructureReason::TemplateLoopSourceNotConst,
                        loop_span,
                    )
                    .into());
                };
                let source_pieces = source_projection.ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::ConstantEvaluation,
                        "TIR fold: slot-loop source projection lost its pieces.",
                    )
                })?;
                let body_output = if stream {
                    output_state.construction_output()
                } else {
                    aggregate_output
                };
                let mut body_state =
                    FoldOutputState::for_output(body_output, 0, fold_context, fold_input);
                let level = fold_context.open_slot_loops;
                let mut projected_bindings = Vec::new();
                if let Some(item) = &bindings.item {
                    projected_bindings.push(TemplateFoldBinding {
                        path: item.id,
                        value: TemplateBindingValue::LoopItem { level },
                    });
                }
                if let Some(index) = &bindings.index {
                    projected_bindings.push(TemplateFoldBinding {
                        path: index.id,
                        value: TemplateBindingValue::LoopIndex { level },
                    });
                }
                let previous_bindings = fold_context.push_bindings(projected_bindings)?;
                fold_context.open_slot_loops = level + 1;
                let body_result = fold_tir_node_into_buffer(
                    body_id,
                    &mut body_state,
                    fold_context,
                    fold_input,
                    insertion,
                );
                fold_context.open_slot_loops = level;
                fold_context.restore_bindings(previous_bindings);
                body_result?;
                output_state.merge_provenance(&body_state.provenance)?;
                if let Some(reason) = body_state.refusal.take() {
                    output_state.refusal = Some(reason);
                    return Ok(());
                }
                let body_pieces = body_state.projection_pieces.take().unwrap_or_default();
                output_state.append_slot_loop(
                    slot_source.key,
                    ConstructionOutput::Ordered {
                        collection_type: slot_source.collection_type,
                        element_type: slot_source.element_type,
                    },
                    source_pieces,
                    bindings.item.as_ref().map(|binding| binding.id),
                    bindings.index.as_ref().map(|binding| binding.id),
                    slot_source.value_lane,
                    slot_source.step,
                    body_pieces,
                    loop_span,
                )?;
                return Ok(());
            }
            let source_result =
                fold_slot_loop_source(slot_source.source, fold_context, fold_input)?;
            let TemplateFoldResult {
                emission,
                provenance,
                refusal,
                ..
            } = source_result;
            output_state.merge_provenance(&provenance)?;
            if let Some(reason) = refusal {
                output_state.refusal = Some(reason);
                return Ok(());
            }
            let not_const_source = || {
                templates::invalid_template_structure(
                    InvalidTemplateStructureReason::TemplateLoopSourceNotConst,
                    loop_span,
                )
            };
            enum SlotLoopSourceItems {
                Folded(Vec<ConstValueId>),
                Live(Vec<TirOrderedValue>),
                Text(StringId, PlainTextCursor),
            }
            let mut source_items = match emission {
                TemplateEmission::NoOutput if reads_text => SlotLoopSourceItems::Folded(Vec::new()),
                TemplateEmission::Output(value) if reads_text => {
                    match concrete_payload_text(
                        &ConstValuePayload::String(value),
                        fold_input.receiver_span.or(loop_span),
                        ConstStringRequirement::CharacterObservation,
                        fold_context.string_table,
                    ) {
                        Ok(Some(text)) => {
                            SlotLoopSourceItems::Text(text, PlainTextCursor::default())
                        }
                        Ok(None) => return Err(not_const_source().into()),
                        Err(diagnostic) => {
                            output_state.refusal = Some(
                                ConstantFoldRefusalReason::StructuralTextUnavailable(diagnostic),
                            );
                            return Ok(());
                        }
                    }
                }
                TemplateEmission::Collection { items, .. } => match items {
                    OrderedTemplateItems::Folded(items) => {
                        SlotLoopSourceItems::Folded(items.values)
                    }
                    OrderedTemplateItems::Live(items) => SlotLoopSourceItems::Live(items),
                },
                _ => return Err(not_const_source().into()),
            };
            let source_len = match &source_items {
                SlotLoopSourceItems::Folded(values) => values.len(),
                SlotLoopSourceItems::Live(values) => values.len(),
                SlotLoopSourceItems::Text(text, _) => {
                    fold_context.string_table.resolve(*text).chars().count()
                }
            };
            output_state.record_selected_provenance(&provenance)?;
            // The applying site supplied the elements, so it owns the limit. Every reference
            // to an imported wrapper shares one rebuilt loop node and its first reference's span.
            let step = i128::from(slot_source.step.get());
            let mut cursor = ConstCollectionCursor::new(
                source_len,
                step,
                fold_context.template_const_loop_iteration_limit,
                None,
                fold_input.receiver_span.or(loop_span),
            )?;
            let estimated_iterations = estimated_collection_iteration_count(
                source_len,
                step,
                fold_context.template_const_loop_iteration_limit,
            );
            let estimated_aggregate = bounded_output_estimate(
                estimate_loop_aggregate_bytes(body_estimate, estimated_iterations),
                fold_context.template_output_limits.as_ref(),
            );
            let mut aggregate_state = FoldOutputState::for_output(
                aggregate_output,
                estimated_aggregate,
                fold_context,
                fold_input,
            );
            while let Some(index) = cursor.next_index()? {
                let item_value = match &mut source_items {
                    SlotLoopSourceItems::Folded(values) => {
                        let value = *values.get(index).ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::ConstantEvaluation,
                                "TIR fold: slot-loop source index left the folded collection.",
                            )
                        })?;
                        let value_type = fold_context
                            .const_values
                            .metadata(value)
                            .ok_or_else(|| {
                                InfrastructureFailure::internal(
                                    CompilerStage::ConstantEvaluation,
                                    "TIR fold: slot-loop source item lost its constant metadata.",
                                )
                            })?
                            .type_id;
                        let item_expression = fold_context
                            .expression_builder
                            .constant(value, value_type, loop_span, ValueMode::ImmutableOwned)?
                            .id();
                        Some(TemplateBindingValue::Folded(item_expression))
                    }
                    SlotLoopSourceItems::Text(..) if bindings.item.is_none() => None,
                    SlotLoopSourceItems::Text(text, cursor) => Some(text_scalar_binding(
                        *text,
                        cursor,
                        index,
                        fold_context,
                        loop_span,
                    )?),
                    SlotLoopSourceItems::Live(values) => {
                        if bindings.item.is_none() {
                            None
                        } else {
                            let value = *values.get(index).ok_or_else(|| {
                                InfrastructureFailure::internal(
                                    CompilerStage::ConstantEvaluation,
                                    "TIR fold: slot-loop source index left the live collection.",
                                )
                            })?;
                            let item = fold_context
                                .required_call_rewriter
                                .as_mut()
                                .and_then(|execution| execution.body_rewriter())
                                .ok_or_else(|| {
                                    InfrastructureFailure::internal(
                                        CompilerStage::ConstantEvaluation,
                                        "TIR fold: slot-loop live source lost its executor.",
                                    )
                                })?
                                .ordered_item(
                                    value,
                                    loop_span,
                                    &provenance,
                                    TirSiteInputs {
                                        expression_builder: fold_context.expression_builder,
                                        const_values: fold_context.const_values,
                                        string_table: fold_context.string_table,
                                        source_scope: fold_context.source_scope,
                                        bindings: &[],
                                    },
                                )?;
                            output_state.record_selected_provenance(&item.provenance)?;
                            Some(TemplateBindingValue::Live(item))
                        }
                    }
                };
                add_ast_counter(AstCounter::TemplateFoldLoopIterations, 1);
                let iteration_bindings = build_collection_iteration_bindings(
                    bindings,
                    item_value,
                    index,
                    &provenance,
                    fold_context.expression_builder,
                    fold_context.const_values,
                )?;
                let iteration_output = if stream {
                    &mut *output_state
                } else {
                    &mut aggregate_state
                };
                enter(fold_context, iteration_output)?;
                if iteration_output.refusal.is_some() {
                    break;
                }
                fold_tir_loop_iteration(
                    body_id,
                    iteration_bindings,
                    fold_context,
                    iteration_output,
                    fold_input,
                    insertion,
                )?;
                if iteration_output.refusal.is_some() {
                    break;
                }
            }
            (aggregate_state, estimated_aggregate)
        }
    };

    // Visited bodies can contribute provenance even when they emit no output.
    output_state.merge_provenance(&aggregate_state.provenance)?;
    if let Some(reason) = aggregate_state.refusal.take() {
        output_state.refusal = Some(reason);
        return Ok(());
    }

    if !entered {
        return prove_skipped_body(fold_input.view, body_id, aggregate_wrapper, fold_context)
            .map_err(FoldInterrupt::from);
    }
    if stream {
        return Ok(());
    }

    if !aggregate_state.emitted_output {
        // A loop body can be composition-only (an unresolved guard): it renders nothing but
        // its projection pieces still belong at the loop's authored position, or a projected
        // wrapper would lose the nested guard. Slots mark emitted output, so only pieces that
        // deliberately avoid output reach this arm.
        //
        // A marker-only wrapper adds nothing, so skipping it already matches applying it.
        if let Some(wrapper_node_id) = aggregate_wrapper
            && !aggregate_wrapper_is_marker_only(store, wrapper_node_id)
            && let Some(pieces) = aggregate_state.projection_pieces.as_deref()
        {
            reject_guard_across_skipped_wrapper(pieces)?;
        }
        output_state.append_owned_pieces(aggregate_state.projection_pieces)?;
        return Ok(());
    }

    // Until an application fills the iterations' slots, nothing decides whether the head
    // renders. Keep the head apart, around a marker for the aggregate.
    let open_aggregate = match (&mut aggregate_state.projection_pieces, aggregate_wrapper) {
        (Some(pieces), Some(wrapper))
            if ProjectedOutput::of(pieces) == ProjectedOutput::Open
                && !aggregate_wrapper_is_marker_only(store, wrapper) =>
        {
            Some(std::mem::replace(
                pieces,
                vec![FoldedConstTemplatePiece::LoopAggregate],
            ))
        }
        _ => None,
    };
    let mut open_wrapper = open_aggregate.is_some().then(|| {
        FoldOutputState::for_output(
            output_state.construction_output(),
            0,
            fold_context,
            fold_input,
        )
    });
    let wrapper_output = open_wrapper.as_mut().unwrap_or(&mut *output_state);

    if let Some(head) = head {
        // The head consumes its aggregate even if no visible occurrence
        // replays it. Guards inside the aggregate still own their own reads.
        if !aggregate_state.provenance.is_empty()
            && let Some(pieces) = &aggregate_state.projection_pieces
        {
            wrapper_output.record_capture_reads(pieces)?;
        }
        // A forwarded slot can contain an enclosing loop's marker. Bind the
        // completed value by identity, not by whichever insertion is nearest.
        let sources;
        let parent = if let Some((prefix, replay)) = captured {
            append_template_result_to_buffer(prefix, wrapper_output, fold_context)?;
            sources = replay;
            Some(&sources)
        } else {
            fold_input.slot_replay
        };
        let aggregate =
            build_emission_from_buffer(aggregate_state, estimated_aggregate, fold_context);
        prove_folded_capacity(&aggregate.emission, head.aggregate, loop_span, fold_context)?;
        let mut replay = SlotFoldReplay::new(parent);
        replay.aggregate = Some((head.marker, &aggregate));
        fold_tir_node_into_buffer(
            head.receiver,
            wrapper_output,
            fold_context,
            &FoldTraversalInput {
                slot_replay: Some(&replay),
                ..*fold_input
            },
            insertion,
        )?;
    } else {
        let actual_aggregate_len = aggregate_state.output_buffer.len();
        record_tir_fold_output_estimate_miss(actual_aggregate_len, estimated_aggregate);
        let aggregate_projection = aggregate_state.projection_pieces.take();
        let aggregate_text = aggregate_state.into_const_string_value(fold_context.string_table);
        record_tir_fold_output_intern(actual_aggregate_len);

        if let Some(wrapper_node_id) = aggregate_wrapper {
            fold_tir_aggregate_wrapper(
                wrapper_node_id,
                &aggregate_text,
                aggregate_projection.as_deref(),
                wrapper_output,
                fold_context,
                fold_input,
            )?;
        } else {
            wrapper_output.append_owned_pieces(aggregate_projection)?;
            wrapper_output.append_emission_value(&aggregate_text, fold_context.string_table);
            wrapper_output.emitted_output = true;
        }
    }

    if let (Some(aggregate), Some(wrapper)) = (open_aggregate, open_wrapper) {
        let wrapper = build_emission_from_buffer(wrapper, 0, fold_context);
        output_state.append_loop_head(
            aggregate_output,
            aggregate,
            wrapper,
            loop_span,
            fold_context.string_table,
        )?;
    }
    Ok(())
}

/// Returns whether a loop aggregate wrapper adds nothing around the aggregate output.
///
/// WHAT: true when the wrapper is the `AggregateOutput` marker, possibly under single-child
///       sequences left by receiver application.
/// WHY: a loop without head content still owns a wrapper subtree; refusing guards through it
///      would reject ordinary `[loop ...: [if from ...]]` receivers for no lost output.
fn aggregate_wrapper_is_marker_only(store: &TemplateIrStore, wrapper: TemplateIrNodeId) -> bool {
    match store.get_node(wrapper).map(|node| &node.kind) {
        Some(TemplateIrNodeKind::AggregateOutput) => true,
        Some(TemplateIrNodeKind::Sequence { children }) => {
            matches!(children.as_slice(), [only] if aggregate_wrapper_is_marker_only(store, *only))
        }
        _ => false,
    }
}

fn fold_tir_loop_iteration(
    body_id: TemplateIrNodeId,
    iteration_bindings: Vec<TemplateFoldBinding>,
    fold_context: &mut TirFoldContext<'_>,
    aggregate_state: &mut FoldOutputState,
    fold_input: &FoldTraversalInput<'_, '_>,
    insertion: FoldInsertion<'_>,
) -> FoldStep<()> {
    charge_template_iteration(fold_context)?;
    let previous_bindings_len = fold_context.push_bindings(iteration_bindings)?;
    if aggregate_state.is_ordered() {
        let result = fold_tir_node_into_buffer(
            body_id,
            aggregate_state,
            fold_context,
            fold_input,
            insertion,
        );
        fold_context.restore_bindings(previous_bindings_len);
        return result;
    }
    let folded_result = fold_tir_node(body_id, fold_context, fold_input, insertion);
    fold_context.restore_bindings(previous_bindings_len);

    let emission = folded_result?;
    let TemplateFoldResult {
        emission,
        provenance,
        projection_pieces,
        refusal,
    } = emission;
    if let Some(reason) = refusal {
        aggregate_state.refusal = Some(reason);
        return Ok(());
    }

    aggregate_state.merge_provenance(&provenance)?;
    aggregate_state.append_owned_pieces(projection_pieces)?;

    match emission {
        TemplateEmission::NoOutput => Ok(()),
        TemplateEmission::Output(output) => {
            aggregate_state.append_emission_value(&output, fold_context.string_table);
            aggregate_state.emitted_output = true;
            Ok(())
        }
        TemplateEmission::Collection { .. } => Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "An ordered iteration reached a text loop reducer.",
        )
        .into()),
    }
}
