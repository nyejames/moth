//! Storage ageing, retirement and lexical narrowing.

#[cfg(test)]
#[path = "tests/retirement.rs"]
mod tests;

use super::super::layout::OrderKey;
use super::super::roots::RootSet;
use super::super::{
    BorrowState, Coverage, Init, LocalState, ReceiverDependency, SmallSet, StoredValue,
    merge_alternatives, narrow_indexed_roots, normalize_stored_values, remap_dependencies,
    remap_dependency_cells, remap_value_alternatives,
};
use super::bindings::{BindingAlt, BindingRow, BindingTarget, OWN_SLOT, Origin};
use super::graph::EdgeEnd;
use super::identity::{
    AllocBase, AllocId, AllocTable, CellId, WrapperAge, WrapperId, prior_call_base,
};
use super::places::HolderViews;
use super::publication::normalize_observation;
use super::sharing::SharingRow;
use super::{AllocationExtras, AllocationLayer};
use crate::compiler_frontend::analysis::borrow_checker::types::LocalMode;
use crate::compiler_frontend::instrumentation::{
    FrontendCounter, add_frontend_counter, increment_frontend_counter,
};
use rustc_hash::FxHashSet;
use std::collections::BTreeSet;

impl AllocationLayer {
    /// Rebase only allocations named by this layer, not every key in the shared interner.
    fn rename_bases(
        &mut self,
        only: Option<AllocBase>,
        replacement: impl Fn(AllocBase) -> Option<AllocBase>,
    ) {
        let mut table = self.table.borrow_mut();
        if let Some(resets) = self.extras.family_resets_mut() {
            // Ageing can merge with a prior occurrence that did not execute the reset.
            if let Some(base) = only {
                if let Some(groups) = self.edges.by_base.get(&base) {
                    for &(holder, key) in groups {
                        if table.base(holder) == base && replacement(base).is_some() {
                            resets.remove(&(holder, key));
                        }
                    }
                }
            } else {
                resets.retain(|&(holder, _)| replacement(table.base(holder)).is_none());
            }
        }
        let detached = if let Some(base) = only {
            self.detached_by_base
                .range((base, 0, AllocId::MIN)..=(base, u32::MAX, AllocId::MAX))
                .map(|&(_, owner, holder)| (owner, holder))
                .collect::<Vec<_>>()
        } else {
            self.detached_by_base
                .iter()
                .filter(|&&(base, _, _)| replacement(base).is_some())
                .map(|&(_, owner, holder)| (owner, holder))
                .collect()
        };
        for key in detached {
            increment_frontend_counter(FrontendCounter::BorrowRetirementAllocationRows);
            Self::edit_detachment(
                &mut self.detached,
                &mut self.detached_by_base,
                &table,
                key,
                false,
            );
        }
        let affected = |base| {
            increment_frontend_counter(FrontendCounter::BorrowRetirementAllocationRows);
            replacement(base).is_some()
        };
        let has_edges = if let Some(base) = only {
            self.edges.by_base.contains_key(&base)
        } else {
            self.edges.by_base.keys().copied().any(affected)
        };
        let cells: BTreeSet<_> = if let Some(base) = only {
            self.cells_by_base
                .get(&base)
                .into_iter()
                .flatten()
                .copied()
                .collect()
        } else {
            self.cells_by_base
                .iter()
                .filter(|(base, _)| affected(**base))
                .flat_map(|(_, cells)| cells.iter().copied())
                .collect()
        };
        let observations: Vec<_> = if let Some(base) = only {
            self.observations_by_base
                .range((base, 0)..=(base, usize::MAX))
                .map(|&(_, local)| local)
                .collect()
        } else {
            self.observations_by_base
                .iter()
                .filter(|&&(base, _)| affected(base))
                .map(|&(_, local)| local)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        };
        let sharing = only.map_or_else(
            || self.sharing.by_base.keys().copied().any(affected),
            |base| self.sharing.by_base.contains_key(&base),
        );
        let select = |index: &BTreeSet<(AllocBase, WrapperId)>| -> BTreeSet<_> {
            if let Some(base) = only {
                index
                    .range(
                        (base, WrapperId::current(0))
                            ..=(base, WrapperId::current(usize::MAX).retired(|_| true)),
                    )
                    .map(|&(_, owner)| owner)
                    .collect()
            } else {
                index
                    .iter()
                    .filter(|&&(base, _)| affected(base))
                    .map(|&(_, owner)| owner)
                    .collect()
            }
        };
        let bound = select(&self.bound_by_base);
        let wrappers = select(&self.wrappers_by_base);
        if !has_edges
            && cells.is_empty()
            && observations.is_empty()
            && !sharing
            && bound.is_empty()
            && wrappers.is_empty()
        {
            return;
        }
        let rename = |id: AllocId, table: &mut AllocTable| {
            if id != AllocId::EMPTY
                && let Some(to) = replacement(table.base(id))
            {
                return table.rebase(id, to, false);
            }
            id
        };
        if has_edges {
            self.edges.rebase(&mut table, only, &replacement, rename);
        }
        for owner in bound {
            let rows = self.bound.get_mut(&owner).expect("indexed slot payload");
            add_frontend_counter(FrontendCounter::BorrowRetirementAllocationRows, rows.len());
            Self::index_bound(&table, &mut self.bound_by_base, owner, rows, false);
            for value in rows.iter_mut() {
                value.id = rename(value.id, &mut table);
            }
            normalize_stored_values(rows);
            Self::index_bound(&table, &mut self.bound_by_base, owner, rows, true);
        }
        let mut pending = Vec::with_capacity(cells.len());
        for cell in cells {
            if let Some(values) = self.contents.remove(&cell) {
                Self::update_carrier_counts(
                    &mut self.dependency_cells,
                    &mut self.retained_key_cells,
                    cell,
                    &values,
                    &[],
                );
                Self::edit_cell_incidence(&table, &mut self.cells_by_base, cell, &values, false);
                pending.push((cell, values));
            }
        }
        for (cell, mut alternatives) in pending {
            let cell = cell.remap(|wrapper| wrapper, |id| rename(id, &mut table));
            remap_value_alternatives(&mut alternatives, |id| rename(id, &mut table));
            Self::edit_cell_incidence(&table, &mut self.cells_by_base, cell, &alternatives, true);
            match self.contents.entry(cell) {
                std::collections::btree_map::Entry::Occupied(mut entry) => {
                    let (before_deps, before_keys) = Self::carrier_counts(cell, entry.get());
                    merge_alternatives(entry.get_mut(), alternatives);
                    let (after_deps, after_keys) = Self::carrier_counts(cell, entry.get());
                    self.dependency_cells += after_deps - before_deps;
                    self.retained_key_cells += after_keys - before_keys;
                }
                std::collections::btree_map::Entry::Vacant(entry) => {
                    Self::update_carrier_counts(
                        &mut self.dependency_cells,
                        &mut self.retained_key_cells,
                        cell,
                        &[],
                        &alternatives,
                    );
                    entry.insert(alternatives);
                }
            }
        }
        for owner in wrappers {
            increment_frontend_counter(FrontendCounter::BorrowRetirementWrapperRows);
            let index = self
                .wrappers
                .binary_search_by_key(&owner, |row| row.wrapper)
                .expect("indexed wrapper");
            let row = &mut self.wrappers[index];
            Self::index_wrapper_allocations(&table, &mut self.wrappers_by_base, row, false);
            row.alts.remap(|alt| match alt.target {
                BindingTarget::Projected(holder, key) => BindingAlt {
                    target: BindingTarget::Projected(rename(holder, &mut table), key),
                    ..alt
                },
                _ => alt,
            });
            row.selection_prefix
                .remap(|cell| cell.remap(|slot| slot, |id| rename(id, &mut table)));
            // Both closures need the same mutable interner.
            for (cell, deps) in &mut row.routes {
                if let CellId::Projected(holder, _) = cell {
                    *holder = rename(*holder, &mut table);
                }
                remap_dependencies(deps, |id| rename(id, &mut table));
            }
            row.routes.sort_unstable();
            row.routes.dedup();
            Self::index_wrapper_allocations(&table, &mut self.wrappers_by_base, row, true);
        }
        for local in observations {
            increment_frontend_counter(FrontendCounter::BorrowRetirementCellRows);
            let entry = self
                .observations
                .get_mut(&local)
                .expect("indexed observation");
            Self::index_observation(&table, &mut self.observations_by_base, entry, false);
            for value in &mut entry.values {
                value.id = rename(value.id, &mut table);
            }
            for view in &mut entry.views {
                *view = rename(*view, &mut table);
            }
            remap_value_alternatives(&mut entry.alternatives, |id| rename(id, &mut table));
            normalize_observation(entry);
            Self::index_observation(&table, &mut self.observations_by_base, entry, true);
        }
        if sharing {
            self.sharing.rebase(&mut table, only, affected, rename);
        }
    }
}

/// Rebase captures of a previous binding, even when no sparse fact named it before the rebind.
#[derive(Clone, Copy)]
pub(in super::super::super) struct AllocationRetirement {
    local: usize,
    order: OrderKey,
    wrapper: bool,
}

impl AllocationRetirement {
    pub(in super::super::super) fn retires_local(self, local: usize) -> bool {
        self.local == local
    }

    pub(in super::super::super) fn remap_wrapper(self, wrapper: WrapperId) -> WrapperId {
        wrapper.retired(|local| self.wrapper && self.retires_local(local))
    }

    pub(in super::super::super) fn remap_id(self, state: &BorrowState, id: &mut AllocId) {
        *id = state.remap_retired_alloc_id(*id, self.order, |local| self.retires_local(local));
    }
}

impl BorrowState {
    fn remap_held_operands(
        &mut self,
        wrapper: impl Fn(WrapperId) -> WrapperId,
        rename: impl Fn(AllocBase) -> Option<AllocBase>,
    ) {
        let AllocationExtras::Holding(held) = &mut self.layer.extras else {
            return;
        };
        let table = &self.layer.table;
        let allocation = |id| {
            let mut table = table.borrow_mut();
            if id != AllocId::EMPTY
                && let Some(base) = rename(table.base(id))
            {
                table.rebase(id, base, false)
            } else {
                id
            }
        };
        for row in &mut held.rows {
            row.wrappers.remap(&wrapper);
            row.refresh_presentation();
            if let Some(access) = &mut row.operand.access {
                access.address.remap_capture(&wrapper, allocation);
                access
                    .traversal
                    .remap(|cell| cell.remap(&wrapper, allocation));
                if let Some(content) = &mut access.content {
                    for id in content.ids.iter_mut().chain(&mut content.views) {
                        *id = allocation(*id);
                    }
                    content.sort_capture_ids();
                    remap_value_alternatives(&mut content.alternatives, &allocation);
                    for alt in &mut content.alternatives {
                        remap_dependency_cells(&mut alt.deps, |cell| cell.remap(&wrapper, |id| id));
                    }
                    content.alternatives.sort_unstable();
                    content.alternatives.dedup();
                }
            }
        }
    }

    pub(in super::super::super) fn has_recent_call_storage(&self, order: OrderKey) -> bool {
        self.layer
            .table
            .borrow()
            .recent_call_bases
            .contains_key(&order)
    }

    pub(in super::super::super) fn age_call_storage(&mut self, order: OrderKey) {
        let count = self.layer.table.borrow().recent_call_bases[&order].len();
        for index in 0..count {
            let base = self.layer.table.borrow().recent_call_bases[&order][index];
            let prior = prior_call_base(base, order).expect("indexed recent call base");
            if matches!(base, AllocBase::CallWrapperRecent(..)) {
                let (recent, prior) = {
                    let mut table = self.layer.table.borrow_mut();
                    (table.base_id(base, true), table.base_id(prior, false))
                };
                self.age_call_wrapper(
                    WrapperId {
                        local: recent.0 as usize,
                        age: WrapperAge::CallExact,
                    },
                    WrapperId {
                        local: prior.0 as usize,
                        age: WrapperAge::CallFamily,
                    },
                );
            } else {
                self.layer
                    .rename_bases(Some(base), |candidate| (candidate == base).then_some(prior));
            }
        }
    }

    pub(in super::super::super) fn aged_call_allocation(
        &self,
        id: AllocId,
        order: OrderKey,
    ) -> AllocId {
        if id == AllocId::EMPTY {
            return id;
        }
        let mut table = self.layer.table.borrow_mut();
        prior_call_base(table.base(id), order).map_or(id, |prior| table.rebase(id, prior, false))
    }

    pub(in super::super::super) fn aged_call_wrapper(
        &self,
        wrapper: WrapperId,
        order: OrderKey,
    ) -> WrapperId {
        if wrapper.age != WrapperAge::CallExact {
            return wrapper;
        }
        let mut table = self.layer.table.borrow_mut();
        let base = table.base(AllocId(wrapper.local as u32));
        if let Some(prior @ AllocBase::CallWrapperPrior(..)) = prior_call_base(base, order) {
            WrapperId {
                local: table.base_id(prior, false).0 as usize,
                age: WrapperAge::CallFamily,
            }
        } else {
            wrapper
        }
    }

    fn age_call_wrapper(&mut self, recent: WrapperId, prior: WrapperId) {
        if self.binding_row(recent).is_some() {
            self.materialize_wrapper_prior(recent, prior, Init::Yes);
        }
        let remap = |wrapper| if wrapper == recent { prior } else { wrapper };
        self.remap_wrapper_uses([recent], remap);
        self.remap_selection_wrappers(remap);
        self.remove_wrapper_row(recent);
        self.clear_slot_payload(recent);
        self.refresh_linked_observations(prior);
    }

    /// A retirement can change carrier identities via the retiring root or either
    /// occurrence of its slot. Wrapper retirement can also age other routes that
    /// name that slot. If any such row exists, keep the full carrier snapshot so
    /// that unchanged carriers remain available as preimages of a coalesced one.
    pub(in super::super::super) fn retirement_may_change_carriers(
        &self,
        local: usize,
        retires_wrapper: bool,
    ) -> bool {
        if !self.has_dependency_carriers() {
            return false;
        }
        let layer = &self.layer;
        let root = AllocBase::Root(local as u32);
        let current = WrapperId::current(local);
        let slot_has_carrier = |slot| {
            let cell = CellId::Slot(slot);
            layer
                .contents(cell)
                .iter()
                .any(|value| !value.deps.is_empty())
        };
        if layer.cells_by_base.contains_key(&root) || slot_has_carrier(current) {
            return true;
        }
        let prior = current.retired(|_| true);
        if retires_wrapper
            && (slot_has_carrier(prior)
                || layer.contents.values().any(|alternatives| {
                    alternatives.iter().any(|alt| {
                        alt.deps
                            .contains(&ReceiverDependency::Selection(CellId::Slot(current)))
                    })
                }))
        {
            return true;
        }
        if layer.route_rows == 0 {
            return false;
        }
        let lower = WrapperId::current(0);
        let upper = WrapperId::current(usize::MAX).retired(|_| true);
        layer
            .wrappers_by_base
            .range((root, lower)..=(root, upper))
            .next()
            .is_some()
            || (retires_wrapper
                && (layer.wrapper_users(current).next().is_some()
                    || !self.retained_value_routes(current).is_empty()
                    || !self.retained_value_routes(prior).is_empty()))
    }

    /// Install a new occurrence without changing a wrapper still reached by another name.
    pub(in super::super::super) fn rebind_local(
        &mut self,
        local_index: usize,
        new_state: LocalState,
        order: OrderKey,
    ) -> AllocationRetirement {
        let retirement = if self.layer_is_empty() || self.can_rebind_uninitialised(local_index) {
            AllocationRetirement {
                local: local_index,
                order,
                wrapper: true,
            }
        } else {
            self.retire_binding_allocation(local_index, order)
        };
        self.update_local_state(local_index, new_state);
        retirement
    }

    pub(super) fn has_explicit_root_references(&self, local: usize) -> bool {
        let held = self.layer.held_rows();
        if !held.is_empty() {
            let table = self.layer.table.borrow();
            let names =
                |id| id != AllocId::EMPTY && table.base(id) == AllocBase::Root(local as u32);
            let current = WrapperId::current(local);
            if held.iter().any(|row| {
                let mut named = false;
                row.visit_allocations(|id| named |= names(id));
                named || row.names_wrapper(current)
            }) {
                return true;
            }
        }
        if self.detached_holders(local).next().is_some() {
            return true;
        }
        if self.layer.is_empty() {
            return false;
        }
        self.layer.has_base_rows(AllocBase::Root(local as u32))
    }

    fn can_rebind_uninitialised(&self, local: usize) -> bool {
        self.has_pristine_alloc_binding(local)
            && !self
                .value_root_users
                .range((local, 0)..=(local, usize::MAX))
                .any(|&(_, observer)| {
                    increment_frontend_counter(FrontendCounter::BorrowRetirementLocalRows);
                    observer != local
                        && self
                            .slot_roots(WrapperId::current(observer))
                            .contains(local)
                        && self.binding_mode(observer).contains(LocalMode::SLOT)
                })
            && !self
                .layer
                .slot_root_users
                .range((local, 0)..=(local, usize::MAX))
                .any(|&(_, observer)| observer != local)
    }

    /// A captured entry can retain an old wrapper even without another named link to it.
    pub(in super::super::super) fn retain_captured_wrapper(&mut self, local: usize) {
        if self.locals[local].init != Init::No {
            self.materialize_prior(WrapperId::current(local));
        }
    }

    fn materialize_prior(&mut self, current: WrapperId) {
        self.materialize_wrapper_prior(
            current,
            current.retired(|_| true),
            self.locals[current.local].init,
        );
    }

    fn materialize_wrapper_prior(&mut self, current: WrapperId, prior: WrapperId, init: Init) {
        let mut row = self
            .binding_row(current)
            .cloned()
            .unwrap_or_else(|| BindingRow {
                wrapper: current,
                alts: SmallSet::One(OWN_SLOT),
                coverage: Coverage::Complete,
                projected_only: false,
                route_roots: RootSet::empty(self.locals.len()),
                slot_roots: None,
                routes: Vec::new(),
                holder_views: HolderViews::default(),
                selection_prefix: SmallSet::Empty,
                selection_prefix_coverage: Coverage::Complete,
            });
        row.wrapper = prior;
        if init == Init::Maybe {
            row.coverage = Coverage::Partial;
        }
        if row.has_slot() {
            let current_cell = CellId::Slot(current);
            let prior_cell = CellId::Slot(prior);
            if let Some(alternatives) =
                Self::join_cell_payload((self, prior_cell), (self, current_cell))
            {
                self.layer.set_contents(prior_cell, alternatives);
            }
            let explicit_prior = !self.layer.bound_of(prior).is_empty();
            let prior_has_views = self.layer.sharing.bindings(prior).next().is_some();
            let mut views: Vec<_> = self.layer.sharing.bindings(current).collect();
            let payload = self.layer.bound_of(current);
            let mut values: Vec<_> = if !payload.is_empty() {
                payload.to_vec()
            } else {
                // The reached Prior wrapper keeps the current value even if nobody has yet
                // looked up its implicit root. Capture before renaming to the retired base.
                self.slot_values(current).collect()
            };
            if prior_has_views && views.is_empty() {
                views.extend(
                    values
                        .iter()
                        .filter_map(|value| (value.id != AllocId::EMPTY).then_some(value.id)),
                );
            }
            if self.owns_slot(prior) {
                let capture_lazy = !values.is_empty() && !explicit_prior;
                let capture_views = !views.is_empty() && !prior_has_views;
                if capture_lazy || capture_views {
                    for old in self.slot_values(prior) {
                        // A bound group hides the old lazy alternative; view correlation
                        // likewise needs the ordinary allocation when only one side has views.
                        if capture_lazy {
                            values.push(old);
                        }
                        if capture_views {
                            views.push(old.id);
                        }
                    }
                }
            }
            if !values.is_empty() {
                self.layer.extend_bound(prior, values);
            }
            for view in views {
                self.layer.sharing.edit_row(
                    &self.layer.table.borrow(),
                    SharingRow::Binding(prior, view),
                    false,
                    true,
                );
            }
            row.slot_roots = Some(RootSet::empty(self.locals.len()));
        }
        if let Some(old) = self.binding_row(prior) {
            row.join_explicit(old);
            if row.has_slot() && row.slot_roots.is_none() {
                row.slot_roots.clone_from(&old.slot_roots);
            }
        }
        self.put_binding_row(row);
    }

    fn age_wrappers(
        &mut self,
        locals: impl IntoIterator<Item = usize>,
        retires: impl Fn(usize) -> bool,
    ) {
        let remap = |wrapper: WrapperId| wrapper.retired(&retires);
        self.remap_wrapper_uses(locals.into_iter().map(WrapperId::current), remap);
        self.remap_selection_wrappers(remap);
    }

    fn remap_selection_wrappers(&mut self, remap: impl Fn(WrapperId) -> WrapperId) {
        if !self.has_dependency_carriers() && self.layer.observations.is_empty() {
            return;
        }
        let mut contents = std::mem::take(&mut self.layer.contents);
        for alternatives in contents.values_mut() {
            for alt in alternatives.iter_mut() {
                remap_dependency_cells(&mut alt.deps, |cell| cell.remap(&remap, |id| id));
            }
            alternatives.sort_unstable();
            alternatives.dedup();
        }
        self.layer.replace_contents(contents);
        for observation in self.layer.observations.values_mut() {
            for alt in &mut observation.alternatives {
                remap_dependency_cells(&mut alt.deps, |cell| cell.remap(&remap, |id| id));
            }
            normalize_observation(observation);
        }
    }

    fn remap_wrapper_uses(
        &mut self,
        wrappers: impl IntoIterator<Item = WrapperId>,
        remap: impl Fn(WrapperId) -> WrapperId,
    ) {
        let users: BTreeSet<_> = wrappers
            .into_iter()
            .flat_map(|wrapper| self.layer.wrapper_users(wrapper))
            .collect();
        let layer = &mut self.layer;
        for user in users {
            let Ok(index) = layer
                .wrappers
                .binary_search_by_key(&user, |row| row.wrapper)
            else {
                continue;
            };
            let row = &mut layer.wrappers[index];
            AllocationLayer::edit_wrapper_incidence(
                &mut layer.wrapper_users,
                &mut layer.route_rows,
                row,
                false,
            );
            row.alts.remap(|alt| {
                let target = match alt.target {
                    BindingTarget::Link(source) => BindingTarget::Link(remap(source)),
                    target => target,
                };
                let origin = alt.origin.map(|origin| Origin {
                    wrapper: remap(origin.wrapper),
                    owner: origin.owner.map(&remap),
                    isolated: origin.isolated,
                });
                BindingAlt {
                    target,
                    origin,
                    ..alt
                }
            });
            row.selection_prefix
                .remap(|cell| cell.remap(&remap, |id| id));
            for (cell, deps) in &mut row.routes {
                *cell = cell.remap(&remap, |allocation| allocation);
                remap_dependency_cells(deps, |cell| cell.remap(&remap, |id| id));
            }
            row.routes.sort_unstable();
            row.routes.dedup();
            AllocationLayer::edit_wrapper_incidence(
                &mut layer.wrapper_users,
                &mut layer.route_rows,
                row,
                true,
            );
        }
    }

    fn freeze_slot_observers(
        &mut self,
        observers: impl Iterator<Item = usize>,
        observes_retired: impl Fn(&RootSet) -> bool,
    ) {
        // Root-only snapshots need an override before the old allocation is renamed.
        // Whole links are not snapshots and still load the cell.
        for observer in observers {
            let slot = WrapperId::current(observer);
            let roots = self.slot_roots(slot);
            if !observes_retired(roots)
                || !self.binding_mode(observer).contains(LocalMode::SLOT)
                || !self.layer.bound_of(slot).is_empty()
            {
                continue;
            }
            let roots = roots.clone();
            let mut table = self.layer.table.borrow_mut();
            let values: Vec<_> = roots
                .iter_ones()
                .map(|root| StoredValue::new(table.root(root), true))
                .collect();
            drop(table);
            self.layer.set_bound(slot, values);
        }
    }

    /// Replace the allocation contents without retiring the enclosing storage cell.
    pub(in super::super::super) fn retire_slot_value(
        &mut self,
        local: usize,
        order: OrderKey,
    ) -> AllocationRetirement {
        self.retire_binding_storage(local, order, false)
    }

    fn retire_binding_storage(
        &mut self,
        local: usize,
        order: OrderKey,
        wrapper: bool,
    ) -> AllocationRetirement {
        let observers = self
            .value_root_users
            .range((local, 0)..=(local, usize::MAX))
            .chain(
                self.layer
                    .slot_root_users
                    .range((local, 0)..=(local, usize::MAX)),
            )
            .filter_map(|&(_, observer)| (observer != local).then_some(observer))
            .collect::<BTreeSet<_>>();
        self.freeze_slot_observers(observers.into_iter(), |roots| roots.contains(local));
        let root = AllocBase::Root(local as u32);
        let rename = |base| (base == root).then_some(AllocBase::Old(local as u32, order));
        self.layer.rename_bases(Some(root), rename);
        self.remap_held_operands(
            |slot| slot.retired(|index| wrapper && index == local),
            rename,
        );
        self.invalidate_observations(
            &[CellId::Slot(WrapperId::current(local))],
            Coverage::Complete,
        );
        // The publisher still needs the old occurrence until the replacement is committed.
        // Retirement of the wrapper instead removes it with the Current row.
        self.clear_slot_allocation(WrapperId::current(local));
        self.layer.clear_detachments(local);
        AllocationRetirement {
            local,
            order,
            wrapper,
        }
    }

    /// Retain the old occurrence only when another wrapper or an entry capture can reach it.
    pub(in super::super::super) fn retire_binding_allocation(
        &mut self,
        local: usize,
        order: OrderKey,
    ) -> AllocationRetirement {
        let current = WrapperId::current(local);
        if self.locals[local].init != Init::No
            && (self.has_link_to(current, true)
                || self.layer.contents.values().any(|alternatives| {
                    alternatives.iter().any(|alt| {
                        alt.deps
                            .contains(&ReceiverDependency::Selection(CellId::Slot(current)))
                    })
                })
                || self
                    .layer
                    .held_rows()
                    .iter()
                    .any(|row| row.names_wrapper(current)))
        {
            self.materialize_prior(current);
        }
        self.invalidate_observation_routes([current]);
        let retirement = self.retire_binding_storage(local, order, true);
        self.age_wrappers([local], |index| index == local);
        self.remove_current_row(local);
        while let Some(&key) = self
            .derivation_users
            .range((local, 0)..=(local, usize::MAX))
            .next()
        {
            increment_frontend_counter(FrontendCounter::BorrowRetirementLocalRows);
            self.locals[key.1].derived_from_roots.remove(local);
            self.derivation_users.remove(&key);
        }
        retirement
    }

    /// Apply a simultaneous set of edge retirements to a pre-edge allocation capture.
    pub(in super::super::super) fn remap_retired_alloc_id(
        &self,
        id: AllocId,
        order: OrderKey,
        retires: impl FnOnce(usize) -> bool,
    ) -> AllocId {
        if id == AllocId::EMPTY {
            return id;
        }
        let mut table = self.layer.table.borrow_mut();
        match table.base(id) {
            AllocBase::Root(local) if retires(local as usize) => {
                table.rebase(id, AllocBase::Old(local, order), false)
            }
            _ => id,
        }
    }

    pub(in super::super::super) fn visible_allocation(
        &self,
        id: AllocId,
        visible: &RootSet,
    ) -> AllocId {
        if id == AllocId::EMPTY {
            return id;
        }
        let mut table = self.layer.table.borrow_mut();
        if let Some(base) = departed_base(table.base(id), visible) {
            table.rebase(id, base, false)
        } else {
            id
        }
    }

    /// Without a graph sweep, the sparse layer is unchanged if every retained row
    /// is already in visible coordinates and no visible slot needs freezing.
    pub(in super::super) fn layer_needs_visibility_narrowing(&self, visible: &RootSet) -> bool {
        let layer = &self.layer;
        if !layer.edges.is_empty()
            || !layer.contents.is_empty()
            || !layer.sharing.is_empty()
            || !layer.extras.is_empty()
            || !layer.observations.is_empty()
            || !layer.detached.is_empty()
        {
            return true;
        }
        let visible_current = |wrapper: WrapperId| {
            wrapper.age == WrapperAge::Current && visible.contains(wrapper.local)
        };
        self.value_root_users
            .iter()
            .chain(&layer.slot_root_users)
            .any(|&(root, owner)| visible.contains(owner) && !visible.contains(root))
            || layer.wrappers.iter().any(|row| {
                !visible_current(row.wrapper)
                    || row.route_roots.has_members_outside(visible)
                    || row
                        .slot_roots
                        .as_ref()
                        .is_some_and(|roots| roots.has_members_outside(visible))
            })
            || layer.wrapper_users.iter().any(|&(target, _)| {
                target.age == WrapperAge::Current && !visible.contains(target.local)
            })
            || layer.bound.keys().any(|&slot| !visible_current(slot))
            || layer
                .bound_by_base
                .iter()
                .chain(&layer.wrappers_by_base)
                .any(|&(base, _)| departed_base(base, visible).is_some())
    }

    /// Keep departing bindings' allocations named and drop facts no visible binding reaches.
    ///
    /// WHY: runs before the locals are narrowed. A visible binding whose roots name a departing
    ///      binding keeps that allocation as an override, and every id rooted at the departing
    ///      binding moves to a base that outlives the name.
    pub(in super::super) fn narrow_layer(&mut self, visible: &RootSet) {
        let retires = |local| !visible.contains(local);
        if !self.layer.observations.is_empty() {
            let retired: BTreeSet<_> = self
                .layer
                .wrapper_users
                .iter()
                .map(|&(target, _)| target)
                .filter(|target| target.age == WrapperAge::Current && retires(target.local))
                .chain(
                    self.layer
                        .observations
                        .keys()
                        .copied()
                        .filter(|&local| retires(local))
                        .map(WrapperId::current),
                )
                .collect();
            self.invalidate_observation_routes(retired);
        }
        // First capture all departing slot payloads in the pre-edge allocation coordinates.
        if !self.layer.wrappers.is_empty() || self.has_held_call_operands() {
            let reached = self.reachable_wrappers(|local| visible.contains(local));
            let mut reached: Vec<_> = reached
                .into_iter()
                .filter(|wrapper| {
                    wrapper.age == WrapperAge::Current
                        && retires(wrapper.local)
                        && self.locals[wrapper.local].init != Init::No
                })
                .collect();
            // Keep allocation insertion independent of hash iteration.
            reached.sort_unstable();
            for wrapper in reached {
                self.materialize_prior(wrapper);
            }
        }
        let observers = self
            .value_root_users
            .iter()
            .chain(&self.layer.slot_root_users)
            .filter_map(|&(root, observer)| {
                increment_frontend_counter(FrontendCounter::BorrowRetirementLocalRows);
                (retires(root) && visible.contains(observer)).then_some(observer)
            })
            .collect::<BTreeSet<_>>();
        self.freeze_slot_observers(observers.into_iter(), |roots| {
            roots.has_members_outside(visible)
        });
        if self.layer_is_empty() {
            return;
        }
        let rename = |base| departed_base(base, visible);
        self.layer.rename_bases(None, rename);
        self.remap_held_operands(|wrapper| wrapper.retired(retires), rename);
        let retired: BTreeSet<_> = self
            .layer
            .wrapper_users
            .iter()
            .filter(|(target, _)| target.age == WrapperAge::Current)
            .map(|(target, _)| target.local)
            .filter(|&local| retires(local))
            .collect();
        self.age_wrappers(retired, retires);
        self.prune_wrappers(|local| visible.contains(local));
        for row in &mut self.layer.wrappers {
            row.route_roots.intersect_with(visible);
            let tracks_slot = row.has_slot() && row.wrapper.age == WrapperAge::Current;
            if let Some(roots) = &mut row.slot_roots {
                if tracks_slot {
                    narrow_indexed_roots(
                        &mut self.layer.slot_root_users,
                        row.wrapper.local,
                        roots,
                        visible,
                    );
                } else {
                    roots.intersect_with(visible);
                }
            }
        }
        self.rebuild_observation_routes();
        self.layer
            .retain_observations(|entry| visible.contains(entry.local));
        self.layer
            .retain_detachment_owners(|owner| visible.contains(owner as usize));
        self.collect_unreachable_allocations(visible);
    }

    fn reachable_wrappers(&self, live_name: impl Fn(usize) -> bool) -> FxHashSet<WrapperId> {
        let mut roots: Vec<_> = self
            .layer
            .wrappers
            .iter()
            .filter_map(|row| {
                (row.wrapper.age == WrapperAge::Current && live_name(row.wrapper.local))
                    .then_some(row.wrapper)
            })
            .collect();
        for alternatives in self.layer.contents.values().chain(
            self.layer
                .observations
                .values()
                .map(|entry| &entry.alternatives),
        ) {
            for dep in alternatives.iter().flat_map(|alt| &alt.deps) {
                if let ReceiverDependency::Selection(CellId::Slot(slot)) = dep {
                    roots.push(*slot);
                }
            }
        }
        for row in self.layer.held_rows() {
            roots.extend(row.wrappers.as_slice());
            roots.extend(row.cells().filter_map(|cell| match cell {
                CellId::Slot(slot) => Some(slot),
                CellId::Projected(..) => None,
            }));
        }
        self.reachable_from(roots)
    }

    pub(super) fn reachable_from(&self, mut pending: Vec<WrapperId>) -> FxHashSet<WrapperId> {
        let mut reached = FxHashSet::default();
        while let Some(wrapper) = pending.pop() {
            if reached.insert(wrapper)
                && let Some(row) = self.binding_row(wrapper)
            {
                pending.extend(row.selection_prefix.as_slice().iter().filter_map(
                    |cell| match cell {
                        CellId::Slot(slot) => Some(*slot),
                        CellId::Projected(..) => None,
                    },
                ));
                for dep in row.routes.iter().flat_map(|(_, deps)| deps) {
                    if let ReceiverDependency::Selection(CellId::Slot(slot)) = dep {
                        pending.push(*slot);
                    }
                }
                pending.extend(
                    row.alts
                        .as_slice()
                        .iter()
                        .filter_map(|alt| match alt.target {
                            BindingTarget::Link(source) => Some(source),
                            _ => None,
                        }),
                );
            }
        }
        reached
    }

    fn prune_wrappers(&mut self, live_name: impl Fn(usize) -> bool) {
        let reached = self.reachable_wrappers(&live_name);
        let keep = |wrapper: WrapperId| match wrapper.age {
            WrapperAge::Current => live_name(wrapper.local),
            WrapperAge::Prior | WrapperAge::CallExact | WrapperAge::CallFamily => {
                reached.contains(&wrapper)
            }
        };
        self.layer.retain_wrappers(keep);
        self.layer.retain_bound(keep);
        self.layer.retain_contents(|cell, _| match cell {
            CellId::Slot(slot) => keep(slot),
            CellId::Projected(..) => true,
        });
        self.layer
            .sharing
            .retain_binding_owners(&self.layer.table.borrow(), keep);
    }

    pub(in super::super::super) fn has_retired_wrappers(&self) -> bool {
        self.layer
            .wrappers
            .iter()
            .any(|row| row.wrapper.age != WrapperAge::Current)
    }

    pub(in super::super::super) fn prune_retired_wrappers(&mut self) {
        if self.has_retired_wrappers() {
            self.prune_wrappers(|_| true);
        }
    }

    /// Drop edges whose holder no visible binding reaches.
    fn collect_unreachable_allocations(&mut self, visible: &RootSet) {
        if self.layer.edges.is_empty()
            && self.layer.sharing.is_empty()
            && self.layer.contents.is_empty()
        {
            return;
        }
        let mut live: Vec<AllocId> = Vec::new();
        for local in visible.iter_ones() {
            if self.locals[local].init == Init::No {
                continue;
            }
            let slot = WrapperId::current(local);
            if self.binding_row(slot).is_none()
                && self.layer.bound_of(slot).is_empty()
                && self.layer.observation(local).is_none()
            {
                // An ordinary slot can seed the graph without resolving addresses or views.
                let roots = &self.locals[local].value_roots;
                let mut table = self.layer.table.borrow_mut();
                if roots.is_empty() {
                    live.push(table.root(local));
                } else {
                    live.extend(roots.iter_ones().map(|root| table.root(root)));
                }
            } else {
                live.extend(self.local_alloc_ids(local).0);
            }
        }
        live.extend(self.layer.projected_holders());
        for row in &self.layer.wrappers {
            live.extend(
                row.selection_prefix
                    .as_slice()
                    .iter()
                    .filter_map(|cell| match cell {
                        CellId::Projected(holder, _) => Some(*holder),
                        CellId::Slot(_) => None,
                    }),
            );
            for (cell, deps) in &row.routes {
                if let CellId::Projected(holder, _) = cell {
                    live.push(*holder);
                }
                live.extend(deps.iter().flat_map(|dep| dep.allocations()));
            }
        }
        for alternatives in self.layer.contents.values().chain(
            self.layer
                .observations
                .values()
                .map(|entry| &entry.alternatives),
        ) {
            for dep in alternatives.iter().flat_map(|alt| &alt.deps) {
                if let ReceiverDependency::Selection(CellId::Projected(holder, _)) = dep {
                    live.push(*holder);
                }
            }
        }
        for row in self.layer.held_rows() {
            row.visit_allocations(|id| live.push(id));
        }
        live.extend(
            self.layer
                .bound
                .values()
                .flatten()
                .filter_map(|value| (value.id != AllocId::EMPTY).then_some(value.id)),
        );
        let table = self.layer.table.borrow();
        let mut reached: FxHashSet<AllocId> = live.iter().copied().collect();
        // Holder paths are fully indexed. If every holder has a live seed
        // ancestor and there are no views to prune, a walk cannot remove a row.
        let has_seed_ancestor = |mut id| loop {
            if reached.contains(&id) {
                return true;
            }
            let Some((parent, _)) = table.parent(id) else {
                return false;
            };
            id = parent;
        };
        if self.layer.sharing.is_empty()
            && self
                .layer
                .edges
                .groups
                .keys()
                .all(|&(holder, _)| has_seed_ancestor(holder))
            && self.layer.contents.keys().all(|cell| match *cell {
                CellId::Slot(_) => true,
                CellId::Projected(holder, _) => has_seed_ancestor(holder),
            })
        {
            return;
        }
        let mut stack = if self.layer.edges.is_empty() {
            Vec::new()
        } else {
            live
        };
        let mut kept_holders = FxHashSet::default();
        while let Some(current) = stack.pop() {
            increment_frontend_counter(FrontendCounter::BorrowRetirementAllocationRows);
            if !kept_holders.insert(current) {
                continue;
            }
            stack.extend(self.layer.edges.children_of(current, EdgeEnd::Holder));
            for edge in self.layer.edges.for_holder(current) {
                increment_frontend_counter(FrontendCounter::BorrowRetirementAllocationRows);
                if edge.held != AllocId::EMPTY && reached.insert(edge.held) {
                    stack.push(edge.held);
                }
            }
        }
        let has_reached_ancestor = |table: &AllocTable, mut holder| {
            loop {
                increment_frontend_counter(FrontendCounter::BorrowRetirementAllocationRows);
                if reached.contains(&holder) {
                    return true;
                }
                let Some((parent, _)) = table.parent(holder) else {
                    return false;
                };
                holder = parent;
            }
        };
        if !self.layer.sharing.is_empty() {
            let held = self.layer.extras.held_rows();
            let sharing = &mut self.layer.sharing;
            let mut live_views = FxHashSet::default();
            let mut visit: Vec<AllocId> = sharing.bindings.iter().map(|&(_, view)| view).collect();
            for row in held {
                row.visit_allocations(|id| visit.push(id));
            }
            for &(holder, _) in sharing.projections.keys() {
                if has_reached_ancestor(&table, holder) {
                    visit.push(holder);
                }
            }
            while let Some(view) = visit.pop() {
                if !live_views.insert(view) {
                    continue;
                }
                visit.extend(sharing.projected_by(view).map(|(_, child)| child));
            }
            sharing.retain_live_views(&table, &live_views);
        }
        drop(table);
        self.layer.retain_contents(|cell, table| match cell {
            CellId::Projected(holder, _) => has_reached_ancestor(table, holder),
            CellId::Slot(_) => true,
        });
        let discarded: Vec<_> = self
            .layer
            .edges
            .groups
            .keys()
            .copied()
            .filter(|(holder, _)| !kept_holders.contains(holder))
            .collect();
        let table = self.layer.table.borrow();
        for (holder, key) in discarded {
            self.layer.edges.take_group(&table, holder, key);
        }
    }
}

fn departed_base(base: AllocBase, visible: &RootSet) -> Option<AllocBase> {
    match base {
        AllocBase::Root(local) if !visible.contains(local as usize) => {
            Some(AllocBase::Departed(local))
        }
        _ => None,
    }
}
