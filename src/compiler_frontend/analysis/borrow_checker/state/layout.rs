//! Dense function layout, source order and CFG recurrence.

use super::roots::RootSet;
use crate::compiler_frontend::hir::ids::{BlockId, HirNodeId, LocalId};
use rustc_hash::{FxHashMap, FxHashSet};

// WHAT: Stable intra-function position key used by move/borrow decisions.
// WHY: Source line numbers are not precise enough when several accesses share a line.
pub(in super::super) type OrderKey = i32;

pub(in super::super) const UNKNOWN_ORDER_KEY: OrderKey = -1;

#[derive(Debug, Clone)]
pub(in super::super) struct FunctionLayout {
    // WHAT: Dense local metadata keyed by stable local index.
    // WHY: Transfer rules and joins rely on O(1) lookups while iterating CFG edges.
    pub local_ids: Vec<LocalId>,
    pub local_index_by_id: FxHashMap<LocalId, usize>,
    pub local_mutable: Vec<bool>,
    pub has_mutable_formals: bool,
    /// Whether a mutable access to each local's type can change storage through an alias.
    ///
    /// WHY: a definite slot storing a produced value keeps its own binding cell. For value types
    /// the write replaces that cell, while heap-allocated types may expose the older allocation.
    pub local_has_in_place_mutation_surface: Vec<bool>,
    pub local_first_write_order: Vec<OrderKey>,
    pub local_last_use_order: Vec<OrderKey>,
    // WHAT: Per-node evaluation order used during transfer.
    // WHY: Transfer runs per statement/terminator and needs deterministic ordering.
    pub statement_order_by_id: FxHashMap<HirNodeId, OrderKey>,
    pub terminator_order_by_block: FxHashMap<BlockId, OrderKey>,
    // WHAT: Max local use order observed in each block.
    // WHY: Enables "future use in this block" checks without rescanning statements.
    pub block_local_max_use_order: FxHashMap<BlockId, Vec<OrderKey>>,
    pub block_successors: FxHashMap<BlockId, Vec<BlockId>>,
    /// The entry block if no reachable edge can feed it after parameter initialization.
    pub acyclic_entry_block: Option<BlockId>,
    // Shared by assignment reachability and forward state kills at lexical region exits.
    pub visible_locals_by_block: FxHashMap<BlockId, RootSet>,
    pub may_use_from_block: FxHashMap<BlockId, RootSet>,
    pub must_use_from_block: FxHashMap<BlockId, RootSet>,
    // Direct assignment reachability is separate from definition-killing read liveness.
    pub may_assign_from_block: FxHashMap<BlockId, RootSet>,
}

pub(in super::super) struct FunctionLayoutInputs {
    // WHAT: Raw function facts collected during layout construction.
    // WHY: Keeping this separate from FunctionLayout lets callers build then validate atomically.
    pub local_ids: Vec<LocalId>,
    pub local_index_by_id: FxHashMap<LocalId, usize>,
    pub local_mutable: Vec<bool>,
    pub local_has_in_place_mutation_surface: Vec<bool>,
    pub local_first_write_order: Vec<OrderKey>,
    pub local_last_use_order: Vec<OrderKey>,
    pub statement_order_by_id: FxHashMap<HirNodeId, OrderKey>,
    pub terminator_order_by_block: FxHashMap<BlockId, OrderKey>,
    pub block_local_max_use_order: FxHashMap<BlockId, Vec<OrderKey>>,
    pub block_successors: FxHashMap<BlockId, Vec<BlockId>>,
    pub visible_locals_by_block: FxHashMap<BlockId, RootSet>,
    pub may_use_from_block: FxHashMap<BlockId, RootSet>,
    pub must_use_from_block: FxHashMap<BlockId, RootSet>,
    pub may_assign_from_block: FxHashMap<BlockId, RootSet>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum FutureUseKind {
    // WHAT: No reachable future read from this program point.
    // WHY: Call/assignment transfer may receive optional destruction responsibility when all roots
    //      are unused.
    None,
    // WHAT: Some paths use the root, others do not.
    // WHY: Mixed outcomes conservatively fall back to borrowing for optional transfer.
    May,
    // WHAT: Every reachable path uses the root again.
    // WHY: Operations must treat the root as borrowed to preserve later uses.
    Must,
}

impl FunctionLayout {
    pub(in super::super) fn new(inputs: FunctionLayoutInputs) -> Self {
        let local_count = inputs.local_ids.len();

        // WHAT: every local-keyed column, per-block order array and reachability mask is indexed
        // by the same dense local positions.
        // WHY: the layout is columnar, so a column that disagrees with `local_ids` either panics
        // when a short one is indexed or silently keeps facts no local owns when it is long. A
        // `RootSet` mask of the wrong width is the quiet case: the set combinators zip words and
        // would compare only the shared prefix in release builds.
        debug_assert_eq!(
            inputs.local_mutable.len(),
            local_count,
            "local_mutable must have one entry per local"
        );
        debug_assert_eq!(
            inputs.local_has_in_place_mutation_surface.len(),
            local_count,
            "local_has_in_place_mutation_surface must have one entry per local"
        );
        debug_assert_eq!(
            inputs.local_first_write_order.len(),
            local_count,
            "local_first_write_order must have one entry per local"
        );
        debug_assert_eq!(
            inputs.local_last_use_order.len(),
            local_count,
            "local_last_use_order must have one entry per local"
        );
        debug_assert!(
            inputs
                .block_local_max_use_order
                .values()
                .all(|max_use_order| max_use_order.len() == local_count),
            "block_local_max_use_order must have one entry per local for every block"
        );
        for (column, masks) in [
            ("visible_locals_by_block", &inputs.visible_locals_by_block),
            ("may_use_from_block", &inputs.may_use_from_block),
            ("must_use_from_block", &inputs.must_use_from_block),
            ("may_assign_from_block", &inputs.may_assign_from_block),
        ] {
            debug_assert!(
                masks.values().all(|mask| mask.bit_len() == local_count),
                "{column} masks must span every local"
            );
        }

        // WHY: a duplicate local ID would silently last-win in the position map while the
        // positional columns keep both rows, so every later lookup would read the wrong row.
        debug_assert_eq!(
            inputs.local_index_by_id.len(),
            local_count,
            "local_ids must not repeat a local"
        );
        debug_assert!(
            inputs
                .local_ids
                .iter()
                .enumerate()
                .all(|(index, local)| inputs.local_index_by_id.get(local) == Some(&index)),
            "local positions must match local_ids"
        );

        Self {
            local_ids: inputs.local_ids,
            local_index_by_id: inputs.local_index_by_id,
            local_mutable: inputs.local_mutable,
            has_mutable_formals: false,
            local_has_in_place_mutation_surface: inputs.local_has_in_place_mutation_surface,
            local_first_write_order: inputs.local_first_write_order,
            local_last_use_order: inputs.local_last_use_order,
            statement_order_by_id: inputs.statement_order_by_id,
            terminator_order_by_block: inputs.terminator_order_by_block,
            block_local_max_use_order: inputs.block_local_max_use_order,
            block_successors: inputs.block_successors,
            acyclic_entry_block: None,
            visible_locals_by_block: inputs.visible_locals_by_block,
            may_use_from_block: inputs.may_use_from_block,
            must_use_from_block: inputs.must_use_from_block,
            may_assign_from_block: inputs.may_assign_from_block,
        }
    }

    pub(in super::super) fn local_count(&self) -> usize {
        self.local_ids.len()
    }

    pub(in super::super) fn authored_locals(&self) -> &[LocalId] {
        &self.local_ids[..self.local_index_by_id.len()]
    }

    pub(in super::super) fn append_entry_anchors(
        &mut self,
        owners: impl IntoIterator<Item = LocalId>,
    ) {
        let authored_count = self.local_count();
        for owner in owners {
            let index = self.local_index_by_id[&owner];
            // Reuse the owner's name only for diagnostic and fact attribution.
            self.local_ids.push(owner);
            self.local_mutable.push(self.local_mutable[index]);
            self.local_has_in_place_mutation_surface
                .push(self.local_has_in_place_mutation_surface[index]);
            self.local_first_write_order.push(UNKNOWN_ORDER_KEY);
            self.local_last_use_order.push(UNKNOWN_ORDER_KEY);
        }
        let count = self.local_count();
        for order in self.block_local_max_use_order.values_mut() {
            order.resize(count, UNKNOWN_ORDER_KEY);
        }
        for mask in self.visible_locals_by_block.values_mut() {
            mask.grow(count);
            for anchor in authored_count..count {
                mask.insert(anchor);
            }
        }

        for masks in [
            &mut self.may_use_from_block,
            &mut self.must_use_from_block,
            &mut self.may_assign_from_block,
        ] {
            for mask in masks.values_mut() {
                mask.grow(count);
            }
        }
    }

    pub(in super::super) fn index_of(&self, local_id: LocalId) -> Option<usize> {
        self.local_index_by_id.get(&local_id).copied()
    }

    pub(in super::super) fn statement_order_or_unknown(&self, statement_id: HirNodeId) -> OrderKey {
        self.statement_order_by_id
            .get(&statement_id)
            .copied()
            .unwrap_or(UNKNOWN_ORDER_KEY)
    }

    pub(in super::super) fn terminator_order_or_unknown(&self, block_id: BlockId) -> OrderKey {
        self.terminator_order_by_block
            .get(&block_id)
            .copied()
            .unwrap_or(UNKNOWN_ORDER_KEY)
    }

    pub(in super::super) fn local_is_expired(
        &self,
        local_index: usize,
        current_order: OrderKey,
    ) -> bool {
        let last_use = self.local_last_use_order[local_index];
        last_use >= 0 && last_use < current_order
    }

    pub(in super::super) fn future_use_kind(
        &self,
        block_id: BlockId,
        local_index: usize,
        current_order: OrderKey,
    ) -> FutureUseKind {
        if self.local_has_future_use_in_block(block_id, local_index, current_order) {
            return FutureUseKind::Must;
        }

        let Some(successors) = self.block_successors.get(&block_id) else {
            return FutureUseKind::None;
        };
        if successors.is_empty() {
            return FutureUseKind::None;
        }

        let mut may = false;
        let mut must = true;

        for successor in successors {
            let successor_may = self
                .may_use_from_block
                .get(successor)
                .map(|roots| roots.contains(local_index))
                .unwrap_or(false);
            let successor_must = self
                .must_use_from_block
                .get(successor)
                .map(|roots| roots.contains(local_index))
                .unwrap_or(false);

            may |= successor_may;
            must &= successor_must;
        }

        if !may {
            FutureUseKind::None
        } else if must {
            FutureUseKind::Must
        } else {
            FutureUseKind::May
        }
    }

    /// Whether a reachable successor directly assigns this local on any path.
    ///
    /// In-block writes are already covered by the inclusive `future_use_kind` activity query.
    /// This fact does not classify write-through aliases or change read/transfer liveness.
    pub(in super::super) fn local_has_future_assignment(
        &self,
        block_id: BlockId,
        local_index: usize,
    ) -> bool {
        let Some(successors) = self.block_successors.get(&block_id) else {
            return false;
        };

        successors.iter().any(|successor| {
            self.may_assign_from_block
                .get(successor)
                .map(|roots| roots.contains(local_index))
                .unwrap_or(false)
        })
    }

    fn local_has_future_use_in_block(
        &self,
        block_id: BlockId,
        local_index: usize,
        current_order: OrderKey,
    ) -> bool {
        self.block_local_max_use_order
            .get(&block_id)
            .and_then(|max_use_order| max_use_order.get(local_index))
            .map(|order| *order > current_order)
            .unwrap_or(false)
    }
}

/// Blocks that can reach themselves.
pub(in super::super) fn cyclic_blocks(
    successors: &FxHashMap<BlockId, Vec<BlockId>>,
) -> FxHashSet<BlockId> {
    // Iterative Tarjan over the reachable successor map.
    let mut index_of: FxHashMap<BlockId, (u32, u32)> = FxHashMap::default();
    let mut on_stack: FxHashSet<BlockId> = FxHashSet::default();
    let mut stack: Vec<BlockId> = Vec::new();
    let mut cyclic = FxHashSet::default();
    let mut next_index = 0u32;
    let mut roots: Vec<BlockId> = successors.keys().copied().collect();
    roots.sort_unstable_by_key(|block| block.0);
    let empty = Vec::new();
    for root in roots {
        if index_of.contains_key(&root) {
            continue;
        }
        let mut work: Vec<(BlockId, usize)> = vec![(root, 0)];
        index_of.insert(root, (next_index, next_index));
        next_index += 1;
        stack.push(root);
        on_stack.insert(root);
        while let Some((block, child)) = work.pop() {
            let next = successors.get(&block).unwrap_or(&empty);
            if let Some(successor) = next.get(child).copied() {
                work.push((block, child + 1));
                if successor == block {
                    cyclic.insert(block);
                }
                match index_of.get(&successor).copied() {
                    None => {
                        index_of.insert(successor, (next_index, next_index));
                        next_index += 1;
                        stack.push(successor);
                        on_stack.insert(successor);
                        work.push((successor, 0));
                    }
                    Some((successor_index, _)) if on_stack.contains(&successor) => {
                        let entry = index_of.get_mut(&block).expect("visited block");
                        entry.1 = entry.1.min(successor_index);
                    }
                    Some(_) => {}
                }
                continue;
            }
            let (block_index, block_low) = index_of[&block];
            if let Some((parent, _)) = work.last() {
                let parent = *parent;
                let entry = index_of.get_mut(&parent).expect("visited block");
                entry.1 = entry.1.min(block_low);
            }
            if block_low == block_index {
                let mut component = Vec::new();
                while let Some(member) = stack.pop() {
                    on_stack.remove(&member);
                    component.push(member);
                    if member == block {
                        break;
                    }
                }
                if component.len() > 1 {
                    cyclic.extend(component);
                }
            }
        }
    }
    cyclic
}
