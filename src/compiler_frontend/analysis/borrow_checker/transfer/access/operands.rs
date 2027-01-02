//! Authored operand acquisition, staged lifetimes and ordered call access.

#[cfg(test)]
mod tests;

use super::super::call_semantics::{ArgEffect, resolve_call_semantics};
use super::super::observations::record_call_observations;
use super::call_capture::{CallActuals, preserve_qualified_projection, qualified_ordered_factor};
use super::collection::{CallStorage, map_slot_effect};
use super::conflicts::{
    check_access, is_exclusive_for_transfer, publish_access, validate_call_access,
};
use super::layer::{LayerValueContext, check_cell_permission, resolve_place};
use super::move_decision::{MoveDecision, classify_move_decision};
use super::operand_index::{
    HeldCallOperand, OperandAccessIndex, ReservationIndex, StatementAccessTracker,
};
use super::overlap::{AccessFootprint, Overlap, PlaceUse, footprint, overlap};
use super::statement::transfer_statement_write;
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckError;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::{
    AllocId, CellId, WrapperId,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::places::{
    AddressSet, PlaceResolution, ResolvedPlace,
};
use crate::compiler_frontend::analysis::borrow_checker::state::layout::FunctionLayout;
use crate::compiler_frontend::analysis::borrow_checker::state::roots::RootSet;
use crate::compiler_frontend::analysis::borrow_checker::state::{
    BorrowState, CapturedValue, Coverage, SmallSet, StoredValue,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::{
    AccessCheckContext, BORROW_ACCESS, CallTransferContext, MutableAccessPolicy,
    collect_expression_roots, first_definition_index, immutable_cell_error, layer, plan_assignment,
    publish_assignment, read_only_access_error, record_shared_read_classification,
    record_shared_reads_in_expression, record_shared_reads_in_place_indices, report_place_cells,
    require_place_index, roots_for_place,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::{
    BorrowTransferContext, InlineVec, OperationView, PermissionSink,
};
use crate::compiler_frontend::analysis::borrow_checker::types::{
    AccessKind, OptionalTransferStatus, ValueAccessClassification,
};
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::hir_side_table::{
    CallOperandCallee, CallOperandSchedule, CallOperandSite, CallOperandStage, CallOperandStageKind,
};
use crate::compiler_frontend::hir::ids::HirValueId;
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{
    CallOperandKey, CallOperandSiteId, HirWriteTarget,
};
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};
use crate::compiler_frontend::public_call_summary::typed::{
    EntryPort, PermissionTarget, PortId, ReachBound, ReachKind,
};
use crate::compiler_frontend::source::SourceSpan;
use std::collections::BTreeSet;

fn stage_operand_usage(
    input: &CallTransferContext<'_, '_, '_, '_, '_, '_>,
    key: CallOperandKey,
    projected_pin: bool,
) -> Result<(PlaceUse, bool), BorrowCheckError> {
    let site = input
        .context
        .call_operands
        .and_then(|schedule| schedule.site(key.site))
        .ok_or_else(|| {
            input
                .context
                .diagnostics
                .internal_error("Missing call operand site")
        })?;
    let slot = key.abi_slot as usize;
    let (storage, effect, qualified_pin) = match &site.callee {
        CallOperandCallee::Callable(target) => {
            let call = resolve_call_semantics(input.context, target, site.arity as usize)?;
            // Pending summaries have no consumer on this run: dispatch is
            // deferred until the callee's installed facts are available.
            let qualified = projected_pin
                && call.user_summary().is_some_and(|summary| {
                    summary.return_alias.facts().is_some_and(|facts| {
                        qualified_ordered_factor(&facts.success, None).is_some()
                    })
                });
            (
                CallStorage::for_target(target),
                call.arg_effect(slot),
                qualified,
            )
        }
        CallOperandCallee::Map(op) => (
            CallStorage::for_map_op(*op),
            map_slot_effect(*op, slot),
            false,
        ),
    };
    Ok((
        storage.argument_usage(slot, effect.may_write()),
        qualified_pin,
    ))
}

pub(super) fn acquire_whole_call_operand(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    key: CallOperandKey,
    operand: HirValueId,
) -> Result<(), BorrowCheckError> {
    let expressions = input.context.expressions;
    let HirExpressionKind::Load(place) = &expressions.expression(operand).kind else {
        return Err(input
            .context
            .diagnostics
            .internal_error("Whole call operand is not a place"));
    };
    let issue = input
        .context
        .diagnostics
        .value_error_span(operand, input.location);
    let (usage, _) = stage_operand_usage(input, key, false)?;
    let mut resolved = resolve_place(input.view, input.state, expressions, place);
    let plan = prepare_place_access(input, operand, place, issue, usage, resolved.as_mut())?;
    let wrapper = plan.actor.map(WrapperId::current);
    let held = prepare_held_operand(
        input,
        key,
        wrapper,
        issue,
        operand,
        Some(plan),
        resolved.as_ref(),
    )?;
    input.state.hold_call_operand(held);
    Ok(())
}

pub(super) fn transfer_staged_definition(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    stage: CallOperandStage,
    target: &HirWriteTarget,
    value: HirValueId,
) -> Result<(), BorrowCheckError> {
    let HirWriteTarget::DefineLocal(holder) = target else {
        return Err(input
            .context
            .diagnostics
            .internal_error("Staged call operand is not a definition"));
    };
    let local = input.view.index_of(*holder).ok_or_else(|| {
        input
            .context
            .diagnostics
            .internal_error("Missing staged call operand local")
    })?;
    let (usage, qualified_pin) = stage_operand_usage(
        input,
        stage.key,
        stage.kind == CallOperandStageKind::ProjectedPin,
    )?;
    let expressions = input.context.expressions;
    let issue = input
        .context
        .diagnostics
        .value_error_span(value, input.location);
    let presentation = Some(WrapperId::current(local));
    if matches!(
        stage.kind,
        CallOperandStageKind::ProjectedPin | CallOperandStageKind::SharedPin
    ) {
        let values = LayerValueContext {
            context: input.context,
            view: input.view,
            block_id: input.block_id,
            materialise_contents: input.stats.sparse,
            materialise_replacement: false,
        };
        let mut assignment = plan_assignment(
            &values,
            input.state,
            &HirPlace::local(*holder),
            value,
            true,
            local,
            qualified_pin,
        )?;
        let HirExpressionKind::Load(source) = &expressions.expression(value).kind else {
            return Err(input
                .context
                .diagnostics
                .internal_error("Call operand pin has no source place"));
        };
        if input.validation.is_some() && !source.projections.is_empty() {
            input
                .validation
                .as_mut()
                .unwrap()
                .tracker
                .transient_operand_reads = true;
            let mut roots = RootSet::empty(input.view.local_count());
            record_shared_reads_in_place_indices(
                &mut input.shared_read_env(issue),
                source,
                issue,
                &mut roots,
            )?;
            input
                .validation
                .as_mut()
                .unwrap()
                .tracker
                .transient_operand_reads = false;
        }
        let acquisition = assignment.acquisition.as_mut().ok_or_else(|| {
            input
                .context
                .diagnostics
                .internal_error("Call operand pin has no alias acquisition")
        })?;
        let plan = prepare_place_access(
            input,
            value,
            source,
            issue,
            usage,
            Some(&mut acquisition.resolved),
        )?;
        if input.validation.is_some() {
            record_shared_read_classification(
                &mut input.shared_read_env(issue),
                value,
                &plan.value_roots,
            );
        }
        let held = prepare_held_operand(
            input,
            stage.key,
            presentation,
            issue,
            value,
            Some(plan),
            Some(&acquisition.resolved),
        )?;
        let pristine = first_definition_index(
            input.view,
            input.state,
            input.block_id,
            input.current_order,
            || Some(local),
        );
        publish_assignment(
            &values,
            input.state,
            &mut input.stats.observations,
            input.current_order,
            value,
            assignment,
            pristine,
            None,
        )?;
        input.state.hold_call_operand(held);
        return Ok(());
    }

    transfer_statement_write(input, target, value, None)?;
    if let Some(validation) = &mut input.validation {
        validation.tracker.clear_reservations();
    }
    let mut resolved = input
        .state
        .resolve_place_wrapper(WrapperId::current(local), input.view.local_mutable);
    let keeps_access = stage.kind == CallOperandStageKind::FreshMutableValue
        || input.view.local_has_in_place_mutation_surface[local]
        || input.state.has_dependency_carriers()
            && resolved.address.cells().iter().any(|&cell| {
                input
                    .state
                    .value_cell(cell)
                    .iter()
                    .any(|value| !value.deps.is_empty())
            });
    let plan = keeps_access
        .then(|| {
            prepare_place_access(
                input,
                stage.presentation,
                &HirPlace::local(*holder),
                issue,
                usage,
                Some(&mut resolved),
            )
        })
        .transpose()?;
    let held = prepare_held_operand(
        input,
        stage.key,
        presentation,
        issue,
        stage.presentation,
        plan,
        Some(&resolved),
    )?;
    input.state.hold_call_operand(held);
    Ok(())
}

fn prepare_held_operand(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    key: CallOperandKey,
    presentation: Option<WrapperId>,
    issue: Option<SourceSpan>,
    expression: HirValueId,
    plan: Option<CallAccessPlan>,
    source: Option<&PlaceResolution>,
) -> Result<HeldCallOperand, BorrowCheckError> {
    let actor = plan.as_ref().and_then(|plan| plan.actor);
    if let Some(plan) = &plan
        && let Some(validation) = &mut input.validation
    {
        validation.tracker.operand_key = Some(key);
        validation.tracker.reserving_whole = input
            .context
            .call_operands
            .and_then(|schedule| schedule.stage_for_slot(key))
            .is_some_and(|stage| stage.kind == CallOperandStageKind::Whole);
        let kind = input.context.expressions.expression(expression).value_kind;
        let location = input.location;
        let check = call_check_context(input, issue, location, actor);
        check_call_permission(&check, kind, &plan.access, source)?;
        validate_call_access(&check, &plan.access, source)?;
        check.tracker.report(&plan.roots, plan.access.usage.kind());
        check.stats.conflicts_checked += 1;
        if check.state.has_dependency_carriers() {
            check.stats.observations.tail.observe(
                check.state,
                &plan.access,
                false,
                actor,
                check.span,
            );
        }
    }
    Ok(HeldCallOperand {
        key,
        access: plan.map(|plan| plan.access),
        actor,
        presentation,
        issue,
        start_order: input.current_order,
    })
}

pub(super) struct CallArgumentTransfer {
    pub(super) argument: HirValueId,
    pub(super) effect: ArgEffect,
}

impl CallArgumentTransfer {
    pub(super) fn may_write(&self) -> bool {
        self.effect.may_write()
    }
}

pub(super) fn evaluate_call_operands(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    actuals: &mut CallActuals<'_>,
    storage: CallStorage,
    site_id: Option<CallOperandSiteId>,
    qualified: impl FnMut() -> bool,
) -> Result<InlineVec<Option<EvaluatedCallOperand>>, BorrowCheckError> {
    let Some(id) = site_id else {
        if input.validation.is_none() {
            return Ok(InlineVec::Empty);
        }
        return evaluate_ordered_call_operands::<false>(input, actuals, storage, None, qualified);
    };
    let schedule = input
        .context
        .call_operands
        .expect("dispatch has a schedule");
    let site = schedule.site(id).expect("verified dispatch site");
    evaluate_ordered_call_operands::<true>(
        input,
        actuals,
        storage,
        Some((schedule, id, site)),
        qualified,
    )
}

pub(super) struct EvaluatedCallOperand {
    index: usize,
    reservation: ReservationIndex,
    refreshed: bool,
    roots: RootSet,
    value_roots: RootSet,
    actor: Option<usize>,
    key: Option<CallOperandKey>,
    whole_reservation: bool,
}

impl EvaluatedCallOperand {
    fn access<'a>(
        &self,
        state: &'a BorrowState,
        tracker: &'a StatementAccessTracker,
    ) -> &'a AccessFootprint {
        if self.refreshed {
            state
                .held_call_operand(self.key.expect("a refreshed access is staged"))
                .and_then(|operand| operand.access.as_ref())
                .expect("the acquisition still owns its original footprint")
        } else {
            &tracker.reservation(self.reservation).footprint
        }
    }
}

/// Probe an optional move with the evaluated geometry without copying a positional footprint.
/// Its own reservation is exempt while the probe runs; restore it before observing the call.
fn with_evaluated_access<R>(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    plan: &EvaluatedCallOperand,
    use_access: impl FnOnce(&mut CallTransferContext<'_, '_, '_, '_, '_, '_>, &mut AccessFootprint) -> R,
) -> R {
    let reservation = plan.reservation;
    let tracker = &mut *input.validation.as_mut().unwrap().tracker;
    if plan.refreshed {
        let mut access = plan.access(input.state, tracker).clone();
        return use_access(input, &mut access);
    }
    let mut access = tracker.replace_footprint(
        reservation,
        AccessFootprint::cells(
            AddressSet::from_cells([], Coverage::Complete),
            PlaceUse::Read,
        ),
    );
    let result = use_access(input, &mut access);
    input
        .validation
        .as_mut()
        .unwrap()
        .tracker
        .replace_footprint(reservation, access);
    result
}

fn evaluate_ordered_call_operands<const SCHEDULED: bool>(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    actuals: &mut CallActuals<'_>,
    storage: CallStorage,
    site: Option<(&CallOperandSchedule, CallOperandSiteId, &CallOperandSite)>,
    mut qualified: impl FnMut() -> bool,
) -> Result<InlineVec<Option<EvaluatedCallOperand>>, BorrowCheckError> {
    let args = actuals.arguments();
    let location = input.location;
    let mut plans = InlineVec::Empty;
    let authored = if SCHEDULED {
        site.and_then(|(_, _, site)| site.authored_slots())
    } else {
        None
    };
    // Without held loans or another operand that can access storage, the
    // first operand can activate immediately. Keep evaluating literal facts.
    let can_reserve_whole = input.state.has_held_call_operands()
        || args.len() > 1
            && (SCHEDULED
                || args[1..].iter().any(|arg| {
                    arg.may_write()
                        || !matches!(
                            input.context.expressions.expression(arg.argument).kind,
                            HirExpressionKind::Number(_) | HirExpressionKind::FixedScalar(_)
                        )
                }));
    // Plain operations only read. Without dependency carriers there is no
    // dispatch checkpoint to consume a retained copy of their footprint.
    let record_only = !SCHEDULED
        && matches!(storage, CallStorage::Plain)
        && !input.state.has_dependency_carriers();
    let mut activates_whole = false;
    for (order, positional_arg) in args.iter().enumerate() {
        let index = if SCHEDULED {
            authored.map_or(order, |slots| slots[order] as usize)
        } else {
            order
        };
        let (key, stage, arg) = if SCHEDULED {
            let (schedule, site, _) = site.expect("scheduled operands have a site");
            let key = CallOperandKey {
                site,
                abi_slot: u32::try_from(index).expect("scheduled ABI slot fits u32"),
            };
            (Some(key), schedule.stage_for_slot(key), &args[index])
        } else {
            (None, None, positional_arg)
        };
        let staged = SCHEDULED && stage.is_some();
        let issue;
        let plan = if let Some(stage) = stage {
            let held = input.acquired_operand(stage.key)?;
            actuals.install_presentation(input, index, held)?;
            issue = held.issue;
            if input.validation.is_some() {
                held.access.clone().map(|access| {
                    let empty_roots = || RootSet::empty(input.view.local_count());
                    let actor = held
                        .presentation
                        .map(|wrapper| wrapper.local)
                        .or(held.actor);
                    let value_roots =
                        actor.map_or_else(empty_roots, |local| input.state.effective_roots(local));
                    let mut roots = if arg.may_write() && access.implicit_slot().is_some() {
                        empty_roots()
                    } else {
                        value_roots.clone()
                    };
                    report_place_cells(input.state, &access.address, &mut roots);
                    CallAccessPlan {
                        roots,
                        value_roots,
                        access,
                        actor,
                        whole_reservation: stage.kind == CallOperandStageKind::Whole,
                    }
                })
            } else {
                None
            }
        } else if let Some(validation) = &mut input.validation {
            issue = input
                .context
                .diagnostics
                .value_error_span(arg.argument, location);
            if SCHEDULED {
                validation.tracker.operand_key = None;
            }
            validation.tracker.operand_order = Some(order);
            validation.tracker.transient_operand_reads = true;
            validation.tracker.reserving_whole = false;
            increment_frontend_counter(FrontendCounter::BorrowArgumentPlansScanned);
            let mut plan =
                evaluate_call_operand(input, actuals, index, arg, issue, storage, &mut qualified)?;
            if let Some(plan) = &mut plan
                && can_reserve_whole
                && arg.may_write()
            {
                let expression = input.context.expressions.expression(arg.argument);
                plan.whole_reservation = expression.value_kind == ValueKind::Place
                    && matches!(&expression.kind, HirExpressionKind::Load(place) if place.projections.is_empty());
            }
            input
                .validation
                .as_mut()
                .unwrap()
                .tracker
                .transient_operand_reads = false;
            plan
        } else {
            issue = None;
            None
        };
        let evaluated = if let Some(plan) = plan {
            let tracker = &mut *input.validation.as_mut().unwrap().tracker;
            if SCHEDULED {
                tracker.operand_key = key;
            }
            tracker.operand_order = Some(order);
            tracker.reserving_whole = plan.whole_reservation;
            activates_whole |= plan.whole_reservation;
            let source = actuals.entry_place(input, index)?;
            let mut check = call_check_context(input, issue, location, plan.actor);
            if !staged {
                let kind = check
                    .context
                    .expressions
                    .expression(arg.argument)
                    .value_kind;
                check_call_permission(&check, kind, &plan.access, source.as_deref())?;
                validate_call_access(&check, &plan.access, source.as_deref())?;
            }
            if record_only {
                check.stats.conflicts_checked += 1;
                check.tracker.report(&plan.roots, AccessKind::Shared);
                record_call_argument_fact(
                    input,
                    arg.argument,
                    arg.effect,
                    plan.roots,
                    plan.value_roots,
                    false,
                );
                continue;
            }
            let mut execution = plan.access;
            let refreshed = if SCHEDULED
                && staged
                && check.state.has_dependency_carriers()
                && execution.content.is_some()
                && let Some(source) = source
            {
                check
                    .state
                    .load_place_content(source, &check.layout.local_mutable, false);
                execution.content.clone_from(&source.content);
                true
            } else {
                false
            };
            let reservation = publish_access(&mut check, &plan.roots, execution)
                .expect("an actual carries access through dispatch");
            Some(EvaluatedCallOperand {
                index,
                reservation,
                refreshed,
                roots: plan.roots,
                value_roots: plan.value_roots,
                actor: plan.actor,
                key,
                whole_reservation: plan.whole_reservation,
            })
        } else {
            None
        };
        if !record_only && (!SCHEDULED || input.validation.is_some()) {
            plans.push(evaluated);
        }
    }
    if activates_whole {
        input.validation.as_mut().unwrap().tracker.reserving_whole = false;
        for (order, plan) in plans.iter().enumerate() {
            let Some(plan) = plan.as_ref().filter(|plan| plan.whole_reservation) else {
                continue;
            };
            let tracker = &mut *input.validation.as_mut().unwrap().tracker;
            if SCHEDULED {
                tracker.operand_key = plan.key;
            }
            tracker.operand_order = Some(order);
            let issue = input
                .context
                .diagnostics
                .value_error_span(args[plan.index].argument, location);
            let source = actuals.entry_place(input, plan.index)?;
            let check = call_check_context(input, issue, location, plan.actor);
            validate_call_access(
                &check,
                plan.access(check.state, check.tracker),
                source.as_deref(),
            )?;
        }
    }
    Ok(plans)
}

pub(super) fn record_cell_permission(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    place: &PlaceResolution,
    ty: crate::compiler_frontend::datatypes::ids::TypeId,
) -> Result<bool, BorrowCheckError> {
    record_cells(
        input.context,
        input.state,
        &mut input.permissions,
        place.address.cells(),
        place.address.holder_views(),
        ty,
    )
}

/// An in-place write through a projected cell requires its holder even if
/// the current payload is fresh and no longer depends on an entry referent.
pub(super) fn record_projected_holder(
    context: &BorrowTransferContext<'_>,
    state: &BorrowState,
    permissions: &mut PermissionSink<'_>,
    address: &AddressSet,
    ty: crate::compiler_frontend::datatypes::ids::TypeId,
) -> Result<(), BorrowCheckError> {
    if permissions.is_some()
        && address
            .cells()
            .iter()
            .any(|cell| matches!(cell, CellId::Projected(..)))
    {
        record_cells(
            context,
            state,
            permissions,
            address.cells(),
            address.holder_views(),
            ty,
        )?;
    }
    Ok(())
}

pub(super) fn record_cells(
    context: &BorrowTransferContext<'_>,
    state: &BorrowState,
    permissions: &mut PermissionSink<'_>,
    cells: &[CellId],
    holder_views: &[AllocId],
    ty: crate::compiler_frontend::datatypes::ids::TypeId,
) -> Result<bool, BorrowCheckError> {
    let Some((entries, requirements)) = permissions.as_mut() else {
        return Ok(false);
    };
    let mut predecessor = false;
    for &cell in cells {
        let observed_ancestor = match cell {
            CellId::Projected(holder, _) if !holder_views.is_empty() => {
                Some(state.permission_entry_ancestor(holder, |id| entries.allocations.get(&id)))
            }
            _ => None,
        };
        if let CellId::Projected(_, key) = cell
            && let Some(Some((ports, true))) = observed_ancestor
            && let Some(observed) = entries.observed_views(ports, holder_views)
        {
            predecessor = true;
            for &port in observed.as_slice() {
                let target = entries
                    .edges
                    .get(&(port, key))
                    .map_or(PermissionTarget::Referent(port), |&edge| {
                        PermissionTarget::Cell(edge)
                    });
                requirements.insert(target);
            }
            continue;
        }
        if let Some(ports) = entries.cells.get(&cell).or_else(|| match cell {
            CellId::Slot(wrapper) if !wrapper.is_call_owned() => entries
                .cells
                .get(&CellId::Slot(WrapperId::current(wrapper.local))),
            _ => None,
        }) {
            predecessor = true;
            requirements.extend(ports.as_slice().iter().copied().map(PermissionTarget::Cell));
        } else if let CellId::Projected(holder, _) = cell
            && let Some((ports, exact)) = observed_ancestor.unwrap_or_else(|| {
                state.permission_entry_ancestor(holder, |id| entries.allocations.get(&id))
            })
        {
            predecessor = true;
            record_ancestor_permissions(
                context,
                requirements,
                ports,
                exact,
                ReachKind::EntryStructure,
                ty,
            )?;
        }
    }
    Ok(predecessor)
}

pub(super) fn record_referent_permission(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    value: &CapturedValue,
    ty: crate::compiler_frontend::datatypes::ids::TypeId,
) -> Result<(), BorrowCheckError> {
    record_referents(
        input.context,
        input.state,
        &mut input.permissions,
        &value.values,
        &value.views,
        ty,
    )
}

pub(super) fn record_referents(
    context: &BorrowTransferContext<'_>,
    state: &BorrowState,
    permissions: &mut PermissionSink<'_>,
    values: &[StoredValue],
    views: &[AllocId],
    ty: crate::compiler_frontend::datatypes::ids::TypeId,
) -> Result<(), BorrowCheckError> {
    let Some((entries, requirements)) = permissions.as_mut() else {
        return Ok(());
    };
    for value in values {
        if let Some((ports, exact)) =
            state.permission_entry_ancestor(value.id, |id| entries.allocations.get(&id))
        {
            let observed = if exact && ports.as_slice().len() > 1 {
                entries.observed_views(ports, views)
            } else {
                None
            };
            record_ancestor_permissions(
                context,
                requirements,
                observed.as_ref().unwrap_or(ports),
                exact,
                ReachKind::Referent,
                ty,
            )?;
        }
    }
    Ok(())
}

fn record_ancestor_permissions(
    context: &BorrowTransferContext<'_>,
    requirements: &mut BTreeSet<PermissionTarget>,
    ports: &SmallSet<PortId>,
    exact: bool,
    region: ReachKind,
    ty: crate::compiler_frontend::datatypes::ids::TypeId,
) -> Result<(), BorrowCheckError> {
    for &port in ports.as_slice() {
        requirements.insert(if exact {
            PermissionTarget::Referent(port)
        } else {
            bounded_permission(context, port, region, ty)?
        });
    }
    Ok(())
}

fn bounded_permission(
    context: &BorrowTransferContext<'_>,
    port: crate::compiler_frontend::public_call_summary::typed::PortId,
    region: ReachKind,
    ty: crate::compiler_frontend::datatypes::ids::TypeId,
) -> Result<PermissionTarget, BorrowCheckError> {
    use crate::compiler_frontend::canonical_type_identity::project_type_id_to_canonical_identity;
    let ty = project_type_id_to_canonical_identity(
        ty,
        context.type_environment,
        &context.type_projection,
    )
    .map_err(|_| {
        context
            .diagnostics
            .internal_error("Missing canonical type for executed write reach")
    })?;
    Ok(PermissionTarget::Reach(ReachBound {
        roots: vec![port],
        region,
        types: vec![ty],
    }))
}

pub(super) fn writes_entry_storage(
    view: OperationView<'_>,
    state: &BorrowState,
    local: usize,
    addresses: &AddressSet,
) -> bool {
    view.entry_roots.is_some_and(|entry| {
        entry.contains(local)
            || state
                .effective_roots(local)
                .iter_ones()
                .any(|root| entry.contains(root))
            || addresses.cells().iter().any(|cell| match *cell {
                CellId::Slot(wrapper) => !wrapper.is_call_owned() && entry.contains(wrapper.local),
                CellId::Projected(holder, _) => state
                    .alloc_origin_local(holder)
                    .is_some_and(|root| entry.contains(root)),
            })
    })
}

pub(super) fn root_permission_already_checked(
    target: &PermissionTarget,
    ports: &[EntryPort],
    args: &[CallArgumentTransfer],
    context: &BorrowTransferContext<'_>,
) -> bool {
    let parameter = match target {
        PermissionTarget::Cell(port) => match ports[port.0 as usize] {
            EntryPort::Terminal(parameter) => parameter,
            _ => return false,
        },
        PermissionTarget::Referent(port) => match &ports[port.0 as usize] {
            EntryPort::Value { parameter, path } if path.is_empty() => *parameter,
            _ => return false,
        },
        PermissionTarget::Reach(_) => return false,
    };
    let arg = &args[parameter];
    arg.may_write()
        && matches!(
            context.expressions.expression(arg.argument).kind,
            HirExpressionKind::Load(_)
        )
}

pub(super) fn check_call_arguments(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    actuals: &mut CallActuals<'_>,
    mut plans: InlineVec<Option<EvaluatedCallOperand>>,
    storage: CallStorage,
    mut retains_argument: impl FnMut(usize) -> bool,
    key_writes: Option<Vec<super::super::observations::ObservationCheckpoint>>,
    on_edge: bool,
) -> Result<Vec<crate::compiler_frontend::analysis::borrow_checker::transfer::observations::ObservationCheckpoint>, BorrowCheckError>{
    let mut operand_index = None;
    let location = input.location;
    for order in 0..plans.len() {
        let Some(plan) = plans[order].take() else {
            continue;
        };
        let arg_index = plan.index;
        let arg = &actuals.arguments()[arg_index];
        let argument_location = input
            .context
            .diagnostics
            .value_error_span(arg.argument, input.location);
        let retains_argument = retains_argument(arg_index);
        let optional = matches!(
            arg.effect,
            ArgEffect::MayConsumeShared | ArgEffect::MayConsumeMutable
        );
        if optional {
            increment_frontend_counter(
                FrontendCounter::BorrowOptionalTransferCandidatesBeforeEligibility,
            );
        }
        let layout = input
            .validation
            .as_ref()
            .expect("validation owns move decisions")
            .layout;
        let can_move = optional
            && !retains_argument
            && !plan.roots.is_empty()
            && classify_move_decision(layout, input.block_id, &plan.roots, input.current_order)
                == MoveDecision::Move;
        // Even an ineligible move may have a different published fact when it is forced to
        // borrow: an empty root set changes NotAttempted, and shared access can report fewer
        // roots. Keep checking those observable cases without attempting an exclusive move.
        let needs_overlap = optional
            && !retains_argument
            && (can_move
                || plan.roots.is_empty()
                || arg.effect == ArgEffect::MayConsumeShared && plan.roots != plan.value_roots);
        let conflicts_with_capture = needs_overlap && {
            let tracker = &*input.validation.as_ref().unwrap().tracker;
            !tracker.capture_operands.is_empty()
                && with_evaluated_access(input, &plan, |input, access| {
                    let usage =
                        std::mem::replace(&mut access.usage, PlaceUse::Mutate { deep: true });
                    let tracker = &*input.validation.as_ref().unwrap().tracker;
                    let conflict = tracker.reservations().any(|other| {
                        other
                            .operand_order
                            .is_some_and(|other| tracker.capture_operands.contains(&other))
                            && overlap(input.state, access, &other.footprint) != Overlap::No
                    });
                    access.usage = usage;
                    conflict
                })
        };
        let conflicts_with_operand =
            !conflicts_with_capture && needs_overlap && order + 1 < plans.len() && {
                increment_frontend_counter(
                    FrontendCounter::BorrowOptionalTransferCandidatesAfterEligibility,
                );
                let tracker = &*input.validation.as_ref().unwrap().tracker;
                let index = operand_index.get_or_insert_with(|| {
                    OperandAccessIndex::new(
                        plans.len(),
                        plans.iter().enumerate().filter_map(|(position, plan)| {
                            plan.as_ref()
                                .map(|plan| (position, plan.access(input.state, tracker)))
                        }),
                    )
                });
                with_evaluated_access(input, &plan, |input, access| {
                    let usage =
                        std::mem::replace(&mut access.usage, PlaceUse::Mutate { deep: true });
                    let tracker = &*input.validation.as_ref().unwrap().tracker;
                    let conflict = index.any_later(input.state, order, access, |other| {
                        let Some(other) = plans[other].as_ref() else {
                            return false;
                        };
                        increment_frontend_counter(
                            FrontendCounter::BorrowOptionalTransferOverlapCalls,
                        );
                        overlap(input.state, access, other.access(input.state, tracker))
                            != Overlap::No
                    });
                    access.usage = usage;
                    conflict
                })
            };
        let has_conflict = conflicts_with_capture || conflicts_with_operand;
        let effect = if retains_argument || has_conflict {
            fallback_call_argument_effect(arg.effect)
        } else {
            arg.effect
        };
        if optional && effect != arg.effect {
            // The retained result only keeps the argument borrowed; it does not make the
            // argument's provenance roots call-argument writes. Merging overlap or value roots
            // here would publish an immutable parameter as `Writes` in the summary.
            input
                .validation
                .as_mut()
                .expect("validation owns argument checks")
                .value_facts
                .record_optional_transfer_status(arg.argument, OptionalTransferStatus::Borrow);
        }
        let transferred = if can_move && !has_conflict {
            let validation = input.validation.as_mut().expect("optional move has a sink");
            validation.tracker.operand_order = Some(order);
            validation.tracker.operand_key = plan.key;
            let source = actuals
                .entry_place(input, arg_index)?
                .map(|source| &*source);
            let exclusive = with_evaluated_access(input, &plan, |input, access| {
                let check = call_check_context(input, argument_location, location, plan.actor);
                is_exclusive_for_transfer(&check, access, source)
            })?;
            if exclusive && let Some(validation) = &mut input.validation {
                // Report the stronger access, not a change to the callee's declared one.
                validation.tracker.report(&plan.roots, AccessKind::Mutable);
            }
            exclusive
        } else {
            false
        };
        record_call_argument_fact(
            input,
            arg.argument,
            effect,
            plan.roots,
            plan.value_roots,
            transferred,
        );
    }
    let checkpoints = if let Some(validation) = &input.validation
        && input.state.has_dependency_carriers()
    {
        record_call_observations(
            &mut input.stats.observations,
            input.state,
            validation.tracker,
            input.current_order,
            input.location,
            super::super::observations::CallObservationEffects {
                user_call: storage.reaches_children(),
                observed_entry_field: storage.observed_entry_field(),
                key_writes,
                defer_writes: on_edge && !storage.reaches_children(),
            },
        )
    } else {
        Vec::new()
    };
    // Call loans end before any result destination is written.
    if let Some(validation) = &mut input.validation {
        validation.tracker.clear_reservations();
    }
    Ok(checkpoints)
}

struct CallAccessPlan {
    roots: RootSet,
    value_roots: RootSet,
    access: AccessFootprint,
    actor: Option<usize>,
    whole_reservation: bool,
}

fn evaluate_call_operand(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    actuals: &mut CallActuals<'_>,
    index: usize,
    arg: &CallArgumentTransfer,
    location: Option<SourceSpan>,
    storage: CallStorage,
    qualified: impl FnOnce() -> bool,
) -> Result<Option<CallAccessPlan>, BorrowCheckError> {
    let expressions = input.context.expressions;
    let expression = expressions.expression(arg.argument);
    let mut roots = RootSet::empty(input.view.local_count());
    let usage = storage.argument_usage(index, arg.effect.may_write());
    let (place, copy) = match &expression.kind {
        HirExpressionKind::Load(place) => (place, false),
        HirExpressionKind::Copy(place) => (place, true),
        _ => {
            if let HirExpressionKind::Closure {
                captures,
                exclusive,
                edits_text,
                ..
            } = &expression.kind
                && let Some(validation) = &mut input.validation
            {
                // The receiver may invoke the body at any point, so captures stay reserved for
                // the whole call rather than only while the closure forms.
                validation.tracker.transient_operand_reads = false;
                validation
                    .tracker
                    .capture_operands
                    .extend(validation.tracker.operand_order);
                let captures = &expressions.values(*captures)[..*exclusive as usize];
                for (index, &capture) in captures.iter().enumerate() {
                    let edits_text = index < *edits_text as usize;
                    reserve_exclusive_capture(input, capture, edits_text, location)?;
                }
            }
            let mut env = input.shared_read_env(location);
            if matches!(
                &expression.kind,
                HirExpressionKind::Number(_)
                    | HirExpressionKind::FixedScalar(_)
                    | HirExpressionKind::Bool(_)
                    | HirExpressionKind::Char(_)
                    | HirExpressionKind::StringLiteral(_)
                    | HirExpressionKind::StructuralString { .. }
            ) {
                record_shared_read_classification(&mut env, arg.argument, &roots);
            } else {
                record_shared_reads_in_expression(&mut env, arg.argument, location, &mut roots)?;
            }
            if !layer::is_heap_value(input.context, arg.argument)? {
                return Ok(None);
            }
            let value = actuals.root(input, index)?;
            let mut access =
                AccessFootprint::cells(AddressSet::from_cells([], Coverage::Complete), usage);
            access.content = Some(ResolvedPlace::from_capture(value));
            return Ok(Some(CallAccessPlan {
                value_roots: roots.clone(),
                roots,
                access,
                actor: None,
                whole_reservation: false,
            }));
        }
    };
    if !place.projections.is_empty() {
        record_shared_reads_in_place_indices(
            &mut input.shared_read_env(location),
            place,
            location,
            &mut roots,
        )?;
    }
    let mut resolution = if copy {
        actuals.entry_copy_source(input, index)?
    } else {
        actuals.entry_place(input, index)?
    };
    if !place.projections.is_empty()
        && !copy
        && let Some(place) = resolution.as_deref_mut()
    {
        preserve_qualified_projection(place, qualified);
    }
    let plan = prepare_place_access(
        input,
        arg.argument,
        place,
        location,
        if copy { PlaceUse::Read } else { usage },
        resolution.as_deref_mut(),
    )?;
    if copy {
        let mut check =
            call_check_context(input, expression.span.or(location), location, plan.actor);
        check_access(
            &mut check,
            &plan.roots,
            plan.access,
            resolution.map(|place| &*place),
            BORROW_ACCESS,
        )?;
        input.validation.as_mut().unwrap().value_facts.record(
            arg.argument,
            ValueAccessClassification::SharedRead,
            &plan.value_roots,
        );
        Ok(None)
    } else {
        Ok(Some(plan))
    }
}

/// Hold an exclusive capture for the call, so that nothing else the call takes may reach it.
fn reserve_exclusive_capture(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    capture: HirValueId,
    edits_text: bool,
    location: Option<SourceSpan>,
) -> Result<(), BorrowCheckError> {
    let expressions = input.context.expressions;
    let expression = expressions.expression(capture);
    let HirExpressionKind::Load(place) = &expression.kind else {
        return Err(input
            .context
            .diagnostics
            .internal_error("closure capture is not a whole binding"));
    };
    let mut resolution = resolve_place(input.view, input.state, expressions, place);
    let plan = prepare_place_access(
        input,
        capture,
        place,
        location,
        PlaceUse::Mutate { deep: true },
        resolution.as_mut(),
    )?;
    let mut check = call_check_context(input, expression.span.or(location), location, plan.actor);
    check_access(
        &mut check,
        &plan.roots,
        plan.access,
        resolution.as_ref(),
        MutableAccessPolicy {
            edits_text,
            ..BORROW_ACCESS
        },
    )
}

fn prepare_place_access(
    input: &CallTransferContext<'_, '_, '_, '_, '_, '_>,
    expression: HirValueId,
    place: &HirPlace,
    issue: Option<SourceSpan>,
    usage: PlaceUse,
    resolved: Option<&mut PlaceResolution>,
) -> Result<CallAccessPlan, BorrowCheckError> {
    let actor = require_place_index(
        input.view.index_of(place.root),
        &input.context.diagnostics,
        place,
    )?;
    let value_roots = if let Some(validation) = &input.validation {
        roots_for_place(
            validation.layout,
            input.state,
            place,
            input.location,
            issue,
            &input.context.diagnostics,
        )?
    } else {
        input.state.effective_roots(actor)
    };
    let projected = !place.projections.is_empty();
    let heap = if projected {
        layer::is_heap_value(input.context, expression)?
    } else {
        input.view.local_has_in_place_mutation_surface[actor]
    };
    let mut roots = if usage.kind() == AccessKind::Mutable && !heap && !projected {
        RootSet::empty(input.view.local_count())
    } else {
        value_roots.clone()
    };
    let access = if let Some(resolved) = resolved {
        if heap {
            input
                .state
                .load_place_content(resolved, input.view.local_mutable, false);
        }
        report_place_cells(input.state, &resolved.address, &mut roots);
        footprint(resolved, usage)
    } else {
        AccessFootprint::cells(AddressSet::from_cells([], Coverage::Partial), usage)
    };
    Ok(CallAccessPlan {
        roots,
        value_roots,
        access,
        actor: Some(actor),
        whole_reservation: false,
    })
}

/// Roots of the value an argument expression denotes, separate from roots read to evaluate it.
///
/// WHAT: a direct place read reports the place's effective roots, `copy` reports a fresh value and
///       computed shapes keep their conservative child-root union.
/// WHY: return-alias summaries describe the result's value provenance. Evaluation roots also
///      include roots that cannot be aliased by the produced value, so using them as result
///      provenance falsely extends a copied source's borrow.
pub(super) fn call_argument_value_roots(
    context: &BorrowTransferContext<'_>,
    view: OperationView<'_>,
    validation: Option<&FunctionLayout>,
    state: &BorrowState,
    expression_id: HirValueId,
    location: Option<SourceSpan>,
) -> Result<RootSet, BorrowCheckError> {
    let expression = context.expressions.expression(expression_id);
    let roots = |place: &HirPlace, span| {
        if let Some(layout) = validation {
            roots_for_place(layout, state, place, location, span, &context.diagnostics)
        } else {
            let index =
                require_place_index(view.index_of(place.root), &context.diagnostics, place)?;
            Ok(state.effective_roots(index))
        }
    };

    match &expression.kind {
        HirExpressionKind::Copy(_) => Ok(RootSet::empty(view.local_count())),

        HirExpressionKind::Load(place) => match expression.value_kind {
            ValueKind::Place | ValueKind::RValue => roots(place, expression.span),
            ValueKind::Const => Ok(RootSet::empty(view.local_count())),
        },

        _ => {
            let mut value_roots = RootSet::empty(view.local_count());
            collect_expression_roots(
                context.expressions,
                expression_id,
                &mut value_roots,
                expression.span,
                roots,
            )?;
            Ok(value_roots)
        }
    }
}

fn fallback_call_argument_effect(effect: ArgEffect) -> ArgEffect {
    match effect {
        ArgEffect::MayConsumeShared => ArgEffect::SharedBorrow,
        ArgEffect::MayConsumeMutable => ArgEffect::MutableBorrow,
        _ => effect,
    }
}

pub(super) fn call_check_context<'a, 'module>(
    input: &'a mut CallTransferContext<'_, 'module, '_, '_, '_, '_>,
    span: Option<SourceSpan>,
    location: Option<SourceSpan>,
    actor_index_hint: Option<usize>,
) -> AccessCheckContext<'a, 'module> {
    let validation = input
        .validation
        .as_mut()
        .expect("validation owns call access checks");
    AccessCheckContext {
        context: input.context,
        layout: validation.layout,
        state: input.state,
        block_id: input.block_id,
        tracker: validation.tracker,
        location,
        span,
        stats: input.stats,
        actor_index_hint,
        current_order: input.current_order,
    }
}

fn check_call_permission(
    check: &AccessCheckContext<'_, '_>,
    value_kind: ValueKind,
    access: &AccessFootprint,
    source: Option<&PlaceResolution>,
) -> Result<(), BorrowCheckError> {
    if access.usage.kind() == AccessKind::Mutable
        && let Some(source) = source
    {
        let actor = source.route.local;
        if value_kind == ValueKind::Place && !check.layout.local_mutable[actor] {
            return Err(immutable_cell_error(check, actor));
        }
        if value_kind == ValueKind::Place {
            check_cell_permission(check, source)?;
        }
        if let Some(content) = &source.content
            && let Some(restriction) =
                layer::referent_restriction(check.state, &check.layout.local_mutable, content)
        {
            return Err(read_only_access_error(
                check,
                actor,
                restriction.kind,
                restriction.source,
            ));
        }
    }
    Ok(())
}

fn record_call_argument_fact(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    argument: HirValueId,
    effect: ArgEffect,
    roots: RootSet,
    value_roots: RootSet,
    transferred: bool,
) {
    let mutable = effect.may_write();
    let optional = matches!(
        effect,
        ArgEffect::MayConsumeShared | ArgEffect::MayConsumeMutable
    );
    if optional && !roots.is_empty() {
        input
            .validation
            .as_mut()
            .expect("validation owns argument checks")
            .value_facts
            .record_optional_transfer(
                argument,
                if transferred {
                    OptionalTransferStatus::Transfer
                } else {
                    OptionalTransferStatus::Borrow
                },
                &roots,
            );
    }
    input
        .validation
        .as_mut()
        .expect("validation owns argument checks")
        .value_facts
        .record(
            argument,
            if mutable {
                ValueAccessClassification::MutableArgument
            } else {
                ValueAccessClassification::SharedRead
            },
            if mutable || optional {
                &roots
            } else {
                &value_roots
            },
        );
}
