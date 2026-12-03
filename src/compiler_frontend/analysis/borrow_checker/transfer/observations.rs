//! Checked value observations and mutation checkpoints.

use super::super::state::allocation_layer::identity::{AllocId, CellId, WrapperId};
use super::super::state::allocation_layer::publication::StoreReceipt;
use super::super::state::allocation_layer::retirement::AllocationRetirement;
use super::super::state::layout::OrderKey;
use super::super::state::{BorrowState, Coverage, DependencySet, ValueAlt};
use super::access::operand_index::StatementAccessTracker;
use super::access::overlap::{
    AccessFootprint, GraphFootprint, Overlap, PlaceUse, graph_overlap, projected_edit_overlaps,
    touches_entries, writable,
};
use super::facts::{Carrier, CarrierValue, Demand, matching_carriers, visit_observed_carriers};
use crate::compiler_frontend::source::SourceSpan;

pub(super) fn record_call_observations(
    observations: &mut ValueObservations,
    state: &BorrowState,
    tracker: &StatementAccessTracker,
    order: i32,
    call_span: Option<SourceSpan>,
    user_call: bool,
    defer_writes: bool,
) -> Vec<ObservationCheckpoint> {
    if !state.has_dependency_carriers() {
        return Vec::new();
    }
    let mut deferred = Vec::new();
    for reservation in tracker.reservations() {
        let terminal = !writable(&reservation.footprint)
            || matches!(reservation.footprint.usage, PlaceUse::WriteEntries);
        observations
            .tail
            .observe(state, &reservation.footprint, terminal, reservation.actor);
    }
    for reservation in tracker.reservations() {
        if let Some(checkpoint) = mutation_checkpoint(
            state,
            &reservation.footprint,
            reservation.actor,
            if user_call {
                call_span.or(reservation.span)
            } else {
                reservation.span
            },
            order,
            Some(tracker),
        ) {
            if defer_writes {
                deferred.push(checkpoint);
            } else {
                observations.split(ObservationBoundary::Checkpoint(checkpoint));
            }
        }
    }
    if user_call {
        // The contract need not contain a store or result for the callee to read an entry
        // value. Its read can follow any of the call's possible writes.
        for reservation in tracker.reservations().filter(|r| writable(&r.footprint)) {
            observations
                .tail
                .observe(state, &reservation.footprint, true, reservation.actor);
        }
    }
    deferred
}

pub(super) fn mutation_checkpoint(
    state: &BorrowState,
    access: &AccessFootprint,
    actor: Option<usize>,
    span: Option<SourceSpan>,
    order: i32,
    pending: Option<&StatementAccessTracker>,
) -> Option<ObservationCheckpoint> {
    if !state.has_dependency_carriers()
        || !matches!(
            access.usage,
            PlaceUse::WriteEntries | PlaceUse::Mutate { deep: true }
        ) && !(matches!(access.usage, PlaceUse::Replace | PlaceUse::Mutate { .. })
            && (access.address.may_coverage() == Coverage::Partial
                || access.address.cells().iter().any(
                    |cell| matches!(*cell, CellId::Projected(_, key) if touches_entries(key)),
                )))
    {
        return None;
    }
    let graph = GraphFootprint::of(access);
    let candidates: Demand = matching_carriers(state, |deps| {
        deps.iter().any(|dependency| {
            let receiver = GraphFootprint {
                ids: dependency.entries.as_slice(),
                views: &[],
                coverage: dependency.coverage,
                usage: PlaceUse::ReadEntries,
            };
            projected_edit_overlaps(state, access, receiver) != Overlap::No
                || graph.is_some_and(|graph| graph_overlap(state, graph, receiver) != Overlap::No)
        })
    })
    .collect();
    if candidates.is_empty() {
        return None;
    }
    let mut reads = Demand::default();
    if let Some(tracker) = pending {
        for reservation in tracker.reservations().filter(|r| !writable(&r.footprint)) {
            visit_observed_carriers(
                state,
                &reservation.footprint,
                true,
                reservation.actor,
                |carrier| {
                    if candidates.contains(&carrier) {
                        reads.insert(carrier);
                    }
                },
            );
        }
    }
    Some(ObservationCheckpoint {
        order,
        actor,
        span,
        candidates,
        pending: reads,
    })
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct ObservationSegment {
    pub upward_reads: Demand,
    pub definite_kills: Demand,
}

impl ObservationSegment {
    pub(in crate::compiler_frontend::analysis::borrow_checker) fn read(
        &mut self,
        reads: impl IntoIterator<Item = Carrier>,
    ) {
        for carrier in reads {
            self.read_carrier(carrier);
        }
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn observe(
        &mut self,
        state: &BorrowState,
        access: &AccessFootprint,
        terminal: bool,
        actor: Option<usize>,
    ) {
        visit_observed_carriers(state, access, terminal, actor, |carrier| {
            self.read_carrier(carrier)
        });
    }

    fn read_carrier(&mut self, carrier: Carrier) {
        if !self.definite_kills.contains(&carrier) {
            self.upward_reads.insert(carrier);
        }
    }

    fn append(&mut self, next: Self) {
        if self.upward_reads.is_empty() && self.definite_kills.is_empty() {
            *self = next;
            return;
        }
        self.read(next.upward_reads);
        self.definite_kills.extend(next.definite_kills);
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn apply(
        &self,
        demand: &mut Demand,
    ) {
        demand.retain(|carrier| !self.definite_kills.contains(carrier));
        demand.extend(self.upward_reads.iter().cloned());
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct ObservationCheckpoint {
    pub order: OrderKey,
    pub actor: Option<usize>,
    pub span: Option<SourceSpan>,
    pub candidates: Demand,
    pub pending: Demand,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) enum ObservationBoundary {
    Checkpoint(ObservationCheckpoint),
    Rekey(Vec<(Carrier, Carrier)>),
    Publication(Demand),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct ValueObservations {
    pub tail: ObservationSegment,
    pub splits: Vec<(ObservationSegment, ObservationBoundary)>,
}

impl ValueObservations {
    pub(in crate::compiler_frontend::analysis::borrow_checker) fn split(
        &mut self,
        boundary: ObservationBoundary,
    ) {
        self.splits.push((std::mem::take(&mut self.tail), boundary));
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn append(&mut self, next: Self) {
        let Self { tail, mut splits } = next;
        if let Some((initial, _)) = splits.first_mut() {
            let mut preceding = std::mem::replace(&mut self.tail, tail);
            preceding.append(std::mem::take(initial));
            *initial = preceding;
            if self.splits.is_empty() {
                self.splits = splits;
            } else {
                self.splits.append(&mut splits);
            }
        } else {
            self.tail.append(tail);
        }
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn publish(
        &mut self,
        receipt: StoreReceipt,
    ) {
        fn carriers(
            cells: Vec<(CellId, Vec<ValueAlt>)>,
            routes: Vec<(WrapperId, CellId, DependencySet)>,
        ) -> impl Iterator<Item = Carrier> {
            cells
                .into_iter()
                .flat_map(|(cell, values)| {
                    values
                        .into_iter()
                        .map(move |value| Carrier::Cell(cell, CarrierValue::of(&value), value.deps))
                })
                .chain(
                    routes
                        .into_iter()
                        .map(|(owner, cell, deps)| Carrier::Route(owner, cell, deps)),
                )
        }

        self.tail
            .definite_kills
            .extend(carriers(receipt.definite_old, receipt.definite_old_routes));
        if !receipt.introduced.is_empty() || !receipt.introduced_routes.is_empty() {
            let introduced = carriers(receipt.introduced, receipt.introduced_routes).collect();
            self.split(ObservationBoundary::Publication(introduced));
        }
    }

    #[cfg(test)]
    pub(in crate::compiler_frontend::analysis::borrow_checker) fn canonicalise_test_carriers(
        &mut self,
        map: impl Fn(AllocId) -> AllocId,
    ) {
        let remap_carrier = |carrier: &mut Carrier| carrier.rekey(|slot| slot, &map);
        let remap_demand = |demand: &mut Demand| {
            *demand = std::mem::take(demand)
                .into_iter()
                .map(|mut carrier| {
                    remap_carrier(&mut carrier);
                    carrier
                })
                .collect();
        };
        let remap_segment = |segment: &mut ObservationSegment| {
            remap_demand(&mut segment.upward_reads);
            remap_demand(&mut segment.definite_kills);
        };
        for (segment, boundary) in &mut self.splits {
            remap_segment(segment);
            match boundary {
                ObservationBoundary::Checkpoint(checkpoint) => {
                    remap_demand(&mut checkpoint.candidates);
                    remap_demand(&mut checkpoint.pending);
                }
                ObservationBoundary::Rekey(rows) => {
                    for (before, after) in rows.iter_mut() {
                        remap_carrier(before);
                        remap_carrier(after);
                    }
                    rows.sort_unstable();
                }
                ObservationBoundary::Publication(acquired) => remap_demand(acquired),
            }
        }
        remap_segment(&mut self.tail);
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn is_empty(&self) -> bool {
        self.splits.is_empty()
            && self.tail.upward_reads.is_empty()
            && self.tail.definite_kills.is_empty()
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn has_obligations(&self) -> bool {
        self.splits
            .iter()
            .any(|(_, boundary)| matches!(boundary, ObservationBoundary::Checkpoint(_)))
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn prune_retired_wrappers(
        &mut self,
        state: &mut BorrowState,
    ) {
        if state.has_retired_wrappers() {
            let before = self.before_rekey(state);
            state.prune_retired_wrappers();
            self.after_rekey(before, state, |slot| slot, |id| id);
        }
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn before_rekey(
        &self,
        state: &BorrowState,
    ) -> Vec<Carrier> {
        if state.has_dependency_carriers() {
            matching_carriers(state, |_| true).collect()
        } else {
            Vec::new()
        }
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn before_retirement(
        &self,
        state: &BorrowState,
        local: usize,
        retires_wrapper: bool,
    ) -> Vec<Carrier> {
        if state.retirement_may_change_carriers(local, retires_wrapper) {
            matching_carriers(state, |_| true).collect()
        } else {
            Vec::new()
        }
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn after_retirement(
        &mut self,
        before: Vec<Carrier>,
        state: &BorrowState,
        retirement: AllocationRetirement,
    ) {
        self.after_rekey(
            before,
            state,
            |slot| retirement.remap_wrapper(slot),
            |mut id| {
                retirement.remap_id(state, &mut id);
                id
            },
        );
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn after_rekey(
        &mut self,
        before: Vec<Carrier>,
        state: &BorrowState,
        wrapper: impl Fn(WrapperId) -> WrapperId,
        allocation: impl Fn(AllocId) -> AllocId,
    ) {
        if before.is_empty() {
            return;
        }
        let rekey = |old: &Carrier| {
            let mut new = old.clone();
            new.rekey(&wrapper, &allocation);
            new.exists_in(state).then_some(new)
        };
        let Some((first, renamed)) = before.iter().enumerate().find_map(|(index, old)| {
            let new = rekey(old);
            (new.as_ref() != Some(old)).then_some((index, new))
        }) else {
            return;
        };
        // Keep every surviving preimage, including unchanged carriers that coalesced with a
        // renamed one. A carrier introduced by the operation must not flow backwards.
        let mut pairs = Vec::with_capacity(before.len());
        let mut before = before.into_iter();
        pairs.extend(before.by_ref().take(first).map(|old| (old.clone(), old)));
        let first_changed = before.next().expect("a changed carrier was found");
        if let Some(renamed) = renamed {
            pairs.push((first_changed, renamed));
        }
        pairs.extend(before.filter_map(|old| rekey(&old).map(|new| (old, new))));
        self.split(ObservationBoundary::Rekey(pairs));
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn backward<'a>(
        &'a self,
        demand: &mut Demand,
        mut check: impl FnMut(&'a ObservationCheckpoint, &Demand),
    ) {
        self.tail.apply(demand);
        let mut exit_demand = Demand::default();
        for (segment, boundary) in self.splits.iter().rev() {
            match boundary {
                ObservationBoundary::Checkpoint(checkpoint) => check(checkpoint, demand),
                ObservationBoundary::Rekey(preimages) => {
                    std::mem::swap(demand, &mut exit_demand);
                    demand.extend(
                        preimages
                            .iter()
                            .filter(|(_, exit)| exit_demand.contains(exit))
                            .map(|(entry, _)| entry.clone()),
                    );
                    exit_demand.clear();
                }
                ObservationBoundary::Publication(introduced) => {
                    demand.retain(|carrier| !introduced.contains(carrier));
                }
            }
            segment.apply(demand);
        }
    }
}
