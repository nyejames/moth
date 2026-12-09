//! Normalized call argument and result execution.
//!
//! WHAT: checks granular argument accesses, keeps their capabilities open through CallEffect and
//!       binds call results to dynamic storage while preserving source provenance relationships.
//! WHY: calls have no reservation object in the normalized IR, so the oracle models their current
//!      interval semantics directly.

use super::OracleLimitReason;
use super::conflicts;
use super::execute::{
    AccessExecutionResult, EventExecutionResult, OracleExecutionContext, execute_access,
    finish_definition_transition, oracle_error, require_call, require_origin, require_place,
    require_use,
};
use super::state::{CapabilitySource, DefinitionEventKind, DefinitionRole, RuntimeAccessTarget};
use crate::compiler_frontend::analysis::borrow_checker::problem::{
    AccessKind, BorrowProblem, CallArgument, CallEffect, CallId, CallResultProvenance, Event,
    EventKind, OriginKind, PlaceId,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn execute_call_argument<'a>(
    context: &mut OracleExecutionContext<'a, '_>,
    event: &Event,
    call: CallId,
    index: u32,
    argument: &CallArgument,
) -> Result<EventExecutionResult<'a>, InfrastructureFailure> {
    require_place(context.problem, argument.place, "call argument place")?;
    let use_row = require_use(context.problem, argument.use_id, "call argument")?;
    if use_row.point != event.point || use_row.place != argument.place {
        return Err(oracle_error(format!(
            "call argument use {:?} does not match event {:?}",
            argument.use_id, event.id
        )));
    }
    let expected_access = use_row.kind.access_kind();
    if expected_access != argument.access {
        return Err(oracle_error(format!(
            "call argument use {:?} has access {:?}, expected {:?}",
            argument.use_id, argument.access, expected_access
        )));
    }
    let effect = find_call_effect(context.problem, call).ok_or_else(|| {
        oracle_error(format!(
            "call argument {:?} has no matching CallEffect for call {:?}",
            argument.use_id, call
        ))
    })?;
    let expected_argument = effect.arguments.get(index as usize).ok_or_else(|| {
        oracle_error(format!(
            "call argument index {} is outside call {:?}",
            index, call
        ))
    })?;
    if expected_argument != argument {
        return Err(oracle_error(format!(
            "call argument {} does not match its CallEffect row for call {:?}",
            index, call
        )));
    }
    let carries_into_activation = argument.access == AccessKind::Shared
        && effect
            .arguments
            .iter()
            .any(|argument| argument.reserve_then_activate);

    let result = execute_access(context, event, argument.use_id)?;
    let problem = context.problem;
    let state = &mut *context.state;
    let trace = &mut *context.trace;
    let trace_index = context.trace_index;
    let bounds = context.bounds;
    match result {
        AccessExecutionResult::RuntimeConflict(witness) => {
            Ok(EventExecutionResult::RuntimeConflict(witness))
        }
        AccessExecutionResult::Inconclusive(reason) => {
            Ok(EventExecutionResult::Inconclusive(reason))
        }
        AccessExecutionResult::Continue => {
            let resolved = match state.resolve_place(
                problem,
                context.place_index,
                argument.place,
                bounds.max_dynamic_generations,
            )? {
                Ok(Some(resolved)) => resolved,
                Ok(None) => {
                    return Err(oracle_error(format!(
                        "call argument place {:?} became unavailable after access",
                        argument.place
                    )));
                }
                Err(reason) => return Ok(EventExecutionResult::Inconclusive(reason)),
            };
            let capability_id = state.issue_capability(
                argument.access,
                resolved.target,
                BTreeSet::from([argument.place]),
                trace_index,
                event.id,
                if argument.reserve_then_activate {
                    CapabilitySource::CallReservation(call)
                } else {
                    CapabilitySource::CallArgument(call)
                },
            )?;
            trace.record_issue(trace_index, capability_id);
            trace.record_exercise(trace_index, capability_id);
            if carries_into_activation {
                let carried = conflicts::carried_shared_targets(
                    problem,
                    state,
                    argument.place,
                    capability_id,
                    trace_index,
                );
                for target in carried {
                    let id = state.issue_capability(
                        AccessKind::Shared,
                        target,
                        BTreeSet::from([argument.place]),
                        trace_index,
                        event.id,
                        CapabilitySource::CallArgument(call),
                    )?;
                    trace.record_issue(trace_index, id);
                }
            }
            Ok(EventExecutionResult::Continue)
        }
    }
}

pub(super) fn execute_call_effect<'a>(
    context: &mut OracleExecutionContext<'a, '_>,
    event: &Event,
    effect: &CallEffect,
) -> Result<EventExecutionResult<'a>, InfrastructureFailure> {
    let problem = context.problem;
    let trace_index = context.trace_index;
    let bounds = context.bounds;
    let call = require_call(problem, effect.call, "call effect")?;
    verify_granular_arguments(problem, effect)?;
    context
        .state
        .extend_call_capabilities(effect.call, trace_index);
    let activates = effect
        .arguments
        .iter()
        .any(|argument| argument.reserve_then_activate);
    if activates {
        context
            .trace
            .activate_call_reservations(trace_index, &context.state.capabilities);
    }
    if (call.opaque_stores || activates)
        && let Ok(Some(witness)) = conflicts::find_interval_conflict(
            problem,
            context.trace.entries(),
            &context.state.capabilities,
        )
    {
        return Ok(EventExecutionResult::RuntimeConflict(witness));
    }
    if call.opaque_stores {
        return Ok(EventExecutionResult::Inconclusive(
            OracleLimitReason::OpaqueCallStores { call: effect.call },
        ));
    }

    // Capture every incoming provenance relationship before any destination is replaced.
    let mut argument_targets = BTreeMap::new();
    for result in &effect.results {
        let origin = require_origin(problem, result.origin, "call result origin")?;
        if let OriginKind::CallResult {
            provenance: CallResultProvenance::AliasParams(indices),
            ..
        } = &origin.kind
            && !argument_targets.contains_key(&result.origin)
        {
            let targets = match resolve_alias_params_arguments(context, effect, indices)? {
                Ok(targets) => targets,
                Err(reason) => return Ok(EventExecutionResult::Inconclusive(reason)),
            };
            argument_targets.insert(result.origin, targets);
        }
    }
    // A shared normalized origin is conservative result-alias evidence, not independent slots.
    let mut generations = BTreeMap::new();
    for result in &effect.results {
        let destination = result.destination;
        let result_place = destination.place();
        let place_row = require_place(problem, result_place, "call result place")?;
        let origin = require_origin(problem, result.origin, "call result origin")?;
        let OriginKind::CallResult {
            call: origin_call,
            provenance,
        } = &origin.kind
        else {
            return Err(oracle_error(format!(
                "call result origin {:?} is not a CallResult origin",
                result.origin
            )));
        };
        if *origin_call != effect.call {
            return Err(oracle_error(format!(
                "call result origin {:?} belongs to {:?}, not {:?}",
                result.origin, origin_call, effect.call
            )));
        }

        // The independent static four-way provenance dispatch is at boracle/origins.rs:1547.
        // Independence contract: boracle/oracle/mod.rs:5-6 and docs/developer-docs/memory-management/boracle/boracle-operational-oracle.mtf:22; differential evidence: boracle/tests/differential.rs:21-32.
        let target = match provenance {
            CallResultProvenance::Fresh => {
                // As with the value-producing events the write-through check precedes the
                // generation allocation, so an alias-backed result cannot consume the bound.
                if let Some(target) =
                    context
                        .state
                        .write_through_target(problem, context.place_index, destination)?
                {
                    let transition = context.state.apply_definition_transition(
                        problem,
                        context.place_index,
                        destination,
                        DefinitionEventKind::Value,
                        DefinitionRole::Slot {
                            current: target.node,
                        },
                        trace_index,
                    )?;
                    finish_definition_transition(context, &transition);
                    continue;
                }
                let generation = if let Some(generation) = generations.get(&result.origin) {
                    *generation
                } else {
                    let generation = match context
                        .state
                        .issue_generation(bounds.max_dynamic_generations)
                    {
                        Ok(generation) => generation,
                        Err(reason) => return Ok(EventExecutionResult::Inconclusive(reason)),
                    };
                    generations.insert(result.origin, generation);
                    generation
                };
                let transition = context.state.apply_definition_transition(
                    problem,
                    context.place_index,
                    destination,
                    DefinitionEventKind::Value,
                    DefinitionRole::Slot {
                        current: generation,
                    },
                    trace_index,
                )?;
                finish_definition_transition(context, &transition);
                transition.target().clone()
            }
            CallResultProvenance::AliasParams(_) => {
                // A write-through result ignores its incoming value, but every argument remains a
                // validated input and its provenance relationship is still emitted by the reference.
                if let Some(target) =
                    context
                        .state
                        .write_through_target(problem, context.place_index, destination)?
                {
                    let transition = context.state.apply_definition_transition(
                        problem,
                        context.place_index,
                        destination,
                        DefinitionEventKind::Value,
                        DefinitionRole::Slot {
                            current: target.node,
                        },
                        trace_index,
                    )?;
                    finish_definition_transition(context, &transition);
                    let source_targets = &argument_targets[&result.origin];
                    issue_call_result_provenance(context, event, result_place, source_targets)?;
                    continue;
                }

                let source_targets = &argument_targets[&result.origin];
                let generation = if let Some(generation) = generations.get(&result.origin) {
                    *generation
                } else {
                    let generation = match context
                        .state
                        .issue_generation(bounds.max_dynamic_generations)
                    {
                        Ok(generation) => generation,
                        Err(reason) => return Ok(EventExecutionResult::Inconclusive(reason)),
                    };
                    generations.insert(result.origin, generation);
                    generation
                };
                let transition = context.state.apply_definition_transition(
                    problem,
                    context.place_index,
                    destination,
                    DefinitionEventKind::Value,
                    DefinitionRole::Slot {
                        current: generation,
                    },
                    trace_index,
                )?;
                finish_definition_transition(context, &transition);
                issue_call_result_provenance(context, event, result_place, source_targets)?;
                transition.target().clone()
            }
            CallResultProvenance::Alias(origins) => {
                return Ok(EventExecutionResult::Inconclusive(
                    OracleLimitReason::CallResultAliasOrigins {
                        call: effect.call,
                        origins: origins.clone(),
                    },
                ));
            }
            CallResultProvenance::Unknown(reason) => {
                return Ok(EventExecutionResult::Inconclusive(
                    OracleLimitReason::CallResultUnknown {
                        call: effect.call,
                        reason: *reason,
                    },
                ));
            }
        };
        // The pending entry is bound to the exact generation the transition above just installed:
        // only the confirming binding write to the result place consumes it, and the state layer rejects any
        // other event that retires or replaces that place first (`apply_definition_transition`,
        // `end_holders`). Keeping that binding is what keeps the confirming write's exemptions in
        // `execute_access` from suppressing detection through a stale entry.
        //
        // The builder emits call results and their confirming writes into local root places.
        // Projected operation fixtures have no such confirmation, so they register no pending entry.
        if place_row.projections.is_empty() {
            context
                .state
                .pending_call_results
                .insert(result_place, target);
        }
    }
    Ok(EventExecutionResult::Continue)
}

fn resolve_alias_params_arguments<'a>(
    context: &mut OracleExecutionContext<'a, '_>,
    effect: &CallEffect,
    parameter_indices: &[usize],
) -> Result<Result<Vec<RuntimeAccessTarget>, OracleLimitReason>, InfrastructureFailure> {
    let problem = context.problem;
    let place_index = context.place_index;
    let bounds = context.bounds;
    let mut source_targets = Vec::with_capacity(parameter_indices.len());
    for parameter_index in parameter_indices {
        let argument = effect.arguments.get(*parameter_index).ok_or_else(|| {
            oracle_error(format!(
                "call result references argument {} outside call {:?}",
                parameter_index, effect.call
            ))
        })?;
        require_place(problem, argument.place, "call result argument place")?;
        let source = match context.state.resolve_place(
            problem,
            place_index,
            argument.place,
            bounds.max_dynamic_generations,
        )? {
            Ok(Some(source)) => source,
            Ok(None) => {
                return Err(oracle_error(format!(
                    "call result argument place {:?} is unavailable",
                    argument.place
                )));
            }
            Err(reason) => return Ok(Err(reason)),
        };
        source_targets.push(source.target);
    }
    Ok(Ok(source_targets))
}

fn issue_call_result_provenance(
    context: &mut OracleExecutionContext<'_, '_>,
    event: &Event,
    result_place: PlaceId,
    source_targets: &[RuntimeAccessTarget],
) -> Result<(), InfrastructureFailure> {
    for source_target in source_targets {
        let capability_id = context.state.issue_capability(
            AccessKind::Shared,
            source_target.clone(),
            BTreeSet::from([result_place]),
            context.trace_index,
            event.id,
            CapabilitySource::Provenance,
        )?;
        context
            .trace
            .record_issue(context.trace_index, capability_id);
    }
    Ok(())
}

fn verify_granular_arguments(
    problem: &BorrowProblem,
    effect: &CallEffect,
) -> Result<(), InfrastructureFailure> {
    let mut found = vec![false; effect.arguments.len()];
    for event in problem.events() {
        let EventKind::CallArgument {
            call,
            index,
            argument,
        } = &event.kind
        else {
            continue;
        };
        if *call != effect.call {
            continue;
        }
        let Some(expected) = effect.arguments.get(*index as usize) else {
            return Err(oracle_error(format!(
                "call argument index {} is outside CallEffect {:?}",
                index, effect.call
            )));
        };
        if expected != argument {
            return Err(oracle_error(format!(
                "call argument {} does not match CallEffect {:?}",
                index, effect.call
            )));
        }
        found[*index as usize] = true;
    }
    if found.iter().any(|found| !found) {
        return Err(oracle_error(format!(
            "call {:?} has a missing granular argument event",
            effect.call
        )));
    }
    Ok(())
}

struct CallEffectRow<'a> {
    arguments: &'a [CallArgument],
}

fn find_call_effect<'a>(problem: &'a BorrowProblem, call: CallId) -> Option<CallEffectRow<'a>> {
    problem.events().iter().find_map(|event| {
        let EventKind::CallEffect(effect) = &event.kind else {
            return None;
        };
        (effect.call == call).then_some(CallEffectRow {
            arguments: &effect.arguments,
        })
    })
}
