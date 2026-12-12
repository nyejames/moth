//! Storage publication, observation invalidation and carrier receipts.

#[cfg(test)]
#[path = "tests/publication.rs"]
mod tests;

use super::super::roots::RootSet;
use super::super::store::{TypedStore, TypedWrite};
use super::super::{
    BorrowState, CapturedValue, Coverage, DependencySet, ReceiverDependency, SmallSet, StoredValue,
    ValueAlt, ValueAlternatives, ValueKind, compact_alternatives, inherit_dependencies,
    merge_alternatives, normalize_stored_values,
};
use super::bindings::BindingTarget;
use super::graph::Edge;
use super::identity::{AllocBase, AllocId, AllocTable, CellId, FieldKey, WrapperAge, WrapperId};
use super::places::AddressSet;
use super::{AllocationExtras, AllocationLayer, index_base_rows, remove_hash_bucket_member};
use crate::compiler_frontend::analysis::borrow_checker::types::LocalMode;
use crate::compiler_frontend::instrumentation::{
    FrontendCounter, add_frontend_counter, increment_frontend_counter,
};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::{BTreeMap, BTreeSet};

pub(in super::super::super) type StoreReceipt = PublicationCarriers;

/// Map keys protect the stored allocation even when they carry no receiver loan.
pub(in super::super::super) fn retained_map_key(cell: CellId, value: &ValueAlt) -> Option<AllocId> {
    match (cell, value.kind) {
        (CellId::Projected(_, FieldKey::MapKey), ValueKind::Allocation(value)) => Some(value.id),
        _ => None,
    }
}

pub(in super::super::super) fn tracks_observation(cell: CellId, value: &ValueAlt) -> bool {
    !value.deps.is_empty() || retained_map_key(cell, value).is_some()
}

/// Keep entry and exit coordinates separate: the same key can name two occurrences.
#[derive(Debug, Default)]
pub(in super::super::super) struct PublicationCarriers {
    pub definite_old: Vec<(CellId, ValueAlternatives)>,
    pub introduced: Vec<(CellId, ValueAlternatives)>,
    pub definite_old_routes: Vec<(WrapperId, CellId, DependencySet)>,
    pub introduced_routes: Vec<(WrapperId, CellId, DependencySet)>,
}

impl PublicationCarriers {
    pub(in super::super::super) fn record(
        &mut self,
        entry_cell: CellId,
        old: &[ValueAlt],
        exit_cell: CellId,
        incoming: &[ValueAlt],
        definite: bool,
    ) {
        if definite {
            Self::add(
                &mut self.definite_old,
                entry_cell,
                old.iter().filter(|alt| tracks_observation(entry_cell, alt)),
            );
        }
        Self::add(
            &mut self.introduced,
            exit_cell,
            incoming.iter().filter(|alt| {
                tracks_observation(exit_cell, alt)
                    && (definite || !old.iter().any(|old| old.same_carrier(alt)))
            }),
        );
    }

    pub(in super::super::super) fn record_routes(
        &mut self,
        wrapper: WrapperId,
        old: &[(CellId, DependencySet)],
        incoming: &[(CellId, DependencySet)],
        definite: bool,
    ) {
        if definite {
            self.definite_old_routes.extend(
                old.iter()
                    .filter(|(_, deps)| !deps.is_empty())
                    .map(|(cell, deps)| (wrapper, *cell, deps.clone())),
            );
        }
        self.introduced_routes.extend(
            incoming
                .iter()
                .filter(|route| !route.1.is_empty() && (definite || !old.contains(route)))
                .map(|(cell, deps)| (wrapper, *cell, deps.clone())),
        );
    }

    pub(in super::super::super) fn append(&mut self, receipt: Self) {
        fn append_rows(
            target: &mut Vec<(CellId, ValueAlternatives)>,
            source: Vec<(CellId, ValueAlternatives)>,
        ) {
            if target.is_empty() {
                *target = source;
                return;
            }
            for (cell, values) in source {
                match target.binary_search_by_key(&cell, |row| row.0) {
                    Ok(index) => {
                        let existing = &mut target[index].1;
                        existing.extend(values);
                        existing.sort_unstable();
                        existing.dedup();
                    }
                    Err(index) => target.insert(index, (cell, values)),
                }
            }
        }
        append_rows(&mut self.definite_old, receipt.definite_old);
        append_rows(&mut self.introduced, receipt.introduced);
        self.definite_old_routes.extend(receipt.definite_old_routes);
        self.introduced_routes.extend(receipt.introduced_routes);
    }

    pub(in super::super::super) fn intersect(&mut self, other: &Self) {
        let intersect = |rows: &mut Vec<(CellId, ValueAlternatives)>,
                         other: &[(CellId, ValueAlternatives)]| {
            rows.retain_mut(|(cell, values)| {
                let Ok(index) = other.binary_search_by_key(cell, |(cell, _)| *cell) else {
                    return false;
                };
                let other_values = &other[index].1;
                values.retain(|value| {
                    // A row can restrict the same occurrence without changing its carrier.
                    other_values.binary_search(value).is_ok()
                        || matches!(value.kind, ValueKind::Allocation(_))
                            && other_values.iter().any(|other| value.same_carrier(other))
                });
                !values.is_empty()
            });
        };
        intersect(&mut self.definite_old, &other.definite_old);
        intersect(&mut self.introduced, &other.introduced);
        self.definite_old_routes
            .retain(|route| other.definite_old_routes.contains(route));
        self.introduced_routes
            .retain(|route| other.introduced_routes.contains(route));
    }

    fn add<'a>(
        rows: &mut Vec<(CellId, ValueAlternatives)>,
        cell: CellId,
        values: impl Iterator<Item = &'a ValueAlt>,
    ) {
        let mut values = values.peekable();
        if values.peek().is_none() {
            return;
        }
        let existing = match rows.binary_search_by_key(&cell, |row| row.0) {
            Ok(index) => {
                let existing = &mut rows[index].1;
                existing.extend(values.cloned());
                existing
            }
            Err(index) => {
                rows.insert(index, (cell, values.cloned().collect()));
                &mut rows[index].1
            }
        };
        existing.sort_unstable();
        existing.dedup();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super::super) enum Replacement {
    May,
    Must,
}

/// The snapshots describe the final member occurrences, not executed insertions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in super::super::super) struct FamilyMember {
    pub value: CapturedValue,
    pub at_most_once: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in super::super::super) enum FamilyUpdate {
    Reset(EntryFamilies),
    Extend(FieldKey, FamilyMember),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super::super) enum EntryFamilies {
    Elements,
    MapEntries,
}

impl EntryFamilies {
    fn selectors(self) -> &'static [FieldKey] {
        match self {
            Self::Elements => &[FieldKey::Elem],
            Self::MapEntries => &[FieldKey::Elem, FieldKey::MapKey],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Observation {
    pub(super) local: usize,
    pub(super) values: Vec<StoredValue>,
    pub(super) views: Vec<AllocId>,
    pub(super) alternatives: ValueAlternatives,
    pub(super) readonly: bool,
}

/// Projected holders can overlap across bases; a different selector never overlaps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ObservationRoute {
    Incomplete,
    Slot(WrapperId),
    Selector(FieldKey),
}

fn value_allocations(value: &ValueAlt) -> impl Iterator<Item = AllocId> + '_ {
    let stored = match value.kind {
        ValueKind::Allocation(stored) => Some(stored.id),
        _ => None,
    };
    stored.into_iter().chain(
        value
            .deps
            .iter()
            .flat_map(|dep| dep.entries.as_slice().iter().copied()),
    )
}

fn observation_routes(address: &AddressSet) -> BTreeSet<ObservationRoute> {
    if address.coverage != Coverage::Complete {
        return [ObservationRoute::Incomplete].into_iter().collect();
    }
    address
        .cells()
        .iter()
        .map(|cell| match *cell {
            CellId::Slot(slot) => ObservationRoute::Slot(slot),
            CellId::Projected(_, key) => ObservationRoute::Selector(key),
        })
        .collect()
}

#[derive(Clone, Copy)]
enum CellPublication {
    Construct,
    Join,
    Append,
    Replace,
}

impl AllocationLayer {
    pub(super) fn carrier_counts(cell: CellId, values: &[ValueAlt]) -> (usize, usize) {
        (
            usize::from(values.iter().any(|value| !value.deps.is_empty())),
            usize::from(
                matches!(cell, CellId::Projected(_, FieldKey::MapKey))
                    && values
                        .iter()
                        .any(|value| retained_map_key(cell, value).is_some()),
            ),
        )
    }

    pub(super) fn update_carrier_counts(
        dependency_cells: &mut usize,
        retained_key_cells: &mut usize,
        cell: CellId,
        before: &[ValueAlt],
        after: &[ValueAlt],
    ) {
        let (before_deps, before_keys) = Self::carrier_counts(cell, before);
        let (after_deps, after_keys) = Self::carrier_counts(cell, after);
        *dependency_cells = *dependency_cells + after_deps - before_deps;
        *retained_key_cells = *retained_key_cells + after_keys - before_keys;
    }

    pub(super) fn contents(&self, cell: CellId) -> &[ValueAlt] {
        increment_frontend_counter(FrontendCounter::BorrowRetirementCellRows);
        self.contents.get(&cell).map_or(&[], Vec::as_slice)
    }

    pub(super) fn take_contents(&mut self, cell: CellId) -> Option<(CellId, ValueAlternatives)> {
        increment_frontend_counter(FrontendCounter::BorrowRetirementCellRows);
        let row = self.contents.remove_entry(&cell)?;
        Self::update_carrier_counts(
            &mut self.dependency_cells,
            &mut self.retained_key_cells,
            cell,
            &row.1,
            &[],
        );
        Self::edit_cell_incidence(
            &self.table.borrow(),
            &mut self.cells_by_base,
            cell,
            &row.1,
            false,
        );
        Some(row)
    }

    pub(super) fn edit_cell_incidence(
        table: &AllocTable,
        by_base: &mut FxHashMap<AllocBase, BTreeSet<CellId>>,
        cell: CellId,
        values: &[ValueAlt],
        insert: bool,
    ) {
        let mut record = |id| {
            if id == AllocId::EMPTY {
                return;
            }
            increment_frontend_counter(FrontendCounter::BorrowRetirementCellRows);
            let base = table.base(id);
            if insert {
                by_base.entry(base).or_default().insert(cell);
            } else {
                remove_hash_bucket_member(by_base, base, &cell);
            }
        };
        if let CellId::Projected(holder, _) = cell {
            record(holder);
        }
        values.iter().flat_map(value_allocations).for_each(record);
    }

    pub(super) fn replace_contents(&mut self, contents: BTreeMap<CellId, ValueAlternatives>) {
        let table = self.table.borrow();
        self.cells_by_base.clear();
        self.dependency_cells = 0;
        self.retained_key_cells = 0;
        for (&cell, values) in &contents {
            Self::edit_cell_incidence(&table, &mut self.cells_by_base, cell, values, true);
            Self::update_carrier_counts(
                &mut self.dependency_cells,
                &mut self.retained_key_cells,
                cell,
                &[],
                values,
            );
        }
        self.contents = contents;
    }

    pub(super) fn retain_contents(&mut self, keep: impl Fn(CellId, &AllocTable) -> bool) {
        let table = self.table.borrow();
        let dependency_cells = &mut self.dependency_cells;
        let retained_key_cells = &mut self.retained_key_cells;
        self.contents.retain(|&cell, values| {
            let keeps = keep(cell, &table);
            if !keeps {
                Self::update_carrier_counts(
                    dependency_cells,
                    retained_key_cells,
                    cell,
                    values,
                    &[],
                );
                Self::edit_cell_incidence(&table, &mut self.cells_by_base, cell, values, false);
            }
            keeps
        });
    }

    pub(super) fn set_contents(&mut self, cell: CellId, mut alternatives: ValueAlternatives) {
        alternatives.sort_unstable();
        alternatives.dedup();
        self.take_contents(cell);
        if !alternatives.is_empty() {
            Self::update_carrier_counts(
                &mut self.dependency_cells,
                &mut self.retained_key_cells,
                cell,
                &[],
                &alternatives,
            );
            Self::edit_cell_incidence(
                &self.table.borrow(),
                &mut self.cells_by_base,
                cell,
                &alternatives,
                true,
            );
            self.contents.insert(cell, alternatives);
        }
    }

    pub(super) fn observation(&self, local: usize) -> Option<&Observation> {
        self.observations.get(&local)
    }

    pub(super) fn index_observation(
        table: &AllocTable,
        by_base: &mut BTreeSet<(AllocBase, usize)>,
        entry: &Observation,
        insert: bool,
    ) {
        let ids = entry
            .values
            .iter()
            .map(|value| value.id)
            .chain(entry.views.iter().copied())
            .chain(entry.alternatives.iter().flat_map(value_allocations));
        index_base_rows(table, by_base, entry.local, ids, insert);
    }

    pub(super) fn set_observation(&mut self, local: usize, entry: Option<Observation>) {
        let old = self.observations.remove(&local);
        if old.is_none() && entry.is_none() {
            return;
        }
        self.remove_observation_routes(local);
        let table = self.table.borrow();
        if let Some(old) = old {
            Self::index_observation(&table, &mut self.observations_by_base, &old, false);
        }
        if let Some(entry) = entry {
            Self::index_observation(&table, &mut self.observations_by_base, &entry, true);
            self.observations.insert(local, entry);
        }
    }

    pub(super) fn remove_observation_routes(&mut self, local: usize) {
        if let Some(old) = self.observation_routes.remove(&local) {
            for route in old {
                self.observations_by_route.remove(&(route, local));
            }
        }
    }

    fn set_observation_routes(&mut self, local: usize, routes: BTreeSet<ObservationRoute>) {
        self.remove_observation_routes(local);
        self.observations_by_route
            .extend(routes.iter().map(|&route| (route, local)));
        self.observation_routes.insert(local, routes);
    }

    pub(super) fn clear_observations(&mut self) {
        self.observations.clear();
        self.observations_by_base.clear();
        self.observation_routes.clear();
        self.observations_by_route.clear();
    }

    pub(super) fn retain_observations(&mut self, keep: impl Fn(&Observation) -> bool) {
        let removed: Vec<_> = self
            .observations
            .values()
            .filter(|entry| !keep(entry))
            .map(|entry| entry.local)
            .collect();
        for local in removed {
            self.set_observation(local, None);
        }
    }
}

pub(super) fn normalize_observation(entry: &mut Observation) {
    normalize_stored_values(&mut entry.values);
    entry.views.sort_unstable();
    entry.views.dedup();
}

pub(super) fn observed_alternatives(
    entry: &Observation,
    address: &AddressSet,
) -> ValueAlternatives {
    if address.retained_routes().is_empty() {
        return entry.alternatives.clone();
    }
    let implicit;
    let old = if entry.alternatives.is_empty() {
        implicit = compact_alternatives(entry.values.iter().copied());
        &implicit
    } else {
        &entry.alternatives
    };
    let mut result = Vec::new();
    for (_, deps) in address.retained_routes() {
        result.extend(
            old.iter()
                .cloned()
                .map(|alt| inherit_dependencies(alt, deps)),
        );
    }
    result.sort_unstable();
    result.dedup();
    result
}

impl BorrowState {
    pub(in super::super::super) fn initialize_entry_scalar(
        &mut self,
        addresses: &AddressSet,
        source: u32,
    ) {
        let value = ValueAlt {
            kind: ValueKind::Scalar,
            deps: vec![ReceiverDependency {
                entries: SmallSet::One(self.entry_scalar_id(source)),
                coverage: Coverage::Complete,
            }],
        };
        // A predecessor family is not a weak store. No independent value
        // was inserted merely because its member lacks singleton identity.
        for &cell in addresses.cells() {
            let mut alternatives = self.layer.contents(cell).to_vec();
            merge_alternatives(&mut alternatives, std::iter::once(value.clone()));
            self.layer.set_contents(cell, alternatives);
        }
    }

    pub(in super::super::super) fn has_value_alternatives(&self) -> bool {
        !self.layer.contents.is_empty() || self.layer.route_rows != 0
    }

    pub(in super::super::super) fn has_dependency_carriers(&self) -> bool {
        self.has_lookup_dependency_carriers() || self.has_retained_map_keys()
    }

    pub(in super::super::super) fn has_lookup_dependency_carriers(&self) -> bool {
        self.layer.dependency_cells != 0 || self.layer.route_rows != 0
    }

    pub(in super::super::super) fn has_retained_map_keys(&self) -> bool {
        self.layer.retained_key_cells != 0
    }

    pub(super) fn invalidate_observation_routes(
        &mut self,
        retired: impl IntoIterator<Item = WrapperId>,
    ) {
        for local in self.linked_observation_locals(retired) {
            self.layer.set_observation(local, None);
        }
    }

    fn linked_observation_locals(
        &self,
        retired: impl IntoIterator<Item = WrapperId>,
    ) -> Vec<usize> {
        let mut locals = Vec::new();
        if self.layer.observations.is_empty() {
            return locals;
        }
        let mut pending: Vec<_> = retired.into_iter().collect();
        let mut seen = FxHashSet::default();
        while let Some(wrapper) = pending.pop() {
            if !seen.insert(wrapper) {
                continue;
            }
            if wrapper.age == WrapperAge::Current
                && self.layer.observations.contains_key(&wrapper.local)
            {
                locals.push(wrapper.local);
            }
            pending.extend(self.layer.wrapper_users(wrapper).filter(|&user| {
                increment_frontend_counter(FrontendCounter::BorrowRetirementWrapperRows);
                self.binding_row(user).is_some_and(|row| {
                    row.alts
                        .as_slice()
                        .iter()
                        .any(|alt| alt.target == BindingTarget::Link(wrapper))
                })
            }));
        }
        locals
    }

    fn store_projected_payload(
        &mut self,
        holder: AllocId,
        key: FieldKey,
        values: &[StoredValue],
        views: &[AllocId],
        strong: bool,
        distinct_occurrence: bool,
    ) {
        if !strong && values.is_empty() {
            return;
        }
        self.store_view_projections(&[holder], key, values, views, strong, false);
        if !values.is_empty() {
            self.invalidate_detachments();
        }
        let supersede_empty = self
            .layer
            .table
            .borrow()
            .call_family_backing(holder)
            .is_none();
        self.prepare_edge_group(holder, key, strong, supersede_empty);
        for value in values {
            let single = distinct_occurrence
                && self.alloc_singular(if key.is_family() { holder } else { value.id });
            self.layer.insert_edge(
                Edge {
                    holder,
                    key,
                    held: value.id,
                    writable: value.writable,
                    single,
                },
                distinct_occurrence,
            );
        }
        if strong && values.is_empty() {
            self.layer.add_edge(Edge {
                holder,
                key,
                held: AllocId::EMPTY,
                writable: true,
                single: true,
            });
        }
    }

    pub(in super::super::super) fn track_family_resets(&mut self) {
        match &mut self.layer.extras {
            extras @ AllocationExtras::None => *extras = AllocationExtras::Resets(BTreeSet::new()),
            AllocationExtras::Resets(_) => {}
            AllocationExtras::Holding(held) => {
                held.resets.get_or_insert_default();
            }
        }
    }

    pub(in super::super::super) fn family_was_reset(&self, holder: AllocId, key: FieldKey) -> bool {
        match &self.layer.extras {
            AllocationExtras::None => false,
            AllocationExtras::Resets(resets) => resets.contains(&(holder, key)),
            AllocationExtras::Holding(held) => held
                .resets
                .as_ref()
                .is_some_and(|resets| resets.contains(&(holder, key))),
        }
    }

    pub(in super::super::super) fn publish_family_members(
        &mut self,
        receivers: &[AllocId],
        coverage: Coverage,
        key: FieldKey,
        replace: Replacement,
        members: &[FamilyMember],
    ) -> PublicationCarriers {
        self.publish_family_members_in(receivers, coverage, key, replace, members, false)
    }

    pub(in super::super::super) fn publish_route_family_initialisation(
        &mut self,
        receivers: &[AllocId],
        key: FieldKey,
        members: &[FamilyMember],
    ) -> PublicationCarriers {
        self.publish_family_members_in(
            receivers,
            Coverage::Partial,
            key,
            Replacement::May,
            members,
            true,
        )
    }

    fn publish_family_members_in(
        &mut self,
        receivers: &[AllocId],
        coverage: Coverage,
        key: FieldKey,
        replace: Replacement,
        members: &[FamilyMember],
        constructing: bool,
    ) -> PublicationCarriers {
        debug_assert!(key.is_family());
        let mut receipt = PublicationCarriers::default();
        if receivers.is_empty() || (members.is_empty() && replace == Replacement::May) {
            return receipt;
        }
        let mut overlaps = Vec::new();
        if !constructing {
            let mut table = self.layer.table.borrow_mut();
            if !table.call_routes.is_empty() {
                for &receiver in receivers {
                    self.overlapping_call_family_holders(&mut table, receiver, &mut overlaps);
                }
            }
        }
        let receivers = if overlaps.is_empty() {
            receivers
        } else {
            overlaps.extend_from_slice(receivers);
            overlaps.sort_unstable();
            overlaps.dedup();
            &overlaps
        };
        let definite_receiver = coverage == Coverage::Complete
            && matches!(receivers, [receiver] if self.alloc_singular(*receiver));
        let exact = replace == Replacement::Must && definite_receiver;
        if exact && let Some(resets) = self.layer.extras.family_resets_mut() {
            resets.insert((receivers[0], key));
        }
        if !constructing && !self.layer.observations.is_empty() {
            let cells: Vec<_> = receivers
                .iter()
                .map(|&receiver| CellId::Projected(receiver, key))
                .collect();
            self.invalidate_observations(&cells, coverage);
        }
        let scalar = [ValueAlt::plain(ValueKind::Scalar)];
        let (mut batch_values, mut batch_views, mut batch_alternatives);
        let (values, views, alternatives): (&[_], &[_], &[_]) = match members {
            [] => (&[], &[], &[]),
            [member] => {
                let value = &member.value;
                let alternatives = if value.values.is_empty() && value.alternatives.is_empty() {
                    &scalar[..]
                } else {
                    &value.alternatives
                };
                (&value.values, &value.views, alternatives)
            }
            _ => {
                batch_values = Vec::new();
                batch_views = Vec::new();
                batch_alternatives = Vec::new();
                let has_views = members.iter().any(|member| !member.value.views.is_empty());
                let explicit = members.iter().any(|member| {
                    !member.value.alternatives.is_empty() || member.value.values.is_empty()
                });
                for member in members {
                    let value = &member.value;
                    batch_values.extend_from_slice(&value.values);
                    if has_views && value.views.is_empty() {
                        // An explicit view group masks the ordinary edge fallback.
                        batch_views.extend(value.values.iter().map(|value| value.id));
                    } else {
                        batch_views.extend_from_slice(&value.views);
                    }
                    if explicit && value.alternatives.is_empty() {
                        if value.values.is_empty() {
                            batch_alternatives.extend_from_slice(&scalar);
                        } else {
                            batch_alternatives.extend(
                                value
                                    .values
                                    .iter()
                                    .copied()
                                    .map(|value| ValueAlt::plain(ValueKind::Allocation(value))),
                            );
                        }
                    } else {
                        batch_alternatives.extend_from_slice(&value.alternatives);
                    }
                }
                (&batch_values, &batch_views, &batch_alternatives)
            }
        };
        // A conditional empty reset retains possible old members alongside absence.
        let possibly_absent =
            members.is_empty() || alternatives.iter().any(|alt| alt.kind == ValueKind::Absent);
        let must_add_member = definite_receiver && !possibly_absent;
        let publication = if constructing {
            CellPublication::Construct
        } else if exact {
            CellPublication::Replace
        } else if must_add_member {
            CellPublication::Append
        } else {
            CellPublication::Join
        };
        for &holder in receivers {
            let cell = CellId::Projected(holder, key);
            if !constructing && !exact && members.is_empty() {
                // The edge sentinel is enough unless there is an explicit payload row.
                if !self.layer.contents(cell).is_empty() {
                    self.publish_cell_contents(
                        cell,
                        &[],
                        &[ValueAlt::plain(ValueKind::Absent)],
                        publication,
                        None,
                    );
                }
                continue;
            }
            self.publish_cell_contents(cell, values, alternatives, publication, Some(&mut receipt));
        }
        self.store_view_projections(receivers, key, values, views, exact, constructing);
        if !values.is_empty() {
            self.invalidate_detachments();
        }
        for &holder in receivers {
            if !constructing {
                self.prepare_edge_group(holder, key, exact, must_add_member);
            }
            for member in members {
                for value in &member.value.values {
                    self.layer.insert_edge(
                        Edge {
                            holder,
                            key,
                            held: value.id,
                            writable: value.writable,
                            single: definite_receiver && member.at_most_once,
                        },
                        true,
                    );
                }
            }
            if (exact && values.is_empty()) || possibly_absent {
                self.layer.add_edge(Edge {
                    holder,
                    key,
                    held: AllocId::EMPTY,
                    writable: true,
                    single: definite_receiver,
                });
            }
        }
        receipt
    }

    fn record_constructed_contents(
        &mut self,
        holder: AllocId,
        key: FieldKey,
        values: &[StoredValue],
        views: &[AllocId],
        alternatives: &[ValueAlt],
        distinct_occurrence: bool,
    ) -> StoreReceipt {
        let mut receipt = StoreReceipt::default();
        self.publish_cell_contents(
            CellId::Projected(holder, key),
            values,
            alternatives,
            CellPublication::Construct,
            Some(&mut receipt),
        );
        let tracked = self.layer.sharing.projections(holder, key).next().is_some();
        if !tracked && !views.is_empty() {
            let previous: Vec<_> = self.layer.edges.present_children(holder, key).collect();
            for id in previous {
                self.link_view(holder, key, id);
            }
        }
        if !views.is_empty() {
            for &view in views {
                self.link_view(holder, key, view);
            }
        } else if tracked {
            for value in values {
                self.link_view(holder, key, value.id);
            }
        }
        for &value in values {
            self.insert_alloc_edge(holder, key, value, distinct_occurrence);
        }
        receipt
    }

    pub(in super::super::super) fn record_constructed_value(
        &mut self,
        holder: AllocId,
        key: FieldKey,
        value: &CapturedValue,
        distinct_occurrence: bool,
    ) -> StoreReceipt {
        self.record_constructed_contents(
            holder,
            key,
            &value.values,
            &value.views,
            &value.alternatives,
            distinct_occurrence,
        )
    }

    pub(in super::super::super) fn record_constructed_absence(
        &mut self,
        holder: AllocId,
        key: FieldKey,
    ) -> StoreReceipt {
        self.record_constructed_contents(
            holder,
            key,
            &[],
            &[],
            &[ValueAlt::plain(ValueKind::Absent)],
            true,
        )
    }

    pub(in super::super::super) fn value_cells(
        &self,
    ) -> impl Iterator<Item = (CellId, &[ValueAlt])> + '_ {
        self.layer
            .contents
            .iter()
            .map(|(cell, alternatives)| (*cell, alternatives.as_slice()))
    }

    pub(in super::super::super) fn value_cell(&self, cell: CellId) -> &[ValueAlt] {
        self.layer.contents(cell)
    }

    /// A must observation of an ambiguous destination can exclude otherwise possible values.
    pub(in super::super::super) fn observed_payload(&self, local: usize) -> Option<&[ValueAlt]> {
        self.layer
            .observation(local)
            .map(|observation| observation.alternatives.as_slice())
    }

    /// Publish a captured payload without re-evaluating the operation's destination.
    pub(in super::super::super) fn publish_store(
        &mut self,
        operation: &TypedStore,
    ) -> StoreReceipt {
        match operation {
            TypedStore::Family {
                receivers,
                coverage,
                update,
            } => match update {
                FamilyUpdate::Reset(keys) => {
                    self.reset_family_members(receivers.as_slice(), *coverage, *keys)
                }
                FamilyUpdate::Extend(key, member) => self.publish_family_members(
                    receivers.as_slice(),
                    *coverage,
                    *key,
                    Replacement::May,
                    std::slice::from_ref(member),
                ),
            },
            TypedStore::Write(write) => self.publish_write(write),
        }
    }

    pub(in super::super::super) fn ordered_exact_cell(
        &self,
        addresses: &AddressSet,
    ) -> Option<CellId> {
        addresses
            .definite()
            .filter(|&cell| self.cell_is_exact(cell))
    }

    pub(in super::super::super) fn ordered_has_overlapping_cells(
        &self,
        addresses: &AddressSet,
    ) -> bool {
        !self
            .overlapping_projected_cells(addresses.cells())
            .is_empty()
    }

    /// Reuse a typed write's payload and policy with a pre-captured projected target.
    pub(in super::super::super) fn publish_projected_store_at(
        &mut self,
        operation: &TypedStore,
        addresses: &AddressSet,
        entry_to_exit: &mut StoreReceipt,
    ) {
        self.publish_ordered_store_at::<false>(operation, addresses, entry_to_exit);
    }

    /// Execute a shadowed store without introducing a value on weak routes.
    pub(in super::super::super) fn publish_shadowed_projected_store_at(
        &mut self,
        operation: &TypedStore,
        addresses: &AddressSet,
        entry_to_exit: &mut StoreReceipt,
    ) {
        self.publish_ordered_store_at::<true>(operation, addresses, entry_to_exit);
    }

    fn publish_ordered_store_at<const SHADOWED: bool>(
        &mut self,
        operation: &TypedStore,
        addresses: &AddressSet,
        entry_to_exit: &mut StoreReceipt,
    ) {
        let TypedStore::Write(write) = operation else {
            unreachable!("a projected replacement is a cell write");
        };
        debug_assert!(
            addresses
                .cells()
                .iter()
                .all(|cell| matches!(cell, CellId::Projected(..)))
        );
        self.publish_write_at::<SHADOWED>(
            write,
            addresses,
            entry_to_exit,
            #[cfg(feature = "benchmark_counters")]
            true,
        );
    }

    fn publish_write(&mut self, write: &TypedWrite) -> StoreReceipt {
        let mut receipt = StoreReceipt::default();
        self.publish_write_at::<false>(
            write,
            &write.addresses,
            &mut receipt,
            #[cfg(feature = "benchmark_counters")]
            false,
        );
        receipt
    }

    fn publish_write_at<const SHADOWED: bool>(
        &mut self,
        write: &TypedWrite,
        addresses: &AddressSet,
        receipt: &mut StoreReceipt,
        #[cfg(feature = "benchmark_counters")] count_ordered_preimages: bool,
    ) {
        let TypedWrite {
            addresses: _,
            value,
            replace,
            distinct_occurrence,
            observer,
            slot_roots,
            explicit_slot_payload,
        } = write;
        // Partial coverage withholds a kill, not permission to write outside the capture.
        let cells = addresses.cells();
        let definite = if let [cell] = cells
            && *replace == Replacement::Must
            && addresses.definite().is_some()
            && self.cell_is_exact(*cell)
        {
            Some(*cell)
        } else {
            None
        };
        let values = value.values.as_slice();
        let views = value.views.as_slice();
        let alternatives = value.alternatives.as_slice();
        let overlaps = self.overlapping_projected_cells(cells);
        if !alternatives.is_empty() || !self.layer.contents.is_empty() {
            #[cfg(feature = "benchmark_counters")]
            if count_ordered_preimages {
                add_frontend_counter(
                    FrontendCounter::BorrowOrderedReceiverPreimages,
                    cells.len() + overlaps.len(),
                );
            }
            for &cell in cells.iter().chain(&overlaps) {
                if SHADOWED && definite != Some(cell) {
                    continue;
                }
                self.publish_cell_contents(
                    cell,
                    values,
                    alternatives,
                    if definite == Some(cell) {
                        CellPublication::Replace
                    } else {
                        CellPublication::Join
                    },
                    Some(&mut *receipt),
                );
            }
        }
        self.invalidate_observations(cells, addresses.coverage);

        let readonly = observer.is_some_and(|(_, readonly)| readonly);
        for &cell in cells {
            let exact = definite == Some(cell);
            match cell {
                CellId::Slot(slot) => self.store_slot_payload(
                    slot,
                    values,
                    views,
                    slot_roots.as_ref(),
                    exact,
                    readonly,
                    *explicit_slot_payload,
                ),
                CellId::Projected(holder, key) => self.store_projected_payload(
                    holder,
                    key,
                    values,
                    views,
                    exact,
                    *distinct_occurrence,
                ),
            }
        }
        for cell in overlaps {
            let CellId::Projected(holder, key) = cell else {
                unreachable!("only projected cells have a call family backing");
            };
            self.store_projected_payload(holder, key, values, views, false, false);
        }
        if let Some((local, readonly)) = *observer
            && addresses.coverage == Coverage::Complete
            && !cells.is_empty()
            && self.binding_mode(local).contains(LocalMode::ALIAS)
            && self.resolve_cells(local).cells() == cells
        {
            if let Some(roots) = slot_roots {
                let roots = if roots.is_empty() {
                    // Report fresh payload origins rather than possible old value roots.
                    self.binding(local).attribution_roots()
                } else {
                    roots.clone()
                };
                self.set_local_value_roots(local, roots);
            }
            if definite.is_none() {
                let mut entry = Observation {
                    local,
                    values: values.to_vec(),
                    views: value.views.clone(),
                    alternatives: alternatives.to_vec(),
                    readonly,
                };
                normalize_observation(&mut entry);
                self.record_observation(entry);
            }
        }
    }

    fn publish_cell_contents(
        &mut self,
        cell: CellId,
        values: &[StoredValue],
        incoming: &[ValueAlt],
        publication: CellPublication,
        receipt: Option<&mut StoreReceipt>,
    ) {
        let implicit_keys;
        let incoming = if incoming.is_empty()
            && !values.is_empty()
            && matches!(cell, CellId::Projected(_, FieldKey::MapKey))
        {
            implicit_keys = compact_alternatives(values.iter().copied());
            implicit_keys.as_slice()
        } else {
            incoming
        };
        let old = self.layer.contents(cell);
        let exact = matches!(publication, CellPublication::Replace);
        let append = matches!(publication, CellPublication::Append);
        if let Some(receipt) = receipt {
            receipt.record(cell, old, cell, incoming, exact);
            if append {
                for value in old.iter().filter(|value| value.kind == ValueKind::Absent) {
                    receipt.record(cell, std::slice::from_ref(value), cell, &[], true);
                }
            }
        }
        add_frontend_counter(
            FrontendCounter::BorrowPublisherGroupRowsInspected,
            old.len() + incoming.len(),
        );
        if incoming.is_empty() && (old.is_empty() || exact) {
            if !old.is_empty() {
                self.layer.set_contents(cell, Vec::new());
            }
            return;
        }
        let mut alternatives = if exact {
            Vec::new()
        } else if !old.is_empty() {
            old.to_vec()
        } else {
            self.implicit_cell_alternatives(
                cell,
                incoming,
                matches!(publication, CellPublication::Construct),
            )
        };
        if append {
            alternatives.retain(|value| value.kind != ValueKind::Absent);
        }
        if incoming.is_empty() {
            merge_alternatives(
                &mut alternatives,
                compact_alternatives(values.iter().copied()),
            );
        } else {
            merge_alternatives(&mut alternatives, incoming.iter().cloned());
        }
        add_frontend_counter(
            FrontendCounter::BorrowPublisherGroupRowsMoved,
            alternatives.len(),
        );
        self.layer.set_contents(cell, alternatives);
    }

    pub(super) fn implicit_cell_alternatives(
        &self,
        cell: CellId,
        incoming: &[ValueAlt],
        constructing: bool,
    ) -> ValueAlternatives {
        let scalar = incoming.iter().any(|alt| alt.kind.is_scalar());
        match cell {
            CellId::Slot(slot) if !self.owns_slot(slot) => Vec::new(),
            CellId::Slot(_) if scalar => vec![ValueAlt::plain(ValueKind::Scalar)],
            CellId::Slot(slot) => compact_alternatives(self.slot_values(slot)),
            CellId::Projected(holder, key) => {
                let edges = self.layer.edges.group(holder, key);
                if edges.is_empty() {
                    if constructing {
                        Vec::new()
                    } else if scalar {
                        vec![ValueAlt::plain(ValueKind::Scalar)]
                    } else {
                        vec![ValueAlt::plain(ValueKind::Allocation(StoredValue {
                            id: self.alloc_child(holder, key),
                            writable: true,
                        }))]
                    }
                } else {
                    edges.iter().map(Edge::value_alternative).collect()
                }
            }
        }
    }

    pub(super) fn record_observation(&mut self, observation: Observation) {
        let local = observation.local;
        let routes = observation_routes(&self.resolve_cells(local));
        self.layer.set_observation(local, Some(observation));
        self.layer.set_observation_routes(local, routes);
    }

    pub(in super::super) fn refresh_linked_observations(&mut self, wrapper: WrapperId) {
        if self.layer.observations.is_empty()
            || !(wrapper.age == WrapperAge::Current
                && self.layer.observations.contains_key(&wrapper.local)
                || self.layer.wrapper_users(wrapper).next().is_some())
        {
            return;
        }
        for local in self.linked_observation_locals([wrapper]) {
            let address = self.resolve_cells(local);
            self.layer
                .set_observation_routes(local, observation_routes(&address));
        }
    }

    pub(super) fn rebuild_observation_routes(&mut self) {
        self.layer.observation_routes.clear();
        self.layer.observations_by_route.clear();
        let entries: Vec<_> = self
            .layer
            .observations
            .keys()
            .map(|&local| (local, observation_routes(&self.resolve_cells(local))))
            .collect();
        for (local, routes) in entries {
            self.layer.set_observation_routes(local, routes);
        }
    }

    pub(super) fn invalidate_observations(&mut self, cells: &[CellId], coverage: Coverage) {
        if self.layer.observations.is_empty() {
            return;
        }
        if coverage == Coverage::Partial {
            self.layer.clear_observations();
            return;
        }
        let candidates = self.observation_candidates(cells);
        let removed: Vec<_> = candidates
            .into_iter()
            .filter(|&local| {
                increment_frontend_counter(FrontendCounter::BorrowRetirementCellRows);
                let observed = self.resolve_cells(local);
                observed.coverage != Coverage::Complete
                    || observed.cells().iter().any(|&left| {
                        cells.iter().any(|&right| match (left, right) {
                            (CellId::Slot(a), CellId::Slot(b)) => a == b,
                            (CellId::Projected(a, x), CellId::Projected(b, y)) => {
                                x == y && self.alloc_paths_may_share(&[a], &[], &[b], &[])
                            }
                            _ => false,
                        })
                    })
            })
            .collect();
        for local in removed {
            self.layer.set_observation(local, None);
        }
    }

    fn observation_candidates(&self, cells: &[CellId]) -> BTreeSet<usize> {
        cells
            .iter()
            .map(|cell| match *cell {
                CellId::Slot(slot) => ObservationRoute::Slot(slot),
                CellId::Projected(_, key) => ObservationRoute::Selector(key),
            })
            .chain(std::iter::once(ObservationRoute::Incomplete))
            .flat_map(|route| {
                self.layer
                    .observations_by_route
                    .range((route, 0)..=(route, usize::MAX))
                    .map(|&(_, local)| local)
            })
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn store_slot_payload(
        &mut self,
        slot: WrapperId,
        values: &[StoredValue],
        views: &[AllocId],
        roots: Option<&RootSet>,
        exact: bool,
        readonly: bool,
        explicit_slot_payload: bool,
    ) {
        if !exact && values.is_empty() && roots.is_none_or(RootSet::is_empty) {
            return;
        }
        let mut retained: Vec<_> = if exact {
            Vec::new()
        } else {
            self.layer.sharing.bindings(slot).collect()
        };
        let old = if !exact
            && !values.is_empty()
            && (self.layer.bound_of(slot).is_empty() || retained.is_empty() && !views.is_empty())
        {
            self.slot_values(slot).collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        if slot.age == WrapperAge::Current {
            if let Some(roots) = roots
                && (exact || !roots.is_empty())
            {
                let merged = if exact {
                    roots.clone()
                } else {
                    let mut merged = self.slot_roots(slot).clone();
                    if merged.is_empty() {
                        merged.insert(slot.local);
                    }
                    merged.union_with(roots);
                    merged
                };
                if let Ok(index) = self
                    .layer
                    .wrappers
                    .binary_search_by_key(&slot, |row| row.wrapper)
                {
                    let row = &mut self.layer.wrappers[index];
                    AllocationLayer::index_wrapper_slot_roots(
                        &mut self.layer.slot_root_users,
                        row,
                        false,
                    );
                    row.slot_roots = Some(merged.clone());
                    AllocationLayer::index_wrapper_slot_roots(
                        &mut self.layer.slot_root_users,
                        row,
                        true,
                    );
                    let mut roots = merged;
                    roots.union_with(&self.locals[slot.local].value_roots);
                    self.set_local_value_roots(slot.local, roots);
                } else {
                    self.set_local_value_roots(slot.local, merged);
                }
            }
            self.layer.clear_detachments(slot.local);
        }
        if exact && values.is_empty() && views.is_empty() && !readonly && !explicit_slot_payload {
            // Plain scalar updates keep the implicit slot and allocate no sparse facts.
            self.clear_slot_allocation(slot);
            return;
        }
        if !exact && retained.is_empty() && !views.is_empty() {
            retained.extend(old.iter().map(|value| value.id));
        }
        if exact || !values.is_empty() {
            let bound = self.layer.bound_of(slot);
            let incoming =
                |value: &StoredValue| StoredValue::new(value.id, !readonly && value.writable);
            let mut group = match (exact, values) {
                (true, []) => vec![StoredValue::new(AllocId::EMPTY, !readonly)],
                (true, [value]) => vec![incoming(value)],
                _ => {
                    // Retiring captures can reorder or collapse ids, so normalise this slot only.
                    let mut group = Vec::with_capacity(
                        values.len() + if exact { 0 } else { bound.len().max(old.len()) },
                    );
                    if !exact {
                        if bound.is_empty() {
                            group.extend_from_slice(&old);
                        } else {
                            group.extend_from_slice(bound);
                        }
                    }
                    group.extend(values.iter().map(incoming));
                    group
                }
            };
            normalize_stored_values(&mut group);
            self.layer.set_bound(slot, group);
        }
        if retained.is_empty() {
            if exact || !views.is_empty() {
                self.bind_slot_views(slot, views);
            }
        } else {
            if views.is_empty() {
                retained.extend(values.iter().map(|value| value.id));
            } else {
                retained.extend_from_slice(views);
            }
            self.bind_slot_views(slot, &retained);
        }
    }

    fn reset_family_members(
        &mut self,
        receivers: &[AllocId],
        coverage: Coverage,
        keys: EntryFamilies,
    ) -> StoreReceipt {
        let mut receipt = StoreReceipt::default();
        for &key in keys.selectors() {
            receipt.append(self.publish_family_members(
                receivers,
                coverage,
                key,
                Replacement::Must,
                &[],
            ));
        }
        receipt
    }

    /// A successful removal empties a singular holder when one complete family proves the
    /// entry was its only member. Map keys can witness this even for scalar map values.
    pub(in super::super::super) fn remove_alloc_element(
        &mut self,
        holders: &[AllocId],
        map: bool,
        result: Option<usize>,
    ) -> StoreReceipt {
        let [holder] = holders else {
            return StoreReceipt::default();
        };
        let singleton = |key| {
            matches!(
                self.layer.edges.group(*holder, key),
                [edge] if edge.single && edge.held != AllocId::EMPTY
            )
        };
        if self.alloc_singular(*holder)
            && (singleton(FieldKey::Elem) || map && singleton(FieldKey::MapKey))
        {
            let holder = *holder;
            let receipt = self.reset_family_members(
                &[holder],
                Coverage::Complete,
                if map {
                    EntryFamilies::MapEntries
                } else {
                    EntryFamilies::Elements
                },
            );
            if let Some(result) = result
                && !self.graphs_overlap(&[holder], &self.local_alloc_ids(result).0)
            {
                self.bind_detached_holders(result, [holder]);
            }
            return receipt;
        }
        StoreReceipt::default()
    }
}
