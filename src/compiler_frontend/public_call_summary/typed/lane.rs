//! Guarded lane algebra, factor alignment and permission-prefix coverage.
//!
//! A local decision partitions a relation already certified to factor by its
//! supports. Independent local decisions compose by conjunction, not by
//! widening their posts or by enumerating the product of their guard paths.

use super::super::{allocation_error, sorted_subset, strictly_sorted};
use super::guard::{
    Guard, GuardFacts, IdentityKind, Literal, Predicate, ProjectionCongruence, Role,
};
use super::validation::entry_reaches_value;
use super::{
    CellPort, EntryPort, FamilyPort, ObjectRef, OpaqueDestination, OutputPort,
    PermissionRequirement, PortId, Post, ReachKind, SupportId, TypedCallAllocationFacts,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::AuthoredCounter;
use crate::compiler_frontend::instrumentation::{
    FrontendCounter, add_frontend_counter, increment_frontend_counter,
};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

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
    pub(super) predicate: Predicate,
    pub(super) no: Lane,
    pub(super) yes: Lane,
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
                Self::Conjunction(_) | Self::ReachPrefix(_) => unreachable!("flat decision"),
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
        congruence: &ProjectionCongruence,
        observe: impl FnMut(Predicate) -> Result<Option<bool>, E>,
        mut visit: impl FnMut(&[Literal], &Product) -> Result<(), E>,
    ) -> Result<(), E> {
        Self::visit_compatible_leaves(congruence, [self], observe, |path, leaves| {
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
            Self::Returning(_) => visit(path, &[self]),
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

    /// Partition the newly reached presentations without joining independent
    /// factors: each residual records the first factor of `seen` that failed.
    pub(crate) fn subtract_reach(
        &self,
        seen: &Self,
        ports: &[EntryPort],
        congruence: &ProjectionCongruence,
    ) -> Vec<Self> {
        if self == seen || reach_covers_with(seen, self, ports, congruence, false) {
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
            if reach_covers_with(factor, &prefix, ports, congruence, false) {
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
            if !reach_covers_with(&Self::Bottom, &fresh, ports, congruence, false) {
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
        !reach_covers_with(&Self::Bottom, self, ports, congruence, false)
    }

    fn invert_reach(&self) -> Self {
        match self {
            Self::Bottom => Self::Returning(Product::default()),
            Self::Returning(_) => Self::Bottom,
            Self::Decision(test) => Self::Decision(Arc::new(Decision {
                predicate: test.predicate,
                no: test.no.invert_reach(),
                yes: test.yes.invert_reach(),
            })),
            Self::Conjunction(_) | Self::ReachPrefix(_) => unreachable!("flat reach factor"),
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

    pub(super) fn visit_nodes<'lane, S, E>(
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

    pub(super) fn is_conjunction(&self) -> bool {
        matches!(self, Self::Conjunction(_) | Self::ReachPrefix(_))
    }

    pub(super) fn flat_factors(&self) -> Vec<&Self> {
        let mut factors = Vec::new();
        self.visit_factors(|factor| factors.push(factor));
        factors
    }

    fn authored_factor_is_explicit(&self, decision: &mut impl FnMut()) -> bool {
        fn tree(
            lane: &Lane,
            nodes: &mut BTreeSet<(Predicate, usize, usize)>,
            decision: &mut impl FnMut(),
        ) -> Option<usize> {
            match lane {
                Lane::Bottom => Some(0),
                Lane::Returning(_) => Some(1),
                Lane::Decision(test) => {
                    decision();
                    let key = (
                        test.predicate,
                        tree(&test.no, nodes, decision)?,
                        tree(&test.yes, nodes, decision)?,
                    );
                    nodes.insert(key).then(|| nodes.len() + 1)
                }
                // The gateway rejects factors nested inside a decision.
                Lane::Conjunction(_) | Lane::ReachPrefix(_) => Some(1),
            }
        }
        tree(self, &mut BTreeSet::new(), decision).is_some()
    }

    /// Detect shared suffixes in an authored reach factor without expanding
    /// them. Shape keys make eligibility independent of interner history.
    pub(crate) fn has_shared_authored_paths(&self) -> bool {
        fn shared(
            lane: &Lane,
            prefixes: &mut BTreeSet<*const ReachPrefix>,
            decision: &mut impl FnMut(),
        ) -> bool {
            match lane {
                Lane::Conjunction(factors) => factors
                    .0
                    .iter()
                    .any(|factor| !factor.authored_factor_is_explicit(decision)),
                Lane::ReachPrefix(prefix) => {
                    !prefixes.insert(Arc::as_ptr(prefix))
                        || shared(&prefix.earlier, prefixes, decision)
                        || shared(&prefix.next, prefixes, decision)
                }
                lane => !lane.authored_factor_is_explicit(decision),
            }
        }

        #[cfg(feature = "benchmark_counters")]
        let mut decisions = 0;
        let shared = shared(self, &mut BTreeSet::new(), &mut || {
            #[cfg(feature = "benchmark_counters")]
            {
                decisions += 1;
            }
        });
        #[cfg(feature = "benchmark_counters")]
        add_frontend_counter(
            FrontendCounter::BorrowAuthored(AuthoredCounter::GuardPathDecisions),
            decisions,
        );
        shared
    }

    /// Widen a shared reach circuit without expanding it. Each explicit
    /// conjunct stays a necessary condition; duplicate prefixes are
    /// idempotent and a shared local decision is conservatively omitted.
    pub(crate) fn explicit_reach_upper(&self) -> std::borrow::Cow<'_, Self> {
        #[derive(Default)]
        struct Factors {
            prefixes: BTreeSet<*const ReachPrefix>,
            conjunctions: BTreeSet<*const Lane>,
            explicit: Vec<Lane>,
            shared: bool,
        }
        impl Factors {
            fn visit(&mut self, lane: &Lane) {
                match lane {
                    Lane::ReachPrefix(prefix) => {
                        if self.prefixes.insert(Arc::as_ptr(prefix)) {
                            self.visit(&prefix.earlier);
                            self.visit(&prefix.next);
                        } else {
                            self.shared = true;
                        }
                    }
                    Lane::Conjunction(factors) => {
                        if self.conjunctions.insert(factors.0.as_ptr()) {
                            for factor in factors.0.iter() {
                                self.visit(factor);
                            }
                        }
                    }
                    Lane::Returning(_) => {}
                    lane if lane.authored_factor_is_explicit(&mut || {}) => {
                        self.explicit.push(lane.clone());
                    }
                    _ => self.shared = true,
                }
            }
        }
        if !self.is_conjunction() {
            return if self.authored_factor_is_explicit(&mut || {}) {
                std::borrow::Cow::Borrowed(self)
            } else {
                std::borrow::Cow::Owned(Self::Returning(Product::default()))
            };
        }
        let mut factors = Factors::default();
        factors.visit(self);
        if factors.shared {
            std::borrow::Cow::Owned(Self::compose_supports(factors.explicit))
        } else {
            std::borrow::Cow::Borrowed(self)
        }
    }

    /// Check every incoming order edge before consulting its memoized shape.
    /// Also check explicit factors, even when another factor is shared, and
    /// return whether the entire condition has explicit proof paths.
    pub(super) fn validate_authored_proof_shape(
        &self,
        valid_predicate: impl Fn(Predicate) -> bool,
        mut check_explicit: impl FnMut(&Lane) -> Result<(), InfrastructureFailure>,
    ) -> Result<bool, InfrastructureFailure> {
        #[derive(Default)]
        struct Shapes {
            decisions: BTreeMap<*const Decision, usize>,
            keys: BTreeMap<(Predicate, usize, usize), usize>,
            factors: BTreeSet<*const Lane>,
            prefixes: BTreeSet<*const ReachPrefix>,
        }
        impl Shapes {
            fn factor(
                &mut self,
                lane: &Lane,
                earlier: Option<Predicate>,
                valid: &impl Fn(Predicate) -> bool,
            ) -> Result<usize, InfrastructureFailure> {
                match lane {
                    Lane::Bottom => Ok(0),
                    Lane::Returning(product) if product.components().is_empty() => Ok(1),
                    Lane::Returning(_) => {
                        Err(allocation_error("declared reach condition contains posts"))
                    }
                    Lane::Decision(test) => {
                        let predicate = test.predicate;
                        let invalid = || allocation_error("invalid typed guard decision");
                        if earlier.is_some_and(|earlier| earlier >= predicate) {
                            return Err(invalid());
                        }
                        let ptr = Arc::as_ptr(test);
                        if let Some(&id) = self.decisions.get(&ptr) {
                            return Ok(id);
                        }
                        if !valid(predicate) {
                            return Err(invalid());
                        }
                        let no = self.factor(&test.no, Some(predicate), valid)?;
                        let yes = self.factor(&test.yes, Some(predicate), valid)?;
                        if no == yes {
                            return Err(invalid());
                        }
                        let next = self.keys.len() + 2;
                        let id = *self.keys.entry((predicate, no, yes)).or_insert(next);
                        self.decisions.insert(ptr, id);
                        Ok(id)
                    }
                    Lane::Conjunction(_) | Lane::ReachPrefix(_) => Err(allocation_error(
                        "sealed proof requires explicit local guard paths",
                    )),
                }
            }

            fn check_factor(
                &mut self,
                lane: &Lane,
                valid: &impl Fn(Predicate) -> bool,
                check_explicit: &mut impl FnMut(&Lane) -> Result<(), InfrastructureFailure>,
                explicit: &mut bool,
            ) -> Result<(), InfrastructureFailure> {
                self.factor(lane, None, valid)?;
                if lane.authored_factor_is_explicit(&mut || {}) {
                    check_explicit(lane)?;
                } else {
                    *explicit = false;
                }
                Ok(())
            }

            fn reach(
                &mut self,
                lane: &Lane,
                valid: &impl Fn(Predicate) -> bool,
                check_explicit: &mut impl FnMut(&Lane) -> Result<(), InfrastructureFailure>,
                explicit: &mut bool,
            ) -> Result<(), InfrastructureFailure> {
                match lane {
                    Lane::Conjunction(factors) => {
                        if self.factors.insert(factors.0.as_ptr()) {
                            for factor in factors.0.iter() {
                                self.check_factor(factor, valid, check_explicit, explicit)?;
                            }
                        }
                    }
                    Lane::ReachPrefix(prefix) => {
                        if self.prefixes.insert(Arc::as_ptr(prefix)) {
                            self.reach(&prefix.earlier, valid, check_explicit, explicit)?;
                            self.reach(&prefix.next, valid, check_explicit, explicit)?;
                        } else {
                            *explicit = false;
                        }
                    }
                    lane => self.check_factor(lane, valid, check_explicit, explicit)?,
                }
                Ok(())
            }
        }
        let mut explicit = true;
        Shapes::default().reach(self, &valid_predicate, &mut check_explicit, &mut explicit)?;
        Ok(explicit)
    }

    /// Preserve `Lane`'s structural order for proof prefixes without
    /// comparing the subtrees of an already compared pair twice.
    pub(super) fn compare_proof_prefixes(&self, other: &Self) -> Ordering {
        fn variant(lane: &Lane) -> u8 {
            match lane {
                Lane::Bottom => 0,
                Lane::Returning(_) => 1,
                Lane::Decision(_) => 2,
                Lane::Conjunction(_) => 3,
                Lane::ReachPrefix(_) => 4,
            }
        }
        fn compare(
            left: &Lane,
            right: &Lane,
            seen: &mut BTreeSet<(*const Lane, *const Lane)>,
        ) -> Ordering {
            if std::ptr::eq(left, right) || !seen.insert((left, right)) {
                // A non-equal pair would already have ended the comparison.
                return Ordering::Equal;
            }
            match (left, right) {
                (Lane::Decision(left), Lane::Decision(right)) => left
                    .predicate
                    .cmp(&right.predicate)
                    .then_with(|| compare(&left.no, &right.no, seen))
                    .then_with(|| compare(&left.yes, &right.yes, seen)),
                (Lane::Conjunction(left), Lane::Conjunction(right)) => left
                    .0
                    .iter()
                    .zip(right.0.iter())
                    .map(|(left, right)| compare(left, right, seen))
                    .find(|order| !order.is_eq())
                    .unwrap_or_else(|| left.0.len().cmp(&right.0.len())),
                (Lane::ReachPrefix(left), Lane::ReachPrefix(right)) => {
                    compare(&left.next, &right.next, seen)
                        .then_with(|| compare(&left.earlier, &right.earlier, seen))
                }
                (Lane::Returning(left), Lane::Returning(right)) => left.cmp(right),
                _ => variant(left).cmp(&variant(right)),
            }
        }
        compare(self, other, &mut BTreeSet::new())
    }

    /// A seal supplies explicit proof paths, not a circuit whose expansion
    /// can be exponential. Sharing between separate factors is harmless.
    pub(super) fn check_explicit_proof(&self) -> Result<(), InfrastructureFailure> {
        fn factor(lane: &Lane, seen: &mut BTreeSet<*const Decision>) -> bool {
            match lane {
                Lane::Bottom | Lane::Returning(_) => true,
                Lane::Decision(test) => {
                    seen.insert(Arc::as_ptr(test))
                        && factor(&test.no, seen)
                        && factor(&test.yes, seen)
                }
                Lane::Conjunction(_) | Lane::ReachPrefix(_) => false,
            }
        }
        fn walk(lane: &Lane, prefixes: &mut BTreeSet<*const ReachPrefix>) -> bool {
            match lane {
                Lane::Conjunction(factors) => factors
                    .0
                    .iter()
                    .all(|arm| factor(arm, &mut BTreeSet::new())),
                Lane::ReachPrefix(prefix) => {
                    prefixes.insert(Arc::as_ptr(prefix))
                        && walk(&prefix.earlier, prefixes)
                        && walk(&prefix.next, prefixes)
                }
                lane => factor(lane, &mut BTreeSet::new()),
            }
        }
        if walk(self, &mut BTreeSet::new()) {
            Ok(())
        } else {
            Err(allocation_error(
                "sealed proof requires explicit local guard paths",
            ))
        }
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

#[cfg(test)]
pub(crate) fn stacked_guard_diamonds(width: u32) -> Lane {
    let choose = |port, no, yes| {
        Lane::Decision(Arc::new(Decision {
            predicate: Predicate::Writable(PortId(port)),
            no,
            yes,
        }))
    };
    let mut suffix = Lane::Returning(Product::default());
    for level in (0..width).rev() {
        suffix = choose(
            2 * level,
            choose(2 * level + 1, suffix.clone(), Lane::Bottom),
            choose(2 * level + 1, Lane::Bottom, suffix),
        );
    }
    suffix
}

#[test]
fn authored_shared_suffixes_are_classified_without_guard_expansion() {
    for width in [4, 8, 12, 16] {
        let suffix = stacked_guard_diamonds(width);
        assert!(
            suffix.has_shared_authored_paths(),
            "{width} stacked diamonds"
        );
        assert!(suffix.check_explicit_proof().is_err());
    }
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
        let congruence = ProjectionCongruence::default();
        let mut agrees = |truth| {
            path.push((predicate, truth));
            let equivalent = lane_contains(&no, &yes, &congruence, path)
                && lane_contains(&yes, &no, &congruence, path);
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

    /// Required cubes are premises; at most one explicitly authored factor
    /// supplies the remaining paths. A free test in a required factor makes
    /// the certificate incomplete. Optional conditions can only lose
    /// authority at such a test. Never expand the product of factor paths.
    pub(super) fn walk_sealed(
        &self,
        congruence: &ProjectionCongruence,
        required: usize,
        visit: &mut impl FnMut(
            &[Literal],
            &[&'lane Lane],
            &GuardFacts,
        ) -> Result<(), InfrastructureFailure>,
    ) -> Result<(), InfrastructureFailure> {
        fn cube(mut lane: &Lane, path: &mut Vec<Literal>) -> bool {
            let start = path.len();
            while let Lane::Decision(test) = lane {
                let (truth, next) = match (&test.no, &test.yes) {
                    (Lane::Bottom, yes) => (true, yes),
                    (no, Lane::Bottom) => (false, no),
                    _ => {
                        path.truncate(start);
                        return false;
                    }
                };
                path.push((test.predicate, truth));
                lane = next;
            }
            true
        }

        fn project<'lane>(mut lane: &'lane Lane, facts: &GuardFacts) -> Option<&'lane Lane> {
            while let Lane::Decision(test) = lane {
                let truth = facts.meaning(test.predicate)?;
                lane = if truth { &test.yes } else { &test.no };
            }
            Some(lane)
        }

        if self.bottom(required) {
            return Ok(());
        }
        let mut path = Vec::new();
        let mut pivot = None;
        for (index, &lane) in self.lanes.iter().enumerate() {
            if index < required && cube(lane, &mut path) {
                continue;
            }
            if lane.head().is_none() {
                continue;
            }
            let mut nodes = 0;
            let _: Result<(), std::convert::Infallible> = lane.visit_nodes(
                &mut nodes,
                |nodes, _| {
                    *nodes += 1;
                    Ok(())
                },
                |_, _, _| Ok(()),
            );
            let rank = (index < required, nodes);
            if pivot.is_none_or(|(best, _)| rank > best) {
                pivot = Some((rank, lane));
            }
        }
        let mut leaves = Vec::with_capacity(self.lanes.len());
        let mut at_leaf = |path: &[Literal], _: &[&Lane], facts: &GuardFacts| {
            leaves.clear();
            let mut incomplete = false;
            for (index, &lane) in self.lanes.iter().enumerate() {
                increment_frontend_counter(FrontendCounter::BorrowAllocationFactorVisits);
                let leaf = project(lane, facts);
                if index < required {
                    if matches!(leaf, Some(Lane::Bottom)) {
                        return Ok(());
                    }
                    incomplete |= leaf.is_none();
                }
                leaves.push(leaf.unwrap_or(&Lane::Bottom));
            }
            if incomplete {
                return Err(allocation_error("sealed proof needs a joint guard factor"));
            }
            visit(path, &leaves, facts)
        };
        DecisionCursor::new(pivot.into_iter().map(|(_, lane)| lane)).walk(
            congruence,
            0,
            &mut path,
            &mut |_| Ok(None),
            &mut at_leaf,
        )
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
pub(super) fn align_factors(
    factors: &[&Lane],
    schema: Option<(&[EntryPort], &ProjectionCongruence)>,
) -> Vec<Vec<usize>> {
    align_observations(factors, schema, None, false)
}

pub(super) fn align_sealed_factors(
    factors: &[&Lane],
    schema: (&[EntryPort], &ProjectionCongruence),
) -> Vec<Vec<usize>> {
    align_observations(factors, Some(schema), None, true)
}

/// The trailing group member is a borrowed post observation, not a factor
/// that must be combined with the guard groups during shape validation.
pub(super) fn post_incidence(
    factors: &[&Lane],
    schema: (&[EntryPort], &ProjectionCongruence),
    post: &Post,
) -> Vec<usize> {
    align_observations(factors, Some(schema), Some(post), true)
        .into_iter()
        .find(|group| group.last() == Some(&factors.len()))
        .expect("the post has an incidence group")
}

fn align_observations(
    factors: &[&Lane],
    schema: Option<(&[EntryPort], &ProjectionCongruence)>,
    observed_post: Option<&Post>,
    sealed: bool,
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

    let count = factors.len() + usize::from(observed_post.is_some());
    if sealed {
        add_frontend_counter(FrontendCounter::BorrowAllocationFactorVisits, count);
    }
    let mut parents: Vec<_> = (0..count).collect();
    let mut owners = BTreeMap::new();
    let mut equality_owners = BTreeMap::new();
    let mut routes = Vec::new();
    for index in 0..count {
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
        if let Some(lane) = factors.get(index) {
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
                    Ok(())
                },
                |(own, routes), _, product| {
                    if ports.is_some() {
                        for component in product.components() {
                            own(FactorKey::Support(component.support));
                            for post in &component.alternatives {
                                visit_post(own, routes, post);
                            }
                        }
                    }
                    Ok(())
                },
            );
        } else if let Some(post) = observed_post {
            visit_post(&mut state.0, &mut state.1, post);
        }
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
        compose(upper)
            .zip(compose(lower))
            .is_some_and(|(upper, lower)| lane_contains(&upper, &lower, congruence, &mut path))
    })
}

pub(super) fn permission_covers<'a>(
    lower: &'a PermissionRequirement,
    upper: impl Iterator<Item = &'a PermissionRequirement> + Clone,
    ports: &[EntryPort],
    congruence: &ProjectionCongruence,
    sealed: bool,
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

    condition_clauses_cover(
        &factors,
        &clauses,
        guards.len() - 1,
        ports,
        congruence,
        sealed,
    )
}

pub(super) fn reach_covers(
    upper: &Lane,
    lower: &Lane,
    ports: &[EntryPort],
    congruence: &ProjectionCongruence,
) -> bool {
    reach_covers_with(upper, lower, ports, congruence, true)
}

fn reach_covers_with(
    upper: &Lane,
    lower: &Lane,
    ports: &[EntryPort],
    congruence: &ProjectionCongruence,
    sealed: bool,
) -> bool {
    if upper.structural_reach() == Some(true) || matches!(lower, Lane::Bottom) {
        return true;
    }
    let mut factors = lower.flat_factors();
    let lower_count = factors.len();
    upper.visit_factors(|factor| factors.push(factor));
    let mut clauses = vec![0; factors.len()];
    clauses[lower_count..].fill(1);
    condition_clauses_cover(&factors, &clauses, 1, ports, congruence, sealed)
}

fn condition_clauses_cover(
    factors: &[&Lane],
    clauses: &[usize],
    upper_count: usize,
    ports: &[EntryPort],
    congruence: &ProjectionCongruence,
    sealed: bool,
) -> bool {
    let mut coverage = ClauseCoverage::new(upper_count);
    for group in align_observations(factors, Some((ports, congruence)), None, sealed) {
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
            record_failure(&mut masks, failed, sealed);
            Ok(())
        };
        let walked = if sealed {
            cursor.walk_sealed(congruence, lower_count, &mut visit)
        } else {
            cursor.walk(
                congruence,
                lower_count,
                &mut Vec::new(),
                &mut |_| Ok(None),
                &mut visit,
            )
        };
        if walked.is_err() {
            return false;
        }
        if masks.is_empty() {
            return true; // This group makes the lower permission unreachable.
        }
        coverage.add_group(masks);
    }
    if sealed {
        coverage.covers_certificate()
    } else {
        coverage.covers_exact_transfer()
    }
}

/// In exact coverage a larger failure set subsumes a smaller one. The sealed
/// certificate needs no pairwise mask search; its worst case is a linear scan.
fn record_failure(masks: &mut Vec<Vec<usize>>, failed: Vec<usize>, sealed: bool) {
    if sealed {
        masks.push(failed);
    } else if !masks.iter().any(|mask| sorted_subset(&failed, mask)) {
        masks.retain(|mask| !sorted_subset(mask, &failed));
        masks.push(failed);
    }
}

/// Every feasible presentation must leave at least one common clause.
/// Independent groups with just one maximal failure set only mark the clauses
/// they can disprove, without copying the entire survivor set for each group.
pub(super) struct ClauseCoverage {
    failed: Vec<bool>,
    choices: Vec<Vec<Vec<usize>>>,
}

impl ClauseCoverage {
    pub(super) fn new(clauses: usize) -> Self {
        Self {
            failed: vec![false; clauses],
            choices: Vec::new(),
        }
    }

    pub(super) fn add_group(&mut self, mut masks: Vec<Vec<usize>>) {
        debug_assert!(!masks.is_empty());
        if masks.len() == 1 {
            for clause in masks.pop().expect("one maximal failure mask") {
                self.failed[clause] = true;
            }
        } else {
            self.choices.push(masks);
        }
    }

    /// Coverage by an arbitrary union of conjunctive witnesses is DNF
    /// tautology. A seal instead proves coverage in one obligation group:
    /// each of its cases keeps a *complete* witness that every other group
    /// always keeps. A universally surviving witness also suffices. This
    /// scans each represented failed-ID entry at most twice, never forming
    /// a new survivor state for a combination of cases.
    pub(super) fn covers_certificate(self) -> bool {
        const EXCLUDED: usize = usize::MAX;
        if self.choices.is_empty() {
            let survivor = self.failed.iter().position(|&failed| !failed);
            add_frontend_counter(
                FrontendCounter::BorrowAllocationJointBranches,
                survivor.map_or(self.failed.len(), |index| index + 1),
            );
            return survivor.is_some();
        }
        let mut threat: Vec<_> = self
            .failed
            .into_iter()
            .map(|failed| failed.then_some(EXCLUDED))
            .collect();
        add_frontend_counter(FrontendCounter::BorrowAllocationJointBranches, threat.len());
        for (group, masks) in self.choices.iter().enumerate() {
            for mask in masks {
                add_frontend_counter(FrontendCounter::BorrowAllocationJointBranches, mask.len());
                for &clause in mask {
                    let owner = &mut threat[clause];
                    *owner = Some(if owner.is_none_or(|earlier| earlier == group) {
                        group
                    } else {
                        EXCLUDED
                    });
                }
            }
        }
        let mut exclusive = vec![0; self.choices.len()];
        for group in threat.iter() {
            let Some(group) = *group else { return true };
            if group != EXCLUDED {
                exclusive[group] += 1;
            }
        }
        self.choices
            .into_iter()
            .zip(exclusive)
            .enumerate()
            .any(|(group, (masks, count))| {
                count != 0
                    && masks.iter().all(|mask| {
                        add_frontend_counter(
                            FrontendCounter::BorrowAllocationJointBranches,
                            mask.len() + 1,
                        );
                        mask.iter()
                            .filter(|&&clause| threat[clause] == Some(group))
                            .count()
                            < count
                    })
            })
    }

    // Retained transfer containment is still exact and is not seal admission.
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
                false,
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
            permission_covers(
                requirement,
                std::iter::empty(),
                &self.ports,
                &congruence,
                false,
            )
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
