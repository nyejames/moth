//! Dense local facts and borrow-checker state composition.

pub(super) mod allocation_layer;
pub(super) mod layout;
pub(super) mod roots;
pub(super) mod store;

use crate::compiler_frontend::analysis::borrow_checker::transfer::access::operand_index::HeldCallOperand;
use crate::compiler_frontend::analysis::borrow_checker::types::LocalMode;
#[cfg(any(test, feature = "show_borrow_checker"))]
use crate::compiler_frontend::analysis::borrow_checker::types::{
    BorrowStateSnapshot, LocalBorrowSnapshot,
};
#[cfg(any(test, feature = "show_borrow_checker"))]
use crate::compiler_frontend::hir::ids::LocalId;
use crate::compiler_frontend::hir::statements::{CallOperandKey, CallOperandSiteId};
use crate::compiler_frontend::public_call_summary::typed::guard::Role;
use allocation_layer::AllocationLayer;
use allocation_layer::bindings::BindingSpec;
use allocation_layer::identity::{AllocId, CellId, FieldKey, WrapperId};
use allocation_layer::places::AddressSet;
use allocation_layer::publication::StoreReceipt;
use allocation_layer::retirement::AllocationRetirement;
use roots::RootSet;
use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Coverage {
    Complete,
    Partial,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum SmallSet<T> {
    #[default]
    Empty,
    One(T),
    Many(Vec<T>),
}

impl<T: Copy + Ord> FromIterator<T> for SmallSet<T> {
    fn from_iter<I: IntoIterator<Item = T>>(items: I) -> Self {
        let mut items = items.into_iter();
        let Some(first) = items.next() else {
            return Self::Empty;
        };
        let Some(second) = items.by_ref().find(|&item| item != first) else {
            return Self::One(first);
        };
        let mut known = vec![first, second];
        known.extend(items);
        known.sort_unstable();
        known.dedup();
        Self::Many(known)
    }
}

impl<T: Copy + Ord> SmallSet<T> {
    pub(super) fn insert(&mut self, item: T) {
        match self {
            Self::Empty => *self = Self::One(item),
            Self::One(old) if item != *old => {
                *self = if item < *old {
                    Self::Many(vec![item, *old])
                } else {
                    Self::Many(vec![*old, item])
                };
            }
            Self::One(_) => {}
            Self::Many(items) => {
                if let Err(index) = items.binary_search(&item) {
                    items.insert(index, item);
                }
            }
        }
    }

    pub(super) fn contains(&self, item: T) -> bool {
        self.as_slice().binary_search(&item).is_ok()
    }

    fn remap(&mut self, mut remap: impl FnMut(T) -> T) {
        match self {
            Self::Empty => {}
            Self::One(item) => *item = remap(*item),
            Self::Many(items) => {
                let mut changed = false;
                for item in items.iter_mut() {
                    let next = remap(*item);
                    changed |= next != *item;
                    *item = next;
                }
                if changed {
                    items.sort_unstable();
                    items.dedup();
                    if let [only] = items.as_slice() {
                        *self = Self::One(*only);
                    }
                }
            }
        }
    }

    pub(super) fn as_slice(&self) -> &[T] {
        match self {
            Self::Empty => &[],
            Self::One(item) => std::slice::from_ref(item),
            Self::Many(items) => items,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Init {
    No,
    Yes,
    Maybe,
}

type CapturedRoutes = Vec<(CellId, DependencySet)>;

fn remap_routes(
    routes: &mut CapturedRoutes,
    mut remap_cell: impl FnMut(CellId) -> CellId,
    mut remap_alloc: impl FnMut(AllocId) -> AllocId,
) {
    for (cell, deps) in &mut *routes {
        *cell = remap_cell(*cell);
        for dep in deps.iter_mut() {
            match dep {
                ReceiverDependency::Lookup { entries, .. }
                | ReceiverDependency::Graph { entries, .. } => entries.remap(&mut remap_alloc),
                ReceiverDependency::Selection(cell) => *cell = remap_cell(*cell),
                ReceiverDependency::SelectionUnknown => {}
            }
        }
        deps.sort_unstable();
        deps.dedup();
    }
    routes.sort_unstable();
    routes.dedup();
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum ReceiverDependency {
    Lookup {
        entries: SmallSet<AllocId>,
        coverage: Coverage,
    },
    /// Anything reachable from these allocations may be read, as by a callback that captured them.
    Graph {
        entries: SmallSet<AllocId>,
        coverage: Coverage,
        /// A closure formed in this function may hand back part of what it captured here.
        returned: bool,
    },
    Selection(CellId),
    SelectionUnknown,
}

impl ReceiverDependency {
    pub(super) fn entries(&self) -> &[AllocId] {
        match self {
            Self::Lookup { entries, .. } | Self::Graph { entries, .. } => entries.as_slice(),
            Self::Selection(_) | Self::SelectionUnknown => &[],
        }
    }

    fn allocations(&self) -> impl Iterator<Item = AllocId> + '_ {
        self.entries().iter().copied().chain(match self {
            Self::Selection(CellId::Projected(holder, _)) => Some(*holder),
            _ => None,
        })
    }
}

pub(super) type DependencySet = Vec<ReceiverDependency>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum ValueKind {
    Scalar,
    Allocation(StoredValue),
    Unknown,
    Absent,
}

impl ValueKind {
    pub(super) fn is_scalar(self) -> bool {
        matches!(self, Self::Scalar)
    }

    pub(super) fn scalar(self) -> Self {
        match self {
            Self::Allocation(_) => Self::Scalar,
            kind => kind,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct ValueAlt {
    pub kind: ValueKind,
    pub deps: DependencySet,
}

impl ValueAlt {
    pub(super) fn plain(kind: ValueKind) -> Self {
        Self {
            kind,
            deps: Vec::new(),
        }
    }

    fn same_carrier(&self, other: &Self) -> bool {
        self.deps == other.deps
            && match (self.kind, other.kind) {
                (ValueKind::Allocation(left), ValueKind::Allocation(right)) => left.id == right.id,
                (left, right) => left == right,
            }
    }

    fn remap(&mut self, remap: &mut impl FnMut(AllocId) -> AllocId) {
        if let ValueKind::Allocation(value) = &mut self.kind {
            value.id = remap(value.id);
        }
        remap_dependencies(&mut self.deps, remap);
    }
}

pub(super) fn remap_dependencies(
    deps: &mut DependencySet,
    mut remap: impl FnMut(AllocId) -> AllocId,
) {
    for dep in &mut *deps {
        match dep {
            ReceiverDependency::Lookup { entries, .. }
            | ReceiverDependency::Graph { entries, .. } => entries.remap(&mut remap),
            ReceiverDependency::Selection(CellId::Projected(holder, _)) => *holder = remap(*holder),
            ReceiverDependency::Selection(CellId::Slot(_))
            | ReceiverDependency::SelectionUnknown => {}
        }
    }
    deps.sort_unstable();
    deps.dedup();
}

pub(super) fn remap_dependency_cells(
    deps: &mut DependencySet,
    mut remap: impl FnMut(CellId) -> CellId,
) {
    for dep in &mut *deps {
        if let ReceiverDependency::Selection(cell) = dep {
            *cell = remap(*cell);
        }
    }
    deps.sort_unstable();
    deps.dedup();
}

fn dependencies_name(deps: &DependencySet, names: &impl Fn(AllocId) -> bool) -> bool {
    named_allocations(deps).any(names)
}

pub(super) fn named_allocations(deps: &DependencySet) -> impl Iterator<Item = AllocId> + '_ {
    deps.iter().flat_map(|dep| {
        let (entries, holder) = match dep {
            ReceiverDependency::Lookup { entries, .. }
            | ReceiverDependency::Graph { entries, .. } => (entries.as_slice(), None),
            ReceiverDependency::Selection(CellId::Projected(holder, _)) => (&[][..], Some(*holder)),
            ReceiverDependency::Selection(CellId::Slot(_))
            | ReceiverDependency::SelectionUnknown => (&[][..], None),
        };
        entries.iter().copied().chain(holder)
    })
}

fn inherit_dependencies(mut alt: ValueAlt, deps: &[ReceiverDependency]) -> ValueAlt {
    alt.deps.extend_from_slice(deps);
    alt.deps.sort_unstable();
    alt.deps.dedup();
    alt
}

/// No side payload is needed while the compact allocation facts describe every alternative.
pub(super) type ValueAlternatives = Vec<ValueAlt>;

/// One allocation stored into a holder field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct StoredValue {
    pub id: AllocId,
    pub writable: bool,
}

impl StoredValue {
    fn new(id: AllocId, writable: bool) -> Self {
        Self { id, writable }
    }
}

fn normalize_stored_values(values: &mut Vec<StoredValue>) {
    values.sort_unstable_by_key(|value| value.id);
    values.dedup_by(|later, earlier| {
        if later.id != earlier.id {
            return false;
        }
        earlier.writable &= later.writable;
        true
    });
}

fn stored_value_kind(id: AllocId, writable: bool) -> ValueKind {
    if id == AllocId::EMPTY {
        ValueKind::Absent
    } else {
        ValueKind::Allocation(StoredValue { id, writable })
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct CapturedValue {
    pub values: Vec<StoredValue>,
    pub views: Vec<AllocId>,
    pub alternatives: ValueAlternatives,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<CapturedValue>() == 72);

impl CapturedValue {
    pub(super) fn fresh(id: AllocId) -> Self {
        Self::new(vec![StoredValue { id, writable: true }], Vec::new())
    }

    pub(super) fn new(values: Vec<StoredValue>, views: Vec<AllocId>) -> Self {
        Self {
            values,
            views,
            alternatives: Vec::new(),
        }
    }

    pub(super) fn names_allocation(&self, names: &impl Fn(AllocId) -> bool) -> bool {
        self.values.iter().any(|value| names(value.id))
            || self.views.iter().copied().any(names)
            || self.alternatives.iter().any(|alt| {
                matches!(alt.kind, ValueKind::Allocation(value) if names(value.id))
                    || dependencies_name(&alt.deps, names)
            })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.values.is_empty() && self.alternatives.is_empty()
    }

    pub(super) fn into_scalar(mut self) -> Self {
        self.values.clear();
        self.views.clear();
        for alt in &mut self.alternatives {
            alt.kind = alt.kind.scalar();
        }
        self.alternatives.sort_unstable();
        self.alternatives.dedup();
        self
    }

    pub(super) fn readonly(&self) -> bool {
        self.values.iter().any(|value| !value.writable)
    }

    pub(super) fn restrict_permission(&mut self, readonly: bool) {
        if !readonly {
            return;
        }
        for value in &mut self.values {
            value.writable = false;
        }
        for alt in &mut self.alternatives {
            if let ValueKind::Allocation(value) = &mut alt.kind {
                value.writable = false;
            }
        }
    }

    pub(super) fn remap(&mut self, state: &BorrowState, retirement: AllocationRetirement) {
        self.remap_allocations(|mut id| {
            retirement.remap_id(state, &mut id);
            id
        });
        self.remap_wrappers(|slot| retirement.remap_wrapper(slot));
    }

    pub(super) fn remap_wrappers(&mut self, remap: impl Fn(WrapperId) -> WrapperId) {
        for alt in &mut self.alternatives {
            remap_dependency_cells(&mut alt.deps, |cell| cell.remap(&remap, |id| id));
        }
        self.alternatives.sort_unstable();
        self.alternatives.dedup();
    }

    pub(super) fn remap_allocations(&mut self, mut remap: impl FnMut(AllocId) -> AllocId) {
        for value in &mut self.values {
            value.id = remap(value.id);
        }
        for view in &mut self.views {
            *view = remap(*view);
        }
        remap_value_alternatives(&mut self.alternatives, remap);
    }
}

fn remap_value_alternatives(
    alternatives: &mut ValueAlternatives,
    mut remap: impl FnMut(AllocId) -> AllocId,
) {
    for alt in &mut *alternatives {
        alt.remap(&mut remap);
    }
    alternatives.sort_unstable();
    alternatives.dedup();
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct HeldOperandRow {
    operand: HeldCallOperand,
    wrappers: SmallSet<WrapperId>,
    on_all_paths: bool,
    has_wrapper_on_all_paths: bool,
}

#[derive(Debug, Clone)]
pub(super) struct BorrowState {
    // One lattice state per function-local index.
    locals: Vec<LocalState>,
    value_root_users: BTreeSet<(usize, usize)>,
    derivation_users: BTreeSet<(usize, usize)>,
    // Allocation identities for values stored by reference inside other values.
    layer: AllocationLayer,
}

impl PartialEq for BorrowState {
    fn eq(&self, other: &Self) -> bool {
        self.locals == other.locals && self.layer == other.layer
    }
}

impl Eq for BorrowState {}

impl Hash for BorrowState {
    fn hash<H: Hasher>(&self, hasher: &mut H) {
        self.locals.hash(hasher);
        self.layer.hash(hasher);
    }
}

fn index_roots(
    map: &mut BTreeSet<(usize, usize)>,
    owner: usize,
    roots: impl Iterator<Item = usize>,
    insert: bool,
) {
    for root in roots {
        if insert {
            map.insert((root, owner));
        } else {
            map.remove(&(root, owner));
        }
    }
}

fn narrow_indexed_roots(
    index: &mut BTreeSet<(usize, usize)>,
    owner: usize,
    roots: &mut RootSet,
    keep: &RootSet,
) -> bool {
    if !roots.has_members_outside(keep) {
        return false;
    }
    index_roots(
        index,
        owner,
        roots.iter_ones().filter(|&root| !keep.contains(root)),
        false,
    );
    roots.intersect_with(keep)
}

impl BorrowState {
    pub(super) fn held_call_operands(&self) -> impl Iterator<Item = &HeldCallOperand> + '_ {
        self.layer.held_rows().iter().map(|row| &row.operand)
    }

    pub(super) fn has_held_call_operands(&self) -> bool {
        !self.layer.held_rows().is_empty()
    }

    pub(super) fn hold_call_operand(&mut self, operand: HeldCallOperand) {
        let rows = self.layer.held_rows_mut();
        let index = rows
            .binary_search_by_key(&operand.key, |row| row.operand.key)
            .expect_err("a verified call operand cannot start twice");
        let wrappers = operand.presentation.into_iter().collect();
        let has_wrapper_on_all_paths = operand.presentation.is_some();
        rows.insert(
            index,
            HeldOperandRow {
                operand,
                wrappers,
                on_all_paths: true,
                has_wrapper_on_all_paths,
            },
        );
    }

    pub(super) fn held_call_operand(&self, key: CallOperandKey) -> Option<&HeldCallOperand> {
        self.held_call_operand_row(key)
            .filter(|row| row.on_all_paths)
            .map(|row| &row.operand)
    }

    pub(super) fn held_call_operand_wrappers(&self, key: CallOperandKey) -> &[WrapperId] {
        self.held_call_operand_row(key)
            .filter(|row| row.on_all_paths)
            .map_or(&[], |row| row.wrappers.as_slice())
    }

    pub(super) fn held_call_operand_conflict_wrappers(&self, key: CallOperandKey) -> &[WrapperId] {
        self.held_call_operand_row(key)
            .map_or(&[], |row| row.wrappers.as_slice())
    }

    fn held_call_operand_row(&self, key: CallOperandKey) -> Option<&HeldOperandRow> {
        let rows = self.layer.held_rows();
        let index = rows
            .binary_search_by_key(&key, |row| row.operand.key)
            .ok()?;
        rows.get(index)
    }

    pub(super) fn close_call_operand_site(&mut self, site: CallOperandSiteId) {
        self.layer.close_operand_site(site);
    }

    pub(super) fn close_call_operand_sites(&mut self, sites: &[CallOperandSiteId]) {
        for &site in sites {
            self.close_call_operand_site(site);
        }
    }

    pub(super) fn has_call_operand_exits(&self, sites: &[CallOperandSiteId]) -> bool {
        !sites.is_empty()
            && self
                .layer
                .held_rows()
                .iter()
                .any(|row| sites.contains(&row.operand.key.site))
    }

    #[cfg(feature = "benchmark_counters")]
    pub(super) fn validation_row_count(&self) -> usize {
        self.locals.len()
            + self.value_root_users.len()
            + self.derivation_users.len()
            + self.layer.row_count()
    }

    pub(super) fn new_uninitialized(local_count: usize) -> Self {
        let locals = (0..local_count)
            .map(|_| LocalState::uninit(local_count))
            .collect::<Vec<_>>();

        Self {
            locals,
            value_root_users: BTreeSet::new(),
            derivation_users: BTreeSet::new(),
            layer: AllocationLayer::new(),
        }
    }

    pub(super) fn initialize_parameter(&mut self, local_index: usize) {
        self.initialize_entry_binding(local_index, BindingSpec::Slot);
    }

    /// Entry anchors are chosen by admission; linking to one must not flatten its route.
    pub(super) fn initialize_entry_binding(&mut self, local: usize, binding: BindingSpec) {
        self.mark_entry_root(local);
        let capacity = self.locals.len();
        self.set_binding(
            local,
            binding,
            RootSet::empty(capacity),
            RootSet::empty(capacity),
        );
    }

    pub(super) fn initialize_entry_alias(
        &mut self,
        local: usize,
        anchor: usize,
        role: Role,
        writable: bool,
    ) {
        debug_assert_ne!(local, anchor);
        self.initialize_entry_binding(anchor, BindingSpec::Slot);
        let anchor = WrapperId::current(anchor);
        let binding = match role {
            Role::WholeAlias => BindingSpec::Link {
                source: anchor,
                writable,
            },
            Role::ProjectedAlias => {
                let holder = self.local_alloc_ids(anchor.local).0[0];
                let key = FieldKey::Field(0);
                self.mark_whole_argument(holder, key);
                BindingSpec::Projected {
                    addresses: AddressSet::from_cells(
                        [CellId::Projected(holder, key)],
                        Coverage::Complete,
                    ),
                    origin: WrapperId::current(local),
                    owner: Some(anchor),
                    writable,
                    isolated: false,
                    route_roots: RootSet::empty(self.locals.len()),
                }
            }
            Role::Slot => unreachable!("a slot doesn't need a private entry anchor"),
        };
        self.initialize_entry_binding(local, binding);
    }

    pub(super) fn set_binding(
        &mut self,
        local: usize,
        spec: BindingSpec,
        value_roots: RootSet,
        derived_from_roots: RootSet,
    ) -> StoreReceipt {
        self.update_local_state(
            local,
            LocalState {
                derived_from_roots,
                ..LocalState::slot_from_value_roots(value_roots)
            },
        );
        self.install_binding_spec(local, spec)
    }

    /// The value-provenance roots a local's current binding keeps alive.
    ///
    /// Allocation provenance is separate from the cells that access designates.
    pub(super) fn effective_roots(&self, local_index: usize) -> RootSet {
        let (includes_self, includes_value_roots) = self.effective_root_sources(local_index);
        let mut roots = RootSet::empty(self.locals.len());
        if includes_self {
            roots.insert(local_index);
        }
        if includes_value_roots {
            roots.union_with(&self.locals[local_index].value_roots);
        }
        roots
    }

    /// Must-set of alias bindings through which this source was derived.
    pub(super) fn derived_roots_from_source(&self, source_index: usize) -> RootSet {
        let source_state = &self.locals[source_index];
        let mut roots = source_state.derived_from_roots.clone();
        if self.binding(source_index).is_alias_only()
            && source_state.init == Init::Yes
            && self.resolve_cells(source_index).coverage == Coverage::Complete
        {
            roots.insert(source_index);
        }
        roots
    }

    /// Which sources of `effective_roots` apply to a local: its own allocation root, and its
    /// value roots.
    fn effective_root_sources(&self, local_index: usize) -> (bool, bool) {
        let state = &self.locals[local_index];
        if state.init == Init::No {
            return (false, false);
        }
        let has_value_roots = !state.value_roots.is_empty();
        let includes_self = match self.binding_row(WrapperId::current(local_index)) {
            None => !has_value_roots,
            Some(row) => row.has_slot() && row.slot_roots.as_ref().is_some_and(RootSet::is_empty),
        };
        (includes_self, has_value_roots)
    }

    fn implicit_slot_provenance(&self, local: usize) -> bool {
        match self.binding_row(WrapperId::current(local)) {
            None => {
                self.locals[local].init != Init::No && self.locals[local].value_roots.is_empty()
            }
            Some(row) => row.slot_roots.as_ref().is_some_and(RootSet::is_empty),
        }
    }

    pub(super) fn update_local_state(&mut self, local_index: usize, new_state: LocalState) {
        self.remove_current_row(local_index);
        self.set_local_value_roots(local_index, new_state.value_roots);
        self.set_local_derivation(local_index, new_state.derived_from_roots);
        self.locals[local_index].init = new_state.init;
        self.refresh_linked_observations(WrapperId::current(local_index));
    }

    fn set_local_value_roots(&mut self, local: usize, roots: RootSet) {
        let old = std::mem::replace(&mut self.locals[local].value_roots, roots);
        index_roots(&mut self.value_root_users, local, old.iter_ones(), false);
        index_roots(
            &mut self.value_root_users,
            local,
            self.locals[local].value_roots.iter_ones(),
            true,
        );
    }

    fn set_local_derivation(&mut self, local: usize, roots: RootSet) {
        let old = std::mem::replace(&mut self.locals[local].derived_from_roots, roots);
        index_roots(&mut self.derivation_users, local, old.iter_ones(), false);
        index_roots(
            &mut self.derivation_users,
            local,
            self.locals[local].derived_from_roots.iter_ones(),
            true,
        );
    }

    fn rebuild_local_incidence(&mut self) {
        self.value_root_users.clear();
        self.derivation_users.clear();
        for (local, state) in self.locals.iter().enumerate() {
            index_roots(
                &mut self.value_root_users,
                local,
                state.value_roots.iter_ones(),
                true,
            );
            index_roots(
                &mut self.derivation_users,
                local,
                state.derived_from_roots.iter_ones(),
                true,
            );
        }
    }

    fn join_local_facts(&mut self, other: &Self) -> bool {
        let mut changed = false;
        for index in 0..self.locals.len() {
            let implicit = !other.locals[index].value_roots.is_empty()
                && self.implicit_slot_provenance(index)
                || !self.locals[index].value_roots.is_empty()
                    && other.implicit_slot_provenance(index);
            let left = &mut self.locals[index];
            let right = &other.locals[index];
            let init = if left.init == right.init {
                left.init
            } else {
                Init::Maybe
            };
            changed |= init != left.init;
            left.init = init;
            changed |= left.value_roots.union_with(&right.value_roots);
            if implicit && !left.value_roots.contains(index) {
                left.value_roots.insert(index);
                changed = true;
            }
            // Derivation is a must fact: every incoming path must have derived from the alias.
            changed |= left
                .derived_from_roots
                .intersect_with(&right.derived_from_roots);
        }
        if changed {
            self.rebuild_local_incidence();
        }
        changed
    }

    /// Prove a narrowed state needs no retirement. Check the actual state after edge receives:
    /// a predecessor mask alone says nothing about newly bound locals or unreachable graph rows.
    pub(super) fn needs_visibility_narrowing(&self, visible: &RootSet) -> bool {
        !visible.covers_all(self.locals.len())
            && (self.layer_needs_visibility_narrowing(visible)
                || self.locals.iter().enumerate().any(|(index, local)| {
                    if visible.contains(index) {
                        local.value_roots.has_members_outside(visible)
                            || local.derived_from_roots.has_members_outside(visible)
                    } else {
                        local.init != Init::No
                            || !local.value_roots.is_empty()
                            || !local.derived_from_roots.is_empty()
                    }
                }))
    }

    /// Hide names outside the lexical mask, without invalidating retained storage.
    pub(super) fn kill_invisible(&mut self, visible_mask: &RootSet) {
        // WHY: the sweep is O(locals) and runs on every CFG edge. A mask that covers every local
        // (a function whose blocks all sit in one lexical region) hides none and keeps every root,
        // so the pass would rewrite every local without changing one.
        if visible_mask.covers_all(self.locals.len()) {
            return;
        }
        if self.layer_needs_visibility_narrowing(visible_mask) {
            self.narrow_layer(visible_mask);
        }

        for local_index in 0..self.locals.len() {
            let local = &mut self.locals[local_index];
            if visible_mask.contains(local_index) {
                narrow_indexed_roots(
                    &mut self.value_root_users,
                    local_index,
                    &mut local.value_roots,
                    visible_mask,
                );
                narrow_indexed_roots(
                    &mut self.derivation_users,
                    local_index,
                    &mut local.derived_from_roots,
                    visible_mask,
                );
            } else {
                index_roots(
                    &mut self.value_root_users,
                    local_index,
                    local.value_roots.iter_ones(),
                    false,
                );
                index_roots(
                    &mut self.derivation_users,
                    local_index,
                    local.derived_from_roots.iter_ones(),
                    false,
                );
                local.reset();
            }
        }
    }

    #[cfg(any(test, feature = "show_borrow_checker"))]
    pub(super) fn to_snapshot(&self, local_ids: &[LocalId]) -> BorrowStateSnapshot {
        let mut locals = Vec::with_capacity(local_ids.len());

        for (index, local_state) in self.locals.iter().take(local_ids.len()).enumerate() {
            let published = |root_index| local_ids.get(root_index).copied();
            let alias_roots = local_state
                .value_roots
                .iter_ones()
                .filter_map(published)
                .collect::<Vec<_>>();
            let write_targets = self
                .binding(index)
                .route_roots()
                .iter_ones()
                .filter_map(published)
                .collect::<Vec<_>>();

            locals.push(LocalBorrowSnapshot {
                local: local_ids[index],
                mode: self.binding_mode(index),
                alias_roots,
                write_targets,
            });
        }

        BorrowStateSnapshot { locals }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LocalState {
    init: Init,
    // Allocation provenance, never a destination.
    pub value_roots: RootSet,
    // Must-set of alias bindings this binding was created through, with the full transitive
    // chain. Reads through a derived binding are not foreign accesses to a mutably active alias
    // in that chain. Joins intersect this set: a path that did not derive from the alias loses
    // the exemption.
    pub derived_from_roots: RootSet,
}

impl Hash for LocalState {
    fn hash<H: Hasher>(&self, hasher: &mut H) {
        // The common root-free local needs just its initialisation and presence bits.
        let value = !self.value_roots.is_empty();
        let derivation = !self.derived_from_roots.is_empty();
        let marker = (self.init as u8) << 2 | u8::from(value) << 1 | u8::from(derivation);
        marker.hash(hasher);
        if value {
            self.value_roots.hash(hasher);
        }
        if derivation {
            self.derived_from_roots.hash(hasher);
        }
    }
}

impl LocalState {
    fn root_free(init: Init, local_count: usize) -> Self {
        Self {
            init,
            value_roots: RootSet::empty(local_count),
            derived_from_roots: RootSet::empty(local_count),
        }
    }

    pub(super) fn uninit(local_count: usize) -> Self {
        Self::root_free(Init::No, local_count)
    }

    pub(super) fn slot(local_count: usize) -> Self {
        Self::root_free(Init::Yes, local_count)
    }

    pub(super) fn slot_from_value_roots(value_roots: RootSet) -> Self {
        let count = value_roots.bit_len();
        Self {
            value_roots,
            ..Self::slot(count)
        }
    }

    fn reset(&mut self) {
        self.init = Init::No;
        self.value_roots.clear();
        self.derived_from_roots.clear();
    }
}

fn merge_alternatives(into: &mut ValueAlternatives, incoming: impl IntoIterator<Item = ValueAlt>) {
    into.extend(incoming);
    into.sort_unstable();
    into.dedup();
}

fn compact_alternatives(values: impl IntoIterator<Item = StoredValue>) -> ValueAlternatives {
    let mut alternatives: Vec<_> = values
        .into_iter()
        .map(|value| ValueAlt::plain(ValueKind::Allocation(value)))
        .collect();
    if alternatives.is_empty() {
        alternatives.push(ValueAlt::plain(ValueKind::Scalar));
    }
    alternatives
}

impl HeldOperandRow {
    fn cells(&self) -> impl Iterator<Item = CellId> + '_ {
        self.operand.access.iter().flat_map(|access| {
            access
                .address
                .cells()
                .iter()
                .chain(access.address.selection_prefix())
                .chain(access.traversal.as_slice())
                .copied()
                .chain(
                    access
                        .address
                        .retained_routes()
                        .iter()
                        .map(|(cell, _)| *cell),
                )
                .chain(
                    access
                        .address
                        .retained_routes()
                        .iter()
                        .flat_map(|(_, deps)| deps)
                        .chain(access.content.iter().flat_map(|content| {
                            content.alternatives.iter().flat_map(|alt| &alt.deps)
                        }))
                        .filter_map(|dep| match dep {
                            ReceiverDependency::Selection(cell) => Some(*cell),
                            _ => None,
                        }),
                )
        })
    }

    fn names_wrapper(&self, wrapper: WrapperId) -> bool {
        self.wrappers.as_slice().contains(&wrapper)
            || self.cells().any(|cell| cell == CellId::Slot(wrapper))
    }

    fn visit_allocations(&self, mut visit: impl FnMut(AllocId)) {
        for cell in self.cells() {
            if let CellId::Projected(holder, _) = cell {
                visit(holder);
            }
        }
        if let Some(access) = &self.operand.access {
            for (_, deps) in access.address.retained_routes() {
                for dep in deps {
                    dep.allocations().for_each(&mut visit);
                }
            }
            if let Some(content) = &access.content {
                content
                    .ids
                    .iter()
                    .chain(&content.views)
                    .copied()
                    .for_each(&mut visit);
                for value in &content.alternatives {
                    if let ValueKind::Allocation(value) = value.kind {
                        visit(value.id);
                    }
                    for dep in &value.deps {
                        dep.allocations().for_each(&mut visit);
                    }
                }
            }
        }
    }

    fn refresh_presentation(&mut self) {
        self.operand.presentation = match self.wrappers.as_slice() {
            [wrapper] if self.has_wrapper_on_all_paths => Some(*wrapper),
            _ => None,
        };
    }
}

impl BorrowState {
    pub(super) fn mark_slot_derivation(&mut self, local: usize, mut roots: RootSet) {
        let mode = self.binding_mode(local);
        if mode.contains(LocalMode::SLOT) {
            if mode.contains(LocalMode::ALIAS) {
                roots.intersect_with(&self.locals[local].derived_from_roots);
            }
            self.set_local_derivation(local, roots);
        }
    }
}
