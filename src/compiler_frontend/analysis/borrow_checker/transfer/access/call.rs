//! Operation dispatch and selected call-lane orchestration.

#[cfg(test)]
mod tests;

use super::super::call_publication::{
    CapturedCallBatch, CapturedDestination, CapturedEdit, CapturedLane, CapturedPost,
    CapturedResult, apply_captured_call_batch_from,
};
use super::super::call_semantics::{ArgEffect, CallReturns, resolve_call_semantics};
use super::super::facts::Demand;
use super::call_capture::{
    CallActuals, EntryCapture, capture_typed_actuals, qualified_ordered_factor,
};
use super::call_match::{account_permissions, match_call_actuals};
use super::call_opaque::{CallLane, Inputs, capture_native_post};
use super::call_sparse::{SparseCall, prepare_sparse_actuals};
use super::collection::{
    CallStorage, call_receiver_allocs, capture_builtin_store, capture_encoded_bytes,
    capture_typed_builtin_element_batch, map_call_arguments,
};
use super::operands::{
    CallArgumentTransfer, call_argument_value_roots, call_check_context, check_call_arguments,
    evaluate_call_operands, record_cell_permission, record_projected_holder,
    record_referent_permission, root_permission_already_checked, writes_entry_storage,
};
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckError;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::places::AddressSet;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::publication::EntryFamilies;
use crate::compiler_frontend::analysis::borrow_checker::state::roots::RootSet;
use crate::compiler_frontend::analysis::borrow_checker::state::store::TypedStore;
use crate::compiler_frontend::analysis::borrow_checker::state::{CapturedValue, DependencySet};
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::{
    CallTransferContext, check_local_update_access, layer, require_initialized_update_target,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::{InlineVec, InvokeLane};
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::hir_side_table::{CallOperandDispatch, HirLocalOriginKind};
use crate::compiler_frontend::hir::ids::{HirValueId, LocalId};
use crate::compiler_frontend::hir::statements::{CallOperandSiteId, HirLocalDestination};
use crate::compiler_frontend::hir::terminators::{HirFallibleOperation, HirTerminator};
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};
use crate::compiler_frontend::public_call_summary::typed::lane::{
    Lane, OrderedFactor, ReturningFactor,
};
use crate::compiler_frontend::public_call_summary::typed::{PortId, TypedCallAllocationFacts};
use std::borrow::Cow;
use std::rc::Rc;

/// Evaluate operation inputs before the outgoing edge retires the previous destinations.
pub(super) fn transfer_invoke(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    terminator: &HirTerminator,
) -> Result<(), BorrowCheckError> {
    let HirTerminator::Invoke {
        operation,
        success_results,
        error_result,
        ..
    } = terminator
    else {
        return Err(input
            .context
            .diagnostics
            .internal_error("Non-Invoke terminator reached operation transfer"));
    };
    let context = input.context;
    let results = success_results
        .iter()
        .copied()
        .map(HirLocalDestination::Define);
    let site = input.dispatch_site(CallOperandDispatch::Terminator(input.block_id));
    match operation {
        HirFallibleOperation::Call { target, args } => transfer_target_call(
            input,
            target,
            context.expressions.values(*args),
            results,
            CallResultTransfer::Edge(*error_result),
            site,
        ),
        HirFallibleOperation::MapOp { op, receiver, args } => {
            let arguments = map_call_arguments(*op, *receiver, context.expressions.values(*args));
            transfer_call_arguments_and_result(
                input,
                &arguments,
                results,
                CallReturns::Fresh,
                CallResultTransfer::Edge(*error_result),
                CallStorage::for_map_op(*op),
                site,
            )
        }
        _ => {
            let transfer = CallResultTransfer::Edge(*error_result);
            let mut operands = operation.operands(context.expressions);
            // Non-call operations have at most two operands and need no argument buffer.
            let Some(first) = operands.next() else {
                return transfer_plain_operation(input, [], results, transfer);
            };
            match operands.next() {
                Some(second) => transfer_plain_operation(input, [first, second], results, transfer),
                None => transfer_plain_operation(input, [first], results, transfer),
            }
        }
    }
}

/// Apply one terminating call's argument effects before the block diverges.
///
/// WHAT: resolves the ordinary call-target contract and transfers every evaluated argument
///       with no result destinations.
/// WHY: a declared Never call has ordinary argument access and optional final-use effects but
///      produces no value, so no result local, return alias or post-call state may be created.
pub(super) fn transfer_never_call(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    target: &CallTarget,
    args: &[HirValueId],
) -> Result<(), BorrowCheckError> {
    let site = input.dispatch_site(CallOperandDispatch::Terminator(input.block_id));
    transfer_target_call(
        input,
        target,
        args,
        std::iter::empty(),
        CallResultTransfer::Diverges,
        site,
    )
}

pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn transfer_immediate_call(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    target: &CallTarget,
    args: &[HirValueId],
    results: &[HirLocalDestination],
    site: Option<CallOperandSiteId>,
) -> Result<(), BorrowCheckError> {
    transfer_target_call(
        input,
        target,
        args,
        results.iter().copied(),
        CallResultTransfer::Immediate,
        site,
    )
}

fn transfer_target_call(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    target: &CallTarget,
    args: &[HirValueId],
    results: impl Iterator<Item = HirLocalDestination> + Clone,
    result_transfer: CallResultTransfer,
    site: Option<CallOperandSiteId>,
) -> Result<(), BorrowCheckError> {
    let semantics = resolve_call_semantics(input.context, target, args.len())?;
    if input.stats.schedule_only && !matches!(semantics.returns(), CallReturns::Summary(_)) {
        input.consume_schedule_only(site)?;
        if matches!(result_transfer, CallResultTransfer::Diverges) {
            input.stats.diverges = true;
        }
        return Ok(());
    }
    let arguments: InlineVec<_> = args
        .iter()
        .copied()
        .zip(semantics.arg_effects())
        .map(|(argument, effect)| CallArgumentTransfer { argument, effect })
        .collect();
    let returns = semantics.returns();
    if let Some(summary) = semantics.user_summary() {
        return transfer_typed_user_call(
            input,
            &arguments,
            results,
            summary.return_alias.facts(),
            result_transfer,
            site,
        );
    }
    transfer_call_arguments_and_result(
        input,
        &arguments,
        results,
        returns,
        result_transfer,
        CallStorage::for_target(target),
        site,
    )
}

pub(super) fn transfer_plain_operation<const N: usize>(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    operands: [HirValueId; N],
    results: impl Iterator<Item = HirLocalDestination> + Clone,
    transfer: CallResultTransfer,
) -> Result<(), BorrowCheckError> {
    transfer_call_arguments_and_result(
        input,
        &operands.map(|argument| CallArgumentTransfer {
            argument,
            effect: ArgEffect::SharedBorrow,
        }),
        results,
        CallReturns::Fresh,
        transfer,
        CallStorage::Plain,
        None,
    )
}

#[derive(Clone, Copy)]
pub(super) enum CallResultTransfer {
    Immediate,
    Edge(crate::compiler_frontend::hir::ids::LocalId),
    Diverges,
}

pub(super) fn transfer_call_arguments_and_result(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    args: &[CallArgumentTransfer],
    results: impl Iterator<Item = HirLocalDestination> + Clone,
    returns: CallReturns<'_>,
    result_transfer: CallResultTransfer,
    storage: CallStorage,
    site: Option<CallOperandSiteId>,
) -> Result<(), BorrowCheckError> {
    if input.stats.schedule_only {
        input.consume_schedule_only(site)?;
        return Ok(());
    }
    let any_mutable = args.iter().any(CallArgumentTransfer::may_write);
    if any_mutable {
        input.stats.mutable_call_sites += 1;
    }

    let error = match result_transfer {
        CallResultTransfer::Edge(local) => Some(HirLocalDestination::Define(local)),
        _ => None,
    };
    let success_lane = if matches!(storage, CallStorage::Get { .. }) {
        CallLane::Lookup
    } else {
        CallLane::new(returns, InvokeLane::Success)
    };
    let error_returns = if matches!(storage, CallStorage::User | CallStorage::Native) {
        returns
    } else {
        CallReturns::Fresh
    };
    let error_lane = CallLane::new(error_returns, InvokeLane::Error);
    let retains_success = results.clone().next().is_some() && success_lane.retains_result();
    let retains_error = error.is_some() && error_lane.retains_result();
    let mut actuals = CallActuals::new(args);
    let plans = evaluate_call_operands(input, &mut actuals, storage, site, || false)?;

    // Result provenance comes from the argument values, not from every root their evaluation
    // reads. `copy place` reads the source place but produces an independent graph, so a
    // retargeted alias into the copied value must not keep the source root alive.
    //
    // WHAT: only a retained result that may alias an argument reads these roots.
    // WHY: `Fresh` results and calls without a result never inspect them, so building the sets
    //      would walk every argument expression for no consumer.
    let arg_value_roots =
        if retains_error || (retains_success && !matches!(success_lane, CallLane::Lookup)) {
            compute_call_argument_value_roots(input, args)?
        } else {
            InlineVec::Empty
        };

    if let CallStorage::Store(positions) = storage
        && input.view.entry_roots.is_some()
        && let Some(resolved) = actuals.entry_place(input, 0)?
        && writes_entry_storage(
            input.view,
            input.state,
            resolved.route.local,
            &resolved.address,
        )
    {
        for &(index, _) in positions {
            if let Some(arg) = args.get(index) {
                record_executed_retention(input, arg.argument)?;
            }
        }
    }
    let checkpoints = check_call_arguments(
        input,
        &mut actuals,
        plans,
        storage,
        |arg_index| {
            (retains_success && success_lane.may_retain(arg_index, &arg_value_roots))
                || (retains_error && error_lane.may_retain(arg_index, &arg_value_roots))
        },
        None,
        error.is_some(),
    )?;
    if any_mutable && input.permissions.is_some() {
        for (index, arg) in args.iter().enumerate().filter(|(_, arg)| arg.may_write()) {
            let ty = input.context.expressions.expression(arg.argument).ty;
            if layer::is_heap_value(input.context, arg.argument)? {
                if let Some(place) = actuals.entry_place(input, index)? {
                    record_projected_holder(
                        input.context,
                        input.state,
                        &mut input.permissions,
                        &place.address,
                        ty,
                    )?;
                }
                let actual = actuals.root(input, index)?;
                record_referent_permission(input, actual, ty)?;
            } else if let Some(place) = actuals.entry_place(input, index)? {
                record_cell_permission(input, place, ty)?;
            }
        }
    }
    if storage.reaches_children() && any_mutable {
        input.state.invalidate_detachments();
    }

    if matches!(result_transfer, CallResultTransfer::Diverges) {
        input.stats.callee_never_returns = true;
        input.consume_site(site);
        return Ok(());
    }
    // Capture both posts before closing the operand scope. Capture receiving
    // addresses after closing it and before either outcome can publish.
    let member_call = matches!(
        storage,
        CallStorage::Remove { .. } | CallStorage::Get { .. }
    );
    let success_post = match storage {
        CallStorage::Store(positions) => CapturedPost {
            edits: capture_builtin_store(input, &mut actuals, positions)?,
            ..CapturedPost::default()
        },
        CallStorage::EncodeBytes => CapturedPost {
            edits: capture_encoded_bytes(input, &mut actuals)?,
            ..CapturedPost::default()
        },
        CallStorage::ClearMap => {
            let mut post = CapturedPost::default();
            if let Some(receiver) = call_receiver_allocs(input, &mut actuals)?
                && !receiver.ids.is_empty()
            {
                let coverage = receiver.holder_coverage();
                post.edits
                    .push(CapturedEdit::Cell(TypedStore::reset_families(
                        receiver.ids,
                        coverage,
                        EntryFamilies::MapEntries,
                    )));
            }
            post
        }
        CallStorage::Remove { .. } | CallStorage::Get { .. } => CapturedPost::default(),
        CallStorage::User
        | CallStorage::Native
        | CallStorage::Plain
        | CallStorage::Builtin
        | CallStorage::ReadScalarEntries
        | CallStorage::MapContains => capture_native_post(
            input,
            &mut actuals,
            results.clone(),
            success_lane,
            InvokeLane::Success,
            &arg_value_roots,
        )?,
    };
    let error_post = error
        .map(|error| {
            capture_native_post(
                input,
                &mut actuals,
                std::iter::once(error),
                error_lane,
                InvokeLane::Error,
                &arg_value_roots,
            )
        })
        .transpose()?;
    let success = if member_call {
        capture_typed_builtin_element_batch(
            input,
            &mut actuals,
            results.clone().next(),
            storage,
            site,
        )?
        .map(|mut batch| {
            batch.checkpoints = checkpoints;
            batch
        })
    } else {
        input.consume_site(site);
        let mut post = success_post;
        let destinations = capture_call_destinations(input, results)?;
        // Store and clear produce no value payload, but still initialise any
        // receiving definition or replace any explicitly addressed update.
        if matches!(storage, CallStorage::Store(_) | CallStorage::ClearMap) {
            post.results
                .extend((0..destinations.len()).map(|slot| CapturedResult {
                    slot,
                    value: CapturedValue::default(),
                    roots: None,
                    explicit_slot_payload: false,
                    derivation: None,
                }));
        }
        Some(CapturedCallBatch {
            post: CapturedLane::Single(post),
            destinations,
            checkpoints,
            member_reads: Demand::default(),
            detachment: None,
        })
    };
    if let Some((error, post)) = error.zip(error_post) {
        input.stats.invoke.success.unreachable = success.is_none();
        input.stats.invoke.success.captured = success;
        input.stats.invoke.error.captured = Some(capture_lane_batch(
            input,
            CapturedLane::Single(post),
            std::iter::once(error),
        )?);
    } else {
        publish_immediate_call(input, success)?;
    }
    Ok(())
}

pub(super) fn record_executed_retention(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    value: HirValueId,
) -> Result<(), BorrowCheckError> {
    let retained = &mut input.stats.executed_retention;
    let state = &*input.state;
    let view = input.view;
    let context = input.context;
    let values = layer::LayerValueContext {
        context,
        view,
        block_id: input.block_id,
        materialise_contents: false,
        materialise_replacement: false,
    };
    context
        .expressions
        .try_visit_retained_places(value, &mut |place, value| {
            let Some(local) = view.index_of(place.root) else {
                return Ok(());
            };
            retained.insert(local);
            retained.extend(state.effective_roots(local).iter_ones());
            if context.diagnostics.local_origin_kind(place.root)
                != Some(HirLocalOriginKind::CompilerTemp)
                || (!state.has_alloc_edges() && !state.has_dependency_carriers())
            {
                return Ok(());
            }

            // A load can name a staged construction; its local roots don't name its children.
            let captured = layer::stored_place(
                &values,
                state,
                place,
                !layer::is_heap_value(context, value)?,
            );
            let entry_local = |id| {
                let (ports, parameters) = context.retention_ports?;
                let port = PortId(state.retained_entry_source(id)?);
                view.index_of(parameters[port.parameter(ports)])
            };
            if context.retention_ports.is_some() && state.has_dependency_carriers() {
                let mut dependencies = DependencySet::new();
                state.extend_possible_dependencies(&captured, &mut dependencies);
                retained.extend(
                    dependencies
                        .iter()
                        .flat_map(|dependency| dependency.entries())
                        .filter_map(|&source| entry_local(source)),
                );
            }
            let allocations: InlineVec<_> =
                captured.values.iter().map(|stored| stored.id).collect();
            retained.extend(captured.views.into_iter().filter_map(entry_local));
            state.visit_retained_allocations(&allocations, |id| {
                let origin = entry_local(id).or_else(|| state.alloc_origin_local(id));
                retained.extend(origin);
            });
            Ok(())
        })
}

/// Record argument execution once, not once per feasible continuation. For a
/// deferred call only operand evaluation is known; no optional transfer is final.
fn account_typed_call_arguments<'descriptor>(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    actuals: &mut CallActuals<'_>,
    facts: Option<&TypedCallAllocationFacts>,
    site: Option<CallOperandSiteId>,
    qualified: &mut impl FnMut() -> Option<&'descriptor OrderedFactor>,
    mut selected_retention: impl FnMut(usize) -> bool,
) -> Result<Option<InlineVec<EntryCapture>>, BorrowCheckError> {
    if facts.is_none() && input.validation.is_some() {
        return Err(input
            .context
            .diagnostics
            .internal_error("Unsolved typed call reached mandatory borrow validation"));
    }
    let plans = evaluate_call_operands(input, actuals, CallStorage::User, site, || {
        qualified().is_some()
    })?;
    let args = actuals.arguments();
    if let Some(facts) = facts {
        if input.stats.sparse {
            for &parameter in &facts.may_retain {
                record_executed_retention(input, args[parameter].argument)?;
            }
        }
        let check_keys = input.validation.is_some() && input.state.has_retained_map_keys();
        let check_permissions = !facts.permissions.is_empty()
            && (input.permissions.is_some()
                || input
                    .projected_call
                    .is_some_and(|projected| !projected.observed.is_empty())
                || input.validation.is_some()
                    && facts.permissions.iter().any(|requirement| {
                        (check_keys
                            && super::call_match::permission_may_edit_map_key(&requirement.target))
                            || !root_permission_already_checked(
                                &requirement.target,
                                &facts.ports,
                                args,
                                input.context,
                            )
                    }));
        let mut key_writes = Vec::new();
        let entries = if check_permissions {
            let entries =
                capture_typed_actuals(input, actuals, &facts.ports, qualified, site, true)?;
            key_writes = account_permissions(input, facts, &entries, args, site)?;
            Some(entries)
        } else {
            None
        };
        check_call_arguments(
            input,
            actuals,
            plans,
            CallStorage::User,
            |index| facts.executed_may_retain(index) || selected_retention(index),
            Some(key_writes),
            false,
        )?;
        if args.iter().any(CallArgumentTransfer::may_write) {
            input.stats.mutable_call_sites += 1;
            input.state.invalidate_detachments();
        }
        return Ok(entries);
    }
    Ok(None)
}

fn transfer_typed_user_call(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    args: &[CallArgumentTransfer],
    results: impl Iterator<Item = HirLocalDestination> + Clone,
    facts: Option<&TypedCallAllocationFacts>,
    transfer: CallResultTransfer,
    site: Option<CallOperandSiteId>,
) -> Result<(), BorrowCheckError> {
    use crate::compiler_frontend::public_call_summary::typed::EntryPort;

    let error = match transfer {
        CallResultTransfer::Edge(local) => Some(HirLocalDestination::Define(local)),
        _ => None,
    };
    let terminal = matches!(transfer, CallResultTransfer::Diverges);
    let order = input.current_order;
    if facts.is_some()
        && !terminal
        && input.state.has_recent_call_storage(order)
        && input
            .state
            .block_may_repeat(input.block_id, input.view.block_successors)
    {
        // Carry the preceding invocation's storage forward before capturing
        // actuals. The batch's newly published objects use the recent keys.
        let before = input.stats.observations.before_rekey(input.state);
        input.state.age_call_storage(order);
        input.stats.observations.after_rekey(
            before,
            input.state,
            |wrapper| input.state.aged_call_wrapper(wrapper, order),
            |id| input.state.aged_call_allocation(id, order),
        );
    }
    let mut actuals = CallActuals::new(args);
    let mut retained = None;
    if let Some(facts) = facts
        && !terminal
        && input.validation.is_some()
    {
        let mut mark_retained = |parameter| {
            let slots: &mut InlineVec<bool> =
                retained.get_or_insert_with(|| (0..args.len()).map(|_| false).collect());
            slots[parameter] = true;
        };
        for lane in std::iter::once(&facts.success).chain(error.iter().map(|_| &facts.error)) {
            lane.visit_returning_factors(|_, front| {
                let ReturningFactor::Snapshot(product) = front else {
                    // Independent scalars retain no source or loan.
                    return Ok(());
                };
                for post in product
                    .components()
                    .iter()
                    .flat_map(|component| &component.alternatives)
                {
                    post.visit_entry_ports(false, &mut |port| {
                        let mut port = &facts.ports[port.0 as usize];
                        if let EntryPort::Edge(holder, _) = port {
                            port = &facts.ports[holder.0 as usize];
                        }
                        let parameter = match port {
                            EntryPort::Wrapper(index)
                            | EntryPort::Immediate(index)
                            | EntryPort::Terminal(index) => *index,
                            EntryPort::Value { parameter, .. } => *parameter,
                            EntryPort::Edge(..) => {
                                unreachable!("typed edge holder is an entry value")
                            }
                        };
                        mark_retained(parameter);
                    });
                }
                Ok::<_, BorrowCheckError>(())
            })?;
        }
    }
    let success = facts.map(|facts| {
        input
            .projected_call
            .map_or(&facts.success, |projected| &projected.success)
    });
    let selection = input.call_components;
    let mut factor = None;
    // Whole actuals need no qualification for operand access. If an open
    // projection does need it, capture uses the same selected authority.
    let mut qualified = || {
        *factor.get_or_insert_with(|| {
            success.and_then(|lane| qualified_ordered_factor(lane, selection))
        })
    };
    // Inferred divergence: the callee summary proves neither lane can return. Keep mandatory
    // caller validation independent of it, while callees that return on one lane keep exact
    // per-lane reachability.
    let inferred_divergence = input.validation.is_some()
        && !terminal
        && facts.is_some_and(|facts| !facts.success.can_return() && !facts.error.can_return());
    let captured =
        account_typed_call_arguments(input, &mut actuals, facts, site, &mut qualified, |index| {
            inferred_divergence || retained.as_ref().is_some_and(|slots| slots[index])
        })?;
    let Some(facts) = facts else {
        input.consume_site(site);
        input.stats.deferred = true;
        input.stats.invoke.success.unreachable = true;
        input.stats.invoke.error.unreachable = true;
        return Ok(());
    };
    if terminal {
        // Operand permissions and retention have already executed, even on bottom.
        input.consume_site(site);
        input.stats.diverges = true;
        return Ok(());
    }
    if inferred_divergence {
        // Neither lane has a typed post to match, so skip port capture and matching.
        input.stats.callee_never_returns = true;
        return transfer_unknown_continuation(input, actuals, results, error, site);
    }
    let success_lane = success.expect("known facts have a success lane");
    let uniform_reach = if input.stats.schedule_only {
        success_lane
            .structural_reach()
            .zip(error.map_or(Some(false), |_| facts.error.structural_reach()))
    } else {
        None
    };
    let captured = if captured.is_none()
        && facts.ports.len() >= 2
        && uniform_reach.is_some_and(|(success, failure)| success || failure)
    {
        Some(capture_typed_actuals(
            input,
            &mut actuals,
            &facts.ports,
            &mut qualified,
            site,
            false,
        )?)
    } else {
        captured
    };
    if let Some((success, failure)) = uniform_reach
        && (!success && !failure
            || facts.ports.len() < 2
            || captured.as_ref().is_some_and(|entries| {
                !entries
                    .iter()
                    .any(crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_match::has_sparse_identity_choices)
            }))
    {
        // Uniform reach may still split a predecessor. Skip matching only if
        // no returning lane can observe more than one physical presentation.
        #[cfg(feature = "benchmark_counters")]
        increment_frontend_counter(FrontendCounter::BorrowSnapshotScheduleUniform);
        input.consume_site(site);
        if error.is_some() {
            input.stats.invoke.success.unreachable = !success;
            input.stats.invoke.error.unreachable = !failure;
        } else {
            input.stats.diverges = !success;
        }
        return Ok(());
    }
    let mut entries = match captured {
        Some(entries) => entries,
        None => capture_typed_actuals(input, &mut actuals, &facts.ports, qualified, site, false)?,
    };
    input.consume_site(site);
    let parameters: InlineVec<_> = args
        .iter()
        .map(|actual| input.context.expressions.expression(actual.argument).ty)
        .collect();
    if let Some(retained) = retained {
        let mut roots: Option<InlineVec<Option<RootSet>>> = None;
        for (port, capture) in facts.ports.iter().zip(entries.iter_mut()) {
            let parameter = match port {
                EntryPort::Wrapper(parameter)
                | EntryPort::Immediate(parameter)
                | EntryPort::Terminal(parameter)
                | EntryPort::Value { parameter, .. } => *parameter,
                EntryPort::Edge(..) => continue,
            };
            if !retained[parameter] {
                continue;
            }
            let roots = roots.get_or_insert_with(|| (0..args.len()).map(|_| None).collect());
            let argument = args[parameter].argument;
            if roots[parameter].is_none() {
                roots[parameter] = Some(call_argument_value_roots(
                    input.context,
                    input.view,
                    input.validation.as_ref().map(|sink| sink.layout),
                    input.state,
                    argument,
                    input
                        .context
                        .diagnostics
                        .value_error_span(argument, input.location),
                )?);
            }
            capture.roots.clone_from(&roots[parameter]);
        }
    }
    if input.stats.sparse {
        let actuals = prepare_sparse_actuals(input, entries, parameters, facts);
        let success =
            capture_sparse_user_lane(input, Rc::clone(&actuals), success_lane, results, false)?;
        if let Some(error) = error {
            let failure = capture_sparse_user_lane(
                input,
                actuals,
                &facts.error,
                std::iter::once(error),
                true,
            )?;
            input.stats.invoke.success.unreachable = success.is_none();
            input.stats.invoke.error.unreachable = failure.is_none();
            input.stats.invoke.success.sparse = success;
            input.stats.invoke.error.sparse = failure;
        } else {
            input.stats.diverges = success.is_none();
            input.stats.sparse_call = success;
        }
        return Ok(());
    }
    let success = capture_typed_user_lane(input, &entries, &parameters, facts, results, false)?;
    if let Some(error) = error {
        let failure = capture_typed_user_lane(
            input,
            &entries,
            &parameters,
            facts,
            std::iter::once(error),
            true,
        )?;
        input.stats.invoke.success.unreachable = success.is_none();
        input.stats.invoke.error.unreachable = failure.is_none();
        input.stats.invoke.success.captured = success;
        input.stats.invoke.error.captured = failure;
    } else {
        publish_immediate_call(input, success)?;
    }
    Ok(())
}

fn compute_call_argument_value_roots(
    input: &CallTransferContext<'_, '_, '_, '_, '_, '_>,
    args: &[CallArgumentTransfer],
) -> Result<InlineVec<RootSet>, BorrowCheckError> {
    let mut arg_value_roots = InlineVec::Empty;
    for arg in args {
        let argument_location = input
            .context
            .diagnostics
            .value_error_span(arg.argument, input.location);
        arg_value_roots.push(call_argument_value_roots(
            input.context,
            input.view,
            input.validation.as_ref().map(|sink| sink.layout),
            input.state,
            arg.argument,
            argument_location,
        )?);
    }
    Ok(arg_value_roots)
}

/// Conservatively model an ordinary HIR continuation whose callee summary has
/// no returning lane during mandatory caller validation.
///
/// WHY: inferred absence of a return belongs to the callee's summary fixed point,
/// not to the caller's static access obligations. Treating the continuation as
/// returning unknown provenance lets the caller still check later borrows,
/// updates and error handlers without altering the callee summary.
fn transfer_unknown_continuation(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    mut actuals: CallActuals<'_>,
    results: impl Iterator<Item = HirLocalDestination> + Clone,
    error: Option<HirLocalDestination>,
    site: Option<CallOperandSiteId>,
) -> Result<(), BorrowCheckError> {
    let lane = CallLane::Opaque(Inputs::Any);
    let arg_value_roots = compute_call_argument_value_roots(input, actuals.arguments())?;

    // Capture both posts before closing the operand scope and receiving addresses after it.
    let success_post = capture_native_post(
        input,
        &mut actuals,
        results.clone(),
        lane,
        InvokeLane::Success,
        &arg_value_roots,
    )?;
    let error_post = error
        .map(|error| {
            capture_native_post(
                input,
                &mut actuals,
                std::iter::once(error),
                lane,
                InvokeLane::Error,
                &arg_value_roots,
            )
        })
        .transpose()?;
    input.consume_site(site);

    let success = capture_lane_batch(input, CapturedLane::Single(success_post), results)?;
    let Some((error, error_post)) = error.zip(error_post) else {
        return publish_immediate_call(input, Some(success));
    };
    input.stats.invoke.success.captured = Some(success);
    input.stats.invoke.error.captured = Some(capture_lane_batch(
        input,
        CapturedLane::Single(error_post),
        std::iter::once(error),
    )?);
    Ok(())
}

/// Pair one captured post with its receiving addresses.
fn capture_lane_batch(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    post: CapturedLane,
    destinations: impl Iterator<Item = HirLocalDestination>,
) -> Result<CapturedCallBatch<CapturedLane>, BorrowCheckError> {
    Ok(CapturedCallBatch {
        post,
        destinations: capture_call_destinations(input, destinations)?,
        checkpoints: Vec::new(),
        member_reads: Demand::default(),
        detachment: None,
    })
}

fn publish_immediate_call(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    success: Option<CapturedCallBatch<CapturedLane>>,
) -> Result<(), BorrowCheckError> {
    if let Some(success) = success {
        let observations = apply_captured_call_batch_from(
            input.view,
            Cow::Owned(success),
            [],
            input.current_order,
            input.state,
            #[cfg(feature = "detailed_timers")]
            input.context.timing,
        )?;
        input.stats.observations.append(observations);
    } else {
        input.stats.diverges = true;
    }
    Ok(())
}

fn capture_sparse_user_lane(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    actuals: Rc<crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_sparse::SparseActuals>,
    lane: &Lane,
    destinations: impl Iterator<Item = HirLocalDestination> + Clone,
    error: bool,
) -> Result<Option<SparseCall>, BorrowCheckError> {
    if !lane.can_return() {
        return Ok(None);
    }
    let reach_only = input.stats.schedule_only;
    let (types, destinations) = if reach_only {
        (InlineVec::Empty, InlineVec::Empty)
    } else {
        (
            call_destination_types(input, destinations.clone()),
            capture_call_destinations(input, destinations)?,
        )
    };
    Ok(Some(SparseCall {
        actuals,
        lane: lane.clone(),
        error,
        result_types: types,
        destinations,
    }))
}

fn call_destination_types(
    input: &CallTransferContext<'_, '_, '_, '_, '_, '_>,
    destinations: impl Iterator<Item = HirLocalDestination>,
) -> InlineVec<crate::compiler_frontend::datatypes::ids::TypeId> {
    destinations
        .map(|destination| input.context.local_types[&destination.local()])
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn capture_typed_user_lane(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    entries: &[crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_capture::EntryCapture],
    parameters: &[crate::compiler_frontend::datatypes::ids::TypeId],
    facts: &TypedCallAllocationFacts,
    destinations: impl Iterator<Item = HirLocalDestination> + Clone,
    error: bool,
) -> Result<Option<CapturedCallBatch<CapturedLane>>, BorrowCheckError> {
    let lane = facts.lane(error);
    if !lane.can_return() {
        return Ok(None);
    }
    let types = call_destination_types(input, destinations.clone());
    let congruence =
        crate::compiler_frontend::public_call_summary::typed::guard::ProjectionCongruence::new(
            &facts.ports,
        );
    let post = match_call_actuals(input, entries, &congruence, parameters, &types, lane, error)?;
    if post.is_unreachable() {
        return Ok(None);
    }
    capture_lane_batch(input, post, destinations).map(Some)
}

pub(super) fn capture_call_destinations(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    destinations: impl Iterator<Item = HirLocalDestination>,
) -> Result<InlineVec<CapturedDestination>, BorrowCheckError> {
    destinations
        .map(|dest| {
            let local = call_result_index(input, dest.local())?;
            Ok(match dest {
                HirLocalDestination::Define(_) => CapturedDestination::Define(local),
                HirLocalDestination::Update(_) => CapturedDestination::Update {
                    actor: local,
                    address: capture_call_result_address(input, local)?,
                },
            })
        })
        .collect()
}

fn capture_call_result_address(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    actor: usize,
) -> Result<AddressSet, BorrowCheckError> {
    if let Some(validation) = &input.validation {
        require_initialized_update_target(
            validation.layout,
            input.state,
            actor,
            &input.context.diagnostics,
            input.location,
        )?;
    }
    let resolved = input
        .state
        .resolve_place_path(actor, input.view.local_mutable, []);
    if input.validation.is_some() {
        let location = input.location;
        let mut check = call_check_context(input, location, location, Some(actor));
        check_local_update_access(&mut check, &resolved)?;
    } else if input.permissions.is_some() {
        let ty = input.context.local_types[&input.view.local_ids[actor]];
        record_cell_permission(input, &resolved, ty)?;
    }
    Ok(resolved.address)
}

pub(super) fn call_result_index(
    input: &CallTransferContext<'_, '_, '_, '_, '_, '_>,
    local: LocalId,
) -> Result<usize, BorrowCheckError> {
    input.view.index_of(local).ok_or_else(|| {
        input.context.diagnostics.internal_error(format!(
            "Call result local '{}' is not in the active function layout",
            input.context.diagnostics.local_name(local)
        ))
    })
}
