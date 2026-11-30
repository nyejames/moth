//! Storage resolution and independent holder, cell and referent evidence.

#[cfg(test)]
#[path = "tests/places.rs"]
mod tests;

use super::super::{
    AuthoredOccurrences, BorrowState, CapturedRoutes, CapturedValue, Coverage, DependencySet, Init,
    OccurrenceRows, ReceiverDependency, SmallSet, StoredValue, ValueAlt, ValueAlternatives,
    ValueKind, ViewedValue, compact_alternatives, dependencies_name, inherit_dependencies,
    merge_alternatives, remap_routes,
};
use super::bindings::{BindingAlt, BindingRow, BindingTarget, Origin};
use super::graph::Edge;
use super::identity::{
    AllocBase, AllocId, AllocTable, CellId, FieldKey, WrapperAge, WrapperId, base_local,
};
use super::publication::observed_alternatives;
use super::retirement::AllocationRetirement;
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};
use rustc_hash::{FxHashMap, FxHashSet};

/// Evidence from the holder of a projected cell, independent of its payload's views.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(super) struct HolderViews(SmallSet<AllocId>);

impl HolderViews {
    const UNTRACKED: Self = Self(SmallSet::One(AllocId::MAX));

    pub(super) fn for_projection(projected: bool) -> Self {
        if projected {
            Self::UNTRACKED
        } else {
            Self::default()
        }
    }

    fn tracked(views: &[AllocId]) -> Self {
        Self(views.iter().copied().collect())
    }

    fn tracked_ids(&self) -> &[AllocId] {
        if *self == Self::UNTRACKED {
            &[]
        } else {
            self.0.as_slice()
        }
    }

    pub(super) fn merge(&mut self, incoming: &Self) {
        if *incoming == Self::UNTRACKED {
            *self = Self::UNTRACKED;
        } else if *self != Self::UNTRACKED {
            for &view in incoming.tracked_ids() {
                self.0.insert(view);
            }
        }
    }
}

#[derive(Default)]
pub(in super::super::super) struct CapturedBindingRoutes {
    pub(super) loans: CapturedRoutes,
    pub(super) holder_views: Option<HolderViews>,
}

/// An operand capture, with address evidence independent of its value provenance.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(in super::super::super) struct AddressSet {
    cells: SmallSet<CellId>,
    pub coverage: Coverage,
    pub(in super::super) definite: Option<CellId>,
    all_candidates_known: bool,
    pub(super) routes: CapturedRoutes,
    pub(super) holder_views: HolderViews,
}

impl AddressSet {
    pub(in super::super::super) fn from_cells(
        cells: impl IntoIterator<Item = CellId>,
        coverage: Coverage,
    ) -> Self {
        let cells = SmallSet::from_iter(cells);
        let untracked_projection = match &cells {
            SmallSet::Empty | SmallSet::One(CellId::Slot(_)) => false,
            SmallSet::One(CellId::Projected(..)) => true,
            SmallSet::Many(cells) => cells
                .iter()
                .any(|cell| matches!(cell, CellId::Projected(..))),
        };
        let holder_views = HolderViews::for_projection(untracked_projection);
        Self {
            cells,
            coverage,
            definite: None,
            all_candidates_known: coverage == Coverage::Complete,
            routes: Vec::new(),
            holder_views,
        }
    }

    pub(in super::super::super) fn cells(&self) -> &[CellId] {
        self.cells.as_slice()
    }

    /// The projected cell's route remains available after loading its payload or pinning it.
    pub(in super::super::super) fn holder_views(&self) -> &[AllocId] {
        self.holder_views.tracked_ids()
    }

    pub(in super::super::super) fn definite(&self) -> Option<CellId> {
        self.definite
    }

    pub(in super::super::super) fn restrict_cells(
        &mut self,
        cells: impl IntoIterator<Item = CellId>,
        complete: bool,
        state: &BorrowState,
    ) {
        self.cells = SmallSet::from_iter(cells);
        self.routes
            .retain(|(target, _)| self.cells.as_slice().contains(target));
        self.coverage = if complete {
            Coverage::Complete
        } else {
            Coverage::Partial
        };
        self.all_candidates_known = complete;
        self.certify_current_cell(state);
    }

    fn certify_current_cell(&mut self, state: &BorrowState) {
        self.definite = match self.cells() {
            &[cell] if self.coverage == Coverage::Complete && state.cell_is_exact(cell) => {
                Some(cell)
            }
            _ => None,
        };
    }

    pub(in super::super::super) fn add_retained_dependencies(
        &mut self,
        dependencies: &[ReceiverDependency],
    ) {
        if dependencies.is_empty() {
            return;
        }
        for &cell in self.cells.as_slice() {
            match self
                .routes
                .binary_search_by_key(&cell, |(candidate, _)| *candidate)
            {
                Ok(index) => {
                    let current = &mut self.routes[index].1;
                    current.extend_from_slice(dependencies);
                    current.sort_unstable();
                    current.dedup();
                }
                Err(index) => self.routes.insert(index, (cell, dependencies.to_vec())),
            }
        }
    }

    pub(in super::super::super) fn retained_routes(&self) -> &[(CellId, DependencySet)] {
        &self.routes
    }

    fn routes_to(&self, cell: CellId) -> impl Iterator<Item = &DependencySet> + Clone {
        let start = self.routes.partition_point(|(target, _)| *target < cell);
        self.routes[start..]
            .iter()
            .take_while(move |(target, _)| *target == cell)
            .map(|(_, deps)| deps)
    }

    pub(in super::super::super) fn into_retained_routes(
        self,
        authored: bool,
    ) -> CapturedBindingRoutes {
        CapturedBindingRoutes {
            loans: self.routes,
            holder_views: (authored && !self.holder_views.tracked_ids().is_empty())
                .then_some(self.holder_views),
        }
    }

    pub(in super::super::super) fn captures_current(
        &self,
        local: usize,
        names: impl Fn(AllocId) -> bool,
    ) -> bool {
        let names_cell = |cell| match cell {
            CellId::Slot(slot) => slot == WrapperId::current(local),
            CellId::Projected(holder, _) => names(holder),
        };
        self.cells().iter().copied().any(&names_cell)
            || self
                .routes
                .iter()
                .any(|(cell, deps)| names_cell(*cell) || dependencies_name(deps, &names))
    }

    /// A missing binding alternative need not hide a possible storage location.
    pub(in super::super::super) fn may_coverage(&self) -> Coverage {
        if self.all_candidates_known {
            Coverage::Complete
        } else {
            Coverage::Partial
        }
    }

    pub(in super::super::super) fn with_singleton_proof(mut self) -> Self {
        if self.coverage == Coverage::Complete
            && let [cell] = self.cells()
        {
            match cell {
                CellId::Slot(slot) if slot.is_singleton() => self.definite = Some(*cell),
                CellId::Projected(_, key) if key.is_named_cell() => {
                    self.definite = Some(*cell);
                }
                _ => {}
            }
        }
        self
    }

    pub(super) fn join_capture(&mut self, incoming: &Self) {
        if incoming.coverage == Coverage::Partial {
            self.coverage = Coverage::Partial;
        }
        self.all_candidates_known &= incoming.all_candidates_known;
        if self.definite != incoming.definite {
            self.definite = None;
        }
        for &cell in incoming.cells() {
            self.cells.insert(cell);
        }
        self.holder_views.merge(&incoming.holder_views);
        self.routes.extend_from_slice(&incoming.routes);
        self.routes.sort_unstable();
        self.routes.dedup();
    }

    pub(in super::super::super) fn remap_allocations(
        &mut self,
        state: &BorrowState,
        retirement: AllocationRetirement,
    ) {
        self.remap_capture(
            |slot| retirement.remap_wrapper(slot),
            |mut id| {
                retirement.remap_id(state, &mut id);
                id
            },
        );
    }

    pub(super) fn remap_capture(
        &mut self,
        wrapper: impl Fn(WrapperId) -> WrapperId,
        allocation: impl Fn(AllocId) -> AllocId,
    ) {
        let remap_cell = |cell: CellId| cell.remap(&wrapper, &allocation);
        self.cells.remap(remap_cell);
        remap_routes(&mut self.routes, remap_cell, &allocation);
        if self.definite.is_some() {
            self.definite = match self.cells() {
                [CellId::Slot(slot)] if !slot.is_singleton() => None,
                [cell] => Some(*cell),
                _ => unreachable!("remapping cannot add a destination to a singleton"),
            };
        }
    }
}

impl BorrowState {
    pub(super) fn cell_is_exact(&self, cell: CellId) -> bool {
        match cell {
            CellId::Slot(wrapper) => wrapper.is_singleton(),
            CellId::Projected(holder, key) => self.projected_cell_is_exact(holder, key),
        }
    }
}

pub(super) struct ResolvedCells {
    pub(super) addresses: AddressSet,
    projected_origins: SmallSet<Origin>,
    readonly_source: Option<usize>,
    cyclic: bool,
    prior: bool,
}

struct ResolutionFrame<'a> {
    wrapper: WrapperId,
    alternatives: std::slice::Iter<'a, BindingAlt>,
    result: ResolvedCells,
    aliases_only: bool,
}

impl ResolvedCells {
    fn include(&mut self, suffix: &Self) {
        if suffix.addresses.coverage == Coverage::Partial {
            self.addresses.coverage = Coverage::Partial;
        }
        self.addresses.all_candidates_known &= suffix.addresses.all_candidates_known;
        self.addresses
            .holder_views
            .merge(&suffix.addresses.holder_views);
        self.addresses
            .routes
            .extend_from_slice(&suffix.addresses.routes);
        self.addresses.routes.sort_unstable();
        self.addresses.routes.dedup();
        for &cell in suffix.addresses.cells() {
            self.addresses.cells.insert(cell);
        }
        for &origin in suffix.projected_origins.as_slice() {
            self.projected_origins.insert(origin);
        }
        self.readonly_source = self.readonly_source.or(suffix.readonly_source);
        self.cyclic |= suffix.cyclic;
        self.prior |= suffix.prior;
    }
}

fn append_projected_alternatives(
    alternatives: &mut ValueAlternatives,
    parents: &[ValueAlt],
    holder: AllocId,
    children: impl Iterator<Item = ValueAlt> + Clone,
) {
    if parents.is_empty() {
        alternatives.extend(children);
    } else {
        for parent in parents {
            if matches!(parent.kind, ValueKind::Allocation(value) if value.id == holder) {
                alternatives.extend(
                    children
                        .clone()
                        .map(|alt| inherit_dependencies(alt, &parent.deps)),
                );
            }
        }
    }
}

fn resolved_occurrences<'a>(
    ids: &'a [AllocId],
    readonly: bool,
    alternatives: &'a [ValueAlt],
) -> impl Iterator<Item = ViewedValue> + 'a {
    alternatives.iter().cloned().map(ViewedValue::from).chain(
        ids.iter()
            .filter(move |_| alternatives.is_empty())
            .map(move |&id| {
                ValueAlt::plain(ValueKind::Allocation(StoredValue {
                    id,
                    writable: !readonly,
                }))
                .into()
            }),
    )
}

/// Graph content only. Its alternatives say nothing about the cells that supplied them.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(in super::super::super) struct ResolvedPlace {
    pub ids: Vec<AllocId>,
    /// Empty uses ordinary allocation identity. Otherwise these names retain path occurrence.
    pub views: Vec<AllocId>,
    pub occurrences: OccurrenceRows,
    /// Whether the ids depend on layer facts that root provenance does not carry: a binding
    /// override or an explicit holder edge.
    pub layer_only: bool,
    /// A traversed allocation or retained reference doesn't allow mutable access.
    pub readonly: bool,
    /// The restriction came from a non-writable stored edge, not an allocation origin.
    pub readonly_retained: bool,
    /// The source of that restriction, when the layer still names it.
    pub readonly_source: Option<usize>,
    pub coverage: Coverage,
    /// A represented alternative with no allocation, not a missing graph fact.
    pub may_be_absent: bool,
    pub alternatives: ValueAlternatives,
}

impl ResolvedPlace {
    pub(in super::super::super) fn from_values(
        values: &[StoredValue],
        views: Vec<AllocId>,
    ) -> Self {
        let readonly = values.iter().any(|value| !value.writable);
        Self {
            ids: values.iter().map(|value| value.id).collect(),
            views,
            occurrences: None,
            layer_only: false,
            readonly,
            readonly_retained: false,
            readonly_source: None,
            coverage: Coverage::Complete,
            may_be_absent: false,
            alternatives: Vec::new(),
        }
    }

    pub(in super::super::super) fn from_capture(capture: &CapturedValue) -> Self {
        let mut resolved = Self::from_values(&capture.values, Vec::new());
        resolved.views.clone_from(&capture.views);
        resolved.occurrences.clone_from(&capture.occurrences);
        resolved.alternatives.clone_from(&capture.alternatives);
        resolved
    }

    pub(in super::super::super) fn occurrences(&self) -> &[ViewedValue] {
        AuthoredOccurrences::as_slice(&self.occurrences)
    }

    fn extend_occurrences(&mut self, incoming: impl Iterator<Item = ViewedValue>) {
        AuthoredOccurrences::extend(&mut self.occurrences, incoming);
    }

    /// A known absence is covered as content but cannot supply a holder.
    pub(in super::super::super) fn holder_coverage(&self) -> Coverage {
        if self.may_be_absent {
            Coverage::Partial
        } else {
            self.coverage
        }
    }

    pub(super) fn sort_capture_ids(&mut self) {
        self.ids.sort_unstable();
        self.ids.dedup();
        self.views.sort_unstable();
        self.views.dedup();
    }

    pub(super) fn join_capture(&mut self, incoming: &Self) {
        if self.occurrences.is_some() || incoming.occurrences.is_some() {
            self.join_occurrence_views(incoming);
        }
        if !self.views.is_empty() || !incoming.views.is_empty() {
            if self.views.is_empty() {
                self.views.extend_from_slice(&self.ids);
            }
            self.views.extend_from_slice(if incoming.views.is_empty() {
                &incoming.ids
            } else {
                &incoming.views
            });
        }
        self.ids.extend_from_slice(&incoming.ids);
        self.sort_capture_ids();
        self.layer_only |= incoming.layer_only;
        self.join_readonly(
            incoming.readonly,
            incoming.readonly_retained,
            incoming.readonly_source,
        );
        if incoming.coverage == Coverage::Partial {
            self.coverage = Coverage::Partial;
        }
        self.may_be_absent |= incoming.may_be_absent;
        merge_alternatives(
            &mut self.alternatives,
            incoming.alternatives.iter().cloned(),
        );
    }

    fn join_occurrence_views(&mut self, incoming: &Self) {
        if !self.occurrences().is_empty() || !incoming.occurrences().is_empty() {
            if self.occurrences().is_empty() {
                AuthoredOccurrences::extend(
                    &mut self.occurrences,
                    resolved_occurrences(&self.ids, self.readonly, &self.alternatives),
                );
            }
            let rows = incoming.occurrences();
            if rows.is_empty() {
                self.extend_occurrences(resolved_occurrences(
                    &incoming.ids,
                    incoming.readonly,
                    &incoming.alternatives,
                ));
            } else {
                self.extend_occurrences(rows.iter().cloned());
            }
        }
    }

    fn join_readonly(&mut self, readonly: bool, retained: bool, source: Option<usize>) {
        if !readonly {
            return;
        }
        self.readonly = true;
        // Keep a name paired with the restriction it explains. Across alternatives, prefer a
        // proven read-only stored edge over an inherited allocation restriction.
        if retained == self.readonly_retained {
            self.readonly_source = self.readonly_source.into_iter().chain(source).min();
        } else if retained {
            self.readonly_retained = true;
            self.readonly_source = source;
        }
    }
}

/// A restriction on the cell itself, independent of the loaded referent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super::super) enum CellRestriction {
    Inherited(usize),
    Retained(usize),
}

impl CellRestriction {
    pub(in super::super::super) fn source(self) -> usize {
        match self {
            Self::Inherited(source) | Self::Retained(source) => source,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(in super::super::super) struct AccessRoute {
    pub local: usize,
    pub projected: bool,
}

/// Resolve the storage first; only an observation needs to follow the final cell's payload.
#[derive(Debug, Clone)]
pub(in super::super::super) struct PlaceResolution {
    pub address: AddressSet,
    pub traversal: SmallSet<CellId>,
    pub traversal_coverage: Coverage,
    pub content: Option<ResolvedPlace>,
    wrapper_readonly_source: Option<usize>,
    holder_restriction: Option<CellRestriction>,
    pub route: AccessRoute,
    terminal_projection: Option<(ResolvedPlace, FieldKey)>,
    projected_origins: SmallSet<Origin>,
    base_owner: Option<WrapperId>,
}

impl PlaceResolution {
    pub(in super::super::super) fn wrapper_readonly_source(&self) -> Option<usize> {
        self.wrapper_readonly_source
    }

    pub(in super::super::super) fn cell_restriction(&self) -> Option<CellRestriction> {
        self.wrapper_readonly_source
            .map(CellRestriction::Inherited)
            .or(self.holder_restriction)
    }

    pub(in super::super::super) fn final_projection(&self) -> Option<(&ResolvedPlace, FieldKey)> {
        self.terminal_projection
            .as_ref()
            .map(|(holders, key)| (holders, *key))
    }

    /// An occurrence participating as an actual write target is not an independent loan.
    pub(in super::super::super) fn names_terminal_slot(&self, slot: WrapperId) -> bool {
        !self.route.projected && self.address.cells().contains(&CellId::Slot(slot))
    }

    /// The definite slot through which the holder was reached, including through links.
    pub(in super::super::super) fn projection_owner(&self) -> Option<WrapperId> {
        if self.route.projected && self.base_owner.is_some() {
            return self.base_owner;
        }
        if self.address.coverage != Coverage::Complete
            || !self.route.projected
                && self
                    .address
                    .cells()
                    .iter()
                    .any(|cell| matches!(cell, CellId::Slot(_)))
        {
            return None;
        }
        let origins = self.projected_origins.as_slice();
        let owner = origins.first()?.owner?;
        origins
            .iter()
            .all(|origin| origin.owner == Some(owner))
            .then_some(owner)
    }

    pub(in super::super::super) fn captured_origin(&self) -> Option<Origin> {
        match self.projected_origins.as_slice() {
            [origin] if self.address.definite().is_some() => Some(*origin),
            _ => None,
        }
    }

    pub(in super::super::super) fn projected_holder_route(&self, actor: usize) -> Option<bool> {
        let mut matches = self
            .projected_origins
            .as_slice()
            .iter()
            .filter(|origin| !origin.wrapper.is_call_owned() && origin.wrapper.local == actor);
        Some(matches.next()?.isolated && matches.all(|origin| origin.isolated))
    }
}

impl BorrowState {
    pub(in super::super::super) fn resolve_cells(&self, local: usize) -> AddressSet {
        self.resolve_wrapper(WrapperId::current(local), false, &[])
            .addresses
    }

    pub(in super::super::super) fn resolve_alias_cells(&self, local: usize) -> AddressSet {
        self.resolve_wrapper(WrapperId::current(local), true, &[])
            .addresses
    }

    pub(super) fn resolve_wrapper(
        &self,
        wrapper: WrapperId,
        aliases_only: bool,
        local_mutable: &[bool],
    ) -> ResolvedCells {
        let readonly = |wrapper: WrapperId| {
            (!wrapper.is_call_owned() && local_mutable.get(wrapper.local) == Some(&false))
                .then_some(wrapper.local)
        };
        let permission_origin = |owner: WrapperId| {
            if owner.is_call_owned() {
                wrapper.local
            } else {
                owner.local
            }
        };
        let Some(row) = self.binding_row(wrapper) else {
            return self.implicit_slot(wrapper, aliases_only, readonly(wrapper));
        };
        let mut active = FxHashSet::default();
        let mut completed: FxHashMap<_, ResolvedCells> = FxHashMap::default();
        let mut parents = Vec::new();
        let mut frame = self.resolution_frame(row, aliases_only, readonly(wrapper));
        loop {
            increment_frontend_counter(FrontendCounter::BorrowRetirementWrapperRows);
            if let Some(alt) = frame.alternatives.next() {
                let cell = match alt.target {
                    BindingTarget::OwnSlot if frame.aliases_only => continue,
                    BindingTarget::OwnSlot => CellId::Slot(frame.wrapper),
                    BindingTarget::Link(source) => {
                        if !alt.writable {
                            frame
                                .result
                                .readonly_source
                                .get_or_insert(permission_origin(frame.wrapper));
                        }
                        if let Some(suffix) = completed.get(&source) {
                            frame.result.include(suffix);
                        } else if let Some(row) = self.binding_row(source) {
                            if source != wrapper && active.insert(source) {
                                parents.push(frame);
                                frame = self.resolution_frame(row, false, readonly(source));
                            } else {
                                // Cutting a backedge must not suppress a different route to this row.
                                frame.result.addresses.coverage = Coverage::Partial;
                                frame.result.cyclic = true;
                            }
                        } else {
                            frame.result.include(&self.implicit_slot(
                                source,
                                false,
                                readonly(source),
                            ));
                        }
                        continue;
                    }
                    BindingTarget::Projected(holder, key) => {
                        if let Some(origin) = alt.origin {
                            frame.result.projected_origins.insert(origin);
                        }
                        if !alt.writable {
                            frame
                                .result
                                .readonly_source
                                .get_or_insert(permission_origin(frame.wrapper));
                        }
                        CellId::Projected(holder, key)
                    }
                };
                frame.result.addresses.cells.insert(cell);
                continue;
            }

            let suffix = frame.result;
            if let Some(parent) = parents.pop() {
                let suffix_wrapper = frame.wrapper;
                active.remove(&suffix_wrapper);
                frame = parent;
                frame.result.include(&suffix);
                if !suffix.cyclic {
                    // Completed suffixes exclude the restrictions of their incoming routes.
                    completed.insert(suffix_wrapper, suffix);
                }
            } else {
                let mut result = suffix;
                if !result.prior {
                    result.addresses.certify_current_cell(self);
                }
                return result;
            }
        }
    }

    fn implicit_slot(
        &self,
        wrapper: WrapperId,
        aliases_only: bool,
        readonly_source: Option<usize>,
    ) -> ResolvedCells {
        let init = self.current_wrapper_init(wrapper);
        ResolvedCells {
            addresses: {
                let mut addresses = AddressSet::from_cells(
                    (!aliases_only && !Self::implicit_binding_alternatives(init).is_empty())
                        .then_some(CellId::Slot(wrapper)),
                    Self::wrapper_coverage(init, None),
                )
                .with_singleton_proof();
                // A missing Current binding is uninitialised, not an unmodelled address.
                addresses.all_candidates_known = wrapper.age == WrapperAge::Current;
                addresses
            },
            projected_origins: SmallSet::Empty,
            readonly_source,
            cyclic: false,
            prior: !wrapper.is_singleton(),
        }
    }

    fn resolution_frame<'a>(
        &self,
        row: &'a BindingRow,
        aliases_only: bool,
        readonly_source: Option<usize>,
    ) -> ResolutionFrame<'a> {
        let wrapper = row.wrapper;
        ResolutionFrame {
            wrapper,
            alternatives: row.alts.as_slice().iter(),
            result: ResolvedCells {
                addresses: {
                    let mut addresses = AddressSet::from_cells(
                        [],
                        Self::wrapper_coverage(
                            self.current_wrapper_init(wrapper),
                            Some(row.coverage),
                        ),
                    );
                    addresses.all_candidates_known = row.coverage == Coverage::Complete;
                    addresses.routes.clone_from(&row.routes);
                    addresses.holder_views.clone_from(&row.holder_views);
                    addresses
                },
                projected_origins: SmallSet::Empty,
                readonly_source,
                cyclic: false,
                prior: !wrapper.is_singleton(),
            },
            aliases_only,
        }
    }

    pub(in super::super::super) fn projected_cell_is_exact(
        &self,
        holder: AllocId,
        key: FieldKey,
    ) -> bool {
        key.is_named_cell() && self.alloc_singular(holder)
    }

    /// Follow only lazy predecessor provenance, never explicit stores made after entry.
    pub(in super::super::super) fn permission_entry_ancestor<T>(
        &self,
        mut id: AllocId,
        mut lookup: impl FnMut(AllocId) -> Option<T>,
    ) -> Option<(T, bool)> {
        if let Some(entry) = lookup(id) {
            return Some((entry, true));
        }
        let mut table = self.layer.table.borrow_mut();
        if let AllocBase::Old(local, _) | AllocBase::Departed(local) = table.base(id) {
            id = table.rebase(id, AllocBase::Root(local), true);
            if let Some(entry) = lookup(id) {
                return Some((entry, true));
            }
        }
        while let Some((parent, _)) = table.parent(id) {
            if let Some(entry) = lookup(parent) {
                return Some((entry, false));
            }
            id = parent;
        }
        None
    }

    pub(in super::super::super) fn first_immutable_alloc_origin(
        &self,
        ids: &[AllocId],
        local_mutable: &[bool],
    ) -> Option<usize> {
        if ids.is_empty() {
            return None;
        }
        let table = self.layer.table.borrow();
        ids.iter()
            .filter_map(|&id| base_local(table.base(id)))
            .find(|&origin| !local_mutable[origin])
    }

    /// Allocations a binding holds, and whether only layer facts name them.
    pub(in super::super::super) fn local_alloc_ids(
        &self,
        local_index: usize,
    ) -> (Vec<AllocId>, bool) {
        let resolved = self.resolve_local_allocs(local_index);
        (resolved.ids, resolved.layer_only)
    }

    /// A whole link loads its terminal cell; a projected location loads the retained holder.
    pub(in super::super::super) fn resolve_local_allocs(&self, local: usize) -> ResolvedPlace {
        let addresses = self.resolve_cells(local);
        self.resolve_local_allocs_from_cells(local, &addresses, &[])
    }

    pub(in super::super::super) fn capture_jump_value(
        &self,
        local: usize,
        scalar: bool,
        force_allocation: bool,
    ) -> Option<CapturedValue> {
        let has_payload = self.has_value_alternatives();
        let has_binding = self.has_layer_binding(local);
        if !has_payload && !has_binding && !force_allocation {
            return None;
        }
        let addresses = self.resolve_cells(local);
        if scalar && has_payload {
            let alternatives = self.scalar_cell_alternatives(Some(local), &addresses);
            if !alternatives.is_empty() {
                return Some(
                    CapturedValue {
                        alternatives,
                        ..CapturedValue::default()
                    }
                    .into_scalar(),
                );
            }
        }
        if has_binding || force_allocation || !scalar {
            let resolved = self.resolve_local_allocs_from_cells(local, &addresses, &[]);
            if !has_binding && !force_allocation && resolved.alternatives.is_empty() {
                return None;
            }
            let readonly = resolved.readonly && (has_binding || !force_allocation);
            Some(CapturedValue {
                values: resolved
                    .ids
                    .into_iter()
                    .map(|id| StoredValue {
                        id,
                        writable: !readonly,
                    })
                    .collect(),
                views: if force_allocation && !has_binding {
                    Vec::new()
                } else {
                    resolved.views
                },
                alternatives: resolved.alternatives,
                occurrences: if force_allocation && !has_binding {
                    None
                } else {
                    resolved.occurrences
                },
            })
        } else {
            None
        }
    }

    fn resolve_local_allocs_from_cells(
        &self,
        local: usize,
        addresses: &AddressSet,
        local_mutable: &[bool],
    ) -> ResolvedPlace {
        if let Some(entry) = self.layer.observation(local) {
            return ResolvedPlace {
                ids: entry.values.iter().map(|value| value.id).collect(),
                views: entry.views.clone(),
                layer_only: true,
                readonly: entry.readonly || entry.values.iter().any(|value| !value.writable),
                readonly_retained: false,
                readonly_source: None,
                coverage: Coverage::Complete,
                may_be_absent: false,
                alternatives: observed_alternatives(entry, addresses),
                occurrences: self
                    .layer
                    .observation_occurrences(local)
                    .map(|rows| Box::new(AuthoredOccurrences(rows.to_vec()))),
            };
        }
        self.load_address_contents(addresses, Some(local), local_mutable)
    }

    pub(in super::super::super) fn resolve_captured_allocs(
        &self,
        addresses: &AddressSet,
        actor: Option<usize>,
    ) -> ResolvedPlace {
        self.load_address_contents(addresses, actor, &[])
    }

    fn load_address_contents(
        &self,
        addresses: &AddressSet,
        actor: Option<usize>,
        local_mutable: &[bool],
    ) -> ResolvedPlace {
        if self.has_authored_occurrences() {
            return self.load_authored_address_contents(addresses, actor, local_mutable);
        }
        let mut result = ResolvedPlace {
            ids: Vec::new(),
            views: Vec::new(),
            layer_only: false,
            readonly: false,
            readonly_retained: false,
            readonly_source: None,
            coverage: addresses.may_coverage(),
            may_be_absent: addresses.coverage == Coverage::Partial
                && addresses.may_coverage() == Coverage::Complete,
            alternatives: Vec::new(),
            occurrences: None,
        };
        for &cell in addresses.cells() {
            let mut value = match cell {
                CellId::Slot(slot) => {
                    let (mut ids, mut readonly) = (Vec::new(), false);
                    for value in self.slot_values(slot) {
                        ids.push(value.id);
                        readonly |= !value.writable;
                    }
                    ResolvedPlace {
                        ids,
                        views: self.layer.sharing.bindings(slot).collect(),
                        layer_only: !self.layer.bound_of(slot).is_empty()
                            || slot.age != WrapperAge::Current,
                        readonly,
                        readonly_retained: false,
                        readonly_source: None,
                        coverage: Coverage::Complete,
                        may_be_absent: false,
                        alternatives: self.layer.contents(cell).to_vec(),
                        occurrences: None,
                    }
                }
                CellId::Projected(holder, key) => {
                    let views = addresses.holder_views();
                    let views = if views.is_empty() {
                        Vec::new()
                    } else {
                        let table = self.layer.table.borrow();
                        views
                            .iter()
                            .copied()
                            .filter(|&view| self.layer.views_may_share(&table, holder, view, false))
                            .collect()
                    };
                    let mut projected = ResolvedPlace {
                        ids: vec![holder],
                        views,
                        layer_only: true,
                        readonly: false,
                        readonly_retained: false,
                        readonly_source: None,
                        coverage: Coverage::Complete,
                        may_be_absent: false,
                        alternatives: Vec::new(),
                        occurrences: None,
                    };
                    for deps in addresses.routes_to(cell) {
                        projected.alternatives.push(ValueAlt {
                            kind: ValueKind::Allocation(StoredValue {
                                id: holder,
                                writable: true,
                            }),
                            deps: deps.clone(),
                        });
                    }
                    self.step_resolved_projection::<false>(
                        &mut projected,
                        key,
                        local_mutable,
                        false,
                        None,
                    );
                    projected
                }
            };
            if !value.alternatives.is_empty() || !result.alternatives.is_empty() {
                if result.alternatives.is_empty() && !result.ids.is_empty() {
                    result.alternatives =
                        compact_alternatives(result.ids.iter().map(|&id| StoredValue {
                            id,
                            writable: !result.readonly,
                        }));
                }
                if value.alternatives.is_empty() {
                    value.alternatives =
                        compact_alternatives(value.ids.iter().map(|&id| StoredValue {
                            id,
                            writable: !value.readonly,
                        }));
                }
                merge_alternatives(&mut result.alternatives, value.alternatives);
            }
            if result.views.is_empty() && result.ids.is_empty() {
                result.views = value.views;
            } else if !result.views.is_empty() || !value.views.is_empty() {
                if result.views.is_empty() {
                    result.views.extend_from_slice(&result.ids);
                }
                if value.views.is_empty() {
                    result.views.extend_from_slice(&value.ids);
                } else {
                    result.views.append(&mut value.views);
                }
            }
            if result.ids.is_empty() {
                result.ids = value.ids;
            } else {
                result.ids.append(&mut value.ids);
            }
            result.layer_only |= value.layer_only;
            result.join_readonly(
                value.readonly,
                value.readonly_retained,
                value.readonly_source,
            );
            if value.coverage == Coverage::Partial {
                result.coverage = Coverage::Partial;
            }
            result.may_be_absent |= value.may_be_absent;
        }
        if addresses.may_coverage() == Coverage::Partial
            && let Some(local) = actor
            && self.locals[local].init != Init::No
        {
            let mut table = self.layer.table.borrow_mut();
            result.ids.extend(
                self.locals[local]
                    .value_roots
                    .iter_ones()
                    .map(|root| table.root(root)),
            );
        }
        if !result.alternatives.is_empty() && result.coverage == Coverage::Partial {
            merge_alternatives(
                &mut result.alternatives,
                [ValueAlt::plain(ValueKind::Unknown)],
            );
        }
        result.ids.sort_unstable();
        result.ids.dedup();
        result.views.sort_unstable();
        result.views.dedup();
        result
    }

    // Keep occurrence pairing out of the validator's ordinary I2 load loop.
    #[inline(never)]
    fn load_authored_address_contents(
        &self,
        addresses: &AddressSet,
        actor: Option<usize>,
        local_mutable: &[bool],
    ) -> ResolvedPlace {
        let mut result = ResolvedPlace {
            ids: Vec::new(),
            views: Vec::new(),
            layer_only: false,
            readonly: false,
            readonly_retained: false,
            readonly_source: None,
            coverage: addresses.may_coverage(),
            may_be_absent: addresses.coverage == Coverage::Partial
                && addresses.may_coverage() == Coverage::Complete,
            alternatives: Vec::new(),
            occurrences: None,
        };
        for &cell in addresses.cells() {
            let mut value = match cell {
                CellId::Slot(slot) => {
                    let (mut ids, mut readonly) = (Vec::new(), false);
                    for value in self.slot_values(slot) {
                        ids.push(value.id);
                        readonly |= !value.writable;
                    }
                    ResolvedPlace {
                        ids,
                        views: self.layer.sharing.bindings(slot).collect(),
                        layer_only: !self.layer.bound_of(slot).is_empty()
                            || slot.age != WrapperAge::Current,
                        readonly,
                        readonly_retained: false,
                        readonly_source: None,
                        coverage: Coverage::Complete,
                        may_be_absent: false,
                        alternatives: self.layer.contents(cell).to_vec(),
                        occurrences: None,
                    }
                }
                CellId::Projected(holder, key) => {
                    let views = addresses.holder_views();
                    let views = if views.is_empty() {
                        Vec::new()
                    } else {
                        let table = self.layer.table.borrow();
                        views
                            .iter()
                            .copied()
                            .filter(|&view| self.layer.views_may_share(&table, holder, view, false))
                            .collect()
                    };
                    let mut projected = ResolvedPlace {
                        ids: vec![holder],
                        views,
                        layer_only: true,
                        readonly: false,
                        readonly_retained: false,
                        readonly_source: None,
                        coverage: Coverage::Complete,
                        may_be_absent: false,
                        alternatives: Vec::new(),
                        occurrences: None,
                    };
                    for deps in addresses.routes_to(cell) {
                        projected.alternatives.push(ValueAlt {
                            kind: ValueKind::Allocation(StoredValue {
                                id: holder,
                                writable: true,
                            }),
                            deps: deps.clone(),
                        });
                    }
                    if let [view] = projected.views.as_slice() {
                        let view = *view;
                        AuthoredOccurrences::extend(
                            &mut projected.occurrences,
                            resolved_occurrences(
                                &projected.ids,
                                projected.readonly,
                                &projected.alternatives,
                            )
                            .map(|mut row| {
                                row.view = Some(view);
                                row
                            }),
                        );
                    }
                    self.step_resolved_projection::<true>(
                        &mut projected,
                        key,
                        local_mutable,
                        false,
                        None,
                    );
                    projected
                }
            };
            if matches!(cell, CellId::Slot(_)) {
                let routes = addresses.routes_to(cell);
                let occurrences = self.boundary_cell_occurrences(cell);
                if routes.clone().next().is_none() {
                    value.extend_occurrences(occurrences.iter().cloned().enumerate().map(
                        |(index, mut row)| {
                            row.seeded = false;
                            row.read_from = Some((cell, index));
                            row
                        },
                    ));
                } else {
                    value.extend_occurrences(routes.flat_map(|loans| {
                        occurrences
                            .iter()
                            .cloned()
                            .enumerate()
                            .map(move |(index, mut row)| {
                                row.seeded = false;
                                row.read_from = Some((cell, index));
                                row.value = inherit_dependencies(row.value, loans);
                                row
                            })
                    }));
                }
            }
            result.join_occurrence_views(&value);
            if !value.alternatives.is_empty() || !result.alternatives.is_empty() {
                if result.alternatives.is_empty() && !result.ids.is_empty() {
                    result.alternatives =
                        compact_alternatives(result.ids.iter().map(|&id| StoredValue {
                            id,
                            writable: !result.readonly,
                        }));
                }
                if value.alternatives.is_empty() {
                    value.alternatives =
                        compact_alternatives(value.ids.iter().map(|&id| StoredValue {
                            id,
                            writable: !value.readonly,
                        }));
                }
                merge_alternatives(&mut result.alternatives, value.alternatives);
            }
            if result.views.is_empty() && result.ids.is_empty() {
                result.views = value.views;
            } else if !result.views.is_empty() || !value.views.is_empty() {
                if result.views.is_empty() {
                    result.views.extend_from_slice(&result.ids);
                }
                if value.views.is_empty() {
                    result.views.extend_from_slice(&value.ids);
                } else {
                    result.views.append(&mut value.views);
                }
            }
            if result.ids.is_empty() {
                result.ids = value.ids;
            } else {
                result.ids.append(&mut value.ids);
            }
            result.layer_only |= value.layer_only;
            result.join_readonly(
                value.readonly,
                value.readonly_retained,
                value.readonly_source,
            );
            if value.coverage == Coverage::Partial {
                result.coverage = Coverage::Partial;
            }
            result.may_be_absent |= value.may_be_absent;
        }
        if addresses.may_coverage() == Coverage::Partial
            && let Some(local) = actor
            && self.locals[local].init != Init::No
        {
            let mut table = self.layer.table.borrow_mut();
            result.ids.extend(
                self.locals[local]
                    .value_roots
                    .iter_ones()
                    .map(|root| table.root(root)),
            );
        }
        if !result.alternatives.is_empty() && result.coverage == Coverage::Partial {
            merge_alternatives(
                &mut result.alternatives,
                [ValueAlt::plain(ValueKind::Unknown)],
            );
        }
        if result.coverage == Coverage::Partial && !result.occurrences().is_empty() {
            result.extend_occurrences(std::iter::once(ValueAlt::plain(ValueKind::Unknown).into()));
        }
        result.ids.sort_unstable();
        result.ids.dedup();
        result.views.sort_unstable();
        result.views.dedup();
        result
    }

    /// Resolve wrapper links and consume the contents of each prefix, never the final cell.
    pub(in super::super::super) fn resolve_place_path(
        &self,
        local: usize,
        local_mutable: &[bool],
        keys: impl IntoIterator<Item = FieldKey>,
    ) -> PlaceResolution {
        self.resolve_place_from_wrapper(WrapperId::current(local), local_mutable, keys)
    }

    pub(in super::super::super) fn resolve_place_wrapper(
        &self,
        wrapper: WrapperId,
        local_mutable: &[bool],
    ) -> PlaceResolution {
        self.resolve_place_from_wrapper(wrapper, local_mutable, [])
    }

    pub(in super::super::super) fn resolve_place_wrappers(
        &self,
        wrappers: &[WrapperId],
        local_mutable: &[bool],
    ) -> Option<PlaceResolution> {
        let (&first, remaining) = wrappers.split_first()?;
        let mut joined = self.resolve_place_wrapper(first, local_mutable);
        for &wrapper in remaining {
            let next = self.resolve_place_wrapper(wrapper, local_mutable);
            joined.address.join_capture(&next.address);
            for &origin in next.projected_origins.as_slice() {
                joined.projected_origins.insert(origin);
            }
            joined.wrapper_readonly_source = joined
                .wrapper_readonly_source
                .into_iter()
                .chain(next.wrapper_readonly_source)
                .min();
            // Whole-wrapper resolution has no traversed projection or holder permission yet.
            if joined.base_owner != next.base_owner {
                joined.base_owner = None;
            }
        }
        Some(joined)
    }

    fn resolve_place_from_wrapper(
        &self,
        wrapper: WrapperId,
        local_mutable: &[bool],
        keys: impl IntoIterator<Item = FieldKey>,
    ) -> PlaceResolution {
        let local = wrapper.local;
        let binding = self.resolve_wrapper(wrapper, false, local_mutable);
        let mut address = binding.addresses;
        let base_owner = match address.definite() {
            Some(CellId::Slot(slot)) => Some(slot),
            _ => None,
        };
        let mut traversal = SmallSet::Empty;
        let mut traversal_coverage = Coverage::Complete;
        let mut terminal_projection = None;
        for key in keys {
            for &cell in address.cells() {
                traversal.insert(cell);
            }
            if address.may_coverage() == Coverage::Partial {
                traversal_coverage = Coverage::Partial;
            }
            let mut holders =
                self.load_path_cell(local, &address, terminal_projection, local_mutable);
            self.mark_alloc_provenance_readonly(local_mutable, &mut holders);
            address = self.project_addresses(&holders, key);
            terminal_projection = Some((holders, key));
        }
        let holder_restriction = terminal_projection.as_ref().and_then(|(holders, _)| {
            let source = holders.readonly_source.unwrap_or(local);
            holders.readonly.then_some(if holders.readonly_retained {
                CellRestriction::Retained(source)
            } else {
                CellRestriction::Inherited(source)
            })
        });
        PlaceResolution {
            address,
            traversal,
            traversal_coverage,
            content: None,
            wrapper_readonly_source: binding.readonly_source,
            holder_restriction,
            route: AccessRoute {
                local,
                projected: terminal_projection.is_some(),
            },
            projected_origins: binding.projected_origins,
            base_owner,
            terminal_projection,
        }
    }

    pub(in super::super::super) fn capture_holder_views(
        &self,
        address: &mut AddressSet,
        views: &[AllocId],
        occurrences: &[ViewedValue],
    ) {
        if !occurrences.is_empty() {
            if occurrences.iter().all(|row| row.view.is_some()) {
                address.holder_views =
                    HolderViews(occurrences.iter().filter_map(|row| row.view).collect());
            }
            return;
        }
        if !views.is_empty() {
            let table = self.layer.table.borrow();
            if table.has_entry_views
                && views.iter().all(|&id| {
                    id != AllocId::EMPTY && matches!(table.base(id), AllocBase::EntryView(_))
                })
            {
                address.holder_views = HolderViews::tracked(views);
            }
        }
    }

    fn project_addresses(&self, holders: &ResolvedPlace, key: FieldKey) -> AddressSet {
        let mut address = AddressSet::from_cells(
            holders
                .ids
                .iter()
                .map(|&holder| CellId::Projected(holder, key)),
            if holders.ids.is_empty() {
                Coverage::Partial
            } else {
                holders.holder_coverage()
            },
        );
        if holders.ids.len() == 1 {
            address.certify_current_cell(self);
        }
        address.all_candidates_known = holders.coverage == Coverage::Complete;
        self.capture_holder_views(&mut address, &holders.views, holders.occurrences());
        if holders.alternatives.iter().any(|alt| !alt.deps.is_empty()) {
            for alt in &holders.alternatives {
                match alt.kind {
                    ValueKind::Allocation(value) => {
                        address
                            .routes
                            .push((CellId::Projected(value.id, key), alt.deps.clone()));
                    }
                    ValueKind::Unknown if !alt.deps.is_empty() => {
                        address.routes.extend(
                            holders
                                .ids
                                .iter()
                                .map(|&holder| (CellId::Projected(holder, key), alt.deps.clone())),
                        );
                    }
                    _ => {}
                }
            }
            address.routes.sort_unstable();
            address.routes.dedup();
        }
        address
    }

    pub(in super::super::super) fn capture_scalar_projection(
        &self,
        holders: &ResolvedPlace,
        key: FieldKey,
    ) -> CapturedValue {
        if !self.has_value_alternatives() && holders.alternatives.is_empty() {
            return CapturedValue::default();
        }
        let address = self.project_addresses(holders, key);
        let alternatives = self.scalar_cell_alternatives(None, &address);
        CapturedValue {
            alternatives,
            ..CapturedValue::default()
        }
        .into_scalar()
    }

    /// Scalar observations need the cell, but cannot contribute an allocation alternative.
    pub(in super::super::super) fn load_place_content(
        &self,
        place: &mut PlaceResolution,
        local_mutable: &[bool],
        scalar: bool,
    ) {
        if place.content.is_none() {
            place.content = Some(if scalar {
                let mut result = ResolvedPlace::from_values(&[], Vec::new());
                if self.has_value_alternatives() || !place.address.retained_routes().is_empty() {
                    let local = (!place.route.projected).then_some(place.route.local);
                    result.alternatives = self.scalar_cell_alternatives(local, &place.address);
                }
                place.terminal_projection = None;
                result
            } else {
                self.load_path_cell(
                    place.route.local,
                    &place.address,
                    place.terminal_projection.take(),
                    local_mutable,
                )
            });
        }
    }

    fn scalar_cell_alternatives(
        &self,
        local: Option<usize>,
        address: &AddressSet,
    ) -> ValueAlternatives {
        if let Some(entry) = local.and_then(|local| self.layer.observation(local)) {
            return observed_alternatives(entry, address);
        }
        let mut alternatives = Vec::new();
        let mut plain = false;
        let mut absent = false;
        for &cell in address.cells() {
            let group = self.layer.contents(cell);
            let implicit_kind = match cell {
                CellId::Projected(holder, key)
                    if self
                        .layer
                        .edges
                        .group(holder, key)
                        .iter()
                        .any(|edge| edge.held == AllocId::EMPTY) =>
                {
                    ValueKind::Absent
                }
                _ => ValueKind::Scalar,
            };
            let before = alternatives.len();
            for deps in address.routes_to(cell) {
                if group.is_empty() {
                    alternatives.push(ValueAlt {
                        kind: implicit_kind,
                        deps: deps.clone(),
                    });
                } else {
                    alternatives.extend(
                        group
                            .iter()
                            .cloned()
                            .map(|alt| inherit_dependencies(alt, deps)),
                    );
                }
            }
            if alternatives.len() == before {
                if group.is_empty() {
                    plain |= implicit_kind == ValueKind::Scalar;
                    absent |= implicit_kind == ValueKind::Absent;
                }
                alternatives.extend_from_slice(group);
            }
        }
        if !alternatives.is_empty() {
            if plain {
                alternatives.push(ValueAlt::plain(ValueKind::Scalar));
            }
            if absent {
                alternatives.push(ValueAlt::plain(ValueKind::Absent));
            }
            if address.coverage == Coverage::Partial {
                alternatives.push(ValueAlt::plain(ValueKind::Unknown));
            }
            alternatives.sort_unstable();
            alternatives.dedup();
        }
        alternatives
    }

    fn load_path_cell(
        &self,
        local: usize,
        address: &AddressSet,
        projection: Option<(ResolvedPlace, FieldKey)>,
        local_mutable: &[bool],
    ) -> ResolvedPlace {
        if let Some((mut holders, key)) = projection {
            self.step_resolved(&mut holders, key, local_mutable);
            holders
        } else {
            self.resolve_local_allocs_from_cells(local, address, local_mutable)
        }
    }

    /// The path into the value and the value's own origin both constrain mutation.
    pub(in super::super::super) fn mark_alloc_provenance_readonly(
        &self,
        local_mutable: &[bool],
        resolved: &mut ResolvedPlace,
    ) {
        if !resolved.readonly_retained
            && resolved.readonly_source.is_none()
            && let Some(origin) = self.first_immutable_alloc_origin(&resolved.ids, local_mutable)
        {
            resolved.readonly = true;
            resolved.readonly_source = Some(origin);
        }
    }

    /// Advance `resolved` through one field.
    pub(in super::super::super) fn step_resolved(
        &self,
        resolved: &mut ResolvedPlace,
        key: FieldKey,
        local_mutable: &[bool],
    ) {
        if self.has_authored_occurrences() {
            self.step_resolved_projection::<true>(resolved, key, local_mutable, false, None);
        } else {
            self.step_resolved_projection::<false>(resolved, key, local_mutable, false, None);
        }
    }

    pub(in super::super::super) fn step_collection_member(
        &self,
        resolved: &mut ResolvedPlace,
        local_mutable: &[bool],
        lookup: bool,
    ) {
        let loan = lookup.then(|| resolved.holder_coverage());
        if self.has_authored_occurrences() {
            self.step_resolved_projection::<true>(
                resolved,
                FieldKey::Elem,
                local_mutable,
                true,
                loan,
            );
        } else {
            self.step_resolved_projection::<false>(
                resolved,
                FieldKey::Elem,
                local_mutable,
                true,
                loan,
            );
        }
    }

    fn step_resolved_projection<const AUTHORED: bool>(
        &self,
        resolved: &mut ResolvedPlace,
        key: FieldKey,
        local_mutable: &[bool],
        member_on_success: bool,
        loan: Option<Coverage>,
    ) {
        let mut table = self.layer.table.borrow_mut();
        let may_have_refilled_family =
            |table: &AllocTable, holder, edges: &[Edge], values: &[ValueAlt]| {
                Self::family_records_empty(edges, values) && !table.is_exact_family_holder(holder)
            };
        if !resolved.alternatives.is_empty()
            || !self.layer.contents.is_empty()
                && resolved.ids.iter().any(|&holder| {
                    !self
                        .layer
                        .contents(CellId::Projected(holder, key))
                        .is_empty()
                })
        {
            let mut alternatives = Vec::new();
            for &holder in &resolved.ids {
                let group = self.layer.contents(CellId::Projected(holder, key));
                let parents = &resolved.alternatives;
                // Ordinary projections with explicit contents don't need the edge group.
                let edges = if group.is_empty() || member_on_success {
                    self.layer.edges.group(holder, key)
                } else {
                    &[]
                };
                if (group.is_empty() && edges.is_empty())
                    || member_on_success && may_have_refilled_family(&table, holder, edges, group)
                {
                    // Use the implicit child for an unrecorded member or a member that could
                    // have been inserted through an alias of this symbolic path.
                    let child = ValueAlt::plain(ValueKind::Allocation(StoredValue {
                        id: table.child(holder, key),
                        writable: true,
                    }));
                    append_projected_alternatives(
                        &mut alternatives,
                        parents,
                        holder,
                        std::iter::once(child),
                    );
                } else if !group.is_empty() {
                    append_projected_alternatives(
                        &mut alternatives,
                        parents,
                        holder,
                        group.iter().cloned(),
                    );
                } else {
                    append_projected_alternatives(
                        &mut alternatives,
                        parents,
                        holder,
                        edges.iter().map(Edge::value_alternative),
                    );
                }
            }
            alternatives.extend(
                resolved
                    .alternatives
                    .iter()
                    .filter(|alt| matches!(alt.kind, ValueKind::Unknown | ValueKind::Absent))
                    .cloned(),
            );
            alternatives.sort_unstable();
            alternatives.dedup();
            resolved.alternatives = alternatives;
        }
        let views = if self.layer.sharing.is_empty() {
            Vec::new()
        } else {
            self.layer
                .project_views(&mut table, &resolved.ids, &resolved.views, key)
        };
        if AUTHORED {
            let mut occurrences =
                self.project_occurrences(resolved, key, &mut table, member_on_success, loan);
            occurrences.sort_unstable();
            occurrences.dedup();
            resolved.occurrences =
                (!occurrences.is_empty()).then(|| Box::new(AuthoredOccurrences(occurrences)));
        }
        let mut next = Vec::with_capacity(resolved.ids.len());
        for holder in resolved.ids.drain(..) {
            let group = self.layer.edges.group(holder, key);
            if group.is_empty()
                || member_on_success
                    && may_have_refilled_family(
                        &table,
                        holder,
                        group,
                        self.value_cell(CellId::Projected(holder, key)),
                    )
            {
                next.push(table.child(holder, key));
                continue;
            }
            resolved.layer_only = true;
            for edge in group {
                if edge.held == AllocId::EMPTY {
                    resolved.may_be_absent = true;
                    continue;
                }
                if !edge.writable && !resolved.readonly {
                    resolved.readonly = true;
                    resolved.readonly_retained = true;
                    resolved.readonly_source = base_local(table.base(edge.held))
                        .filter(|local| !local_mutable.get(*local).copied().unwrap_or(true));
                }
                next.push(edge.held);
            }
        }
        next.sort_unstable();
        next.dedup();
        resolved.ids = next;
        resolved.views = views;
    }

    #[inline(never)]
    fn project_occurrences(
        &self,
        resolved: &ResolvedPlace,
        key: FieldKey,
        table: &mut AllocTable,
        member_on_success: bool,
        loan: Option<Coverage>,
    ) -> Vec<ViewedValue> {
        let Some(authored) = self.layer.extras.authored() else {
            return Vec::new();
        };
        if resolved.occurrences().is_empty()
            && !resolved
                .ids
                .iter()
                .any(|&holder| authored.cells.contains_key(&CellId::Projected(holder, key)))
        {
            return Vec::new();
        }
        let mut children = Vec::new();
        for &holder in &resolved.ids {
            let cell = CellId::Projected(holder, key);
            let explicit = self.layer.contents(cell);
            let edges = self.layer.edges.group(holder, key);
            let rows = self.boundary_cell_occurrences(cell);
            let mut append = |children: &mut Vec<ViewedValue>, parent: Option<&ViewedValue>| {
                let mut add = |mut row: ViewedValue| {
                    if let Some(parent) = parent {
                        if row.seeded {
                            row.view = parent
                                .view
                                .and_then(|view| authored.projections.get(&(view, key)).copied());
                        }
                        if matches!(parent.value.kind, ValueKind::Allocation(value) if !value.writable)
                        {
                            row.restrict_permission();
                        }
                        row.value = inherit_dependencies(row.value, &parent.value.deps);
                        row.derivation = row.derivation.or(parent.derivation);
                    }
                    if parent.is_none() && row.seeded {
                        row.view = None;
                    }
                    if let Some(coverage) = loan {
                        if row.value.kind == ValueKind::Absent {
                            return;
                        }
                        let receiver = parent.and_then(|parent| parent.view).unwrap_or(holder);
                        row.value = inherit_dependencies(
                            row.value,
                            &[ReceiverDependency {
                                entries: SmallSet::One(receiver),
                                coverage,
                            }],
                        );
                    }
                    row.seeded = false;
                    children.push(row);
                };
                if member_on_success
                    && Self::family_records_empty(edges, explicit)
                    && !table.is_exact_family_holder(holder)
                {
                    let id = table.child(holder, key);
                    add(
                        ValueAlt::plain(ValueKind::Allocation(StoredValue { id, writable: true }))
                            .into(),
                    );
                } else if !rows.is_empty() {
                    for (index, mut row) in rows.iter().cloned().enumerate() {
                        row.read_from = Some((cell, index));
                        add(row);
                    }
                } else if !explicit.is_empty() {
                    explicit
                        .iter()
                        .cloned()
                        .map(ViewedValue::from)
                        .for_each(add);
                } else if !edges.is_empty() {
                    edges
                        .iter()
                        .map(Edge::value_alternative)
                        .map(ViewedValue::from)
                        .for_each(add);
                } else {
                    let id = table.child(holder, key);
                    add(
                        ValueAlt::plain(ValueKind::Allocation(StoredValue { id, writable: true }))
                            .into(),
                    );
                }
            };
            let mut parents = resolved.occurrences().iter().filter(|row| {
                matches!(row.value.kind, ValueKind::Allocation(value) if value.id == holder)
            }).peekable();
            if parents.peek().is_none() {
                append(&mut children, None);
            } else {
                for parent in parents {
                    append(&mut children, Some(parent));
                }
            }
        }
        children.extend(
            resolved
                .occurrences()
                .iter()
                .filter(|row| {
                    matches!(row.value.kind, ValueKind::Absent | ValueKind::Unknown)
                        && !(loan.is_some() && row.value.kind == ValueKind::Absent)
                })
                .cloned(),
        );
        children
    }

    /// Recover stored scalar provenance before adding this route's loans.
    pub(in super::super::super) fn scalar_cell_preimages<'a>(
        &'a self,
        cell: CellId,
        address: &'a AddressSet,
        observed: &'a ValueAlt,
    ) -> impl Iterator<Item = usize> + 'a {
        let routes = address.routes_to(cell);
        let implicit = routes.clone().next().is_none();
        self.value_cell(cell)
            .iter()
            .enumerate()
            .filter_map(move |(index, stored)| {
                if stored.kind.scalar() != observed.kind {
                    return None;
                }
                let same_dependencies = if implicit {
                    stored.deps == observed.deps
                } else {
                    routes.clone().any(|extra| {
                        stored
                            .deps
                            .iter()
                            .chain(extra)
                            .all(|dep| observed.deps.contains(dep))
                            && observed
                                .deps
                                .iter()
                                .all(|dep| stored.deps.contains(dep) || extra.contains(dep))
                    })
                };
                same_dependencies.then_some(index)
            })
    }
}
