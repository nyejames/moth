//! Portable call-boundary vocabulary and typed allocation-summary composition.

pub(crate) mod guard;
pub(crate) mod lane;
pub(crate) mod validation;

#[cfg(test)]
use self::guard::Predicate;
use self::guard::{Guard, ProjectionCongruence};
use self::lane::{Lane, ReturningFactor};
use self::validation::Shape;
use super::{CallField, CallParameterPath, CallResultPath, PublicCallParameterAccess};
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct PortId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct SupportId(pub u32);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum EntryPort {
    Wrapper(usize),
    Immediate(usize),
    Terminal(usize),
    Value {
        parameter: usize,
        path: Box<[CallField]>,
    },
    Edge(PortId, CallField),
}

impl PortId {
    pub(crate) fn parameter(mut self, ports: &[EntryPort]) -> usize {
        loop {
            match ports[self.0 as usize] {
                EntryPort::Wrapper(parameter)
                | EntryPort::Immediate(parameter)
                | EntryPort::Terminal(parameter)
                | EntryPort::Value { parameter, .. } => return parameter,
                EntryPort::Edge(holder, _) => self = holder,
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Permission {
    ReadOnly,
    Writable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum ReachKind {
    Cell,
    Referent,
    EntryStructure,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum ExportPort {
    Result(CallResultPath),
    Binding(usize),
    PrivateTerminal(usize),
    Cell(CallParameterPath),
    /// Payload of a retained wrapper's private slot, not the entry terminal.
    RetainedSlot(CallParameterPath),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum StorageKind {
    Wrapper,
    Allocation,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum ObjectRef {
    Entry(PortId),
    Exact(ExportPort),
    Family(StorageKind, CanonicalTypeIdentity),
    RoutedFamily(ExportPort, CanonicalTypeIdentity),
}

impl ObjectRef {
    pub(crate) fn is_family(&self) -> bool {
        matches!(self, Self::Family(..) | Self::RoutedFamily(..))
    }

    pub(crate) fn retained_kind(&self) -> Option<StorageKind> {
        match self {
            Self::Entry(_) => None,
            Self::Exact(ExportPort::Binding(_) | ExportPort::PrivateTerminal(_)) => {
                Some(StorageKind::Wrapper)
            }
            Self::Exact(
                ExportPort::Result(_) | ExportPort::Cell(_) | ExportPort::RetainedSlot(_),
            )
            | Self::RoutedFamily(..) => Some(StorageKind::Allocation),
            Self::Family(kind, _) => Some(*kind),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum CellPort {
    Slot(ObjectRef),
    Terminal(PortId),
    Edge(ObjectRef, CallField),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct FamilyPort {
    pub receiver: ObjectRef,
    pub selector: CallField,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum OutputPort {
    Result(usize),
    Binding(ObjectRef),
    Cell(CellPort),
    Family(FamilyPort),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct ReachBound {
    pub roots: Vec<PortId>,
    pub region: ReachKind,
    pub types: Vec<CanonicalTypeIdentity>,
}

/// Authority needed by an executed write, independent of the call's outcomes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum PermissionTarget {
    /// The terminal cell or an edge of an allocation, not the old payload.
    Cell(PortId),
    /// Mutation of the allocation supplied by an entry value.
    Referent(PortId),
    /// A typed frontier for a write whose exact entry location is unresolved.
    Reach(ReachBound),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct PermissionRequirement {
    pub target: PermissionTarget,
    pub guard: Guard,
    pub prefix: Option<Lane>,
}

impl PermissionRequirement {
    #[cfg(test)]
    pub(crate) fn for_presentation(&self, mut matches: impl FnMut(Predicate) -> bool) -> bool {
        self.guard
            .0
            .iter()
            .all(|&(test, holds)| matches(test) == holds)
            && self
                .prefix
                .as_ref()
                .is_none_or(|prefix| prefix.for_presentation(matches).is_some())
    }
}

impl PermissionTarget {
    pub(crate) fn roots(&self) -> &[PortId] {
        match self {
            Self::Cell(port) | Self::Referent(port) => std::slice::from_ref(port),
            Self::Reach(bound) => &bound.roots,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum OpaqueDestination {
    Location(OutputPort),
    WritableReach(ReachBound),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum OpaqueSource {
    Value(PortId),
    Reach(ReachBound),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct OpaqueSources {
    pub values: Vec<OpaqueSource>,
    pub links: Vec<PortId>,
    pub dependencies: Vec<OpaqueSource>,
    /// Loans already issued against receivers, independent of carried loans.
    pub loans: Vec<ReceiverDependency>,
}

/// A source certificate belongs to one destination, even if actual
/// substitution makes that destination overlap another clause's.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct OpaqueClause {
    pub destination: OpaqueDestination,
    pub access: PathAccess,
    pub sources: OpaqueSources,
}

const _: () = assert!(
    size_of::<OpaqueClause>()
        <= size_of::<OpaqueDestination>() + size_of::<OpaqueSources>() + 3 * size_of::<usize>()
);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum ScalarSourceBound {
    Values(Vec<PortId>),
    Reach(ReachBound),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum ScalarSource {
    EntryValue(PortId),
    Independent,
    Unresolved(ScalarSourceBound),
}

/// A retained access restriction is independent of the value's source. `None`
/// in a raw value transfer leaves the actual snapshot's permission unchanged.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct PathAccess {
    pub restriction: Option<Permission>,
    pub derived_from: Option<Derivation>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Derivation {
    Entry(PortId),
    // Retained derivations are uncommon. Do not put a whole routed object
    // inline in every value route and opaque clause.
    Retained(Arc<ObjectRef>),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct RetainedRoute {
    pub access: PathAccess,
    pub dependencies: Vec<ReceiverDependency>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum ReceiverDependency {
    Known(Vec<ObjectRef>),
    Unresolved(ReachBound),
    /// The storage selected through an entry value path, not its referent.
    Selection(PortId),
    /// A selected cell within an allocation retained by the post-state.
    SelectionRetained(ObjectRef, CallField),
    SelectionUnknown,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum ValueSource {
    Scalar(ScalarSource),
    Allocation(ObjectRef),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct ValueRef {
    pub source: ValueSource,
    pub access: PathAccess,
    pub dependencies: Vec<ReceiverDependency>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum BindingPost {
    OwnSlot,
    Link(ObjectRef, RetainedRoute),
    Projected(CellPort, RetainedRoute),
}

/// A post records a nonempty cell snapshot, not a list of successive writes.
/// `None` is explicit absence: it can coexist with a value and is distinct
/// from omission.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum CellPost {
    Replace(Vec<Option<ValueRef>>),
    WeakJoin(Vec<Option<ValueRef>>),
}

impl CellPost {
    /// Whether this edit masks the captured predecessor at its target.
    pub(crate) fn replaces_predecessor(&self) -> bool {
        matches!(self, Self::Replace(_))
    }

    pub(crate) fn retained_contents(holder: &ObjectRef, values: Vec<Option<ValueRef>>) -> Self {
        if holder.is_family() {
            Self::WeakJoin(values)
        } else {
            Self::Replace(values)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Occurrence {
    AtMostOnce,
    MaybeMany,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum FamilyPost {
    Extend(Vec<(ValueRef, Occurrence)>),
    ReplaceAll(Vec<(ValueRef, Occurrence)>),
}

impl FamilyPost {
    /// Whether this edit masks the captured predecessor at its target.
    pub(crate) fn replaces_predecessor(&self) -> bool {
        matches!(self, Self::ReplaceAll(_))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Coverage {
    #[default]
    Complete,
    Unresolved(Vec<OpaqueClause>),
}

impl Coverage {
    pub(crate) fn clauses(&self) -> &[OpaqueClause] {
        match self {
            Self::Complete => &[],
            Self::Unresolved(clauses) => clauses,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Post {
    pub bindings: Vec<(ObjectRef, BindingPost)>,
    pub cells: Vec<(CellPort, CellPost)>,
    pub families: Vec<(FamilyPort, FamilyPost)>,
    pub results: Vec<(usize, ValueRef)>,
    // Exact exports need a type witness; families carry their identity in the key.
    pub retained: Vec<(ObjectRef, Option<CanonicalTypeIdentity>)>,
    pub coverage: Coverage,
}

impl Post {
    fn unresolved_result_slots(&self) -> impl Iterator<Item = usize> + '_ {
        self.coverage
            .clauses()
            .iter()
            .filter_map(|clause| match &clause.destination {
                OpaqueDestination::Location(OutputPort::Result(slot)) => Some(*slot),
                _ => None,
            })
    }

    fn result_slots(&self) -> impl Iterator<Item = usize> + '_ {
        self.results
            .iter()
            .map(|(slot, _)| *slot)
            .chain(self.unresolved_result_slots())
    }

    fn locations(&self) -> impl Iterator<Item = OutputPort> + '_ {
        self.bindings
            .iter()
            .map(|(target, _)| OutputPort::Binding(target.clone()))
            .chain(
                self.cells
                    .iter()
                    .map(|(target, _)| OutputPort::Cell(target.clone())),
            )
            .chain(
                self.families
                    .iter()
                    .map(|(target, _)| OutputPort::Family(target.clone())),
            )
            .chain(
                self.results
                    .iter()
                    .map(|(slot, _)| OutputPort::Result(*slot)),
            )
    }

    pub(crate) fn visit_entry_ports(
        &self,
        include_destinations: bool,
        visit: &mut impl FnMut(PortId),
    ) {
        struct Visitor<'a, F>(&'a mut F);

        impl<F: FnMut(PortId)> Visitor<'_, F> {
            fn port(&mut self, port: PortId) {
                (self.0)(port);
            }

            fn object(&mut self, object: &ObjectRef) {
                if let ObjectRef::Entry(port) = object {
                    self.port(*port);
                }
            }

            fn cell(&mut self, cell: &CellPort) {
                match cell {
                    CellPort::Terminal(port) => self.port(*port),
                    CellPort::Slot(object) | CellPort::Edge(object, _) => self.object(object),
                }
            }

            fn ports(&mut self, ports: &[PortId]) {
                for &port in ports {
                    self.port(port);
                }
            }

            fn opaque_source(&mut self, source: &OpaqueSource) {
                match source {
                    OpaqueSource::Value(port) => self.port(*port),
                    OpaqueSource::Reach(bound) => self.ports(&bound.roots),
                }
            }

            fn route(&mut self, access: &PathAccess, dependencies: &[ReceiverDependency]) {
                match &access.derived_from {
                    Some(Derivation::Entry(port)) => self.port(*port),
                    Some(Derivation::Retained(object)) => self.object(object),
                    None => {}
                }
                self.dependencies(dependencies);
            }

            fn dependencies(&mut self, dependencies: &[ReceiverDependency]) {
                for dependency in dependencies {
                    match dependency {
                        ReceiverDependency::Known(objects) => {
                            for object in objects {
                                self.object(object);
                            }
                        }
                        ReceiverDependency::Unresolved(bound) => self.ports(&bound.roots),
                        ReceiverDependency::Selection(port) => self.port(*port),
                        ReceiverDependency::SelectionRetained(object, _) => self.object(object),
                        ReceiverDependency::SelectionUnknown => {}
                    }
                }
            }

            fn value(&mut self, value: &ValueRef) {
                match &value.source {
                    ValueSource::Allocation(object) => self.object(object),
                    ValueSource::Scalar(ScalarSource::EntryValue(port)) => self.port(*port),
                    ValueSource::Scalar(ScalarSource::Unresolved(bound)) => match bound {
                        ScalarSourceBound::Values(ports) => self.ports(ports),
                        ScalarSourceBound::Reach(bound) => self.ports(&bound.roots),
                    },
                    ValueSource::Scalar(ScalarSource::Independent) => {}
                }
                self.route(&value.access, &value.dependencies);
            }
        }

        let mut visit = visit;
        let mut walk = Visitor(&mut visit);
        for (object, edit) in &self.bindings {
            if include_destinations {
                walk.object(object);
            }
            match edit {
                BindingPost::OwnSlot => {}
                BindingPost::Link(source, route) => {
                    walk.object(source);
                    walk.route(&route.access, &route.dependencies);
                }
                BindingPost::Projected(source, route) => {
                    walk.cell(source);
                    walk.route(&route.access, &route.dependencies);
                }
            }
        }
        for (cell, edit) in &self.cells {
            if include_destinations {
                walk.cell(cell);
            }
            let (CellPost::Replace(values) | CellPost::WeakJoin(values)) = edit;
            for value in values.iter().flatten() {
                walk.value(value);
            }
        }
        for (family, edit) in &self.families {
            if include_destinations {
                walk.object(&family.receiver);
            }
            let (FamilyPost::Extend(members) | FamilyPost::ReplaceAll(members)) = edit;
            for (member, _) in members {
                walk.value(member);
            }
        }
        for (_, value) in &self.results {
            walk.value(value);
        }
        for clause in self.coverage.clauses() {
            for source in clause
                .sources
                .values
                .iter()
                .chain(&clause.sources.dependencies)
            {
                walk.opaque_source(source);
            }
            walk.ports(&clause.sources.links);
            walk.route(&clause.access, &clause.sources.loans);
            if include_destinations {
                match &clause.destination {
                    OpaqueDestination::WritableReach(bound) => walk.ports(&bound.roots),
                    OpaqueDestination::Location(output) => match output {
                        OutputPort::Result(_) => {}
                        OutputPort::Binding(object) => walk.object(object),
                        OutputPort::Cell(cell) => walk.cell(cell),
                        OutputPort::Family(family) => walk.object(&family.receiver),
                    },
                }
            }
        }
        if include_destinations {
            for (object, _) in &self.retained {
                walk.object(object);
            }
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TypedCallAllocationFacts {
    pub ports: Vec<EntryPort>,
    pub support_count: usize,
    pub success: Lane,
    pub error: Lane,
    pub may_retain: Vec<usize>,
    pub permissions: Vec<PermissionRequirement>,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<TypedCallAllocationFacts>() == 128);

impl TypedCallAllocationFacts {
    pub(crate) fn shape<'a>(
        &'a self,
        parameters: &'a [PublicCallParameterAccess],
        success_slots: Option<usize>,
        error_slot: bool,
    ) -> Shape<'a> {
        Shape {
            parameters,
            ports: &self.ports,
            support_count: self.support_count,
            success_slots,
            error_slot,
        }
    }

    pub(crate) fn lane(&self, error: bool) -> &Lane {
        if error { &self.error } else { &self.success }
    }

    /// Project identities exported directly or through an owned result edge. The boolean
    /// following the slot distinguishes a retained child from a direct result.
    pub(crate) fn return_alias_slots(&self) -> Vec<(usize, bool, usize, bool)> {
        let mut slots = Vec::new();
        let parameter = |value: &ValueRef| {
            let ValueSource::Allocation(ObjectRef::Entry(port)) = value.source else {
                return None;
            };
            match &self.ports[port.0 as usize] {
                EntryPort::Value { parameter, path } if path.is_empty() => Some(*parameter),
                _ => None,
            }
        };
        let result_slot = |holder: &ObjectRef| match holder {
            ObjectRef::Exact(ExportPort::Result(path))
            | ObjectRef::RoutedFamily(ExportPort::Result(path), _) => Some(path.slot),
            _ => None,
        };
        for (error, lane) in [(false, &self.success), (true, &self.error)] {
            // Visiting physical leaves neither recomposes the joint relation nor evaluates guards.
            let _: Result<(), std::convert::Infallible> =
                lane.visit_returning_factors(|_, factor| {
                    let ReturningFactor::Snapshot(product) = factor else {
                        return Ok(());
                    };
                    for post in product
                        .components()
                        .iter()
                        .flat_map(|part| &part.alternatives)
                    {
                        for (slot, result) in &post.results {
                            if let Some(parameter) = parameter(result) {
                                slots.push((parameter, error, *slot, false));
                            }
                        }
                        for (cell, post) in &post.cells {
                            let CellPort::Edge(holder, _) = cell else {
                                continue;
                            };
                            if let Some(slot) = result_slot(holder) {
                                let (CellPost::Replace(values) | CellPost::WeakJoin(values)) = post;
                                slots.extend(values.iter().flatten().filter_map(|value| {
                                    Some((parameter(value)?, error, slot, true))
                                }));
                            }
                        }
                        for (family, post) in &post.families {
                            if let Some(slot) = result_slot(&family.receiver) {
                                let (FamilyPost::Extend(values) | FamilyPost::ReplaceAll(values)) =
                                    post;
                                slots.extend(values.iter().filter_map(|(value, _)| {
                                    Some((parameter(value)?, error, slot, true))
                                }));
                            }
                        }
                        for clause in post.coverage.clauses() {
                            let destination = match &clause.destination {
                                OpaqueDestination::Location(OutputPort::Result(slot)) => {
                                    Some((*slot, false))
                                }
                                OpaqueDestination::Location(OutputPort::Cell(CellPort::Edge(
                                    holder,
                                    _,
                                ))) => result_slot(holder).map(|slot| (slot, true)),
                                OpaqueDestination::Location(OutputPort::Family(family)) => {
                                    result_slot(&family.receiver).map(|slot| (slot, true))
                                }
                                _ => None,
                            };
                            if let Some((slot, nested)) = destination {
                                for source in &clause.sources.values {
                                    let roots = match source {
                                        OpaqueSource::Value(port) => std::slice::from_ref(port),
                                        OpaqueSource::Reach(reach) => &reach.roots,
                                    };
                                    for port in roots {
                                        slots.push((
                                            port.parameter(&self.ports),
                                            error,
                                            slot,
                                            nested,
                                        ));
                                    }
                                }
                            }
                        }
                    }
                    Ok(())
                });
        }
        slots.sort_unstable();
        slots.dedup();
        slots
    }

    pub(super) fn success_can_return(&self) -> bool {
        match &self.success {
            Lane::Bottom => false,
            Lane::Returning(_) | Lane::Ordered(_) => true,
            lane => {
                let congruence = ProjectionCongruence::new(&self.ports);
                lane.can_return_in(Some((&self.ports, &congruence)))
            }
        }
    }

    pub(crate) fn executed_may_retain(&self, parameter: usize) -> bool {
        self.may_retain.binary_search(&parameter).is_ok()
    }
}
