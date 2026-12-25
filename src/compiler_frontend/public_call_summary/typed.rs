//! Portable call-boundary vocabulary and typed allocation-summary composition.

pub(crate) mod guard;
pub(crate) mod lane;
pub(crate) mod validation;

use self::guard::{Guard, IdentityKind, Predicate, ProjectionCongruence};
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
    /// The parameter whose storage names this object, when one does.
    fn parameter(&self, ports: &[EntryPort]) -> Option<usize> {
        match self {
            Self::Entry(port) => Some(port.parameter(ports)),
            Self::Exact(port) | Self::RoutedFamily(port, _) => match port {
                ExportPort::Binding(parameter) | ExportPort::PrivateTerminal(parameter) => {
                    Some(*parameter)
                }
                ExportPort::Cell(path) | ExportPort::RetainedSlot(path) => Some(path.index),
                ExportPort::Result(_) => None,
            },
            Self::Family(..) => None,
        }
    }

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

/// A store into something that existed on entry.
#[derive(Debug, Clone, Copy)]
pub(crate) enum EntryStore<'facts> {
    /// The value at this port, or a cell inside it.
    Cell(PortId, Option<CallField>),
    /// Any cell of these types that these ports lead to.
    Reach(&'facts ReachBound),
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
    /// Everything reachable from these allocations, as captured by a callback.
    Graph(Vec<ObjectRef>),
    /// The loans carried by the callback at this entry value.
    Carried(PortId),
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
    /// Every value this post writes, with what holds it.
    fn stored_values(&self) -> impl Iterator<Item = (Holder<'_>, &ValueRef)> {
        let results = self
            .results
            .iter()
            .map(|(_, value)| (Holder::Result, value));
        let cells = self.cells.iter().flat_map(|(cell, post)| {
            let (CellPost::Replace(values) | CellPost::WeakJoin(values)) = post;
            let holder = match cell {
                CellPort::Slot(holder) | CellPort::Edge(holder, _) => Holder::Object(holder),
                CellPort::Terminal(port) => Holder::Terminal(*port),
            };
            values.iter().flatten().map(move |value| (holder, value))
        });
        let families = self.families.iter().flat_map(|(family, post)| {
            let (FamilyPost::Extend(values) | FamilyPost::ReplaceAll(values)) = post;
            values
                .iter()
                .map(|(value, _)| (Holder::Object(&family.receiver), value))
        });
        results.chain(cells).chain(families)
    }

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
                        ReceiverDependency::Known(objects) | ReceiverDependency::Graph(objects) => {
                            for object in objects {
                                self.object(object);
                            }
                        }
                        ReceiverDependency::Unresolved(bound) => self.ports(&bound.roots),
                        ReceiverDependency::Selection(port) | ReceiverDependency::Carried(port) => {
                            self.port(*port)
                        }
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

/// What holds a value once a call returns.
#[derive(Clone, Copy)]
enum Holder<'post> {
    Result,
    Object(&'post ObjectRef),
    /// The parameter's own place, assigned as a whole.
    Terminal(PortId),
}

impl Holder<'_> {
    fn parameter(self, ports: &[EntryPort]) -> Option<usize> {
        match self {
            Self::Result => None,
            Self::Object(object) => object.parameter(ports),
            Self::Terminal(port) => Some(port.parameter(ports)),
        }
    }
}

/// Every value stored in a root holder, or in a new value that one of those leads to.
fn reached_values<'post>(
    posts: &[&'post Post],
    is_root: impl Fn(Holder<'_>) -> bool,
) -> Vec<&'post ValueRef> {
    let mut reached: Vec<&ValueRef> = Vec::new();
    loop {
        let before = reached.len();
        for (holder, value) in posts.iter().flat_map(|post| post.stored_values()) {
            let is_held = is_root(holder)
                || reached.iter().any(|value| {
                    matches!((&value.source, holder),
                        (ValueSource::Allocation(object), Holder::Object(holder))
                            if object == holder)
                });
            if is_held && !reached.iter().any(|known| std::ptr::eq(*known, value)) {
                reached.push(value);
            }
        }
        if reached.len() == before {
            return reached;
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

    /// Whether a result may be part of what this parameter reaches, or still borrow from it.
    ///
    /// WHAT: a store into another parameter hands the value back too. Guards are ignored and any
    ///       loan counts, so only `false` is a proof.
    pub(crate) fn may_return_from(&self, parameter: usize) -> bool {
        let (posts, has_ordered) = self.returning_posts(|_| true);
        if has_ordered {
            return true;
        }
        if posts
            .iter()
            .flat_map(|post| post.coverage.clauses())
            .any(|clause| self.may_lend_from(&clause.sources, parameter))
        {
            return true;
        }

        // A new value can be kept inside the parameter and handed back as well.
        let is_part = |object: &ObjectRef| object.parameter(&self.ports) == Some(parameter);
        let kept = reached_values(
            &posts,
            |holder| matches!(holder, Holder::Object(object) if is_part(object)),
        );
        reached_values(&posts, |holder| match holder {
            Holder::Result | Holder::Terminal(_) => true,
            Holder::Object(holder) => holder
                .parameter(&self.ports)
                .is_some_and(|owner| owner != parameter),
        })
        .iter()
        .any(|value| {
            !value.dependencies.is_empty()
                || matches!(&value.source, ValueSource::Allocation(object)
                    if is_part(object) || kept.iter().any(|part| part.source == value.source))
        })
    }

    /// Whether `target` may reach or borrow a part of `source` once the call returns, or both may
    /// reach one new value.
    ///
    /// WHAT: guards are ignored, so only `false` is a proof.
    pub(crate) fn may_store_in(&self, source: usize, target: usize) -> bool {
        // Ordered effects only write literals and separate new values that hold literals.
        let (posts, _) = self.returning_posts(|_| true);
        let is_port = |port: &PortId, parameter| port.parameter(&self.ports) == parameter;
        let is_part =
            |object: &ObjectRef, parameter| object.parameter(&self.ports) == Some(parameter);
        let kept = reached_values(&posts, |holder| {
            holder.parameter(&self.ports) == Some(source)
        });
        let is_shared = |object: &ObjectRef| {
            is_part(object, source)
                || kept.iter().any(
                    |value| matches!(&value.source, ValueSource::Allocation(allocation) if allocation == object),
                )
        };
        let lends = |dependency: &ReceiverDependency| match dependency {
            ReceiverDependency::Known(objects) | ReceiverDependency::Graph(objects) => {
                objects.iter().any(is_shared)
            }
            ReceiverDependency::Unresolved(bound) => {
                bound.roots.iter().any(|port| is_port(port, source))
            }
            ReceiverDependency::Carried(port) | ReceiverDependency::Selection(port) => {
                is_port(port, source)
            }
            ReceiverDependency::SelectionRetained(object, _) => is_shared(object),
            ReceiverDependency::SelectionUnknown => true,
        };

        // An unresolved store into new storage may be into some that the target holds.
        let may_hold = |object: &ObjectRef| {
            object.is_family()
                || object
                    .parameter(&self.ports)
                    .is_none_or(|owner| owner == target)
        };
        let is_opaque = posts
            .iter()
            .flat_map(|post| post.coverage.clauses())
            .any(|clause| {
                let is_stored = match &clause.destination {
                    OpaqueDestination::WritableReach(bound) => {
                        bound.roots.iter().any(|port| is_port(port, target))
                    }
                    OpaqueDestination::Location(output) => match output {
                        OutputPort::Result(_) => false,
                        OutputPort::Cell(CellPort::Terminal(port)) => is_port(port, target),
                        OutputPort::Binding(object)
                        | OutputPort::Cell(CellPort::Slot(object) | CellPort::Edge(object, _)) => {
                            may_hold(object)
                        }
                        OutputPort::Family(family) => may_hold(&family.receiver),
                    },
                };
                is_stored
                    && (self.names_parameter(&clause.sources, source)
                        || clause
                            .sources
                            .links
                            .iter()
                            .any(|port| is_port(port, source))
                        || clause.sources.loans.iter().any(lends))
            });
        let is_linked = || {
            posts
                .iter()
                .flat_map(|post| &post.bindings)
                .any(|(binding, link)| {
                    let (is_shared, route) = match link {
                        BindingPost::OwnSlot => return false,
                        BindingPost::Link(object, route) => (is_shared(object), route),
                        BindingPost::Projected(cell, route) => (
                            match cell {
                                CellPort::Terminal(port) => is_port(port, source),
                                CellPort::Slot(object) | CellPort::Edge(object, _) => {
                                    is_shared(object)
                                }
                            },
                            route,
                        ),
                    };
                    is_part(binding, target) && (is_shared || route.dependencies.iter().any(lends))
                })
        };
        is_opaque
            || is_linked()
            || reached_values(&posts, |holder| {
                holder.parameter(&self.ports) == Some(target)
            })
            .iter()
            .any(|value| {
                value.dependencies.iter().any(lends)
                    || matches!(&value.source, ValueSource::Allocation(object) if is_shared(object))
            })
    }

    /// Every post on either lane, and whether a lane also has ordered effects. `follows` decides
    /// whether to include the posts that need a predicate to hold.
    fn returning_posts(&self, follows: impl Fn(Predicate) -> bool) -> (Vec<&Post>, bool) {
        let mut posts = Vec::new();
        let mut has_ordered = false;
        for lane in [&self.success, &self.error] {
            let _: Result<(), std::convert::Infallible> = lane.visit_nodes(
                &mut (),
                |_, predicate| Ok(follows(predicate)),
                |_, _, factor| {
                    match factor {
                        ReturningFactor::Snapshot(product) => posts.extend(
                            product
                                .components()
                                .iter()
                                .flat_map(|part| &part.alternatives),
                        ),
                        ReturningFactor::Ordered(_) => has_ordered = true,
                    }
                    Ok(())
                },
            );
        }
        (posts, has_ordered)
    }

    /// Visit every store into something that existed on entry.
    ///
    /// WHAT: a store into a new value is left out, because only the store that keeps that value can
    ///       make it reachable from an entry. Ordered effects are left out too. They only write
    ///       literals and separate new values that hold literals.
    /// WHY: when two parameters hold the same allocation, a store is named after either of them.
    ///      The posts for separate allocations already list it under the right one.
    pub(crate) fn visit_entry_stores<'facts>(
        &'facts self,
        visit: &mut impl FnMut(EntryStore<'facts>),
    ) {
        let object = |object: &ObjectRef, field| match object {
            ObjectRef::Entry(port) => Some(EntryStore::Cell(*port, field)),
            _ => None,
        };
        let cell = |cell: &CellPort| match cell {
            CellPort::Slot(holder) => object(holder, None),
            CellPort::Terminal(port) => Some(EntryStore::Cell(*port, None)),
            CellPort::Edge(holder, field) => object(holder, Some(*field)),
        };
        let family = |family: &FamilyPort| object(&family.receiver, Some(family.selector));
        let (posts, _) = self.returning_posts(|predicate| match predicate {
            Predicate::Equal(IdentityKind::Allocation, left, right) => {
                left.parameter(&self.ports) == right.parameter(&self.ports)
            }
            _ => true,
        });
        for post in posts {
            post.cells
                .iter()
                .filter_map(|(target, _)| cell(target))
                .for_each(&mut *visit);
            post.families
                .iter()
                .filter_map(|(target, _)| family(target))
                .for_each(&mut *visit);
            for clause in post.coverage.clauses() {
                let store = match &clause.destination {
                    OpaqueDestination::Location(OutputPort::Cell(target)) => cell(target),
                    OpaqueDestination::Location(OutputPort::Family(target)) => family(target),
                    OpaqueDestination::Location(OutputPort::Result(_) | OutputPort::Binding(_)) => {
                        None
                    }
                    OpaqueDestination::WritableReach(bound) => Some(EntryStore::Reach(bound)),
                };
                store.into_iter().for_each(&mut *visit);
            }
        }
    }

    fn may_lend_from(&self, sources: &OpaqueSources, parameter: usize) -> bool {
        !sources.loans.is_empty() || self.names_parameter(sources, parameter)
    }

    fn names_parameter(&self, sources: &OpaqueSources, parameter: usize) -> bool {
        sources
            .values
            .iter()
            .chain(&sources.dependencies)
            .any(|source| {
                let roots = match source {
                    OpaqueSource::Value(port) => std::slice::from_ref(port),
                    OpaqueSource::Reach(reach) => &reach.roots,
                };
                roots
                    .iter()
                    .any(|port| port.parameter(&self.ports) == parameter)
            })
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
