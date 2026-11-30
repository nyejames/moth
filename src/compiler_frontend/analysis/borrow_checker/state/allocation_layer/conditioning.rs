//! Refinement of existing binding, scalar and allocation alternatives.

use super::super::{BorrowState, Coverage, ValueKind};
use super::bindings::BindingTarget;
use super::identity::{AllocId, CellId, WrapperId};

impl BorrowState {
    pub(in super::super::super) fn condition_exact_scalar(
        &mut self,
        cell: CellId,
        allowed: &[usize],
    ) {
        let contents = self.layer.contents(cell);
        if allowed.is_empty() || allowed.len() == contents.len() {
            return;
        }
        let retained = allowed
            .iter()
            .map(|&index| contents[index].clone())
            .collect();
        self.layer.set_contents(cell, retained);
        self.invalidate_observations(&[cell], Coverage::Complete);
    }

    /// Select an already represented value of one exact live cell. This is a
    /// restriction of the predecessor, not a write: keep edge permissions,
    /// occurrence evidence, provenance and the cell's storage identity.
    pub(in super::super::super) fn condition_exact_allocation(
        &mut self,
        cell: CellId,
        allowed: &[AllocId],
    ) {
        match cell {
            CellId::Slot(slot) => {
                let retained: Vec<_> = self
                    .slot_values(slot)
                    .filter(|value| allowed.contains(&value.id))
                    .collect();
                if retained.is_empty() {
                    return;
                }
                self.layer.set_bound(slot, retained);
            }
            CellId::Projected(holder, key) => {
                let edges = self.layer.edges.group(holder, key);
                let retained: Vec<_> = edges
                    .iter()
                    .copied()
                    .filter(|edge| allowed.contains(&edge.held))
                    .collect();
                if retained.is_empty() {
                    return;
                }
                self.layer
                    .edges
                    .remove_group(&self.layer.table, holder, key, false);
                for edge in retained {
                    self.layer.add_edge(edge);
                }
            }
        }
        let contents = self.layer.contents(cell);
        if !contents.is_empty() {
            let retained = contents
                .iter()
                .filter(|value| {
                    !matches!(value.kind, ValueKind::Allocation(value)
                    if !allowed.contains(&value.id))
                })
                .cloned()
                .collect();
            self.layer.set_contents(cell, retained);
        }
        if let Some(authored) = self.layer.extras.authored_mut()
            && let Some(rows) = authored.cells.get_mut(&cell)
        {
            rows.retain(|row| {
                !matches!(row.value.kind, ValueKind::Allocation(value) if !allowed.contains(&value.id))
            });
            if rows.is_empty() {
                authored.cells.remove(&cell);
            }
        }
        self.invalidate_observations(&[cell], Coverage::Complete);
    }

    pub(in super::super::super) fn binding_target_may_reach(
        &self,
        owner: WrapperId,
        target: BindingTarget,
        cells: &[CellId],
    ) -> bool {
        let matches = |cell| {
            cells.iter().any(|&allowed| match (cell, allowed) {
                (CellId::Projected(a, x), CellId::Projected(b, y)) => {
                    x == y && self.alloc_paths_share_view(&[a], &[], &[b], &[])
                }
                _ => cell == allowed,
            })
        };
        match target {
            BindingTarget::OwnSlot => matches(CellId::Slot(owner)),
            BindingTarget::Projected(holder, key) => matches(CellId::Projected(holder, key)),
            BindingTarget::Link(source) => {
                let route = self.resolve_wrapper(source, false, &[]).addresses;
                route.coverage != Coverage::Complete || route.cells().iter().copied().any(matches)
            }
        }
    }

    /// Restrict a covered binding to existing feasible targets. This is not a
    /// rebind: the kept alternatives retain their origins and permissions.
    pub(in super::super::super) fn condition_exact_binding(
        &mut self,
        owner: WrapperId,
        allowed: &[BindingTarget],
    ) {
        let Some(row) = self.binding_row(owner) else {
            return;
        };
        if row.coverage != Coverage::Complete
            || row
                .alts
                .as_slice()
                .iter()
                .all(|alt| allowed.contains(&alt.target))
        {
            return;
        }
        let mut row = row.clone();
        row.alts = row
            .alts
            .as_slice()
            .iter()
            .copied()
            .filter(|alt| allowed.contains(&alt.target))
            .collect();
        debug_assert!(!row.alts.as_slice().is_empty());
        row.routes.retain(|(cell, _)| {
            allowed.iter().any(|&target| {
                self.binding_target_may_reach(owner, target, std::slice::from_ref(cell))
            })
        });
        self.put_binding_row(row);
        self.layer.clear_observations();
    }
}
