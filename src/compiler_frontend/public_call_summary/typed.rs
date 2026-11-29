//! Finite call-boundary identities, guarded products and their widening order.
//!
//! A local decision partitions a relation already certified to factor by its
//! supports. Independent local decisions compose by conjunction, not by
//! widening their posts or by enumerating the product of their guard paths.

use super::{
    CallEndpoint, CallField, CallParameterPath, CallResultPath, PublicCallParameterAccess,
    allocation_error, sorted_subset, strictly_sorted,
};
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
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
pub(crate) enum IdentityKind {
    Wrapper,
    Cell,
    Allocation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Role {
    Slot,
    WholeAlias,
    ProjectedAlias,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Predicate {
    Role(PortId, Role),
    Equal(IdentityKind, PortId, PortId),
    Writable(PortId),
    DerivedFrom(PortId, PortId),
}

impl Predicate {
    fn canonical(self) -> Self {
        match self {
            Self::Equal(kind, left, right) if right < left => Self::Equal(kind, right, left),
            _ => self,
        }
    }

    fn visit_ports(self, visit: &mut impl FnMut(PortId)) {
        match self {
            Self::Role(port, _) | Self::Writable(port) => visit(port),
            Self::Equal(_, left, right) | Self::DerivedFrom(left, right) => {
                visit(left);
                visit(right);
            }
        }
    }
}

pub(crate) type Literal = (Predicate, bool);

/// Equality is closed separately for each kind of object. A different parameter
/// spelling is never, on its own, a disequality.
#[derive(Default)]
struct GuardFacts {
    parents: BTreeMap<(IdentityKind, PortId), PortId>,
    unequal: Vec<(IdentityKind, PortId, PortId)>,
    roles: BTreeMap<PortId, u8>,
    access: BTreeMap<Predicate, bool>,
}

impl GuardFacts {
    fn under(path: &[Literal]) -> Self {
        let mut facts = Self::default();
        for &literal in path {
            facts.assume(literal);
        }
        facts
    }

    fn representative(&self, kind: IdentityKind, mut port: PortId) -> PortId {
        while let Some(&parent) = self.parents.get(&(kind, port)) {
            port = parent;
        }
        port
    }

    fn role_bit(role: Role) -> u8 {
        1 << role as u8
    }

    fn meaning(&self, predicate: Predicate) -> Option<bool> {
        match predicate {
            Predicate::Equal(kind, left, right) => {
                let left = self.representative(kind, left);
                let right = self.representative(kind, right);
                if left == right {
                    Some(true)
                } else if self.unequal.iter().any(|&(sort, a, b)| {
                    if kind != sort {
                        return false;
                    }
                    let a = self.representative(kind, a);
                    let b = self.representative(kind, b);
                    (left == a && right == b) || (left == b && right == a)
                }) {
                    Some(false)
                } else {
                    None
                }
            }
            Predicate::Role(port, role) => {
                let possible = self.roles.get(&port).copied().unwrap_or(0b111);
                let bit = Self::role_bit(role);
                if possible & bit == 0 {
                    Some(false)
                } else {
                    (possible == bit).then_some(true)
                }
            }
            _ => self.access.get(&predicate).copied(),
        }
    }

    fn assume(&mut self, (predicate, holds): Literal) -> bool {
        if let Some(known) = self.meaning(predicate) {
            return known == holds;
        }
        match predicate {
            Predicate::Equal(kind, left, right) if holds => {
                let left = self.representative(kind, left);
                let right = self.representative(kind, right);
                self.parents
                    .insert((kind, left.max(right)), left.min(right));
            }
            Predicate::Equal(kind, left, right) => self.unequal.push((kind, left, right)),
            Predicate::Role(port, role) => {
                let possible = self.roles.entry(port).or_insert(0b111);
                let bit = Self::role_bit(role);
                *possible &= if holds { bit } else { !bit };
            }
            _ => {
                self.access.insert(predicate, holds);
            }
        }
        true
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Guard(Vec<Literal>);

impl Guard {
    pub(crate) fn literals(&self) -> &[Literal] {
        &self.0
    }

    /// GuardFacts emits each positive equality in leader/member form. Include
    /// the leader as a member of its own class for predecessor seeding.
    pub(crate) fn allocation_members(&self) -> impl Iterator<Item = (PortId, PortId)> + '_ {
        let mut previous_leader = None;
        self.0
            .iter()
            .filter_map(move |&(test, holds)| match test {
                Predicate::Equal(IdentityKind::Allocation, leader, member) if holds => {
                    let first = previous_leader.replace(leader) != Some(leader);
                    Some([first.then_some((leader, leader)), Some((member, leader))])
                }
                _ => None,
            })
            .flatten()
            .flatten()
    }

    pub(crate) fn implied_by(literals: &[Literal], predicate: Predicate) -> Option<bool> {
        GuardFacts::under(literals).meaning(predicate)
    }

    pub(crate) fn new(literals: impl IntoIterator<Item = Literal>) -> Option<Self> {
        let mut facts = GuardFacts::default();
        for (test, holds) in literals {
            if !facts.assume((test.canonical(), holds)) {
                return None;
            }
        }
        let mut normalised = Vec::new();
        for &(kind, port) in facts.parents.keys() {
            normalised.push((
                Predicate::Equal(kind, facts.representative(kind, port), port),
                true,
            ));
        }
        for &(kind, left, right) in &facts.unequal {
            let left = facts.representative(kind, left);
            let right = facts.representative(kind, right);
            normalised.push((Predicate::Equal(kind, left, right).canonical(), false));
        }
        for (&port, &possible) in &facts.roles {
            for role in [Role::Slot, Role::WholeAlias, Role::ProjectedAlias] {
                let bit = GuardFacts::role_bit(role);
                if possible == bit {
                    normalised.push((Predicate::Role(port, role), true));
                } else if possible.count_ones() > 1 && possible & bit == 0 {
                    normalised.push((Predicate::Role(port, role), false));
                }
            }
        }
        normalised.extend(facts.access);
        normalised.sort_unstable();
        normalised.dedup();
        Some(Self(normalised))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ExportPort {
    Result(CallResultPath),
    Binding(usize),
    PrivateTerminal(usize),
    Cell(CallParameterPath),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum StorageKind {
    Wrapper,
    Allocation,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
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
            Self::Exact(ExportPort::Result(_) | ExportPort::Cell(_)) | Self::RoutedFamily(..) => {
                Some(StorageKind::Allocation)
            }
            Self::Family(kind, _) => Some(*kind),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CellPort {
    Slot(ObjectRef),
    Terminal(PortId),
    Edge(ObjectRef, CallField),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct FamilyPort {
    pub receiver: ObjectRef,
    pub selector: CallField,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum OutputPort {
    Result(usize),
    Binding(ObjectRef),
    Cell(CellPort),
    Family(FamilyPort),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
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

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum OpaqueDestination {
    Location(OutputPort),
    WritableReach(ReachBound),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum OpaqueSource {
    Value(PortId),
    Reach(ReachBound),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct OpaqueSources {
    pub values: Vec<OpaqueSource>,
    pub links: Vec<PortId>,
    pub dependencies: Vec<OpaqueSource>,
    /// Loans already issued against receivers, independent of carried loans.
    pub loans: Vec<ReceiverDependency>,
}

/// A source certificate belongs to one destination, even if actual
/// substitution makes that destination overlap another clause's.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct OpaqueClause {
    pub destination: OpaqueDestination,
    pub sources: OpaqueSources,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ScalarSourceBound {
    Values(Vec<PortId>),
    Reach(ReachBound),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ScalarSource {
    EntryValue(PortId),
    Independent,
    Unresolved(ScalarSourceBound),
}

/// A retained access restriction is independent of the value's source. `None`
/// in a raw value transfer leaves the actual snapshot's permission unchanged.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct PathAccess {
    pub restriction: Option<Permission>,
    pub derived_from: Option<Derivation>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Derivation {
    Entry(PortId),
    Retained(ObjectRef),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct RetainedRoute {
    pub access: PathAccess,
    pub dependencies: Vec<ReceiverDependency>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ReceiverDependency {
    Known(Vec<ObjectRef>),
    Unresolved(ReachBound),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ValueSource {
    Scalar(ScalarSource),
    Allocation(ObjectRef),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ValueRef {
    pub source: ValueSource,
    pub access: PathAccess,
    pub dependencies: Vec<ReceiverDependency>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum BindingPost {
    OwnSlot,
    Link(ObjectRef, RetainedRoute),
    Projected(CellPort, RetainedRoute),
}

/// A post records a nonempty cell snapshot, not a list of successive writes.
/// `None` is explicit absence: it can coexist with a value and is distinct
/// from omission.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CellPost {
    Replace(Vec<Option<ValueRef>>),
    WeakJoin(Vec<Option<ValueRef>>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Occurrence {
    AtMostOnce,
    MaybeMany,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum FamilyPost {
    Extend(Vec<(ValueRef, Occurrence)>),
    ReplaceAll(Vec<(ValueRef, Occurrence)>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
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

#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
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
            fn object(&mut self, object: &ObjectRef) {
                if let ObjectRef::Entry(port) = object {
                    (self.0)(*port);
                }
            }

            fn cell(&mut self, cell: &CellPort) {
                match cell {
                    CellPort::Terminal(port) => (self.0)(*port),
                    CellPort::Slot(object) | CellPort::Edge(object, _) => self.object(object),
                }
            }

            fn ports(&mut self, ports: &[PortId]) {
                ports.iter().copied().for_each(&mut *self.0);
            }

            fn opaque_source(&mut self, source: &OpaqueSource) {
                match source {
                    OpaqueSource::Value(port) => (self.0)(*port),
                    OpaqueSource::Reach(bound) => self.ports(&bound.roots),
                }
            }

            fn route(&mut self, access: &PathAccess, dependencies: &[ReceiverDependency]) {
                match &access.derived_from {
                    Some(Derivation::Entry(port)) => (self.0)(*port),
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
                    }
                }
            }

            fn value(&mut self, value: &ValueRef) {
                match &value.source {
                    ValueSource::Allocation(object) => self.object(object),
                    ValueSource::Scalar(ScalarSource::EntryValue(port)) => (self.0)(*port),
                    ValueSource::Scalar(ScalarSource::Unresolved(bound)) => match bound {
                        ScalarSourceBound::Values(ports) => self.ports(ports),
                        ScalarSourceBound::Reach(bound) => self.ports(&bound.roots),
                    },
                    ValueSource::Scalar(ScalarSource::Independent) => {}
                }
                self.route(&value.access, &value.dependencies);
            }
        }

        let mut walk = Visitor(visit);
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
            walk.dependencies(&clause.sources.loans);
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

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Component {
    pub support: SupportId,
    pub alternatives: Vec<Post>,
}

/// Omission of a support in a reachable product denotes its identity
/// alternative. The zero-component product is therefore distinct from bottom.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Product(Option<Arc<[Component]>>);

impl Product {
    pub(crate) fn new(mut components: Vec<Component>) -> Option<Self> {
        components.sort_unstable_by_key(|component| component.support);
        if !strictly_sorted(components.iter().map(|component| component.support)) {
            return None;
        }
        for component in &mut components {
            if component.alternatives.is_empty() {
                return None;
            }
            component.alternatives.sort_unstable();
            component.alternatives.dedup();
        }
        components.retain(|component| component.alternatives.as_slice() != [Post::default()]);
        Some(Self::from_sorted(components))
    }

    pub(crate) fn components(&self) -> &[Component] {
        self.0.as_deref().unwrap_or(&[])
    }

    fn from_sorted(components: Vec<Component>) -> Self {
        Self((!components.is_empty()).then(|| Arc::from(components)))
    }

    fn contains(&self, lower: &Self) -> bool {
        let mut upper = self.components().iter().peekable();
        let preserve = Post::default();
        for component in lower.components() {
            while upper
                .peek()
                .is_some_and(|next| next.support < component.support)
            {
                let next = upper.next().expect("peeked support");
                if next.alternatives.binary_search(&preserve).is_err() {
                    return false;
                }
            }
            let Some(next) = upper.next_if(|next| next.support == component.support) else {
                return false;
            };
            // A whole post is the unit of containment, including each opaque
            // destination's source certificate.
            if !sorted_subset(&component.alternatives, &next.alternatives) {
                return false;
            }
        }
        upper.all(|next| next.alternatives.binary_search(&preserve).is_ok())
    }

    pub(crate) fn merge_independent(&self, other: &Self) -> Self {
        Self::compose([self, other].into_iter()).expect("disjoint boundary supports")
    }

    /// Conjunction installs the complete component rows; it never adds preserve
    /// alternatives. Reuse a sole nonidentity product without copying any posts.
    fn compose<'a>(products: impl Iterator<Item = &'a Self>) -> Option<Self> {
        let mut products = products.filter(|product| !product.components().is_empty());
        let Some(first) = products.next() else {
            return Some(Self::default());
        };
        let Some(second) = products.next() else {
            return Some(first.clone());
        };
        let mut components =
            Vec::with_capacity(first.components().len() + second.components().len());
        for product in [first, second].into_iter().chain(products) {
            components.extend_from_slice(product.components());
        }
        components.sort_unstable_by_key(|component| component.support);
        strictly_sorted(components.iter().map(|component| component.support))
            .then(|| Self::from_sorted(components))
    }

    fn union(&self, other: &Self) -> Self {
        let mut left = self.components().iter().peekable();
        let mut right = other.components().iter().peekable();
        let mut components =
            Vec::with_capacity(self.components().len().max(other.components().len()));
        while let Some(next) = match (left.peek(), right.peek()) {
            (None, None) => None,
            (Some(a), Some(b)) if a.support == b.support => {
                let a = left.next().expect("peeked component");
                let b = right.next().expect("peeked component");
                let alternatives = join_alternatives(&a.alternatives, &b.alternatives);
                Some(Component {
                    support: a.support,
                    alternatives,
                })
            }
            (Some(a), Some(b)) if a.support < b.support => left.next().map(with_preserve),
            (Some(_), None) => left.next().map(with_preserve),
            _ => right.next().map(with_preserve),
        } {
            components.push(next);
        }
        Self::from_sorted(components)
    }
}

fn join_alternatives(left: &[Post], right: &[Post]) -> Vec<Post> {
    let mut alternatives = Vec::with_capacity(left.len().max(right.len()));
    let mut left = left.iter().peekable();
    let mut right = right.iter().peekable();
    while let Some((a, b)) = left.peek().zip(right.peek()) {
        if a < b {
            alternatives.extend(left.next().cloned());
        } else {
            if a == b {
                left.next();
            }
            alternatives.extend(right.next().cloned());
        }
    }
    alternatives.extend(left.cloned());
    alternatives.extend(right.cloned());
    alternatives
}

fn with_preserve(component: &Component) -> Component {
    let mut component = component.clone();
    let preserve = Post::default();
    if let Err(index) = component.alternatives.binary_search(&preserve) {
        component.alternatives.insert(index, preserve);
    }
    component
}

#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Lane {
    #[default]
    Bottom,
    Returning(Product),
    Decision(Arc<Decision>),
    Conjunction(Conjunction),
    ReachPrefix(Arc<ReachPrefix>),
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone)]
pub(crate) struct Conjunction(Arc<[Lane]>);

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Decision {
    predicate: Predicate,
    no: Lane,
    yes: Lane,
}

/// A statement prefix can extend another prefix without copying its factors.
/// Prefixes never carry posts and do not occur inside an ordinary decision.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ReachPrefix {
    next: Lane,
    earlier: Lane,
}

impl Ord for ReachPrefix {
    fn cmp(&self, other: &Self) -> Ordering {
        if std::ptr::eq(self, other) {
            return Ordering::Equal;
        }
        self.next
            .cmp(&other.next)
            .then_with(|| self.earlier.cmp(&other.earlier))
    }
}

impl PartialOrd for ReachPrefix {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Lane {
    pub(crate) fn guarded(guard: Guard, product: Product) -> Self {
        let mut lane = Self::Returning(product);
        for (predicate, truth) in guard.0.into_iter().rev() {
            let (no, yes) = if truth {
                (Self::Bottom, lane)
            } else {
                (lane, Self::Bottom)
            };
            lane = Self::Decision(Arc::new(Decision { predicate, no, yes }));
        }
        lane.union(&Self::Bottom)
    }

    #[cfg(test)]
    pub(crate) fn for_presentation(
        &self,
        mut matches: impl FnMut(Predicate) -> bool,
    ) -> Option<Product> {
        if self.is_conjunction() {
            let mut product = None;
            let result: Result<(), std::convert::Infallible> = self.visit_compatible(
                |test| Ok(Some(matches(test))),
                |_, row| {
                    product = Some(row.clone());
                    Ok(())
                },
            );
            result.expect("testing a presentation cannot fail");
            return product;
        }
        let mut current = self;
        loop {
            match current {
                Self::Bottom => return None,
                Self::Returning(product) => return Some(product.clone()),
                Self::Decision(test) => {
                    current = if matches(test.predicate) {
                        &test.yes
                    } else {
                        &test.no
                    };
                }
                Self::Conjunction(_) | Self::ReachPrefix(_) => unreachable!("flat decision"),
            }
        }
    }

    pub(crate) fn can_return(&self) -> bool {
        if !self.is_conjunction() {
            return !matches!(self, Self::Bottom);
        }
        let factors = self.flat_factors();
        align_factors(&factors, None).into_iter().all(|group| {
            if let [index] = group.as_slice() {
                return factors[*index].can_return();
            }
            Self::visit_compatible_guards(
                group.into_iter().map(|index| factors[index]),
                |_| Ok(None),
                |_| Err(()),
            )
            .is_err()
        })
    }

    /// A projection can omit the actuals only when they cannot decide reach.
    pub(crate) fn structural_reach(&self) -> Option<bool> {
        match self {
            Self::Bottom => Some(false),
            Self::Returning(_) => Some(true),
            Self::Decision(test) => {
                let no = test.no.structural_reach()?;
                (test.yes.structural_reach()? == no).then_some(no)
            }
            Self::Conjunction(_) | Self::ReachPrefix(_) => {
                let mut reach = Some(true);
                self.visit_factors(|factor| match factor.structural_reach() {
                    Some(false) => reach = Some(false),
                    None if reach == Some(true) => reach = None,
                    _ => {}
                });
                reach
            }
        }
    }

    pub(crate) fn result_extent(&self) -> usize {
        if self.is_conjunction() {
            let factors = self.flat_factors();
            let mut extent = 0;
            for group in align_factors(&factors, None) {
                if let [index] = group.as_slice() {
                    if !factors[*index].can_return() {
                        return 0;
                    }
                    extent = extent.max(factors[*index].result_extent());
                    continue;
                }
                let mut reachable = false;
                let mut cursor = DecisionCursor::new(group.into_iter().map(|index| factors[index]));
                let _: Result<(), std::convert::Infallible> = cursor.walk(
                    cursor.lanes.len(),
                    &mut Vec::new(),
                    &mut |_| Ok(None),
                    &mut |_, leaves| {
                        reachable = true;
                        for leaf in leaves {
                            extent = extent.max(leaf.result_extent());
                        }
                        Ok(())
                    },
                );
                if !reachable {
                    return 0;
                }
            }
            return extent;
        }
        let mut extent = 0;
        let _: Result<(), std::convert::Infallible> = self.visit_products(|_, product| {
            for slot in product
                .components()
                .iter()
                .flat_map(|component| &component.alternatives)
                .flat_map(Post::result_slots)
            {
                extent = extent.max(slot.saturating_add(1));
            }
            Ok(())
        });
        extent
    }

    /// A partial actual can admit both arms, but it cannot admit inconsistent
    /// combinations of the same typed observations.
    pub(crate) fn visit_compatible<E>(
        &self,
        observe: impl FnMut(Predicate) -> Result<Option<bool>, E>,
        mut visit: impl FnMut(&[Literal], &Product) -> Result<(), E>,
    ) -> Result<(), E> {
        Self::visit_compatible_leaves([self], observe, |path, leaves| {
            if let [Self::Returning(product)] = leaves {
                return visit(path, product);
            }
            let product = Product::compose(leaves.iter().filter_map(|lane| lane.product()))
                .expect("simultaneous products have disjoint supports");
            visit(path, &product)
        })
    }

    /// Visit the feasible returning paths of borrowed factors without joining their posts.
    pub(crate) fn visit_compatible_guards<'lane, E>(
        factors: impl IntoIterator<Item = &'lane Self>,
        observe: impl FnMut(Predicate) -> Result<Option<bool>, E>,
        mut visit: impl FnMut(&[Literal]) -> Result<(), E>,
    ) -> Result<(), E> {
        Self::visit_compatible_leaves(factors, observe, |path, _| visit(path))
    }

    fn visit_compatible_leaves<'lane, E>(
        factors: impl IntoIterator<Item = &'lane Self>,
        mut observe: impl FnMut(Predicate) -> Result<Option<bool>, E>,
        mut visit: impl FnMut(&[Literal], &[&'lane Self]) -> Result<(), E>,
    ) -> Result<(), E> {
        let mut path = Vec::new();
        let mut factors = factors.into_iter().peekable();
        let mut borrowed = Vec::new();
        if let Some(first) = factors.next() {
            if factors.peek().is_none() && !first.is_conjunction() {
                return first.visit_arms(&mut path, &mut observe, &mut visit);
            }
            first.visit_factors(|factor| borrowed.push(factor));
            for lane in factors {
                lane.visit_factors(|factor| borrowed.push(factor));
            }
        }
        let mut cursor = DecisionCursor::new(borrowed);
        cursor.walk(cursor.lanes.len(), &mut path, &mut observe, &mut visit)
    }

    fn visit_arms<'lane, E>(
        &'lane self,
        path: &mut Vec<Literal>,
        observe: &mut impl FnMut(Predicate) -> Result<Option<bool>, E>,
        visit: &mut impl FnMut(&[Literal], &[&'lane Self]) -> Result<(), E>,
    ) -> Result<(), E> {
        match self {
            Self::Bottom => Ok(()),
            Self::Returning(_) => visit(path, &[self]),
            Self::Decision(test) => {
                let observation = observe(test.predicate)?;
                let implied = GuardFacts::under(path).meaning(test.predicate);
                for (truth, arm) in [(false, &test.no), (true, &test.yes)] {
                    if observation.is_some_and(|holds| holds != truth)
                        || implied.is_some_and(|holds| holds != truth)
                        || !arm.can_return()
                    {
                        continue;
                    }
                    path.push((test.predicate, truth));
                    arm.visit_arms(path, observe, visit)?;
                    path.pop();
                }
                Ok(())
            }
            Self::Conjunction(_) | Self::ReachPrefix(_) => unreachable!("flat decision"),
        }
    }

    /// Align the least test before joining. Tests implied by earlier typed
    /// observations have one feasible arm; they are not arbitrary don't-cares.
    pub(crate) fn union(&self, other: &Self) -> Self {
        if self.is_conjunction() || other.is_conjunction() {
            return self.union_conjunction(other);
        }
        join_lanes(self, other, &mut Vec::new(), &mut BTreeSet::new())
    }

    pub(crate) fn compose_supports(mut lanes: Vec<Self>) -> Self {
        if lanes.len() == 1 {
            return lanes.pop().expect("one lane");
        }
        if let [Self::Returning(left), Self::Returning(right)] = lanes.as_slice() {
            return Self::Returning(left.merge_independent(right));
        }
        if lanes.iter().any(Self::is_conjunction) {
            let mut flattened = Vec::new();
            for lane in &lanes {
                lane.visit_factors(|factor| flattened.push(factor.clone()));
            }
            lanes = flattened;
        }
        if lanes.iter().any(|lane| matches!(lane, Self::Bottom)) {
            return Self::Bottom;
        }
        let plain = Product::compose(lanes.iter().filter_map(Self::product))
            .expect("disjoint boundary supports");
        lanes.retain(|lane| !matches!(lane, Self::Returning(_)));
        if lanes.is_empty() {
            return Self::Returning(plain);
        }
        if !plain.components().is_empty() {
            lanes.push(Self::Returning(plain));
        }
        if lanes.len() == 1 {
            return lanes.pop().expect("one factor");
        }
        Self::Conjunction(Conjunction(lanes.into()))
    }

    /// The ordinary outcome representation has contiguous, flat factors. A
    /// persistent permission prefix instead uses `visit_factors`.
    pub(crate) fn factors(&self) -> &[Self] {
        match self {
            Self::Conjunction(factors) => &factors.0,
            _ => std::slice::from_ref(self),
        }
    }

    pub(crate) fn visit_factors<'lane>(&'lane self, mut visit: impl FnMut(&'lane Self)) {
        fn walk<'lane>(lane: &'lane Lane, visit: &mut impl FnMut(&'lane Lane)) {
            match lane {
                Lane::ReachPrefix(prefix) => {
                    walk(&prefix.earlier, visit);
                    walk(&prefix.next, visit);
                }
                Lane::Conjunction(factors) => factors.0.iter().for_each(visit),
                factor => visit(factor),
            }
        }
        walk(self, &mut visit);
    }

    pub(crate) fn append_reach(&self, next: Self) -> Self {
        match (self, &next) {
            (Self::Bottom, _) | (_, Self::Bottom) => Self::Bottom,
            (Self::Returning(product), _) if product.components().is_empty() => next,
            (_, Self::Returning(product)) if product.components().is_empty() => self.clone(),
            _ => Self::ReachPrefix(Arc::new(ReachPrefix {
                next,
                earlier: self.clone(),
            })),
        }
    }

    /// Substitution can connect previously independent factors. Install their
    /// simultaneous rows under the same coherent, ordered guard path.
    pub(crate) fn compose_joint(lanes: &[&Self]) -> Self {
        if let [lane] = lanes
            && !lane.is_conjunction()
        {
            return (*lane).clone();
        }
        let mut factors = Vec::new();
        for lane in lanes {
            lane.visit_factors(|factor| factors.push(factor));
        }
        DecisionCursor::new(factors)
            .compose(&mut Vec::new(), &mut BTreeSet::new())
            .expect("simultaneous products have disjoint supports")
    }

    /// Metadata can inspect borrowed local leaves without constructing joint
    /// rows or traversing all their returning paths.
    pub(crate) fn visit_products<'lane, E>(
        &'lane self,
        mut visit: impl FnMut(bool, &'lane Product) -> Result<(), E>,
    ) -> Result<(), E> {
        self.visit_nodes(
            &mut visit,
            |_, _| Ok(()),
            |visit, guarded, product| visit(guarded, product),
        )
    }

    pub(crate) fn visit_entry_ports(&self, mut visit: impl FnMut(PortId)) {
        let _: Result<(), std::convert::Infallible> = self.visit_nodes(
            &mut visit,
            |visit, test| {
                test.visit_ports(visit);
                Ok(())
            },
            |visit, _, product| {
                for post in product
                    .components()
                    .iter()
                    .flat_map(|component| &component.alternatives)
                {
                    post.visit_entry_ports(true, visit);
                }
                Ok(())
            },
        );
    }

    #[cfg(test)]
    pub(crate) fn decision_count(&self) -> usize {
        let mut count = 0;
        let _: Result<(), std::convert::Infallible> = self.visit_nodes(
            &mut count,
            |count, _| {
                *count += 1;
                Ok(())
            },
            |_, _, _| Ok(()),
        );
        count
    }

    fn visit_nodes<'lane, S, E>(
        &'lane self,
        state: &mut S,
        mut test: impl FnMut(&mut S, Predicate) -> Result<(), E>,
        mut leaf: impl FnMut(&mut S, bool, &'lane Product) -> Result<(), E>,
    ) -> Result<(), E> {
        #[derive(Default)]
        struct Seen {
            decisions: BTreeSet<*const Decision>,
            prefixes: BTreeSet<*const ReachPrefix>,
            conjunctions: BTreeSet<*const Lane>,
        }

        fn walk<'lane, S, E>(
            lane: &'lane Lane,
            guarded: bool,
            seen: &mut Seen,
            state: &mut S,
            test: &mut impl FnMut(&mut S, Predicate) -> Result<(), E>,
            leaf: &mut impl FnMut(&mut S, bool, &'lane Product) -> Result<(), E>,
        ) -> Result<(), E> {
            match lane {
                Lane::Bottom => Ok(()),
                Lane::Returning(product) => leaf(state, guarded, product),
                Lane::Decision(decision) => {
                    if seen.decisions.insert(Arc::as_ptr(decision)) {
                        test(state, decision.predicate)?;
                        walk(&decision.no, true, seen, state, test, leaf)?;
                        walk(&decision.yes, true, seen, state, test, leaf)?;
                    }
                    Ok(())
                }
                Lane::Conjunction(factors) => {
                    if seen.conjunctions.insert(factors.0.as_ptr()) {
                        for factor in factors.0.iter() {
                            walk(factor, guarded, seen, state, test, leaf)?;
                        }
                    }
                    Ok(())
                }
                Lane::ReachPrefix(prefix) => {
                    if seen.prefixes.insert(Arc::as_ptr(prefix)) {
                        walk(&prefix.earlier, guarded, seen, state, test, leaf)?;
                        walk(&prefix.next, guarded, seen, state, test, leaf)?;
                    }
                    Ok(())
                }
            }
        }

        match self {
            Self::Bottom => Ok(()),
            Self::Returning(product) => leaf(state, false, product),
            _ => walk(
                self,
                false,
                &mut Seen::default(),
                state,
                &mut test,
                &mut leaf,
            ),
        }
    }

    fn is_conjunction(&self) -> bool {
        matches!(self, Self::Conjunction(_) | Self::ReachPrefix(_))
    }

    fn flat_factors(&self) -> Vec<&Self> {
        let mut factors = Vec::new();
        self.visit_factors(|factor| factors.push(factor));
        factors
    }

    fn product(&self) -> Option<&Product> {
        match self {
            Self::Returning(product) => Some(product),
            _ => None,
        }
    }

    fn union_conjunction(&self, other: &Self) -> Self {
        if matches!(other, Self::Bottom) || self == other {
            return self.clone();
        }
        if matches!(self, Self::Bottom) {
            return other.clone();
        }
        // When the common term returns, both sides agree on its owned rows
        // and the join touches only the remaining rows. Otherwise both sides
        // are bottom. Keep such terms factored, joining just the remainders.
        let mut common = Vec::new();
        let mut left = Vec::new();
        let mut right = other.flat_factors();
        self.visit_factors(|factor| {
            if let Some(index) = right.iter().position(|&candidate| candidate == factor) {
                right.remove(index);
                common.push(factor.clone());
            } else {
                left.push(factor);
            }
        });
        let joint = Self::compose_joint(&left).union(&Self::compose_joint(&right));
        common.push(joint);
        Self::compose_supports(common)
    }

    /// Project a local call whose structural graph proved the components
    /// independent. Foreign guard arms contribute reach, never foreign posts.
    pub(crate) fn project_components(
        &self,
        supports: &[SupportId],
        owns_guard: impl Fn(Predicate) -> bool + Copy,
    ) -> Option<Self> {
        match self {
            Self::Bottom => Some(Self::Bottom),
            Self::Returning(product) => {
                let selected =
                    |component: &&Component| supports.binary_search(&component.support).is_ok();
                if product
                    .components()
                    .iter()
                    .all(|component| selected(&component))
                {
                    Some(self.clone())
                } else {
                    Some(Self::Returning(Product::from_sorted(
                        product
                            .components()
                            .iter()
                            .filter(selected)
                            .cloned()
                            .collect(),
                    )))
                }
            }
            Self::Decision(test) => {
                let no = test.no.project_components(supports, owns_guard)?;
                let yes = test.yes.project_components(supports, owns_guard)?;
                if no == yes {
                    Some(no)
                } else if owns_guard(test.predicate) {
                    Some(Self::Decision(Arc::new(Decision {
                        predicate: test.predicate,
                        no,
                        yes,
                    })))
                } else if !no.can_return() {
                    Some(yes)
                } else if !yes.can_return() {
                    Some(no)
                } else {
                    // Both arms return, but disagree on a selected effect or
                    // condition. They were not independent components.
                    None
                }
            }
            Self::Conjunction(_) | Self::ReachPrefix(_) => {
                let mut projected = Vec::new();
                self.visit_factors(|factor| {
                    projected.push(factor.project_components(supports, owns_guard))
                });
                let projected = projected.into_iter().collect::<Option<Vec<_>>>()?;
                Some(Self::compose_supports(projected))
            }
        }
    }

    fn head(&self) -> Option<Predicate> {
        match self {
            Self::Decision(test) => Some(test.predicate),
            _ => None,
        }
    }

    fn branch(&self, predicate: Predicate, yes: bool) -> &Self {
        match self {
            Self::Decision(test) if test.predicate == predicate => {
                if yes {
                    &test.yes
                } else {
                    &test.no
                }
            }
            _ => self,
        }
    }

    fn role_arm(&self, port: PortId, role: Role) -> &Self {
        let mut lane = self;
        while let Some(Predicate::Role(test_port, test_role)) = lane.head() {
            if test_port != port {
                break;
            }
            lane = lane.branch(Predicate::Role(port, test_role), role == test_role);
        }
        lane
    }
}

#[test]
fn structural_reach_requires_both_guard_arms_to_agree() {
    let predicate = Predicate::Writable(PortId(0));
    let arm = |truth| {
        Lane::guarded(
            Guard::new([(predicate, truth)]).unwrap(),
            Product::default(),
        )
    };
    let yes = arm(true);
    assert_eq!(yes.structural_reach(), None);
    assert_eq!(yes.union(&arm(false)).structural_reach(), Some(true));
    assert_eq!(Lane::Bottom.structural_reach(), Some(false));
}

fn join_lanes(
    left: &Lane,
    right: &Lane,
    path: &mut Vec<Literal>,
    shared: &mut BTreeSet<Arc<Decision>>,
) -> Lane {
    let Some(predicate) = left.head().into_iter().chain(right.head()).min() else {
        return match (left, right) {
            (Lane::Returning(a), Lane::Returning(b)) if a != b => Lane::Returning(a.union(b)),
            (Lane::Bottom, _) => right.clone(),
            _ => left.clone(),
        };
    };
    if let Predicate::Role(port, _) = predicate {
        // All role tests for this wrapper precede the remaining predicates.
        // Seal its three feasible arms in one fixed two-test basis.
        let arm = |role| (left.role_arm(port, role), right.role_arm(port, role));
        let same = |(a, b): (&Lane, &Lane), (c, d): (&Lane, &Lane)| {
            std::ptr::eq(a, c) && std::ptr::eq(b, d)
        };
        let slot_input = arm(Role::Slot);
        let whole_input = arm(Role::WholeAlias);
        let projected_input = arm(Role::ProjectedAlias);
        let slot = join_lanes(slot_input.0, slot_input.1, path, shared);
        let whole = if same(whole_input, slot_input) {
            slot.clone()
        } else {
            join_lanes(whole_input.0, whole_input.1, path, shared)
        };
        let projected = if same(projected_input, slot_input) {
            slot.clone()
        } else if same(projected_input, whole_input) {
            whole.clone()
        } else {
            join_lanes(projected_input.0, projected_input.1, path, shared)
        };
        let aliases = intern_decision(
            Predicate::Role(port, Role::WholeAlias),
            projected,
            whole,
            shared,
        );
        return intern_decision(Predicate::Role(port, Role::Slot), aliases, slot, shared);
    }
    let facts = GuardFacts::under(path);
    if let Some(yes) = facts.meaning(predicate) {
        return join_lanes(
            left.branch(predicate, yes),
            right.branch(predicate, yes),
            path,
            shared,
        );
    }
    let mut branch = |yes| {
        path.push((predicate, yes));
        let lane = join_lanes(
            left.branch(predicate, yes),
            right.branch(predicate, yes),
            path,
            shared,
        );
        path.pop();
        lane
    };
    let no = branch(false);
    let yes = branch(true);
    if matches!(predicate, Predicate::Equal(..)) && no != yes {
        // A branch can use different names for the same equality under the
        // parent equation. Drop the split if either arm extends to both
        // feasible contexts, rather than comparing the children structurally.
        let mut agrees = |truth| {
            path.push((predicate, truth));
            let equivalent = lane_contains(&no, &yes, path) && lane_contains(&yes, &no, path);
            path.pop();
            equivalent
        };
        let use_no = agrees(true);
        let use_yes = agrees(false);
        match (use_no, use_yes) {
            (true, true) => return no.min(yes),
            (true, false) => return no,
            (false, true) => return yes,
            (false, false) => {}
        }
    }
    intern_decision(predicate, no, yes, shared)
}

fn intern_decision(
    predicate: Predicate,
    no: Lane,
    yes: Lane,
    shared: &mut BTreeSet<Arc<Decision>>,
) -> Lane {
    if no == yes {
        return no;
    }
    let node = Decision { predicate, no, yes };
    if let Some(existing) = shared.get(&node) {
        return Lane::Decision(Arc::clone(existing));
    }
    let node = Arc::new(node);
    shared.insert(Arc::clone(&node));
    Lane::Decision(node)
}

fn lane_contains(upper: &Lane, lower: &Lane, path: &mut Vec<Literal>) -> bool {
    if matches!(lower, Lane::Bottom) || upper == lower {
        return true;
    }
    let Some(predicate) = upper.head().into_iter().chain(lower.head()).min() else {
        return match (upper, lower) {
            (Lane::Returning(upper), Lane::Returning(lower)) => upper.contains(lower),
            _ => false,
        };
    };
    let facts = GuardFacts::under(path);
    if let Some(yes) = facts.meaning(predicate) {
        return lane_contains(
            upper.branch(predicate, yes),
            lower.branch(predicate, yes),
            path,
        );
    }
    [false, true].into_iter().all(|yes| {
        path.push((predicate, yes));
        let contains = lane_contains(
            upper.branch(predicate, yes),
            lower.branch(predicate, yes),
            path,
        );
        path.pop();
        contains
    })
}

/// A connected group shares a single entry presentation. Advance every
/// front at the least predicate and restore it without copying the group.
struct DecisionCursor<'lane> {
    lanes: Vec<&'lane Lane>,
    trail: Vec<(usize, &'lane Lane)>,
}

impl<'lane> DecisionCursor<'lane> {
    fn new(lanes: impl IntoIterator<Item = &'lane Lane>) -> Self {
        Self {
            lanes: lanes.into_iter().collect(),
            trail: Vec::new(),
        }
    }

    fn head(&self) -> Option<Predicate> {
        self.lanes.iter().filter_map(|lane| lane.head()).min()
    }

    fn bottom(&self, required: usize) -> bool {
        self.lanes[..required]
            .iter()
            .any(|lane| matches!(lane, Lane::Bottom))
    }

    fn in_arm<R>(&mut self, test: Predicate, yes: bool, run: impl FnOnce(&mut Self) -> R) -> R {
        let restore = self.trail.len();
        for (index, lane) in self.lanes.iter_mut().enumerate() {
            let current = *lane;
            if current.head() == Some(test) {
                self.trail.push((index, current));
                *lane = current.branch(test, yes);
            }
        }
        let result = run(self);
        for (index, lane) in self.trail.drain(restore..) {
            self.lanes[index] = lane;
        }
        result
    }

    fn walk<E>(
        &mut self,
        required: usize,
        path: &mut Vec<Literal>,
        observe: &mut impl FnMut(Predicate) -> Result<Option<bool>, E>,
        visit: &mut impl FnMut(&[Literal], &[&'lane Lane]) -> Result<(), E>,
    ) -> Result<(), E> {
        if self.bottom(required) {
            return Ok(());
        }
        let Some(test) = self.head() else {
            return visit(path, &self.lanes);
        };
        let observation = observe(test)?;
        let implied = GuardFacts::under(path).meaning(test);
        for yes in [false, true] {
            if observation.is_some_and(|holds| holds != yes)
                || implied.is_some_and(|holds| holds != yes)
            {
                continue;
            }
            path.push((test, yes));
            let result = self.in_arm(test, yes, |arm| arm.walk(required, path, observe, visit));
            path.pop();
            result?;
        }
        Ok(())
    }

    fn can_return(&mut self) -> bool {
        self.walk(
            self.lanes.len(),
            &mut Vec::new(),
            &mut |_| Ok(None),
            &mut |_, _| Err(()),
        )
        .is_err()
    }

    fn compose(
        &mut self,
        path: &mut Vec<Literal>,
        shared: &mut BTreeSet<Arc<Decision>>,
    ) -> Option<Lane> {
        if self.bottom(self.lanes.len()) {
            return Some(Lane::Bottom);
        }
        let Some(test) = self.head() else {
            return Product::compose(self.lanes.iter().filter_map(|lane| lane.product()))
                .map(Lane::Returning);
        };
        if let Some(yes) = GuardFacts::under(path).meaning(test) {
            return self.in_arm(test, yes, |arm| arm.compose(path, shared));
        }
        let mut branch = |yes| {
            path.push((test, yes));
            let lane = self.in_arm(test, yes, |arm| arm.compose(path, shared));
            path.pop();
            lane
        };
        let no = branch(false)?;
        let yes = branch(true)?;
        Some(intern_decision(test, no, yes, shared))
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum FactorKey {
    Port(PortId),
    Slot(usize),
    Support(SupportId),
    Location(OutputPort),
}

#[derive(Default)]
struct FactorRoutes {
    equalities: BTreeSet<PortId>,
    holders: BTreeSet<PortId>,
    reaches: BTreeSet<PortId>,
}

/// No typed theory shares an endpoint across groups, and no post or implicit
/// route observation shares an owner. Within a group use the same guard theory
/// and whole-row comparator as for a flat lane.
fn align_factors(factors: &[&Lane], ports: Option<&[EntryPort]>) -> Vec<Vec<usize>> {
    fn root(parents: &mut [usize], mut index: usize) -> usize {
        while parents[index] != index {
            parents[index] = parents[parents[index]];
            index = parents[index];
        }
        index
    }

    fn connect(parents: &mut [usize], a: usize, b: usize) {
        let a = root(parents, a);
        let b = root(parents, b);
        parents[a.max(b)] = a.min(b);
    }

    let mut parents: Vec<_> = (0..factors.len()).collect();
    let mut owners = BTreeMap::new();
    let mut routes = Vec::new();
    for (index, lane) in factors.iter().enumerate() {
        let own = |key| {
            if let Some(other) = owners.insert(key, index) {
                connect(&mut parents, index, other);
            }
        };
        let visit_port = |port: PortId, own: &mut dyn FnMut(FactorKey)| {
            own(FactorKey::Port(port));
            match ports.and_then(|ports| ports.get(port.0 as usize)) {
                Some(
                    EntryPort::Wrapper(parameter)
                    | EntryPort::Immediate(parameter)
                    | EntryPort::Terminal(parameter),
                ) => {
                    // Slot roles normalise terminal and immediate cell routes.
                    own(FactorKey::Slot(*parameter));
                }
                Some(EntryPort::Edge(holder, _)) => {
                    // Cell equalities and writable-edge tests observe the holder.
                    own(FactorKey::Port(*holder));
                }
                _ => {}
            }
        };
        let mut state = (own, FactorRoutes::default());
        let _: Result<(), std::convert::Infallible> = lane.visit_nodes(
            &mut state,
            |(own, routes), test| {
                test.visit_ports(&mut |port| visit_port(port, own));
                if ports.is_some()
                    && let Predicate::Equal(IdentityKind::Allocation, a, b) = test
                {
                    routes.equalities.extend([a, b]);
                }
                Ok(())
            },
            |(own, routes), _, product| {
                let Some(ports) = ports else {
                    return Ok(());
                };
                for component in product.components() {
                    own(FactorKey::Support(component.support));
                    for post in &component.alternatives {
                        post.visit_entry_ports(true, &mut |port| visit_port(port, own));
                        let mut own_location = |location, routes: &mut FactorRoutes| {
                            if let OutputPort::Cell(CellPort::Edge(ObjectRef::Entry(holder), _))
                            | OutputPort::Family(FamilyPort {
                                receiver: ObjectRef::Entry(holder),
                                ..
                            }) = &location
                            {
                                routes.holders.insert(*holder);
                            }
                            own(FactorKey::Location(location));
                        };
                        for location in post.locations() {
                            own_location(location, routes);
                        }
                        for clause in post.coverage.clauses() {
                            match &clause.destination {
                                OpaqueDestination::Location(location) => {
                                    own_location(location.clone(), routes);
                                }
                                OpaqueDestination::WritableReach(bound) => {
                                    if bound.region != ReachKind::Cell {
                                        routes.reaches.extend(&bound.roots);
                                    }
                                    if bound.region != ReachKind::Referent {
                                        for root in &bound.roots {
                                            if let Some(EntryPort::Edge(holder, _)) =
                                                ports.get(root.0 as usize)
                                            {
                                                routes.holders.insert(*holder);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                Ok(())
            },
        );
        if ports.is_some() {
            routes.push(state.1);
        }
    }

    // Bounded reach observes descendant routes, including when the guard
    // that identifies a holder ancestor is in another factor.
    if let Some(ports) = ports
        && routes.iter().any(|route| !route.reaches.is_empty())
    {
        for (a, left) in routes.iter().enumerate() {
            for (b, right) in routes.iter().enumerate() {
                if a == b {
                    continue;
                }
                let reaches = |roots: &BTreeSet<_>, targets: &BTreeSet<_>| {
                    roots.iter().any(|&root| {
                        targets
                            .iter()
                            .any(|&target| entry_reaches_value(ports, root, target))
                    })
                };
                if reaches(&left.reaches, &right.equalities)
                    || reaches(&left.reaches, &right.holders)
                    || reaches(&left.reaches, &right.reaches)
                    || reaches(&left.equalities, &right.holders)
                    || reaches(&left.equalities, &right.equalities)
                {
                    connect(&mut parents, a, b);
                }
            }
        }
    }

    let mut groups = BTreeMap::<_, Vec<usize>>::new();
    for index in 0..factors.len() {
        groups
            .entry(root(&mut parents, index))
            .or_default()
            .push(index);
    }
    groups.into_values().collect()
}

fn contains_factored(upper: &Lane, lower: &Lane, ports: &[EntryPort]) -> bool {
    if upper == lower || matches!(lower, Lane::Bottom) {
        return true;
    }
    let mut factors = lower.flat_factors();
    let lower_count = factors.len();
    upper.visit_factors(|factor| factors.push(factor));
    let groups = align_factors(&factors, Some(ports));
    let sides = |group: &[usize]| group.partition_point(|&index| index < lower_count);
    let members =
        |indices: &[usize]| DecisionCursor::new(indices.iter().map(|&index| factors[index]));

    // An absent side in a group is the identity product, not bottom. A
    // bottom lower group makes all the other lower posts unreachable.
    if groups.iter().any(|group| match &group[..sides(group)] {
        [] => false,
        [index] => !factors[*index].can_return(),
        indices => !members(indices).can_return(),
    }) {
        return true;
    }
    let compose = |indices: &[usize]| match indices {
        [index] => Some(factors[*index].clone()),
        _ => members(indices).compose(&mut Vec::new(), &mut BTreeSet::new()),
    };
    let mut path = Vec::new();
    groups.iter().all(|group| {
        let (lower, upper) = group.split_at(sides(group));
        compose(upper)
            .zip(compose(lower))
            .is_some_and(|(upper, lower)| lane_contains(&upper, &lower, &mut path))
    })
}

fn permission_covers(lower: &PermissionRequirement, upper: &[PermissionRequirement]) -> bool {
    if upper.is_empty() && lower.prefix.is_none() {
        return false;
    }
    if upper
        .iter()
        .any(|item| item.prefix.is_none() && item.guard.0.is_empty())
    {
        return true;
    }
    let requirements = || std::iter::once(lower).chain(upper);
    let guards: Vec<_> = requirements()
        .map(|requirement| Lane::guarded(requirement.guard.clone(), Product::default()))
        .collect();
    let mut factors = Vec::new();
    let mut clauses = Vec::new();
    for (clause, (guard, requirement)) in guards.iter().zip(requirements()).enumerate() {
        if !requirement.guard.0.is_empty() {
            factors.push(guard);
            clauses.push(clause);
        }
        if let Some(prefix) = &requirement.prefix {
            prefix.visit_factors(|factor| {
                factors.push(factor);
                clauses.push(clause);
            });
        }
    }

    // An upper clause survives a group iff all of its local factors return.
    // A counterexample intersects the survivor sets from feasible lower
    // presentations in separate groups and leaves no upper clause.
    let mut survivors = vec![(1..=upper.len()).collect::<Vec<_>>()];
    for group in align_factors(&factors, None) {
        let lower_count = group.partition_point(|&index| clauses[index] == 0);
        let mut cursor = DecisionCursor::new(group.iter().map(|&index| factors[index]));
        let mut masks: Vec<Vec<usize>> = Vec::new();
        let _: Result<(), std::convert::Infallible> = cursor.walk(
            lower_count,
            &mut Vec::new(),
            &mut |_| Ok(None),
            &mut |_, leaves| {
                let mut failed: Vec<_> = group
                    .iter()
                    .zip(leaves)
                    .filter_map(|(&index, leaf)| {
                        matches!(leaf, Lane::Bottom).then_some(clauses[index])
                    })
                    .collect();
                failed.dedup(); // The factors of each clause are contiguous.
                // More failed candidates are always a stronger counterexample.
                if !masks.iter().any(|mask| sorted_subset(&failed, mask)) {
                    masks.retain(|mask| !sorted_subset(mask, &failed));
                    masks.push(failed);
                }
                Ok(())
            },
        );
        if masks.is_empty() {
            return true; // This group makes the lower permission unreachable.
        }
        let mut next: Vec<Vec<usize>> = Vec::new();
        for live in &survivors {
            for failed in &masks {
                let left: Vec<_> = live
                    .iter()
                    .copied()
                    .filter(|clause| failed.binary_search(clause).is_err())
                    .collect();
                if !next.iter().any(|other| sorted_subset(other, &left)) {
                    next.retain(|other| !sorted_subset(&left, other));
                    next.push(left);
                }
            }
        }
        survivors = next;
    }
    !survivors.iter().any(Vec::is_empty)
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

pub(crate) struct Shape<'a> {
    pub parameters: &'a [PublicCallParameterAccess],
    pub ports: &'a [EntryPort],
    pub support_count: usize,
    pub success_slots: Option<usize>,
    pub error_slot: bool,
}

/// Layout lookup stays with the signature owner. In particular a private
/// nominal's stable identity is not a substitute for its declaration layout.
pub(crate) trait Layout {
    type Type: Ord + Clone;

    fn parameter(&self, index: usize) -> Option<CallEndpoint<Self::Type>>;
    fn result(&self, error: bool, slot: usize) -> Option<CallEndpoint<Self::Type>>;
    fn child(&self, ty: &Self::Type, selector: CallField) -> Option<CallEndpoint<Self::Type>>;
    fn stable(&self, ty: &CanonicalTypeIdentity) -> Option<CallEndpoint<Self::Type>>;
    fn matches_identity(&self, endpoint: &Self::Type, identity: &CanonicalTypeIdentity) -> bool {
        self.stable(identity)
            .is_some_and(|known| &known.ty == endpoint)
    }
    fn children(&self, ty: &Self::Type, visit: &mut dyn FnMut(CallEndpoint<Self::Type>));
}

struct LayoutCheck<'a, L: Layout> {
    layout: &'a L,
    entries: Vec<Option<CallEndpoint<L::Type>>>,
    ports: &'a [EntryPort],
    error: bool,
}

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

    pub(crate) fn contains_transfer(&self, previous: &Self) -> bool {
        if previous.ports != self.ports || previous.support_count != self.support_count {
            return false;
        }
        if !sorted_subset(&previous.may_retain, &self.may_retain) {
            return false;
        }
        if !self.contains_permissions(previous) {
            return false;
        }
        let mut path = Vec::new();
        [
            (&self.success, &previous.success),
            (&self.error, &previous.error),
        ]
        .into_iter()
        .all(|(upper, lower)| {
            if upper.is_conjunction() || lower.is_conjunction() {
                contains_factored(upper, lower, &self.ports)
            } else {
                lane_contains(upper, lower, &mut path)
            }
        })
    }

    fn contains_permissions(&self, previous: &Self) -> bool {
        previous.permissions.iter().all(|requirement| {
            if self.permissions.binary_search(requirement).is_ok() {
                return true;
            }
            let start = self
                .permissions
                .partition_point(|item| item.target < requirement.target);
            let candidates = &self.permissions[start..];
            let count = candidates.partition_point(|item| item.target == requirement.target);
            permission_covers(requirement, &candidates[..count])
        })
    }

    pub(crate) fn lane(&self, error: bool) -> &Lane {
        if error { &self.error } else { &self.success }
    }

    pub(crate) fn is_transfer_bottom(&self) -> bool {
        self.may_retain.is_empty()
            && self
                .permissions
                .iter()
                .all(|requirement| permission_covers(requirement, &[]))
            && !self.success.can_return()
            && !self.error.can_return()
    }

    pub(crate) fn executed_may_retain(&self, parameter: usize) -> bool {
        self.may_retain.binary_search(&parameter).is_ok()
    }

    pub(crate) fn validate(&self, shape: &Shape<'_>) -> Result<(), InfrastructureFailure> {
        if !strictly_sorted(&self.may_retain)
            || self
                .may_retain
                .iter()
                .any(|&param| param >= shape.parameters.len())
        {
            return Err(allocation_error("invalid executed retention set"));
        }
        shape.validate_ports()?;
        if !strictly_sorted(&self.permissions)
            || self.permissions.iter().any(|item| !shape.permission(item))
        {
            return Err(allocation_error("invalid executed permission set"));
        }
        self.visit_permission_prefixes(|factor| {
            shape.validate_flat_lane(factor, None, &mut Vec::new(), &mut |product, _| {
                if product.components().is_empty() {
                    Ok(())
                } else {
                    Err(allocation_error("typed permission prefix contains posts"))
                }
            })
        })?;
        shape.validate_lane(&self.success, shape.success_slots)?;
        shape.validate_lane(&self.error, shape.error_slot.then_some(1))
    }

    fn visit_permission_prefixes(
        &self,
        mut visit: impl FnMut(&Lane) -> Result<(), InfrastructureFailure>,
    ) -> Result<(), InfrastructureFailure> {
        fn walk(
            lane: &Lane,
            seen: &mut BTreeSet<*const ()>,
            visit: &mut impl FnMut(&Lane) -> Result<(), InfrastructureFailure>,
        ) -> Result<(), InfrastructureFailure> {
            match lane {
                Lane::ReachPrefix(prefix) => {
                    if seen.insert(Arc::as_ptr(prefix).cast()) {
                        walk(&prefix.earlier, seen, visit)?;
                        walk(&prefix.next, seen, visit)?;
                    }
                }
                Lane::Conjunction(factors) => {
                    if seen.insert(factors.0.as_ptr().cast()) {
                        for factor in factors.0.iter() {
                            walk(factor, seen, visit)?;
                        }
                    }
                }
                Lane::Decision(decision) => {
                    if seen.insert(Arc::as_ptr(decision).cast()) {
                        visit(lane)?;
                    }
                }
                _ => visit(lane)?,
            }
            Ok(())
        }

        // Each shared prefix is checked once, not once per later write.
        let mut seen = BTreeSet::new();
        for prefix in self
            .permissions
            .iter()
            .filter_map(|item| item.prefix.as_ref())
        {
            walk(prefix, &mut seen, &mut visit)?;
        }
        Ok(())
    }

    pub(crate) fn validate_transition(
        &self,
        next: &Self,
        shape: &Shape<'_>,
    ) -> Result<(), InfrastructureFailure> {
        self.validate(&self.shape(shape.parameters, shape.success_slots, shape.error_slot))?;
        next.validate(&next.shape(shape.parameters, shape.success_slots, shape.error_slot))?;
        if next.contains_transfer(self) {
            Ok(())
        } else {
            Err(allocation_error("typed call postconditions narrowed"))
        }
    }
}

impl TypedCallAllocationFacts {
    pub(crate) fn validate_layout(
        &self,
        shape: &Shape<'_>,
        layout: &impl Layout,
    ) -> Result<(), InfrastructureFailure> {
        self.validate(shape)?;
        let mut check = LayoutCheck {
            layout,
            entries: vec![None; shape.ports.len()],
            ports: shape.ports,
            error: false,
        };
        // Keep declaration failure order: an unavailable provider path can defer validation.
        for index in 0..shape.ports.len() {
            check
                .resolve_entry(index)
                .ok_or_else(|| allocation_error("typed entry port has no declaration endpoint"))?;
        }
        for requirement in &self.permissions {
            let valid = match &requirement.target {
                PermissionTarget::Cell(_) => true,
                PermissionTarget::Referent(port) => check.entry(*port).allocation,
                PermissionTarget::Reach(bound) => check.bound(bound, |endpoint| {
                    bound.region != ReachKind::Referent || endpoint.allocation
                }),
            };
            if !valid {
                return Err(allocation_error(
                    "incompatible typed call permission layout",
                ));
            }
        }
        self.visit_permission_prefixes(|factor| check.lane(factor))?;
        check.lane(&self.success)?;
        check.error = true;
        check.lane(&self.error)
    }
}

impl<L: Layout> LayoutCheck<'_, L> {
    fn path(
        &self,
        mut endpoint: CallEndpoint<L::Type>,
        path: &[CallField],
    ) -> Option<CallEndpoint<L::Type>> {
        for &selector in path {
            endpoint = self.layout.child(&endpoint.ty, selector)?;
        }
        Some(endpoint)
    }

    fn resolve_entry(&mut self, index: usize) -> Option<&CallEndpoint<L::Type>> {
        if self.entries[index].is_none() {
            let layout = self.layout;
            let endpoint = match self.ports[index] {
                EntryPort::Wrapper(parameter)
                | EntryPort::Immediate(parameter)
                | EntryPort::Terminal(parameter) => layout.parameter(parameter)?,
                EntryPort::Value {
                    parameter,
                    ref path,
                } => self.path(layout.parameter(parameter)?, path)?,
                EntryPort::Edge(holder, selector) => {
                    // The shape check requires a Value holder, which may follow this edge.
                    let root = self.resolve_entry(holder.0 as usize)?;
                    root.allocation.then_some(())?;
                    layout.child(&root.ty, selector)?
                }
            };
            self.entries[index] = Some(endpoint);
        }
        self.entries[index].as_ref()
    }

    fn entry(&self, port: PortId) -> &CallEndpoint<L::Type> {
        self.entries[port.0 as usize]
            .as_ref()
            .expect("resolved entry endpoint")
    }

    fn export_endpoint(&self, export: &ExportPort) -> Option<CallEndpoint<L::Type>> {
        let (root, path) = match export {
            ExportPort::Result(path) => (
                self.layout.result(self.error, path.slot),
                path.path.as_slice(),
            ),
            ExportPort::Binding(parameter) | ExportPort::PrivateTerminal(parameter) => {
                (self.layout.parameter(*parameter), &[][..])
            }
            ExportPort::Cell(path) => (self.layout.parameter(path.index), path.path.as_slice()),
        };
        self.path(root?, path)
    }

    fn object(&self, object: &ObjectRef, post: &Post) -> Option<Cow<'_, CallEndpoint<L::Type>>> {
        match object {
            ObjectRef::Entry(port) => Some(Cow::Borrowed(self.entry(*port))),
            ObjectRef::Exact(export) => self.export_endpoint(export).map(Cow::Owned),
            ObjectRef::Family(_, identity) | ObjectRef::RoutedFamily(_, identity) => {
                post.retained
                    .binary_search_by(|(key, _)| key.cmp(object))
                    .ok()?;
                self.layout.stable(identity).map(Cow::Owned)
            }
        }
    }

    fn cell(&self, cell: &CellPort, post: &Post) -> Option<Cow<'_, CallEndpoint<L::Type>>> {
        match cell {
            CellPort::Slot(wrapper) => self.object(wrapper, post),
            CellPort::Terminal(port) => Some(Cow::Borrowed(self.entry(*port))),
            CellPort::Edge(holder, selector) => self.field(holder, *selector, post).map(Cow::Owned),
        }
    }

    fn field(
        &self,
        holder: &ObjectRef,
        selector: CallField,
        post: &Post,
    ) -> Option<CallEndpoint<L::Type>> {
        let holder = self.object(holder, post)?;
        holder.allocation.then_some(())?;
        self.layout.child(&holder.ty, selector)
    }

    fn bound(
        &self,
        bound: &ReachBound,
        mut endpoint: impl FnMut(&CallEndpoint<L::Type>) -> bool,
    ) -> bool {
        let mut remaining = BTreeSet::new();
        for ty in &bound.types {
            let Some(resolved) = self.layout.stable(ty).filter(&mut endpoint) else {
                return false;
            };
            remaining.insert(resolved.ty);
        }
        let pending = bound
            .roots
            .iter()
            .filter_map(|port| {
                let root = self.entry(*port);
                (bound.region != ReachKind::Referent || root.allocation).then(|| root.ty.clone())
            })
            .collect();
        self.reaches_types(pending, remaining, bound.region != ReachKind::Cell)
    }

    fn reaches_types(
        &self,
        mut pending: Vec<L::Type>,
        mut remaining: BTreeSet<L::Type>,
        descend: bool,
    ) -> bool {
        let mut visited = BTreeSet::new();
        while let Some(ty) = pending.pop() {
            remaining.remove(&ty);
            if remaining.is_empty() {
                return true;
            }
            if descend && visited.insert(ty.clone()) {
                self.layout
                    .children(&ty, &mut |child| pending.push(child.ty));
            }
        }
        false
    }

    fn opaque_bound(
        &self,
        bound: &ReachBound,
        endpoint: impl FnMut(&CallEndpoint<L::Type>) -> bool,
    ) -> bool {
        (bound.region != ReachKind::Referent
            || bound.roots.iter().all(|port| self.entry(*port).allocation))
            && self.bound(bound, endpoint)
    }

    fn opaque_values(&self, sources: &[OpaqueSource], target: &CallEndpoint<L::Type>) -> bool {
        let mut reachable = None;
        let mut relevant = |source: &CallEndpoint<L::Type>| {
            source.ty == target.ty
                || reachable
                    .get_or_insert_with(|| {
                        let mut visited = BTreeSet::new();
                        let mut pending = Vec::new();
                        self.layout
                            .children(&target.ty, &mut |child| pending.push(child.ty));
                        while let Some(ty) = pending.pop() {
                            if !visited.contains(&ty) {
                                self.layout
                                    .children(&ty, &mut |child| pending.push(child.ty));
                                visited.insert(ty);
                            }
                        }
                        visited
                    })
                    .contains(&source.ty)
        };
        sources.iter().all(|source| match source {
            OpaqueSource::Value(port) => relevant(self.entry(*port)),
            OpaqueSource::Reach(bound) => self.opaque_bound(bound, &mut relevant),
        })
    }

    fn opaque_clause(&self, clause: &OpaqueClause, post: &Post) -> bool {
        let sources = &clause.sources;
        if !self.dependencies(&sources.loans, post)
            || !sources.dependencies.iter().all(|source| match source {
                OpaqueSource::Value(_) => true,
                OpaqueSource::Reach(bound) => self.opaque_bound(bound, |_| true),
            })
        {
            return false;
        }
        match &clause.destination {
            OpaqueDestination::Location(location) => {
                let target = match location {
                    OutputPort::Binding(wrapper) => self.object(wrapper, post),
                    OutputPort::Cell(cell) => self.cell(cell, post),
                    OutputPort::Family(family) => self
                        .field(&family.receiver, family.selector, post)
                        .map(Cow::Owned),
                    OutputPort::Result(slot) => {
                        self.layout.result(self.error, *slot).map(Cow::Owned)
                    }
                };
                target.is_some_and(|target| {
                    (sources.links.is_empty()
                        || matches!(location, OutputPort::Binding(_))
                            && sources
                                .links
                                .iter()
                                .all(|port| self.entry(*port).ty == target.ty))
                        && self.opaque_values(&sources.values, &target)
                })
            }
            OpaqueDestination::WritableReach(bound) => {
                self.opaque_bound(bound, |target| self.opaque_values(&sources.values, target))
                    && sources
                        .links
                        .iter()
                        .all(|source| self.opaque_reach_can_link(bound, &self.entry(*source).ty))
            }
        }
    }

    fn opaque_reach_can_link(&self, bound: &ReachBound, ty: &L::Type) -> bool {
        bound.region == ReachKind::EntryStructure
            && bound
                .types
                .iter()
                .any(|identity| self.layout.matches_identity(ty, identity))
            && bound.roots.iter().any(|root| {
                let binding = match &self.ports[root.0 as usize] {
                    EntryPort::Wrapper(_) | EntryPort::Immediate(_) => true,
                    EntryPort::Value { path, .. } => path.is_empty(),
                    EntryPort::Terminal(_) | EntryPort::Edge(..) => false,
                };
                binding && &self.entry(*root).ty == ty
            })
    }

    fn dependencies(&self, dependencies: &[ReceiverDependency], post: &Post) -> bool {
        dependencies.iter().all(|dependency| match dependency {
            ReceiverDependency::Known(receivers) => receivers.iter().all(|receiver| {
                self.object(receiver, post)
                    .is_some_and(|endpoint| endpoint.allocation)
            }),
            ReceiverDependency::Unresolved(bound) => self.bound(bound, |ty| ty.allocation),
        })
    }

    fn value(&self, value: &ValueRef, target: &CallEndpoint<L::Type>, post: &Post) -> bool {
        let source = match &value.source {
            ValueSource::Allocation(reference) => {
                target.allocation
                    && self
                        .object(reference, post)
                        .is_some_and(|source| source.ty == target.ty)
            }
            ValueSource::Scalar(source) => {
                !target.allocation
                    && match source {
                        ScalarSource::Independent => true,
                        ScalarSource::EntryValue(port) => self.entry(*port).ty == target.ty,
                        ScalarSource::Unresolved(ScalarSourceBound::Values(ports)) => {
                            ports.iter().all(|port| self.entry(*port).ty == target.ty)
                        }
                        ScalarSource::Unresolved(ScalarSourceBound::Reach(bound)) => {
                            self.bound(bound, |source| source.ty == target.ty)
                        }
                    }
            }
        };
        source && self.dependencies(&value.dependencies, post)
    }

    fn validate_retained(&self, post: &Post) -> Result<(), InfrastructureFailure> {
        for (object, witness) in &post.retained {
            let valid = match object {
                ObjectRef::Exact(export) => self.export_endpoint(export).is_some_and(|endpoint| {
                    (object.retained_kind() == Some(StorageKind::Wrapper) || endpoint.allocation)
                        && witness.as_ref().is_some_and(|stable| {
                            self.layout.matches_identity(&endpoint.ty, stable)
                        })
                }),
                ObjectRef::Family(kind, identity) => self
                    .layout
                    .stable(identity)
                    .is_some_and(|endpoint| *kind == StorageKind::Wrapper || endpoint.allocation),
                ObjectRef::RoutedFamily(anchor, identity) => {
                    let endpoint = self.export_endpoint(anchor);
                    let family = self.layout.stable(identity).filter(|ty| ty.allocation);
                    endpoint.zip(family).is_some_and(|(endpoint, family)| {
                        // Only an elided suffix can change the type below the anchor.
                        let descend = match anchor {
                            ExportPort::Result(path) => {
                                path.path.last().is_some_and(|key| key.is_collapsed())
                            }
                            ExportPort::Cell(path) => {
                                path.path.last().is_some_and(|key| key.is_collapsed())
                            }
                            ExportPort::Binding(_) | ExportPort::PrivateTerminal(_) => true,
                        };
                        endpoint.allocation
                            && (endpoint.ty == family.ty
                                || descend
                                    && self.reaches_types(
                                        vec![endpoint.ty],
                                        BTreeSet::from([family.ty]),
                                        true,
                                    ))
                    })
                }
                ObjectRef::Entry(_) => false,
            };
            if !valid {
                let stable = match object {
                    ObjectRef::Family(_, stable) | ObjectRef::RoutedFamily(_, stable) => stable,
                    _ => witness.as_ref().expect("validated retained type witness"),
                };
                let lane = if self.error { "error" } else { "success" };
                return Err(allocation_error(format!(
                    "incompatible typed call layout: retained {object:?} as {stable:?} in {lane} lane"
                )));
            }
        }
        Ok(())
    }

    fn post(&self, post: &Post) -> Result<(), InfrastructureFailure> {
        let require = |condition, category| {
            if condition {
                Ok(())
            } else {
                let lane = if self.error { "error" } else { "success" };
                Err(allocation_error(format!(
                    "incompatible typed call layout: {category} in {lane} lane"
                )))
            }
        };
        self.validate_retained(post)?;
        require(
            post.bindings.iter().all(|(wrapper, edit)| {
                let Some(target) = self.object(wrapper, post) else {
                    return false;
                };
                let (source, route) = match edit {
                    BindingPost::OwnSlot => return true,
                    BindingPost::Link(wrapper, route) => (self.object(wrapper, post), route),
                    BindingPost::Projected(cell, route) => (self.cell(cell, post), route),
                };
                source.is_some_and(|source| source.ty == target.ty)
                    && self.dependencies(&route.dependencies, post)
            }),
            "binding",
        )?;
        for (target, edit) in &post.cells {
            let lane = if self.error { "error" } else { "success" };
            let endpoint = self.cell(target, post).ok_or_else(|| {
                allocation_error(format!(
                    "incompatible typed call layout: cell {target:?} in {lane} lane"
                ))
            })?;
            let (CellPost::Replace(values) | CellPost::WeakJoin(values)) = edit;
            for value in values.iter().flatten() {
                if !self.value(value, &endpoint, post) {
                    return Err(allocation_error(format!(
                        "incompatible typed call layout: cell {target:?} has payload {value:?} in {lane} lane"
                    )));
                }
            }
        }
        require(
            post.families.iter().all(|(family, edit)| {
                self.field(&family.receiver, family.selector, post)
                    .is_some_and(|target| {
                        let (FamilyPost::Extend(members) | FamilyPost::ReplaceAll(members)) = edit;
                        members
                            .iter()
                            .all(|(member, _)| self.value(member, &target, post))
                    })
            }),
            "family member",
        )?;
        require(
            post.results.iter().all(|(slot, value)| {
                self.layout
                    .result(self.error, *slot)
                    .is_some_and(|target| self.value(value, &target, post))
            }),
            "result payload",
        )?;
        require(
            post.coverage
                .clauses()
                .iter()
                .all(|clause| self.opaque_clause(clause, post)),
            "opaque destination or source certificate",
        )
    }

    fn lane(&self, lane: &Lane) -> Result<(), InfrastructureFailure> {
        lane.visit_nodes(
            &mut (),
            |_, predicate| {
                if let Predicate::Equal(kind, left, right) = predicate {
                    let left = self.entry(left);
                    let right = self.entry(right);
                    if left.ty != right.ty || kind == IdentityKind::Allocation && !left.allocation {
                        return Err(allocation_error("incompatible endpoints in typed guard"));
                    }
                }
                Ok(())
            },
            |_, _, product| {
                product
                    .components()
                    .iter()
                    .flat_map(|component| &component.alternatives)
                    .try_for_each(|post| self.post(post))
            },
        )
    }
}

impl Shape<'_> {
    fn port(&self, id: PortId) -> Option<&EntryPort> {
        self.ports.get(id.0 as usize)
    }

    fn validate_ports(&self) -> Result<(), InfrastructureFailure> {
        let mut seen = BTreeSet::new();
        for port in self.ports {
            let valid = match port {
                EntryPort::Wrapper(param)
                | EntryPort::Immediate(param)
                | EntryPort::Terminal(param)
                | EntryPort::Value {
                    parameter: param, ..
                } => *param < self.parameters.len(),
                EntryPort::Edge(holder, _) => {
                    matches!(self.port(*holder), Some(EntryPort::Value { .. }))
                }
            };
            if !valid || !seen.insert(port) {
                return Err(allocation_error("invalid or duplicate typed entry port"));
            }
        }
        Ok(())
    }

    fn identity(&self, port: PortId, kind: IdentityKind) -> bool {
        match kind {
            IdentityKind::Wrapper => matches!(
                self.port(port),
                Some(EntryPort::Wrapper(_) | EntryPort::Immediate(_))
            ),
            IdentityKind::Cell => matches!(
                self.port(port),
                Some(EntryPort::Immediate(_) | EntryPort::Terminal(_) | EntryPort::Edge(..))
            ),
            IdentityKind::Allocation => self.entry_value(port),
        }
    }

    fn guard_predicate(&self, predicate: Predicate) -> bool {
        match predicate {
            Predicate::Role(port, _) => matches!(self.port(port), Some(EntryPort::Wrapper(_))),
            Predicate::Equal(kind, left, right) => {
                left < right && self.identity(left, kind) && self.identity(right, kind)
            }
            Predicate::Writable(port) => self.port(port).is_some(),
            Predicate::DerivedFrom(left, right) => {
                self.port(left).is_some() && self.port(right).is_some()
            }
        }
    }

    fn permission(&self, requirement: &PermissionRequirement) -> bool {
        let cell = |port| {
            matches!(
                self.port(port),
                Some(EntryPort::Terminal(_) | EntryPort::Edge(..))
            )
        };
        let target = &requirement.target;
        let valid = match target {
            PermissionTarget::Cell(port) => cell(*port),
            PermissionTarget::Referent(port) => self.entry_value(*port),
            PermissionTarget::Reach(bound) => {
                !bound.roots.is_empty()
                    && !bound.types.is_empty()
                    && strictly_sorted(&bound.roots)
                    && strictly_sorted(&bound.types)
                    && bound.roots.iter().all(|&port| match bound.region {
                        ReachKind::Cell => cell(port),
                        ReachKind::Referent => self.entry_value(port),
                        ReachKind::EntryStructure => cell(port) || self.entry_value(port),
                    })
            }
        };
        valid
            && target.roots().iter().all(|port| {
                self.parameters[port.parameter(self.ports)] == PublicCallParameterAccess::Mutable
            })
            && requirement
                .guard
                .0
                .iter()
                .all(|&(predicate, _)| self.guard_predicate(predicate))
    }

    fn validate_lane(
        &self,
        lane: &Lane,
        slots: Option<usize>,
    ) -> Result<(), InfrastructureFailure> {
        if matches!(lane, Lane::Bottom) {
            return Ok(());
        }
        let undeclared = || allocation_error("undeclared typed call outcome can return");
        let missing = || allocation_error("typed outcome is missing result descriptors");
        if !lane.is_conjunction() {
            let slots = slots.ok_or_else(undeclared)?;
            return self.validate_flat_lane(lane, None, &mut Vec::new(), &mut |product, facts| {
                let count =
                    self.validate_product(product.components().iter(), slots, facts, false)?;
                if count == slots {
                    Ok(())
                } else {
                    Err(missing())
                }
            });
        }

        let factors = lane.flat_factors();
        let mut path = Vec::new();
        let unguarded = GuardFacts::default();
        for factor in &factors {
            // Local syntax and references stay valid even if another factor
            // makes their simultaneous row unreachable.
            self.validate_flat_lane(factor, None, &mut path, &mut |product, _| {
                for component in product.components() {
                    if component.support.0 as usize >= self.support_count {
                        return Err(allocation_error("invalid typed support component"));
                    }
                    for post in &component.alternatives {
                        self.validate_post(post, slots.unwrap_or(0), &unguarded)?;
                    }
                }
                Ok(())
            })?;
        }
        let groups = align_factors(&factors, Some(self.ports));
        let cursor =
            |group: &[usize]| DecisionCursor::new(group.iter().map(|&index| factors[index]));
        if groups.iter().any(|group| match group.as_slice() {
            [index] => !factors[*index].can_return(),
            _ => !cursor(group).can_return(),
        }) {
            return Ok(());
        }
        let slots = slots.ok_or_else(undeclared)?;
        let mut total = 0;
        for group in groups {
            let mut expected = None;
            let check_supports = group.len() > 1;
            // Result slots are incidence keys and thus belong to at most one
            // group. Independent paths cross-combine, so each group must
            // contribute a constant number of distinct in-range slots.
            let mut cursor = cursor(&group);
            cursor.walk(
                cursor.lanes.len(),
                &mut path,
                &mut |_| Ok(None),
                &mut |path, leaves| {
                    let components = leaves
                        .iter()
                        .filter_map(|lane| lane.product())
                        .flat_map(Product::components);
                    let count = self.validate_product(
                        components,
                        slots,
                        &GuardFacts::under(path),
                        check_supports,
                    )?;
                    if expected.replace(count).is_some_and(|prior| prior != count) {
                        return Err(missing());
                    }
                    Ok(())
                },
            )?;
            total += expected.unwrap_or(0);
        }
        if total == slots {
            Ok(())
        } else {
            Err(missing())
        }
    }

    fn validate_flat_lane(
        &self,
        lane: &Lane,
        earlier: Option<Predicate>,
        path: &mut Vec<Literal>,
        check: &mut impl FnMut(&Product, &GuardFacts) -> Result<(), InfrastructureFailure>,
    ) -> Result<(), InfrastructureFailure> {
        match lane {
            Lane::Bottom => Ok(()),
            Lane::Returning(product) => {
                let mut facts = GuardFacts::default();
                for &literal in path.iter() {
                    if !facts.assume(literal) {
                        return Err(allocation_error(
                            "returning typed product under a contradictory guard",
                        ));
                    }
                }
                check(product, &facts)
            }
            Lane::Decision(test) => {
                let predicate = test.predicate;
                if !self.guard_predicate(predicate)
                    || earlier.is_some_and(|earlier| earlier >= predicate)
                    || test.no == test.yes
                {
                    return Err(allocation_error("invalid typed guard decision"));
                }
                for (arm, yes) in [(&test.no, false), (&test.yes, true)] {
                    path.push((predicate, yes));
                    self.validate_flat_lane(arm, Some(predicate), path, check)?;
                    path.pop();
                }
                Ok(())
            }
            Lane::Conjunction(_) | Lane::ReachPrefix(_) => {
                unreachable!("validate_flat_lane only visits local factors")
            }
        }
    }

    fn validate_product<'a>(
        &self,
        components: impl Iterator<Item = &'a Component>,
        slots: usize,
        facts: &GuardFacts,
        check_supports: bool,
    ) -> Result<usize, InfrastructureFailure> {
        let mut results = BTreeSet::new();
        let mut supports = BTreeSet::new();
        let mut owners = BTreeMap::new();
        let equivalents = self.cell_equivalences(facts);
        let mut reaches: Vec<(SupportId, &ReachBound)> = Vec::new();
        for component in components {
            if component.support.0 as usize >= self.support_count
                || check_supports && !supports.insert(component.support)
                || component.alternatives.is_empty()
                || !strictly_sorted(&component.alternatives)
            {
                return Err(allocation_error("invalid typed support component"));
            }
            let result_slots: BTreeSet<_> = component.alternatives[0].result_slots().collect();
            for post in &component.alternatives {
                self.validate_post(post, slots, facts)?;
                let mut locations = BTreeSet::new();
                for location in post.locations() {
                    let location = Self::canonical_location(location, facts, &equivalents);
                    if !locations.insert(location.clone())
                        || owners
                            .insert(location, component.support)
                            .is_some_and(|owner| owner != component.support)
                    {
                        return Err(allocation_error(
                            "simultaneous typed posts update the same location",
                        ));
                    }
                }
                for clause in post.coverage.clauses() {
                    let bound = match &clause.destination {
                        OpaqueDestination::Location(location) => {
                            let location =
                                Self::canonical_location(location.clone(), facts, &equivalents);
                            if owners
                                .insert(location, component.support)
                                .is_some_and(|owner| owner != component.support)
                            {
                                return Err(allocation_error(
                                    "typed uncertainty crosses support ownership",
                                ));
                            }
                            continue;
                        }
                        OpaqueDestination::WritableReach(bound) => bound,
                    };
                    for &root in &bound.roots {
                        if let Some(location) =
                            self.reach_root_location(root, bound.region, facts, &equivalents)
                            && owners
                                .insert(location, component.support)
                                .is_some_and(|owner| owner != component.support)
                        {
                            return Err(allocation_error("typed reach crosses support ownership"));
                        }
                    }
                    if reaches.iter().any(|&(support, earlier)| {
                        support != component.support
                            && earlier
                                .types
                                .iter()
                                .any(|ty| bound.types.binary_search(ty).is_ok())
                            && earlier.roots.iter().any(|&left| {
                                bound.roots.iter().any(|&right| {
                                    self.reach_roots_overlap(
                                        left,
                                        earlier.region,
                                        right,
                                        bound.region,
                                        facts,
                                        &equivalents,
                                    )
                                })
                            })
                    }) {
                        return Err(allocation_error("typed reaches cross support ownership"));
                    }
                    reaches.push((component.support, bound));
                }
                if post.result_slots().collect::<BTreeSet<_>>() != result_slots {
                    return Err(allocation_error(
                        "typed component alternatives disagree on result slots",
                    ));
                }
            }
            for slot in result_slots {
                if !results.insert(slot) {
                    return Err(allocation_error(
                        "typed result appears in more than one component",
                    ));
                }
            }
        }
        for (support, reach) in reaches {
            if owners.iter().any(|(location, &owner)| {
                owner != support
                    && reach.roots.iter().any(|&root| {
                        self.reach_covers_location(root, reach.region, location, facts)
                    })
            }) {
                return Err(allocation_error("typed reach crosses support ownership"));
            }
        }
        Ok(results.len())
    }

    fn reach_root_location(
        &self,
        root: PortId,
        region: ReachKind,
        facts: &GuardFacts,
        equivalents: &BTreeMap<CellPort, CellPort>,
    ) -> Option<OutputPort> {
        let location = match (region, self.port(root)?) {
            (ReachKind::Cell | ReachKind::EntryStructure, EntryPort::Terminal(_)) => {
                OutputPort::Cell(CellPort::Terminal(root))
            }
            (ReachKind::Cell | ReachKind::EntryStructure, EntryPort::Edge(holder, selector)) => {
                let receiver = ObjectRef::Entry(*holder);
                if selector.is_collapsed() {
                    OutputPort::Family(FamilyPort {
                        receiver,
                        selector: *selector,
                    })
                } else {
                    OutputPort::Cell(CellPort::Edge(receiver, *selector))
                }
            }
            (ReachKind::EntryStructure, EntryPort::Wrapper(_) | EntryPort::Immediate(_)) => {
                OutputPort::Binding(ObjectRef::Entry(root))
            }
            (ReachKind::Cell, EntryPort::Wrapper(_) | EntryPort::Immediate(_)) => {
                OutputPort::Cell(CellPort::Slot(self.own_slot(root, facts)?))
            }
            _ => return None,
        };
        Some(Self::canonical_location(location, facts, equivalents))
    }

    fn reach_covers_location(
        &self,
        root: PortId,
        region: ReachKind,
        location: &OutputPort,
        facts: &GuardFacts,
    ) -> bool {
        if region == ReachKind::Cell {
            return false; // The exact root location is already in the owner map.
        }
        let holder = match location {
            OutputPort::Cell(CellPort::Edge(ObjectRef::Entry(holder), _))
            | OutputPort::Family(FamilyPort {
                receiver: ObjectRef::Entry(holder),
                ..
            }) => *holder,
            _ => return false,
        };
        self.reaches_value(root, holder, facts)
    }

    fn reaches_value(&self, root: PortId, value: PortId, facts: &GuardFacts) -> bool {
        let directly_reaches = |value| entry_reaches_value(self.ports, root, value);
        if directly_reaches(value) {
            return true;
        }
        let is_below = |ancestor, descendant| {
            matches!(self.port(ancestor), Some(EntryPort::Value { .. }))
                && entry_reaches_value(self.ports, ancestor, descendant)
        };
        // Walk backwards from the accessed holder. Equality of any ancestor
        // makes all descendants behind its selectors reachable from either name.
        let mut visited = BTreeSet::new();
        let mut pending = Vec::new();
        let mut follow_equal_ancestors = |value, pending: &mut Vec<_>| {
            for (&(kind, child), &parent) in &facts.parents {
                if kind != IdentityKind::Allocation {
                    continue;
                }
                if is_below(child, value) && visited.insert(parent) {
                    pending.push(parent);
                }
                if is_below(parent, value) && visited.insert(child) {
                    pending.push(child);
                }
            }
        };
        follow_equal_ancestors(value, &mut pending);
        while let Some(value) = pending.pop() {
            if directly_reaches(value) {
                return true;
            }
            follow_equal_ancestors(value, &mut pending);
        }
        false
    }

    fn reach_roots_overlap(
        &self,
        left: PortId,
        left_region: ReachKind,
        right: PortId,
        right_region: ReachKind,
        facts: &GuardFacts,
        equivalents: &BTreeMap<CellPort, CellPort>,
    ) -> bool {
        let left_location = self.reach_root_location(left, left_region, facts, equivalents);
        let right_location = self.reach_root_location(right, right_region, facts, equivalents);
        if left_location.is_some() && left_location == right_location
            || left_location.as_ref().is_some_and(|location| {
                self.reach_covers_location(right, right_region, location, facts)
            })
            || right_location.as_ref().is_some_and(|location| {
                self.reach_covers_location(left, left_region, location, facts)
            })
        {
            return true;
        }
        match (self.port(left), self.port(right)) {
            (Some(EntryPort::Value { .. }), Some(EntryPort::Value { .. })) => {
                left_region != ReachKind::Cell
                    && right_region != ReachKind::Cell
                    && (self.reaches_value(left, right, facts)
                        || self.reaches_value(right, left, facts))
            }
            _ => left == right && left_region == right_region,
        }
    }

    fn own_slot(&self, port: PortId, facts: &GuardFacts) -> Option<ObjectRef> {
        let wrapper = match self.port(port)? {
            EntryPort::Wrapper(_) => port,
            EntryPort::Immediate(parameter) | EntryPort::Terminal(parameter) => {
                let wrapper = self
                    .ports
                    .iter()
                    .position(|port| port == &EntryPort::Wrapper(*parameter))?;
                PortId(wrapper as u32)
            }
            _ => return None,
        };
        (facts.meaning(Predicate::Role(wrapper, Role::Slot)) == Some(true))
            .then_some(ObjectRef::Entry(wrapper))
    }

    fn entry_value(&self, port: PortId) -> bool {
        matches!(self.port(port), Some(EntryPort::Value { .. }))
    }

    fn canonical_object(reference: ObjectRef, kind: IdentityKind, facts: &GuardFacts) -> ObjectRef {
        match reference {
            ObjectRef::Entry(port) => ObjectRef::Entry(facts.representative(kind, port)),
            retained => retained,
        }
    }

    fn canonical_cell(cell: CellPort, facts: &GuardFacts) -> CellPort {
        match cell {
            CellPort::Slot(wrapper) => CellPort::Slot(Self::canonical_object(
                wrapper,
                IdentityKind::Wrapper,
                facts,
            )),
            CellPort::Edge(holder, field) => CellPort::Edge(
                Self::canonical_object(holder, IdentityKind::Allocation, facts),
                field,
            ),
            terminal => terminal,
        }
    }

    fn cell_equivalences(&self, facts: &GuardFacts) -> BTreeMap<CellPort, CellPort> {
        let mut equivalents = BTreeMap::new();
        let at_entry = |id| {
            let cell = match self.port(id)? {
                EntryPort::Terminal(_) => self
                    .own_slot(id, facts)
                    .map_or(CellPort::Terminal(id), CellPort::Slot),
                EntryPort::Edge(holder, selector) if !selector.is_collapsed() => {
                    CellPort::Edge(ObjectRef::Entry(*holder), *selector)
                }
                EntryPort::Immediate(_) => CellPort::Slot(self.own_slot(id, facts)?),
                _ => return None,
            };
            Some(Self::canonical_cell(cell, facts))
        };
        if !facts.roles.is_empty() {
            for (index, port) in self.ports.iter().enumerate() {
                if matches!(port, EntryPort::Terminal(_)) {
                    let id = PortId(index as u32);
                    if let Some(slot @ CellPort::Slot(_)) = at_entry(id) {
                        equivalents.insert(CellPort::Terminal(id), slot);
                    }
                }
            }
        }
        let mut classes = BTreeMap::new();
        for &(kind, port) in facts.parents.keys() {
            if kind != IdentityKind::Cell {
                continue;
            }
            let Some(cell) = at_entry(port) else { continue };
            let class = facts.representative(kind, port);
            let first = classes
                .entry(class)
                .or_insert_with(|| at_entry(class).unwrap_or_else(|| cell.clone()));
            let a = cell_representative(&equivalents, first.clone());
            let b = cell_representative(&equivalents, cell);
            if a < b {
                equivalents.insert(b, a);
            } else if b < a {
                equivalents.insert(a, b);
            }
        }
        equivalents
    }

    fn canonical_location(
        location: OutputPort,
        facts: &GuardFacts,
        equivalents: &BTreeMap<CellPort, CellPort>,
    ) -> OutputPort {
        match location {
            OutputPort::Binding(wrapper) => OutputPort::Binding(Self::canonical_object(
                wrapper,
                IdentityKind::Wrapper,
                facts,
            )),
            OutputPort::Family(mut family) => {
                family.receiver =
                    Self::canonical_object(family.receiver, IdentityKind::Allocation, facts);
                OutputPort::Family(family)
            }
            OutputPort::Cell(cell) => OutputPort::Cell(cell_representative(
                equivalents,
                Self::canonical_cell(cell, facts),
            )),
            result => result,
        }
    }

    fn writable(&self, port: PortId) -> bool {
        let param = match self.port(port) {
            Some(EntryPort::Edge(holder, _)) => return self.writable(*holder),
            Some(
                EntryPort::Wrapper(param)
                | EntryPort::Immediate(param)
                | EntryPort::Terminal(param)
                | EntryPort::Value {
                    parameter: param, ..
                },
            ) => *param,
            None => return false,
        };
        self.parameters.get(param) == Some(&PublicCallParameterAccess::Mutable)
    }

    fn validate_retained_objects(&self, post: &Post, slots: usize) -> bool {
        if !strictly_sorted(post.retained.iter().map(|(reference, _)| reference)) {
            return false;
        }
        post.retained.iter().all(|(reference, witness)| {
            if witness.is_some() != matches!(reference, ObjectRef::Exact(_)) {
                return false;
            }
            match reference {
                ObjectRef::Exact(ExportPort::Result(path)) => {
                    path.slot < slots && path.path.iter().all(|selector| !selector.is_collapsed())
                }
                ObjectRef::Exact(
                    ExportPort::Binding(param) | ExportPort::PrivateTerminal(param),
                ) => *param < self.parameters.len(),
                ObjectRef::Exact(ExportPort::Cell(path)) => {
                    path.index < self.parameters.len()
                        && path.path.iter().all(|selector| !selector.is_collapsed())
                }
                ObjectRef::Family(..) => true,
                ObjectRef::RoutedFamily(anchor, _) => {
                    let finite = |path: &[CallField]| {
                        path.iter()
                            .take(path.len().saturating_sub(1))
                            .all(|selector| !selector.is_collapsed())
                    };
                    match anchor {
                        ExportPort::Result(path) => path.slot < slots && finite(&path.path),
                        ExportPort::Binding(param) | ExportPort::PrivateTerminal(param) => {
                            *param < self.parameters.len()
                        }
                        ExportPort::Cell(path) => {
                            path.index < self.parameters.len() && finite(&path.path)
                        }
                    }
                }
                ObjectRef::Entry(_) => false,
            }
        })
    }

    fn validate_post(
        &self,
        post: &Post,
        slots: usize,
        facts: &GuardFacts,
    ) -> Result<(), InfrastructureFailure> {
        let writable_port =
            |port| self.writable(port) && facts.meaning(Predicate::Writable(port)) != Some(false);
        let entry_slot = |wrapper: &ObjectRef| match wrapper {
            ObjectRef::Entry(port) if matches!(self.port(*port), Some(EntryPort::Wrapper(_))) => {
                facts.meaning(Predicate::Role(*port, Role::Slot)) != Some(false)
                    || post
                        .bindings
                        .binary_search_by(|(target, _)| target.cmp(wrapper))
                        .is_ok_and(|index| matches!(post.bindings[index].1, BindingPost::OwnSlot))
            }
            _ => true,
        };
        let object = |reference: &ObjectRef, kind| match reference {
            ObjectRef::Entry(port) => self.identity(
                *port,
                match kind {
                    StorageKind::Wrapper => IdentityKind::Wrapper,
                    StorageKind::Allocation => IdentityKind::Allocation,
                },
            ),
            ObjectRef::Exact(_) | ObjectRef::Family(..) | ObjectRef::RoutedFamily(..) => {
                reference.retained_kind() == Some(kind)
                    && post
                        .retained
                        .binary_search_by(|(key, _)| key.cmp(reference))
                        .is_ok()
            }
        };
        let singleton = |reference: &ObjectRef| !reference.is_family();
        let writable = |reference: &ObjectRef| match reference {
            ObjectRef::Entry(port) => writable_port(*port),
            _ => true,
        };
        let cell = |cell: &CellPort, write: bool| match cell {
            CellPort::Slot(wrapper) => {
                object(wrapper, StorageKind::Wrapper)
                    && entry_slot(wrapper)
                    && (!write || writable(wrapper))
            }
            CellPort::Terminal(port) => {
                matches!(self.port(*port), Some(EntryPort::Terminal(_)))
                    && (!write || writable_port(*port))
            }
            CellPort::Edge(holder, field) => {
                !field.is_collapsed()
                    && object(holder, StorageKind::Allocation)
                    && (!write
                        || writable(holder)
                            && match holder {
                                ObjectRef::Entry(port) => {
                                    !facts.access.iter().any(|(&predicate, &holds)| {
                                        matches!(predicate, Predicate::Writable(edge) if !holds
                                && self.port(edge) == Some(&EntryPort::Edge(*port, *field)))
                                    })
                                }
                                _ => true,
                            })
            }
        };
        let family = |port: &FamilyPort| {
            port.selector.is_collapsed()
                && object(&port.receiver, StorageKind::Allocation)
                && writable(&port.receiver)
        };
        let access = |access: &PathAccess| match &access.derived_from {
            None => true,
            Some(Derivation::Entry(port)) => self.port(*port).is_some(),
            Some(Derivation::Retained(reference)) => {
                matches!(reference, ObjectRef::Exact(_)) && object(reference, StorageKind::Wrapper)
            }
        };
        let reach = |bound: &ReachBound, write: bool| {
            !bound.types.is_empty()
                && strictly_sorted(&bound.types)
                && !bound.roots.is_empty()
                && strictly_sorted(&bound.roots)
                && bound
                    .roots
                    .iter()
                    .all(|&port| self.port(port).is_some() && (!write || writable_port(port)))
        };
        let dependencies = |dependencies: &[ReceiverDependency]| {
            strictly_sorted(dependencies)
                && dependencies.iter().all(|dependency| match dependency {
                    ReceiverDependency::Known(receivers) => {
                        !receivers.is_empty()
                            && strictly_sorted(receivers)
                            && receivers
                                .iter()
                                .all(|reference| object(reference, StorageKind::Allocation))
                    }
                    ReceiverDependency::Unresolved(bound) => reach(bound, false),
                })
        };
        let retained_access = |route: &RetainedRoute| {
            route.access.restriction.is_some()
                && access(&route.access)
                && dependencies(&route.dependencies)
        };
        let value = |value: &ValueRef| {
            let source = match &value.source {
                ValueSource::Allocation(reference) => object(reference, StorageKind::Allocation),
                ValueSource::Scalar(ScalarSource::Independent) => true,
                ValueSource::Scalar(ScalarSource::EntryValue(port)) => self.entry_value(*port),
                ValueSource::Scalar(ScalarSource::Unresolved(ScalarSourceBound::Values(ports))) => {
                    !ports.is_empty()
                        && strictly_sorted(ports)
                        && ports.iter().all(|&port| self.entry_value(port))
                }
                ValueSource::Scalar(ScalarSource::Unresolved(ScalarSourceBound::Reach(bound))) => {
                    reach(bound, false)
                }
            };
            source && access(&value.access) && dependencies(&value.dependencies)
        };
        let contents = |alternatives: &[Option<ValueRef>]| {
            !alternatives.is_empty()
                && strictly_sorted(alternatives)
                && alternatives.iter().flatten().all(value)
        };
        let result = |slot| slot < slots;
        let readable_value = |port| {
            matches!(
                self.port(port),
                Some(EntryPort::Value { .. } | EntryPort::Immediate(_))
            )
        };
        let source_reach = |bound: &ReachBound| {
            reach(bound, false)
                && (bound.region != ReachKind::Cell
                    || bound
                        .roots
                        .iter()
                        .all(|&port| self.identity(port, IdentityKind::Cell)))
        };
        let opaque_sources = |sources: &OpaqueSources| {
            strictly_sorted(&sources.values)
                && sources.values.iter().all(|source| match source {
                    OpaqueSource::Value(port) => readable_value(*port),
                    OpaqueSource::Reach(bound) => source_reach(bound),
                })
                && strictly_sorted(&sources.links)
                && sources.links.iter().all(|&port| {
                    matches!(self.port(port), Some(EntryPort::Wrapper(_)))
                        || self.identity(port, IdentityKind::Cell)
                })
                && strictly_sorted(&sources.dependencies)
                && sources.dependencies.iter().all(|source| match source {
                    OpaqueSource::Value(port) => self.port(*port).is_some(),
                    OpaqueSource::Reach(bound) => source_reach(bound),
                })
                && dependencies(&sources.loans)
        };
        let coverage = match &post.coverage {
            Coverage::Complete => true,
            Coverage::Unresolved(clauses) => {
                !clauses.is_empty()
                    && strictly_sorted(clauses)
                    && clauses.iter().all(|clause| {
                        let valid_destination = match &clause.destination {
                            OpaqueDestination::WritableReach(bound) => {
                                reach(bound, true)
                                    && (bound.region != ReachKind::Cell
                                        || bound.roots.iter().all(|&port| {
                                            matches!(self.port(port), Some(EntryPort::Wrapper(_)))
                                                || self.identity(port, IdentityKind::Cell)
                                        }))
                            }
                            OpaqueDestination::Location(location) => match location {
                                OutputPort::Result(slot) => result(*slot),
                                OutputPort::Binding(wrapper) => {
                                    object(wrapper, StorageKind::Wrapper) && writable(wrapper)
                                }
                                OutputPort::Cell(target) => cell(target, true),
                                OutputPort::Family(port) => family(port),
                            },
                        };
                        valid_destination && opaque_sources(&clause.sources)
                    })
            }
        };
        let valid = coverage
            && self.validate_retained_objects(post, slots)
            && strictly_sorted(post.bindings.iter().map(|(target, _)| target))
            && post.bindings.iter().all(|(target, binding)| {
                object(target, StorageKind::Wrapper)
                    && writable(target)
                    && match binding {
                        BindingPost::OwnSlot => singleton(target),
                        BindingPost::Link(source, route) => {
                            object(source, StorageKind::Wrapper) && retained_access(route)
                        }
                        BindingPost::Projected(target, route) => {
                            !matches!(target, CellPort::Slot(_))
                                && cell(target, false)
                                && retained_access(route)
                        }
                    }
            })
            && strictly_sorted(post.cells.iter().map(|(target, _)| target))
            && post.cells.iter().all(|(target, payload)| {
                cell(target, true)
                    && match payload {
                        CellPost::Replace(payload) => match target {
                            CellPort::Slot(wrapper) | CellPort::Edge(wrapper, _) => {
                                singleton(wrapper) && contents(payload)
                            }
                            CellPort::Terminal(_) => contents(payload),
                        },
                        CellPost::WeakJoin(payload) => contents(payload),
                    }
            })
            && strictly_sorted(post.families.iter().map(|(port, _)| port))
            && post.families.iter().all(|(port, edit)| {
                family(port)
                    && match edit {
                        FamilyPost::Extend(members) => {
                            !members.is_empty()
                                && strictly_sorted(members.iter().map(|(member, _)| member))
                                && members.iter().all(|(member, _)| value(member))
                        }
                        FamilyPost::ReplaceAll(members) => {
                            singleton(&port.receiver)
                                && strictly_sorted(members.iter().map(|(member, _)| member))
                                && members.iter().all(|(member, _)| value(member))
                        }
                    }
            })
            && strictly_sorted(post.results.iter().map(|(slot, _)| slot))
            && post
                .results
                .iter()
                .all(|(slot, payload)| result(*slot) && value(payload));
        if valid {
            Ok(())
        } else {
            Err(allocation_error(
                "invalid typed postcondition shape or reference",
            ))
        }
    }
}

fn entry_reaches_value(ports: &[EntryPort], root: PortId, value: PortId) -> bool {
    let port = |id: PortId| ports.get(id.0 as usize);
    let Some(EntryPort::Value { parameter, path }) = port(value) else {
        return false;
    };
    match port(root) {
        Some(EntryPort::Value {
            parameter: from,
            path: prefix,
        }) => from == parameter && path.starts_with(prefix),
        Some(EntryPort::Wrapper(root) | EntryPort::Immediate(root) | EntryPort::Terminal(root)) => {
            root == parameter
        }
        Some(EntryPort::Edge(holder, selector)) => {
            matches!(port(*holder),
                Some(EntryPort::Value { parameter: from, path: prefix })
                    if from == parameter && path.strip_prefix(&prefix[..])
                        .is_some_and(|relative| relative.first() == Some(selector)))
        }
        None => false,
    }
}

fn cell_representative(equivalents: &BTreeMap<CellPort, CellPort>, cell: CellPort) -> CellPort {
    let Some(mut representative) = equivalents.get(&cell) else {
        return cell;
    };
    while let Some(next) = equivalents.get(representative) {
        representative = next;
    }
    representative.clone()
}
