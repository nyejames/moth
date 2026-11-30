//! Author only the binding transitions justified by the reaching assignment.

use super::cell::CellDemand;
use super::{
    BindingDemand, Certificate, DemandBuilder, Destination, DispatchFrontier, IndexedPlace,
    IndexedSite, InlineVec, Origin, ResultDemand, Wanted, Writer,
};
use crate::compiler_frontend::analysis::borrow_checker::return_alias::demand::BindingEvidence;
use crate::compiler_frontend::analysis::borrow_checker::return_alias::index::{
    Input, ReachingDefinition,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::statement::{
    AssignmentRoute, AssignmentSource, assignment_source,
};
use crate::compiler_frontend::hir::expression_store::HirProjection;
use crate::compiler_frontend::hir::expressions::HirExpressionKind;
use crate::compiler_frontend::hir::ids::{BlockId, HirValueId, LocalId};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::instrumentation::AuthoredCounter;
use crate::compiler_frontend::public_call_summary::PublicCallParameterAccess;
use crate::compiler_frontend::public_call_summary::{CallField, typed};
use rustc_hash::FxHashMap;
use std::collections::BTreeMap;
use typed::{
    BindingPost, CellPort, CellPost, Derivation, EntryPort, ExportPort, ObjectRef, PathAccess,
    Permission, PermissionRequirement, PermissionTarget, PortId, Post, RetainedRoute, SupportId,
    ValueRef,
    guard::{Guard, Literal, Predicate, Role},
    lane::Lane,
};

pub(super) type Demands = BTreeMap<SupportId, InlineVec<(Destination, Wanted)>>;

pub(super) struct BoundaryWrites {
    cells: BTreeMap<SupportId, BTreeMap<CellPort, IndexedPlace>>,
    projected: Vec<(PortId, Write)>,
    edits: FxHashMap<LocalId, Vec<Write>>,
    bindings: BTreeMap<LocalId, BindingEdit>,
    live: BTreeMap<IndexedSite, LiveAcquisition>,
    roles: BTreeMap<SupportId, Vec<PortId>>,
    pub permissions: Vec<(IndexedSite, PermissionRequirement)>,
    pub retained_values: Vec<(IndexedSite, HirValueId)>,
}

struct Write {
    site: IndexedSite,
    target: IndexedPlace,
    input: Input,
    route: WriteRoute,
}

#[derive(Clone, Copy)]
enum WriteRoute {
    Direct { acquisition: Option<PortId> },
    Through { owner: PortId, slot: bool },
    PendingProjection,
    // An outgoing cell is fixed at entry; a load uses the spelling that
    // selected that cell at the store. A rebased edge need not name a live load.
    FrozenProjection { load: bool },
    ProjectedSpelling,
}

struct BindingEdit {
    site: IndexedSite,
    source: HirPlace,
    owner: PortId,
    input: Input,
    support: SupportId,
    pin_holder: Option<IndexedPlace>,
    post: BindingPost,
    private: Option<(LocalId, ExportPort)>,
}

pub(super) struct LiveAcquisition {
    local: LocalId,
    input: Input,
    cases: Vec<LiveCase>,
}

pub(super) struct LiveCase {
    pub(super) reach: Lane,
    slot: bool,
    clear: bool,
    aliases: Vec<IndexedPlace>,
    bindings: InlineVec<LiveBinding>,
    cuts: Vec<usize>,
    predecessor: Origin,
}

#[derive(Clone, Copy)]
enum LiveBinding {
    Pin,
    Prefix(Option<usize>),
}

impl LiveAcquisition {
    pub(super) fn cases(&self) -> &[LiveCase] {
        &self.cases
    }

    fn affects(&self, place: &IndexedPlace, cell: bool) -> bool {
        self.local == place.local && (!cell || place.path.is_empty())
            || self.cases.iter().any(|case| {
                case.aliases.iter().any(|alias| {
                    alias.local == place.local
                        && if cell {
                            alias.path == place.path
                        } else {
                            place.path.starts_with(&alias.path)
                        }
                })
            })
    }

    pub(super) fn substitute(
        &self,
        writes: &BoundaryWrites,
        builder: &DemandBuilder<'_, '_>,
        case: &LiveCase,
        last: usize,
        writers: &[(usize, Writer)],
        uses: InlineVec<Wanted>,
    ) -> Option<Vec<InlineVec<Wanted>>> {
        let mut rows = vec![uses];
        for &(column, writer) in writers {
            if !matches!(writer, Writer::Live(site) if site.1 == last) {
                continue;
            }
            let cell = match &rows[0][column] {
                Wanted::EntryCell(place) => Some(place.clone()),
                Wanted::CellSuffix(demand) => demand.native_place().cloned(),
                _ => None,
            };
            if let Some(place) = cell {
                let clear = case.clear && place.local == self.local;
                if !clear && !case.aliases.contains(&place) {
                    continue;
                }
                let edit = if clear {
                    Edit::Clear
                } else {
                    Edit::Set(self.input)
                };
                for row in &mut rows {
                    if !clear && case.slot {
                        CellDemand::weak_native(
                            row,
                            column,
                            place.clone(),
                            builder.native_cell_replacement(&place, edit)?,
                        )?;
                    } else if matches!(row[column], Wanted::CellSuffix(_)) {
                        builder.apply_cell_writer(row, column, edit)?;
                    } else {
                        row[column] = builder.native_cell_replacement(&place, edit)?;
                    }
                }
                continue;
            }
            if matches!(
                rows[0][column],
                Wanted::EntryBinding(_) | Wanted::BindingSuffix(_)
            ) {
                let rewrite = |row: &mut InlineVec<Wanted>, binding| match binding {
                    LiveBinding::Pin => writes
                        .defer_binding_pin(row, column, &case.cuts)?
                        .then_some(()),
                    LiveBinding::Prefix(prefix) => {
                        row[column] = BindingDemand::after_native(
                            &row[column],
                            self.local,
                            prefix,
                            &case.cuts,
                        )?;
                        Some(())
                    }
                };
                let width = rows.len();
                let mut bindings = case.bindings.iter().copied();
                let first = bindings.next()?;
                for binding in bindings {
                    for index in 0..width {
                        let mut alternate = rows[index].clone();
                        rewrite(&mut alternate, binding)?;
                        rows.push(alternate);
                    }
                }
                for row in &mut rows[..width] {
                    rewrite(row, first)?;
                }
                continue;
            }
            let choices: InlineVec<_> = match &rows[0][column] {
                Wanted::Value(ResultDemand::Place(place)) | Wanted::Bypassed(place) => {
                    let mut choices = InlineVec::Empty;
                    if place.local == self.local && case.slot {
                        choices.push(Wanted::Value(self.input.predecessor(&place.path)?));
                    }
                    for alias in &case.aliases {
                        let path = if place.local == self.local {
                            Some(place.path.as_ref())
                        } else if alias.local == place.local {
                            place.path.strip_prefix(alias.path.as_ref())
                        } else {
                            None
                        };
                        let Some(path) = path else { continue };
                        choices.push(Wanted::Value(self.input.predecessor(path)?));
                        if case.slot {
                            let retained = IndexedPlace {
                                local: alias.local,
                                path: alias.path.iter().chain(path).copied().collect(),
                            };
                            choices.push(Wanted::Value(ResultDemand::Place(retained)));
                        }
                    }
                    choices
                }
                _ => InlineVec::Empty,
            };
            let mut choices = choices.into_iter();
            if let Some(first) = choices.next() {
                let width = rows.len();
                for choice in choices {
                    for index in 0..width {
                        let mut alternate = rows[index].clone();
                        alternate[column] = choice.clone();
                        rows.push(alternate);
                    }
                }
                for row in &mut rows[..width] {
                    row[column] = first.clone();
                }
            }
        }
        for row in &mut rows {
            let operand = row.len();
            row.push(Wanted::EntryBinding(self.local));
            row.push(Wanted::BindingCheck {
                operand,
                expected: Box::new(case.predecessor.clone()),
            });
        }
        Some(rows)
    }
}

pub(super) enum AuthoredReadRoute {
    Unchanged,
    Retargeted(IndexedPlace),
    Mixed(IndexedPlace),
}

#[derive(Clone, Copy)]
pub(super) enum Edit {
    Set(Input),
    Clear,
}

impl BoundaryWrites {
    fn record_write(
        &mut self,
        owners: &[SupportId],
        location: (PortId, CellPort),
        write: Write,
        prefix: Option<Lane>,
    ) {
        let (port, cell) = location;
        let guard = match write.route {
            WriteRoute::Direct { .. } | WriteRoute::FrozenProjection { .. } => Guard::default(),
            WriteRoute::Through { owner, slot } => {
                Guard::new([(Predicate::Role(owner, Role::Slot), slot)]).unwrap()
            }
            WriteRoute::PendingProjection | WriteRoute::ProjectedSpelling => unreachable!(),
        };
        self.permissions.push((
            write.site,
            PermissionRequirement {
                target: PermissionTarget::Cell(port),
                guard,
                prefix,
            },
        ));
        self.cells
            .entry(owners[port.0 as usize])
            .or_default()
            .insert(cell, write.target.clone());
        self.index_write(write);
    }

    fn index_write(&mut self, write: Write) {
        let writes = self.edits.entry(write.target.local).or_default();
        let next = writes.partition_point(|prior| prior.site <= write.site);
        writes.insert(next, write);
    }

    pub(super) fn extend_demands(&self, groups: &mut Demands) {
        for (&support, cells) in &self.cells {
            let group = groups.entry(support).or_default();
            for (cell, place) in cells {
                group.push((
                    Destination::Cell(cell.clone()),
                    Wanted::EntryCell(place.clone()),
                ));
            }
        }
        for (&local, binding) in &self.bindings {
            let group = groups.entry(binding.support).or_default();
            group.push((Destination::Binding(local), Wanted::EntryBinding(local)));
            if let Some((source, _)) = &binding.private {
                group.push((
                    Destination::PrivateSlot(local),
                    Wanted::Value(super::ResultDemand::Place(IndexedPlace {
                        local: *source,
                        path: Box::default(),
                    })),
                ));
            }
        }
    }

    pub(super) fn visit_roles(
        &self,
        support: SupportId,
        mut visit: impl FnMut(Guard) -> Option<()>,
    ) -> Option<()> {
        fn visit_cases(
            roles: &[PortId],
            tests: &mut Vec<Literal>,
            visit: &mut impl FnMut(Guard) -> Option<()>,
        ) -> Option<()> {
            let Some((&port, remaining)) = roles.split_first() else {
                return visit(Guard::new(tests.iter().copied())?);
            };
            // The two alias roles have the same authored operation: use one
            // explicit complement of the slot test, rather than three cases.
            for slot in [false, true] {
                tests.push((Predicate::Role(port, Role::Slot), slot));
                visit_cases(remaining, tests, visit)?;
                tests.pop();
            }
            Some(())
        }
        visit_cases(
            self.roles.get(&support).map_or(&[], Vec::as_slice),
            &mut Vec::new(),
            &mut visit,
        )
    }

    fn is_slot(guard: &Guard, port: PortId) -> bool {
        guard
            .literals()
            .contains(&(Predicate::Role(port, Role::Slot), true))
    }

    pub(super) fn live(&self, site: IndexedSite) -> &LiveAcquisition {
        &self.live[&site]
    }

    pub(super) fn live_before(
        &self,
        place: &IndexedPlace,
        before: IndexedSite,
        cell: bool,
    ) -> Option<IndexedSite> {
        self.live
            .range((before.0, 0)..before)
            .rev()
            .find_map(|(&site, live)| live.affects(place, cell).then_some(site))
    }

    pub(super) fn binding_writer(
        &self,
        local: LocalId,
        guard: &Guard,
        before: IndexedSite,
    ) -> Option<Writer> {
        let binding = self.bindings.get(&local)?;
        if precedes(binding.site, before) && self.live.contains_key(&binding.site) {
            Some(Writer::Live(binding.site))
        } else {
            self.acquisition(local, guard, before).map(Writer::Acquire)
        }
    }

    pub(super) fn defer_binding_pin(
        &self,
        row: &mut InlineVec<Wanted>,
        column: usize,
        inherited: &[usize],
    ) -> Option<bool> {
        let local = match &row[column] {
            Wanted::EntryBinding(local) => *local,
            Wanted::BindingSuffix(demand) => demand.acquisition()?,
            _ => return Some(false),
        };
        let Some(holder) = &self.bindings.get(&local)?.pin_holder else {
            return Some(false);
        };
        let operand = row.len();
        // This holder load starts at the assignment, not at the outgoing
        // observation of the binding. The RHS's terminal payload is irrelevant
        // to a Slot acquisition.
        row[column] = BindingDemand::capture_pin(&row[column], local, operand, inherited)?;
        row.push(Wanted::Value(ResultDemand::Place(holder.clone())));
        Some(true)
    }

    fn captured_binding(
        &self,
        local: LocalId,
        builder: &DemandBuilder<'_, '_>,
        value: ValueRef,
    ) -> Option<BindingPost> {
        let BindingPost::Projected(CellPort::Edge(_, field), mut route) =
            self.bindings.get(&local)?.post.clone()
        else {
            return None;
        };
        let typed::ValueSource::Allocation(ObjectRef::Entry(holder)) = value.source else {
            return None;
        };
        let (_, cell) = builder.frozen_projected_cell(holder, field)?;
        if value.access.restriction == Some(Permission::ReadOnly) {
            route.access.restriction = Some(Permission::ReadOnly);
        }
        route.dependencies = value.dependencies;
        Some(BindingPost::Projected(cell, route))
    }

    pub(super) fn resolve_binding_pins(
        &self,
        builder: &DemandBuilder<'_, '_>,
        dispatches: &mut DispatchFrontier,
        uses: &mut [Wanted],
    ) -> Option<()> {
        for column in 0..uses.len() {
            let Wanted::BindingSuffix(demand) = &uses[column] else {
                continue;
            };
            let Some((local, operand)) = demand.pending_pin() else {
                continue;
            };
            if !uses[operand].resolved()
                || matches!(uses[operand], Wanted::Source(Origin::Dispatch(..)))
            {
                continue;
            }
            let wanted = std::mem::replace(&mut uses[operand], Wanted::Source(Origin::Preserve));
            let value = builder.dispatch_operand_value(dispatches, wanted)?;
            let post = self.captured_binding(local, builder, value)?;
            let key = binding_certificate(dispatches, Certificate::Binding(post));
            let Wanted::BindingSuffix(demand) = &mut uses[column] else {
                unreachable!();
            };
            demand.captured(key);
        }
        Some(())
    }

    pub(super) fn acquisition(
        &self,
        local: LocalId,
        guard: &Guard,
        before: IndexedSite,
    ) -> Option<IndexedSite> {
        let binding = self.bindings.get(&local)?;
        (Self::is_slot(guard, binding.owner) && precedes(binding.site, before))
            .then_some(binding.site)
    }

    pub(super) fn private_is_exposed(&self, local: LocalId, post: &Post) -> bool {
        let owner = ObjectRef::Entry(self.bindings[&local].owner);
        post.bindings.iter().any(|(object, _)| *object == owner)
    }

    pub(super) fn edits(
        &self,
        place: &IndexedPlace,
        guard: &Guard,
        before: IndexedSite,
        entry_cell: bool,
    ) -> Option<Writer> {
        self.edits
            .get(&place.local)?
            .iter()
            .rev()
            .find_map(|write| {
                let reaches = if entry_cell {
                    !matches!(write.route, WriteRoute::ProjectedSpelling) && write.target == *place
                } else {
                    !matches!(write.route, WriteRoute::FrozenProjection { load: false })
                        && (!write.target.path.is_empty()
                            || matches!(write.route, WriteRoute::Through { .. }))
                        && place.path.starts_with(&write.target.path)
                };
                if !reaches || !precedes(write.site, before) || self.live.contains_key(&write.site)
                {
                    return None;
                }
                let edit = match write.route {
                    WriteRoute::PendingProjection => {
                        return Some(Writer::PendingProjection(write.site));
                    }
                    WriteRoute::Direct {
                        acquisition: Some(port),
                    } if Self::is_slot(guard, port) => Edit::Clear,
                    WriteRoute::Through { owner, slot }
                        if !guard
                            .literals()
                            .contains(&(Predicate::Role(owner, Role::Slot), slot)) =>
                    {
                        return None;
                    }
                    _ => Edit::Set(write.input),
                };
                Some(Writer::Store(write.site, edit, write.target.path.len()))
            })
    }
}

impl DemandBuilder<'_, '_> {
    pub(super) fn authored_boundary_writes(
        &mut self,
        owners: &[SupportId],
    ) -> Option<BoundaryWrites> {
        let mut result = BoundaryWrites {
            cells: BTreeMap::new(),
            projected: Vec::new(),
            edits: FxHashMap::default(),
            bindings: BTreeMap::new(),
            live: BTreeMap::new(),
            roles: BTreeMap::new(),
            permissions: Vec::new(),
            retained_values: Vec::new(),
        };
        for &(at, place, input) in &self.snapshot.writes {
            let destination = if self.parameter_indices.contains_key(&place.root) {
                self.place_path(place, &[])
            } else {
                if !place.projections.is_empty() {
                    return AuthoredCounter::WriteLocalProjection.unsupported();
                }
                if !self.snapshot.alias_locals.contains_key(&place.root) {
                    continue;
                }
                let definitions = self
                    .snapshot
                    .definitions
                    .get(&place.root)
                    .or_else(|| AuthoredCounter::WriteLocalDefinitions.unsupported())?;
                let bindings = self.reaching_bindings(place.root, at, definitions);
                if bindings
                    .iter()
                    .all(|binding| matches!(binding, BindingEvidence::OwnSlot(_)))
                {
                    continue;
                }
                // A dynamic link follows the source wrapper at the write, a
                // projected binding retains the holder at acquisition. Do not
                // reinterpret a joined set of possible routes as a strong write.
                let [
                    BindingEvidence::Alias {
                        acquisition,
                        entry_slot: false,
                    },
                ] = &*bindings
                else {
                    return AuthoredCounter::WriteLocalBindingJoin.unsupported();
                };
                if !self.unchanged_entry_route(acquisition.source) {
                    return AuthoredCounter::WriteLocalBindingRoute.unsupported();
                }
                self.place_path(acquisition.source, &[])
            };
            let Some(Input::Value(value)) = input else {
                return AuthoredCounter::WriteInput.unsupported();
            };
            let source = if destination.local == place.root {
                assignment_source(&self.checker.module.expressions, &place, value, false)
            } else {
                AssignmentSource::Value
            };
            if matches!(source, AssignmentSource::SelfPlace) {
                continue;
            }
            let original_location = self
                .authored_location(&destination)
                .or_else(|| AuthoredCounter::WriteLocation.unsupported())?;
            let mut acquisition = None;
            if destination.local == place.root {
                if let Some(binding) = result.bindings.get(&place.root) {
                    // Replay follows a live wrapper link or the captured
                    // address of a pin. Name the current cell only through
                    // this straight-line reaching acquisition.
                    if !place.projections.is_empty()
                        || !precedes(binding.site, at)
                        || !self.unchanged_entry_route(binding.source)
                        || !self.parameter_is_writable(binding.source.root)
                    {
                        return AuthoredCounter::WriteThroughRoute.unsupported();
                    }
                    let linked = self.place_path(binding.source, &[]);
                    let (linked_port, linked_cell) = self
                        .authored_location(&linked)
                        .or_else(|| AuthoredCounter::WriteThroughLocation.unsupported())?;
                    let (original_port, _) = &original_location;
                    let owner = binding.owner;
                    if owners[linked_port.0 as usize] != binding.support
                        || owners[original_port.0 as usize] != binding.support
                    {
                        return AuthoredCounter::WriteThroughSupport.unsupported();
                    }
                    result.record_write(
                        owners,
                        (linked_port, linked_cell),
                        Write {
                            site: at,
                            target: linked,
                            input: Input::Value(value),
                            route: WriteRoute::Through { owner, slot: true },
                        },
                        None,
                    );
                    result.record_write(
                        owners,
                        original_location,
                        Write {
                            site: at,
                            target: destination,
                            input: Input::Value(value),
                            route: WriteRoute::Through { owner, slot: false },
                        },
                        None,
                    );
                    result.retained_values.push((at, value));
                    continue;
                }
                if let AssignmentSource::Place(source) = source {
                    let binding = self
                        .author_binding(at, place.root, source, Input::Value(value), owners)
                        .or_else(|| AuthoredCounter::WriteAcquire.unsupported())?;
                    let owner = binding.owner;
                    if let Some(port) = self
                        .authored_location(&self.place_path(source, &[]))
                        .map(|(port, _)| port)
                        && binding.pin_holder.is_none()
                        && self.parameter_is_writable(source.root)
                    {
                        result.permissions.push((
                            at,
                            PermissionRequirement {
                                target: PermissionTarget::Cell(port),
                                guard: Guard::new([(Predicate::Role(owner, Role::Slot), true)])
                                    .unwrap(),
                                prefix: None,
                            },
                        ));
                    }
                    result.roles.entry(binding.support).or_default().push(owner);
                    result.bindings.insert(place.root, binding);
                    acquisition = Some(owner);
                }
            }
            let write = Write {
                site: at,
                target: destination,
                input: Input::Value(value),
                route: WriteRoute::Direct { acquisition },
            };
            if !write.target.path.is_empty()
                && (write.target.path.len() > 1
                    || !self.snapshot.calls.is_empty()
                    || self.snapshot.definitions.contains_key(&write.target.local))
            {
                result.index_write(Write {
                    target: write.target.clone(),
                    route: WriteRoute::PendingProjection,
                    ..write
                });
                result.projected.push((original_location.0, write));
            } else {
                result.record_write(owners, original_location, write, None);
            }
            if !matches!(self.checker.module.expressions.expression(value).kind,
                HirExpressionKind::Load(source) if source == place)
            {
                result.retained_values.push((at, value));
            }
        }
        Some(result)
    }

    pub(super) fn route_projected_writes(
        &mut self,
        writes: &mut BoundaryWrites,
        dispatches: &mut DispatchFrontier,
        owners: &[SupportId],
    ) -> Option<()> {
        let mut pending = std::mem::take(&mut writes.projected);
        pending.sort_unstable_by_key(|(_, write)| {
            (
                std::cmp::Reverse(self.transfer.ranks[&BlockId(write.site.0)]),
                write.site.1,
            )
        });
        for (entry_edge, mut write) in pending {
            let (&field, path) = write.target.path.split_last()?;
            let place = IndexedPlace {
                local: write.target.local,
                path: path.into(),
            };
            let support = owners[entry_edge.0 as usize];
            let selected =
                self.projected_write_holder(writes, dispatches, support, write.site, place)?;
            writes
                .edits
                .get_mut(&write.target.local)?
                .retain(|prior| prior.site != write.site);
            let Some((holder, reach)) = selected else {
                continue;
            };
            let frozen =
                self.binding_alias_cell(&CellPort::Edge(ObjectRef::Entry(holder), field))?;
            let location = self.authored_location(&frozen)?;
            if !self.parameter_is_writable(frozen.local) {
                return AuthoredCounter::WriteFrozenHolder.unsupported();
            }
            if location.0 != entry_edge {
                if self.transfer.recurring.contains(&BlockId(write.site.0)) {
                    // A relocated backedge writer cannot be installed after
                    // other queries in its cycle have already seen it.
                    return AuthoredCounter::WriteRelocatedLoop.unsupported();
                }
                let frozen_holder = IndexedPlace {
                    local: frozen.local,
                    path: frozen.path.split_last()?.1.into(),
                };
                let load = self
                    .projected_write_holder(writes, dispatches, support, write.site, frozen_holder)?
                    .is_some_and(|(loaded, _)| loaded == holder);
                writes.index_write(Write {
                    route: WriteRoute::ProjectedSpelling,
                    ..write
                });
                write = Write {
                    target: frozen,
                    route: WriteRoute::FrozenProjection { load },
                    ..write
                };
            }
            writes.record_write(owners, location, write, Some(reach));
        }
        Some(())
    }

    fn projected_write_holder(
        &mut self,
        writes: &BoundaryWrites,
        dispatches: &mut DispatchFrontier,
        support: SupportId,
        at: IndexedSite,
        holder: IndexedPlace,
    ) -> Option<Option<(PortId, Lane)>> {
        let mut routes = Vec::new();
        writes.visit_roles(support, |guard| {
            self.visit_joint_writers(
                writes,
                dispatches,
                &guard,
                at,
                InlineVec::One(Wanted::Value(ResultDemand::Place(holder.clone()))),
                |reach, row| routes.push((reach, row)),
            )
        })?;
        let congruence = typed::guard::ProjectionCongruence::new(&self.ports);
        let mut selected = None;
        let mut prefix = Lane::Bottom;
        for (reach, row) in routes {
            if !reach.has_compatible_reach(&self.ports, &congruence) {
                continue;
            }
            let InlineVec::One(wanted) = row else {
                return AuthoredCounter::WriteLocation.unsupported();
            };
            let value = self
                .dispatch_operand_value(dispatches, wanted)
                .or_else(|| AuthoredCounter::WriteLocation.unsupported())?;
            let typed::ValueSource::Allocation(ObjectRef::Entry(holder)) = value.source else {
                return AuthoredCounter::WriteLocation.unsupported();
            };
            // A joined holder set does not justify a strong edit to each
            // member. Only an exact captured address is an entry-cell store.
            if selected
                .replace(holder)
                .is_some_and(|prior| prior != holder)
            {
                return AuthoredCounter::WriteJoinedHolder.unsupported();
            }
            prefix = prefix.union(&reach);
        }
        Some(selected.map(|holder| (holder, prefix)))
    }

    pub(super) fn route_live_acquisitions(
        &mut self,
        writes: &mut BoundaryWrites,
        dispatches: &mut DispatchFrontier,
        owners: &[SupportId],
    ) -> Option<()> {
        if !dispatches.has_opaque_binding_writers {
            return Some(());
        }
        let mut order: Vec<_> = writes.bindings.keys().copied().collect();
        order.sort_unstable_by_key(|local| {
            let (block, statement) = writes.bindings[local].site;
            (
                std::cmp::Reverse(self.transfer.ranks[&BlockId(block)]),
                statement,
            )
        });
        for local in order {
            let binding = &writes.bindings[&local];
            let mut predecessors = Vec::new();
            for slot in [false, true] {
                let guard = Guard::new([(Predicate::Role(binding.owner, Role::Slot), slot)])?;
                self.visit_joint_writers(
                    writes,
                    dispatches,
                    &guard,
                    binding.site,
                    InlineVec::One(Wanted::EntryBinding(local)),
                    |reach, uses| {
                        if let InlineVec::One(Wanted::Source(origin)) = uses {
                            predecessors.push((slot, reach, origin));
                        }
                    },
                )?;
            }
            if predecessors
                .iter()
                .all(|(_, _, origin)| matches!(origin, Origin::Preserve))
            {
                continue;
            }
            let site = binding.site;
            let owner = binding.owner;
            let support = binding.support;
            let source = binding.source;
            let input = binding.input;
            let native = if binding.pin_holder.is_some() {
                LiveBinding::Pin
            } else {
                LiveBinding::Prefix(Some(binding_certificate(
                    dispatches,
                    Certificate::Binding(binding.post.clone()),
                )))
            };
            let mut cases = Vec::with_capacity(predecessors.len());
            let own = IndexedPlace {
                local,
                path: Box::default(),
            };
            let mut permissions = BTreeMap::<PortId, Lane>::new();
            for (entry_slot, reach, origin) in predecessors {
                let mut before = Post::default();
                let mut anchors = super::FreshAnchors::default();
                let output = Destination::Binding(local);
                match &origin {
                    Origin::Preserve => {}
                    Origin::Certified(key) => self.publish_certificate(
                        &mut anchors,
                        &mut before,
                        &output,
                        dispatches.certificate(*key),
                    )?,
                    Origin::BindingSuffix(demand) => self.publish_binding_suffix(
                        dispatches,
                        writes,
                        &mut anchors,
                        &mut before,
                        &output,
                        demand,
                    )?,
                    _ => return AuthoredCounter::LivePredecessor.unsupported(),
                }
                let prefix = match before.bindings.as_slice() {
                    [] => None,
                    [(ObjectRef::Entry(port), post)] if *port == owner => Some(post),
                    _ => return AuthoredCounter::LiveBindingShape.unsupported(),
                };
                let was_slot = match prefix {
                    Some(binding) => matches!(binding, BindingPost::OwnSlot),
                    None => entry_slot,
                };
                let slot = was_slot || !before.coverage.clauses().is_empty();
                let mut aliases = Vec::new();
                if !was_slot {
                    aliases.push(match prefix {
                        None => own.clone(),
                        Some(BindingPost::Link(ObjectRef::Entry(port), _)) => {
                            self.binding_alias_place(*port)?
                        }
                        Some(BindingPost::Projected(cell, _)) => self.binding_alias_cell(cell)?,
                        _ => return AuthoredCounter::LiveAliasShape.unsupported(),
                    });
                }
                let mut cuts = Vec::new();
                for clause in before.coverage.clauses() {
                    for &port in &clause.sources.links {
                        if port != owner {
                            aliases.push(self.binding_alias_place(port)?);
                        }
                    }
                    cuts.push(binding_certificate(
                        dispatches,
                        Certificate::Opaque(clause.clone()),
                    ));
                }
                aliases.sort_unstable_by(|left, right| {
                    (&left.local, &left.path).cmp(&(&right.local, &right.path))
                });
                aliases.dedup();
                for alias in &aliases {
                    let (port, cell) = self
                        .authored_location(alias)
                        .or_else(|| AuthoredCounter::LiveAliasLocation.unsupported())?;
                    if owners[port.0 as usize] != support {
                        return AuthoredCounter::LiveAliasSupport.unsupported();
                    }
                    writes
                        .cells
                        .entry(support)
                        .or_default()
                        .insert(cell, alias.clone());
                    super::insert_condition(&mut permissions, port, &reach);
                }
                if slot {
                    if entry_slot {
                        let (port, _) = self.authored_location(&own)?;
                        super::insert_condition(&mut permissions, port, &reach);
                    }
                    if binding.pin_holder.is_none()
                        && self.parameter_is_writable(source.root)
                        && let Some((port, _)) =
                            self.authored_location(&self.place_path(source, &[]))
                    {
                        super::insert_condition(&mut permissions, port, &reach);
                    }
                }
                let mut bindings = InlineVec::Empty;
                if slot {
                    bindings.push(native);
                }
                if !was_slot {
                    bindings.push(LiveBinding::Prefix(prefix.map(|post| {
                        binding_certificate(dispatches, Certificate::Binding(post.clone()))
                    })));
                }
                cases.push(LiveCase {
                    reach,
                    slot,
                    clear: was_slot && entry_slot,
                    aliases,
                    bindings,
                    cuts,
                    predecessor: origin,
                });
            }
            writes.permissions.retain(|(at, _)| *at != site);
            writes
                .permissions
                .extend(permissions.into_iter().map(|(port, reach)| {
                    (
                        site,
                        PermissionRequirement {
                            target: PermissionTarget::Cell(port),
                            guard: Guard::default(),
                            prefix: Some(reach),
                        },
                    )
                }));
            writes.live.insert(
                site,
                LiveAcquisition {
                    local,
                    input,
                    cases,
                },
            );
        }
        Some(())
    }

    pub(super) fn route_pin_permissions(
        &mut self,
        writes: &mut BoundaryWrites,
        dispatches: &mut DispatchFrontier,
    ) -> Option<()> {
        for binding in writes.bindings.values() {
            let Some(holder) = &binding.pin_holder else {
                continue;
            };
            if !self.parameter_is_writable(binding.source.root) {
                continue;
            }
            let BindingPost::Projected(CellPort::Edge(_, field), _) = &binding.post else {
                return AuthoredCounter::PinPermissionShape.unsupported();
            };
            let slot = Guard::new([(Predicate::Role(binding.owner, Role::Slot), true)])?;
            let (guard, live_reach) = match writes.live.get(&binding.site) {
                None => (slot, None),
                Some(live) => (
                    Guard::default(),
                    Some(
                        live.cases()
                            .iter()
                            .filter(|case| case.slot)
                            .fold(Lane::Bottom, |reach, case| reach.union(&case.reach)),
                    ),
                ),
            };
            let mut routes = Vec::new();
            self.visit_joint_writers(
                writes,
                dispatches,
                &guard,
                binding.site,
                InlineVec::One(Wanted::Value(ResultDemand::Place(holder.clone()))),
                |reach, row| routes.push((reach, row)),
            )?;
            let congruence = typed::guard::ProjectionCongruence::new(&self.ports);
            for (reach, row) in routes {
                let reach = match &live_reach {
                    Some(acquires) => super::and_reach(acquires, reach),
                    None => reach,
                };
                if !reach.has_compatible_reach(&self.ports, &congruence) {
                    continue;
                }
                let InlineVec::One(wanted) = row else {
                    return AuthoredCounter::PinPermissionWidth.unsupported();
                };
                let value = self
                    .dispatch_operand_value(dispatches, wanted)
                    .or_else(|| AuthoredCounter::PinPermissionValue.unsupported())?;
                // Replay checks permission only for a writable acquisition.
                // An earlier replacement can install a shared holder beneath
                // the writable syntactic root.
                if value.access.restriction == Some(Permission::ReadOnly) {
                    continue;
                }
                let typed::ValueSource::Allocation(ObjectRef::Entry(holder)) = value.source else {
                    return AuthoredCounter::PinPermissionSource.unsupported();
                };
                let (port, _) = self.frozen_projected_cell(holder, *field)?;
                writes.permissions.push((
                    binding.site,
                    PermissionRequirement {
                        target: PermissionTarget::Cell(port),
                        guard: Guard::default(),
                        prefix: Some(reach),
                    },
                ));
            }
        }
        Some(())
    }

    pub(super) fn binding_alias_place(&self, port: PortId) -> Option<IndexedPlace> {
        Some(match self.ports[port.0 as usize] {
            EntryPort::Wrapper(formal)
            | EntryPort::Immediate(formal)
            | EntryPort::Terminal(formal) => IndexedPlace {
                local: self.snapshot.function.params[formal],
                path: Box::default(),
            },
            EntryPort::Edge(holder, field) => {
                self.binding_alias_cell(&CellPort::Edge(ObjectRef::Entry(holder), field))?
            }
            _ => return None,
        })
    }

    pub(super) fn binding_alias_cell(&self, cell: &CellPort) -> Option<IndexedPlace> {
        match cell {
            CellPort::Terminal(port) | CellPort::Slot(ObjectRef::Entry(port)) => {
                self.binding_alias_place(*port)
            }
            CellPort::Edge(ObjectRef::Entry(holder), field) => {
                let EntryPort::Value { parameter, path } = &self.ports[holder.0 as usize] else {
                    return None;
                };
                Some(IndexedPlace {
                    local: self.snapshot.function.params[*parameter],
                    path: path.iter().copied().chain([*field]).collect(),
                })
            }
            _ => None,
        }
    }

    pub(super) fn route_authored_read(
        &mut self,
        writes: &BoundaryWrites,
        guard: &Guard,
        before: IndexedSite,
        place: &IndexedPlace,
    ) -> Option<AuthoredReadRoute> {
        let Some(binding) = writes.bindings.get(&place.local) else {
            return Some(AuthoredReadRoute::Unchanged);
        };
        if writes.live.contains_key(&binding.site) {
            return Some(AuthoredReadRoute::Unchanged);
        }
        if !BoundaryWrites::is_slot(guard, binding.owner) {
            return Some(AuthoredReadRoute::Unchanged);
        }
        let mixed = if binding.site.0 == before.0 {
            if !precedes(binding.site, before) {
                return Some(AuthoredReadRoute::Unchanged);
            }
            false
        } else {
            // `author_binding` admits ordinary updates in one non-recurring
            // block only. A writer at/after this acquisition therefore
            // proves that the slot took the pin; a bypass keeps its old route.
            let mut acquired = false;
            let mut bypassed = false;
            let definitions = self.snapshot.definitions.get(&place.local)?;
            for writer in self.reaching(place.local, before, definitions) {
                match writer {
                    ReachingDefinition::Input(site, _)
                        if site.operation.0 == binding.site.0
                            && site.operation.1 >= binding.site.1 =>
                    {
                        acquired = true;
                    }
                    ReachingDefinition::Input(..) | ReachingDefinition::Entry => bypassed = true,
                    ReachingDefinition::Cleared(_) => return None,
                }
            }
            match (acquired, bypassed) {
                (true, false) => false,
                (false, true) => return Some(AuthoredReadRoute::Unchanged),
                (true, true) => true,
                (false, false) => return None,
            }
        };
        if !self.unchanged_entry_route(binding.source) && binding.private.is_none() {
            return None;
        }
        // A pin fixes the address, not the payload loaded at acquisition.
        // A link follows the live wrapper. With an unchanged route, both
        // resolve to this place at the current use.
        let source = self.place_path(binding.source, &place.path);
        Some(if mixed {
            AuthoredReadRoute::Mixed(source)
        } else {
            AuthoredReadRoute::Retargeted(source)
        })
    }

    pub(super) fn authored_port(&self, port: EntryPort) -> Option<PortId> {
        self.ports
            .iter()
            .position(|entry| *entry == port)
            .map(|at| PortId(at as u32))
    }

    pub(super) fn frozen_projected_cell(
        &self,
        holder: PortId,
        field: CallField,
    ) -> Option<(PortId, CellPort)> {
        if field.is_collapsed()
            || !matches!(&self.ports[holder.0 as usize], EntryPort::Value { path, .. }
                if path.iter().all(|step| !step.is_collapsed()))
        {
            return None;
        }
        let port = self.authored_port(EntryPort::Edge(holder, field));
        #[cfg(feature = "benchmark_counters")]
        if port.is_none() {
            use crate::compiler_frontend::instrumentation::{
                FrontendCounter, add_frontend_counter,
            };
            add_frontend_counter(FrontendCounter::BorrowAuthoredPinUnmappedEdge, 1);
        }
        Some((port?, CellPort::Edge(ObjectRef::Entry(holder), field)))
    }

    pub(super) fn authored_location(&self, place: &IndexedPlace) -> Option<(PortId, CellPort)> {
        let formal = *self.parameter_indices.get(&place.local)?;
        match place.path.split_last() {
            None => {
                let port = self.authored_port(EntryPort::Terminal(formal))?;
                Some((port, CellPort::Terminal(port)))
            }
            Some((&field, holder))
                if !field.is_collapsed() && holder.iter().all(|step| !step.is_collapsed()) =>
            {
                let holder = self.authored_port(EntryPort::Value {
                    parameter: formal,
                    path: holder.into(),
                })?;
                Some((
                    self.authored_port(EntryPort::Edge(holder, field))?,
                    CellPort::Edge(ObjectRef::Entry(holder), field),
                ))
            }
            Some(_) => None,
        }
    }

    fn parameter_is_writable(&self, local: LocalId) -> bool {
        self.parameter_indices
            .get(&local)
            .is_some_and(|&parameter| {
                self.checker.public_call_summaries[&self.snapshot.function.id].parameters[parameter]
                    .access
                    == PublicCallParameterAccess::Mutable
            })
    }

    fn unchanged_entry_route(&self, source: HirPlace) -> bool {
        match AssignmentRoute::for_source(source) {
            AssignmentRoute::Link => {
                self.parameter_indices.contains_key(&source.root)
                    && !self.snapshot.definitions.contains_key(&source.root)
            }
            AssignmentRoute::Pin => self.unchanged_entry_pin(source),
        }
    }

    pub(in super::super) fn unchanged_entry_pin(&self, source: HirPlace) -> bool {
        AssignmentRoute::for_source(source) == AssignmentRoute::Pin
            && self.parameter_indices.contains_key(&source.root)
            && !self.snapshot.definitions.contains_key(&source.root)
            && matches!(
                self.checker
                    .module
                    .expressions
                    .projections(source.projections),
                [HirProjection::Field(_)]
            )
    }

    fn author_binding(
        &mut self,
        site: IndexedSite,
        dest: LocalId,
        source: HirPlace,
        input: Input,
        owners: &[SupportId],
    ) -> Option<BindingEdit> {
        if self.transfer.recurring.contains(&BlockId(site.0))
            || source.root == dest
            || self
                .snapshot
                .definitions
                .get(&dest)?
                .iter()
                .any(|(writer, _)| {
                    writer.operation.0 != site.0
                        || writer.successor.is_some()
                        || writer.defines_binding
                })
        {
            return None;
        }
        let formal = self.parameter_indices[&dest];
        let owner = self.authored_port(EntryPort::Wrapper(formal))?;
        let mut access = PathAccess {
            restriction: Some(Permission::Writable),
            derived_from: None,
        };
        let mut private = None;
        let target = if let Some(&source_formal) = self.parameter_indices.get(&source.root) {
            let source_owner = self.authored_port(EntryPort::Wrapper(source_formal))?;
            if AssignmentRoute::for_source(source) == AssignmentRoute::Link {
                ObjectRef::Entry(source_owner)
            } else {
                if self.snapshot.definitions.contains_key(&source.root) {
                    return None;
                }
                let projected = self.place_path(source, &[]);
                let (_, holder) = projected.path.split_last()?;
                access.derived_from = Some(Derivation::Entry(source_owner));
                if !self.parameter_is_writable(source.root) {
                    access.restriction = Some(Permission::ReadOnly);
                }
                let (_, cell) = self.authored_location(&projected)?;
                return Some(BindingEdit {
                    site,
                    source,
                    input,
                    owner,
                    support: owners[owner.0 as usize],
                    pin_holder: Some(IndexedPlace {
                        local: source.root,
                        path: holder.into(),
                    }),
                    private,
                    post: BindingPost::Projected(
                        cell,
                        RetainedRoute {
                            access,
                            dependencies: Vec::new(),
                        },
                    ),
                });
            }
        } else {
            if AssignmentRoute::for_source(source) != AssignmentRoute::Link
                || self.snapshot.definitions.get(&source.root)?.len() != 1
                || self.snapshot.alias_locals.contains_key(&source.root)
                || self.transfer.local_regions[self.transfer.local_indices[&source.root]]
                    != self.transfer.local_regions[self.transfer.local_indices[&dest]]
            {
                return None;
            }
            let key = ExportPort::Binding(formal);
            let object = ObjectRef::Exact(key.clone());
            access.derived_from = Some(Derivation::Retained(object.clone().into()));
            private = Some((source.root, key));
            object
        };
        Some(BindingEdit {
            site,
            source,
            input,
            owner,
            support: owners[owner.0 as usize],
            pin_holder: None,
            private,
            post: BindingPost::Link(
                target,
                RetainedRoute {
                    access,
                    dependencies: Vec::new(),
                },
            ),
        })
    }

    pub(super) fn publish_authored_binding(
        &self,
        writes: &BoundaryWrites,
        local: LocalId,
        post: &mut Post,
    ) {
        let binding = &writes.bindings[&local];
        post.bindings
            .push((ObjectRef::Entry(binding.owner), binding.post.clone()));
    }

    pub(super) fn publish_private_slot(
        &self,
        writes: &BoundaryWrites,
        local: LocalId,
        value: ValueRef,
        post: &mut Post,
    ) -> Option<()> {
        let (_, anchor) = writes.bindings[&local].private.as_ref()?;
        let object = ObjectRef::Exact(anchor.clone());
        let ty = self.checker.local_types[&local];
        let identity = self.checker.project_type(ty)?;
        post.retained.push((object.clone(), Some(identity)));
        post.bindings.push((object.clone(), BindingPost::OwnSlot));
        post.cells
            .push((CellPort::Slot(object), CellPost::Replace(vec![Some(value)])));
        Some(())
    }
}

fn binding_certificate(frontier: &mut DispatchFrontier, certificate: Certificate) -> usize {
    let Wanted::Source(Origin::Certified(key)) = frontier.intern(certificate) else {
        unreachable!("intern always returns a certificate key");
    };
    key
}

fn precedes(writer: IndexedSite, before: IndexedSite) -> bool {
    writer.0 == before.0 && writer.1 < before.1
}
