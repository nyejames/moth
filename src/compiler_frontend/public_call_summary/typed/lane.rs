//! Guarded lane algebra, factor alignment and permission-prefix coverage.
//!
//! A local decision partitions a relation already certified to factor by its
//! supports. Independent local decisions compose by conjunction, not by
//! widening their posts or by enumerating the product of their guard paths.

use super::super::{sorted_subset, strictly_sorted};
use super::guard::{
    Guard, GuardFacts, IdentityKind, Literal, Predicate, ProjectionCongruence, Role,
};
use super::validation::entry_reaches_value;
use super::{
    CellPort, EntryPort, FamilyPort, ObjectRef, OpaqueDestination, OutputPort,
    PermissionRequirement, PortId, Post, ReachKind, SupportId, TypedCallAllocationFacts,
};
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::ids::FunctionId;
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::{
    FrontendCounter, add_frontend_counter, increment_frontend_counter,
};
use crate::compiler_frontend::semantic_identity::{
    GeneratedFunctionIdentity, ModulePrivateExecutableIdentity, OriginFunctionId,
};
#[cfg(feature = "detailed_timers")]
use crate::timing::{PipelineTimingGuardAttributed, TimingContext, TimingMetric};
#[cfg(all(test, feature = "benchmark_counters", feature = "timers"))]
use rustc_hash::FxHashSet;
use rustc_hash::{FxBuildHasher, FxHashMap};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, hash_map::Entry};
use std::hash::BuildHasher;
use std::sync::{Arc, Weak};

#[cfg(test)]
#[path = "tests/lane_normalisation.rs"]
mod normalisation_tests;
#[cfg(test)]
#[path = "tests/ordered_factors.rs"]
mod ordered_tests;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Component {
    pub support: SupportId,
    pub alternatives: Vec<Post>,
}

impl Component {
    fn normalise_alternatives(&mut self) {
        self.alternatives.sort_unstable();
        self.alternatives.dedup();
    }

    fn preserves_only(&self) -> bool {
        self.alternatives.as_slice() == [Post::default()]
    }
}

/// Omission of a support in a reachable product denotes its identity
/// alternative. The zero-component product is therefore distinct from bottom.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Product(Option<Arc<[Component]>>);

impl Product {
    #[cfg(test)]
    pub(crate) fn new(mut components: Vec<Component>) -> Option<Self> {
        components.sort_unstable_by_key(|component| component.support);
        if !strictly_sorted(components.iter().map(|component| component.support)) {
            return None;
        }
        for component in &mut components {
            if component.alternatives.is_empty() {
                return None;
            }
            component.normalise_alternatives();
        }
        components.retain(|component| !component.preserves_only());
        Some(Self::from_sorted(components))
    }

    /// Owned row buffers, excluding deeper dependencies and shared metadata.
    #[cfg(all(test, feature = "benchmark_counters", feature = "timers"))]
    fn row_buffer_bytes(components: &[Component]) -> usize {
        fn buffer_bytes<T>(rows: &Vec<T>) -> usize {
            rows.capacity() * std::mem::size_of::<T>()
        }

        let mut bytes = 2 * std::mem::size_of::<usize>() + std::mem::size_of_val(components);
        for component in components {
            bytes += buffer_bytes(&component.alternatives);
            for post in &component.alternatives {
                bytes += buffer_bytes(&post.bindings)
                    + buffer_bytes(&post.cells)
                    + buffer_bytes(&post.families)
                    + buffer_bytes(&post.results)
                    + buffer_bytes(&post.retained);
                for (_, edit) in &post.cells {
                    let (super::CellPost::Replace(rows) | super::CellPost::WeakJoin(rows)) = edit;
                    bytes += buffer_bytes(rows);
                }
                for (_, edit) in &post.families {
                    let (super::FamilyPost::Extend(rows) | super::FamilyPost::ReplaceAll(rows)) =
                        edit;
                    bytes += buffer_bytes(rows);
                }
                if let super::Coverage::Unresolved(rows) = &post.coverage {
                    bytes += buffer_bytes(rows);
                }
            }
        }
        bytes
    }

    pub(crate) fn components(&self) -> &[Component] {
        self.0.as_deref().unwrap_or(&[])
    }

    /// A complete outcome for one support, shared across its exact leaf guards.
    pub(crate) fn from_component(component: Component) -> Self {
        SnapshotRows::from(component).into_product()
    }

    fn from_sorted(components: Vec<Component>) -> Self {
        Self((!components.is_empty()).then(|| Arc::from(components)))
    }

    fn downgrade(&self) -> Weak<[Component]> {
        Arc::downgrade(self.0.as_ref().expect("nonempty product"))
    }

    fn contains(&self, lower: &Self) -> bool {
        contains_components(self.components().iter(), lower.components().iter())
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

    #[cfg(test)]
    fn union(&self, other: &Self) -> Self {
        Self::from_sorted(self.union_components::<false>(other, &mut SnapshotWork::default()))
    }

    fn union_components<const SNAPSHOT: bool>(
        &self,
        other: &Self,
        work: &mut SnapshotWork,
    ) -> Vec<Component> {
        work.add::<SNAPSHOT>(SnapshotEvent::ProductMerges, 1);
        let preserve = |component: &Component, work: &mut SnapshotWork| {
            work.add::<SNAPSHOT>(SnapshotEvent::PostClones, component.alternatives.len());
            with_preserve(component)
        };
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
                work.add::<SNAPSHOT>(SnapshotEvent::PostClones, alternatives.len());
                Some(Component {
                    support: a.support,
                    alternatives,
                })
            }
            (Some(a), Some(b)) if a.support < b.support => {
                left.next().map(|component| preserve(component, work))
            }
            (Some(_), None) => left.next().map(|component| preserve(component, work)),
            _ => right.next().map(|component| preserve(component, work)),
        } {
            components.push(next);
        }
        components
    }
}

fn contains_components<'a>(
    upper: impl Iterator<Item = &'a Component>,
    lower: impl Iterator<Item = &'a Component>,
) -> bool {
    let mut upper = upper.peekable();
    let preserve = Post::default();
    for component in lower {
        while let Some(next) = upper.next_if(|next| next.support < component.support) {
            if next.alternatives.binary_search(&preserve).is_err() {
                return false;
            }
        }
        let Some(next) = upper.next_if(|next| next.support == component.support) else {
            return false;
        };
        // Whole alternatives, including their destination-scoped opaque
        // certificates, are the unit of snapshot containment.
        if !sorted_subset(&component.alternatives, &next.alternatives) {
            return false;
        }
    }
    upper.all(|next| next.alternatives.binary_search(&preserve).is_ok())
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

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum OrderedProvider {
    Local(FunctionId),
    Public(OriginFunctionId),
    Private(ModulePrivateExecutableIdentity),
    Generated(GeneratedFunctionIdentity),
}

impl OrderedProvider {
    pub(crate) fn matches_target(&self, target: &CallTarget) -> bool {
        match (self, target) {
            (Self::Local(expected), CallTarget::Local(target)) => expected == target,
            (Self::Public(expected), CallTarget::CrossModule(target)) => expected == target,
            (Self::Private(expected), CallTarget::ModulePrivate(target)) => expected == target,
            (Self::Generated(expected), CallTarget::Generated(target)) => {
                expected == target.as_ref()
            }
            _ => false,
        }
    }
}

/// Provider-owned structural publication. Comparisons are canonical;
/// admission checks custody separately with `Arc::ptr_eq`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct OrderedDescriptor {
    pub provider: OrderedProvider,
    /// Frozen coordinate schema, shared unchanged by the row's stable remaps.
    pub ports: Box<[EntryPort]>,
    pub support_count: usize,
    pub streams: Box<[OrderedStream]>,
    /// Exact named scalar cells on the remaining, independent snapshot supports.
    pub snapshot_cells: Box<[(SupportId, PortId)]>,
    /// Owner of each independent literal result, in declared slot order.
    pub result_supports: Box<[SupportId]>,
    /// Exact helper revisions for structural rebuild, compared by the index owner.
    pub helpers: Box<[Arc<()>]>,
}

impl OrderedDescriptor {
    pub(crate) fn is_write_only(&self) -> bool {
        self.snapshot_cells.is_empty() && self.result_supports.is_empty()
    }
}

/// Authored order is physical. Repeated ports remain distinct operations.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u32)]
pub(crate) enum OrderedStream {
    Scalar {
        support: SupportId,
        ports: Box<[PortId]>,
        permissions: Box<[PermissionRequirement]>,
    },
    Qualified {
        support: SupportId,
        operations: Box<[OrderedOperation]>,
        permissions: Box<[PermissionRequirement]>,
    },
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<OrderedStream>() == 40);
    assert!(size_of::<PortId>() == 4);
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum OrderedOperation {
    Scalar(PortId),
    Fresh(PortId, Arc<OrderedFreshRecipe>),
}

impl OrderedOperation {
    pub(crate) fn parts(&self) -> (PortId, Option<&Arc<OrderedFreshRecipe>>) {
        match self {
            Self::Scalar(port) => (*port, None),
            Self::Fresh(port, recipe) => (*port, Some(recipe)),
        }
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct OrderedFreshRecipe {
    pub allocation: CanonicalTypeIdentity,
    /// Independent scalar children, in declared field ordinal order.
    pub fields: Box<[CanonicalTypeIdentity]>,
}

impl OrderedStream {
    pub(crate) fn support(&self) -> SupportId {
        match self {
            Self::Scalar { support, .. } | Self::Qualified { support, .. } => *support,
        }
    }

    pub(crate) fn permissions(&self) -> &[PermissionRequirement] {
        match self {
            Self::Scalar { permissions, .. } | Self::Qualified { permissions, .. } => permissions,
        }
    }

    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Scalar { ports, .. } => ports.len(),
            Self::Qualified { operations, .. } => operations.len(),
        }
    }

    pub(crate) fn is_qualified(&self) -> bool {
        matches!(self, Self::Qualified { .. })
    }

    pub(crate) fn scalar_ports(&self) -> Option<&[PortId]> {
        match self {
            Self::Scalar { ports, .. } => Some(ports),
            Self::Qualified { .. } => None,
        }
    }

    pub(crate) fn operation(
        &self,
        position: usize,
    ) -> Option<(PortId, Option<&Arc<OrderedFreshRecipe>>)> {
        match self {
            Self::Scalar { ports, .. } => ports.get(position).map(|&port| (port, None)),
            Self::Qualified { operations, .. } => {
                operations.get(position).map(OrderedOperation::parts)
            }
        }
    }

    pub(crate) fn operations(
        &self,
    ) -> impl Iterator<Item = (PortId, Option<&Arc<OrderedFreshRecipe>>)> {
        let (scalar, qualified) = match self {
            Self::Scalar { ports, .. } => (&ports[..], &[][..]),
            Self::Qualified { operations, .. } => (&[][..], &operations[..]),
        };
        scalar
            .iter()
            .map(|&port| (port, None))
            .chain(qualified.iter().map(OrderedOperation::parts))
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct OrderedFactor {
    pub descriptor: Arc<OrderedDescriptor>,
    pub stream: usize,
}

impl OrderedFactor {
    pub(crate) fn stream(&self) -> &OrderedStream {
        &self.descriptor.streams[self.stream]
    }

    /// Qualified factors lead so a scalar-only lane can be rejected by its first tag.
    pub(crate) fn packing_key(&self) -> Option<(bool, usize)> {
        let stream = self.descriptor.streams.get(self.stream)?;
        Some((!stream.is_qualified(), self.stream))
    }
}

#[derive(Clone, Copy)]
pub(crate) enum ReturningFactor<'a> {
    Snapshot(&'a Product),
    Ordered(&'a OrderedFactor),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Lane {
    #[default]
    Bottom,
    Returning(Product),
    Decision(Arc<Decision>),
    Conjunction(Conjunction),
    ReachPrefix(Arc<ReachPrefix>),
    Ordered(Arc<OrderedFactor>),
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone)]
pub(crate) struct Conjunction(Arc<[Lane]>);

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Decision {
    pub(super) predicate: Predicate,
    pub(super) no: Lane,
    pub(super) yes: Lane,
}

impl Decision {
    pub(crate) fn parts(&self) -> (Predicate, &Lane, &Lane) {
        (self.predicate, &self.no, &self.yes)
    }
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<Lane>() == 24);
    assert!(size_of::<Decision>() == 64);
    assert!(size_of::<Product>() == 16);
};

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
        Self::normalise_guarded::<false>(guard, product, &mut SnapshotWork::default()).0
    }

    fn normalise_guarded<const SNAPSHOT: bool>(
        guard: Guard,
        product: Product,
        work: &mut SnapshotWork,
    ) -> (Self, usize) {
        let raw = Self::raw_guarded(guard, product);
        #[cfg(test)]
        if !SNAPSHOT && normalisation_tests::use_legacy_walk() {
            return (normalisation_tests::legacy_union(&raw, &Self::Bottom), 0);
        }
        let mut join = FlatJoin::<SNAPSHOT>::new(work);
        let lane = join.run(&raw, &Self::Bottom, None);
        (lane, join.shared.len())
    }

    fn raw_guarded(guard: Guard, product: Product) -> Self {
        let mut lane = Self::Returning(product);
        for (predicate, truth) in guard.0.into_iter().rev() {
            let (no, yes) = if truth {
                (Self::Bottom, lane)
            } else {
                (lane, Self::Bottom)
            };
            lane = Self::Decision(Arc::new(Decision { predicate, no, yes }));
        }
        lane
    }

    /// Decision IDs are assigned by the first no/yes walk across all factors.
    #[cfg(test)]
    pub(crate) fn snapshot_graph_for_test(&self) -> String {
        let mut graph = String::new();
        self.inspect_snapshot_for_test(Some(&mut graph));
        graph
    }

    #[cfg(test)]
    pub(crate) fn snapshot_size_for_test(&self) -> [usize; 3] {
        self.inspect_snapshot_for_test(None)
    }

    #[cfg(test)]
    fn inspect_snapshot_for_test(&self, mut graph: Option<&mut String>) -> [usize; 3] {
        use std::fmt::Write;

        fn visit(
            lane: &Lane,
            seen: &mut FxHashMap<*const Decision, usize>,
            graph: &mut Option<&mut String>,
            posts: &mut usize,
        ) {
            match lane {
                Lane::Bottom => {
                    if let Some(graph) = graph {
                        graph.push('B');
                    }
                }
                Lane::Returning(product) => {
                    *posts += product
                        .components()
                        .iter()
                        .map(|row| row.alternatives.len())
                        .sum::<usize>();
                    if let Some(graph) = graph {
                        write!(graph, "R{product:?}").unwrap();
                    }
                }
                Lane::Ordered(factor) => {
                    if let Some(graph) = graph {
                        write!(graph, "O{:?}", factor.stream()).unwrap();
                    }
                }
                Lane::Decision(decision) => {
                    let next_id = seen.len();
                    let id = *seen.entry(Arc::as_ptr(decision)).or_insert(next_id);
                    if let Some(graph) = graph {
                        write!(graph, "D{id}").unwrap();
                    }
                    if id == next_id {
                        if let Some(graph) = graph {
                            write!(graph, "({:?}:", decision.predicate).unwrap();
                        }
                        visit(&decision.no, seen, graph, posts);
                        if let Some(graph) = graph {
                            graph.push(',');
                        }
                        visit(&decision.yes, seen, graph, posts);
                        if let Some(graph) = graph {
                            graph.push(')');
                        }
                    }
                }
                Lane::Conjunction(factors) => {
                    if let Some(graph) = graph {
                        graph.push_str("C[");
                    }
                    for factor in factors.0.iter() {
                        visit(factor, seen, graph, posts);
                        if let Some(graph) = graph {
                            graph.push(',');
                        }
                    }
                    if let Some(graph) = graph {
                        graph.push(']');
                    }
                }
                Lane::ReachPrefix(prefix) => {
                    if let Some(graph) = graph {
                        graph.push_str("P[");
                    }
                    visit(&prefix.next, seen, graph, posts);
                    if let Some(graph) = graph {
                        graph.push(',');
                    }
                    visit(&prefix.earlier, seen, graph, posts);
                    if let Some(graph) = graph {
                        graph.push(']');
                    }
                }
            }
        }

        let mut seen = FxHashMap::default();
        let mut posts = 0;
        visit(self, &mut seen, &mut graph, &mut posts);
        [seen.len(), seen.len() * 2, posts]
    }

    #[cfg(test)]
    pub(crate) fn for_presentation(
        &self,
        mut matches: impl FnMut(Predicate) -> bool,
    ) -> Option<Product> {
        if self.is_conjunction() {
            let mut product = None;
            let result: Result<(), std::convert::Infallible> = self.visit_compatible(
                &ProjectionCongruence::default(),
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
                Self::Conjunction(_) | Self::ReachPrefix(_) | Self::Ordered(_) => {
                    unreachable!("flat snapshot decision")
                }
            }
        }
    }

    pub(crate) fn can_return(&self) -> bool {
        self.can_return_in(None)
    }

    pub(super) fn can_return_in(
        &self,
        schema: Option<(&[EntryPort], &ProjectionCongruence)>,
    ) -> bool {
        let schema_free = ProjectionCongruence::default();
        let congruence = schema.map_or(&schema_free, |(_, congruence)| congruence);
        if !self.is_conjunction() {
            if schema.is_some() && self.head().is_some() {
                return Self::visit_compatible_guards(
                    congruence,
                    [self],
                    |_| Ok(None),
                    |_| Err(()),
                )
                .is_err();
            }
            return !matches!(self, Self::Bottom);
        }
        let factors = self.flat_factors();
        align_factors(&factors, schema).into_iter().all(|group| {
            if let [index] = group.as_slice() {
                return factors[*index].can_return_in(schema);
            }
            Self::visit_compatible_guards(
                congruence,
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
            Self::Returning(_) | Self::Ordered(_) => Some(true),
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
                    &ProjectionCongruence::default(),
                    cursor.lanes.len(),
                    &mut Vec::new(),
                    &mut |_| Ok(None),
                    &mut |_, leaves, _| {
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
        let _: Result<(), std::convert::Infallible> = self.visit_returning_factors(|_, front| {
            let ReturningFactor::Snapshot(product) = front else {
                return Ok(());
            };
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
        congruence: &ProjectionCongruence,
        observe: impl FnMut(Predicate) -> Result<Option<bool>, E>,
        mut visit: impl FnMut(&[Literal], &Product) -> Result<(), E>,
    ) -> Result<(), E> {
        Self::visit_compatible_leaves(congruence, [self], observe, |path, leaves| {
            if let [Self::Returning(product)] = leaves {
                return visit(path, product);
            }
            let product = Product::compose(
                leaves
                    .iter()
                    .map(|lane| lane.product().expect("snapshot-only compatible walk")),
            )
            .expect("simultaneous products have disjoint supports");
            visit(path, &product)
        })
    }

    /// Advance original factors as one feasible tuple without synthesizing a
    /// joined decision or copying snapshot and ordered payloads.
    pub(crate) fn visit_compatible_factors<'lane, E>(
        congruence: &ProjectionCongruence,
        factors: impl IntoIterator<Item = &'lane Self>,
        observe: impl FnMut(Predicate) -> Result<Option<bool>, E>,
        mut visit: impl FnMut(&[Literal], &[ReturningFactor<'lane>]) -> Result<(), E>,
    ) -> Result<(), E> {
        let mut fronts = Vec::new();
        Self::visit_compatible_leaves(congruence, factors, observe, |path, leaves| {
            if let [lane] = leaves {
                return visit(path, &[lane.returning_factor()]);
            }
            fronts.clear();
            fronts.extend(leaves.iter().map(|lane| lane.returning_factor()));
            visit(path, &fronts)
        })
    }

    fn returning_factor(&self) -> ReturningFactor<'_> {
        match self {
            Self::Returning(product) => ReturningFactor::Snapshot(product),
            Self::Ordered(factor) => ReturningFactor::Ordered(factor),
            _ => unreachable!("returning lane front"),
        }
    }

    /// Visit the feasible returning paths of borrowed factors without joining their posts.
    pub(crate) fn visit_compatible_guards<'lane, E>(
        congruence: &ProjectionCongruence,
        factors: impl IntoIterator<Item = &'lane Self>,
        observe: impl FnMut(Predicate) -> Result<Option<bool>, E>,
        mut visit: impl FnMut(&[Literal]) -> Result<(), E>,
    ) -> Result<(), E> {
        Self::visit_compatible_leaves(congruence, factors, observe, |path, _| visit(path))
    }

    fn visit_compatible_leaves<'lane, E>(
        congruence: &ProjectionCongruence,
        factors: impl IntoIterator<Item = &'lane Self>,
        mut observe: impl FnMut(Predicate) -> Result<Option<bool>, E>,
        mut visit: impl FnMut(&[Literal], &[&'lane Self]) -> Result<(), E>,
    ) -> Result<(), E> {
        let mut path = Vec::new();
        let mut factors = factors.into_iter().peekable();
        let mut borrowed = Vec::new();
        if let Some(first) = factors.next() {
            if factors.peek().is_none() && !first.is_conjunction() {
                return first.visit_arms(congruence, &mut path, &mut observe, &mut visit);
            }
            first.visit_factors(|factor| borrowed.push(factor));
            for lane in factors {
                lane.visit_factors(|factor| borrowed.push(factor));
            }
        }
        let mut cursor = DecisionCursor::new(borrowed);
        cursor.walk(
            congruence,
            cursor.lanes.len(),
            &mut path,
            &mut observe,
            &mut |path, leaves, _| visit(path, leaves),
        )
    }

    fn visit_arms<'lane, E>(
        &'lane self,
        congruence: &ProjectionCongruence,
        path: &mut Vec<Literal>,
        observe: &mut impl FnMut(Predicate) -> Result<Option<bool>, E>,
        visit: &mut impl FnMut(&[Literal], &[&'lane Self]) -> Result<(), E>,
    ) -> Result<(), E> {
        if matches!(self, Self::Bottom) {
            return Ok(());
        }
        let Some(facts) = congruence.close(path) else {
            return Ok(());
        };
        match self {
            Self::Bottom => Ok(()),
            Self::Returning(_) | Self::Ordered(_) => visit(path, &[self]),
            Self::Decision(test) => {
                let observation = observe(test.predicate)?;
                let implied = facts.meaning(test.predicate);
                for (truth, arm) in [(false, &test.no), (true, &test.yes)] {
                    if observation.is_some_and(|holds| holds != truth)
                        || implied.is_some_and(|holds| holds != truth)
                        || !arm.can_return()
                    {
                        continue;
                    }
                    path.push((test.predicate, truth));
                    let result = arm.visit_arms(congruence, path, observe, visit);
                    path.pop();
                    result?;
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
        match (self, other) {
            (Self::Ordered(_), Self::Bottom) => return self.clone(),
            (Self::Bottom, Self::Ordered(_)) => return other.clone(),
            (Self::Ordered(_), Self::Ordered(_)) if self == other => return self.clone(),
            (Self::Ordered(_), _) | (_, Self::Ordered(_)) => {
                panic!("cannot widen a frozen ordered factor")
            }
            _ => {}
        }
        #[cfg(test)]
        if normalisation_tests::use_legacy_walk() {
            return normalisation_tests::legacy_union(self, other);
        }
        FlatJoin::<false>::new(&mut SnapshotWork::default()).run(self, other, None)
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

    /// Partition the newly reached presentations without joining independent
    /// factors: each residual records the first factor of `seen` that failed.
    pub(crate) fn subtract_reach(
        &self,
        seen: &Self,
        ports: &[EntryPort],
        congruence: &ProjectionCongruence,
    ) -> Vec<Self> {
        if self == seen || reach_covers(seen, self, ports, congruence) {
            return Vec::new();
        }
        if matches!(seen, Self::Bottom) {
            return vec![self.clone()];
        }
        let mut prefix = self.clone();
        let mut difference = Vec::new();
        seen.visit_factors(|factor| {
            // A covered factor is already guaranteed by the prefix. A
            // refuted factor makes the entire remaining prefix new.
            if reach_covers(factor, &prefix, ports, congruence) {
                return;
            }
            let failed = factor.invert_reach();
            let fresh = if prefix == failed {
                // A simple complementary arrival is already a residual.
                // Keep it flat so a still-pending union can absorb it.
                failed
            } else {
                prefix.append_reach(failed)
            };
            if !reach_covers(&Self::Bottom, &fresh, ports, congruence) {
                difference.push(fresh);
            }
            prefix = prefix.append_reach(factor.clone());
        });
        difference
    }

    pub(crate) fn has_compatible_reach(
        &self,
        ports: &[EntryPort],
        congruence: &ProjectionCongruence,
    ) -> bool {
        if let Some(returns) = self.structural_reach() {
            return returns;
        }
        !reach_covers(&Self::Bottom, self, ports, congruence)
    }

    fn invert_reach(&self) -> Self {
        match self {
            Self::Bottom => Self::Returning(Product::default()),
            Self::Returning(_) | Self::Ordered(_) => Self::Bottom,
            Self::Decision(test) => Self::Decision(Arc::new(Decision {
                predicate: test.predicate,
                no: test.no.invert_reach(),
                yes: test.yes.invert_reach(),
            })),
            Self::Conjunction(_) | Self::ReachPrefix(_) => unreachable!("flat reach factor"),
        }
    }

    /// Build a snapshot-only joint decision. Mixed transfers must use
    /// `visit_compatible_factors` without flattening away their streams.
    pub(crate) fn compose_joint(lanes: &[&Self]) -> Self {
        if let [lane] = lanes
            && !lane.is_conjunction()
        {
            assert!(
                !matches!(lane, Self::Ordered(_)),
                "snapshot-only joint composition"
            );
            return (*lane).clone();
        }
        let mut factors = Vec::new();
        for lane in lanes {
            lane.visit_factors(|factor| {
                assert!(
                    !matches!(factor, Self::Ordered(_)),
                    "snapshot-only joint composition"
                );
                factors.push(factor);
            });
        }
        DecisionCursor::new(factors)
            .compose(&mut Vec::new(), &mut BTreeSet::new())
            .expect("simultaneous products have disjoint supports")
    }

    /// Metadata can inspect borrowed local leaves without constructing joint
    /// rows or traversing all their returning paths.
    pub(crate) fn visit_returning_factors<'lane, E>(
        &'lane self,
        mut visit: impl FnMut(bool, ReturningFactor<'lane>) -> Result<(), E>,
    ) -> Result<(), E> {
        self.visit_nodes(
            &mut visit,
            |_, _| Ok(true),
            |visit, guarded, front| visit(guarded, front),
        )
    }

    /// An admitted outcome can carry ordered effects only at its factor level.
    pub(crate) fn contains_ordered(&self) -> bool {
        self.factors()
            .iter()
            .any(|lane| matches!(lane, Self::Ordered(_)))
    }

    #[cfg(test)]
    pub(crate) fn visit_products<'lane, E>(
        &'lane self,
        mut visit: impl FnMut(bool, &'lane Product) -> Result<(), E>,
    ) -> Result<(), E> {
        self.visit_returning_factors(|guarded, front| match front {
            ReturningFactor::Snapshot(product) => visit(guarded, product),
            ReturningFactor::Ordered(_) => panic!("snapshot-only metadata walk"),
        })
    }

    /// Visit each physical decision node once, without evaluating guards or posts.
    pub(crate) fn visit_guard_predicates(&self, mut visit: impl FnMut(Predicate)) {
        let _: Result<(), std::convert::Infallible> = self.visit_nodes(
            &mut visit,
            |visit, predicate| {
                visit(predicate);
                Ok(true)
            },
            |_, _, _| Ok(()),
        );
    }

    pub(crate) fn visit_entry_ports(&self, mut visit: impl FnMut(PortId)) {
        let _: Result<(), std::convert::Infallible> = self.visit_nodes(
            &mut visit,
            |visit, test| {
                test.visit_ports(visit);
                Ok(true)
            },
            |visit, _, front| {
                match front {
                    ReturningFactor::Snapshot(product) => {
                        for post in product
                            .components()
                            .iter()
                            .flat_map(|component| &component.alternatives)
                        {
                            post.visit_entry_ports(true, visit);
                        }
                    }
                    ReturningFactor::Ordered(factor) => {
                        for (port, _) in factor.stream().operations() {
                            if let super::EntryPort::Edge(holder, _) =
                                factor.descriptor.ports[port.0 as usize]
                            {
                                visit(holder);
                            }
                            visit(port);
                        }
                    }
                }
                Ok(())
            },
        );
    }

    #[cfg(test)]
    pub(crate) fn decision_count(&self) -> usize {
        let mut count = 0;
        self.visit_guard_predicates(|_| count += 1);
        count
    }

    /// Visit each physical node once. `test` decides whether to follow the branch where its
    /// predicate holds.
    pub(super) fn visit_nodes<'lane, S, E>(
        &'lane self,
        state: &mut S,
        mut test: impl FnMut(&mut S, Predicate) -> Result<bool, E>,
        mut leaf: impl FnMut(&mut S, bool, ReturningFactor<'lane>) -> Result<(), E>,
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
            test: &mut impl FnMut(&mut S, Predicate) -> Result<bool, E>,
            leaf: &mut impl FnMut(&mut S, bool, ReturningFactor<'lane>) -> Result<(), E>,
        ) -> Result<(), E> {
            match lane {
                Lane::Bottom => Ok(()),
                Lane::Returning(_) | Lane::Ordered(_) => {
                    leaf(state, guarded, lane.returning_factor())
                }
                Lane::Decision(decision) => {
                    if seen.decisions.insert(Arc::as_ptr(decision)) {
                        let follows_yes = test(state, decision.predicate)?;
                        walk(&decision.no, true, seen, state, test, leaf)?;
                        if follows_yes {
                            walk(&decision.yes, true, seen, state, test, leaf)?;
                        }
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
            Self::Returning(_) | Self::Ordered(_) => leaf(state, false, self.returning_factor()),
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

    pub(super) fn is_conjunction(&self) -> bool {
        matches!(self, Self::Conjunction(_) | Self::ReachPrefix(_))
    }

    pub(super) fn flat_factors(&self) -> Vec<&Self> {
        let mut factors = Vec::new();
        self.visit_factors(|factor| factors.push(factor));
        factors
    }

    pub(super) fn product(&self) -> Option<&Product> {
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
            Self::Ordered(factor) => {
                if supports.binary_search(&factor.stream().support()).is_ok() {
                    Some(self.clone())
                } else {
                    Some(Self::Returning(Product::default()))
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

#[derive(Clone, Copy)]
enum SnapshotEvent {
    Singletons,
    Insertions,
    RootSkips,
    SubtreeSkips,
    BlockedSkips,
    JoinVisits,
    ArmChecks,
    ArmVisits,
    FactQueries,
    TrailExtensions,
    ProductMerges,
    PostClones,
    InternProbes,
    InternedDecisions,
    #[cfg(feature = "benchmark_counters")]
    PeakJoinRows,
    FinishVisits,
    FinishReused,
    FinishRebuilt,
    FinishScratchRows,
}

#[derive(Default)]
struct SnapshotWork {
    #[cfg(feature = "benchmark_counters")]
    counts: [usize; SnapshotEvent::FinishScratchRows as usize + 1],
}

impl SnapshotWork {
    #[inline]
    fn add<const SNAPSHOT: bool>(&mut self, event: SnapshotEvent, count: usize) {
        #[cfg(feature = "benchmark_counters")]
        if SNAPSHOT {
            self.counts[event as usize] += count;
        }
        #[cfg(not(feature = "benchmark_counters"))]
        let _ = (event, count);
    }

    fn record(self) {
        #[cfg(feature = "benchmark_counters")]
        {
            use FrontendCounter::*;
            for (counter, count) in [
                BorrowSnapshotSingletons,
                BorrowSnapshotInsertions,
                BorrowSnapshotRootSkips,
                BorrowSnapshotSubtreeSkips,
                BorrowSnapshotBlockedSkips,
                BorrowSnapshotJoinVisits,
                BorrowSnapshotArmChecks,
                BorrowSnapshotArmVisits,
                BorrowSnapshotFactQueries,
                BorrowSnapshotTrailExtensions,
                BorrowSnapshotProductMerges,
                BorrowSnapshotPostClones,
                BorrowSnapshotInternProbes,
                BorrowSnapshotInternedDecisions,
                BorrowSnapshotPeakJoinRows,
                BorrowSnapshotFinishVisits,
                BorrowSnapshotFinishReused,
                BorrowSnapshotFinishRebuilt,
                BorrowSnapshotFinishScratchRows,
            ]
            .into_iter()
            .zip(self.counts)
            {
                if count != 0 {
                    add_frontend_counter(counter, count);
                }
            }
        }
    }
}

pub(crate) enum SnapshotRows {
    Singleton(Component),
    Owned(Vec<Component>),
    Shared(Product),
}

impl From<Component> for SnapshotRows {
    fn from(mut component: Component) -> Self {
        assert!(!component.alternatives.is_empty(), "one projected support");
        component.normalise_alternatives();
        if component.preserves_only() {
            Self::Owned(Vec::new())
        } else {
            Self::Singleton(component)
        }
    }
}

impl From<Product> for SnapshotRows {
    fn from(product: Product) -> Self {
        Self::Shared(product)
    }
}

impl SnapshotRows {
    fn components(&self) -> &[Component] {
        match self {
            Self::Singleton(component) => std::slice::from_ref(component),
            Self::Owned(components) => components,
            Self::Shared(product) => product.components(),
        }
    }

    fn into_product(self) -> Product {
        match self {
            Self::Singleton(component) => Product(Some(Arc::from([component]))),
            Self::Owned(components) => Product::from_sorted(components),
            Self::Shared(product) => product,
        }
    }
}

enum ProductBucket {
    One(Weak<[Component]>),
    Collision(Vec<Weak<[Component]>>),
}

impl ProductBucket {
    fn lookup(&self, components: &[Component]) -> Option<Product> {
        let candidates = match self {
            Self::One(first) => std::slice::from_ref(first),
            Self::Collision(candidates) => candidates,
        };
        candidates.iter().filter_map(Weak::upgrade).find_map(|row| {
            (std::ptr::eq(row.as_ref(), components) || row.as_ref() == components)
                .then_some(Product(Some(row)))
        })
    }

    fn insert(&mut self, product: Weak<[Component]>) {
        match self {
            Self::One(first) if first.strong_count() == 0 => *first = product,
            Self::One(first) => *self = Self::Collision(vec![first.clone(), product]),
            Self::Collision(candidates) => {
                if let Some(dead) = candidates.iter_mut().find(|row| row.strong_count() == 0) {
                    *dead = product;
                } else {
                    candidates.push(product);
                }
            }
        }
    }
}

const PRODUCT_PRUNE_FLOOR: usize = 32;

/// One weak index per outcome. Hits use whole-product equality, and expired
/// rows never keep posts or their buffers live. No sweep hashes old products.
struct SnapshotProducts {
    index: FxHashMap<u64, ProductBucket>,
    registrations_left: usize,
}

impl Default for SnapshotProducts {
    fn default() -> Self {
        Self {
            index: FxHashMap::default(),
            registrations_left: PRODUCT_PRUNE_FLOOR,
        }
    }
}

impl SnapshotProducts {
    fn intern(&mut self, rows: SnapshotRows) -> Product {
        let components = rows.components();
        if components.is_empty() {
            return Product::default();
        }
        #[cfg(all(test, feature = "benchmark_counters", feature = "timers"))]
        update_snapshot_root_peak(|peak| {
            peak.hashed_posts += components
                .iter()
                .map(|row| row.alternatives.len())
                .sum::<usize>();
        });
        let hash = FxBuildHasher.hash_one(components);
        let product = match self.index.entry(hash) {
            Entry::Occupied(mut entry) => {
                if let Some(hit) = entry.get().lookup(components) {
                    return hit;
                }
                let product = rows.into_product();
                entry.get_mut().insert(product.downgrade());
                product
            }
            Entry::Vacant(entry) => {
                let product = rows.into_product();
                entry.insert(ProductBucket::One(product.downgrade()));
                product
            }
        };
        // Charge a metadata scan to new registrations since the previous scan.
        // This also reclaims the inline allocations held by expired weak rows.
        self.registrations_left -= 1;
        if self.registrations_left == 0 {
            self.prune();
        }
        product
    }

    #[cold]
    fn prune(&mut self) {
        self.index.retain(|_, entry| match entry {
            ProductBucket::One(row) => row.strong_count() != 0,
            ProductBucket::Collision(rows) => {
                rows.retain(|row| row.strong_count() != 0);
                !rows.is_empty()
            }
        });
        self.registrations_left = self.index.len().max(PRODUCT_PRUNE_FLOOR);
        // HashMap::retain walks capacity, not length. Do not keep paying for
        // a previous peak after most of its rows have died.
        if self.index.capacity() > self.registrations_left.saturating_mul(4) {
            self.index.shrink_to(self.registrations_left);
        }
    }
}

/// A left fold for one snapshot support/outcome. Only `finish` exposes its
/// lane, since skipped and newly interned decisions can temporarily coincide.
#[derive(Default)]
pub(crate) struct SnapshotLane {
    root: Lane,
    needs_sharing: bool,
    products: SnapshotProducts,
    new_decisions_since_sweep: usize,
    last_compacted_decisions: usize,
    reachable_decisions_upper: usize,
    insertion_visits: usize,
    work: SnapshotWork,
    #[cfg(feature = "detailed_timers")]
    timing: Option<SnapshotTiming>,
}

#[cfg(feature = "detailed_timers")]
#[derive(Clone, Copy)]
pub(crate) struct SnapshotTiming {
    pub(crate) context: Option<TimingContext>,
    pub(crate) singleton: TimingMetric,
    pub(crate) insertion: TimingMetric,
    pub(crate) sharing: TimingMetric,
}

#[cfg(feature = "detailed_timers")]
impl SnapshotTiming {
    fn start(self, metric: TimingMetric) -> PipelineTimingGuardAttributed {
        PipelineTimingGuardAttributed::new(metric, || self.context)
    }
}

impl SnapshotLane {
    #[cfg(feature = "detailed_timers")]
    pub(crate) fn with_timing(timing: Option<SnapshotTiming>) -> Self {
        Self {
            timing,
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn push(&mut self, guard: Guard, product: Product) {
        self.push_with(|| (guard, product));
    }

    pub(crate) fn push_with<T: Into<SnapshotRows>>(&mut self, term: impl FnOnce() -> (Guard, T)) {
        self.push_term(|| {
            let (guard, rows) = term();
            (guard, rows.into())
        });
    }

    fn push_term(&mut self, term: impl FnOnce() -> (Guard, SnapshotRows)) {
        #[cfg(feature = "detailed_timers")]
        let singleton = self.timing.map(|timing| timing.start(timing.singleton));
        let (guard, rows) = term();
        // The measuring walk uses singleton union outside the bulk fold so
        // the two algorithms can be compared.
        #[cfg(test)]
        if normalisation_tests::measuring_walk() {
            self.root = self.root.union(&Lane::guarded(guard, rows.into_product()));
            return;
        }

        self.work.add::<true>(SnapshotEvent::Singletons, 1);
        self.work.add::<true>(SnapshotEvent::Insertions, 1);
        #[cfg(test)]
        let reference = REFERENCE_SNAPSHOT_FOLD.get();
        #[cfg(not(test))]
        let reference = false;
        let product = if reference {
            rows.into_product()
        } else {
            self.products.intern(rows)
        };
        let (row, singleton_decisions) =
            Lane::normalise_guarded::<true>(guard, product, &mut self.work);
        #[cfg(feature = "detailed_timers")]
        drop(singleton);
        #[cfg(feature = "detailed_timers")]
        let insertion = self.timing.map(|timing| timing.start(timing.insertion));
        #[cfg(test)]
        if reference {
            self.root = FlatJoin::<true>::new(&mut self.work).run(&self.root, &row, None);
            #[cfg(feature = "detailed_timers")]
            drop(insertion);
            #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
            observe_snapshot_root(&self.root);
            return;
        }
        if matches!(self.root, Lane::Bottom) {
            self.work.add::<true>(SnapshotEvent::RootSkips, 1);
            self.root = row;
            self.reachable_decisions_upper = singleton_decisions;
            #[cfg(feature = "detailed_timers")]
            drop(insertion);
            #[cfg(all(test, feature = "benchmark_counters", feature = "timers"))]
            observe_snapshot_root(&self.root);
            return;
        }
        let mut join = FlatJoin::<true>::new(&mut self.work);
        join.products = Some(&mut self.products);
        self.root = join.run(&self.root, &row, Some(true));
        // A full join has interned every surviving decision. Only a skipped
        // subtree in a decision result can keep an older copy alive.
        self.needs_sharing = join.skipped_decision
            && matches!(self.root, Lane::Decision(_))
            && (self.needs_sharing || !join.shared.is_empty());
        let new_decisions = join.shared.len();
        self.reachable_decisions_upper = if !matches!(self.root, Lane::Decision(_)) {
            0
        } else if join.skipped_decision {
            self.reachable_decisions_upper.saturating_add(new_decisions)
        } else {
            new_decisions
        };
        let visits = join.visits;
        drop(join);
        drop(row);
        #[cfg(feature = "detailed_timers")]
        drop(insertion);
        #[cfg(all(test, feature = "benchmark_counters", feature = "timers"))]
        observe_snapshot_root(&self.root);
        if !self.needs_sharing {
            self.new_decisions_since_sweep = 0;
            self.insertion_visits = 0;
            return;
        }

        // Only skipped decisions can retain duplicate allocations. Count
        // newly interned decisions conservatively to bound their growth.
        self.new_decisions_since_sweep += new_decisions;
        self.insertion_visits += visits;
        // A sweep reads only decisions and their child identities. Charge the
        // whole walk against recent insertion visits, not untouched arms.
        if self.new_decisions_since_sweep >= (self.last_compacted_decisions / 4).max(16)
            && self.insertion_visits >= self.reachable_decisions_upper.div_ceil(2)
        {
            #[cfg(all(test, feature = "benchmark_counters", feature = "timers"))]
            update_snapshot_root_peak(|peak| peak.compactions += 1);
            self.restore_sharing();
        }
    }

    fn restore_sharing(&mut self) {
        self.needs_sharing = false;
        self.new_decisions_since_sweep = 0;
        self.insertion_visits = 0;
        if let Lane::Decision(root) = &self.root {
            #[cfg(feature = "detailed_timers")]
            let _sharing = self.timing.map(|timing| timing.start(timing.sharing));
            let (root, decisions) = finish_sharing(root, &mut self.work);
            self.root = root;
            self.reachable_decisions_upper = decisions;
            self.last_compacted_decisions = decisions;
        }
    }

    pub(crate) fn finish(mut self) -> Lane {
        if self.needs_sharing {
            self.restore_sharing();
        }
        self.work.record();
        self.root
    }
}

#[cfg(all(test, feature = "benchmark_counters", feature = "timers"))]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SnapshotRootPeak {
    pub(crate) decisions: usize,
    pub(crate) duplicates: usize,
    pub(crate) products: usize,
    pub(crate) product_duplicates: usize,
    pub(crate) product_bytes: usize,
    pub(crate) compactions: usize,
    pub(crate) hashed_posts: usize,
}

#[cfg(all(test, feature = "benchmark_counters", feature = "timers"))]
thread_local! {
    static SNAPSHOT_ROOT_PEAK: std::cell::Cell<Option<SnapshotRootPeak>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(all(test, feature = "benchmark_counters", feature = "timers"))]
fn update_snapshot_root_peak(update: impl FnOnce(&mut SnapshotRootPeak)) {
    if let Some(mut peak) = SNAPSHOT_ROOT_PEAK.get() {
        update(&mut peak);
        SNAPSHOT_ROOT_PEAK.set(Some(peak));
    }
}

#[cfg(all(test, feature = "benchmark_counters", feature = "timers"))]
pub(crate) fn measure_snapshot_root_peak<T>(run: impl FnOnce() -> T) -> (T, SnapshotRootPeak) {
    struct Reset(Option<SnapshotRootPeak>);
    impl Drop for Reset {
        fn drop(&mut self) {
            SNAPSHOT_ROOT_PEAK.set(self.0);
        }
    }
    let _reset = Reset(SNAPSHOT_ROOT_PEAK.replace(Some(SnapshotRootPeak::default())));
    let result = run();
    (result, SNAPSHOT_ROOT_PEAK.get().unwrap())
}

#[cfg(all(test, feature = "benchmark_counters", feature = "timers"))]
fn observe_snapshot_root(lane: &Lane) {
    fn visit<'a>(
        lane: &'a Lane,
        allocations: &mut FxHashSet<*const Decision>,
        shapes: &mut BTreeSet<&'a Decision>,
        products: &mut FxHashSet<*const [Component]>,
        product_values: &mut BTreeSet<&'a [Component]>,
    ) -> usize {
        match lane {
            Lane::Decision(node) => {
                if allocations.insert(Arc::as_ptr(node)) {
                    shapes.insert(node);
                    return visit(&node.no, allocations, shapes, products, product_values)
                        + visit(&node.yes, allocations, shapes, products, product_values);
                }
            }
            Lane::Returning(Product(Some(product))) if products.insert(Arc::as_ptr(product)) => {
                product_values.insert(product);
                return Product::row_buffer_bytes(product);
            }
            _ => {}
        }
        0
    }

    update_snapshot_root_peak(|peak| {
        let mut allocations = FxHashSet::default();
        let mut shapes = BTreeSet::new();
        let mut products = FxHashSet::default();
        let mut product_values = BTreeSet::new();
        let bytes = visit(
            lane,
            &mut allocations,
            &mut shapes,
            &mut products,
            &mut product_values,
        );
        peak.decisions = peak.decisions.max(shapes.len());
        peak.duplicates = peak.duplicates.max(allocations.len() - shapes.len());
        peak.products = peak.products.max(products.len());
        peak.product_duplicates = peak
            .product_duplicates
            .max(products.len() - product_values.len());
        peak.product_bytes = peak.product_bytes.max(bytes);
    });
}

#[cfg(test)]
thread_local! {
    static REFERENCE_SNAPSHOT_FOLD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) fn with_reference_snapshot_fold<T>(run: impl FnOnce() -> T) -> T {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            REFERENCE_SNAPSHOT_FOLD.set(self.0);
        }
    }
    let _reset = Reset(REFERENCE_SNAPSHOT_FOLD.replace(true));
    run()
}

struct FlatJoin<'a, const SNAPSHOT: bool> {
    shared: BTreeSet<Arc<Decision>>,
    work: &'a mut SnapshotWork,
    skipped_decision: bool,
    products: Option<&'a mut SnapshotProducts>,
    visits: usize,
}

impl<'a, const SNAPSHOT: bool> FlatJoin<'a, SNAPSHOT> {
    fn new(work: &'a mut SnapshotWork) -> Self {
        Self {
            shared: BTreeSet::new(),
            work,
            skipped_decision: false,
            products: None,
            visits: 0,
        }
    }

    fn run(&mut self, left: &Lane, right: &Lane, aligned: Option<bool>) -> Lane {
        let result = join_lanes(left, right, &mut GuardFacts::default(), self, aligned);
        #[cfg(feature = "benchmark_counters")]
        if SNAPSHOT {
            // The insertion-local interner only grows within each join. Sum
            // the maximum of those peaks over independent support/outcomes.
            let peak = &mut self.work.counts[SnapshotEvent::PeakJoinRows as usize];
            *peak = (*peak).max(self.shared.len());
        }
        result
    }

    fn intern(&mut self, predicate: Predicate, no: Lane, yes: Lane) -> Lane {
        intern_counted::<SNAPSHOT>(predicate, no, yes, &mut self.shared, self.work)
    }
}

/// Children are already canonical, including the complete returning products.
/// Identity only tests equality here; addresses never determine output order.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum FinishedChild {
    Bottom,
    Returning(Option<*const Component>),
    Decision(usize),
}

fn finish_sharing(root: &Arc<Decision>, work: &mut SnapshotWork) -> (Lane, usize) {
    type Key = (Predicate, FinishedChild, FinishedChild);

    #[derive(Clone)]
    struct Finished {
        id: usize,
        decision: Arc<Decision>,
    }

    fn key(input: &Lane, finished: Option<&Finished>) -> FinishedChild {
        match input {
            Lane::Bottom => FinishedChild::Bottom,
            Lane::Returning(product) => {
                FinishedChild::Returning(product.0.as_ref().map(|row| row.as_ptr()))
            }
            Lane::Decision(_) => {
                FinishedChild::Decision(finished.expect("finished decision child").id)
            }
            Lane::ReachPrefix(_) | Lane::Conjunction(_) | Lane::Ordered(_) => {
                unreachable!("flat snapshot lane")
            }
        }
    }

    fn visit(
        input: &Arc<Decision>,
        seen: &mut FxHashMap<*const Decision, Finished>,
        canonical: &mut BTreeMap<Key, Finished>,
        work: &mut SnapshotWork,
    ) -> Finished {
        let id = Arc::as_ptr(input);
        if let Some(finished) = seen.get(&id) {
            return finished.clone();
        }
        work.add::<true>(SnapshotEvent::FinishVisits, 1);
        let mut child = |lane: &Lane| match lane {
            Lane::Decision(decision) => Some(visit(decision, seen, canonical, work)),
            _ => None,
        };
        let no = child(&input.no);
        let yes = child(&input.yes);
        let index = (
            input.predicate,
            key(&input.no, no.as_ref()),
            key(&input.yes, yes.as_ref()),
        );
        let next_id = canonical.len();
        let finished = canonical.entry(index).or_insert_with(|| {
            let same = |old: &Lane, new: Option<&Finished>| {
                new.is_none_or(
                    |new| matches!(old, Lane::Decision(old) if Arc::ptr_eq(old, &new.decision)),
                )
            };
            let decision = if same(&input.no, no.as_ref()) && same(&input.yes, yes.as_ref()) {
                work.add::<true>(SnapshotEvent::FinishReused, 1);
                Arc::clone(input)
            } else {
                work.add::<true>(SnapshotEvent::FinishRebuilt, 1);
                Arc::new(Decision {
                    predicate: input.predicate,
                    no: no.map_or_else(|| input.no.clone(), |no| Lane::Decision(no.decision)),
                    yes: yes.map_or_else(|| input.yes.clone(), |yes| Lane::Decision(yes.decision)),
                })
            };
            Finished {
                id: next_id,
                decision,
            }
        });
        seen.insert(id, finished.clone());
        finished.clone()
    }

    // Both maps live within the input root's lifetime. Order comes solely from
    // the no/yes walk, never from an input or canonical allocation's address.
    let mut seen = FxHashMap::default();
    let mut canonical = BTreeMap::new();
    let finished = visit(root, &mut seen, &mut canonical, work);
    work.add::<true>(
        SnapshotEvent::FinishScratchRows,
        seen.len() + canonical.len(),
    );
    (Lane::Decision(finished.decision), canonical.len())
}

fn join_lanes<const SNAPSHOT: bool>(
    left: &Lane,
    right: &Lane,
    facts: &mut GuardFacts,
    join: &mut FlatJoin<'_, SNAPSHOT>,
    // None for the ordinary reducer and for singleton normalisation.
    // True means the old subtree sees precisely the facts of a standalone
    // walk. Normal form is preserved by promotion to weaker facts: a retained
    // equality's witnesses against either arm extending remain feasible.
    old_prefix_aligned: Option<bool>,
) -> Lane {
    #[cfg(test)]
    normalisation_tests::visit();
    join.work.add::<SNAPSHOT>(SnapshotEvent::JoinVisits, 1);
    if SNAPSHOT && old_prefix_aligned.is_some() {
        join.visits += 1;
    }
    if SNAPSHOT && matches!(right, Lane::Bottom) {
        match old_prefix_aligned {
            Some(true) => {
                if matches!(left, Lane::Decision(_)) {
                    join.work.add::<SNAPSHOT>(SnapshotEvent::SubtreeSkips, 1);
                    join.skipped_decision = true;
                }
                return left.clone();
            }
            Some(false) if matches!(left, Lane::Decision(_)) => {
                join.work.add::<SNAPSHOT>(SnapshotEvent::BlockedSkips, 1);
            }
            _ => {}
        }
    }
    let Some(predicate) = left.head().into_iter().chain(right.head()).min() else {
        return match (left, right) {
            (Lane::Returning(a), Lane::Returning(b)) if a != b => {
                let rows = a.union_components::<SNAPSHOT>(b, join.work);
                Lane::Returning(
                    if SNAPSHOT && let Some(products) = join.products.as_deref_mut() {
                        products.intern(SnapshotRows::Owned(rows))
                    } else {
                        Product::from_sorted(rows)
                    },
                )
            }
            (Lane::Bottom, _) => right.clone(),
            _ => left.clone(),
        };
    };
    if let Predicate::Role(port, _) = predicate {
        // All role tests for this wrapper precede the remaining predicates.
        // Encode its three feasible arms in one fixed two-test basis.
        let arm = |role| (left.role_arm(port, role), right.role_arm(port, role));
        let same = |(a, b): (&Lane, &Lane), (c, d): (&Lane, &Lane)| {
            std::ptr::eq(a, c) && std::ptr::eq(b, d)
        };
        let slot_input = arm(Role::Slot);
        let whole_input = arm(Role::WholeAlias);
        let projected_input = arm(Role::ProjectedAlias);
        let slot = join_lanes(slot_input.0, slot_input.1, facts, join, old_prefix_aligned);
        let whole = if same(whole_input, slot_input) {
            slot.clone()
        } else {
            join_lanes(
                whole_input.0,
                whole_input.1,
                facts,
                join,
                old_prefix_aligned,
            )
        };
        let projected = if same(projected_input, slot_input) {
            slot.clone()
        } else if same(projected_input, whole_input) {
            whole.clone()
        } else {
            join_lanes(
                projected_input.0,
                projected_input.1,
                facts,
                join,
                old_prefix_aligned,
            )
        };
        let aliases = join.intern(Predicate::Role(port, Role::WholeAlias), projected, whole);
        return join.intern(Predicate::Role(port, Role::Slot), aliases, slot);
    }
    let heads_left = || left.head() == Some(predicate);
    join.work.add::<SNAPSHOT>(SnapshotEvent::FactQueries, 1);
    if let Some(yes) = facts.meaning(predicate) {
        return join_lanes(
            left.branch(predicate, yes),
            right.branch(predicate, yes),
            facts,
            join,
            old_prefix_aligned.map(|aligned| aligned && !heads_left()),
        );
    }
    let aligned = old_prefix_aligned.map(|aligned| aligned && heads_left());
    let mut branch = |yes| {
        join.work.add::<SNAPSHOT>(SnapshotEvent::TrailExtensions, 1);
        facts.with_undecided((predicate, yes), |facts| {
            join_lanes(
                left.branch(predicate, yes),
                right.branch(predicate, yes),
                facts,
                join,
                aligned,
            )
        })
    };
    let no = branch(false);
    let yes = branch(true);
    if matches!(predicate, Predicate::Equal(..)) && no != yes {
        // A branch can use different names for the same equality under the
        // parent equation. Drop the split if either arm extends to both
        // feasible contexts, rather than comparing the children structurally.
        let mut agrees = |truth| {
            join.work.add::<SNAPSHOT>(SnapshotEvent::ArmChecks, 1);
            join.work.add::<SNAPSHOT>(SnapshotEvent::TrailExtensions, 1);
            facts.with_undecided((predicate, truth), |facts| {
                lanes_agree::<SNAPSHOT>(&no, &yes, facts, join.work)
            })
        };
        let use_no = agrees(true);
        let use_yes = agrees(false);
        #[cfg(test)]
        normalisation_tests::arm_choice(predicate, use_no, use_yes);
        match (use_no, use_yes) {
            (true, true) => return no.min(yes),
            (true, false) => return no,
            (false, true) => return yes,
            (false, false) => {}
        }
    }
    join.intern(predicate, no, yes)
}

fn lanes_agree<const SNAPSHOT: bool>(
    left: &Lane,
    right: &Lane,
    facts: &mut GuardFacts,
    work: &mut SnapshotWork,
) -> bool {
    #[cfg(test)]
    normalisation_tests::visit();
    work.add::<SNAPSHOT>(SnapshotEvent::ArmVisits, 1);
    if left == right {
        return true;
    }
    let Some(predicate) = left.head().into_iter().chain(right.head()).min() else {
        // Two returning products mutually contain each other only if their
        // support IDs and sorted sets of whole alternatives agree. An omitted
        // support is preserve, not an explicit component or a bottom lane.
        return false;
    };
    let branch = |yes, facts: &mut GuardFacts, work: &mut SnapshotWork| {
        lanes_agree::<SNAPSHOT>(
            left.branch(predicate, yes),
            right.branch(predicate, yes),
            facts,
            work,
        )
    };
    work.add::<SNAPSHOT>(SnapshotEvent::FactQueries, 1);
    if let Some(yes) = facts.meaning(predicate) {
        return branch(yes, facts, work);
    }
    [false, true].into_iter().all(|yes| {
        work.add::<SNAPSHOT>(SnapshotEvent::TrailExtensions, 1);
        facts.with_undecided((predicate, yes), |facts| branch(yes, facts, work))
    })
}

fn intern_decision(
    predicate: Predicate,
    no: Lane,
    yes: Lane,
    shared: &mut BTreeSet<Arc<Decision>>,
) -> Lane {
    intern_counted::<false>(predicate, no, yes, shared, &mut SnapshotWork::default())
}

fn intern_counted<const SNAPSHOT: bool>(
    predicate: Predicate,
    no: Lane,
    yes: Lane,
    shared: &mut BTreeSet<Arc<Decision>>,
    work: &mut SnapshotWork,
) -> Lane {
    if no == yes {
        return no;
    }
    work.add::<SNAPSHOT>(SnapshotEvent::InternProbes, 1);
    let node = Decision { predicate, no, yes };
    if let Some(existing) = shared.get(&node) {
        return Lane::Decision(Arc::clone(existing));
    }
    let node = Arc::new(node);
    shared.insert(Arc::clone(&node));
    work.add::<SNAPSHOT>(SnapshotEvent::InternedDecisions, 1);
    Lane::Decision(node)
}

fn lane_contains(
    upper: &Lane,
    lower: &Lane,
    congruence: &ProjectionCongruence,
    path: &mut Vec<Literal>,
) -> bool {
    if matches!(lower, Lane::Bottom) || upper == lower {
        return true;
    }
    let Some(facts) = congruence.close(path) else {
        return true;
    };
    let Some(predicate) = upper.head().into_iter().chain(lower.head()).min() else {
        return match (upper, lower) {
            (Lane::Returning(upper), Lane::Returning(lower)) => upper.contains(lower),
            _ => false,
        };
    };
    if let Some(yes) = facts.meaning(predicate) {
        return lane_contains(
            upper.branch(predicate, yes),
            lower.branch(predicate, yes),
            congruence,
            path,
        );
    }
    [false, true].into_iter().all(|yes| {
        path.push((predicate, yes));
        let contains = lane_contains(
            upper.branch(predicate, yes),
            lower.branch(predicate, yes),
            congruence,
            path,
        );
        path.pop();
        contains
    })
}

/// A connected group shares a single entry presentation. Advance every
/// front at the least predicate and restore it without copying the group.
pub(super) struct DecisionCursor<'lane> {
    pub(super) lanes: Vec<&'lane Lane>,
    trail: Vec<(usize, &'lane Lane)>,
}

impl<'lane> DecisionCursor<'lane> {
    pub(super) fn new(lanes: impl IntoIterator<Item = &'lane Lane>) -> Self {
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

    pub(super) fn walk<E>(
        &mut self,
        congruence: &ProjectionCongruence,
        required: usize,
        path: &mut Vec<Literal>,
        observe: &mut impl FnMut(Predicate) -> Result<Option<bool>, E>,
        visit: &mut impl FnMut(&[Literal], &[&'lane Lane], &GuardFacts) -> Result<(), E>,
    ) -> Result<(), E> {
        if self.bottom(required) {
            return Ok(());
        }
        let Some(facts) = congruence.close(path) else {
            return Ok(());
        };
        let Some(test) = self.head() else {
            return visit(path, &self.lanes, &facts);
        };
        let observation = observe(test)?;
        let implied = facts.meaning(test);
        for yes in [false, true] {
            if observation.is_some_and(|holds| holds != yes)
                || implied.is_some_and(|holds| holds != yes)
            {
                continue;
            }
            path.push((test, yes));
            let result = self.in_arm(test, yes, |arm| {
                arm.walk(congruence, required, path, observe, visit)
            });
            path.pop();
            result?;
        }
        Ok(())
    }

    pub(super) fn can_return(&mut self, congruence: &ProjectionCongruence) -> bool {
        self.walk(
            congruence,
            self.lanes.len(),
            &mut Vec::new(),
            &mut |_| Ok(None),
            &mut |_, _, _| Err(()),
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
            return Product::compose(
                self.lanes
                    .iter()
                    .map(|lane| lane.product().expect("snapshot-only joint composition")),
            )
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
pub(super) fn align_factors(
    factors: &[&Lane],
    schema: Option<(&[EntryPort], &ProjectionCongruence)>,
) -> Vec<Vec<usize>> {
    let ports = schema.map(|(ports, _)| ports);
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

    let count = factors.len();
    let mut parents: Vec<_> = (0..count).collect();
    let mut owners = BTreeMap::new();
    let mut equality_owners = BTreeMap::new();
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
        let visit_post = |own: &mut dyn FnMut(FactorKey),
                          routes: &mut FactorRoutes,
                          post: &Post| {
            let Some(ports) = ports else { return };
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
                    OpaqueDestination::Location(location) => own_location(location.clone(), routes),
                    OpaqueDestination::WritableReach(bound) => {
                        if bound.region != ReachKind::Cell {
                            routes.reaches.extend(&bound.roots);
                        }
                        if bound.region != ReachKind::Referent {
                            for root in &bound.roots {
                                if let Some(EntryPort::Edge(holder, _)) = ports.get(root.0 as usize)
                                {
                                    routes.holders.insert(*holder);
                                }
                            }
                        }
                    }
                }
            }
        };
        let mut state = (own, FactorRoutes::default());
        let _: Result<(), std::convert::Infallible> = lane.visit_nodes(
            &mut state,
            |(own, routes), test| {
                test.visit_ports(&mut |port| visit_port(port, own));
                if ports.is_some()
                    && let Predicate::Equal(
                        kind @ (IdentityKind::Allocation | IdentityKind::Cell),
                        a,
                        b,
                    ) = test
                {
                    for port in [a, b] {
                        // Endpoint ownership already connects all tests
                        // of this endpoint; one owner represents them all.
                        equality_owners.insert((kind, port), index);
                    }
                    if kind == IdentityKind::Allocation {
                        routes.equalities.extend([a, b]);
                    }
                }
                Ok(true)
            },
            |(own, routes), _, front| {
                if let Some(ports) = ports {
                    match front {
                        ReturningFactor::Snapshot(product) => {
                            for component in product.components() {
                                own(FactorKey::Support(component.support));
                                for post in &component.alternatives {
                                    visit_post(own, routes, post);
                                }
                            }
                        }
                        ReturningFactor::Ordered(factor) => {
                            let stream = factor.stream();
                            own(FactorKey::Support(stream.support()));
                            for (port, _) in stream.operations() {
                                visit_port(port, own);
                                if let Some(EntryPort::Edge(holder, selector)) =
                                    ports.get(port.0 as usize)
                                {
                                    routes.holders.insert(*holder);
                                    own(FactorKey::Location(OutputPort::Cell(CellPort::Edge(
                                        ObjectRef::Entry(*holder),
                                        *selector,
                                    ))));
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

    // Connect equality tests to downstream observations, not siblings to
    // each other merely because they have a common ancestor.
    if let Some((_, congruence)) = schema
        && !equality_owners.is_empty()
    {
        for (key, &owner) in &owners {
            if let FactorKey::Port(port) = *key {
                congruence.visit_ancestry(port, |kind, ancestor| {
                    if let Some(&other) = equality_owners.get(&(kind, ancestor)) {
                        connect(&mut parents, owner, other);
                    }
                });
            }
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
    for index in 0..count {
        groups
            .entry(root(&mut parents, index))
            .or_default()
            .push(index);
    }
    groups.into_values().collect()
}

fn contains_factored(
    upper: &Lane,
    lower: &Lane,
    ports: &[EntryPort],
    congruence: &ProjectionCongruence,
) -> bool {
    if upper == lower || matches!(lower, Lane::Bottom) {
        return true;
    }
    let mut factors = lower.flat_factors();
    let lower_count = factors.len();
    upper.visit_factors(|factor| factors.push(factor));
    let groups = align_factors(&factors, Some((ports, congruence)));
    let sides = |group: &[usize]| group.partition_point(|&index| index < lower_count);
    let members =
        |indices: &[usize]| DecisionCursor::new(indices.iter().map(|&index| factors[index]));

    // An absent side in a group is the identity product, not bottom. A
    // bottom lower group makes all the other lower posts unreachable.
    if groups.iter().any(|group| match &group[..sides(group)] {
        [] => false,
        [index] => !factors[*index].can_return_in(Some((ports, congruence))),
        indices => !members(indices).can_return(congruence),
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
        if group
            .iter()
            .any(|&index| matches!(factors[index], Lane::Ordered(_)))
        {
            return contains_ordered_group(members(group), lower.len(), congruence);
        }
        compose(upper)
            .zip(compose(lower))
            .is_some_and(|(upper, lower)| lane_contains(&upper, &lower, congruence, &mut path))
    })
}

fn contains_ordered_group(
    mut cursor: DecisionCursor<'_>,
    lower_count: usize,
    congruence: &ProjectionCongruence,
) -> bool {
    fn collect<'a>(fronts: &[&'a Lane], components: &mut Vec<&'a Component>) -> bool {
        components.clear();
        for &lane in fronts {
            if matches!(lane, Lane::Bottom) {
                return false;
            }
            if let ReturningFactor::Snapshot(product) = lane.returning_factor() {
                components.extend(product.components());
            }
        }
        components.sort_unstable_by_key(|component| component.support);
        true
    }

    fn streams<'a>(fronts: &[&'a Lane]) -> impl Iterator<Item = &'a OrderedFactor> {
        fronts.iter().filter_map(|&lane| match lane {
            Lane::Ordered(factor) => Some(factor.as_ref()),
            _ => None,
        })
    }

    fn sorted_streams<'a>(fronts: &[&'a Lane]) -> Vec<&'a OrderedFactor> {
        let mut ordered: Vec<_> = streams(fronts).collect();
        ordered.sort_unstable_by_key(|factor| factor.stream().support());
        ordered
    }

    // Ordered streams are fixed fronts, independent of the cursor's tests.
    // Most transfers list them in the same order; only reconcile orientation
    // if the factor lists differ.
    let (lower, upper) = cursor.lanes.split_at(lower_count);
    if !streams(lower).eq(streams(upper)) && sorted_streams(lower) != sorted_streams(upper) {
        return false;
    }

    let mut upper_components = Vec::new();
    let mut lower_components = Vec::new();
    cursor
        .walk(
            congruence,
            lower_count,
            &mut Vec::new(),
            &mut |_| Ok(None),
            &mut |_, fronts, _| {
                #[cfg(feature = "benchmark_counters")]
                increment_frontend_counter(FrontendCounter::BorrowOrderedContainmentBranches);
                let (lower, upper) = fronts.split_at(lower_count);
                if !collect(upper, &mut upper_components) {
                    return Err(());
                }
                collect(lower, &mut lower_components);
                contains_components(
                    upper_components.iter().copied(),
                    lower_components.iter().copied(),
                )
                .then_some(())
                .ok_or(())
            },
        )
        .is_ok()
}

fn permission_covers<'a>(
    lower: &'a PermissionRequirement,
    upper: impl Iterator<Item = &'a PermissionRequirement> + Clone,
    ports: &[EntryPort],
    congruence: &ProjectionCongruence,
) -> bool {
    if upper.clone().next().is_none() && lower.prefix.is_none() {
        return congruence.close(lower.guard.literals()).is_none();
    }
    if upper
        .clone()
        .any(|item| item.prefix.is_none() && item.guard.0.is_empty())
    {
        return true;
    }
    let requirements = || std::iter::once(lower).chain(upper.clone());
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

    condition_clauses_cover(&factors, &clauses, guards.len() - 1, ports, congruence)
}

fn reach_covers(
    upper: &Lane,
    lower: &Lane,
    ports: &[EntryPort],
    congruence: &ProjectionCongruence,
) -> bool {
    if upper.structural_reach() == Some(true) || matches!(lower, Lane::Bottom) {
        return true;
    }
    let mut factors = lower.flat_factors();
    let lower_count = factors.len();
    upper.visit_factors(|factor| factors.push(factor));
    let mut clauses = vec![0; factors.len()];
    clauses[lower_count..].fill(1);
    condition_clauses_cover(&factors, &clauses, 1, ports, congruence)
}

fn condition_clauses_cover(
    factors: &[&Lane],
    clauses: &[usize],
    upper_count: usize,
    ports: &[EntryPort],
    congruence: &ProjectionCongruence,
) -> bool {
    let mut coverage = ClauseCoverage::new(upper_count);
    for group in align_factors(factors, Some((ports, congruence))) {
        let lower_count = group.partition_point(|&index| clauses[index] == 0);
        let mut cursor = DecisionCursor::new(group.iter().map(|&index| factors[index]));
        let mut masks: Vec<Vec<usize>> = Vec::new();
        let mut visit = |_: &[Literal], leaves: &[&Lane], _: &GuardFacts| {
            let mut failed: Vec<_> = group[lower_count..]
                .iter()
                .zip(&leaves[lower_count..])
                .filter(|(_, leaf)| matches!(leaf, Lane::Bottom))
                .map(|(&index, _)| clauses[index] - 1)
                .collect();
            failed.dedup(); // The factors of each clause are contiguous.
            // A larger failure set subsumes a smaller one.
            if !masks.iter().any(|mask| sorted_subset(&failed, mask)) {
                masks.retain(|mask| !sorted_subset(mask, &failed));
                masks.push(failed);
            }
            Ok(())
        };
        let _: Result<(), std::convert::Infallible> = cursor.walk(
            congruence,
            lower_count,
            &mut Vec::new(),
            &mut |_| Ok(None),
            &mut visit,
        );
        if masks.is_empty() {
            return true; // This group makes the lower permission unreachable.
        }
        coverage.add_group(masks);
    }
    coverage.covers_exact_transfer()
}

/// Every feasible presentation must leave at least one common clause.
/// Independent groups with just one maximal failure set only mark the clauses
/// they can disprove, without copying the entire survivor set for each group.
struct ClauseCoverage {
    failed: Vec<bool>,
    choices: Vec<Vec<Vec<usize>>>,
}

impl ClauseCoverage {
    fn new(clauses: usize) -> Self {
        Self {
            failed: vec![false; clauses],
            choices: Vec::new(),
        }
    }

    fn add_group(&mut self, mut masks: Vec<Vec<usize>>) {
        debug_assert!(!masks.is_empty());
        if masks.len() == 1 {
            for clause in masks.pop().expect("one maximal failure mask") {
                self.failed[clause] = true;
            }
        } else {
            self.choices.push(masks);
        }
    }

    fn covers_exact_transfer(self) -> bool {
        if self.choices.is_empty() {
            return self.failed.iter().any(|&failed| !failed);
        }
        let remaining: Vec<_> = self
            .failed
            .into_iter()
            .enumerate()
            .filter_map(|(index, failed)| (!failed).then_some(index))
            .collect();
        if remaining.is_empty() {
            return false;
        }
        let mut survivors = vec![remaining];
        for masks in self.choices {
            let mut next: Vec<Vec<usize>> = Vec::new();
            for live in &survivors {
                for failed in &masks {
                    let left: Vec<_> = live
                        .iter()
                        .copied()
                        .filter(|clause| failed.binary_search(clause).is_err())
                        .collect();
                    if left.is_empty() {
                        return false;
                    }
                    if !next.iter().any(|other| sorted_subset(other, &left)) {
                        next.retain(|other| !sorted_subset(&left, other));
                        next.push(left);
                    }
                }
            }
            survivors = next;
        }
        true
    }
}

impl TypedCallAllocationFacts {
    pub(crate) fn contains_transfer(&self, previous: &Self) -> bool {
        if previous.ports != self.ports || previous.support_count != self.support_count {
            return false;
        }
        if !sorted_subset(&previous.may_retain, &self.may_retain) {
            return false;
        }
        let congruence = ProjectionCongruence::new(&self.ports);
        if !self.contains_permissions(previous, &congruence) {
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
                contains_factored(upper, lower, &self.ports, &congruence)
            } else {
                lane_contains(upper, lower, &congruence, &mut path)
            }
        })
    }

    fn contains_permissions(&self, previous: &Self, congruence: &ProjectionCongruence) -> bool {
        previous.permissions.iter().all(|requirement| {
            if self.permissions.binary_search(requirement).is_ok() {
                return true;
            }
            let start = self
                .permissions
                .partition_point(|item| item.target < requirement.target);
            let candidates = &self.permissions[start..];
            let count = candidates.partition_point(|item| item.target == requirement.target);
            permission_covers(
                requirement,
                candidates[..count].iter(),
                &self.ports,
                congruence,
            )
        })
    }

    pub(crate) fn is_transfer_bottom(&self) -> bool {
        #[cfg(feature = "benchmark_counters")]
        increment_frontend_counter(FrontendCounter::BorrowAllocationExactBottomChecks);
        if !self.may_retain.is_empty() {
            return false;
        }
        let congruence = ProjectionCongruence::new(&self.ports);
        let schema = Some((&self.ports[..], &congruence));
        self.permissions.iter().all(|requirement| {
            permission_covers(requirement, std::iter::empty(), &self.ports, &congruence)
        }) && !self.success.can_return_in(schema)
            && !self.error.can_return_in(schema)
    }

    pub(super) fn visit_permission_prefixes(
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
}
