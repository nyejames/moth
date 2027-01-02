//! Conflict detection helpers for borrow-transfer access checks.
//!
//! WHAT: classifies when a requested access overlaps an active borrow state.
//! WHY: transfer logic needs one place to keep borrow-conflict rules deterministic and testable.

#[cfg(test)]
mod tests;

use super::super::observations::{ObservationBoundary, mutation_checkpoint};
use super::layer::{projection_key, resolve_place};
use super::operand_index::{AccessReservation, ReservationIndex};
use super::overlap::{
    AccessFootprint, Overlap, PlaceUse, deep, footprint, graph_relation, into_footprint, overlap,
    overlap_with_detachment, reservation_overlap,
};
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckError;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::{
    CellId, FieldKey, WrapperAge, WrapperId,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::places::{
    AddressSet, PlaceResolution,
};
use crate::compiler_frontend::analysis::borrow_checker::state::layout::{
    FunctionLayout, FutureUseKind,
};
use crate::compiler_frontend::analysis::borrow_checker::state::roots::RootSet;
use crate::compiler_frontend::analysis::borrow_checker::state::{BorrowState, Coverage, SmallSet};
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::{
    AccessCheckContext, BORROW_ACCESS, BorrowTransferContext, MutableAccessPolicy, TRANSFER_ACCESS,
};
use crate::compiler_frontend::analysis::borrow_checker::types::{AccessKind, LocalMode};
use crate::compiler_frontend::compiler_messages::{
    BorrowAccessKind, DiagnosticPlace, InvalidMutableAccessReason,
};
use crate::compiler_frontend::hir::expressions::HirExpressionKind;
use crate::compiler_frontend::hir::hir_side_table::{CallOperandStageKind, HirLocalOriginKind};
use crate::compiler_frontend::hir::ids::BlockId;
use std::cell::OnceCell;

pub(super) fn check_access(
    check: &mut AccessCheckContext<'_, '_>,
    roots: &RootSet,
    access: AccessFootprint,
    source: Option<&PlaceResolution>,
    policy: MutableAccessPolicy,
) -> Result<(), BorrowCheckError> {
    validate_access(check, &access, source, policy, false)?;
    if check.state.has_dependency_carriers() {
        let terminal = matches!(
            access.usage,
            PlaceUse::Read
                | PlaceUse::ReadValue
                | PlaceUse::ReadDiscriminant
                | PlaceUse::ReadEntries
                | PlaceUse::WriteEntries
        );
        check.stats.observations.tail.observe(
            check.state,
            &access,
            terminal,
            check.actor_index_hint,
            check.span,
        );
        if let Some(checkpoint) = mutation_checkpoint(
            check.state,
            &access,
            check.actor_index_hint,
            check.span,
            check.current_order,
            None,
            policy.edits_text,
        ) {
            check
                .stats
                .observations
                .split(ObservationBoundary::Checkpoint(checkpoint));
        }
    }
    publish_access(check, roots, access);
    Ok(())
}

pub(super) fn validate_call_access(
    check: &AccessCheckContext<'_, '_>,
    access: &AccessFootprint,
    source: Option<&PlaceResolution>,
) -> Result<(), BorrowCheckError> {
    validate_access(check, access, source, BORROW_ACCESS, true)
}

/// Whether nothing can still observe a value that this operation may take over.
///
/// An optimisation probe reports nothing and never rejects the source. The caller compares the
/// operation's own operands, because they aren't observers yet.
pub(super) fn is_exclusive_for_transfer(
    check: &AccessCheckContext<'_, '_>,
    access: &mut AccessFootprint,
    source: Option<&PlaceResolution>,
) -> Result<bool, BorrowCheckError> {
    // The access rule exempts the binding read here and the slots that own its storage, because
    // they are the route to the value. A transfer also needs every one of them to be finished.
    let owners = source.into_iter().flat_map(|source| {
        let slots = source.address.cells().iter().filter_map(|cell| match cell {
            CellId::Slot(slot) => Some(*slot),
            CellId::Projected(..) => None,
        });
        slots.chain(source.projection_owner())
    });
    let route = owners
        .filter(|slot| !slot.is_call_owned())
        .map(|slot| slot.local)
        .chain(check.actor_index_hint);
    for local in route {
        let future = check
            .layout
            .future_use_kind(check.block_id, local, check.current_order);
        if future != FutureUseKind::None {
            return Ok(false);
        }
    }

    // A whole value left behind can share storage with the part taken from it. A scalar field is
    // stored in its holder, so it is always a part.
    let belongs_elsewhere = match &access.content {
        Some(content) => check.state.may_belong_elsewhere(&content.ids),
        None => !check.state.holds_whole_value(&access.address),
    };
    if belongs_elsewhere {
        return Ok(false);
    }

    let usage = std::mem::replace(&mut access.usage, PlaceUse::Transfer);
    let result = validate_access(check, access, source, TRANSFER_ACCESS, true);
    // A lookup or callback result can depend on this value without reaching its storage.
    let is_lent = result.is_ok()
        && mutation_checkpoint(
            check.state,
            access,
            check.actor_index_hint,
            check.span,
            check.current_order,
            None,
            TRANSFER_ACCESS.edits_text,
        )
        .is_some();
    access.usage = usage;
    match result {
        Ok(()) => Ok(!is_lent),
        Err(BorrowCheckError::Diagnostic(_)) => Ok(false),
        Err(error) => Err(error),
    }
}

pub(super) fn publish_access(
    check: &mut AccessCheckContext<'_, '_>,
    roots: &RootSet,
    footprint: AccessFootprint,
) -> Option<ReservationIndex> {
    check.stats.conflicts_checked += 1;
    check.tracker.report(roots, footprint.usage.kind());
    if !check.tracker.transient_operand_reads {
        Some(check.tracker.reserve(AccessReservation {
            footprint,
            actor: check.actor_index_hint,
            span: check.span,
            operand_order: check.tracker.operand_order,
            whole_reservation: check.tracker.reserving_whole,
        }))
    } else {
        None
    }
}

fn validate_access(
    check: &AccessCheckContext<'_, '_>,
    access: &AccessFootprint,
    source: Option<&PlaceResolution>,
    policy: MutableAccessPolicy,
    call_argument: bool,
) -> Result<(), BorrowCheckError> {
    if check.context.call_operands.is_none() {
        return validate_access_in_scope::<false>(check, access, source, policy, call_argument);
    }
    validate_access_in_scope::<true>(check, access, source, policy, call_argument)
}

fn validate_access_in_scope<const SCOPED: bool>(
    check: &AccessCheckContext<'_, '_>,
    access: &AccessFootprint,
    source: Option<&PlaceResolution>,
    policy: MutableAccessPolicy,
    call_argument: bool,
) -> Result<(), BorrowCheckError> {
    let actor = check.actor_index_hint;
    let kind = access.usage.kind();
    let mutable = kind == AccessKind::Mutable;
    if mutable {
        validate_guard_selections(check, access)?;
    }
    let reserving_whole = check.tracker.reserving_whole;
    let activity = AliasActivityContext {
        layout: check.layout,
        block_id: check.block_id,
        current_order: check.current_order,
        // Linear order can place a reachable later read before this one, so a transfer needs
        // the control-flow answer even for a compiler temporary.
        preserve_cfg_future_use_activity: policy.strict_move_exclusivity
            || preserves_cfg_future_use_activity(check.context, check.layout, actor),
    };
    let diagnostics = &check.context.diagnostics;
    let describe = |index: usize| diagnostics.local_place(check.layout.local_ids[index]);
    let place = || actor.map_or(DiagnosticPlace::Unknown, describe);
    let reject_mutation = |candidate: usize| {
        diagnostics.invalid_mutable_access(
            place(),
            InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
            Some(describe(candidate)),
            diagnostics.local_source_span(check.layout.local_ids[candidate]),
            check.span,
        )
    };
    let old_projection = OnceCell::new();
    let derivation = source
        .filter(|_| !policy.strict_move_exclusivity)
        .map(|place| check.state.binding(place.route.local).derivation());

    let candidate_conflicts = |local, wrapped, mode| {
        if Some(local) == actor
            || mode == LocalMode::UNINIT
            || derivation.is_some_and(|roots| roots.contains(local))
            || SCOPED
                && check
                    .context
                    .is_scoped_operand_holder(check.layout.local_ids[local])
        {
            return false;
        }
        let source_alias = wrapped
            && check.layout.local_mutable[local]
            && !matches!(diagnostics.local_origin_kind(check.layout.local_ids[local]),
                Some(kind) if kind != HirLocalOriginKind::User);
        if (!mutable || reserving_whole) && !source_alias {
            return false;
        }
        let active = is_local_active_for_alias_conflict(
            &activity,
            local,
            wrapped,
            source_alias,
            policy.strict_move_exclusivity,
        ) || source_alias && !mutable && local_alias_never_read(check.layout, local);
        if !active && (!policy.strict_move_exclusivity || !wrapped) {
            return false;
        }
        let mut resolved = check
            .state
            .resolve_place_path(local, &check.layout.local_mutable, []);
        if !active && !resolved.address.cells().iter().any(|cell| {
            matches!(cell, CellId::Slot(WrapperId { age: WrapperAge::Current, local: owner }) if *owner != local)
        })
        {
            return false;
        }
        let slot = WrapperId::current(local);
        let owns_slot = !wrapped && resolved.address.definite() == Some(CellId::Slot(slot));
        let terminal_owner =
            owns_slot && source.is_some_and(|place| place.names_terminal_slot(slot));
        if terminal_owner && access.address.definite() == Some(CellId::Slot(slot)) {
            return false;
        }
        let usage = if source_alias {
            PlaceUse::Mutate { deep: true }
        } else {
            PlaceUse::Read
        };
        if check.layout.local_has_in_place_mutation_surface[local] {
            check
                .state
                .load_place_content(&mut resolved, &check.layout.local_mutable, false);
        }
        if owns_slot
            && source.and_then(PlaceResolution::projection_owner) == Some(slot)
            && let Some(content) = &resolved.content
            && !access.address.cells().is_empty()
            && access.address.cells().iter().all(|cell| {
                matches!(cell, CellId::Projected(holder, _) if
                check.state.alloc_reaches_typed(&content.ids, *holder, true, false))
            })
        {
            // A writer uses this owner's captured cell, not an independent observation.
            return false;
        }
        let holder_route = if !mutable
            && access.usage != PlaceUse::ReadDiscriminant
            && let Some(actor) = actor
            && source.is_some_and(|source| {
                source.route.projected
                    || source.address.cells().iter().any(|cell| {
                        matches!(cell, CellId::Slot(slot)
                            if !slot.is_call_owned() && slot.local == actor)
                    })
            }) {
            resolved
                .projected_holder_route(actor)
                .map(|isolated| (actor, isolated))
        } else {
            None
        };
        let mut candidate = into_footprint(resolved, usage);
        if terminal_owner {
            // Exempt this slot alternative only. The owner's content may still observe a
            // different projected write alternative of a joined destination.
            candidate.address = AddressSet::from_cells([], Coverage::Complete);
        }
        if let Some((actor, isolated)) = holder_route
            && !holder_routes_separate(check.state, access, &candidate, actor, isolated)
        {
            return true;
        }
        let detached = access
            .content
            .as_ref()
            .zip(candidate.content.as_ref())
            .is_some_and(|(a, b)| {
                (actor.is_some_and(|actor| check.state.detached_from(actor, &b.ids))
                    || check.state.detached_from(local, &a.ids))
                    // A removed element can still share a part with the elements left behind.
                    && !(access.usage == PlaceUse::Transfer
                        && check.state.may_belong_elsewhere(&b.ids))
            });
        if matches!(access.usage, PlaceUse::Replace)
            && wrapped
            && access.address.cells().iter().any(|cell| {
                matches!(
                    cell,
                    CellId::Projected(_, FieldKey::Field(_) | FieldKey::Payload { .. })
                )
            })
            && candidate.address.cells().iter().any(|cell| {
                matches!(
                    cell,
                    CellId::Projected(_, FieldKey::Field(_) | FieldKey::Payload { .. })
                )
            })
            && let Some(source) = source
            && !detached
        {
            // A retained field route can observe a shared old child. Replacing the cell
            // does not write that child or conflict with an independently acquired value.
            let old = old_projection.get_or_init(|| {
                let mut old = source.clone();
                check
                    .state
                    .load_place_content(&mut old, &check.layout.local_mutable, false);
                into_footprint(old, PlaceUse::Read)
            });
            if graph_relation(check.state, old, &candidate) != Overlap::No {
                return true;
            }
        }
        overlap_with_detachment(check.state, access, &candidate, detached) != Overlap::No
    };
    let mut conflicting = check.state.wrapper_locals().find(|&local| {
        if !mutable && !check.layout.local_mutable[local] {
            return false;
        }
        let mode = check.state.binding_mode(local);
        let alias = mode.contains(LocalMode::ALIAS);
        (mutable || alias) && candidate_conflicts(local, alias, mode)
    });
    if mutable
        && (access.content.is_some()
            || access
                .address
                .cells()
                .iter()
                .any(|cell| matches!(cell, CellId::Projected(..))))
    {
        let end = conflicting.unwrap_or(check.layout.local_count());
        let graph_edges = check.state.has_alloc_edges();
        let mut origins = SmallSet::Empty;
        let mut unknown_origin = false;
        let mut record_origin = |id| match check.state.alloc_origin_local(id) {
            Some(local) => origins.insert(local),
            None => unknown_origin = true,
        };
        if let Some(content) = &access.content {
            content.ids.iter().copied().for_each(&mut record_origin);
            if deep(access) && graph_edges {
                let held = if access.usage == PlaceUse::Transfer {
                    check.state.alloc_readable_closure(&content.ids)
                } else {
                    check.state.alloc_writable_closure(&content.ids)
                };
                held.into_iter().for_each(&mut record_origin);
            }
        }
        for &cell in access.address.cells() {
            if let CellId::Projected(holder, _) = cell {
                record_origin(holder);
            }
        }
        let matches_plain_origin = |local| {
            if Some(local) == actor {
                return false;
            }
            let roots = check.state.binding(local).value_roots();
            if roots.is_empty() {
                origins.as_slice().contains(&local)
            } else {
                graph_edges
                    || unknown_origin
                    || origins
                        .as_slice()
                        .iter()
                        .any(|&origin| roots.contains(origin))
            }
        };
        conflicting = (0..end)
            .find(|&local| {
                matches_plain_origin(local)
                    && !check.state.has_wrapped_binding(local)
                    && candidate_conflicts(local, false, check.state.binding_mode(local))
            })
            .or(conflicting);
        if let Some(local) = check
            .state
            .allocation_observer_locals()
            .filter(|&local| {
                local < conflicting.unwrap_or(check.layout.local_count())
                    && !check.state.has_wrapped_binding(local)
                    && !matches_plain_origin(local)
                    && candidate_conflicts(local, false, check.state.binding_mode(local))
            })
            .min()
        {
            conflicting = Some(local);
        }
    }
    if let Some(candidate) = conflicting {
        if !mutable
            || (!policy.strict_move_exclusivity
                && activity.preserve_cfg_future_use_activity
                && has_cfg_future_use_after_linear_expiry(
                    check.layout,
                    candidate,
                    check.block_id,
                    check.current_order,
                )
                && is_shared_alias_conflict(check.context, check.layout, candidate))
        {
            return Err(diagnostics.shared_mutable_conflict(
                place(),
                if mutable {
                    BorrowAccessKind::Shared
                } else {
                    BorrowAccessKind::Mutable
                },
                borrow_access_kind(kind),
                Some(describe(candidate)),
                diagnostics.local_source_span(check.layout.local_ids[candidate]),
                check.span,
            ));
        }
        return Err(reject_mutation(candidate));
    }
    if SCOPED && check.state.has_held_call_operands() {
        validate_held_access(check, access, source, call_argument)?;
    }
    if let Some(existing) = check.tracker.conflict(access, |existing| {
        if check.tracker.operand_order.is_some()
            && check.tracker.operand_order == existing.operand_order
        {
            return false;
        }
        let prior = &existing.footprint;
        let prior_kind = prior.usage.kind();
        if phases_compatible(
            kind,
            reserving_whole,
            prior_kind,
            existing.whole_reservation,
        ) {
            return false;
        }
        !(policy.allow_prior_shared && prior_kind != AccessKind::Mutable)
            && reservation_overlap(check.state, access, prior, call_argument)
    }) {
        let prior = existing.footprint.usage.kind();
        if mutable && prior == AccessKind::Mutable {
            return Err(diagnostics.multiple_mutable_borrows(
                place(),
                existing.actor.map(describe),
                existing.span,
                check.span,
            ));
        }
        return Err(diagnostics.shared_mutable_conflict(
            place(),
            borrow_access_kind(prior),
            borrow_access_kind(kind),
            existing.actor.map(describe),
            existing.span,
            check.span,
        ));
    }
    Ok(())
}

/// A guard protects its selected projections even when no tag was tested. Check the current
/// alias graph so unrelated siblings stay writable and replacement through an alias conflicts.
fn validate_guard_selections(
    check: &AccessCheckContext<'_, '_>,
    access: &AccessFootprint,
) -> Result<(), BorrowCheckError> {
    let expressions = check.context.expressions;
    let view = super::super::OperationView::from_layout(check.layout);
    for selection in check
        .context
        .guard_selections
        .guard_selections_for_block(check.block_id)
    {
        let subject = expressions.expression(selection.scrutinee);
        let HirExpressionKind::Load(place) = &subject.kind else {
            continue;
        };
        let Some(mut resolved) = resolve_place(view, check.state, expressions, place) else {
            continue;
        };
        check
            .state
            .load_place_content(&mut resolved, view.local_mutable, false);
        let selected = footprint(&resolved, PlaceUse::ReadDiscriminant);
        let conflicts = selection.protects_tag
            && overlap(check.state, access, &selected) != Overlap::No
            || selection.captures.iter().any(|capture| {
                let Some(root) = view.index_of(place.root) else {
                    return false;
                };
                let projections = expressions
                    .projections(place.projections)
                    .iter()
                    .map(projection_key)
                    .chain(std::iter::once(projection_key(&capture.projection)));
                let mut capture_place =
                    check
                        .state
                        .resolve_place_path(root, view.local_mutable, projections);
                check
                    .state
                    .load_place_content(&mut capture_place, view.local_mutable, false);
                let captured = footprint(&capture_place, PlaceUse::Read);
                overlap(check.state, access, &captured) != Overlap::No
            });
        if conflicts {
            let diagnostics = &check.context.diagnostics;
            return Err(diagnostics.shared_mutable_conflict(
                check
                    .actor_index_hint
                    .map_or(DiagnosticPlace::Unknown, |local| {
                        diagnostics.local_place(check.layout.local_ids[local])
                    }),
                BorrowAccessKind::GuardSelection,
                BorrowAccessKind::Mutable,
                Some(diagnostics.local_place(place.root)),
                subject.span,
                check.span,
            ));
        }
    }
    Ok(())
}

fn phases_compatible(
    kind: AccessKind,
    whole: bool,
    prior_kind: AccessKind,
    prior_whole: bool,
) -> bool {
    whole && prior_kind != AccessKind::Mutable || prior_whole && kind != AccessKind::Mutable
}

#[cold]
fn validate_held_access(
    check: &AccessCheckContext<'_, '_>,
    access: &AccessFootprint,
    source: Option<&PlaceResolution>,
    call_argument: bool,
) -> Result<(), BorrowCheckError> {
    let kind = access.usage.kind();
    let mutable = kind == AccessKind::Mutable;
    let actor = check.actor_index_hint;
    let operand = check.tracker.operand_key;
    let reserving_whole = check.tracker.reserving_whole;
    let diagnostics = &check.context.diagnostics;
    let describe = |index: usize| diagnostics.local_place(check.layout.local_ids[index]);
    let place = || actor.map_or(DiagnosticPlace::Unknown, describe);
    let existing = check
        .state
        .held_call_operands()
        .filter(|held| Some(held.key) != operand)
        .filter(|held| {
            let Some(prior) = &held.access else {
                return false;
            };
            let prior_kind = prior.usage.kind();
            let prior_whole = !mutable
                && check
                    .context
                    .call_operands
                    .and_then(|schedule| schedule.stage_for_slot(held.key))
                    .is_some_and(|stage| stage.kind == CallOperandStageKind::Whole);
            if phases_compatible(kind, reserving_whole, prior_kind, prior_whole) {
                return false;
            }
            let same_call = call_argument && operand.is_some_and(|key| key.site == held.key.site);
            if reservation_overlap(check.state, access, prior, same_call) {
                return true;
            }
            // The tracked pin's binding still carries the typed rebound-holder route.
            !mutable
                && prior_kind == AccessKind::Mutable
                && actor.is_some_and(|actor| {
                    source.is_some_and(|source| {
                        source.route.projected
                            || source.address.cells().iter().any(|cell| {
                                matches!(cell, CellId::Slot(slot)
                                    if !slot.is_call_owned() && slot.local == actor)
                            })
                    }) && check
                        .state
                        .held_call_operand_conflict_wrappers(held.key)
                        .iter()
                        .any(|&wrapper| {
                            check
                                .context
                                .is_scoped_operand_holder(check.layout.local_ids[wrapper.local])
                                && check
                                    .state
                                    .resolve_place_wrapper(wrapper, &check.layout.local_mutable)
                                    .projected_holder_route(actor)
                                    .is_some_and(|isolated| {
                                        !holder_routes_separate(
                                            check.state,
                                            access,
                                            prior,
                                            actor,
                                            isolated,
                                        )
                                    })
                        })
                })
        })
        .min_by_key(|held| (held.start_order, held.key));
    let Some(existing) = existing else {
        return Ok(());
    };
    let prior = existing
        .access
        .as_ref()
        .expect("only accesses overlap")
        .usage
        .kind();
    let holder = check
        .state
        .held_call_operand_conflict_wrappers(existing.key)
        .first()
        .map(|wrapper| wrapper.local)
        .filter(|&local| {
            check
                .context
                .is_scoped_operand_holder(check.layout.local_ids[local])
        })
        .or(existing.actor)
        .map(describe);
    let same_site = operand.is_some_and(|current| current.site == existing.key.site);
    Err(if !mutable || same_site && prior == AccessKind::Shared {
        diagnostics.shared_mutable_conflict(
            place(),
            borrow_access_kind(prior),
            borrow_access_kind(kind),
            holder,
            existing.issue,
            check.span,
        )
    } else if same_site {
        diagnostics.multiple_mutable_borrows(place(), holder, existing.issue, check.span)
    } else {
        diagnostics.invalid_mutable_access(
            place(),
            InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
            holder,
            existing.issue,
            check.span,
        )
    })
}

/// A read through the recorded holder occurrence is conservative across a rebind unless
/// both the old capture and the new holder prove independent slot ownership.
fn holder_routes_separate(
    state: &BorrowState,
    read: &AccessFootprint,
    writer: &AccessFootprint,
    actor: usize,
    isolated: bool,
) -> bool {
    let [CellId::Projected(holder, _)] = read.address.cells() else {
        return false;
    };
    if !state.alloc_singular(*holder)
        || read.address.coverage != Coverage::Complete
        || writer.address.coverage != Coverage::Complete
    {
        return false;
    }
    let siblings = writer
        .address
        .cells()
        .iter()
        .all(|cell| matches!(cell, CellId::Projected(other, _) if holder == other));
    siblings
        || isolated
            && state.alloc_origin_local(*holder) == Some(actor)
            && !state.has_layer_binding(actor)
            && writer
                .address
                .cells()
                .iter()
                .all(|cell| matches!(cell, CellId::Projected(other, _) if holder != other))
}

fn borrow_access_kind(access: AccessKind) -> BorrowAccessKind {
    match access {
        AccessKind::Shared => BorrowAccessKind::Shared,
        AccessKind::Mutable => BorrowAccessKind::Mutable,
    }
}

struct AliasActivityContext<'a> {
    layout: &'a FunctionLayout,
    block_id: BlockId,
    current_order: i32,
    preserve_cfg_future_use_activity: bool,
}

fn is_local_active_for_alias_conflict(
    activity: &AliasActivityContext<'_>,
    local: usize,
    wrapped: bool,
    source_alias: bool,
    strict: bool,
) -> bool {
    if !strict && !wrapped {
        return activity.layout.future_use_kind(
            activity.block_id,
            local,
            activity.current_order - 1,
        ) != FutureUseKind::None;
    }
    let mutable = activity.layout.local_mutable[local];
    if activity.layout.local_last_use_order[local] < 0 {
        return mutable;
    }
    if !activity
        .layout
        .local_is_expired(local, activity.current_order)
        && (!activity.preserve_cfg_future_use_activity
            || activity.layout.future_use_kind(
                activity.block_id,
                local,
                activity.current_order - 1,
            ) != FutureUseKind::None)
    {
        return true;
    }
    if activity.preserve_cfg_future_use_activity
        && ((source_alias
            && activity
                .layout
                .local_has_future_assignment(activity.block_id, local))
            || has_cfg_future_use_after_linear_expiry(
                activity.layout,
                local,
                activity.block_id,
                activity.current_order,
            ))
    {
        return true;
    }
    strict && mutable
}

// WHAT: Limits CFG future-use retention to source-semantic access actors.
// WHY: compiler-temporary rebinding in template lowering is not a source mutation and must keep
//      its existing linear-expiry behaviour.
fn preserves_cfg_future_use_activity(
    context: &BorrowTransferContext<'_>,
    layout: &FunctionLayout,
    actor_index_hint: Option<usize>,
) -> bool {
    actor_index_hint.is_none_or(|actor_index| {
        !matches!(
            context
                .diagnostics
                .local_origin_kind(layout.local_ids[actor_index]),
            Some(HirLocalOriginKind::CompilerTemp)
        )
    })
}

fn has_cfg_future_use_after_linear_expiry(
    layout: &FunctionLayout,
    local_index: usize,
    block_id: BlockId,
    current_order: i32,
) -> bool {
    layout.local_is_expired(local_index, current_order)
        && matches!(
            layout.future_use_kind(block_id, local_index, current_order),
            FutureUseKind::May | FutureUseKind::Must
        )
}

fn is_shared_alias_conflict(
    context: &BorrowTransferContext<'_>,
    layout: &FunctionLayout,
    local_index: usize,
) -> bool {
    !layout.local_mutable[local_index]
        || matches!(
            context
                .diagnostics
                .local_origin_kind(layout.local_ids[local_index]),
            Some(HirLocalOriginKind::CompilerTemp)
        )
}

fn local_alias_never_read(layout: &FunctionLayout, local_index: usize) -> bool {
    let first_write = layout.local_first_write_order[local_index];
    let last_use = layout.local_last_use_order[local_index];
    first_write >= 0 && first_write == last_use
}
