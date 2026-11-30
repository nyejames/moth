//! Route dispatched writes and executed authority through the same operand coordinates.

use super::super::{
    BoundaryWrites, Destination, IndexedPlace, Origin, Wanted,
    binding::Demands,
    cell::CellTarget,
    family::{FamilyDemand, FamilyEdit, FamilyWrites},
    values::FreshAnchors,
};
use super::{Certificate, DemandBuilder, DispatchFrontier, DispatchRoute, and_reach};
use crate::compiler_frontend::analysis::borrow_checker::return_alias::index::IndexedSite;
use crate::compiler_frontend::hir::ids::{HirValueId, LocalId};
use crate::compiler_frontend::instrumentation::AuthoredCounter;
use crate::compiler_frontend::public_call_summary::{CallParameterPath, typed};
use std::collections::{BTreeMap, BTreeSet};
use typed::{
    BindingPost, CellPort, CellPost, EntryPort, FamilyPort, FamilyPost, ObjectRef,
    OpaqueDestination, OutputPort, PermissionRequirement, PermissionTarget, PortId, Post,
    RetainedRoute, SupportId, ValueRef, ValueSource,
    guard::{Guard, GuardFacts, Predicate, ProjectionCongruence, Role},
    lane::{Lane, Product},
};

#[derive(Default)]
pub(in super::super) struct DispatchEffects {
    locations: Vec<OutputPort>,
    location_index: BTreeMap<OutputPort, usize>,
    entry_bindings: BTreeMap<usize, LocalId>,
    native_families: BTreeMap<usize, BTreeMap<IndexedSite, FamilyEdit>>,
    by_support: BTreeMap<SupportId, Vec<usize>>,
}

impl DispatchEffects {
    pub(in super::super) fn add_native_families(&mut self, families: &FamilyWrites) {
        for (support, family, site, edit) in &families.edits {
            let location = self.register(*support, OutputPort::Family(family.clone()));
            self.native_families
                .entry(location)
                .or_default()
                .insert(*site, *edit);
        }
    }

    pub(in super::super) fn family_before(
        &self,
        location: usize,
        before: IndexedSite,
    ) -> Option<(IndexedSite, FamilyEdit)> {
        let (&site, &edit) = self
            .native_families
            .get(&location)?
            .range((before.0, 0)..before)
            .next_back()?;
        Some((site, edit))
    }

    pub(in super::super) fn family_load_before(
        &self,
        builder: &DemandBuilder<'_, '_>,
        place: &IndexedPlace,
        before: IndexedSite,
    ) -> Option<(IndexedSite, FamilyEdit, usize)> {
        self.native_families
            .keys()
            .filter_map(|&location| {
                let tail = builder.load_tail(place, self.location(location))?;
                let (site, edit) = self.family_before(location, before)?;
                Some((site, edit, place.path.len() - tail.len()))
            })
            .max_by_key(|(site, _, _)| *site)
    }

    fn register(&mut self, support: SupportId, output: OutputPort) -> usize {
        *self
            .location_index
            .entry(output.clone())
            .or_insert_with(|| {
                let location = self.locations.len();
                self.locations.push(output);
                self.by_support.entry(support).or_default().push(location);
                location
            })
    }

    pub(in super::super) fn extend_demands(&self, groups: &mut Demands) {
        for (&support, locations) in &self.by_support {
            let group = groups.entry(support).or_default();
            for &location in locations {
                let (destination, wanted) = match &self.locations[location] {
                    OutputPort::Cell(cell) => (
                        Destination::Cell(cell.clone()),
                        Wanted::DispatchEffect(location),
                    ),
                    OutputPort::Family(family) => (
                        Destination::Family(family.clone()),
                        Wanted::EntryFamily(Box::new(FamilyDemand::new(location))),
                    ),
                    OutputPort::Binding(_) if self.entry_bindings.contains_key(&location) => {
                        let local = self.entry_bindings[&location];
                        (Destination::Binding(local), Wanted::EntryBinding(local))
                    }
                    other => (
                        Destination::Dispatch(other.clone()),
                        Wanted::DispatchEffect(location),
                    ),
                };
                if !group.iter().any(|(existing, _)| *existing == destination) {
                    group.push((destination, wanted));
                }
            }
        }
    }

    pub(super) fn location(&self, index: usize) -> &OutputPort {
        &self.locations[index]
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum BindingTarget {
    Local(LocalId),
    Dispatch(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum BindingPrefix {
    Native(LocalId),
    Pin { local: LocalId, operand: usize },
    Dispatch(usize),
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(in super::super::super) struct BindingDemand {
    target: BindingTarget,
    prefix: Option<BindingPrefix>,
    opaque: Vec<usize>,
}

impl BindingDemand {
    pub(in super::super) fn active(&self) -> bool {
        self.prefix.is_none()
    }

    pub(in super::super) fn acquisition(&self) -> Option<LocalId> {
        match self.target {
            BindingTarget::Local(local) if self.active() => Some(local),
            _ => None,
        }
    }

    pub(in super::super) fn acquired(&mut self) -> Option<()> {
        self.prefix = Some(BindingPrefix::Native(self.acquisition()?));
        Some(())
    }

    pub(in super::super::super) fn capture_pin(
        wanted: &Wanted,
        local: LocalId,
        operand: usize,
        inherited: &[usize],
    ) -> Option<Wanted> {
        let mut demand = match wanted {
            Wanted::EntryBinding(_) => Box::new(Self {
                target: BindingTarget::Local(local),
                prefix: None,
                opaque: Vec::new(),
            }),
            Wanted::BindingSuffix(demand) => demand.clone(),
            _ => return None,
        };
        demand.opaque.extend_from_slice(inherited);
        demand.opaque.sort_unstable();
        demand.opaque.dedup();
        demand.prefix = Some(BindingPrefix::Pin { local, operand });
        Some(Wanted::BindingSuffix(demand))
    }

    pub(in super::super::super) fn pending_pin(&self) -> Option<(LocalId, usize)> {
        match self.prefix? {
            BindingPrefix::Pin { local, operand } => Some((local, operand)),
            _ => None,
        }
    }

    pub(in super::super::super) fn captured(&mut self, key: usize) {
        debug_assert!(self.pending_pin().is_some());
        self.prefix = Some(BindingPrefix::Dispatch(key));
    }

    pub(in super::super) fn after_native(
        wanted: &Wanted,
        local: LocalId,
        prefix: Option<usize>,
        inherited: &[usize],
    ) -> Option<Wanted> {
        let mut opaque = match wanted {
            Wanted::EntryBinding(_) => Vec::new(),
            Wanted::BindingSuffix(demand) => demand.opaque.clone(),
            _ => return None,
        };
        opaque.extend_from_slice(inherited);
        if opaque.is_empty() {
            return Some(Wanted::Source(
                prefix.map_or(Origin::Preserve, Origin::Certified),
            ));
        }
        opaque.sort_unstable();
        opaque.dedup();
        Some(Wanted::Source(Origin::BindingSuffix(Box::new(Self {
            target: BindingTarget::Local(local),
            prefix: prefix.map(BindingPrefix::Dispatch),
            opaque,
        }))))
    }

    pub(super) fn record(wanted: &Wanted, key: usize, certificate: &Certificate) -> Option<Wanted> {
        let mut demand = match wanted {
            Wanted::BindingSuffix(demand) => demand.clone(),
            _ if !matches!(certificate, Certificate::Opaque(_)) => {
                return Some(Wanted::Source(Origin::Certified(key)));
            }
            _ => Box::new(Self {
                target: match wanted {
                    Wanted::EntryBinding(local) => BindingTarget::Local(*local),
                    Wanted::DispatchEffect(index) => BindingTarget::Dispatch(*index),
                    _ => return None,
                },
                prefix: None,
                opaque: Vec::new(),
            }),
        };
        match certificate {
            Certificate::Binding(_) | Certificate::Covered(_, _) => {
                demand.prefix = Some(BindingPrefix::Dispatch(key));
            }
            Certificate::Opaque(_) => {
                // Alternative cut keys are a set within this exact prefix.
                if let Err(at) = demand.opaque.binary_search(&key) {
                    demand.opaque.insert(at, key);
                }
            }
            _ => return None,
        }
        Some(Wanted::BindingSuffix(demand))
    }
}

#[derive(Default)]
struct DispatchAuthority {
    destinations: BTreeSet<OutputPort>,
    permissions: BTreeSet<PermissionRequirement>,
    retention: Vec<(IndexedSite, HirValueId, Lane)>,
}

impl DemandBuilder<'_, '_> {
    pub(in super::super) fn collect_dispatch_effects(
        &mut self,
        writes: &BoundaryWrites,
        dispatches: &mut DispatchFrontier,
        owners: &[SupportId],
        permissions: &mut BTreeSet<PermissionRequirement>,
        retention: &mut Vec<(IndexedSite, HirValueId, Lane)>,
    ) -> Option<()> {
        let mut destinations = BTreeSet::new();
        for position in 0..self.snapshot.calls.len() {
            if !dispatches.effectful.contains(&position) {
                continue;
            }
            let Some(declaration) = dispatches.declarations.get(&position).cloned() else {
                continue;
            };
            let before = self.snapshot.calls[position].site;
            let prefix = self.authored_reach(writes, dispatches, before)?;
            if !prefix.can_return() {
                continue;
            }
            for mut row in self.with_dispatch_routes(
                writes,
                dispatches,
                position,
                &declaration,
                |route, reach| route.executed_authority(&and_reach(&prefix, reach.clone())),
            )? {
                destinations.append(&mut row.destinations);
                permissions.append(&mut row.permissions);
                retention.append(&mut row.retention);
            }
        }
        for destination in destinations {
            let port = self.effect_port(&destination)?;
            let binding = match (&destination, &self.ports[port.0 as usize]) {
                (OutputPort::Binding(_), EntryPort::Wrapper(formal)) => {
                    Some(self.snapshot.function.params[*formal])
                }
                _ => None,
            };
            let location = dispatches
                .effects
                .register(owners[port.0 as usize], destination);
            if let Some(binding) = binding {
                dispatches.effects.entry_bindings.insert(location, binding);
            }
        }
        Some(())
    }
}

impl DispatchRoute<'_, '_, '_, '_> {
    fn executed_authority(&mut self, prefix: &Lane) -> Option<DispatchAuthority> {
        let route = self;
        let declaration = route.declaration;
        let congruence = ProjectionCongruence::new(&declaration.ports);
        let mut row = DispatchAuthority::default();
        for requirement in &declaration.permissions {
            let predicate = Lane::guarded(requirement.guard.clone(), Product::default());
            let local = route.condition(&congruence, &predicate)?;
            let mut reached = and_reach(prefix, local);
            if let Some(prerequisite) = &requirement.prefix {
                reached = and_reach(&reached, route.condition(&congruence, prerequisite)?);
            }
            if !reached.can_return() {
                continue;
            }
            let target = match &requirement.target {
                PermissionTarget::Cell(port) => PermissionTarget::Cell(route.port(*port)?),
                PermissionTarget::Referent(port) => {
                    if let Some((target, guard)) = route.referent_holder(*port)? {
                        row.permissions.insert(PermissionRequirement {
                            target: PermissionTarget::Cell(target),
                            guard,
                            prefix: (reached.structural_reach() != Some(true))
                                .then(|| reached.clone()),
                        });
                    }
                    PermissionTarget::Referent(route.port(*port)?)
                }
                PermissionTarget::Reach(bound) => {
                    let mut bound = bound.clone();
                    route.bound(&mut bound)?;
                    PermissionTarget::Reach(bound)
                }
            };
            row.permissions.insert(PermissionRequirement {
                target,
                guard: Guard::default(),
                prefix: (reached.structural_reach() != Some(true)).then_some(reached),
            });
        }
        for (&formal, condition) in &declaration.executed_retention {
            let condition = and_reach(prefix, route.condition(&congruence, condition)?);
            if condition.can_return() {
                let (value, at) = route.operand(formal)?;
                row.retention.push((at, value, condition));
            }
        }
        for (arm, components) in declaration.boundary.iter().enumerate() {
            if !route
                .condition(&congruence, &declaration.outcome_reach[arm])?
                .can_return()
            {
                continue;
            }
            for witness in components
                .iter()
                .flat_map(|component| &component.alternatives)
            {
                if !route
                    .condition(&congruence, &witness.condition)?
                    .can_return()
                {
                    continue;
                }
                for output in edited_locations(&witness.post) {
                    if let Some(output) = route.published_output(&witness.post, &output?)? {
                        row.destinations.insert(output);
                    }
                }
            }
        }
        Some(row)
    }
}

impl DemandBuilder<'_, '_> {
    fn effect_port(&self, location: &OutputPort) -> Option<PortId> {
        match location {
            OutputPort::Cell(CellPort::Terminal(port))
            | OutputPort::Binding(ObjectRef::Entry(port))
            | OutputPort::Cell(CellPort::Slot(ObjectRef::Entry(port))) => Some(*port),
            OutputPort::Cell(CellPort::Edge(ObjectRef::Entry(holder), field))
                if !field.is_collapsed() =>
            {
                self.frozen_projected_cell(*holder, *field)
                    .map(|(port, _)| port)
            }
            OutputPort::Cell(CellPort::Edge(ObjectRef::Entry(holder), field))
            | OutputPort::Family(FamilyPort {
                receiver: ObjectRef::Entry(holder),
                selector: field,
            }) => self.authored_port(EntryPort::Edge(*holder, *field)),
            _ => None,
        }
    }

    pub(super) fn demand_location(
        &self,
        frontier: &DispatchFrontier,
        wanted: &Wanted,
    ) -> Option<OutputPort> {
        match wanted {
            Wanted::DispatchEffect(id) => Some(frontier.effects.location(*id).clone()),
            Wanted::EntryFamily(demand) if demand.active() => {
                Some(frontier.effects.location(demand.location).clone())
            }
            Wanted::EntryCell(place) => self
                .authored_location(place)
                .map(|(_, cell)| OutputPort::Cell(cell)),
            Wanted::CellSuffix(demand) if demand.active() => match &demand.target {
                CellTarget::Native(place) => self
                    .authored_location(place)
                    .map(|(_, cell)| OutputPort::Cell(cell)),
                CellTarget::Dispatch(index) => Some(frontier.effects.location(*index).clone()),
            },
            Wanted::EntryBinding(local) => self.binding_location(*local),
            Wanted::BindingSuffix(demand) if demand.active() => match demand.target {
                BindingTarget::Local(local) => self.binding_location(local),
                BindingTarget::Dispatch(index) => Some(frontier.effects.location(index).clone()),
            },
            _ => None,
        }
    }

    fn binding_location(&self, local: LocalId) -> Option<OutputPort> {
        let formal = *self.parameter_indices.get(&local)?;
        let port = self.authored_port(EntryPort::Wrapper(formal))?;
        Some(OutputPort::Binding(ObjectRef::Entry(port)))
    }

    pub(in super::super) fn publish_binding_suffix(
        &self,
        frontier: &DispatchFrontier,
        writes: &BoundaryWrites,
        anchors: &mut FreshAnchors,
        post: &mut Post,
        destination: &Destination,
        binding: &BindingDemand,
    ) -> Option<()> {
        match binding.prefix {
            Some(BindingPrefix::Native(local)) => {
                self.publish_authored_binding(writes, local, post)
            }
            Some(BindingPrefix::Dispatch(key)) => {
                self.publish_certificate(anchors, post, destination, frontier.certificate(key))?;
            }
            Some(BindingPrefix::Pin { .. }) => return None,
            None => {}
        }
        for &key in &binding.opaque {
            self.publish_certificate(anchors, post, destination, frontier.certificate(key))?;
        }
        Some(())
    }
}

impl DispatchRoute<'_, '_, '_, '_> {
    pub(super) fn object(&mut self, object: &ObjectRef) -> Option<ObjectRef> {
        let ObjectRef::Entry(port) = object else {
            return None;
        };
        Some(ObjectRef::Entry(self.port(*port)?))
    }

    pub(super) fn cell(&mut self, cell: &CellPort) -> Option<CellPort> {
        Some(match cell {
            CellPort::Terminal(port) => {
                let port = self.port(*port)?;
                match self.builder.ports[port.0 as usize] {
                    EntryPort::Edge(holder, field) => {
                        CellPort::Edge(ObjectRef::Entry(holder), field)
                    }
                    EntryPort::Terminal(_) => CellPort::Terminal(port),
                    _ => return None,
                }
            }
            CellPort::Slot(object) => CellPort::Slot(self.object(object)?),
            CellPort::Edge(object, field) => CellPort::Edge(self.object(object)?, *field),
        })
    }

    pub(super) fn output(&mut self, output: &OutputPort) -> Option<Option<OutputPort>> {
        Some(Some(match output {
            OutputPort::Cell(
                cell @ (CellPort::Terminal(_)
                | CellPort::Slot(ObjectRef::Entry(_))
                | CellPort::Edge(ObjectRef::Entry(_), _)),
            ) => OutputPort::Cell(self.cell(cell)?),
            OutputPort::Binding(object @ ObjectRef::Entry(_)) => {
                OutputPort::Binding(self.object(object)?)
            }
            OutputPort::Family(FamilyPort {
                receiver: receiver @ ObjectRef::Entry(_),
                selector,
            }) => OutputPort::Family(FamilyPort {
                receiver: self.object(receiver)?,
                selector: *selector,
            }),
            // Storage below a retained object is emitted with the selected fresh anchor.
            _ => return Some(None),
        }))
    }

    pub(super) fn published_output(
        &mut self,
        post: &Post,
        output: &OutputPort,
    ) -> Option<Option<OutputPort>> {
        if let OutputPort::Cell(CellPort::Slot(wrapper @ ObjectRef::Entry(port))) = output
            && !post.bindings.iter().any(|(changed, _)| changed == wrapper)
        {
            // A donor edit to the live slot of an unchanged wrapper exports
            // through the caller's entry terminal, just like replay. An
            // installed own slot, by contrast, is not the entry terminal.
            let port = self.port(*port)?;
            let EntryPort::Wrapper(formal) = self.builder.ports[port.0 as usize] else {
                return None;
            };
            let terminal = self.builder.authored_port(EntryPort::Terminal(formal))?;
            return Some(Some(OutputPort::Cell(CellPort::Terminal(terminal))));
        }
        self.output(output)
    }

    fn live_slot_for_output(
        &mut self,
        donor: &OutputPort,
        mapped: &OutputPort,
        facts: &GuardFacts,
    ) -> Option<bool> {
        if let (
            OutputPort::Cell(CellPort::Slot(ObjectRef::Entry(port))),
            OutputPort::Cell(CellPort::Terminal(_)),
        ) = (donor, mapped)
        {
            let port = self.port(*port)?;
            return self.compare_load_address(facts, Predicate::Role(port, Role::Slot));
        }
        Some(true)
    }

    fn retained_route(&mut self, mut route: RetainedRoute) -> Option<RetainedRoute> {
        self.access(&mut route.access)?;
        self.loans(&mut route.dependencies)?;
        Some(route)
    }

    fn referent_holder(&mut self, donor: PortId) -> Option<Option<(PortId, Guard)>> {
        let EntryPort::Value { parameter, path } = &self.declaration.ports[donor.0 as usize] else {
            return None;
        };
        // A donor's explicit projected requirement already carries its holder.
        // At its root, the extra cell depends on the caller's operand address.
        if !path.is_empty() {
            return Some(None);
        }
        Some(match self.actual_address(*parameter)? {
            Some(super::ActualAddress::Projected(edge)) => Some((edge, Guard::default())),
            Some(super::ActualAddress::Whole(formal)) => {
                if self.builder.derivation_only_wrappers.contains(&formal) {
                    return Some(None);
                }
                let terminal = self.builder.authored_port(EntryPort::Terminal(formal));
                let wrapper = self.builder.authored_port(EntryPort::Wrapper(formal));
                terminal.zip(wrapper).map(|(terminal, wrapper)| {
                    let guard =
                        Guard::new([(Predicate::Role(wrapper, Role::ProjectedAlias), true)])
                            .expect("one role test is consistent");
                    (terminal, guard)
                })
            }
            None => None,
        })
    }

    pub(super) fn edit(
        &mut self,
        post: &Post,
        location: &OutputPort,
        facts: &GuardFacts,
    ) -> Option<Option<Wanted>> {
        let mut opaque = None;
        for clause in post.coverage.clauses() {
            let output = clause_output(&clause.destination)?;
            if self.published_output(post, &output)?.as_ref() == Some(location)
                && self.live_slot_for_output(&output, location, facts)?
            {
                if opaque.is_some() {
                    return None;
                }
                opaque = Some(self.opaque(clause.clone())?);
            }
        }
        let publish = |route: &mut Self, edit, opaque| {
            let certificate = match opaque {
                Some(clause) => Certificate::Covered(Box::new(edit), clause),
                None => edit,
            };
            Some(Some(route.frontier.intern(certificate)))
        };
        for (cell, values) in &post.cells {
            let output = OutputPort::Cell(cell.clone());
            if self.published_output(post, &output)?.as_ref() != Some(location)
                || !self.live_slot_for_output(&output, location, facts)?
            {
                continue;
            }
            if let CellPost::Replace(values) = values
                && let [Some(value)] = values.as_slice()
                && matches!(&value.source, typed::ValueSource::Allocation(object) if !matches!(object, ObjectRef::Entry(_)))
            {
                let proof = self.fresh(post, value, &[])?;
                return publish(self, Certificate::Fresh(proof), opaque);
            }
            let rebase = |route: &mut Self, values: &[Option<typed::ValueRef>]| -> Option<Vec<_>> {
                values
                    .iter()
                    .map(|value| match value {
                        Some(value) => Some(Some(route.value(value.clone())?)),
                        None => Some(None),
                    })
                    .collect()
            };
            let values = match values {
                CellPost::Replace(values) => CellPost::Replace(rebase(self, values)?),
                CellPost::WeakJoin(values) => CellPost::WeakJoin(rebase(self, values)?),
            };
            return publish(self, Certificate::Cell(values), opaque);
        }
        for (binding, edit) in &post.bindings {
            if self.output(&OutputPort::Binding(binding.clone()))?.as_ref() != Some(location) {
                continue;
            }
            let edit = match edit {
                BindingPost::OwnSlot => BindingPost::OwnSlot,
                BindingPost::Link(object, retained) => {
                    BindingPost::Link(self.object(object)?, self.retained_route(retained.clone())?)
                }
                BindingPost::Projected(cell, retained) => {
                    BindingPost::Projected(self.cell(cell)?, self.retained_route(retained.clone())?)
                }
            };
            return publish(self, Certificate::Binding(edit), opaque);
        }
        for (family, edit) in &post.families {
            if self.output(&OutputPort::Family(family.clone()))?.as_ref() != Some(location) {
                continue;
            }
            let (FamilyPost::Extend(values) | FamilyPost::ReplaceAll(values)) = edit;
            let mut retained = Vec::new();
            let rebased = values
                .iter()
                .map(|(value, occurrence)| {
                    let value = self.family_value(post, family, location, value, &mut retained)?;
                    Some((value, *occurrence))
                })
                .collect::<Option<Vec<_>>>()?;
            let edit = match edit {
                FamilyPost::Extend(_) => FamilyPost::Extend(rebased),
                FamilyPost::ReplaceAll(_) => FamilyPost::ReplaceAll(rebased),
            };
            return publish(self, Certificate::Family(edit, retained), opaque);
        }
        Some(opaque.map(|clause| self.frontier.intern(Certificate::Opaque(clause))))
    }

    fn family_value(
        &mut self,
        post: &Post,
        donor: &FamilyPort,
        output: &OutputPort,
        value: &ValueRef,
        retained: &mut Vec<ObjectRef>,
    ) -> Option<ValueRef> {
        let ValueSource::Allocation(object @ ObjectRef::RoutedFamily(anchor, identity)) =
            &value.source
        else {
            return self.value(value.clone());
        };
        let (ObjectRef::Entry(receiver), OutputPort::Family(output)) = (&donor.receiver, output)
        else {
            return None;
        };
        let ObjectRef::Entry(caller) = output.receiver else {
            return None;
        };
        // A native append may materialise the implicit member of this very
        // entry family. Re-anchor that member, never a distinct retained graph.
        let typed::ExportPort::Cell(path) = anchor else {
            return None;
        };
        let EntryPort::Value {
            parameter,
            path: receiver_path,
        } = &self.declaration.ports[receiver.0 as usize]
        else {
            return None;
        };
        if path.index != *parameter
            || path.path.strip_suffix(&[donor.selector]) != Some(receiver_path.as_ref())
            || !post.retained.iter().any(|(target, identity)| target == object && identity.is_none())
            || post.cells.iter().any(|(target, _)| matches!(
                target, CellPort::Edge(holder, _) if holder == object
            ))
            || post.families.iter().any(|(target, _)| target.receiver == *object)
            || post.coverage.clauses().iter().any(|clause| matches!(
                &clause.destination,
                OpaqueDestination::Location(OutputPort::Cell(CellPort::Edge(holder, _)))
                    if holder == object
            ) || matches!(
                &clause.destination,
                OpaqueDestination::Location(OutputPort::Family(target)) if target.receiver == *object
            ))
        {
            return None;
        }
        let EntryPort::Value { parameter, path } = &self.builder.ports[caller.0 as usize] else {
            return None;
        };
        let path = CallParameterPath {
            index: *parameter,
            path: path.iter().copied().chain([output.selector]).collect(),
        };
        let caller = ObjectRef::RoutedFamily(typed::ExportPort::Cell(path), identity.clone());
        if !retained.contains(&caller) {
            retained.push(caller.clone());
        }
        let mut value = value.clone();
        value.source = ValueSource::Allocation(caller);
        self.access(&mut value.access)?;
        self.loans(&mut value.dependencies)?;
        Some(value)
    }
}

pub(super) fn edited_locations(post: &Post) -> impl Iterator<Item = Option<OutputPort>> + '_ {
    post.bindings
        .iter()
        .map(|(binding, _)| Some(OutputPort::Binding(binding.clone())))
        .chain(
            post.cells
                .iter()
                .map(|(cell, _)| Some(OutputPort::Cell(cell.clone()))),
        )
        .chain(
            post.families
                .iter()
                .map(|(family, _)| Some(OutputPort::Family(family.clone()))),
        )
        .chain(
            post.coverage
                .clauses()
                .iter()
                .map(|clause| clause_output(&clause.destination)),
        )
}

pub(super) fn clause_output(destination: &OpaqueDestination) -> Option<OutputPort> {
    match destination {
        OpaqueDestination::Location(output) => Some(output.clone()),
        OpaqueDestination::WritableReach(bound) => bound
            .terminal_cell()
            .map(|(port, _)| OutputPort::Cell(CellPort::Terminal(port)))
            .or_else(|| AuthoredCounter::DispatchWritableReach.unsupported()),
    }
}
