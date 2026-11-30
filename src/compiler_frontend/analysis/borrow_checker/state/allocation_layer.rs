//! Sparse allocation layer: which allocations hold which other allocations.
//!
//! WHAT: names allocations by an interned base plus a field path and records explicit holder
//!       edges for values that a construction, field write or collection insert stores by
//!       reference. A (holder, field) pair with no explicit edge holds its lazy child: the
//!       original contents of that field, named `holder.field`.
//! WHY: root-granular provenance names only bindings, so a value stored inside another value
//!      loses its identity once it is reached through a field. The layer keeps that identity
//!      for exactly the values that were stored by reference, and costs nothing for a function
//!      that never stores one.

pub(in super::super) mod bindings;
mod conditioning;
mod copy;
mod graph;
pub(in super::super) mod identity;
mod join;
pub(in super::super) mod places;
pub(in super::super) mod publication;
pub(in super::super) mod retirement;
mod routed_families;
mod sharing;
#[cfg(test)]
#[path = "allocation_layer/tests/composition.rs"]
mod tests;

use super::{BorrowState, HeldOperandRow, StoredValue, ValueAlternatives, ViewedValue};
use crate::compiler_frontend::hir::statements::CallOperandSiteId;
use bindings::{BindingAlt, BindingRow, BoundaryBinding};
use graph::EdgeRows;
use identity::{AllocBase, AllocId, AllocTable, CellId, FieldKey, WrapperId};
use publication::{Observation, ObservationRoute};
use rustc_hash::FxHashMap;
use sharing::SharingLayer;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::rc::Rc;

fn remove_hash_bucket_member<K: Eq + std::hash::Hash, V: Ord>(
    buckets: &mut FxHashMap<K, BTreeSet<V>>,
    key: K,
    member: &V,
) {
    if let std::collections::hash_map::Entry::Occupied(mut bucket) = buckets.entry(key) {
        bucket.get_mut().remove(member);
        if bucket.get().is_empty() {
            bucket.remove();
        }
    }
}

fn index_base_rows<T: Copy + Ord>(
    table: &AllocTable,
    index: &mut BTreeSet<(AllocBase, T)>,
    owner: T,
    ids: impl IntoIterator<Item = AllocId>,
    insert: bool,
) {
    for id in ids.into_iter().filter(|&id| id != AllocId::EMPTY) {
        let row = (table.base(id), owner);
        if insert {
            index.insert(row);
        } else {
            index.remove(&row);
        }
    }
}

type FamilyResets = BTreeSet<(AllocId, FieldKey)>;

/// Keep existing sparse family-reset tracking inline. Only a live operand scope needs a box.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
enum AllocationExtras {
    #[default]
    None,
    Resets(FamilyResets),
    Holding(Box<HoldingOperands>),
    Authored(Box<AuthoredStorage>),
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
struct HoldingOperands {
    resets: Option<FamilyResets>,
    rows: Vec<HeldOperandRow>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
struct AuthoredStorage {
    held: HoldingOperands,
    cells: BTreeMap<CellId, Vec<ViewedValue>>,
    observations: BTreeMap<usize, Vec<ViewedValue>>,
    cell_writers: BTreeMap<CellId, CellWriter>,
    projections: BTreeMap<(AllocId, FieldKey), AllocId>,
    binding_cuts: BTreeMap<WrapperId, BindingCuts>,
}

/// Ordered effects on an authored replay cell, independent of payload equality.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in super::super) enum CellWriter {
    Weak,
    Replace,
    ReplaceThenWeak,
}

impl CellWriter {
    fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Weak, _) | (_, Self::Weak) => Self::Weak,
            (Self::Replace, Self::Replace) => Self::Replace,
            _ => Self::ReplaceThenWeak,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct BindingCuts(Vec<BindingAlternative>);

impl BindingCuts {
    fn insert(&mut self, row: BindingAlternative) -> bool {
        match self.0.binary_search(&row) {
            Ok(_) => false,
            Err(index) => {
                self.0.insert(index, row);
                true
            }
        }
    }

    fn join(&mut self, other: &[BindingAlternative]) -> bool {
        let mut changed = false;
        for row in other {
            if let Err(index) = self.0.binary_search(row) {
                self.0.insert(index, row.clone());
                changed = true;
            }
        }
        changed
    }

    fn remap_prefixes(&mut self, mut remap: impl FnMut(&mut BindingPrefix)) {
        for row in &mut self.0 {
            remap(&mut row.prefix);
        }
        self.0.sort_unstable();
        self.0.dedup();
    }
}

/// The exact prefix is outside the unknown region of this row's suffix.
/// An empty cut set is a distinct, exact predecessor, not a missing row.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in super::super) struct BindingAlternative {
    prefix: BindingPrefix,
    keys: super::SmallSet<super::CutKey>,
}

impl BindingAlternative {
    fn exact(binding: BoundaryBinding<'_>) -> Self {
        Self {
            prefix: BindingPrefix::snapshot(binding),
            keys: super::SmallSet::default(),
        }
    }

    pub(in super::super) fn prefix(&self) -> BoundaryBinding<'_> {
        self.prefix.boundary()
    }

    pub(in super::super) fn keys(&self) -> &[super::CutKey] {
        self.keys.as_slice()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct BindingPrefix {
    alternatives: super::SmallSet<BindingAlt>,
    coverage: super::Coverage,
    routes: Vec<(CellId, super::DependencySet)>,
}

impl BindingPrefix {
    fn snapshot(binding: BoundaryBinding<'_>) -> Self {
        Self {
            alternatives: super::SmallSet::from_iter(binding.alternatives.iter().copied()),
            coverage: binding.coverage,
            routes: binding.routes.to_vec(),
        }
    }

    fn boundary(&self) -> BoundaryBinding<'_> {
        BoundaryBinding {
            alternatives: self.alternatives.as_slice(),
            coverage: self.coverage,
            routes: &self.routes,
        }
    }
}

const _: () = assert!(size_of::<AllocationExtras>() <= size_of::<Option<FamilyResets>>());

impl AllocationExtras {
    fn is_empty(&self) -> bool {
        match self {
            Self::None => true,
            Self::Resets(resets) => resets.is_empty(),
            Self::Holding(_) => false,
            Self::Authored(evidence) => {
                evidence.cells.is_empty()
                    && evidence.observations.is_empty()
                    && evidence.cell_writers.is_empty()
                    && evidence.binding_cuts.is_empty()
                    && evidence.held.rows.is_empty()
                    && evidence.held.resets.as_ref().is_none_or(BTreeSet::is_empty)
            }
        }
    }

    fn held_rows(&self) -> &[HeldOperandRow] {
        match self {
            Self::Holding(held) => &held.rows,
            Self::Authored(evidence) => &evidence.held.rows,
            _ => &[],
        }
    }

    fn held_rows_mut(&mut self) -> &mut Vec<HeldOperandRow> {
        if let Self::Authored(evidence) = self {
            return &mut evidence.held.rows;
        }
        if !matches!(self, Self::Holding(_)) {
            let resets = match std::mem::take(self) {
                Self::None => None,
                Self::Resets(resets) => Some(resets),
                Self::Holding(_) | Self::Authored(_) => unreachable!(),
            };
            *self = Self::Holding(Box::new(HoldingOperands {
                resets,
                rows: Vec::new(),
            }));
        }
        let Self::Holding(held) = self else {
            unreachable!("created operand storage")
        };
        &mut held.rows
    }

    fn close_site(&mut self, site: CallOperandSiteId) {
        if let Self::Holding(held) = self {
            held.rows.retain(|row| row.operand.key.site != site);
            if held.rows.is_empty() {
                *self = held.resets.take().map_or(Self::None, Self::Resets);
            }
        } else if let Self::Authored(evidence) = self {
            evidence
                .held
                .rows
                .retain(|row| row.operand.key.site != site);
        }
    }

    fn family_resets_mut(&mut self) -> Option<&mut FamilyResets> {
        match self {
            Self::None => None,
            Self::Resets(resets) => Some(resets),
            Self::Holding(held) => held.resets.as_mut(),
            Self::Authored(evidence) => evidence.held.resets.as_mut(),
        }
    }

    fn authored(&self) -> Option<&AuthoredStorage> {
        match self {
            Self::Authored(evidence) => Some(evidence),
            _ => None,
        }
    }

    fn authored_mut(&mut self) -> Option<&mut AuthoredStorage> {
        match self {
            Self::Authored(evidence) => Some(evidence),
            _ => None,
        }
    }
}

/// Explicit heap and slot contents, plus the sparse wrapper relation.
#[derive(Debug, Clone)]
pub(super) struct AllocationLayer {
    table: Rc<RefCell<AllocTable>>,
    edges: EdgeRows,
    /// A missing current slot payload is described by its ordinary value roots.
    bound: BTreeMap<WrapperId, Vec<StoredValue>>,
    bound_by_base: BTreeSet<(AllocBase, WrapperId)>,
    /// Exceptional contents, by cell; dependency-free allocation edges stay compact.
    contents: BTreeMap<CellId, ValueAlternatives>,
    dependency_cells: usize,
    extras: AllocationExtras,
    cells_by_base: FxHashMap<AllocBase, BTreeSet<CellId>>,
    wrappers: Vec<BindingRow>,
    wrapper_users: BTreeSet<(WrapperId, WrapperId)>,
    wrappers_by_base: BTreeSet<(AllocBase, WrapperId)>,
    slot_root_users: BTreeSet<(usize, usize)>,
    route_rows: usize,
    observations: BTreeMap<usize, Observation>,
    observations_by_base: BTreeSet<(AllocBase, usize)>,
    observation_routes: BTreeMap<usize, BTreeSet<ObservationRoute>>,
    observations_by_route: BTreeSet<(ObservationRoute, usize)>,
    /// (Result binding, former holder) pairs whose reachable graphs are disjoint on every path.
    detached: BTreeSet<(u32, AllocId)>,
    detached_by_base: BTreeSet<(AllocBase, u32, AllocId)>,
    sharing: SharingLayer,
}

impl PartialEq for AllocationLayer {
    fn eq(&self, other: &Self) -> bool {
        self.edges.groups == other.edges.groups
            && self.bound == other.bound
            && self.contents == other.contents
            && self.extras == other.extras
            && self.wrappers == other.wrappers
            && self.observations == other.observations
            && self.detached == other.detached
            && self.sharing == other.sharing
    }
}

impl Eq for AllocationLayer {}

impl Hash for AllocationLayer {
    fn hash<H: Hasher>(&self, hasher: &mut H) {
        // These are the semantic rows in equality; reverse indices and the
        // shared interner can change without changing a replay state.
        self.edges.groups.hash(hasher);
        self.bound.hash(hasher);
        self.contents.hash(hasher);
        self.extras.hash(hasher);
        self.wrappers.hash(hasher);
        self.observations.hash(hasher);
        self.detached.hash(hasher);
        self.sharing.members.hash(hasher);
        self.sharing.projections.hash(hasher);
        self.sharing.bindings.hash(hasher);
        self.sharing.pairs.rows.hash(hasher);
    }
}

impl AllocationLayer {
    pub(super) fn new() -> Self {
        Self {
            table: Rc::new(RefCell::new(AllocTable::default())),
            edges: EdgeRows::default(),
            bound: BTreeMap::new(),
            bound_by_base: BTreeSet::new(),
            contents: BTreeMap::new(),
            dependency_cells: 0,
            extras: AllocationExtras::None,
            cells_by_base: FxHashMap::default(),
            wrappers: Vec::new(),
            wrapper_users: BTreeSet::new(),
            wrappers_by_base: BTreeSet::new(),
            slot_root_users: BTreeSet::new(),
            route_rows: 0,
            observations: BTreeMap::new(),
            observations_by_base: BTreeSet::new(),
            observation_routes: BTreeMap::new(),
            observations_by_route: BTreeSet::new(),
            detached: BTreeSet::new(),
            detached_by_base: BTreeSet::new(),
            sharing: SharingLayer::default(),
        }
    }

    pub(super) fn held_rows(&self) -> &[HeldOperandRow] {
        self.extras.held_rows()
    }

    pub(super) fn held_rows_mut(&mut self) -> &mut Vec<HeldOperandRow> {
        self.extras.held_rows_mut()
    }

    pub(super) fn close_operand_site(&mut self, site: CallOperandSiteId) {
        self.extras.close_site(site);
    }

    pub(super) fn is_empty(&self) -> bool {
        self.edges.is_empty()
            && self.bound.is_empty()
            && self.contents.is_empty()
            && self.extras.is_empty()
            && self.wrappers.is_empty()
            && self.observations.is_empty()
            && self.detached.is_empty()
            && self.sharing.is_empty()
    }

    fn has_base_rows(&self, base: AllocBase) -> bool {
        let first = WrapperId::current(0);
        let last = WrapperId::current(usize::MAX).retired(|_| true);
        self.edges.by_base.contains_key(&base)
            || self.cells_by_base.contains_key(&base)
            || self.sharing.by_base.contains_key(&base)
            || self
                .observations_by_base
                .range((base, 0)..=(base, usize::MAX))
                .next()
                .is_some()
            || self
                .bound_by_base
                .range((base, first)..=(base, last))
                .next()
                .is_some()
            || self
                .wrappers_by_base
                .range((base, first)..=(base, last))
                .next()
                .is_some()
            || self
                .detached_by_base
                .range((base, 0, AllocId::MIN)..=(base, u32::MAX, AllocId::MAX))
                .next()
                .is_some()
    }

    #[cfg(feature = "benchmark_counters")]
    pub(super) fn row_count(&self) -> usize {
        self.edges.stored_row_count()
            + self.bound.values().map(Vec::len).sum::<usize>()
            + self.bound_by_base.len()
            + self.contents.values().map(Vec::len).sum::<usize>()
            + self.wrappers.len()
            + self.wrapper_users.len()
            + self.wrappers_by_base.len()
            + self.slot_root_users.len()
            + self
                .cells_by_base
                .values()
                .map(BTreeSet::len)
                .sum::<usize>()
            + self.observations.len()
            + self.observations_by_base.len()
            + self.observations_by_route.len() * 2
            + self.detached.len()
            + self.detached_by_base.len()
            + self.sharing.members.len()
            + self.sharing.member_views.len()
            + self
                .sharing
                .projections
                .values()
                .map(BTreeSet::len)
                .sum::<usize>()
            + self.sharing.bindings.len()
            + self.sharing.pairs.stored_row_count()
            + self
                .sharing
                .by_base
                .values()
                .map(BTreeSet::len)
                .sum::<usize>()
    }
}

impl BorrowState {
    pub(in super::super) fn layer_is_empty(&self) -> bool {
        self.layer.is_empty()
    }

    pub(in super::super) fn track_authored_occurrences(&mut self) {
        debug_assert!(matches!(self.layer.extras, AllocationExtras::None));
        self.layer.extras = AllocationExtras::Authored(Box::default());
    }

    pub(in super::super) fn has_authored_occurrences(&self) -> bool {
        self.layer.extras.authored().is_some()
    }

    pub(in super::super) fn seed_authored_projection(
        &mut self,
        holder: AllocId,
        key: FieldKey,
        child: AllocId,
    ) {
        self.layer
            .extras
            .authored_mut()
            .expect("authored projection seed")
            .projections
            .insert((holder, key), child);
    }

    pub(in super::super) fn boundary_cell_occurrences(&self, cell: CellId) -> &[ViewedValue] {
        self.layer
            .extras
            .authored()
            .and_then(|evidence| evidence.cells.get(&cell))
            .map_or(&[], Vec::as_slice)
    }

    pub(in super::super) fn boundary_cell_writer(&self, cell: CellId) -> Option<CellWriter> {
        self.layer
            .extras
            .authored()?
            .cell_writers
            .get(&cell)
            .copied()
    }

    pub(in super::super) fn has_binding_alternatives(&self) -> bool {
        self.layer
            .extras
            .authored()
            .is_some_and(|evidence| !evidence.binding_cuts.is_empty())
    }

    pub(in super::super) fn binding_alternatives(
        &self,
        wrapper: WrapperId,
    ) -> &[BindingAlternative] {
        self.layer
            .extras
            .authored()
            .and_then(|evidence| evidence.binding_cuts.get(&wrapper))
            .map_or(&[], |cuts| cuts.0.as_slice())
    }

    fn record_binding_cut(&mut self, wrapper: WrapperId, key: super::CutKey) {
        if self.binding_alternatives(wrapper).is_empty() {
            let mut row = BindingAlternative::exact(self.boundary_binding(wrapper));
            row.keys.insert(key);
            self.layer
                .extras
                .authored_mut()
                .expect("authored binding cut")
                .binding_cuts
                .insert(wrapper, BindingCuts(vec![row]));
            return;
        }
        let evidence = self.layer.extras.authored_mut().unwrap();
        let rows = &mut evidence.binding_cuts.get_mut(&wrapper).unwrap().0;
        let mut changed = false;
        for row in &mut *rows {
            if !row.keys.contains(key) {
                row.keys.insert(key);
                changed = true;
            }
        }
        if changed && rows.len() > 1 {
            rows.sort_unstable();
            rows.dedup();
        }
    }
}

#[cfg(test)]
pub(in crate::compiler_frontend::analysis::borrow_checker) mod transfer_tests;
