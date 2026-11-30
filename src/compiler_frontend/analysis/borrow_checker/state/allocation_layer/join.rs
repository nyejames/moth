//! Predecessor joins for sparse allocation and held-operand state.

#[cfg(test)]
#[path = "tests/join.rs"]
mod tests;

use super::super::{
    BorrowState, Coverage, HeldOperandRow, ValueAlternatives, ViewedValue, compact_alternatives,
    merge_alternatives,
};
use super::bindings::{BindingRow, OWN_SLOT};
use super::graph::Edge;
use super::identity::{CellId, WrapperAge, WrapperId, is_call_view_base};
use super::publication::{Observation, capture_occurrences, normalize_observation};
use super::sharing::SharingLayer;
use super::{AllocationLayer, BindingAlternative, BindingCuts};
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::overlap::AccessFootprint;
use std::collections::BTreeSet;

impl AllocationLayer {
    fn join_observations(
        &mut self,
        other: &Self,
        mut merge: impl FnMut(&mut Observation, &Observation) -> bool,
    ) -> bool {
        let table = self.table.borrow();
        let mut removed = Vec::new();
        let mut changed = false;
        let by_base = &mut self.observations_by_base;
        self.observations.retain(|&local, row| {
            let Some(incoming) = other.observation(local) else {
                Self::index_observation(&table, by_base, row, false);
                removed.push(local);
                return false;
            };
            if row != incoming {
                Self::index_observation(&table, by_base, row, false);
                changed |= merge(row, incoming);
                Self::index_observation(&table, by_base, row, true);
            }
            true
        });
        drop(table);
        changed |= !removed.is_empty();
        for local in removed {
            self.remove_observation_routes(local);
        }
        changed
    }
    #[inline(never)]
    fn join_authored_observations(&mut self, other: &Self) -> bool {
        let mine = &mut self
            .extras
            .authored_mut()
            .expect("authored replay")
            .observations;
        let theirs = &other.extras.authored().expect("same replay").observations;
        if mine.is_empty() && theirs.is_empty() {
            return self.join_observations(other, merge_observation);
        }
        let table = self.table.borrow();
        let by_base = &mut self.observations_by_base;
        let mut removed = Vec::new();
        let mut changed = false;
        self.observations.retain(|&local, row| {
            let left = mine.get(&local).map_or(&[][..], Vec::as_slice);
            let Some(incoming) = other.observation(local) else {
                Self::index_observation(&table, by_base, row, false);
                Self::index_observation_occurrences(&table, by_base, local, left, false);
                mine.remove(&local);
                removed.push(local);
                return false;
            };
            let right = theirs.get(&local).map_or(&[][..], Vec::as_slice);
            if row != incoming || left != right {
                Self::index_observation(&table, by_base, row, false);
                Self::index_observation_occurrences(&table, by_base, local, left, false);
                if left != right {
                    let mut merged: Vec<_> =
                        capture_occurrences(&row.values, &row.alternatives, left)
                            .chain(capture_occurrences(
                                &incoming.values,
                                &incoming.alternatives,
                                right,
                            ))
                            .collect();
                    merged.sort_unstable();
                    merged.dedup();
                    changed |= merged != left;
                    mine.insert(local, merged);
                }
                if row != incoming {
                    changed |= merge_observation(row, incoming);
                }
                Self::index_observation(&table, by_base, row, true);
                if let Some(rows) = mine.get(&local) {
                    Self::index_observation_occurrences(&table, by_base, local, rows, true);
                }
            }
            true
        });
        drop(table);
        changed |= !removed.is_empty();
        for local in removed {
            self.remove_observation_routes(local);
        }
        changed
    }
}

fn merge_observation(entry: &mut Observation, incoming: &Observation) -> bool {
    let old = entry.clone();
    let had_views = !entry.views.is_empty();
    if !had_views && !incoming.views.is_empty() {
        entry
            .views
            .extend(entry.values.iter().map(|value| value.id));
    }
    if had_views && incoming.views.is_empty() {
        entry
            .views
            .extend(incoming.values.iter().map(|value| value.id));
    }
    if !entry.alternatives.is_empty() || !incoming.alternatives.is_empty() {
        if entry.alternatives.is_empty() {
            entry.alternatives = compact_alternatives(entry.values.iter().copied());
        }
        if incoming.alternatives.is_empty() {
            merge_alternatives(
                &mut entry.alternatives,
                compact_alternatives(incoming.values.iter().copied()),
            );
        } else {
            merge_alternatives(
                &mut entry.alternatives,
                incoming.alternatives.iter().cloned(),
            );
        }
    }
    entry.views.extend_from_slice(&incoming.views);
    entry.values.extend_from_slice(&incoming.values);
    entry.readonly |= incoming.readonly;
    normalize_observation(entry);
    *entry != old
}

impl AccessFootprint {
    pub(super) fn join_capture(&mut self, incoming: &Self) {
        debug_assert_eq!(self.usage, incoming.usage);
        self.address.join_capture(&incoming.address);
        for &cell in incoming.traversal.as_slice() {
            self.traversal.insert(cell);
        }
        if incoming.traversal_coverage == Coverage::Partial {
            self.traversal_coverage = Coverage::Partial;
        }
        match (&mut self.content, &incoming.content) {
            (Some(content), Some(incoming)) => content.join_capture(incoming),
            (None, Some(incoming)) => self.content = Some(incoming.clone()),
            _ => {}
        }
    }
}

impl HeldOperandRow {
    fn join(&mut self, incoming: &Self) {
        self.on_all_paths &= incoming.on_all_paths;
        self.has_wrapper_on_all_paths &= incoming.has_wrapper_on_all_paths;
        for &wrapper in incoming.wrappers.as_slice() {
            self.wrappers.insert(wrapper);
        }
        self.refresh_presentation();
        if self.operand.actor != incoming.operand.actor {
            self.operand.actor = None;
        }
        self.operand.issue = self
            .operand
            .issue
            .into_iter()
            .chain(incoming.operand.issue)
            .min();
        self.operand.start_order = self.operand.start_order.min(incoming.operand.start_order);
        match (&mut self.operand.access, &incoming.operand.access) {
            (Some(access), Some(incoming)) => access.join_capture(incoming),
            (None, Some(incoming)) => self.operand.access = Some(incoming.clone()),
            _ => {}
        }
    }
}

impl BorrowState {
    /// Join sparse facts from the pre-join inputs, then publish the merged local facts.
    pub(in super::super::super) fn join_in_place(&mut self, other: &Self) -> bool {
        let held_changed = (self.has_held_call_operands() || other.has_held_call_operands())
            && self.join_held_operands(other);
        let mut changed = self.join_layer(other);
        if let Some(resets) = self.layer.extras.family_resets_mut() {
            let old_len = resets.len();
            resets.retain(|&(holder, key)| other.family_was_reset(holder, key));
            changed |= resets.len() != old_len;
        }
        let wrappers = self.merged_wrappers(other);
        let locals_changed = self.join_local_facts(other);
        let routing_changed = locals_changed || wrappers.is_some();
        if let Some(wrappers) = wrappers {
            self.layer.replace_wrappers(wrappers);
        }
        if routing_changed && !self.layer.observations.is_empty() {
            self.rebuild_observation_routes();
        }
        changed || routing_changed || held_changed
    }

    fn join_held_operands(&mut self, other: &Self) -> bool {
        let right = other.layer.held_rows();
        if self.layer.held_rows() == right {
            return false;
        }
        let left = self.layer.held_rows_mut();
        let mut changed = false;
        let mut index = 0;
        for incoming in right {
            let key = incoming.operand.key;
            while index < left.len() && left[index].operand.key < key {
                changed |= std::mem::replace(&mut left[index].on_all_paths, false);
                index += 1;
            }
            if index < left.len() && left[index].operand.key == key {
                let row = &mut left[index];
                if row != incoming {
                    let before = row.clone();
                    row.join(incoming);
                    changed |= *row != before;
                }
            } else {
                let mut incoming = incoming.clone();
                incoming.on_all_paths = false;
                left.insert(index, incoming);
                changed = true;
            }
            index += 1;
        }
        for row in &mut left[index..] {
            changed |= std::mem::replace(&mut row.on_all_paths, false);
        }
        changed
    }

    /// Expand a lazy payload using the other predecessor's explicit row as its type hint.
    pub(super) fn join_cell_payload(
        (left, left_cell): (&Self, CellId),
        (right, right_cell): (&Self, CellId),
    ) -> Option<ValueAlternatives> {
        let a = left.layer.contents(left_cell);
        let b = right.layer.contents(right_cell);
        if a.is_empty() && b.is_empty() {
            return None;
        }
        let mut merged = if a.is_empty() {
            left.implicit_cell_alternatives(left_cell, b, false)
        } else {
            a.to_vec()
        };
        if b.is_empty() {
            merge_alternatives(
                &mut merged,
                right.implicit_cell_alternatives(right_cell, a, false),
            );
        } else {
            merge_alternatives(&mut merged, b.iter().cloned());
        }
        Some(merged)
    }

    fn join_layer(&mut self, other: &Self) -> bool {
        if self.layer.is_empty() && other.layer.is_empty() {
            return false;
        }
        let mut changed = false;
        if self.has_authored_occurrences() {
            changed |= self.join_occurrence_cells(other);
            changed |= self.join_binding_evidence(other);
            changed |= self.join_cell_writers(other);
        }
        changed |= self.join_sharing(other);
        if self.layer.contents != other.layer.contents {
            let mut cells: Vec<_> = self
                .layer
                .contents
                .iter()
                .chain(&other.layer.contents)
                .map(|(&cell, _)| cell)
                .collect();
            cells.sort_unstable();
            cells.dedup();
            let contents = cells
                .into_iter()
                .filter_map(|cell| {
                    Self::join_cell_payload((self, cell), (other, cell))
                        .map(|merged| (cell, merged))
                })
                .collect();
            changed |= self.layer.contents != contents;
            self.layer.replace_contents(contents);
        }

        // Mix the receiver and result only after checking detachment on each incoming path.
        let mut detached = self.layer.detached.clone();
        detached.extend(other.layer.detached.iter().copied());
        detached.retain(|pair| self.proves_detached(*pair) && other.proves_detached(*pair));
        changed |= detached != self.layer.detached;
        if detached != self.layer.detached {
            self.invalidate_detachments();
            let table = self.layer.table.borrow();
            for key in detached {
                AllocationLayer::edit_detachment(
                    &mut self.layer.detached,
                    &mut self.layer.detached_by_base,
                    &table,
                    key,
                    true,
                );
            }
        }

        // An overridden slot holds its ordinary contents on the opposite incoming path.
        // Equal groups need neither a fallback nor a merge.
        if self.layer.bound != other.layer.bound {
            let mut bound = self.layer.bound.clone();
            for (source, opposite) in [(&*self, other), (other, &*self)] {
                for &slot in source.layer.bound.keys() {
                    if opposite.owns_slot(slot) && opposite.layer.bound_of(slot).is_empty() {
                        bound
                            .entry(slot)
                            .or_default()
                            .extend(opposite.slot_values(slot));
                    }
                }
            }
            for (&slot, group) in &other.layer.bound {
                bound.entry(slot).or_default().extend_from_slice(group);
            }
            changed |= self.layer.replace_bound(bound);
        }

        // A group explicit on one side holds the lazy child on the other.
        if self.layer.edges.groups != other.layer.edges.groups {
            let mut table = self.layer.table.borrow_mut();
            let mine = &mut self.layer.edges;
            let theirs = &other.layer.edges;
            // Lazy children are interned in predecessor order, not the merged group's
            // order: their allocation IDs can break ties in diagnostic attribution.
            for (source, opposite) in [(&*mine, theirs), (theirs, &*mine)] {
                for &(holder, key) in source.groups.keys() {
                    if opposite.group(holder, key).is_empty() {
                        table.child(holder, key);
                    }
                }
            }
            let groups: BTreeSet<_> = mine
                .groups
                .keys()
                .chain(theirs.groups.keys())
                .copied()
                .collect();
            for (holder, key) in groups {
                let left = mine.group(holder, key);
                let right = theirs.group(holder, key);
                if left == right {
                    continue;
                }
                if left.is_empty() || right.is_empty() {
                    let lazy = table.child(holder, key);
                    changed |= mine.insert(
                        &table,
                        Edge {
                            holder,
                            key,
                            held: lazy,
                            writable: true,
                            single: false,
                        },
                        false,
                    );
                }
                for &edge in right {
                    changed |= mine.insert(&table, edge, false);
                }
            }
        }

        changed |= if self.has_authored_occurrences() {
            self.layer.join_authored_observations(&other.layer)
        } else {
            self.layer
                .join_observations(&other.layer, merge_observation)
        };
        changed
    }

    fn join_binding_evidence(&mut self, other: &Self) -> bool {
        let mine = &self.layer.extras.authored().unwrap().binding_cuts;
        let theirs = &other
            .layer
            .extras
            .authored()
            .expect("same replay")
            .binding_cuts;
        let mut wrappers: BTreeSet<_> = mine.keys().chain(theirs.keys()).copied().collect();
        // Record divergent exact predecessors too: a later arrival can bring
        // a cut after those predecessors have already joined.
        if self.layer.wrappers != other.layer.wrappers {
            wrappers.extend(
                self.layer
                    .wrappers
                    .iter()
                    .chain(&other.layer.wrappers)
                    .map(|row| row.wrapper),
            );
        }
        let mut changed = false;
        for wrapper in wrappers {
            changed |= self.join_binding_rows(wrapper, other);
        }
        changed
    }

    fn join_binding_rows(&mut self, wrapper: WrapperId, other: &Self) -> bool {
        let left = self.binding_alternatives(wrapper);
        let right = other.binding_alternatives(wrapper);
        let left_prefix = left.is_empty().then(|| self.boundary_binding(wrapper));
        let right_prefix = right.is_empty().then(|| other.boundary_binding(wrapper));
        if left == right && left_prefix == right_prefix {
            return false;
        }
        let left_prefix = left_prefix.map(BindingAlternative::exact);
        let added_snapshot = left_prefix.is_some();
        let rows = self
            .layer
            .extras
            .authored_mut()
            .unwrap()
            .binding_cuts
            .entry(wrapper)
            .or_insert_with(|| BindingCuts(vec![left_prefix.expect("left binding snapshot")]));
        let added_rows = if let Some(right_prefix) = right_prefix {
            rows.insert(BindingAlternative::exact(right_prefix))
        } else {
            rows.join(right)
        };
        added_rows || added_snapshot
    }

    fn join_occurrence_cells(&mut self, other: &Self) -> bool {
        let left = &self.layer.extras.authored().unwrap().cells;
        let right = &other.layer.extras.authored().expect("same replay").cells;
        if left == right {
            return false;
        }
        let cells: BTreeSet<_> = left.keys().chain(right.keys()).copied().collect();
        let joined = cells
            .into_iter()
            .filter_map(|cell| {
                Self::join_viewed_payload((self, cell), (other, cell)).map(|rows| (cell, rows))
            })
            .collect();
        let changed = *left != joined;
        self.layer.extras.authored_mut().unwrap().cells = joined;
        changed
    }

    fn join_cell_writers(&mut self, other: &Self) -> bool {
        let left = &mut self.layer.extras.authored_mut().unwrap().cell_writers;
        let right = &other
            .layer
            .extras
            .authored()
            .expect("same replay")
            .cell_writers;
        let mut changed = false;
        for (cell, writer) in left.iter_mut() {
            let merged = writer.join(right.get(cell).copied().unwrap_or(super::CellWriter::Weak));
            changed |= merged != *writer;
            *writer = merged;
        }
        for &cell in right.keys() {
            if let std::collections::btree_map::Entry::Vacant(entry) = left.entry(cell) {
                entry.insert(super::CellWriter::Weak);
                changed = true;
            }
        }
        changed
    }

    pub(super) fn join_viewed_payload(
        (left, left_cell): (&Self, CellId),
        (right, right_cell): (&Self, CellId),
    ) -> Option<Vec<ViewedValue>> {
        let left_rows = left.boundary_cell_occurrences(left_cell);
        let right_rows = right.boundary_cell_occurrences(right_cell);
        let hint = &left_rows.first().or_else(|| right_rows.first())?.value;
        let mut rows = Vec::new();
        for (state, cell, own) in [
            (left, left_cell, left_rows),
            (right, right_cell, right_rows),
        ] {
            if !own.is_empty() {
                rows.extend_from_slice(own);
                continue;
            }
            let plain = state.layer.contents(cell);
            if plain.is_empty() {
                rows.extend(
                    state
                        .implicit_cell_alternatives(cell, std::slice::from_ref(hint), false)
                        .into_iter()
                        .map(ViewedValue::from),
                );
            } else {
                rows.extend(plain.iter().cloned().map(ViewedValue::from));
            }
        }
        rows.sort_unstable();
        rows.dedup();
        Some(rows)
    }

    fn merged_wrappers(&self, other: &Self) -> Option<Vec<BindingRow>> {
        let left = &self.layer.wrappers;
        let right = &other.layer.wrappers;
        if left == right {
            return None;
        }
        let mut rows = Vec::with_capacity(left.len().max(right.len()));
        let mut mine = left.iter().peekable();
        let mut theirs = right.iter().peekable();
        while let Some(wrapper) = mine
            .peek()
            .map(|row| row.wrapper)
            .into_iter()
            .chain(theirs.peek().map(|row| row.wrapper))
            .min()
        {
            let a = mine.next_if(|row| row.wrapper == wrapper);
            let b = theirs.next_if(|row| row.wrapper == wrapper);
            let mut row = a.or(b).expect("merge key belongs to one input").clone();
            if let (Some(_), Some(b)) = (a, b) {
                row.join_explicit(b);
            } else if (a.is_none() && self.owns_slot(wrapper))
                || (b.is_none() && other.owns_slot(wrapper))
            {
                row.union_alts(&[OWN_SLOT]);
            }
            if row.has_slot()
                && (wrapper.age != WrapperAge::Current
                    || row.alts.as_slice().len() > 1
                    || row.coverage == Coverage::Partial)
            {
                let mut inputs = [self, other]
                    .into_iter()
                    .filter(|state| state.owns_slot(wrapper))
                    .map(|state| state.slot_roots(wrapper));
                let mut roots = inputs
                    .next()
                    .expect("owned slot has an incoming occurrence")
                    .clone();
                if let Some(incoming) = inputs.next() {
                    if !wrapper.is_call_owned() && roots.is_empty() != incoming.is_empty() {
                        roots.insert(wrapper.local);
                    }
                    roots.union_with(incoming);
                }
                row.slot_roots = Some(roots);
            }
            rows.push(row);
        }
        (self.layer.wrappers != rows).then_some(rows)
    }

    fn join_sharing(&mut self, other: &Self) -> bool {
        let mine = &self.layer.sharing;
        let theirs = &other.layer.sharing;
        if mine.is_empty() && theirs.is_empty() {
            return false;
        }
        let mut sharing = SharingLayer::default();
        for (source, opposite, opposite_state) in [(mine, theirs, other), (theirs, mine, &*self)] {
            for &(view, id) in &source.members {
                sharing.insert_member(view, id);
            }
            sharing.bindings.extend_from_slice(&source.bindings);
            let mut previous = None;
            for &(slot, _) in &source.bindings {
                if previous.replace(slot) != Some(slot)
                    && opposite.bindings(slot).next().is_none()
                    && opposite_state.owns_slot(slot)
                {
                    sharing.bindings.extend(
                        opposite_state
                            .slot_values(slot)
                            .map(|value| (slot, value.id)),
                    );
                }
            }
            let mut table = self.layer.table.borrow_mut();
            for (&(holder, key), children) in &source.projections {
                let group = sharing.projections.entry((holder, key)).or_default();
                group.extend(children);
                if opposite.projections(holder, key).next().is_some()
                    || (is_call_view_base(table.base(holder))
                        && opposite.members(holder).next().is_none())
                {
                    continue;
                }
                let mut ids = Vec::new();
                opposite_state
                    .layer
                    .project_members(&mut table, holder, key, &mut ids);
                group.extend(ids);
            }
            for &(a, b, shares) in source.pairs.iter() {
                let could_exist = |view| {
                    !is_call_view_base(table.base(view)) || opposite.members(view).next().is_some()
                };
                let possible = shares
                    || (could_exist(a)
                        && could_exist(b)
                        && opposite_state.layer.views_may_share(&table, a, b, true));
                sharing.pairs.union(a, b, possible);
            }
        }
        sharing.bindings.sort_unstable();
        sharing.bindings.dedup();
        let changed = &sharing != mine;
        sharing.rebuild_bases(&self.layer.table.borrow());
        self.layer.sharing = sharing;
        changed
    }
}
