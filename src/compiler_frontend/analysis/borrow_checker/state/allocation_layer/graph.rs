//! Explicit storage edges, incidence and reachability.
//!
//! Map key edges retain their referent but never grant a writable path to it. The
//! observation rule can find keys through incoming edges after following writable
//! routes from an edit, including when a sibling field shares the key's allocation.

#[cfg(test)]
#[path = "tests/graph.rs"]
mod tests;

use super::super::{BorrowState, CapturedValue, Coverage, DependencySet, ValueAlt, ValueKind};
use super::super::{StoredValue, stored_value_kind};
use super::identity::{AllocBase, AllocId, AllocKey, AllocTable, CellId, FieldKey};
use super::places::AddressSet;
use super::{AllocationLayer, remove_hash_bucket_member};
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::add_frontend_counter_lazy;
use crate::compiler_frontend::instrumentation::{
    FrontendCounter, add_frontend_counter, increment_frontend_counter,
};
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::{ControlFlow, RangeInclusive};

/// One explicit holder edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in super::super::super) struct Edge {
    pub(super) holder: AllocId,
    pub key: FieldKey,
    pub(super) held: AllocId,
    /// Whether a mutation may pass through this edge. A value stored from an immutable binding
    /// keeps that binding's permission.
    pub(super) writable: bool,
    /// Whether this group holds this allocation at most once.
    pub single: bool,
}

impl Edge {
    pub(super) fn sort_key(&self) -> (AllocId, FieldKey, AllocId) {
        (self.holder, self.key, self.held)
    }

    pub(in super::super::super) fn value_alternative(&self) -> ValueAlt {
        ValueAlt::plain(stored_value_kind(self.held, self.writable))
    }
}

pub(super) fn holder_group_range(holder: AllocId) -> RangeInclusive<(AllocId, FieldKey)> {
    (holder, FieldKey::Field(0))..=(holder, FieldKey::MapKey)
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum EdgeEnd {
    Holder,
    Held,
}

/// Explicit rows own storage facts. The indices contain only direct links.
#[derive(Debug, Default)]
pub(super) struct EdgeRows {
    pub(super) groups: BTreeMap<(AllocId, FieldKey), Vec<Edge>>,
    pub(super) by_base: FxHashMap<AllocBase, BTreeSet<(AllocId, FieldKey)>>,
    pub(super) children: BTreeSet<(AllocId, EdgeEnd, AllocId)>,
    pub(super) incoming: BTreeSet<(AllocId, AllocId, FieldKey)>,
}

impl Clone for EdgeRows {
    fn clone(&self) -> Self {
        #[cfg(feature = "benchmark_counters")]
        add_frontend_counter_lazy(FrontendCounter::BorrowReachIndexMaintenanceRows, || {
            self.incidence_row_count()
        });
        Self {
            groups: self.groups.clone(),
            by_base: self.by_base.clone(),
            children: self.children.clone(),
            incoming: self.incoming.clone(),
        }
    }
}

impl EdgeRows {
    pub(super) fn iter(&self) -> impl Iterator<Item = &Edge> {
        self.groups.values().flatten()
    }

    #[cfg(feature = "benchmark_counters")]
    fn incidence_row_count(&self) -> usize {
        self.children.len()
            + self.incoming.len()
            + self.by_base.values().map(BTreeSet::len).sum::<usize>()
    }

    #[cfg(feature = "benchmark_counters")]
    pub(super) fn stored_row_count(&self) -> usize {
        self.groups.values().map(Vec::len).sum::<usize>() + self.incidence_row_count()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    fn holder_groups(&self, id: AllocId) -> impl Iterator<Item = &[Edge]> {
        self.groups
            .range(holder_group_range(id))
            .map(|(_, rows)| rows.as_slice())
    }

    pub(super) fn for_holder(&self, id: AllocId) -> impl Iterator<Item = &Edge> {
        self.holder_groups(id).flatten()
    }

    pub(super) fn group(&self, holder: AllocId, key: FieldKey) -> &[Edge] {
        self.groups.get(&(holder, key)).map_or(&[], Vec::as_slice)
    }

    pub(super) fn present_children(
        &self,
        holder: AllocId,
        key: FieldKey,
    ) -> impl Iterator<Item = AllocId> {
        self.group(holder, key)
            .iter()
            .filter_map(|edge| (edge.held != AllocId::EMPTY).then_some(edge.held))
    }

    fn has_outgoing(&self, holder: AllocId) -> bool {
        self.holder_groups(holder).next().is_some()
            || self.children_of(holder, EdgeEnd::Holder).next().is_some()
    }

    pub(super) fn children_of(
        &self,
        parent: AllocId,
        end: EdgeEnd,
    ) -> impl Iterator<Item = AllocId> + '_ {
        self.children
            .range((parent, end, AllocId::MIN)..=(parent, end, AllocId::MAX))
            .map(|&(_, _, child)| child)
    }

    fn incoming_holders(&self, held: AllocId) -> impl Iterator<Item = AllocId> + '_ {
        self.incoming
            .range(
                (held, AllocId::MIN, FieldKey::Field(0))..=(held, AllocId::MAX, FieldKey::MapKey),
            )
            .map(|&(_, holder, _)| holder)
    }

    fn retaining_maps(&self, held: AllocId) -> impl Iterator<Item = AllocId> + '_ {
        self.incoming
            .range(
                (held, AllocId::MIN, FieldKey::Field(0))..=(held, AllocId::MAX, FieldKey::MapKey),
            )
            .filter_map(|&(_, holder, key)| (key == FieldKey::MapKey).then_some(holder))
    }

    fn index_edge(&mut self, table: &AllocTable, edge: Edge) {
        increment_frontend_counter(FrontendCounter::BorrowReachIndexMaintenanceRows);
        let group = (edge.holder, edge.key);
        let holder_base = table.base(edge.holder);
        self.by_base.entry(holder_base).or_default().insert(group);
        if edge.held != AllocId::EMPTY {
            self.incoming.insert((edge.held, edge.holder, edge.key));
            let base = table.base(edge.held);
            if base != holder_base {
                increment_frontend_counter(FrontendCounter::BorrowReachIndexMaintenanceRows);
                self.by_base.entry(base).or_default().insert(group);
            }
            // A deep operand may reach this target lazily before following its incoming edge.
            self.index_path(table, edge.held, EdgeEnd::Held);
        }
        self.index_path(table, edge.holder, EdgeEnd::Holder);
    }

    fn index_path(&mut self, table: &AllocTable, mut current: AllocId, end: EdgeEnd) {
        while let Some((parent, _)) = table.parent(current) {
            increment_frontend_counter(FrontendCounter::BorrowReachIndexMaintenanceRows);
            // An existing link also proves that its whole prefix has already been indexed.
            if !self.children.insert((parent, end, current)) {
                break;
            }
            current = parent;
        }
    }

    fn prune_path(&mut self, table: &AllocTable, mut id: AllocId, end: EdgeEnd) {
        while let Some((parent, _)) = table.parent(id) {
            increment_frontend_counter(FrontendCounter::BorrowReachIndexMaintenanceRows);
            let in_use = match end {
                EdgeEnd::Holder => self.holder_groups(id).next().is_some(),
                EdgeEnd::Held => self.incoming_holders(id).next().is_some(),
            };
            if in_use || self.children_of(id, end).next().is_some() {
                break;
            }
            self.children.remove(&(parent, end, id));
            id = parent;
        }
    }

    pub(super) fn insert(
        &mut self,
        table: &AllocTable,
        edge: Edge,
        distinct_occurrence: bool,
    ) -> bool {
        let rows = self.groups.entry((edge.holder, edge.key)).or_default();
        match rows.binary_search_by_key(&edge.held, |row| {
            increment_frontend_counter(FrontendCounter::BorrowPublisherGroupRowsInspected);
            row.held
        }) {
            Ok(position) => {
                let existing = &mut rows[position];
                let before = *existing;
                existing.writable &= edge.writable;
                // Copied facts describe the same already-counted occurrence.
                existing.single &= edge.single && !distinct_occurrence;
                *existing != before
            }
            Err(position) => {
                #[cfg(feature = "benchmark_counters")]
                add_frontend_counter_lazy(FrontendCounter::BorrowPublisherGroupRowsMoved, || {
                    if rows.len() == rows.capacity() {
                        rows.len() + 1
                    } else {
                        rows.len() - position + 1
                    }
                });
                rows.insert(position, edge);
                self.index_edge(table, edge);
                true
            }
        }
    }

    pub(super) fn take_group(
        &mut self,
        table: &AllocTable,
        holder: AllocId,
        key: FieldKey,
    ) -> Vec<Edge> {
        let Some(rows) = self.groups.remove(&(holder, key)) else {
            return Vec::new();
        };
        let group = (holder, key);
        for edge in &rows {
            increment_frontend_counter(FrontendCounter::BorrowReachIndexMaintenanceRows);
            if edge.held != AllocId::EMPTY {
                self.incoming.remove(&(edge.held, holder, key));
                remove_hash_bucket_member(&mut self.by_base, table.base(edge.held), &group);
                self.prune_path(table, edge.held, EdgeEnd::Held);
            }
        }
        remove_hash_bucket_member(&mut self.by_base, table.base(holder), &group);
        self.prune_path(table, holder, EdgeEnd::Holder);
        rows
    }

    pub(super) fn remove_group(
        &mut self,
        table: &RefCell<AllocTable>,
        holder: AllocId,
        key: FieldKey,
        empty_only: bool,
    ) {
        if empty_only {
            let Some(rows) = self.groups.get_mut(&(holder, key)) else {
                return;
            };
            increment_frontend_counter(FrontendCounter::BorrowPublisherGroupRowsInspected);
            if !rows.last().is_some_and(|row| row.held == AllocId::EMPTY) {
                return;
            }
            if rows.len() > 1 {
                rows.pop();
                return;
            }
        }
        let rows = self.take_group(&table.borrow(), holder, key);
        add_frontend_counter(
            FrontendCounter::BorrowPublisherGroupRowsInspected,
            rows.len(),
        );
    }

    pub(super) fn rebase(
        &mut self,
        table: &mut AllocTable,
        only: Option<AllocBase>,
        replacement: &impl Fn(AllocBase) -> Option<AllocBase>,
        rename: impl Fn(AllocId, &mut AllocTable) -> AllocId,
    ) {
        let mut affected = BTreeSet::new();
        if let Some(base) = only {
            increment_frontend_counter(FrontendCounter::BorrowReachIndexMaintenanceRows);
            if let Some(groups) = self.by_base.get(&base) {
                add_frontend_counter(
                    FrontendCounter::BorrowReachIndexMaintenanceRows,
                    groups.len(),
                );
                affected.extend(groups);
            }
        } else {
            for (&base, groups) in &self.by_base {
                increment_frontend_counter(FrontendCounter::BorrowReachIndexMaintenanceRows);
                if replacement(base).is_some() {
                    add_frontend_counter(
                        FrontendCounter::BorrowReachIndexMaintenanceRows,
                        groups.len(),
                    );
                    affected.extend(groups);
                }
            }
        }
        // Remove in the original coordinates before merging any colliding destinations.
        let mut moved = Vec::new();
        for (holder, key) in affected {
            moved.extend(self.take_group(table, holder, key));
        }
        for mut edge in moved {
            edge.holder = rename(edge.holder, table);
            edge.held = rename(edge.held, table);
            edge.single &= if edge.key.is_family() {
                table.singular(edge.holder)
            } else {
                edge.held == AllocId::EMPTY || table.singular(edge.held)
            };
            self.insert(table, edge, true);
        }
    }
}

impl AllocationLayer {
    pub(super) fn add_edge(&mut self, edge: Edge) {
        self.insert_edge(edge, true);
    }

    pub(super) fn insert_edge(&mut self, edge: Edge, distinct_occurrence: bool) {
        self.edges
            .insert(&self.table.borrow(), edge, distinct_occurrence);
    }

    /// Whether `descendant` is `ancestor` or a lazy descendant still held through every step.
    pub(super) fn covers(
        &self,
        table: &AllocTable,
        ancestor: AllocId,
        descendant: AllocId,
    ) -> bool {
        self.covers_through(table, ancestor, descendant, false)
    }

    fn covers_through(
        &self,
        table: &AllocTable,
        ancestor: AllocId,
        descendant: AllocId,
        writable_only: bool,
    ) -> bool {
        self.any_covered_ancestor(table, descendant, writable_only, |id| id == ancestor)
    }

    fn any_covered_ancestor(
        &self,
        table: &AllocTable,
        descendant: AllocId,
        writable_only: bool,
        mut matches: impl FnMut(AllocId) -> bool,
    ) -> bool {
        let mut current = descendant;
        loop {
            if matches(current) {
                return true;
            }
            let Some(parent) = self.covered_parent(table, current, writable_only, false) else {
                return false;
            };
            current = parent;
        }
    }

    fn covered_parent(
        &self,
        table: &AllocTable,
        id: AllocId,
        writable_only: bool,
        count_incidence: bool,
    ) -> Option<AllocId> {
        if count_incidence {
            increment_frontend_counter(FrontendCounter::BorrowOperandReachRows);
        }
        let (parent, key) = table.parent(id)?;
        if writable_only && key == FieldKey::MapKey {
            return None;
        }
        let group = self.edges.group(parent, key);
        (group.is_empty()
            || group
                .binary_search_by_key(&id, |edge| {
                    if count_incidence {
                        increment_frontend_counter(FrontendCounter::BorrowOperandReachRows);
                    }
                    edge.held
                })
                .is_ok_and(|index| !writable_only || group[index].writable))
        .then_some(parent)
    }

    pub(super) fn edit_detachment(
        facts: &mut BTreeSet<(u32, AllocId)>,
        by_base: &mut BTreeSet<(AllocBase, u32, AllocId)>,
        table: &AllocTable,
        key: (u32, AllocId),
        insert: bool,
    ) {
        let (owner, holder) = key;
        if insert {
            facts.insert(key);
        } else {
            facts.remove(&key);
        }
        if holder != AllocId::EMPTY {
            let incidence = (table.base(holder), owner, holder);
            if insert {
                by_base.insert(incidence);
            } else {
                by_base.remove(&incidence);
            }
        }
    }

    pub(super) fn clear_detachments(&mut self, owner: usize) {
        let table = self.table.borrow();
        let owner = owner as u32;
        while let Some(&key) = self
            .detached
            .range((owner, AllocId::MIN)..=(owner, AllocId::MAX))
            .next()
        {
            Self::edit_detachment(
                &mut self.detached,
                &mut self.detached_by_base,
                &table,
                key,
                false,
            );
        }
    }

    pub(super) fn retain_detachment_owners(&mut self, keep: impl Fn(u32) -> bool) {
        let removed: Vec<_> = self
            .detached
            .iter()
            .copied()
            .filter(|&(owner, _)| !keep(owner))
            .collect();
        let table = self.table.borrow();
        for key in removed {
            Self::edit_detachment(
                &mut self.detached,
                &mut self.detached_by_base,
                &table,
                key,
                false,
            );
        }
    }
}

impl BorrowState {
    // The call index adds paths to argument targets without enumerating the state's interner.
    pub(in super::super::super) fn visit_operand_path(
        &self,
        mut id: AllocId,
        mut add: impl FnMut(AllocId, AllocId) -> bool,
    ) {
        let table = self.layer.table.borrow();
        loop {
            increment_frontend_counter(FrontendCounter::BorrowOperandReachRows);
            let Some((parent, _)) = table.parent(id) else {
                break;
            };
            if !add(parent, id) {
                break;
            }
            id = parent;
        }
    }

    pub(in super::super::super) fn operand_lazy_child(&self, child: AllocId) -> bool {
        self.layer
            .covered_parent(&self.layer.table.borrow(), child, false, true)
            .is_some()
    }

    /// Visit each value held here, and whether it is part of a larger one held elsewhere.
    ///
    /// A part is complete only when its own whole leads to it. Finding the whole elsewhere isn't
    /// enough, because the two can belong to different control-flow paths.
    fn visit_held_parts(
        &self,
        table: &AllocTable,
        ids: &[AllocId],
        mut visit: impl FnMut(AllocId, bool) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        for &id in ids {
            visit(id, table.whole(id) != id)?;
        }
        let mut seen: FxHashSet<_> = ids.iter().copied().collect();
        let mut pending = ids.to_vec();
        while let Some(holder) = pending.pop() {
            self.visit_forward_links(holder, false, false, |next, explicit| {
                if explicit {
                    let whole = table.whole(next);
                    visit(next, whole != next && whole != table.whole(holder))?;
                } else if self
                    .layer
                    .covered_parent(table, next, false, false)
                    .is_none()
                {
                    return ControlFlow::Continue(());
                }
                if seen.insert(next) {
                    pending.push(next);
                }
                ControlFlow::Continue(())
            })?;
        }
        ControlFlow::Continue(())
    }

    /// Whether something outside these values can still hold part of their storage. That is so
    /// for a part without its whole, and for a call result with no proof of where it came from.
    pub(in super::super::super) fn may_belong_elsewhere(&self, ids: &[AllocId]) -> bool {
        let table = self.layer.table.borrow();
        self.visit_held_parts(&table, ids, |id, separate| {
            if separate || table.is_unproven_result(id) {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        })
        .is_break()
    }

    /// Whether every possible cell is known and holds a whole value, not a part of one.
    pub(in super::super::super) fn holds_whole_value(&self, address: &AddressSet) -> bool {
        let table = self.layer.table.borrow();
        address.may_coverage() == Coverage::Complete
            && address.cells().iter().all(|&cell| match cell {
                CellId::Slot(_) => true,
                CellId::Projected(holder, key) => table
                    .index
                    .get(&AllocKey::Child(holder, key))
                    .is_some_and(|&id| table.whole(id) == id),
            })
    }

    /// The parts that these values hold without their wholes, by whole.
    pub(in super::super::super) fn separate_parts(
        &self,
        ids: &[AllocId],
    ) -> FxHashMap<AllocId, FxHashSet<AllocId>> {
        let table = self.layer.table.borrow();
        let mut parts: FxHashMap<_, FxHashSet<_>> = FxHashMap::default();
        let _ = self.visit_held_parts(&table, ids, |id, separate| {
            if separate {
                parts.entry(table.whole(id)).or_default().insert(id);
            }
            ControlFlow::Continue(())
        });
        parts
    }

    /// The whole behind each value and, when `deep`, behind everything it is known to hold.
    pub(in super::super::super) fn visit_wholes(
        &self,
        ids: &[AllocId],
        deep: bool,
        mut visit: impl FnMut(AllocId) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        let table = self.layer.table.borrow();
        if deep {
            return self.walk_explicit_allocations(&table, ids, false, false, |table, id| {
                visit(table.whole(id))
            });
        }
        ids.iter().try_for_each(|&id| visit(table.whole(id)))
    }

    /// Whether two graphs can share storage because both hold something from one value.
    ///
    /// A path without a stored edge names a place, not the allocation found there, so two paths
    /// into one value can lead to the same storage.
    pub(in super::super::super) fn shares_whole(
        &self,
        (left, left_deep): (&[AllocId], bool),
        (right, right_deep): (&[AllocId], bool),
    ) -> bool {
        let mut wholes = FxHashSet::default();
        let _ = self.visit_wholes(left, left_deep, |whole| {
            wholes.insert(whole);
            ControlFlow::Continue(())
        });
        self.visit_wholes(right, right_deep, |whole| {
            if wholes.contains(&whole) {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        })
        .is_break()
    }

    pub(in super::super::super) fn visit_operand_reach(
        &self,
        id: AllocId,
        reverse: bool,
        mut visit: impl FnMut(AllocId) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        let table = self.layer.table.borrow();
        if reverse {
            if let Some(parent) = self.layer.covered_parent(&table, id, false, true) {
                visit(parent)?;
            }
            increment_frontend_counter(FrontendCounter::BorrowOperandReachRows);
            for holder in self.layer.edges.incoming_holders(id) {
                increment_frontend_counter(FrontendCounter::BorrowOperandReachRows);
                visit(holder)?;
            }
            ControlFlow::Continue(())
        } else {
            let mut push = |next, explicit| {
                if explicit
                    || self
                        .layer
                        .covered_parent(&table, next, false, true)
                        .is_some()
                {
                    visit(next)?;
                }
                ControlFlow::Continue(())
            };
            self.visit_forward_links(id, false, true, &mut push)?;
            for child in self.layer.edges.children_of(id, EdgeEnd::Held) {
                push(child, false)?;
            }
            ControlFlow::Continue(())
        }
    }

    fn visit_forward_links(
        &self,
        id: AllocId,
        writable_edges: bool,
        count_incidence: bool,
        mut push: impl FnMut(AllocId, bool) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        if count_incidence {
            increment_frontend_counter(FrontendCounter::BorrowOperandReachRows);
        }
        for edge in self.layer.edges.for_holder(id) {
            if count_incidence {
                increment_frontend_counter(FrontendCounter::BorrowOperandReachRows);
            }
            // Replacing a map entry cannot mutate the key's referent through the map.
            if edge.held != AllocId::EMPTY
                && (!writable_edges || edge.writable && edge.key != FieldKey::MapKey)
            {
                push(edge.held, true)?;
            }
        }
        if count_incidence {
            increment_frontend_counter(FrontendCounter::BorrowOperandReachRows);
        }
        for child in self.layer.edges.children_of(id, EdgeEnd::Holder) {
            push(child, false)?;
        }
        ControlFlow::Continue(())
    }

    fn walk_explicit_allocations(
        &self,
        table: &AllocTable,
        from: &[AllocId],
        writable_edges: bool,
        writable_paths: bool,
        mut visit: impl FnMut(&AllocTable, AllocId) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        if from.is_empty() {
            return ControlFlow::Continue(());
        }
        for &root in from {
            visit(table, root)?;
        }
        if self.layer.edges.is_empty() || !from.iter().any(|&id| self.layer.edges.has_outgoing(id))
        {
            return ControlFlow::Continue(());
        }
        // A holder can be visited through a lazy path before it is emitted as an explicit value.
        let mut seen: FxHashMap<_, _> = from.iter().map(|&id| (id, true)).collect();
        let mut pending = from.to_vec();
        while let Some(id) = pending.pop() {
            self.visit_forward_links(id, writable_edges, false, |next, explicit| {
                if !explicit
                    && self
                        .layer
                        .covered_parent(table, next, writable_paths, false)
                        .is_none()
                {
                    return ControlFlow::Continue(());
                }
                let emitted = seen.entry(next).or_insert_with(|| {
                    pending.push(next);
                    false
                });
                if explicit && !std::mem::replace(emitted, true) {
                    visit(table, next)?;
                }
                ControlFlow::Continue(())
            })?;
        }
        ControlFlow::Continue(())
    }

    pub(in super::super::super) fn detached_holders(
        &self,
        local: usize,
    ) -> impl Iterator<Item = AllocId> + '_ {
        let local = local as u32;
        self.layer
            .detached
            .range((local, AllocId::MIN)..=(local, AllocId::MAX))
            .map(|&(_, holder)| holder)
    }

    pub(in super::super::super) fn bind_detached_holders(
        &mut self,
        local: usize,
        holders: impl IntoIterator<Item = AllocId>,
    ) {
        self.layer.clear_detachments(local);
        let table = self.layer.table.borrow();
        for holder in holders {
            AllocationLayer::edit_detachment(
                &mut self.layer.detached,
                &mut self.layer.detached_by_base,
                &table,
                (local as u32, holder),
                true,
            );
        }
    }

    pub(in super::super::super) fn invalidate_detachments(&mut self) {
        self.layer.detached.clear();
        self.layer.detached_by_base.clear();
    }

    pub(in super::super::super) fn detached_from(&self, local: usize, holders: &[AllocId]) -> bool {
        !holders.is_empty()
            && holders
                .iter()
                .all(|&holder| self.layer.detached.contains(&(local as u32, holder)))
    }

    pub(super) fn graphs_overlap(&self, left: &[AllocId], right: &[AllocId]) -> bool {
        let children = self.alloc_closure(right, false);
        self.alloc_reaches_where(&self.layer.table.borrow(), left, false, |table, current| {
            right.iter().chain(&children).any(|&target| {
                self.layer.any_covered_ancestor(table, target, false, |id| {
                    table.call_family_paths_may_share(current, id)
                }) || self
                    .layer
                    .any_covered_ancestor(table, current, false, |id| {
                        table.call_family_paths_may_share(target, id)
                    })
            })
        })
    }

    pub(super) fn proves_detached(&self, (local, holder): (u32, AllocId)) -> bool {
        self.layer.detached.contains(&(local, holder))
            || !self.graphs_overlap(&[holder], &self.local_alloc_ids(local as usize).0)
    }

    pub(super) fn prepare_edge_group(
        &mut self,
        holder: AllocId,
        key: FieldKey,
        strong: bool,
        supersede_empty: bool,
    ) {
        if strong {
            self.layer
                .edges
                .remove_group(&self.layer.table, holder, key, false);
        } else if self.layer.edges.group(holder, key).is_empty() {
            let lazy = self.layer.table.borrow_mut().child(holder, key);
            self.layer.add_edge(Edge {
                holder,
                key,
                held: lazy,
                writable: true,
                single: false,
            });
        } else if supersede_empty {
            // New members supersede the empty marker, not other possible old members.
            self.layer
                .edges
                .remove_group(&self.layer.table, holder, key, true);
        }
    }

    pub(super) fn insert_alloc_edge(
        &mut self,
        holder: AllocId,
        key: FieldKey,
        value: StoredValue,
        distinct_occurrence: bool,
    ) {
        let table = self.layer.table.borrow();
        let fresh = table.singular(holder);
        let single = if key.is_family() {
            fresh
        } else {
            table.singular(value.id)
        };
        drop(table);
        // A fresh graph cannot add reachability to either side of an established
        // detachment. A construction site in a loop may already have live instances.
        if !fresh {
            self.invalidate_detachments();
        }
        self.layer.insert_edge(
            Edge {
                holder,
                key,
                held: value.id,
                writable: value.writable,
                single: single && distinct_occurrence,
            },
            distinct_occurrence,
        );
    }

    pub(in super::super::super) fn has_alloc_edges(&self) -> bool {
        !self.layer.edges.is_empty()
    }

    pub(in super::super::super) fn alloc_group_is_explicit(
        &self,
        holder: AllocId,
        key: FieldKey,
    ) -> bool {
        !self.layer.edges.group(holder, key).is_empty()
            || !self
                .layer
                .contents(CellId::Projected(holder, key))
                .is_empty()
    }

    pub(in super::super::super) fn alloc_group_proves_empty(
        &self,
        holder: AllocId,
        key: FieldKey,
    ) -> bool {
        Self::family_records_empty(
            self.layer.edges.group(holder, key),
            self.value_cell(CellId::Projected(holder, key)),
        ) && self.layer.table.borrow().is_exact_family_holder(holder)
    }

    pub(super) fn family_records_empty(edges: &[Edge], values: &[ValueAlt]) -> bool {
        let no_members = edges.iter().all(|edge| edge.held == AllocId::EMPTY);
        no_members
            && if values.is_empty() {
                !edges.is_empty()
            } else {
                values.iter().all(|value| value.kind == ValueKind::Absent)
            }
    }

    pub(in super::super::super) fn retained_edge_group(
        &self,
        holder: AllocId,
        key: FieldKey,
    ) -> &[Edge] {
        self.layer.edges.group(holder, key)
    }

    pub(in super::super::super) fn retained_family_values(
        &self,
        holder: AllocId,
        key: FieldKey,
    ) -> impl Iterator<Item = (Cow<'_, ValueAlt>, bool)> {
        let edges = self.retained_edge_group(holder, key);
        let values = self.value_cell(CellId::Projected(holder, key));
        // The keyed payload carries scalar dependencies; counted edges add
        // membership evidence when the member itself has an allocation.
        values
            .iter()
            .map(move |value| {
                let once = matches!(value.kind, ValueKind::Allocation(member)
                    if edges.binary_search_by_key(&member.id, |edge| edge.held)
                        .is_ok_and(|index| edges[index].single));
                (Cow::Borrowed(value), once)
            })
            .chain(
                edges
                    .iter()
                    .filter(move |_| values.is_empty())
                    .map(|edge| (Cow::Owned(edge.value_alternative()), edge.single)),
            )
            .filter(|(value, _)| value.kind != ValueKind::Absent)
    }

    /// Raw explicit edge groups preserve the distinction between an absent
    /// group and the empty sentinel. They never intern a lazy child.
    pub(in super::super::super) fn retained_edge_groups(
        &self,
        holder: AllocId,
    ) -> impl Iterator<Item = &[Edge]> {
        self.layer.edges.holder_groups(holder)
    }

    /// The lazy child at `key`, when something in this function has already named it.
    pub(in super::super::super) fn interned_child(
        &self,
        holder: AllocId,
        key: FieldKey,
    ) -> Option<AllocId> {
        let table = self.layer.table.borrow();
        table.index.get(&AllocKey::Child(holder, key)).copied()
    }

    /// Whether `id` has an explicit field here. A lazy child without one says nothing its holder
    /// doesn't.
    pub(in super::super::super) fn has_retained_facts(&self, id: AllocId) -> bool {
        self.layer.edges.has_outgoing(id)
            || self
                .layer
                .contents
                .range(
                    CellId::Projected(id, FieldKey::Field(0))
                        ..=CellId::Projected(id, FieldKey::MapKey),
                )
                .next()
                .is_some()
    }

    /// Visit explicit cells on the scoped graph, including cells on covered lazy paths.
    /// A cell-only lazy holder need not have an outgoing allocation edge.
    pub(in super::super::super) fn visit_reachable_cell_rows(
        &self,
        ids: &[AllocId],
        mut visit: impl FnMut(CellId, &[ValueAlt]),
    ) {
        let table = self.layer.table.borrow();
        let mut visit_base = |base, reaches: &dyn Fn(AllocId) -> bool| {
            for &cell in self.layer.cells_by_base.get(&base).into_iter().flatten() {
                if let CellId::Projected(holder, _) = cell
                    && table.base(holder) == base
                    && self
                        .layer
                        .any_covered_ancestor(&table, holder, false, reaches)
                {
                    visit(cell, self.layer.contents(cell));
                }
            }
        };
        if let [root] = *ids
            && !self.layer.edges.has_outgoing(root)
        {
            visit_base(table.base(root), &|id| id == root);
            return;
        }
        let mut reached = FxHashSet::default();
        let mut bases = FxHashSet::default();
        let _ = self.walk_explicit_allocations(&table, ids, false, false, |table, id| {
            reached.insert(id);
            bases.insert(table.base(id));
            ControlFlow::Continue(())
        });
        for base in bases {
            visit_base(base, &|id| reached.contains(&id));
        }
    }

    pub(in super::super::super) fn visit_shared_family_cells(
        &self,
        ids: &[AllocId],
        views: &[AllocId],
        key: FieldKey,
        mut visit: impl FnMut(CellId),
    ) {
        let table = self.layer.table.borrow();
        let direct = if views.is_empty() { ids } else { views };
        for &id in direct {
            self.layer.visit_sharing_candidates(&table, id, |holder| {
                if self.layer.views_may_share(&table, id, holder, false) {
                    visit(CellId::Projected(holder, key));
                }
            });
        }
    }

    /// Find retained keys through incoming edges rather than walking from the mutation once
    /// for each map. Scoped call counterparts contribute identity, not their outgoing edges.
    pub(in super::super::super) fn visit_reached_map_keys(
        &self,
        ids: &[AllocId],
        views: &[AllocId],
        deep: bool,
        writable_only: bool,
        mut visit: impl FnMut(CellId, AllocId),
    ) {
        let table = self.layer.table.borrow();
        let mut emit = |id| {
            for holder in self.layer.edges.retaining_maps(id) {
                visit(CellId::Projected(holder, FieldKey::MapKey), id);
            }
        };
        let direct = if views.is_empty() { ids } else { views };
        for &id in direct {
            self.layer.visit_sharing_candidates(&table, id, |key| {
                if self.layer.views_may_share(&table, id, key, true) {
                    emit(key);
                }
            });
        }
        if !deep {
            return;
        }

        // Lazy children indexed at the Held end may be reached even when the key's
        // incoming edge is their only retained fact. A lazy path through MapKey is
        // never writable, unlike an independent alias to its referent.
        let mut pending = ids.to_vec();
        let mut walked: FxHashSet<_> = ids.iter().copied().collect();
        let mut routed = Vec::new();
        let mut routed_seen = FxHashSet::default();
        while let Some(id) = pending.pop() {
            if !ids.contains(&id) {
                emit(id);
            }
            routed.extend(table.call_family_counterparts(id));
            while let Some(counterpart) = routed.pop() {
                if !routed_seen.insert(counterpart) {
                    continue;
                }
                emit(counterpart);
                routed.extend(
                    self.layer
                        .edges
                        .children_of(counterpart, EdgeEnd::Held)
                        .filter(|&child| {
                            self.layer
                                .covered_parent(&table, child, writable_only, false)
                                .is_some()
                        }),
                );
            }
            let mut enqueue = |child, explicit| {
                if (explicit
                    || self
                        .layer
                        .covered_parent(&table, child, writable_only, false)
                        .is_some())
                    && walked.insert(child)
                {
                    pending.push(child);
                }
                ControlFlow::Continue(())
            };
            let _ = self.visit_forward_links(id, writable_only, false, &mut enqueue);
            for child in self.layer.edges.children_of(id, EdgeEnd::Held) {
                let _ = enqueue(child, false);
            }
        }
    }

    /// Test typed reach in the given direction, without a coarse provenance precondition.
    pub(in super::super::super) fn alloc_reaches_typed(
        &self,
        ids: &[AllocId],
        target: AllocId,
        deep: bool,
        writable_only: bool,
    ) -> bool {
        if !deep {
            return ids.contains(&target);
        }
        self.alloc_reaches_where(
            &self.layer.table.borrow(),
            ids,
            writable_only,
            |table, current| {
                self.layer
                    .covers_through(table, current, target, writable_only)
            },
        )
    }

    /// Conflict queries compare backing identity at the end of a scoped walk.
    /// Following another route's outgoing edges would expose its certificate.
    pub(in super::super::super) fn alloc_may_reach_typed(
        &self,
        ids: &[AllocId],
        target: AllocId,
        deep: bool,
        writable_only: bool,
    ) -> bool {
        if ids.is_empty() {
            return false;
        }
        let table = self.layer.table.borrow();
        let routed = !table.call_routes.is_empty() && table.call_family_backing(target).is_some();
        if !deep {
            return if routed {
                ids.iter()
                    .any(|&id| table.call_family_paths_may_share(id, target))
            } else {
                ids.contains(&target)
            };
        }
        if !routed {
            return self.alloc_reaches_where(&table, ids, writable_only, |table, current| {
                self.layer
                    .covers_through(table, current, target, writable_only)
            });
        }
        self.alloc_reaches_where(&table, ids, writable_only, |table, current| {
            self.layer
                .any_covered_ancestor(table, target, writable_only, |id| {
                    table.call_family_paths_may_share(current, id)
                })
        })
    }

    pub(super) fn alloc_reaches_where(
        &self,
        table: &AllocTable,
        from: &[AllocId],
        writable_only: bool,
        matches: impl Fn(&AllocTable, AllocId) -> bool,
    ) -> bool {
        self.walk_explicit_allocations(table, from, writable_only, writable_only, |table, id| {
            if matches(table, id) {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        })
        .is_break()
    }

    /// Loans on values this call leaves where its caller can reach them, directly or inside
    /// something it built.
    pub(in super::super::super) fn caller_visible_loans(&self) -> DependencySet {
        let mut loans = DependencySet::new();
        let mut roots = FxHashSet::default();
        for (cell, alternatives) in &self.layer.contents {
            if self.is_caller_cell(*cell) {
                for alt in alternatives.iter() {
                    loans.extend(alt.deps.iter().cloned());
                    if let ValueKind::Allocation(stored) = alt.kind {
                        roots.insert(stored.id);
                    }
                }
            }
        }
        for &(holder, _) in self.layer.edges.groups.keys() {
            if holder != AllocId::EMPTY && !self.is_call_owned(holder) {
                roots.insert(holder);
            }
        }
        let roots: Vec<_> = roots.into_iter().collect();
        self.visit_reachable_cell_rows(&roots, |_, alternatives| {
            for alt in alternatives {
                loans.extend(alt.deps.iter().cloned());
            }
        });
        loans
    }

    /// An opaque result can observe a reachable child without a contract row naming that child.
    pub(in super::super::super) fn extend_possible_dependencies(
        &self,
        value: &CapturedValue,
        dependencies: &mut DependencySet,
    ) {
        dependencies.extend(
            value
                .alternatives
                .iter()
                .flat_map(|alt| alt.deps.iter().cloned()),
        );
        if value.values.is_empty() || self.layer.contents.is_empty() {
            return;
        }
        let roots: Vec<_> = value.values.iter().map(|stored| stored.id).collect();
        let children = self.alloc_readable_closure(&roots);
        let table = self.layer.table.borrow();
        for (cell, alternatives) in &self.layer.contents {
            if let CellId::Projected(holder, _) = *cell
                && roots
                    .iter()
                    .chain(&children)
                    .any(|&root| self.layer.covers(&table, root, holder))
            {
                dependencies.extend(alternatives.iter().flat_map(|alt| alt.deps.iter().cloned()));
            }
        }
    }

    /// Allocations reachable from `ids` through writable explicit edges, excluding `ids`.
    pub(in super::super::super) fn alloc_writable_closure(&self, ids: &[AllocId]) -> Vec<AllocId> {
        self.alloc_closure(ids, true)
    }

    /// Check the explicit descendants of one graph against the other's full reach.
    pub(in super::super::super) fn alloc_shared_descendant(
        &self,
        from: &[AllocId],
        from_writable: bool,
        other: &[AllocId],
        other_writable: bool,
    ) -> bool {
        let mut roots = from.len();
        self.walk_explicit_allocations(
            &self.layer.table.borrow(),
            from,
            from_writable,
            from_writable,
            |_, id| {
                if roots != 0 {
                    roots -= 1;
                } else if self.alloc_may_reach_typed(other, id, true, other_writable) {
                    return ControlFlow::Break(());
                }
                ControlFlow::Continue(())
            },
        )
        .is_break()
    }

    pub(in super::super::super) fn visit_retained_allocations(
        &self,
        ids: &[AllocId],
        mut visit: impl FnMut(AllocId),
    ) {
        let _ = self.walk_explicit_allocations(
            &self.layer.table.borrow(),
            ids,
            false,
            false,
            |_, id| {
                visit(id);
                ControlFlow::Continue(())
            },
        );
    }

    /// Allocations reachable from `ids` through explicit edges, excluding `ids`.
    pub(in super::super::super) fn alloc_readable_closure(&self, ids: &[AllocId]) -> Vec<AllocId> {
        self.alloc_closure(ids, false)
    }

    fn alloc_closure(&self, ids: &[AllocId], writable_only: bool) -> Vec<AllocId> {
        let mut seeds = ids.len();
        let mut closure = Vec::new();
        let _ = self.walk_explicit_allocations(
            &self.layer.table.borrow(),
            ids,
            writable_only,
            false,
            |_, id| {
                if seeds == 0 {
                    closure.push(id);
                } else {
                    seeds -= 1;
                }
                ControlFlow::Continue(())
            },
        );
        closure
    }
}
