//! Retained value-producing receiver constructs.
//!
//! WHAT: holds one value block whose nested statement bodies still contain numeric continuations,
//!       together with the exact constructor routing that built it, and rebuilds that block once
//!       the enclosing body root resumes those bodies.
//! WHY: a value block is an expression over statement bodies. Its bodies share the enclosing
//!      function's inference boundary, so the block cannot be built at its receiving site; the
//!      retained record keeps the authored inputs and the block's own form so completion re-runs
//!      the existing constructor, slot inference and closure checks exactly once at the root.

use crate::compiler_frontend::ast::ast_nodes::{AstNode, MatchExhaustiveness};
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::directive_wait::DirectiveFrame;
use crate::compiler_frontend::ast::expressions::error::{ExpressionParseError, NumericDeferral};
use crate::compiler_frontend::ast::expressions::expression_rpn::{
    ExpressionRpnItem, single_operand,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, OwnedExpr,
};
use crate::compiler_frontend::ast::generic_functions::IfGenericRequestRanges;
use crate::compiler_frontend::ast::numeric_construction::{
    BodyDraft, BodyEntry, DeferredArmPattern, DeferredBody, DeferredConstruct, DeferredExpression,
    DeferredExpressionCompletion, DeferredExpressionSuffix, DeferredIf, DeferredMatch,
    DeferredMatchArm, MultiBindProducerFact, NumericConstructionState, NumericContinuation,
    PendingMultiBindProducer, StatementExpression, pending_multi_bind_producer_kind,
    retained_known_shape,
};
use crate::compiler_frontend::ast::statements::branching::{
    DeferredMatchBodyReceiver, ResumedMatchBlock, continue_deferred_match, resume_deferred_match,
};
use crate::compiler_frontend::ast::statements::control_flow_exits::{
    ControlFlowExitScratch, ControlFlowExitSummary, analyze_control_flow_exits_in_scratch,
};
use crate::compiler_frontend::ast::statements::value_production::completeness::visit_reachable_then_values;
use crate::compiler_frontend::ast::statements::value_production::multi_bind::finalize_inferred_value_block;
use crate::compiler_frontend::ast::statements::value_production::types::{
    ActiveValueProductionTarget, ParsedReceiverValue, ProducedValues, ThenValueSlot,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::ValueReceiverContext;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::type_coercion::parse_context::{CastDestination, ExpectedType};
use crate::compiler_frontend::value_mode::ValueMode;

use super::block_body::ValueBlockBranchBody;
use super::block_if::{BlockValueIfFinishInput, finish_block_value_if};
use super::full_match::{ValueMatchFinishInput, finish_full_value_match};

/// Which value-producing constructor owns one retained block.
///
/// WHAT: names the authored form together with every input the form's constructor needs.
/// WHY: each form runs a different closure check, result-slot inference and expression builder;
///      keeping the form explicit lets completion call the same constructor the parse path used.
#[derive(Debug, Clone)]
// The form lives inside the already-boxed `DeferredValueBlock` (`DeferredExpression::ValueBlock`),
// so its variant size is paid once per retained block; boxing the large variants would add a
// second allocation per block.
#[allow(clippy::large_enum_variant)]
pub(crate) enum DeferredValueBlockForm {
    /// Block or inline Bool predicate (including an ordered decision's first test).
    If {
        condition: StatementExpression,
        then_body: ValueBlockBranchBody,
        else_body: ValueBlockBranchBody,
        generic_request_ranges: IfGenericRequestRanges,
    },
    /// Inline single-predicate match.
    SinglePredicate {
        scrutinee: StatementExpression,
        /// The committed pattern: ready, or retained until the subject type is selected.
        pattern: DeferredArmPattern,
        guard: Option<StatementExpression>,
        then_body: ValueBlockBranchBody,
        else_body: ValueBlockBranchBody,
    },
    /// Full or binary block match at a closed receiver.
    ///
    /// WHY: a pending subject, pattern, guard or arm body keeps the whole match until the body
    ///      root has selected every numeric origin's type; the value finish then runs once through
    ///      `finish_full_value_match`, sharing completeness and slot inference with the parse path.
    FullMatch { match_block: DeferredMatch },
}

/// One retained value-producing block.
///
/// WHAT: the authored form inputs plus the receiving routing that must survive until completion.
/// WHY: result-slot inference, arity and receiver-aware coercion are authored decisions, so the
///      completion session must re-run them with the same target instead of inventing slots.
#[derive(Debug, Clone)]
pub(crate) struct DeferredValueBlock {
    pub(crate) form: DeferredValueBlockForm,
    pub(crate) span: Option<SourceSpan>,
    pub(crate) target: ActiveValueProductionTarget,
    /// The receiving slots a resumed multi-bind completed for this inferred block.
    ///
    /// WHAT: `None` until a multi-bind resumes the retained block, which then records the type each
    ///       target resolved to.
    /// WHY: a dead `then` group must materialise at its resolved slot. Inference never reads these
    ///      slots and still uses only the reachable producers in `target`.
    pub(crate) resolved_slot_types: Option<Vec<TypeId>>,
}

impl DeferredValueBlock {
    /// Read real producer facts for each slot before a retained multi-bind block completes.
    ///
    /// WHAT: collects ready expression types and retained `then` recipe/ID routes from every
    ///       reachable producing branch, including nested deferred `if` and match bodies.
    /// WHY: the multi-bind target must be visible at its authored position, while the value block
    ///      and every producer expression still complete once through their existing owners.
    pub(crate) fn multi_bind_producer_facts(
        &self,
        state: &NumericConstructionState,
        expressions: &AstExpressionBuilder,
        constants: &ConstValueStore,
    ) -> Result<Vec<Vec<MultiBindProducerFact>>, ExpressionParseError> {
        let mut slots = (0..self.target.expected_value_count())
            .map(|_| Vec::new())
            .collect::<Vec<_>>();
        match &self.form {
            DeferredValueBlockForm::If {
                then_body,
                else_body,
                ..
            }
            | DeferredValueBlockForm::SinglePredicate {
                then_body,
                else_body,
                ..
            } => {
                collect_branch_producers(then_body, state, expressions, constants, &mut slots)?;
                collect_branch_producers(else_body, state, expressions, constants, &mut slots)?;
            }
            DeferredValueBlockForm::FullMatch { match_block } => {
                collect_match_producers(match_block, state, expressions, constants, &mut slots)?;
            }
        }
        Ok(slots)
    }
}

fn collect_branch_producers(
    body: &ValueBlockBranchBody,
    state: &NumericConstructionState,
    expressions: &AstExpressionBuilder,
    constants: &ConstValueStore,
    slots: &mut [Vec<MultiBindProducerFact>],
) -> Result<(), ExpressionParseError> {
    match body {
        ValueBlockBranchBody::Nodes { nodes, .. } => visit_reachable_then_values(
            nodes,
            &mut |values| collect_ready_producers(values, expressions, slots),
            expressions,
            constants,
        ),
        ValueBlockBranchBody::Draft(body) => {
            collect_deferred_body_producers(body, state, expressions, constants, slots).map(|_| ())
        }
    }
}

fn collect_ready_producers(
    values: &ProducedValues,
    expressions: &AstExpressionBuilder,
    slots: &mut [Vec<MultiBindProducerFact>],
) -> Result<(), ExpressionParseError> {
    for (index, expression) in values.expressions.iter().enumerate() {
        if let Some(slot) = slots.get_mut(index) {
            slot.push(MultiBindProducerFact::Known(
                expressions
                    .view(*expression)?
                    .require_single(ValueReceiverContext::Then)?,
            ));
        }
    }
    Ok(())
}

fn collect_retained_then_producers(
    continuation_id: crate::compiler_frontend::ast::numeric_construction::NumericContinuationId,
    continuation: &crate::compiler_frontend::ast::statements::value_production::ThenValueContinuation,
    expressions: &AstExpressionBuilder,
    slots: &mut [Vec<MultiBindProducerFact>],
) -> Result<(), ExpressionParseError> {
    for (index, value) in continuation.values.iter().enumerate() {
        let Some(slot) = slots.get_mut(index) else {
            continue;
        };
        match value {
            ThenValueSlot::Pending(StatementExpression::Built(expression))
            | ThenValueSlot::Completed(expression) => {
                slot.push(MultiBindProducerFact::Known(
                    expressions
                        .view(*expression)?
                        .require_single(ValueReceiverContext::Then)?,
                ));
            }
            ThenValueSlot::Pending(StatementExpression::Retained(deferred)) => {
                if let Some(type_id) = retained_single_result_type(&deferred.items, expressions)? {
                    slot.push(MultiBindProducerFact::Known(type_id));
                } else {
                    slot.push(MultiBindProducerFact::Pending(PendingMultiBindProducer {
                        continuation: continuation_id,
                        value_index: index,
                        kind: pending_multi_bind_producer_kind(&deferred.items),
                        span: deferred.span,
                        shape: retained_known_shape(&deferred.items),
                    }));
                }
            }
            ThenValueSlot::Taken => {
                return Err(InfrastructureFailure::internal(CompilerStage::AstConstruction,
                    "multi-bind producer discovery reached a `then` value already owned by completion",
                )
                .into());
            }
        }
    }
    Ok(())
}

fn retained_single_result_type(
    items: &[ExpressionRpnItem],
    expressions: &AstExpressionBuilder,
) -> Result<Option<TypeId>, ExpressionParseError> {
    let result = match single_operand(items) {
        Some(ExpressionRpnItem::Operand(expression)) => Some(
            expressions
                .view(*expression)?
                .require_single(ValueReceiverContext::Then)?,
        ),
        Some(ExpressionRpnItem::PendingNumericCall { call, .. }) => {
            call.single_success_return_type_id()
        }
        Some(ExpressionRpnItem::PendingNumericCast {
            destination: CastDestination::Concrete { target_type_id, .. },
            ..
        }) => Some(*target_type_id),
        _ => None,
    };
    Ok(result)
}

fn collect_deferred_body_producers(
    body: &DeferredBody,
    state: &NumericConstructionState,
    expressions: &AstExpressionBuilder,
    constants: &ConstValueStore,
    slots: &mut [Vec<MultiBindProducerFact>],
) -> Result<ControlFlowExitSummary, ExpressionParseError> {
    let mut exits = ControlFlowExitSummary::FALLS_THROUGH;
    let mut scratch = ControlFlowExitScratch::default();
    for entry in &body.draft.entries {
        if !exits.can_fall_through {
            break;
        }
        let statement_exits = match entry {
            BodyEntry::Node(node) => {
                visit_reachable_then_values(
                    std::slice::from_ref(node),
                    &mut |values| collect_ready_producers(values, expressions, slots),
                    expressions,
                    constants,
                )?;
                analyze_control_flow_exits_in_scratch(
                    std::slice::from_ref(node),
                    expressions.store(),
                    Some(constants),
                    &mut scratch,
                )
            }
            BodyEntry::Pending(id) => {
                collect_pending_continuation_producers(*id, state, expressions, constants, slots)?
            }
        };
        exits = exits.then_sequence(statement_exits);
    }
    Ok(exits)
}

fn collect_pending_continuation_producers(
    id: crate::compiler_frontend::ast::numeric_construction::NumericContinuationId,
    state: &NumericConstructionState,
    expressions: &AstExpressionBuilder,
    constants: &ConstValueStore,
    slots: &mut [Vec<MultiBindProducerFact>],
) -> Result<ControlFlowExitSummary, ExpressionParseError> {
    if let Some(continuation) = state.continuation_then_values(id) {
        collect_retained_then_producers(id, continuation, expressions, slots)?;
        return Ok(ControlFlowExitSummary::PRODUCES_VALUE);
    }
    let continuation = state.continuation(id).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "multi-bind producer discovery addressed a continuation outside its body domain",
        )
    })?;
    match continuation {
        NumericContinuation::ThenValue(_) => Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "a live `then` continuation was not exposed through its producer-slot accessor",
        )
        .into()),
        NumericContinuation::Return(_) => Ok(ControlFlowExitSummary::RETURNS_TO_CALLER),
        NumericContinuation::Construct(construct) => {
            collect_construct_producers(construct, state, expressions, constants, slots)
        }
        _ => Ok(ControlFlowExitSummary::FALLS_THROUGH),
    }
}

fn collect_construct_producers(
    construct: &DeferredConstruct,
    state: &NumericConstructionState,
    expressions: &AstExpressionBuilder,
    constants: &ConstValueStore,
    slots: &mut [Vec<MultiBindProducerFact>],
) -> Result<ControlFlowExitSummary, ExpressionParseError> {
    match construct {
        DeferredConstruct::If(deferred) => {
            collect_if_producers(deferred, state, expressions, constants, slots)
        }
        DeferredConstruct::Match(deferred) => {
            collect_match_exits_and_producers(deferred, state, expressions, constants, slots)
        }
        // The deferred loop body is not walked, so a reachable break cannot be ruled out here.
        // Keep the post-loop continuation reachable for producer collection.
        DeferredConstruct::Loop(_) => Ok(ControlFlowExitSummary::FALLS_THROUGH),
        DeferredConstruct::Scope { body, .. } => {
            collect_deferred_body_producers(body, state, expressions, constants, slots)
        }
    }
}

fn collect_if_producers(
    deferred: &DeferredIf,
    state: &NumericConstructionState,
    expressions: &AstExpressionBuilder,
    constants: &ConstValueStore,
    slots: &mut [Vec<MultiBindProducerFact>],
) -> Result<ControlFlowExitSummary, ExpressionParseError> {
    let then_exits =
        collect_deferred_body_producers(&deferred.then_body, state, expressions, constants, slots)?;
    let else_exits = match &deferred.else_body {
        Some(body) => collect_deferred_body_producers(body, state, expressions, constants, slots)?,
        None => ControlFlowExitSummary::FALLS_THROUGH,
    };
    Ok(then_exits.union(else_exits))
}

fn collect_match_exits_and_producers(
    deferred: &DeferredMatch,
    state: &NumericConstructionState,
    expressions: &AstExpressionBuilder,
    constants: &ConstValueStore,
    slots: &mut [Vec<MultiBindProducerFact>],
) -> Result<ControlFlowExitSummary, ExpressionParseError> {
    let mut exits = None;
    for arm in &deferred.arms {
        let arm_exits =
            collect_deferred_body_producers(&arm.body, state, expressions, constants, slots)?;
        exits = Some(exits.map_or(arm_exits, |existing: ControlFlowExitSummary| {
            existing.union(arm_exits)
        }));
    }
    if let Some(default) = &deferred.default {
        let default_exits =
            collect_deferred_body_producers(default, state, expressions, constants, slots)?;
        exits = Some(exits.map_or(default_exits, |existing| existing.union(default_exits)));
    }
    Ok(exits.unwrap_or(ControlFlowExitSummary::FALLS_THROUGH))
}

fn collect_match_producers(
    deferred: &DeferredMatch,
    state: &NumericConstructionState,
    expressions: &AstExpressionBuilder,
    constants: &ConstValueStore,
    slots: &mut [Vec<MultiBindProducerFact>],
) -> Result<(), ExpressionParseError> {
    for arm in &deferred.arms {
        collect_deferred_body_producers(&arm.body, state, expressions, constants, slots)?;
    }
    if let Some(default) = &deferred.default {
        collect_deferred_body_producers(default, state, expressions, constants, slots)?;
    }
    Ok(())
}

/// The operand item and authored span a retained value block contributes to its position.
///
/// WHAT: a receiving site splices this as the one retained item of its own position fragment.
/// WHY: the site owns the position's expectation and value mode, so it must be able to wrap a
///      retained block into its own lane without the receiver guessing that context.
#[derive(Debug, Clone)]
pub(crate) struct RetainedValueBlock {
    pub(crate) item: ExpressionRpnItem,
    pub(crate) span: Option<SourceSpan>,
}

impl RetainedValueBlock {
    /// Wrap one retained value block as the operand item of its receiving position.
    pub(crate) fn value_block(block: DeferredValueBlock, span: Option<SourceSpan>) -> Self {
        Self {
            item: ExpressionRpnItem::PendingNumericExpression {
                expression: Box::new(DeferredExpression::ValueBlock(Box::new(block))),
                span,
            },
            span,
        }
    }

    /// Raise the deferral that hands this retained block to the enclosing body root.
    ///
    /// WHAT: splices the block's single retained item into the receiving position's deferral with
    ///       the position's authored value mode.
    /// WHY: the block's bodies hold the numeric continuations, and the block is the position's
    ///      whole authored syntax, so the position hands it to the root verbatim instead of
    ///      guessing a typed value — one splice shape shared by every receiving lane.
    pub(crate) fn into_deferral(self, value_mode: &ValueMode) -> ExpressionParseError {
        ExpressionParseError::NumericDeferral(Box::new(NumericDeferral {
            items: vec![self.item],
            expected: ExpectedType::Infer,
            value_mode: value_mode.to_owned(),
            span: self.span,
            suffix: DeferredExpressionSuffix::None,
            complete_fragment: true,
        }))
    }
}

/// Rebuild one retained value block at the enclosing body root.
///
/// WHAT: resolves the form's retained predicates and bodies, re-runs the form's constructor with
///       the authored receiving target, finishes mixed-slot inference when the receiver asked for
///       it, and returns the finished expression.
/// WHY: the block's bodies and produced values only become concrete once the body root has
///      selected every numeric origin's type; rebuilding through the same constructor keeps one
///      inference and one closure check for both the parse-time and the resumed path.
pub(crate) fn complete_deferred_value_block<'env>(
    block: Box<DeferredValueBlock>,
    completion: &mut impl DeferredExpressionCompletion<'env>,
) -> Result<OwnedExpr, ExpressionParseError> {
    let DeferredValueBlock {
        form,
        span,
        target,
        resolved_slot_types,
    } = *block;
    let mut frame = NumericValueBlockFrame {
        span,
        target,
        resolved_slot_types,
        phase: NumericValueBlockPhase::Match,
    };
    match form {
        DeferredValueBlockForm::If {
            condition,
            then_body,
            else_body,
            generic_request_ranges,
        } => {
            let result = completion.resolve_statement_expression(condition);
            frame.phase = NumericValueBlockPhase::Condition {
                then_body,
                else_body,
                generic_request_ranges,
            };
            continue_value_condition(frame, result, completion)
        }
        DeferredValueBlockForm::SinglePredicate {
            scrutinee,
            pattern,
            guard,
            then_body,
            else_body,
        } => {
            let scope = then_body.scope();
            let match_block = DeferredMatch {
                scrutinee,
                arms: vec![DeferredMatchArm {
                    pattern,
                    guard,
                    body: branch_into_deferred(then_body),
                }],
                default: Some(branch_into_deferred(else_body)),
                exhaustiveness: MatchExhaustiveness::HasDefault,
                span,
                scope,
            };
            complete_value_match(frame, match_block, completion)
        }
        DeferredValueBlockForm::FullMatch { match_block } => {
            complete_value_match(frame, match_block, completion)
        }
    }
}

/// Retains the exact receiver and only the unfinished value-block position.
pub(crate) struct NumericValueBlockFrame {
    span: Option<SourceSpan>,
    target: ActiveValueProductionTarget,
    resolved_slot_types: Option<Vec<TypeId>>,
    phase: NumericValueBlockPhase,
}

enum NumericValueBlockPhase {
    Condition {
        then_body: ValueBlockBranchBody,
        else_body: ValueBlockBranchBody,
        generic_request_ranges: IfGenericRequestRanges,
    },
    Then {
        condition: OwnedExpr,
        then_scope: PathId,
        else_body: ValueBlockBranchBody,
        generic_request_ranges: IfGenericRequestRanges,
    },
    Else {
        condition: OwnedExpr,
        then_scope: PathId,
        else_scope: PathId,
        then_body: Vec<AstNode>,
        generic_request_ranges: IfGenericRequestRanges,
    },
    Match,
}

impl NumericValueBlockFrame {
    fn contract(&self) -> Option<&[TypeId]> {
        (!self.target.result_type_ids.is_empty())
            .then_some(self.target.result_type_ids.as_slice())
            .or(self.resolved_slot_types.as_deref())
    }
}

fn branch_into_deferred(body: ValueBlockBranchBody) -> DeferredBody {
    match body {
        ValueBlockBranchBody::Draft(body) => body,
        ValueBlockBranchBody::Nodes { nodes, scope } => {
            let mut draft = BodyDraft::new();
            draft.extend_nodes(nodes);
            DeferredBody { draft, scope }
        }
    }
}

pub(crate) fn resume_deferred_value_block<'env>(
    frame: NumericValueBlockFrame,
    completion: &mut impl DeferredExpressionCompletion<'env>,
) -> Result<OwnedExpr, ExpressionParseError> {
    match &frame.phase {
        NumericValueBlockPhase::Condition { .. } => {
            let result = completion.resume_template_operand();
            continue_value_condition(frame, result, completion)
        }
        NumericValueBlockPhase::Then { .. } | NumericValueBlockPhase::Else { .. } => {
            let result = completion.resume_deferred_body_with_expectations(frame.contract());
            continue_value_body(frame, result, completion)
        }
        NumericValueBlockPhase::Match => {
            let nested = completion
                .session_services()
                .context
                .directive_frame_if(|frame| matches!(frame, DirectiveFrame::NumericMatch(_)));
            let Some(DirectiveFrame::NumericMatch(nested)) = nested else {
                return Err(DirectiveFrame::wrong_owner().into());
            };
            let result = continue_deferred_match(
                *nested,
                DeferredMatchBodyReceiver::Own(frame.contract()),
                completion,
            );
            finish_value_match(frame, result, completion)
        }
    }
}

fn retain_value_block<T>(
    result: Result<T, ExpressionParseError>,
    frame: NumericValueBlockFrame,
) -> Result<(T, NumericValueBlockFrame), ExpressionParseError> {
    match result {
        Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
            wait.frames
                .push(DirectiveFrame::NumericValueBlock(Box::new(frame)));
            Err(ExpressionParseError::DirectiveOperand(wait))
        }
        result => Ok((result?, frame)),
    }
}

fn continue_value_condition<'env>(
    frame: NumericValueBlockFrame,
    result: Result<OwnedExpr, ExpressionParseError>,
    completion: &mut impl DeferredExpressionCompletion<'env>,
) -> Result<OwnedExpr, ExpressionParseError> {
    let (condition, mut frame) = retain_value_block(result, frame)?;
    let NumericValueBlockPhase::Condition {
        then_body,
        else_body,
        generic_request_ranges,
    } = std::mem::replace(&mut frame.phase, NumericValueBlockPhase::Match)
    else {
        return Err(DirectiveFrame::wrong_owner().into());
    };
    let then_scope = then_body.scope();
    let result = resolve_branch_body(then_body, frame.contract(), completion);
    frame.phase = NumericValueBlockPhase::Then {
        condition,
        then_scope,
        else_body,
        generic_request_ranges,
    };
    continue_value_body(frame, result, completion)
}

fn continue_value_body<'env>(
    frame: NumericValueBlockFrame,
    result: Result<Vec<AstNode>, ExpressionParseError>,
    completion: &mut impl DeferredExpressionCompletion<'env>,
) -> Result<OwnedExpr, ExpressionParseError> {
    let (body, mut frame) = retain_value_block(result, frame)?;
    match std::mem::replace(&mut frame.phase, NumericValueBlockPhase::Match) {
        NumericValueBlockPhase::Then {
            condition,
            then_scope,
            else_body,
            generic_request_ranges,
        } => {
            let else_scope = else_body.scope();
            let result = resolve_branch_body(else_body, frame.contract(), completion);
            frame.phase = NumericValueBlockPhase::Else {
                condition,
                then_scope,
                else_scope,
                then_body: body,
                generic_request_ranges,
            };
            continue_value_body(frame, result, completion)
        }
        NumericValueBlockPhase::Else {
            condition,
            then_scope,
            else_scope,
            then_body,
            generic_request_ranges,
        } => {
            let mut target = frame.target;
            let needs_slot_inference = target.needs_slot_inference();
            let expected_result_type_ids = std::mem::take(&mut target.result_type_ids);
            let services = completion.session_services();
            let finished = finish_block_value_if(BlockValueIfFinishInput {
                condition: condition.id(),
                then_body,
                else_body: body,
                then_scope,
                else_scope,
                span: frame.span,
                generic_request_ranges,
                expected_result_type_ids,
                receiver_kind: target.receiver_kind,
                needs_slot_inference,
                expression_builder: services.expression_builder,
                const_values: services.const_values,
            })?;
            finish_value_block(target, finished, completion)
        }
        _ => Err(DirectiveFrame::wrong_owner().into()),
    }
}

fn complete_value_match<'env>(
    frame: NumericValueBlockFrame,
    match_block: DeferredMatch,
    completion: &mut impl DeferredExpressionCompletion<'env>,
) -> Result<OwnedExpr, ExpressionParseError> {
    let result = resume_deferred_match(
        match_block,
        DeferredMatchBodyReceiver::Own(frame.contract()),
        completion,
    );
    finish_value_match(frame, result, completion)
}

fn finish_value_match<'env>(
    frame: NumericValueBlockFrame,
    result: Result<ResumedMatchBlock, ExpressionParseError>,
    completion: &mut impl DeferredExpressionCompletion<'env>,
) -> Result<OwnedExpr, ExpressionParseError> {
    let (resumed, frame) = retain_value_block(result, frame)?;
    let mut target = frame.target;
    let needs_slot_inference = target.needs_slot_inference();
    let expected_result_type_ids = std::mem::take(&mut target.result_type_ids);
    let services = completion.session_services();
    let finished = finish_full_value_match(ValueMatchFinishInput {
        scrutinee: resumed.scrutinee,
        arms: resumed.arms,
        default: resumed.default,
        exhaustiveness: resumed.exhaustiveness,
        span: frame.span.or(resumed.span),
        expected_result_type_ids,
        receiver_kind: target.receiver_kind,
        needs_slot_inference,
        expression_builder: services.expression_builder,
        const_values: services.const_values,
    })?;
    finish_value_block(target, finished, completion)
}

fn finish_value_block<'env>(
    target: ActiveValueProductionTarget,
    finished: ParsedReceiverValue,
    completion: &mut impl DeferredExpressionCompletion<'env>,
) -> Result<OwnedExpr, ExpressionParseError> {
    match finished {
        ParsedReceiverValue::Complete(expression) => Ok(expression),
        ParsedReceiverValue::NeedsSlotInference { block, span } => {
            let target_count = target.expected_arity.ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "a resumed value block asked for slot inference without an authored arity",
                )
            })?;
            let services = completion.session_services();
            finalize_inferred_value_block(
                block,
                span,
                &target.known_slot_types,
                target_count,
                services.type_interner,
                services.expression_builder,
                services.const_values,
            )
        }
        ParsedReceiverValue::Retained(_) => Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "a resumed value block retained itself instead of completing",
        )
        .into()),
    }
}

fn resolve_branch_body<'env>(
    body: ValueBlockBranchBody,
    contract: Option<&[TypeId]>,
    completion: &mut impl DeferredExpressionCompletion<'env>,
) -> Result<Vec<AstNode>, ExpressionParseError> {
    match body {
        ValueBlockBranchBody::Nodes { nodes, .. } => Ok(nodes),
        ValueBlockBranchBody::Draft(body) => {
            completion.resolve_deferred_body_with_expectations(body, contract)
        }
    }
}
