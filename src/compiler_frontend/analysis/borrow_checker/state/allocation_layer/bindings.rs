//! Wrapper alternatives, explicit slot payloads and their incidence.

#[cfg(test)]
#[path = "tests/bindings.rs"]
mod tests;

use super::super::roots::RootSet;
use super::super::{
    BorrowState, CapturedRoutes, Coverage, CutKey, DependencySet, Init, LocalState, SmallSet,
    StoredValue, ValueKind, index_roots, normalize_stored_values, stored_value_kind,
};
use super::identity::{AllocBase, AllocId, AllocTable, CellId, FieldKey, WrapperAge, WrapperId};
use super::places::{AddressSet, CapturedBindingRoutes, HolderViews};
use super::publication::{PublicationCarriers, Replacement, StoreReceipt};
use super::{AllocationLayer, BindingAlternative, BindingCuts, index_base_rows};
use crate::compiler_frontend::analysis::borrow_checker::types::LocalMode;
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};
use rustc_hash::FxHashSet;
use std::collections::{BTreeMap, BTreeSet};

/// A slot or a captured alias supplied by a definition or an entry fixture.
pub(in super::super::super) enum BindingSpec {
    Slot,
    Link {
        source: WrapperId,
        writable: bool,
    },
    Projected {
        addresses: AddressSet,
        origin: WrapperId,
        owner: Option<WrapperId>,
        writable: bool,
        isolated: bool,
        route_roots: RootSet,
    },
    #[cfg(test)]
    Alias {
        addresses: AddressSet,
        route_roots: RootSet,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in super::super::super) enum BindingTarget {
    OwnSlot,
    Link(WrapperId),
    Projected(AllocId, FieldKey),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in super::super::super) struct Origin {
    pub wrapper: WrapperId,
    pub owner: Option<WrapperId>,
    pub isolated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in super::super::super) struct BindingAlt {
    pub target: BindingTarget,
    pub origin: Option<Origin>,
    pub writable: bool,
}

pub(super) const OWN_SLOT: BindingAlt = BindingAlt {
    target: BindingTarget::OwnSlot,
    writable: true,
    origin: None,
};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(in super::super) struct BindingRow {
    pub(super) wrapper: WrapperId,
    pub(super) alts: SmallSet<BindingAlt>,
    pub(super) coverage: Coverage,
    /// Named routes for attribution and effect provenance, not storage identity.
    pub(super) route_roots: RootSet,
    /// Slot provenance when the local's may-set cannot describe the owned cell on its own.
    pub(in super::super) slot_roots: Option<RootSet>,
    pub(super) routes: CapturedRoutes,
    pub(super) holder_views: HolderViews,
}

impl BindingRow {
    pub(super) fn join_explicit(&mut self, incoming: &Self) {
        if !self.routes.is_empty() || !incoming.routes.is_empty() {
            let implicit_routes = |alts: &SmallSet<BindingAlt>| {
                alts.as_slice()
                    .iter()
                    .filter_map(|alt| match alt.target {
                        BindingTarget::Projected(holder, key) => {
                            Some((CellId::Projected(holder, key), Vec::new()))
                        }
                        _ => None,
                    })
                    .collect::<CapturedRoutes>()
            };
            if self.routes.is_empty() {
                self.routes = implicit_routes(&self.alts);
            }
            if incoming.routes.is_empty() {
                self.routes.extend(implicit_routes(&incoming.alts));
            } else {
                self.routes.extend_from_slice(&incoming.routes);
            }
            self.routes.sort_unstable();
            self.routes.dedup();
        }
        self.holder_views.merge(&incoming.holder_views);
        self.union_alts(incoming.alts.as_slice());
        self.route_roots.union_with(&incoming.route_roots);
        if incoming.coverage == Coverage::Partial {
            self.coverage = Coverage::Partial;
        }
    }

    pub(super) fn union_alts(&mut self, incoming: &[BindingAlt]) {
        if incoming
            .iter()
            .all(|alt| self.alts.as_slice().contains(alt))
        {
            return;
        }
        let mut alts = SmallSet::from_iter(self.alts.as_slice().iter().chain(incoming).copied());
        if let SmallSet::Many(items) = &mut alts {
            items.dedup_by(|later, earlier| {
                if later.target != earlier.target || later.origin != earlier.origin {
                    return false;
                }
                earlier.writable &= later.writable;
                true
            });
            if let [only] = items.as_slice() {
                alts = SmallSet::One(*only);
            }
        }
        self.alts = alts;
    }

    pub(in super::super) fn has_slot(&self) -> bool {
        self.alts.as_slice().contains(&OWN_SLOT)
    }
}

/// Projected directly from the current or retained wrapper row, including the
/// immediate link rather than its resolved terminal.
#[derive(PartialEq, Eq)]
pub(in super::super::super) struct BoundaryBinding<'a> {
    pub alternatives: &'a [BindingAlt],
    pub coverage: Coverage,
    pub routes: &'a [(CellId, DependencySet)],
}

pub(in super::super::super) enum BindingReplacement {
    Known(Replacement),
    Opaque(CutKey),
}

/// Read-only access to binding role, route evidence and projected addresses.
#[derive(Clone, Copy)]
pub(in super::super::super) struct BindingView<'a> {
    state: &'a BorrowState,
    local: usize,
}

impl<'a> BindingView<'a> {
    fn local_state(self) -> &'a LocalState {
        &self.state.locals[self.local]
    }

    pub(in super::super::super) fn mode(self) -> LocalMode {
        let init = self.local_state().init;
        if init == Init::No {
            return LocalMode::UNINIT;
        }
        let mut mode = match self.state.binding_row(WrapperId::current(self.local)) {
            None => LocalMode::SLOT,
            Some(row) if !row.has_slot() => LocalMode::ALIAS,
            Some(row) if row.coverage == Coverage::Partial || row.alts.as_slice().len() > 1 => {
                LocalMode::SLOT.union(LocalMode::ALIAS)
            }
            Some(_) => LocalMode::SLOT,
        };
        if init == Init::Maybe {
            mode = mode.union(LocalMode::UNINIT);
        }
        mode
    }

    pub(in super::super::super) fn is_alias_only(self) -> bool {
        let mode = self.mode();
        mode.contains(LocalMode::ALIAS) && !mode.contains(LocalMode::SLOT)
    }

    pub(in super::super::super) fn value_roots(self) -> &'a RootSet {
        &self.local_state().value_roots
    }

    pub(in super::super::super) fn derivation(self) -> &'a RootSet {
        &self.local_state().derived_from_roots
    }

    pub(in super::super::super) fn direct_slots(self) -> RootSet {
        let mut roots = RootSet::empty(self.state.locals.len());
        if self.mode().contains(LocalMode::ALIAS) {
            for &cell in self.state.resolve_cells(self.local).cells() {
                if let CellId::Slot(wrapper) = cell
                    && wrapper.age == WrapperAge::Current
                    && wrapper.local != self.local
                {
                    roots.insert(wrapper.local);
                }
            }
        }
        roots
    }

    pub(in super::super::super) fn route_roots(self) -> RootSet {
        self.state.binding_route_roots(self.local)
    }

    pub(in super::super::super) fn attribution_roots(self) -> RootSet {
        let mut roots = RootSet::empty(self.state.locals.len());
        if self.mode().contains(LocalMode::SLOT) {
            roots.insert(self.local);
        }
        roots.union_with(&self.direct_slots());
        roots.union_with(&self.route_roots());
        roots
    }
}

impl AllocationLayer {
    fn edit_wrapper_row(
        table: &AllocTable,
        bases: &mut BTreeSet<(AllocBase, WrapperId)>,
        slots: &mut BTreeSet<(usize, usize)>,
        users: &mut BTreeSet<(WrapperId, WrapperId)>,
        route_rows: &mut usize,
        row: &BindingRow,
        insert: bool,
    ) {
        Self::index_wrapper_allocations(table, bases, row, insert);
        Self::index_wrapper_slot_roots(slots, row, insert);
        Self::edit_wrapper_incidence(users, route_rows, row, insert);
    }

    pub(super) fn edit_wrapper_incidence(
        users: &mut BTreeSet<(WrapperId, WrapperId)>,
        route_rows: &mut usize,
        row: &BindingRow,
        insert: bool,
    ) {
        if row.routes.iter().any(|(_, deps)| !deps.is_empty()) {
            if insert {
                *route_rows += 1;
            } else {
                *route_rows -= 1;
            }
        }
        let mut record = |target: WrapperId| {
            increment_frontend_counter(FrontendCounter::BorrowRetirementWrapperRows);
            if insert {
                users.insert((target, row.wrapper));
            } else {
                users.remove(&(target, row.wrapper));
            }
        };
        for alt in row.alts.as_slice() {
            if let BindingTarget::Link(target) = alt.target {
                record(target);
            }
            if let Some(origin) = alt.origin {
                record(origin.wrapper);
                if let Some(owner) = origin.owner {
                    record(owner);
                }
            }
        }
        for (cell, _) in &row.routes {
            if let CellId::Slot(wrapper) = cell {
                record(*wrapper);
            }
        }
    }

    pub(super) fn wrapper_users(&self, target: WrapperId) -> impl Iterator<Item = WrapperId> + '_ {
        let min = WrapperId::current(0);
        let max = WrapperId::current(usize::MAX).retired(|_| true);
        increment_frontend_counter(FrontendCounter::BorrowRetirementWrapperRows);
        self.wrapper_users
            .range((target, min)..=(target, max))
            .map(|&(_, user)| {
                increment_frontend_counter(FrontendCounter::BorrowRetirementWrapperRows);
                user
            })
    }

    pub(super) fn replace_wrappers(&mut self, rows: Vec<BindingRow>) {
        self.wrappers = rows;
        self.rebuild_wrapper_incidence();
    }

    pub(super) fn retain_wrappers(&mut self, keep: impl Fn(WrapperId) -> bool) {
        let table = self.table.borrow();
        self.wrappers.retain(|row| {
            let keep = keep(row.wrapper);
            if !keep {
                Self::edit_wrapper_row(
                    &table,
                    &mut self.wrappers_by_base,
                    &mut self.slot_root_users,
                    &mut self.wrapper_users,
                    &mut self.route_rows,
                    row,
                    false,
                );
            }
            keep
        });
    }

    fn rebuild_wrapper_incidence(&mut self) {
        self.wrapper_users.clear();
        self.slot_root_users.clear();
        self.wrappers_by_base.clear();
        let table = self.table.borrow();
        self.route_rows = 0;
        for row in &self.wrappers {
            Self::edit_wrapper_row(
                &table,
                &mut self.wrappers_by_base,
                &mut self.slot_root_users,
                &mut self.wrapper_users,
                &mut self.route_rows,
                row,
                true,
            );
        }
    }

    pub(super) fn index_wrapper_slot_roots(
        users: &mut BTreeSet<(usize, usize)>,
        row: &BindingRow,
        insert: bool,
    ) {
        if row.wrapper.age == WrapperAge::Current
            && row.has_slot()
            && let Some(roots) = &row.slot_roots
        {
            index_roots(users, row.wrapper.local, roots.iter_ones(), insert);
        }
    }

    pub(super) fn bound_of(&self, local: WrapperId) -> &[StoredValue] {
        self.bound
            .get(&local)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    pub(super) fn index_bound(
        table: &AllocTable,
        index: &mut BTreeSet<(AllocBase, WrapperId)>,
        owner: WrapperId,
        rows: &[StoredValue],
        insert: bool,
    ) {
        index_base_rows(
            table,
            index,
            owner,
            rows.iter().map(|value| value.id),
            insert,
        );
    }

    pub(super) fn set_bound(&mut self, owner: WrapperId, rows: Vec<StoredValue>) {
        let old = self.bound.remove(&owner);
        if old.is_none() && rows.is_empty() {
            return;
        }
        let table = self.table.borrow();
        if let Some(old) = old {
            Self::index_bound(&table, &mut self.bound_by_base, owner, &old, false);
        }
        if !rows.is_empty() {
            Self::index_bound(&table, &mut self.bound_by_base, owner, &rows, true);
            self.bound.insert(owner, rows);
        }
    }

    pub(super) fn replace_bound(
        &mut self,
        mut rows: BTreeMap<WrapperId, Vec<StoredValue>>,
    ) -> bool {
        for group in rows.values_mut() {
            normalize_stored_values(group);
        }
        if self.bound == rows {
            return false;
        }
        let table = self.table.borrow();
        self.bound_by_base.clear();
        for (&owner, group) in &rows {
            Self::index_bound(&table, &mut self.bound_by_base, owner, group, true);
        }
        self.bound = rows;
        true
    }

    pub(super) fn retain_bound(&mut self, keep: impl Fn(WrapperId) -> bool) {
        let table = self.table.borrow();
        self.bound.retain(|&slot, rows| {
            let keep = keep(slot);
            if !keep {
                Self::index_bound(&table, &mut self.bound_by_base, slot, rows, false);
            }
            keep
        });
    }

    pub(super) fn extend_bound(
        &mut self,
        owner: WrapperId,
        rows: impl IntoIterator<Item = StoredValue>,
    ) {
        let group = self.bound.entry(owner).or_default();
        let start = group.len();
        group.extend(rows);
        Self::index_bound(
            &self.table.borrow(),
            &mut self.bound_by_base,
            owner,
            &group[start..],
            true,
        );
        normalize_stored_values(group);
        if group.is_empty() {
            self.bound.remove(&owner);
        }
    }

    pub(super) fn index_wrapper_allocations(
        table: &AllocTable,
        index: &mut BTreeSet<(AllocBase, WrapperId)>,
        row: &BindingRow,
        insert: bool,
    ) {
        let targets = row
            .alts
            .as_slice()
            .iter()
            .filter_map(|alt| match alt.target {
                BindingTarget::Projected(holder, _) => Some(holder),
                _ => None,
            });
        let routes = row.routes.iter().flat_map(|(cell, deps)| {
            let target = match cell {
                CellId::Projected(holder, _) => Some(*holder),
                _ => None,
            };
            target.into_iter().chain(
                deps.iter()
                    .flat_map(|dep| dep.entries.as_slice().iter().copied()),
            )
        });
        index_base_rows(table, index, row.wrapper, targets.chain(routes), insert);
    }

    pub(super) fn projected_holders(&self) -> impl Iterator<Item = AllocId> + '_ {
        self.wrappers
            .iter()
            .flat_map(|row| row.alts.as_slice())
            .filter_map(|alt| match alt.target {
                BindingTarget::Projected(holder, _) => Some(holder),
                _ => None,
            })
    }
}

impl BorrowState {
    pub(in super::super::super) fn binding(&self, local: usize) -> BindingView<'_> {
        BindingView { state: self, local }
    }

    pub(in super::super::super) fn binding_mode(&self, local: usize) -> LocalMode {
        self.binding(local).mode()
    }

    pub(in super::super) fn binding_row(&self, wrapper: WrapperId) -> Option<&BindingRow> {
        self.layer
            .wrappers
            .binary_search_by_key(&wrapper, |row| row.wrapper)
            .ok()
            .map(|index| &self.layer.wrappers[index])
    }

    pub(super) fn current_wrapper_init(&self, wrapper: WrapperId) -> Option<Init> {
        (wrapper.age == WrapperAge::Current).then(|| self.locals[wrapper.local].init)
    }

    pub(super) fn wrapper_coverage(init: Option<Init>, explicit: Option<Coverage>) -> Coverage {
        match (init, explicit) {
            (Some(Init::Yes), None | Some(Coverage::Complete))
            | (None, Some(Coverage::Complete)) => Coverage::Complete,
            _ => Coverage::Partial,
        }
    }

    pub(super) fn implicit_binding_alternatives(init: Option<Init>) -> &'static [BindingAlt] {
        if matches!(init, Some(Init::Yes | Init::Maybe)) {
            &[OWN_SLOT]
        } else {
            &[]
        }
    }

    pub(in super::super::super) fn boundary_binding(
        &self,
        wrapper: WrapperId,
    ) -> BoundaryBinding<'_> {
        let row = self.binding_row(wrapper);
        let init = self.current_wrapper_init(wrapper);
        BoundaryBinding {
            alternatives: row.map_or_else(
                || Self::implicit_binding_alternatives(init),
                |row| row.alts.as_slice(),
            ),
            coverage: Self::wrapper_coverage(init, row.map(|row| row.coverage)),
            routes: row.map_or(&[], |row| row.routes.as_slice()),
        }
    }

    pub(in super::super::super) fn has_wrapped_binding(&self, local: usize) -> bool {
        self.binding_row(WrapperId::current(local)).is_some()
    }

    pub(in super::super::super) fn wrapper_locals(&self) -> impl Iterator<Item = usize> + '_ {
        self.layer
            .wrappers
            .iter()
            .filter_map(|row| (row.wrapper.age == WrapperAge::Current).then_some(row.wrapper.local))
    }

    pub(in super::super::super) fn allocation_observer_locals(
        &self,
    ) -> impl Iterator<Item = usize> + '_ {
        self.layer
            .bound
            .keys()
            .filter_map(|slot| (slot.age == WrapperAge::Current).then_some(slot.local))
            .chain(self.layer.observations.keys().copied())
            // A lazy, unnamed owner can still reach an explicitly stored descendant.
            .chain(
                self.layer
                    .edges
                    .iter()
                    .filter_map(|edge| self.alloc_origin_local(edge.holder)),
            )
    }

    pub(super) fn put_binding_row(&mut self, row: BindingRow) {
        let wrapper = row.wrapper;
        let layer = &mut self.layer;
        let table = layer.table.borrow();
        let mut edit = |row: &BindingRow, insert| {
            AllocationLayer::edit_wrapper_row(
                &table,
                &mut layer.wrappers_by_base,
                &mut layer.slot_root_users,
                &mut layer.wrapper_users,
                &mut layer.route_rows,
                row,
                insert,
            );
        };
        let index = layer
            .wrappers
            .binary_search_by_key(&wrapper, |row| row.wrapper);
        if let Ok(index) = index {
            edit(&layer.wrappers[index], false);
        }
        edit(&row, true);
        match index {
            Ok(index) => layer.wrappers[index] = row,
            Err(index) => layer.wrappers.insert(index, row),
        }
        drop(table);
        self.refresh_linked_observations(wrapper);
    }

    pub(in super::super) fn remove_current_row(&mut self, local: usize) {
        let wrapper = WrapperId::current(local);
        self.remove_wrapper_row(wrapper);
        self.layer.set_observation(local, None);
        self.layer.take_contents(CellId::Slot(wrapper));
    }

    pub(super) fn remove_wrapper_row(&mut self, wrapper: WrapperId) {
        if let Some(authored) = self.layer.extras.authored_mut() {
            authored.binding_cuts.remove(&wrapper);
            authored.cells.remove(&CellId::Slot(wrapper));
            authored.cell_writers.remove(&CellId::Slot(wrapper));
        }
        if let Ok(index) = self
            .layer
            .wrappers
            .binary_search_by_key(&wrapper, |row| row.wrapper)
        {
            let old = self.layer.wrappers.remove(index);
            AllocationLayer::edit_wrapper_row(
                &self.layer.table.borrow(),
                &mut self.layer.wrappers_by_base,
                &mut self.layer.slot_root_users,
                &mut self.layer.wrapper_users,
                &mut self.layer.route_rows,
                &old,
                false,
            );
        }
    }

    fn row_from_spec(&self, local: usize, spec: BindingSpec) -> Option<BindingRow> {
        let wrapper = WrapperId::current(local);
        let (alts, coverage, route_roots, routes, holder_views) = match spec {
            BindingSpec::Slot => return None,
            BindingSpec::Link { source, writable } => (
                SmallSet::One(BindingAlt {
                    target: BindingTarget::Link(source),
                    writable,
                    origin: None,
                }),
                Coverage::Complete,
                RootSet::empty(self.locals.len()),
                Vec::new(),
                HolderViews::default(),
            ),
            #[cfg(test)]
            BindingSpec::Alias {
                addresses,
                route_roots,
            } => (
                SmallSet::from_iter(addresses.cells().iter().map(|&cell| BindingAlt {
                    target: match cell {
                        CellId::Slot(source) => BindingTarget::Link(source),
                        CellId::Projected(holder, key) => BindingTarget::Projected(holder, key),
                    },
                    writable: true,
                    origin: None,
                })),
                addresses.coverage,
                route_roots,
                addresses.routes,
                addresses.holder_views,
            ),
            BindingSpec::Projected {
                addresses,
                origin,
                owner,
                writable,
                isolated,
                route_roots,
            } => (
                SmallSet::from_iter(addresses.cells().iter().filter_map(|&cell| match cell {
                    CellId::Projected(holder, key) => Some(BindingAlt {
                        target: BindingTarget::Projected(holder, key),
                        writable,
                        origin: Some(Origin {
                            wrapper: origin,
                            owner,
                            isolated,
                        }),
                    }),
                    CellId::Slot(_) => None,
                })),
                addresses.coverage,
                route_roots,
                addresses.routes,
                addresses.holder_views,
            ),
        };
        Some(BindingRow {
            wrapper,
            alts,
            coverage,
            route_roots,
            slot_roots: None,
            routes,
            holder_views,
        })
    }

    pub(in super::super) fn install_binding_spec(
        &mut self,
        local: usize,
        spec: BindingSpec,
    ) -> StoreReceipt {
        let mut receipt = StoreReceipt::default();
        if let Some(row) = self.row_from_spec(local, spec) {
            receipt.record_routes(
                row.wrapper,
                self.retained_value_routes(row.wrapper),
                &row.routes,
                true,
            );
            self.put_binding_row(row);
        }
        receipt
    }

    pub(in super::super::super) fn publish_captured_binding(
        &mut self,
        wrapper: WrapperId,
        alts: SmallSet<BindingAlt>,
        coverage: Coverage,
        captured: CapturedBindingRoutes,
        replacement: BindingReplacement,
        route_roots: Option<RootSet>,
    ) -> PublicationCarriers {
        let CapturedBindingRoutes {
            loans: routes,
            holder_views,
        } = captured;
        let mut receipt = PublicationCarriers::default();
        let cell = CellId::Slot(wrapper);
        let exact = matches!(replacement, BindingReplacement::Known(Replacement::Must))
            && wrapper.is_singleton();
        if let Some(authored) = self.layer.extras.authored_mut() {
            match replacement {
                BindingReplacement::Opaque(key) => self.record_binding_cut(wrapper, key),
                BindingReplacement::Known(_) if exact => {
                    authored.binding_cuts.remove(&wrapper);
                }
                BindingReplacement::Known(_) => {
                    let incoming = BoundaryBinding {
                        alternatives: alts.as_slice(),
                        coverage,
                        routes: &routes,
                    };
                    self.record_weak_binding(wrapper, incoming);
                }
            }
        }
        receipt.record_routes(wrapper, self.retained_value_routes(wrapper), &routes, exact);
        let holder_views = holder_views.unwrap_or_else(|| {
            HolderViews::for_projection(
                alts.as_slice()
                    .iter()
                    .any(|alt| matches!(alt.target, BindingTarget::Projected(..))),
            )
        });
        let mut row = BindingRow {
            wrapper,
            alts,
            coverage,
            route_roots: route_roots.unwrap_or_else(|| RootSet::empty(self.locals.len())),
            slot_roots: None,
            routes,
            holder_views,
        };
        if !exact {
            if let Some(old) = self.binding_row(wrapper) {
                row.join_explicit(old);
                row.slot_roots.clone_from(&old.slot_roots);
            } else {
                row.union_alts(Self::implicit_binding_alternatives(
                    self.current_wrapper_init(wrapper),
                ));
            }
        } else if !row.has_slot() {
            receipt.record(cell, self.layer.contents(cell), cell, &[], true);
            self.clear_slot_payload(wrapper);
        }
        if wrapper.is_call_owned() && row.has_slot() {
            row.slot_roots
                .get_or_insert_with(|| RootSet::empty(self.locals.len()));
        }
        self.invalidate_observations(&[cell], coverage);
        if wrapper.age == WrapperAge::Current && wrapper.local < self.locals.len() {
            let mut roots = row.route_roots.clone();
            if !exact || row.has_slot() {
                roots.union_with(&self.locals[wrapper.local].value_roots);
            }
            self.set_local_value_roots(wrapper.local, roots);
            self.set_local_derivation(wrapper.local, RootSet::empty(self.locals.len()));
        }
        self.put_binding_row(row);
        receipt
    }

    fn record_weak_binding(&mut self, wrapper: WrapperId, incoming: BoundaryBinding<'_>) {
        let old = self
            .binding_alternatives(wrapper)
            .is_empty()
            .then(|| self.boundary_binding(wrapper));
        if old.as_ref() == Some(&incoming) {
            return;
        }
        let old = old.map(BindingAlternative::exact);
        let rows = self
            .layer
            .extras
            .authored_mut()
            .unwrap()
            .binding_cuts
            .entry(wrapper)
            .or_insert_with(|| BindingCuts(vec![old.expect("existing binding snapshot")]));
        rows.insert(BindingAlternative::exact(incoming));
    }

    /// Rebuild the must derivation through actual wrappers after the whole prefix
    /// is installed. A source may itself have been rebound by that same prefix.
    pub(in super::super::super) fn refresh_captured_link_derivation(&mut self, target: WrapperId) {
        if target.age != WrapperAge::Current {
            return;
        }
        let mut roots = RootSet::empty(self.locals.len());
        if self.resolve_cells(target.local).coverage == Coverage::Complete {
            let mut next = target;
            while let Some(row) = self.binding_row(next) {
                let [
                    BindingAlt {
                        target: BindingTarget::Link(source),
                        ..
                    },
                ] = row.alts.as_slice()
                else {
                    break;
                };
                if row.coverage != Coverage::Complete
                    || source.age != WrapperAge::Current
                    || *source == target
                    || roots.contains(source.local)
                    || !self.binding(source.local).is_alias_only()
                {
                    break;
                }
                roots.insert(source.local);
                next = *source;
            }
        }
        self.set_local_derivation(target.local, roots);
    }

    pub(in super::super::super) fn transition_slot_to_alias(
        &mut self,
        local: usize,
        spec: BindingSpec,
        roots: RootSet,
        derivation: RootSet,
        preserve_slot: bool,
    ) -> StoreReceipt {
        let mut receipt = StoreReceipt::default();
        let Some(mut row) = self.row_from_spec(local, spec) else {
            return receipt;
        };
        let wrapper = row.wrapper;
        if let Some(cuts) = self
            .layer
            .extras
            .authored_mut()
            .and_then(|authored| authored.binding_cuts.get_mut(&wrapper))
        {
            let prefix = BindingAlternative::exact(BoundaryBinding {
                alternatives: row.alts.as_slice(),
                coverage: row.coverage,
                routes: &row.routes,
            })
            .prefix;
            let mut changed = false;
            for index in 0..cuts.0.len() {
                let alternative = &mut cuts.0[index];
                let alts = alternative.prefix.alternatives.as_slice();
                let has_slot = alts.contains(&OWN_SLOT);
                if !preserve_slot && alts == [OWN_SLOT] {
                    alternative.prefix = prefix.clone();
                } else if has_slot || !alternative.keys.as_slice().is_empty() {
                    // A cut can introduce a slot even when its exact prefix
                    // is an alias. The alias writes through; its slot peer
                    // acquires this route without losing the cut.
                    if has_slot && !preserve_slot {
                        alternative.prefix.alternatives = SmallSet::from_iter(
                            alts.iter().copied().filter(|alt| *alt != OWN_SLOT),
                        );
                    }
                    let keys = alternative.keys.clone();
                    cuts.0.push(BindingAlternative {
                        prefix: prefix.clone(),
                        keys,
                    });
                } else {
                    continue;
                }
                changed = true;
            }
            if changed && cuts.0.len() > 1 {
                cuts.0.sort_unstable();
                cuts.0.dedup();
            }
        }
        receipt.record_routes(
            wrapper,
            self.retained_value_routes(wrapper),
            &row.routes,
            false,
        );
        self.invalidate_observations(&[CellId::Slot(wrapper)], Coverage::Complete);
        if let Some(old) = self.binding_row(wrapper) {
            row.join_explicit(old);
            let mut derivation = derivation;
            if self.binding(local).mode().contains(LocalMode::ALIAS) {
                derivation.intersect_with(&self.locals[local].derived_from_roots);
            }
            self.set_local_derivation(local, derivation);
        } else {
            self.set_local_derivation(local, derivation);
        }
        if preserve_slot {
            row.union_alts(&[OWN_SLOT]);
            row.slot_roots = Some(self.slot_roots(wrapper).clone());
            let mut merged = roots;
            merged.union_with(&self.locals[local].value_roots);
            self.set_local_value_roots(local, merged);
        } else {
            row.alts = SmallSet::from_iter(
                row.alts
                    .as_slice()
                    .iter()
                    .copied()
                    .filter(|alt| alt.target != BindingTarget::OwnSlot),
            );
            let cell = CellId::Slot(wrapper);
            receipt.record(cell, self.layer.contents(cell), cell, &[], true);
            self.clear_slot_payload(wrapper);
            if let Some(authored) = self.layer.extras.authored_mut() {
                authored
                    .cell_writers
                    .insert(cell, super::CellWriter::Replace);
            }
            self.set_local_value_roots(local, roots);
        }
        self.put_binding_row(row);
        receipt
    }

    pub(in super::super) fn binding_route_roots(&self, local: usize) -> RootSet {
        let mut roots = RootSet::empty(self.locals.len());
        let wrapper = WrapperId::current(local);
        if self.binding_row(wrapper).is_none() {
            return roots;
        }
        let mut pending = vec![wrapper];
        let mut seen = FxHashSet::default();
        while let Some(wrapper) = pending.pop() {
            if !seen.insert(wrapper) {
                continue;
            }
            let Some(row) = self.binding_row(wrapper) else {
                continue;
            };
            let isolated_retired_holder = row.coverage == Coverage::Complete
                && !row.alts.as_slice().is_empty()
                && row.alts.as_slice().iter().all(|alt| {
                    if let (BindingTarget::Projected(holder, _), Some(origin)) = (alt.target, alt.origin)
                        && origin.isolated
                    {
                        let table = self.layer.table.borrow();
                        matches!(table.base(holder), AllocBase::Old(site, _) | AllocBase::Departed(site)
                            if !origin.wrapper.is_call_owned() && site as usize == origin.wrapper.local)
                    } else {
                        false
                    }
                });
            if !isolated_retired_holder {
                roots.union_with(&row.route_roots);
            }
            for alt in row.alts.as_slice() {
                if let BindingTarget::Link(source) = alt.target {
                    if source.age == WrapperAge::Current && source.local != local {
                        roots.insert(source.local);
                    }
                    pending.push(source);
                }
            }
        }
        roots
    }

    pub(super) fn slot_roots(&self, wrapper: WrapperId) -> &RootSet {
        self.binding_row(wrapper)
            .and_then(|row| row.slot_roots.as_ref())
            .unwrap_or_else(|| &self.locals[wrapper.local].value_roots)
    }

    pub(super) fn slot_values(&self, slot: WrapperId) -> impl Iterator<Item = StoredValue> + '_ {
        let bound = self.layer.bound_of(slot);
        let roots = (!slot.is_call_owned() && bound.is_empty()).then(|| self.slot_roots(slot));
        let implicit = roots.is_some_and(RootSet::is_empty).then_some(slot.local);
        let override_values = bound
            .iter()
            .copied()
            .filter(|value| value.id != AllocId::EMPTY);
        let lazy_values = roots
            .into_iter()
            .flat_map(RootSet::iter_ones)
            .chain(implicit)
            .map(move |root| {
                let mut table = self.layer.table.borrow_mut();
                let id = if root == slot.local && slot.age == WrapperAge::Prior {
                    table.base_id(AllocBase::Departed(root as u32), false)
                } else {
                    table.root(root)
                };
                StoredValue { id, writable: true }
            });
        override_values.chain(lazy_values)
    }

    pub(in super::super::super) fn has_layer_binding(&self, local: usize) -> bool {
        let wrapper = WrapperId::current(local);
        self.binding_row(wrapper).is_some()
            || !self.layer.bound_of(wrapper).is_empty()
            || self.layer.sharing.bindings(wrapper).next().is_some()
    }

    pub(super) fn clear_slot_payload(&mut self, slot: WrapperId) {
        self.clear_slot_allocation(slot);
        if let Some(authored) = self.layer.extras.authored_mut() {
            authored.cells.remove(&CellId::Slot(slot));
            authored.cell_writers.remove(&CellId::Slot(slot));
        }
        if !self.layer.contents.is_empty() {
            self.layer.set_contents(CellId::Slot(slot), Vec::new());
        }
    }

    pub(super) fn clear_slot_allocation(&mut self, slot: WrapperId) {
        self.layer.set_bound(slot, Vec::new());
        if !self.layer.sharing.bindings.is_empty() {
            self.layer
                .sharing
                .clear_bindings(&self.layer.table.borrow(), slot);
        }
    }

    /// Cheap exception check for a definition whose HIR prefix proves no earlier references.
    pub(in super::super::super) fn is_virgin_definition(&self, local: usize) -> bool {
        if self.locals[local].init != Init::No {
            return false;
        }
        let layer = &self.layer;
        let current = WrapperId::current(local);
        let first = layer
            .wrappers
            .partition_point(|row| row.wrapper.local < local);
        !layer.wrappers.get(first).is_some_and(|row| {
            row.wrapper.local == local
                && matches!(row.wrapper.age, WrapperAge::Current | WrapperAge::Prior)
        }) && layer.bound_of(current).is_empty()
            && layer.contents(CellId::Slot(current)).is_empty()
            && layer.observation(local).is_none()
    }

    /// The HIR first-write proof excludes earlier coarse aliases, but captures can create
    /// new allocation facts while evaluating the RHS. Check those facts before publishing.
    pub(in super::super::super) fn can_publish_first_definition(&self, local: usize) -> bool {
        self.is_virgin_definition(local) && !self.has_explicit_root_references(local)
    }

    /// The caller must independently rule out coarse observers.
    pub(in super::super::super) fn has_pristine_alloc_binding(&self, local_index: usize) -> bool {
        if !self.is_virgin_definition(local_index) {
            return false;
        }
        let wrapper = WrapperId::current(local_index);
        if self.has_link_to(wrapper, false) {
            return false;
        }
        !self.has_explicit_root_references(local_index)
    }

    pub(super) fn has_link_to(&self, target: WrapperId, other_only: bool) -> bool {
        self.layer.wrapper_users(target).any(|user| {
            (!other_only || user != target)
                && self.binding_row(user).is_some_and(|row| {
                    row.alts
                        .as_slice()
                        .iter()
                        .any(|alt| alt.target == BindingTarget::Link(target))
                })
        })
    }

    /// Read compact slot contents, including the lazy roots of an owned heap slot.
    /// Keep explicit absence rather than substituting the implicit root for it.
    pub(in super::super::super) fn retained_slot_payload(
        &self,
        slot: WrapperId,
        heap: bool,
    ) -> Option<impl Iterator<Item = ValueKind> + '_> {
        let payload = self.layer.bound_of(slot);
        let implicit = (heap && payload.is_empty() && self.owns_slot(slot)).then_some(slot);
        (!payload.is_empty() || implicit.is_some()).then(|| {
            payload
                .iter()
                .map(|value| stored_value_kind(value.id, value.writable))
                .chain(
                    implicit
                        .into_iter()
                        .flat_map(|slot| self.slot_values(slot))
                        .map(ValueKind::Allocation),
                )
        })
    }

    pub(in super::super::super) fn retained_value_routes(
        &self,
        owner: WrapperId,
    ) -> &[(CellId, DependencySet)] {
        self.binding_row(owner)
            .map_or(&[], |row| row.routes.as_slice())
    }

    pub(in super::super::super) fn value_routes(
        &self,
    ) -> impl Iterator<Item = (WrapperId, CellId, &DependencySet)> + '_ {
        (self.layer.route_rows != 0)
            .then_some(self.layer.wrappers.as_slice())
            .into_iter()
            .flatten()
            .flat_map(|row| {
                row.routes.iter().filter_map(|(cell, deps)| {
                    (!deps.is_empty()).then_some((row.wrapper, *cell, deps))
                })
            })
    }

    pub(in super::super::super) fn value_route_owners(&self, local: usize) -> FxHashSet<WrapperId> {
        if self.layer.route_rows != 0 && self.has_wrapped_binding(local) {
            self.reachable_from(vec![WrapperId::current(local)])
        } else {
            FxHashSet::default()
        }
    }

    pub(super) fn owns_slot(&self, wrapper: WrapperId) -> bool {
        match self.binding_row(wrapper) {
            Some(row) => row.has_slot(),
            None => {
                wrapper.age == WrapperAge::Current && self.locals[wrapper.local].init != Init::No
            }
        }
    }
}
