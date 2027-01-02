//! Checked value observations and mutation checkpoints.
//!
//! Forward transfer records reads, publication changes and possible writes. Backward
//! demand then checks whether a write overlaps a retained key or selected subject a later operation
//! may observe. The demand carries the authored read site through branch and publication
//! boundaries. Replacing an entry is not a write through the key it retains.

use super::super::state::allocation_layer::identity::{AllocId, CellId, FieldKey, WrapperId};
use super::super::state::allocation_layer::publication::{StoreReceipt, retained_map_key};
use super::super::state::allocation_layer::retirement::AllocationRetirement;
use super::super::state::layout::OrderKey;
use super::super::state::{BorrowState, Coverage, DependencySet, ReceiverDependency, ValueAlt};
use super::access::operand_index::StatementAccessTracker;
use super::access::overlap::{
    AccessFootprint, GraphFootprint, Overlap, PlaceUse, graph_overlap, projected_edit_overlaps,
    writable,
};
use super::facts::{Carrier, CarrierValue, Demand, matching_carriers, visit_observed_carriers};
use crate::compiler_frontend::source::SourceSpan;
use rustc_hash::FxHashMap;

pub(super) struct CallObservationEffects {
    pub user_call: bool,
    pub observed_entry_field: Option<FieldKey>,
    /// Builtins and unsummarised calls use the operand graph. Typed calls supply instantiations.
    pub key_writes: Option<Vec<ObservationCheckpoint>>,
    pub defer_writes: bool,
}

pub(super) fn record_call_observations(
    observations: &mut ValueObservations,
    state: &BorrowState,
    tracker: &StatementAccessTracker,
    order: i32,
    call_span: Option<SourceSpan>,
    effects: CallObservationEffects,
) -> Vec<ObservationCheckpoint> {
    if !state.has_dependency_carriers() {
        return Vec::new();
    }
    let CallObservationEffects {
        user_call,
        observed_entry_field,
        key_writes,
        defer_writes,
    } = effects;
    let mut deferred = Vec::new();
    for reservation in tracker.reservations() {
        let terminal = !writable(&reservation.footprint)
            || matches!(reservation.footprint.usage, PlaceUse::WriteEntries);
        visit_observed_carriers(
            state,
            &reservation.footprint,
            terminal,
            reservation.actor,
            observed_entry_field,
            |carrier| {
                observations
                    .tail
                    .read_at(carrier, call_span.or(reservation.span))
            },
        );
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
            Some((tracker, observed_entry_field)),
            key_writes.is_none(),
        ) {
            if defer_writes {
                deferred.push(checkpoint);
            } else {
                observations.split(ObservationBoundary::Checkpoint(checkpoint));
            }
        }
    }
    for mut checkpoint in key_writes.into_iter().flatten() {
        checkpoint.pending =
            pending_reads(state, &checkpoint.candidates, tracker, observed_entry_field);
        observations.split(ObservationBoundary::Checkpoint(checkpoint));
    }
    if user_call {
        // The contract need not contain a store or result for the callee to read an entry
        // value. Its read can follow any of the call's possible writes.
        for reservation in tracker.reservations().filter(|r| writable(&r.footprint)) {
            observations.tail.observe(
                state,
                &reservation.footprint,
                true,
                reservation.actor,
                call_span.or(reservation.span),
            );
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
    pending: Option<(&StatementAccessTracker, Option<FieldKey>)>,
    writes_map_key_values: bool,
) -> Option<ObservationCheckpoint> {
    // Acquiring an exclusive alias reserves access but does not change the selected
    // cell or its entries. The eventual write has its own checkpoint.
    if !state.has_dependency_carriers() || !writable(access) || access.usage == PlaceUse::Acquire {
        return None;
    }
    let graph = GraphFootprint::of(access);
    let mut candidates = Demand::default();
    if state.has_lookup_dependency_carriers() {
        candidates.extend(matching_carriers(state, |_, deps| {
            deps.iter().any(|dependency| {
                let (entries, coverage, usage) = match dependency {
                    ReceiverDependency::Selection(cell) => {
                        return access.usage.touches_cell()
                            && super::access::overlap::cell_relation(
                                state,
                                access.address.cells(),
                                access.address.may_coverage(),
                                std::slice::from_ref(cell),
                                Coverage::Complete,
                            ) != Overlap::No;
                    }
                    ReceiverDependency::SelectionUnknown => return access.usage.touches_cell(),
                    ReceiverDependency::Lookup { entries, coverage } => {
                        (entries, coverage, PlaceUse::ReadEntries)
                    }
                    ReceiverDependency::Graph {
                        entries, coverage, ..
                    } => (entries, coverage, PlaceUse::Read),
                };
                let receiver = GraphFootprint {
                    ids: entries.as_slice(),
                    views: &[],
                    coverage: *coverage,
                    usage,
                };
                projected_edit_overlaps(state, access, receiver) != Overlap::No
                    || graph
                        .is_some_and(|graph| graph_overlap(state, graph, receiver) != Overlap::No)
            })
        }));
    }
    if writes_map_key_values
        && state.has_retained_map_keys()
        && matches!(
            access.usage,
            PlaceUse::WriteEntries | PlaceUse::Mutate { deep: true } | PlaceUse::Transfer
        )
        && let Some(graph) = graph
    {
        let deep = access.usage != PlaceUse::WriteEntries;
        let writable_only = access.usage != PlaceUse::Transfer;
        extend_map_key_candidates(
            state,
            graph.ids,
            graph.views,
            deep,
            writable_only,
            &mut candidates,
        );
    }
    if candidates.is_empty() {
        return None;
    }
    let reads = pending.map_or_else(ReadDemand::default, |(tracker, observed_entry_field)| {
        pending_reads(state, &candidates, tracker, observed_entry_field)
    });
    Some(ObservationCheckpoint {
        order,
        actor,
        span,
        candidates,
        pending: reads,
    })
}

fn pending_reads(
    state: &BorrowState,
    candidates: &Demand,
    tracker: &StatementAccessTracker,
    observed_entry_field: Option<FieldKey>,
) -> ReadDemand {
    let mut reads = ReadDemand::default();
    for reservation in tracker.reservations().filter(|r| !writable(&r.footprint)) {
        visit_observed_carriers(
            state,
            &reservation.footprint,
            true,
            reservation.actor,
            observed_entry_field,
            |carrier| {
                if candidates.contains(&carrier) {
                    reads.insert(carrier, reservation.span);
                }
            },
        );
    }
    reads
}

pub(super) fn extend_map_key_candidates(
    state: &BorrowState,
    ids: &[AllocId],
    views: &[AllocId],
    deep: bool,
    writable_only: bool,
    candidates: &mut Demand,
) {
    state.visit_reached_map_keys(ids, views, deep, writable_only, |cell, id| {
        for value in state.value_cell(cell) {
            if retained_map_key(cell, value) == Some(id)
                && let Some(carrier) = Carrier::stored(cell, value)
            {
                candidates.insert(carrier);
            }
        }
    });
}

/// Backward liveness and the authored read that keeps a retained key live on this path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct ReadDemand(
    FxHashMap<Carrier, Option<SourceSpan>>,
);

impl ReadDemand {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    #[cfg(test)]
    pub fn iter(&self) -> impl Iterator<Item = &Carrier> {
        self.0.keys()
    }

    pub fn contains(&self, carrier: &Carrier) -> bool {
        self.0.contains_key(carrier)
    }

    pub fn witness(&self, carrier: &Carrier) -> Option<SourceSpan> {
        self.0.get(carrier).copied().flatten()
    }

    pub fn merge(&mut self, other: &Self) {
        for (carrier, &span) in &other.0 {
            self.insert(carrier.clone(), span);
        }
    }

    fn insert(&mut self, carrier: Carrier, span: Option<SourceSpan>) {
        let witness = if matches!(
            carrier,
            Carrier::Cell(
                CellId::Projected(_, FieldKey::MapKey),
                CarrierValue::Allocation(_),
                _
            )
        ) {
            span
        } else {
            None
        };
        let old = self.0.entry(carrier).or_default();
        *old = join_witness(*old, witness);
    }
}

pub(in crate::compiler_frontend::analysis::borrow_checker) fn join_witness(
    left: Option<SourceSpan>,
    right: Option<SourceSpan>,
) -> Option<SourceSpan> {
    match (left, right) {
        (Some(a), Some(b)) => Some(a.min(b)),
        _ => left.or(right),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct ObservationSegment {
    pub upward_reads: ReadDemand,
    pub definite_kills: Demand,
}

impl ObservationSegment {
    pub(in crate::compiler_frontend::analysis::borrow_checker) fn read(
        &mut self,
        reads: impl IntoIterator<Item = Carrier>,
    ) {
        for carrier in reads {
            self.read_at(carrier, None);
        }
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn observe(
        &mut self,
        state: &BorrowState,
        access: &AccessFootprint,
        terminal: bool,
        actor: Option<usize>,
        span: Option<SourceSpan>,
    ) {
        visit_observed_carriers(state, access, terminal, actor, None, |carrier| {
            self.read_at(carrier, span)
        });
    }

    fn read_at(&mut self, carrier: Carrier, span: Option<SourceSpan>) {
        if !self.definite_kills.contains(&carrier) {
            self.upward_reads.insert(carrier, span);
        }
    }

    fn append(&mut self, next: Self) {
        if self.upward_reads.is_empty() && self.definite_kills.is_empty() {
            *self = next;
            return;
        }
        for (carrier, span) in next.upward_reads.0 {
            self.read_at(carrier, span);
        }
        self.definite_kills.extend(next.definite_kills);
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn apply(
        &self,
        demand: &mut ReadDemand,
    ) {
        demand
            .0
            .retain(|carrier, _| !self.definite_kills.contains(carrier));
        demand.merge(&self.upward_reads);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::compiler_frontend::analysis::borrow_checker) struct ObservationCheckpoint {
    pub order: OrderKey,
    pub actor: Option<usize>,
    pub span: Option<SourceSpan>,
    pub candidates: Demand,
    pub pending: ReadDemand,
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
        let remap_reads = |demand: &mut ReadDemand| {
            for (mut carrier, span) in std::mem::take(&mut demand.0) {
                remap_carrier(&mut carrier);
                demand.insert(carrier, span);
            }
        };
        let remap_segment = |segment: &mut ObservationSegment| {
            remap_reads(&mut segment.upward_reads);
            remap_demand(&mut segment.definite_kills);
        };
        for (segment, boundary) in &mut self.splits {
            remap_segment(segment);
            match boundary {
                ObservationBoundary::Checkpoint(checkpoint) => {
                    remap_demand(&mut checkpoint.candidates);
                    remap_reads(&mut checkpoint.pending);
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
            matching_carriers(state, |_, _| true).collect()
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
            matching_carriers(state, |_, _| true).collect()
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
        demand: &mut ReadDemand,
        mut check: impl FnMut(&'a ObservationCheckpoint, &ReadDemand),
    ) {
        self.tail.apply(demand);
        let mut exit_demand = ReadDemand::default();
        for (segment, boundary) in self.splits.iter().rev() {
            match boundary {
                ObservationBoundary::Checkpoint(checkpoint) => check(checkpoint, demand),
                ObservationBoundary::Rekey(preimages) => {
                    std::mem::swap(demand, &mut exit_demand);
                    for (entry, exit) in preimages {
                        if let Some(&span) = exit_demand.0.get(exit) {
                            demand.insert(entry.clone(), span);
                        }
                    }
                    exit_demand.0.clear();
                }
                ObservationBoundary::Publication(introduced) => {
                    demand.0.retain(|carrier, _| !introduced.contains(carrier));
                }
            }
            segment.apply(demand);
        }
    }
}
