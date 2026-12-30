//! Shared fact collection and per-statement access tracking.
//!
//! These helpers are intentionally lightweight because they run for every
//! statement/terminator transfer.

use super::super::state::allocation_layer::identity::{AllocId, CellId, FieldKey, WrapperId};
use super::super::state::allocation_layer::places::ResolvedPlace;
use super::super::state::allocation_layer::publication::{retained_map_key, tracks_observation};
use super::super::state::layout::FunctionLayout;
use super::super::state::roots::RootSet;
use super::super::state::{
    BorrowState, Coverage, DependencySet, ValueAlt, ValueKind, remap_dependencies,
    remap_dependency_cells,
};
use super::super::types::{OptionalTransferStatus, ValueAccessClassification, ValueBorrowFact};
use super::access::overlap::{AccessFootprint, PlaceUse};
use crate::compiler_frontend::hir::ids::{HirValueId, LocalId};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::hash_map::Entry;

/// Identity is the stored occurrence, not the allocation it happens to hold.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in super::super) enum Carrier {
    Cell(CellId, CarrierValue, DependencySet),
    Route(WrapperId, CellId, DependencySet),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in super::super) enum CarrierValue {
    Scalar,
    Allocation(AllocId),
    Unknown,
    Absent,
}

impl Carrier {
    pub(super) fn stored(cell: CellId, value: &ValueAlt) -> Option<Self> {
        Self::stored_matching(cell, value, |_| true)
    }

    fn stored_matching(
        cell: CellId,
        value: &ValueAlt,
        matches: impl FnOnce(&DependencySet) -> bool,
    ) -> Option<Self> {
        (tracks_observation(cell, value) && matches(&value.deps))
            .then(|| Self::Cell(cell, CarrierValue::of(value), value.deps.clone()))
    }

    pub(super) fn rekey(
        &mut self,
        wrapper: impl Fn(WrapperId) -> WrapperId,
        allocation: impl Fn(AllocId) -> AllocId,
    ) {
        let (cell, deps) = match self {
            Self::Cell(cell, value, deps) => {
                if let CarrierValue::Allocation(id) = value {
                    *id = allocation(*id);
                }
                (cell, deps)
            }
            Self::Route(owner, cell, deps) => {
                *owner = wrapper(*owner);
                (cell, deps)
            }
        };
        *cell = cell.remap(&wrapper, &allocation);
        remap_dependencies(deps, &allocation);
        remap_dependency_cells(deps, |cell| cell.remap(&wrapper, |id| id));
    }
}

impl CarrierValue {
    pub(super) fn of(value: &ValueAlt) -> Self {
        match value.kind {
            ValueKind::Scalar => Self::Scalar,
            ValueKind::Allocation(value) => Self::Allocation(value.id),
            ValueKind::Unknown => Self::Unknown,
            ValueKind::Absent => Self::Absent,
        }
    }

    fn compatible(self, other: Self) -> bool {
        self == other || matches!(self, Self::Unknown) || matches!(other, Self::Unknown)
    }
}

pub(in super::super) type Demand = FxHashSet<Carrier>;

pub(super) fn matching_carriers<'a>(
    state: &'a BorrowState,
    matches: impl Fn(Option<AllocId>, &DependencySet) -> bool + Copy + 'a,
) -> impl Iterator<Item = Carrier> + 'a {
    state
        .value_cells()
        .flat_map(move |(cell, values)| {
            values.iter().filter_map(move |value| {
                Carrier::stored_matching(cell, value, |deps| {
                    matches(retained_map_key(cell, value), deps)
                })
            })
        })
        .chain(
            state
                .value_routes()
                .filter(move |(_, _, deps)| matches(None, deps))
                .map(|(owner, cell, deps)| Carrier::Route(owner, cell, deps.clone())),
        )
}

impl Carrier {
    pub(super) fn exists_in(&self, state: &BorrowState) -> bool {
        match self {
            Self::Cell(cell, value, deps) => state
                .value_cell(*cell)
                .iter()
                .any(|alt| CarrierValue::of(alt) == *value && alt.deps == *deps),
            Self::Route(owner, cell, deps) => state
                .retained_value_routes(*owner)
                .iter()
                .any(|(candidate, evidence)| candidate == cell && evidence == deps),
        }
    }
}

fn matches_alternatives(value: &ValueAlt, alternatives: &[ValueAlt]) -> bool {
    let kind = CarrierValue::of(value);
    alternatives.iter().any(|alt| {
        kind.compatible(CarrierValue::of(alt))
            && value.deps.iter().all(|dep| alt.deps.contains(dep))
    })
}

pub(super) fn visit_observed_carriers(
    state: &BorrowState,
    access: &AccessFootprint,
    terminal: bool,
    actor: Option<usize>,
    observed_entry_field: Option<FieldKey>,
    mut visit: impl FnMut(Carrier),
) {
    if !state.has_dependency_carriers() {
        return;
    }
    let content = if terminal {
        access.content.as_ref()
    } else {
        None
    };
    let observed_alt = actor
        .filter(|_| terminal && access.traversal.as_slice().is_empty())
        .and_then(|local| state.observed_payload(local));
    let partial_terminal = terminal && access.address.may_coverage() == Coverage::Partial;
    let partial_prefix = access.traversal_coverage == Coverage::Partial;
    let deep = content.filter(|content| {
        matches!(
            access.usage,
            PlaceUse::Read | PlaceUse::Mutate { deep: true }
        ) && (!content.ids.is_empty() || content.coverage == Coverage::Partial)
    });
    let entries = content
        .zip(observed_entry_field)
        .filter(|_| matches!(access.usage, PlaceUse::ReadEntries | PlaceUse::WriteEntries));
    let mut observe = |cell, values: &[ValueAlt], refine: bool| {
        for value in values {
            if let Some(carrier) = Carrier::stored_matching(cell, value, |_| {
                !refine
                    || observed_alt.map_or_else(
                        || {
                            content.is_none_or(|content| {
                                content.coverage == Coverage::Partial
                                    || matches_alternatives(value, &content.alternatives)
                            })
                        },
                        |alternatives| matches_alternatives(value, alternatives),
                    )
            }) {
                visit(carrier);
            }
        }
    };
    let partial_entries = entries
        .filter(|(content, _)| content.coverage == Coverage::Partial)
        .map(|(_, field)| field);
    let partial_deep = deep.is_some_and(|content| content.coverage == Coverage::Partial);
    if partial_prefix || partial_terminal || partial_deep || partial_entries.is_some() {
        for (cell, values) in state.value_cells() {
            let all = partial_prefix
                || partial_terminal
                || access.traversal.as_slice().contains(&cell)
                || matches!(cell, CellId::Projected(_, field) if Some(field) == partial_entries)
                || partial_deep && matches!(cell, CellId::Projected(..));
            if all || terminal && access.address.cells().contains(&cell) {
                observe(cell, values, !all);
            }
        }
    } else {
        if let Some(deep) = deep {
            state.visit_reachable_cell_rows(&deep.ids, |cell, values| observe(cell, values, false));
        }
        for &cell in access.traversal.as_slice() {
            observe(cell, state.value_cell(cell), false);
        }
        if terminal {
            for &cell in access.address.cells() {
                if !access.traversal.as_slice().contains(&cell) {
                    observe(cell, state.value_cell(cell), true);
                }
            }
        }
    }
    if let Some((entries, field)) = entries.filter(|_| partial_entries.is_none()) {
        state.visit_shared_family_cells(&entries.ids, &entries.views, field, |cell| {
            observe(cell, state.value_cell(cell), false);
        });
    }
    if let Some(actor) = actor {
        for owner in state.value_route_owners(actor) {
            for (cell, deps) in state.retained_value_routes(owner) {
                if !deps.is_empty()
                    && (access.traversal.as_slice().contains(cell)
                        || (terminal
                            || matches!(access.usage, PlaceUse::Acquire | PlaceUse::Replace))
                            && access.address.cells().contains(cell))
                {
                    visit(Carrier::Route(owner, *cell, deps.clone()));
                }
            }
        }
    }
}

pub(super) fn collect_selected_members(
    state: &BorrowState,
    receiver: &ResolvedPlace,
    into: &mut Demand,
) {
    let mut observe = |cell, values: &[ValueAlt]| {
        into.extend(
            values
                .iter()
                .filter_map(|value| Carrier::stored(cell, value)),
        );
    };
    if receiver.holder_coverage() == Coverage::Partial {
        for (cell, values) in state.value_cells() {
            if matches!(cell, CellId::Projected(_, FieldKey::Elem)) {
                observe(cell, values);
            }
        }
    } else {
        state.visit_shared_family_cells(&receiver.ids, &receiver.views, FieldKey::Elem, |cell| {
            observe(cell, state.value_cell(cell));
        });
    }
}

#[derive(Debug, Clone)]
pub(in super::super) struct ValueFactBuffer {
    local_count: usize,
    facts: FxHashMap<HirValueId, BufferedValueFact>,
    current_use_values: Vec<HirValueId>,
}

#[derive(Debug, Clone)]
struct BufferedValueFact {
    classification: ValueAccessClassification,
    roots: RootSet,
    current_use_transfer: OptionalTransferStatus,
    completed_use_transfer: Option<OptionalTransferStatus>,
    observed_in_current_use: bool,
}

impl BufferedValueFact {
    fn new(local_count: usize) -> Self {
        Self {
            classification: ValueAccessClassification::None,
            roots: RootSet::empty(local_count),
            current_use_transfer: OptionalTransferStatus::NotAttempted,
            completed_use_transfer: None,
            observed_in_current_use: false,
        }
    }
}

impl ValueFactBuffer {
    pub(in super::super) fn new(local_count: usize) -> Self {
        Self {
            local_count,
            facts: FxHashMap::default(),
            current_use_values: Vec::new(),
        }
    }

    pub(super) fn record(
        &mut self,
        value_id: HirValueId,
        classification: ValueAccessClassification,
        roots: &RootSet,
    ) {
        let entry = self.entry_for_current_use(value_id);
        entry.classification = entry.classification.merge(classification);
        entry.roots.union_with(roots);
    }

    pub(super) fn record_optional_transfer(
        &mut self,
        value_id: HirValueId,
        status: OptionalTransferStatus,
        roots: &RootSet,
    ) {
        let entry = self.entry_for_current_use(value_id);
        entry.roots.union_with(roots);
        entry.current_use_transfer = entry.current_use_transfer.merge(status);
    }

    pub(super) fn record_optional_transfer_status(
        &mut self,
        value_id: HirValueId,
        status: OptionalTransferStatus,
    ) {
        let entry = self.entry_for_current_use(value_id);
        entry.current_use_transfer = entry.current_use_transfer.merge(status);
    }

    /// Finish collecting one statement or terminator use context.
    ///
    /// A row touched only by ordinary access has an observed `NotAttempted` result. Merging that
    /// completed observation with a transfer candidate must decline the row-wide permission.
    pub(super) fn finish_use(&mut self) {
        for value_id in self.current_use_values.drain(..) {
            let entry = self
                .facts
                .get_mut(&value_id)
                .expect("a touched value row should have a buffered fact");
            entry.completed_use_transfer = Some(match entry.completed_use_transfer {
                Some(completed) => completed.merge_completed_use(entry.current_use_transfer),
                None => entry.current_use_transfer,
            });
            entry.current_use_transfer = OptionalTransferStatus::NotAttempted;
            entry.observed_in_current_use = false;
        }
    }

    pub(in super::super) fn drain_serialized<'a>(
        &'a mut self,
        layout: &'a FunctionLayout,
    ) -> impl Iterator<Item = (HirValueId, ValueBorrowFact)> + 'a {
        debug_assert!(
            self.current_use_values.is_empty(),
            "all value-fact use contexts must be completed before serialization"
        );
        // Bound retained scratch: a large earlier block must not cause small later
        // blocks to scan and clear its entire hash table on every drain.
        let oversized = (self.facts.capacity() > self.facts.len().max(32).saturating_mul(4))
            .then(|| std::mem::take(&mut self.facts));
        oversized
            .into_iter()
            .flatten()
            .chain(self.facts.drain())
            .map(move |(value_id, entry)| {
                (
                    value_id,
                    ValueBorrowFact {
                        classification: entry.classification,
                        roots: roots_to_local_ids(layout, &entry.roots),
                        optional_transfer: entry
                            .completed_use_transfer
                            .expect("every buffered value row should have a completed use"),
                    },
                )
            })
    }

    fn entry_for_current_use(&mut self, value_id: HirValueId) -> &mut BufferedValueFact {
        match self.facts.entry(value_id) {
            Entry::Occupied(mut occupied) => {
                if !occupied.get().observed_in_current_use {
                    occupied.get_mut().observed_in_current_use = true;
                    self.current_use_values.push(value_id);
                }
                occupied.into_mut()
            }
            Entry::Vacant(vacant) => {
                self.current_use_values.push(value_id);
                let mut fact = BufferedValueFact::new(self.local_count);
                fact.observed_in_current_use = true;
                vacant.insert(fact)
            }
        }
    }
}

pub(super) fn roots_to_local_ids(layout: &FunctionLayout, roots: &RootSet) -> Vec<LocalId> {
    let mut locals: Vec<_> = roots
        .iter_ones()
        .map(|index| layout.local_ids[index])
        .collect();
    // Anchors share their authored formal's label, but are appended outside LocalId order.
    if layout.local_ids.len() != layout.authored_locals().len() && locals.len() > 1 {
        locals.sort_unstable_by_key(|local| local.0);
        locals.dedup();
    }
    locals
}
