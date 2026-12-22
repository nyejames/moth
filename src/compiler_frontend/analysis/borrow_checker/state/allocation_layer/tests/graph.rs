use super::super::super::BorrowState;
use super::super::identity::AllocId;
use rustc_hash::FxHashSet;

impl BorrowState {
    /// The pre-index traversal is an independent oracle over authoritative rows.
    pub(in super::super::super::super) fn full_scan_typed_reach_for_test(
        &self,
        from: &[AllocId],
        target: AllocId,
        writable_only: bool,
    ) -> bool {
        let table = self.layer.table.borrow();
        let covers = |from, target| {
            self.layer
                .covers_through(&table, from, target, writable_only)
        };
        let mut seen = FxHashSet::default();
        let mut pending = from.to_vec();
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            if covers(id, target) {
                return true;
            }
            for edge in self.layer.edges.iter() {
                if edge.held != AllocId::EMPTY
                    && (!writable_only || edge.writable)
                    && covers(id, edge.holder)
                {
                    pending.push(edge.held);
                }
            }
        }
        false
    }
}
