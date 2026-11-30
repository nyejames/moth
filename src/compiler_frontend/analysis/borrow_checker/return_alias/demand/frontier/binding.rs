//! Author only the binding transitions justified by the reaching assignment.

use super::{DemandBuilder, Destination, IndexedPlace, IndexedSite, InlineVec, Wanted};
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
use crate::compiler_frontend::public_call_summary::PublicCallParameterAccess;
use crate::compiler_frontend::public_call_summary::typed::{
    BindingPost, CellPort, CellPost, Derivation, EntryPort, ExportPort, ObjectRef, PathAccess,
    Permission, PermissionRequirement, PermissionTarget, PortId, Post, RetainedRoute, SupportId,
    ValueRef,
    guard::{Guard, Literal, Predicate, Role},
};
use rustc_hash::FxHashMap;
use std::collections::{BTreeMap, BTreeSet};

pub(super) type Demands = BTreeMap<SupportId, InlineVec<(Destination, Wanted)>>;

pub(super) struct BoundaryWrites {
    cells: BTreeMap<SupportId, BTreeMap<CellPort, IndexedPlace>>,
    edits: FxHashMap<LocalId, Vec<Write>>,
    bindings: BTreeMap<LocalId, BindingEdit>,
    roles: BTreeMap<SupportId, Vec<PortId>>,
    pub permissions: BTreeSet<PermissionRequirement>,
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
}

struct BindingEdit {
    site: IndexedSite,
    source: HirPlace,
    owner: PortId,
    support: SupportId,
    post: BindingPost,
    private: Option<(LocalId, ExportPort)>,
}

#[derive(Clone, Copy)]
pub(super) enum Edit {
    Set(Input),
    Clear,
}

impl BoundaryWrites {
    fn record_write(&mut self, owners: &[SupportId], location: (PortId, CellPort), write: Write) {
        let (port, cell) = location;
        let guard = match write.route {
            WriteRoute::Direct { .. } => Guard::default(),
            WriteRoute::Through { owner, slot } => {
                Guard::new([(Predicate::Role(owner, Role::Slot), slot)]).unwrap()
            }
        };
        self.permissions.insert(PermissionRequirement {
            target: PermissionTarget::Cell(port),
            guard,
            prefix: None,
        });
        self.cells
            .entry(owners[port.0 as usize])
            .or_default()
            .insert(cell, write.target.clone());
        self.edits
            .entry(write.target.local)
            .or_default()
            .push(write);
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
    ) -> Option<(IndexedSite, Edit, usize)> {
        self.edits
            .get(&place.local)?
            .iter()
            .rev()
            .find_map(|write| {
                let reaches = if entry_cell {
                    write.target == *place
                } else {
                    (!write.target.path.is_empty()
                        || matches!(write.route, WriteRoute::Through { .. }))
                        && place.path.starts_with(&write.target.path)
                };
                if !reaches || !precedes(write.site, before) {
                    return None;
                }
                let edit = match write.route {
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
                Some((write.site, edit, write.target.path.len()))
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
            edits: FxHashMap::default(),
            bindings: BTreeMap::new(),
            roles: BTreeMap::new(),
            permissions: BTreeSet::new(),
            retained_values: Vec::new(),
        };
        for &(at, place, input) in &self.snapshot.writes {
            let destination = if self.parameter_indices.contains_key(&place.root) {
                self.place_path(place, &[])
            } else {
                if !place.projections.is_empty() {
                    return None;
                }
                if !self.snapshot.alias_locals.contains_key(&place.root) {
                    continue;
                }
                let definitions = self.snapshot.definitions.get(&place.root)?;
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
                    return None;
                };
                if !self.unchanged_entry_route(acquisition.source) {
                    return None;
                }
                self.place_path(acquisition.source, &[])
            };
            let Some(Input::Value(value)) = input else {
                return None;
            };
            let source = if destination.local == place.root {
                assignment_source(&self.checker.module.expressions, &place, value, false)
            } else {
                AssignmentSource::Value
            };
            if matches!(source, AssignmentSource::SelfPlace) {
                continue;
            }
            let original_location = self.authored_location(&destination)?;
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
                        return None;
                    }
                    let linked = self.place_path(binding.source, &[]);
                    let (linked_port, linked_cell) = self.authored_location(&linked)?;
                    let (original_port, _) = &original_location;
                    let owner = binding.owner;
                    if owners[linked_port.0 as usize] != binding.support
                        || owners[original_port.0 as usize] != binding.support
                    {
                        return None;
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
                    );
                    result.retained_values.push((at, value));
                    continue;
                }
                if let AssignmentSource::Place(source) = source {
                    let binding = self.author_binding(at, place.root, source, owners)?;
                    let owner = binding.owner;
                    if let Some(port) = self
                        .authored_location(&self.place_path(source, &[]))
                        .map(|(port, _)| port)
                        && self.parameter_is_writable(source.root)
                    {
                        result.permissions.insert(PermissionRequirement {
                            target: PermissionTarget::Cell(port),
                            guard: Guard::new([(Predicate::Role(owner, Role::Slot), true)])
                                .unwrap(),
                            prefix: None,
                        });
                    }
                    result.roles.entry(binding.support).or_default().push(owner);
                    result.bindings.insert(place.root, binding);
                    acquisition = Some(owner);
                }
            }
            result.record_write(
                owners,
                original_location,
                Write {
                    site: at,
                    target: destination,
                    input: Input::Value(value),
                    route: WriteRoute::Direct { acquisition },
                },
            );
            if !matches!(self.checker.module.expressions.expression(value).kind,
                HirExpressionKind::Load(source) if source == place)
            {
                result.retained_values.push((at, value));
            }
        }
        for writes in result.edits.values_mut() {
            writes.sort_unstable_by_key(|write| write.site);
        }
        Some(result)
    }

    pub(super) fn route_authored_read(
        &mut self,
        writes: &BoundaryWrites,
        guard: &Guard,
        before: IndexedSite,
        place: &mut IndexedPlace,
    ) -> Option<()> {
        let Some(binding) = writes.bindings.get(&place.local) else {
            return Some(());
        };
        if !BoundaryWrites::is_slot(guard, binding.owner) {
            return Some(());
        }
        if binding.site.0 == before.0 {
            if !precedes(binding.site, before) {
                return Some(());
            }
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
                (true, false) => {}
                (false, true) => return Some(()),
                _ => return None, // Mixed routes need a joint edge residual.
            }
        }
        if !self.unchanged_entry_route(binding.source) && binding.private.is_none() {
            return None;
        }
        // A pin fixes the address, not the payload loaded at acquisition.
        // A link follows the live wrapper. With an unchanged route, both
        // resolve to this place at the current use.
        *place = self.place_path(binding.source, &place.path);
        Some(())
    }

    pub(super) fn authored_port(&self, port: EntryPort) -> Option<PortId> {
        self.ports
            .iter()
            .position(|entry| *entry == port)
            .map(|at| PortId(at as u32))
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
                if !self.unchanged_entry_pin(source) {
                    return None;
                }
                access.derived_from = Some(Derivation::Entry(source_owner));
                if !self.parameter_is_writable(source.root) {
                    access.restriction = Some(Permission::ReadOnly);
                }
                let (_, cell) = self.authored_location(&self.place_path(source, &[]))?;
                return Some(BindingEdit {
                    site,
                    source,
                    owner,
                    support: owners[owner.0 as usize],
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
            access.derived_from = Some(Derivation::Retained(object.clone()));
            private = Some((source.root, key));
            object
        };
        Some(BindingEdit {
            site,
            source,
            owner,
            support: owners[owner.0 as usize],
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

fn precedes(writer: IndexedSite, before: IndexedSite) -> bool {
    writer.0 == before.0 && writer.1 < before.1
}
