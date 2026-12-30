//! Waiting is local to the enclosing call's arguments and their contextual fields.
//! The retained expressions own source positions and request tickets; there is no second graph.
//! An unresolved call contributes neither a type nor a numeric origin. Once its
//! parent has an exact parameter shape, one worklist pass supplies success slots.

use super::calls::{GenericCallExpectedContext, verify_retained_propagation_error};
use super::diagnostics::cannot_infer_generic_function_arguments;
use super::numeric_origins::{
    GenericErrorReturn, GenericNumericSignatureInput, apply_linked_symbolic_literal_receivers,
    link_one,
};
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::expressions::call_argument::ParameterSlot;
use crate::compiler_frontend::ast::expressions::call_arguments::expected_type_for_resolved_parameter;
use crate::compiler_frontend::ast::expressions::call_validation::{
    ExpectedParameterType, ParameterExpectation,
};
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_rpn::{
    ExpressionRpnItem, single_operand, single_operand_mut,
};
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::field_access::{
    RetainedBuiltinStep, RetainedOperandContinuation, RetainedPostfixStep,
};
use crate::compiler_frontend::ast::numeric_construction::{
    DeferredCall, DeferredCallArgument, DeferredExpression, DeferredExpressionSuffix,
    StatementExpression, binding_known_shape, register_ordered_direct_reference_witness,
    single_direct_pending_reference,
};
use crate::compiler_frontend::ast::numeric_known_shape::{
    KnownShape, KnownShapeId, register_ordered_shape_witness,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::instrumentation::ast_counters::{AstCounter, increment_ast_counter};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringId;
use crate::compiler_frontend::type_coercion::parse_context::ExpectedType;
use std::collections::VecDeque;
use std::ops::Range;

#[derive(Clone, Debug)]
pub(crate) struct WaitingArgument {
    pub(super) missing: Vec<StringId>,
    // Authored index in the retained arguments, which do not change until this call wakes.
    pub(super) blocking_argument: Option<usize>,
    pub(super) owned_producers: Range<usize>,
    pub(super) error_shape: Option<KnownShapeId>,
}

/// Only a whole unresolved argument can consume a slot. Keep the operation on
/// its original owner rather than turning a byte read into a generic function.
pub(crate) enum WaitingCall<C, B> {
    Call(C),
    ByteRead(B),
}

type WaitingRef<'a> = WaitingCall<&'a DeferredCall, &'a RetainedBuiltinStep>;
type WaitingMut<'a> = WaitingCall<&'a mut DeferredCall, &'a mut RetainedBuiltinStep>;

impl WaitingMut<'_> {
    pub(super) fn as_ref(&self) -> WaitingRef<'_> {
        match self {
            Self::Call(call) => WaitingCall::Call(call),
            Self::ByteRead(step) => WaitingCall::ByteRead(step),
        }
    }
}

fn waiting(call: &DeferredCall) -> bool {
    match call {
        DeferredCall::Generic(call) => call.waiting.is_some(),
        DeferredCall::Custom(call) => call.type_id.is_none(),
        _ => false,
    }
}

/// Only a whole argument through transparent groups and one authored `?`
/// can forward a receiving slot. The retained suffix still owns evaluation.
fn is_option_propagation(payload: &RetainedOperandContinuation) -> bool {
    matches!(
        payload.suffix,
        DeferredExpressionSuffix::OptionalPropagate { .. }
    ) && payload.steps.is_empty()
        && payload.invalid_member.is_none()
}

pub(crate) fn waiting_call(items: &[ExpressionRpnItem]) -> Option<WaitingRef<'_>> {
    let mut operand = single_operand(items)?;
    if let ExpressionRpnItem::PendingNumericExpression { expression, .. } = operand {
        operand = match expression.as_ref() {
            DeferredExpression::CatchHandler(handler) => {
                let StatementExpression::Retained(protected) = &handler.handled else {
                    return None;
                };
                single_operand(&protected.items)?
            }
            DeferredExpression::OperandContinuation(payload) if is_option_propagation(payload) => {
                single_operand(&payload.operand)?
            }
            DeferredExpression::OperandContinuation(_) => operand,
            _ => return None,
        };
    }
    match operand {
        ExpressionRpnItem::PendingNumericCall { call, .. } if waiting(call) => {
            Some(WaitingCall::Call(call))
        }
        ExpressionRpnItem::PendingNumericExpression { expression, .. } => {
            let DeferredExpression::OperandContinuation(payload) = expression.as_ref() else {
                return None;
            };
            match payload.steps.last()? {
                RetainedPostfixStep::Builtin(step) if step.waiting_byte_read() => {
                    Some(WaitingCall::ByteRead(step))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

pub(super) fn dependent(
    argument: &mut DeferredCallArgument,
) -> Option<(Option<ParameterSlot>, WaitingMut<'_>, bool)> {
    let DeferredCallArgument::Retained { shape, expression } = argument else {
        return None;
    };
    let (call, propagates_option) = waiting_call_mut(&mut expression.items)?;
    Some((shape.parameter_slot, call, propagates_option))
}

/// Only the protected success operand can receive a slot, never its catch fallback.
fn success_operand_mut(items: &mut [ExpressionRpnItem]) -> Option<(&mut ExpressionRpnItem, bool)> {
    let operand = single_operand_mut(items)?;
    let wrapped = matches!(&*operand, ExpressionRpnItem::PendingNumericExpression { expression, .. }
        if matches!(expression.as_ref(), DeferredExpression::CatchHandler(_))
        || matches!(expression.as_ref(), DeferredExpression::OperandContinuation(payload) if is_option_propagation(payload)));
    if !wrapped {
        return Some((operand, false));
    }
    let ExpressionRpnItem::PendingNumericExpression { expression, .. } = operand else {
        return None;
    };
    match expression.as_mut() {
        DeferredExpression::CatchHandler(handler) => {
            let StatementExpression::Retained(protected) = &mut handler.handled else {
                return None;
            };
            Some((single_operand_mut(&mut protected.items)?, false))
        }
        DeferredExpression::OperandContinuation(payload) => {
            Some((single_operand_mut(&mut payload.operand)?, true))
        }
        _ => None,
    }
}

pub(crate) fn waiting_call_mut(items: &mut [ExpressionRpnItem]) -> Option<(WaitingMut<'_>, bool)> {
    let (operand, propagates_option) = success_operand_mut(items)?;
    let call = match operand {
        ExpressionRpnItem::PendingNumericCall { call, .. } if waiting(call) => {
            WaitingCall::Call(call.as_mut())
        }
        ExpressionRpnItem::PendingNumericExpression { expression, .. } => {
            let DeferredExpression::OperandContinuation(payload) = expression.as_mut() else {
                return None;
            };
            let RetainedPostfixStep::Builtin(step) = payload.steps.last_mut()? else {
                return None;
            };
            if !step.waiting_byte_read() {
                return None;
            }
            WaitingCall::ByteRead(step.as_mut())
        }
        _ => return None,
    };
    Some((call, propagates_option))
}

pub(super) fn waiting_argument_call(argument: &DeferredCallArgument) -> Option<WaitingRef<'_>> {
    match argument {
        DeferredCallArgument::Retained { expression, .. } => waiting_call(&expression.items),
        _ => None,
    }
}

/// Blame the first producer that still needs a receiving slot. A constructor
/// owns that requirement independently of anything inside its payload.
pub(crate) fn missing_call(
    mut call: WaitingRef<'_>,
    environment: &TypeEnvironment,
    paths: &PathInternerFork,
) -> ExpressionParseError {
    loop {
        match call {
            WaitingCall::ByteRead(step) => return step.missing_read_type(),
            WaitingCall::Call(DeferredCall::Custom(constructor)) => {
                return constructor.missing_receiver(environment, paths);
            }
            WaitingCall::Call(DeferredCall::Generic(generic)) => {
                let waiting = generic.waiting.as_ref().expect("unresolved success slot");
                if let Some(index) = waiting.blocking_argument {
                    call = waiting_argument_call(&generic.arguments[index])
                        .expect("a recorded blocker remains waiting until its parent wakes");
                    continue;
                }
                return cannot_infer_generic_function_arguments(
                    paths.component(generic.template.function_path),
                    waiting.missing.clone(),
                    generic.call_span,
                )
                .into();
            }
            _ => unreachable!("only a generic call or constructor can require a slot"),
        }
    }
}

/// Visit each retained edge only after its parent has exact argument slots.
/// Copy the receiving type, not the expression: evaluation stays in source order.
pub(crate) type WaitingQueue<'a> = VecDeque<(WaitingMut<'a>, TypeId, bool)>;

fn enqueue<'a>(
    queue: &mut WaitingQueue<'a>,
    arguments: &'a mut [DeferredCallArgument],
    expectations: &[ParameterExpectation],
    environment: &TypeEnvironment,
    paths: &PathInternerFork,
) -> Result<(), ExpressionParseError> {
    for (slot, call, propagates) in arguments.iter_mut().filter_map(dependent) {
        let Some(ExpectedParameterType::Known(receiver)) = slot
            .and_then(|s| expectations.get(s.index()))
            .map(|p| &p.expected_type)
        else {
            return Err(missing_call(call.as_ref(), environment, paths));
        };
        queue.push_back((call, *receiver, propagates));
    }
    Ok(())
}

/// A catch handles failure but leaves the protected success slot in place. Forward only
/// through its whole producer, never through a fallback or an operand of a larger recipe.
pub(crate) fn receive_linked_result(
    items: &mut [ExpressionRpnItem],
    receiver: TypeId,
    context: &ScopeContext,
    environment: &TypeEnvironment,
) -> Result<(), ExpressionParseError> {
    if !context.generic_template_validation {
        return Ok(());
    }
    if let Some((ExpressionRpnItem::PendingNumericCall { call, .. }, false)) =
        success_operand_mut(items)
        && let DeferredCall::Generic(call) = call.as_mut()
    {
        apply_linked_symbolic_literal_receivers(call, &[Some(receiver)], context, environment)?;
    }
    Ok(())
}

pub(crate) fn resume_arguments(
    arguments: &mut [DeferredCallArgument],
    expectations: &[ParameterExpectation],
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &AstExpressionBuilder,
    path_fork: &PathInternerFork,
) -> Result<(), ExpressionParseError> {
    let mut queue = VecDeque::new();
    enqueue(
        &mut queue,
        arguments,
        expectations,
        type_interner.environment(),
        path_fork,
    )?;
    while let Some((call, receiver, propagates_option)) = queue.pop_front() {
        increment_ast_counter(AstCounter::GenericArgumentWakeups);
        let call = match call {
            WaitingCall::ByteRead(step) => {
                step.supply_read_type(receiver, context, type_interner)?;
                continue;
            }
            WaitingCall::Call(call) => call,
        };
        if let DeferredCall::Custom(constructor) = call {
            let environment = type_interner.environment_mut_for_derived_types();
            constructor.supply_receiver(receiver, context, environment, path_fork)?;
            // Numeric payloads may receive the application; they cannot select it.
            for argument in &mut constructor.arguments {
                if matches!(argument, DeferredCallArgument::Retained { expression, .. }
                    if waiting_call(&expression.items).is_some())
                {
                    enqueue(
                        &mut queue,
                        std::slice::from_mut(argument),
                        &constructor.expectations,
                        environment,
                        path_fork,
                    )?;
                    continue;
                }
                let (shape, expression, producer) = match argument {
                    DeferredCallArgument::Ready(_) => continue,
                    DeferredCallArgument::Retained { shape, expression } => {
                        (shape, Some(expression), None)
                    }
                    DeferredCallArgument::Forward {
                        shape, producer, ..
                    } => (shape, None, Some(*producer)),
                };
                let Some(ExpectedParameterType::Known(field)) = shape
                    .parameter_slot
                    .and_then(|slot| constructor.expectations.get(slot.index()))
                    .map(|p| &p.expected_type)
                else {
                    continue;
                };
                if let Some(origin) = shape.origin_shape {
                    let mut state = context.numeric_state_mut();
                    // A bare read keeps its binding's recipe policy even when its enclosing
                    // argument lives in the forward registry.
                    let fragment = expression.as_deref().or_else(|| {
                        producer.and_then(|id| state.pending_forward_producer_fragment(id))
                    });
                    if let Some(fragment) = fragment {
                        if let Some(reference) = single_direct_pending_reference(&fragment.items) {
                            let receiver =
                                if binding_known_shape(&state, reference.binding).is_some() {
                                    *field
                                } else {
                                    environment.option_inner_type(*field).unwrap_or(*field)
                                };
                            register_ordered_direct_reference_witness(
                                &mut state,
                                environment,
                                &reference,
                                receiver,
                                shape.order,
                            );
                        } else {
                            register_ordered_shape_witness(
                                &mut state,
                                environment,
                                origin,
                                *field,
                                shape.value_span,
                                shape.order,
                            );
                            super::numeric_origins::set_forward_destinations(
                                &mut state,
                                environment,
                                origin,
                                *field,
                                &shape.producers,
                            );
                        }
                    }
                }
                if let Some(expression) = expression {
                    receive_linked_result(&mut expression.items, *field, context, environment)?;
                    if let Some(ExpressionRpnItem::PendingNumericExpression {
                        expression: deferred,
                        ..
                    }) = single_operand_mut(&mut expression.items)
                        && let DeferredExpression::WaitingFieldLiteral(literal) = deferred.as_mut()
                    {
                        literal.register_receivers(
                            *field,
                            context,
                            environment,
                            expression_builder,
                            &mut queue,
                        )?;
                        expression.expected = ExpectedType::Known(*field);
                    } else if matches!(expression.expected, ExpectedType::Infer) {
                        expression.expected =
                            expected_type_for_resolved_parameter(*field, environment);
                    }
                }
            }
            continue;
        }
        let DeferredCall::Generic(call) = call else {
            unreachable!("only generic calls and constructors wait")
        };
        let expected = if propagates_option {
            crate::compiler_frontend::ast::expressions::option_propagation::option_propagation_operand_receiver(receiver,context,type_interner.environment_mut_for_derived_types())
        } else {
            receiver
        };
        call.expected_result_type_ids = Some(Box::new([expected]));
        let waiting = call.waiting.take().expect("one wakeup per argument");
        let waiting_error_shape = waiting.error_shape;
        let linked = link_one(GenericNumericSignatureInput {
            template: &call.template,
            arguments: &mut call.arguments,
            expectations: &mut call.parameter_expectations,
            expected_context: GenericCallExpectedContext::ImmediateResult(&[expected]),
            context,
            type_interner,
            expression_builder,
            path_fork,
            call_span: call.call_span,
            owned_producers: waiting.owned_producers,
            known_receiver_shape: None,
        })?;
        call.result_shapes = linked.result_shapes;
        if let Some(pending) = waiting_error_shape {
            // Publish only the node this waiting call owns. An independently
            // bound error can refer to another call's capture.
            let mut state = context.numeric_state_mut();
            let resolved = match linked.error_return {
                Some(GenericErrorReturn::Concrete(type_id)) => KnownShape::Concrete {
                    type_id,
                    span: call.call_span,
                },
                Some(GenericErrorReturn::Retained(shape)) => state.shape(shape),
                None => crate::compiler_bug!(
                    CompilerStage::AstConstruction,
                    "a waiting generic call lost its declared error"
                ),
            };
            state.resolve_waiting_error_shape(pending, resolved);
        }
        call.error_return = linked.error_return;
        if let Some(GenericErrorReturn::Concrete(error)) = call.error_return {
            verify_retained_propagation_error(
                &call.authored_handling,
                Some(error),
                context,
                type_interner.environment(),
            )?;
        }
        if linked.has_waiting_arguments {
            enqueue(
                &mut queue,
                &mut call.arguments,
                &call.parameter_expectations,
                type_interner.environment(),
                path_fork,
            )?;
        }
    }
    Ok(())
}
