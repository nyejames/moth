//! Occurrence views and pairwise sharing evidence.

#[cfg(test)]
#[path = "tests/sharing.rs"]
mod tests;

use super::super::BorrowState;
use super::super::StoredValue;
use super::AllocationLayer;
use super::graph::holder_group_range;
use super::identity::{AllocBase, AllocId, AllocTable, CellId, FieldKey, WrapperId};
use crate::compiler_frontend::instrumentation::{
    FrontendCounter, add_frontend_counter, increment_frontend_counter,
};
use rustc_hash::FxHashSet;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::ControlFlow;

fn paired_allocations(
    pairs: &BTreeSet<(AllocId, AllocId)>,
    first: AllocId,
) -> impl Iterator<Item = AllocId> + '_ {
    pairs
        .range((first, AllocId::MIN)..=(first, AllocId::MAX))
        .map(|&(_, second)| second)
}

#[derive(Debug, Default)]
pub(super) struct SharingPairs {
    pub(super) rows: Vec<(AllocId, AllocId, bool)>,
    pub(super) positive_by_right: BTreeSet<(AllocId, AllocId)>,
}

impl Clone for SharingPairs {
    fn clone(&self) -> Self {
        add_frontend_counter(
            FrontendCounter::BorrowReachIndexMaintenanceRows,
            self.positive_by_right.len(),
        );
        Self {
            rows: self.rows.clone(),
            positive_by_right: self.positive_by_right.clone(),
        }
    }
}

impl PartialEq for SharingPairs {
    fn eq(&self, other: &Self) -> bool {
        self.rows == other.rows
    }
}

impl Eq for SharingPairs {}

impl SharingPairs {
    pub(super) fn iter(&self) -> impl Iterator<Item = &(AllocId, AllocId, bool)> {
        self.rows.iter()
    }

    fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    #[cfg(feature = "benchmark_counters")]
    pub(super) fn stored_row_count(&self) -> usize {
        self.rows.len() + self.positive_by_right.len()
    }

    fn search(&self, pair: (AllocId, AllocId)) -> Result<usize, usize> {
        self.rows.binary_search_by_key(&pair, |&(a, b, _)| (a, b))
    }

    fn get(&self, left: AllocId, right: AllocId) -> Option<bool> {
        self.search(ordered_pair(left, right))
            .ok()
            .map(|index| self.rows[index].2)
    }

    fn nontrivial_positive(left: AllocId, right: AllocId, positive: bool) -> bool {
        positive && left != right
    }

    pub(super) fn union(&mut self, left: AllocId, right: AllocId, may_share: bool) {
        let (left, right) = ordered_pair(left, right);
        match self.search((left, right)) {
            Ok(index) => self.rows[index].2 |= may_share,
            Err(index) => self.rows.insert(index, (left, right, may_share)),
        }
        if Self::nontrivial_positive(left, right, may_share) {
            increment_frontend_counter(FrontendCounter::BorrowReachIndexMaintenanceRows);
            self.positive_by_right.insert((right, left));
        }
    }

    fn remove(&mut self, left: AllocId, right: AllocId) -> bool {
        let index = self.search((left, right)).expect("indexed sharing pair");
        self.positive_by_right.remove(&(right, left));
        self.rows.remove(index).2
    }

    pub(super) fn retain(&mut self, keep: impl FnMut(&(AllocId, AllocId, bool)) -> bool) {
        self.rows.retain(keep);
        add_frontend_counter(
            FrontendCounter::BorrowReachIndexMaintenanceRows,
            self.positive_by_right.len() + self.rows.len(),
        );
        self.positive_by_right.clear();
        self.positive_by_right
            .extend(self.rows.iter().filter_map(|&(left, right, positive)| {
                Self::nontrivial_positive(left, right, positive).then_some((right, left))
            }));
    }

    fn visit_incidence(
        &self,
        id: AllocId,
        mut each: impl FnMut((AllocId, AllocId)) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        increment_frontend_counter(FrontendCounter::BorrowOperandSharingRows);
        let start = self.rows.partition_point(|&(left, _, _)| {
            increment_frontend_counter(FrontendCounter::BorrowOperandSharingRows);
            left < id
        });
        for &(left, right, positive) in self.rows[start..]
            .iter()
            .take_while(|&&(left, _, _)| left == id)
        {
            increment_frontend_counter(FrontendCounter::BorrowOperandSharingRows);
            if Self::nontrivial_positive(left, right, positive) {
                each((left, right))?;
            }
        }
        for left in paired_allocations(&self.positive_by_right, id) {
            increment_frontend_counter(FrontendCounter::BorrowOperandSharingRows);
            each((left, id))?;
        }
        ControlFlow::Continue(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum SharingRow {
    Member(AllocId, AllocId),
    Projection(AllocId, FieldKey, AllocId),
    Binding(WrapperId, AllocId),
    Pair(AllocId, AllocId),
}

impl SharingRow {
    fn map_ids(self, mut map: impl FnMut(AllocId) -> AllocId) -> Self {
        match self {
            Self::Member(a, b) => Self::Member(map(a), map(b)),
            Self::Projection(a, key, b) => Self::Projection(map(a), key, map(b)),
            Self::Binding(owner, id) => Self::Binding(owner, map(id)),
            Self::Pair(a, b) => {
                let (a, b) = ordered_pair(map(a), map(b));
                Self::Pair(a, b)
            }
        }
    }
}

/// A view names an occurrence, not a new allocation. Its members give ordinary provenance,
/// while a projection can name a new occurrence even when both paths have the same members.
#[derive(Debug, Clone, Default)]
pub(super) struct SharingLayer {
    pub(super) members: BTreeSet<(AllocId, AllocId)>,
    pub(super) member_views: BTreeSet<(AllocId, AllocId)>,
    pub(super) projections: BTreeMap<(AllocId, FieldKey), BTreeSet<AllocId>>,
    pub(super) bindings: Vec<(WrapperId, AllocId)>,
    pub(super) pairs: SharingPairs,
    pub(super) by_base: BTreeMap<AllocBase, BTreeSet<SharingRow>>,
}

impl PartialEq for SharingLayer {
    fn eq(&self, other: &Self) -> bool {
        self.members == other.members
            && self.projections == other.projections
            && self.bindings == other.bindings
            && self.pairs == other.pairs
    }
}

impl Eq for SharingLayer {}

impl SharingLayer {
    fn index_row(
        by_base: &mut BTreeMap<AllocBase, BTreeSet<SharingRow>>,
        table: &AllocTable,
        row: SharingRow,
        insert: bool,
    ) {
        row.map_ids(|id| {
            if id != AllocId::EMPTY {
                let base = table.base(id);
                if insert {
                    by_base.entry(base).or_default().insert(row);
                } else if let Some(rows) = by_base.get_mut(&base) {
                    rows.remove(&row);
                    if rows.is_empty() {
                        by_base.remove(&base);
                    }
                }
            }
            id
        });
    }

    pub(super) fn edit_row(
        &mut self,
        table: &AllocTable,
        row: SharingRow,
        share: bool,
        insert: bool,
    ) -> bool {
        Self::index_row(&mut self.by_base, table, row, insert);
        match (row, insert) {
            (SharingRow::Member(view, id), true) => self.insert_member(view, id),
            (SharingRow::Member(view, id), false) => {
                self.members.remove(&(view, id));
                self.member_views.remove(&(id, view));
            }
            (SharingRow::Projection(holder, key, held), true) => {
                return self
                    .projections
                    .entry((holder, key))
                    .or_default()
                    .insert(held);
            }
            (SharingRow::Projection(holder, key, held), false) => {
                let group = self
                    .projections
                    .get_mut(&(holder, key))
                    .expect("indexed projection");
                group.remove(&held);
                if group.is_empty() {
                    self.projections.remove(&(holder, key));
                }
            }
            (SharingRow::Binding(owner, view), true) => {
                insert_fact(&mut self.bindings, (owner, view))
            }
            (SharingRow::Binding(owner, view), false) => {
                let index = self
                    .bindings
                    .binary_search(&(owner, view))
                    .expect("indexed view binding");
                self.bindings.remove(index);
            }
            (SharingRow::Pair(a, b), true) => self.pairs.union(a, b, share),
            (SharingRow::Pair(a, b), false) => return self.pairs.remove(a, b),
        }
        false
    }

    fn clear_projection(&mut self, table: &AllocTable, view: AllocId, key: FieldKey) {
        if let Some(removed) = self.projections.remove(&(view, key)) {
            add_frontend_counter(
                FrontendCounter::BorrowPublisherGroupRowsInspected,
                removed.len(),
            );
            for held in removed {
                Self::index_row(
                    &mut self.by_base,
                    table,
                    SharingRow::Projection(view, key, held),
                    false,
                );
            }
        }
    }

    pub(super) fn retain_binding_owners(
        &mut self,
        table: &AllocTable,
        keep: impl Fn(WrapperId) -> bool,
    ) {
        self.bindings.retain(|&(slot, view)| {
            let keep = keep(slot);
            if !keep {
                Self::index_row(
                    &mut self.by_base,
                    table,
                    SharingRow::Binding(slot, view),
                    false,
                );
            }
            keep
        });
    }

    pub(super) fn retain_live_views(&mut self, table: &AllocTable, live: &FxHashSet<AllocId>) {
        self.members.retain(|&(view, _)| live.contains(&view));
        self.member_views.retain(|&(_, view)| live.contains(&view));
        self.projections
            .retain(|&(holder, _), _| live.contains(&holder));
        self.pairs
            .retain(|&(a, b, _)| live.contains(&a) && live.contains(&b));
        self.rebuild_bases(table);
    }

    pub(super) fn rebuild_bases(&mut self, table: &AllocTable) {
        self.by_base = self.rebuild_incidence(table);
    }

    pub(super) fn rebuild_incidence(
        &self,
        table: &AllocTable,
    ) -> BTreeMap<AllocBase, BTreeSet<SharingRow>> {
        let mut by_base = BTreeMap::new();
        let rows = self
            .members
            .iter()
            .map(|&(a, b)| SharingRow::Member(a, b))
            .chain(self.projections.iter().flat_map(|(&(a, key), children)| {
                children
                    .iter()
                    .map(move |&b| SharingRow::Projection(a, key, b))
            }))
            .chain(
                self.bindings
                    .iter()
                    .map(|&(slot, view)| SharingRow::Binding(slot, view)),
            )
            .chain(self.pairs.iter().map(|&(a, b, _)| SharingRow::Pair(a, b)));
        for row in rows {
            Self::index_row(&mut by_base, table, row, true);
        }
        by_base
    }

    pub(super) fn rebase(
        &mut self,
        table: &mut AllocTable,
        only: Option<AllocBase>,
        affected: impl Fn(AllocBase) -> bool,
        rename: impl Fn(AllocId, &mut AllocTable) -> AllocId,
    ) {
        let rows: BTreeSet<_> = if let Some(base) = only {
            self.by_base
                .get(&base)
                .into_iter()
                .flatten()
                .copied()
                .collect()
        } else {
            self.by_base
                .iter()
                .filter(|(base, _)| affected(**base))
                .flat_map(|(_, rows)| rows.iter().copied())
                .collect()
        };
        let moved: Vec<_> = rows
            .into_iter()
            .map(|row| {
                increment_frontend_counter(FrontendCounter::BorrowRetirementAllocationRows);
                let shares = self.edit_row(table, row, false, false);
                (row, shares)
            })
            .collect();
        for (row, shares) in moved {
            let row = row.map_ids(|id| rename(id, table));
            self.edit_row(table, row, shares, true);
        }
    }

    pub(super) fn members(&self, view: AllocId) -> impl Iterator<Item = AllocId> + '_ {
        paired_allocations(&self.members, view)
    }

    pub(super) fn insert_member(&mut self, view: AllocId, id: AllocId) {
        if self.members.insert((view, id)) {
            self.member_views.insert((id, view));
        }
    }

    fn views_for(&self, id: AllocId) -> impl Iterator<Item = AllocId> + '_ {
        paired_allocations(&self.member_views, id)
    }

    pub(super) fn projections(
        &self,
        view: AllocId,
        key: FieldKey,
    ) -> impl Iterator<Item = AllocId> + '_ {
        self.projections
            .get(&(view, key))
            .into_iter()
            .flatten()
            .copied()
    }

    pub(super) fn projected_by(
        &self,
        view: AllocId,
    ) -> impl Iterator<Item = (FieldKey, AllocId)> + '_ {
        self.projections
            .range(holder_group_range(view))
            .flat_map(|(&(_, key), children)| children.iter().map(move |&child| (key, child)))
    }

    pub(super) fn bindings(&self, local: WrapperId) -> impl Iterator<Item = AllocId> + '_ {
        let start = self.bindings.partition_point(|(key, _)| *key < local);
        self.bindings[start..]
            .iter()
            .take_while(move |(key, _)| *key == local)
            .map(|(_, view)| *view)
    }

    pub(super) fn clear_bindings(&mut self, table: &AllocTable, local: WrapperId) {
        let range = slot_group(&self.bindings, local, |&(owner, _)| owner);
        if !range.is_empty() {
            for &(_, view) in &self.bindings[range.clone()] {
                Self::index_row(
                    &mut self.by_base,
                    table,
                    SharingRow::Binding(local, view),
                    false,
                );
            }
            drop(self.bindings.drain(range));
        }
    }

    pub(super) fn possible_pair(&self, left: AllocId, right: AllocId) -> Option<bool> {
        self.pairs.get(left, right)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.members.is_empty()
            && self.projections.is_empty()
            && self.bindings.is_empty()
            && self.pairs.is_empty()
    }
}

pub(super) fn ordered_pair(left: AllocId, right: AllocId) -> (AllocId, AllocId) {
    (left.min(right), left.max(right))
}

fn insert_fact<T: Ord>(facts: &mut Vec<T>, fact: T) {
    if let Err(index) = facts.binary_search(&fact) {
        facts.insert(index, fact);
    }
}

fn slot_group<T>(
    rows: &[T],
    slot: WrapperId,
    owner: impl Fn(&T) -> WrapperId,
) -> std::ops::Range<usize> {
    let start = rows.partition_point(|row| owner(row) < slot);
    let count = rows[start..]
        .iter()
        .take_while(|row| owner(row) == slot)
        .count();
    start..start + count
}

impl AllocationLayer {
    pub(super) fn project_views(
        &self,
        table: &mut AllocTable,
        ids: &[AllocId],
        views: &[AllocId],
        key: FieldKey,
    ) -> Vec<AllocId> {
        let roots = if views.is_empty() { ids } else { views };
        if !roots
            .iter()
            .any(|&root| self.sharing.projections(root, key).next().is_some())
        {
            return Vec::new();
        }
        let mut result = Vec::new();
        for &root in roots {
            let count = result.len();
            result.extend(self.sharing.projections(root, key));
            if count == result.len() {
                self.project_members(table, root, key, &mut result);
            }
        }
        result.sort_unstable();
        result.dedup();
        result
    }

    pub(super) fn project_members(
        &self,
        table: &mut AllocTable,
        view: AllocId,
        key: FieldKey,
        ids: &mut Vec<AllocId>,
    ) {
        self.members_or_self(view)
            .for_each(|holder| self.project_alloc(table, holder, key, ids));
    }

    fn project_alloc(
        &self,
        table: &mut AllocTable,
        holder: AllocId,
        key: FieldKey,
        ids: &mut Vec<AllocId>,
    ) {
        let group = self.edges.group(holder, key);
        if group.is_empty() {
            ids.push(table.child(holder, key));
        } else {
            ids.extend(
                group
                    .iter()
                    .filter_map(|edge| (edge.held != AllocId::EMPTY).then_some(edge.held)),
            );
        }
    }

    pub(super) fn members_or_self(&self, view: AllocId) -> impl Iterator<Item = AllocId> + '_ {
        let mut members = self.sharing.members(view).peekable();
        let untracked = members.peek().is_none();
        std::iter::once(view)
            .filter(move |_| untracked)
            .chain(members)
    }

    pub(super) fn visit_sharing_candidates(
        &self,
        table: &AllocTable,
        id: AllocId,
        mut visit: impl FnMut(AllocId),
    ) {
        visit(id);
        let _ = self.sharing.pairs.visit_incidence(id, |(left, right)| {
            visit(if left == id { right } else { left });
            ControlFlow::Continue(())
        });
        for member in self.members_or_self(id) {
            for member in std::iter::once(member).chain(table.call_family_counterparts(member)) {
                visit(member);
                self.sharing.views_for(member).for_each(&mut visit);
            }
        }
    }

    pub(super) fn views_may_share(
        &self,
        table: &AllocTable,
        left: AllocId,
        right: AllocId,
        include_call_backing: bool,
    ) -> bool {
        if left == right {
            return true;
        }
        // Different alternatives of one support are different worlds of the
        // same call. Prior occurrences may have come from different executions.
        let (left_base, right_base) = (table.base(left), table.base(right));
        if let (AllocBase::CallRowView(a, _, sa, _), AllocBase::CallRowView(b, _, sb, _)) =
            (left_base, right_base)
            && a == b
            && sa == sb
            && left_base != right_base
        {
            return false;
        }
        if let Some(share) = self.sharing.possible_pair(left, right)
            && (include_call_backing
                || (table.call_family_backing(left).is_none()
                    && table.call_family_backing(right).is_none()))
        {
            return share;
        }
        let compare_backing = include_call_backing && !table.call_routes.is_empty();
        self.members_or_self(left).any(|a| {
            self.members_or_self(right)
                .any(|b| a == b || compare_backing && table.call_family_paths_may_share(a, b))
        })
    }
}

impl BorrowState {
    /// Enumerate the stored occurrences, independently of the cell's physical payload.
    pub(in super::super::super) fn boundary_cell_value_views(
        &self,
        cell: CellId,
    ) -> impl Iterator<Item = AllocId> + '_ {
        let (slot, projected) = match cell {
            CellId::Slot(slot) => (Some(slot), None),
            CellId::Projected(holder, key) => (None, Some((holder, key))),
        };
        slot.into_iter()
            .flat_map(move |slot| self.layer.sharing.bindings(slot))
            .chain(
                projected
                    .into_iter()
                    .flat_map(move |(holder, key)| self.layer.sharing.projections(holder, key)),
            )
    }

    /// Source spelling needs membership, not possible sharing or a common backing.
    pub(in super::super::super) fn view_contains_allocation(
        &self,
        view: AllocId,
        allocation: AllocId,
    ) -> bool {
        let sharing = &self.layer.sharing;
        sharing.members.contains(&(view, allocation))
            || view == allocation && sharing.members(view).next().is_none()
    }

    pub(in super::super::super) fn entry_view_source(&self, view: AllocId) -> Option<u32> {
        if view == AllocId::EMPTY {
            return None;
        }
        let table = self.layer.table.borrow();
        match table.base(view) {
            AllocBase::EntryView(source) if table.parent(view).is_none() => Some(source),
            _ => None,
        }
    }

    pub(in super::super::super) fn add_view_member(&mut self, view: AllocId, id: AllocId) {
        self.layer.sharing.edit_row(
            &self.layer.table.borrow(),
            SharingRow::Member(view, id),
            false,
            true,
        );
    }

    pub(in super::super::super) fn link_view(
        &mut self,
        holder: AllocId,
        key: FieldKey,
        held: AllocId,
    ) {
        increment_frontend_counter(FrontendCounter::BorrowPublisherGroupRowsInspected);
        if self.layer.sharing.edit_row(
            &self.layer.table.borrow(),
            SharingRow::Projection(holder, key, held),
            false,
            true,
        ) {
            increment_frontend_counter(FrontendCounter::BorrowPublisherGroupRowsMoved);
        }
    }

    pub(super) fn bind_slot_views(&mut self, local: WrapperId, views: &[AllocId]) {
        let table = self.layer.table.borrow();
        self.layer.sharing.clear_bindings(&table, local);
        for &view in views {
            self.layer
                .sharing
                .edit_row(&table, SharingRow::Binding(local, view), false, true);
        }
    }

    pub(in super::super::super) fn alloc_paths_may_share(
        &self,
        left: &[AllocId],
        left_views: &[AllocId],
        right: &[AllocId],
        right_views: &[AllocId],
    ) -> bool {
        self.alloc_paths_overlap(left, left_views, right, right_views, true)
    }

    /// Reading a scoped family follows its own graph, not the backing family
    /// used to prove that two independently published routes may overlap.
    pub(in super::super::super) fn alloc_paths_share_view(
        &self,
        left: &[AllocId],
        left_views: &[AllocId],
        right: &[AllocId],
        right_views: &[AllocId],
    ) -> bool {
        self.alloc_paths_overlap(left, left_views, right, right_views, false)
    }

    fn alloc_paths_overlap(
        &self,
        left: &[AllocId],
        left_views: &[AllocId],
        right: &[AllocId],
        right_views: &[AllocId],
        include_call_backing: bool,
    ) -> bool {
        let left = if left_views.is_empty() {
            left
        } else {
            left_views
        };
        let right = if right_views.is_empty() {
            right
        } else {
            right_views
        };
        let table = self.layer.table.borrow();
        left.iter().any(|&a| {
            right.iter().any(|&b| {
                self.layer
                    .views_may_share(&table, a, b, include_call_backing)
            })
        })
    }

    /// Lazy children distinguish paths, not allocations supplied behind the
    /// holder. Two routes under one holder can reach the same nested storage
    /// even when each route resolved to a different interned child.
    pub(in super::super::super) fn lazy_sibling_holders_may_share(
        &self,
        left: AllocId,
        right: AllocId,
    ) -> bool {
        let table = self.layer.table.borrow();
        let lazy_root = |id| {
            let (mut parent, _) = table.parent(id)?;
            while let Some((next, _)) = table.parent(parent) {
                parent = next;
            }
            Some(parent)
        };
        lazy_root(left).is_some_and(|left| lazy_root(right) == Some(left))
    }

    pub(in super::super::super) fn visit_sharing_incidence(
        &self,
        id: AllocId,
        mut each: impl FnMut((AllocId, AllocId)) -> std::ops::ControlFlow<()>,
    ) -> std::ops::ControlFlow<()> {
        each((id, id))?;
        self.visit_call_family_incidence(id, &mut each)?;
        increment_frontend_counter(FrontendCounter::BorrowOperandSharingRows);
        for member in self.layer.sharing.members(id) {
            increment_frontend_counter(FrontendCounter::BorrowOperandSharingRows);
            each((member, member))?;
            self.visit_call_family_incidence(member, &mut each)?;
        }
        self.layer.sharing.pairs.visit_incidence(id, each)
    }

    pub(super) fn store_view_projections(
        &mut self,
        holders: &[AllocId],
        key: FieldKey,
        values: &[StoredValue],
        views: &[AllocId],
        strong: bool,
        constructing: bool,
    ) {
        if self.layer.sharing.is_empty() && views.is_empty() {
            return;
        }
        let sources = &self.layer.sharing;
        let mut affected: Vec<_> = holders
            .iter()
            .flat_map(|&holder| {
                sources.views_for(holder).inspect(|_| {
                    increment_frontend_counter(FrontendCounter::BorrowPublisherGroupRowsInspected);
                })
            })
            .collect();
        affected.extend_from_slice(holders);
        affected.sort_unstable();
        affected.dedup();
        for view in affected {
            let existing = self.layer.sharing.projections(view, key).next().is_some();
            if !existing && views.is_empty() {
                continue;
            }
            let exact = strong
                && self
                    .layer
                    .members_or_self(view)
                    .all(|id| holders.contains(&id));
            if exact {
                self.layer
                    .sharing
                    .clear_projection(&self.layer.table.borrow(), view, key);
            } else if !existing {
                let mut previous = Vec::new();
                if constructing {
                    previous.extend(
                        self.layer
                            .members_or_self(view)
                            .flat_map(|holder| self.layer.edges.present_children(holder, key)),
                    );
                } else {
                    self.layer.project_members(
                        &mut self.layer.table.borrow_mut(),
                        view,
                        key,
                        &mut previous,
                    );
                }
                for id in previous {
                    self.link_view(view, key, id);
                }
            }
            if views.is_empty() {
                for value in values {
                    self.link_view(view, key, value.id);
                }
            } else {
                for &held in views {
                    self.link_view(view, key, held);
                }
            }
        }
    }
}
