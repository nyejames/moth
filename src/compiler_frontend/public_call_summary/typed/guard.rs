//! Symbolic entry guards: role, permission and identity implications.

use super::super::CallField;
use super::{EntryPort, PortId};
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::{FrontendCounter, add_frontend_counter};
use std::collections::{BTreeMap, btree_map::Entry};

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

    pub(super) fn visit_ports(self, visit: &mut impl FnMut(PortId)) {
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ProjectionCongruence {
    projections: BTreeMap<(PortId, CallField), Projection>,
    origins: BTreeMap<PortId, (PortId, CallField, Option<PortId>)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Projection {
    cell: Option<PortId>,
    incoming: Option<PortId>,
}

#[derive(Default)]
struct ProjectionWork {
    holders: BTreeMap<PortId, BTreeMap<CallField, Projection>>,
    incoming: BTreeMap<PortId, PortId>,
    pending: Vec<(IdentityKind, PortId, PortId)>,
    #[cfg(feature = "benchmark_counters")]
    adjacency_visits: usize,
}

impl ProjectionWork {
    fn add_holder(
        &mut self,
        congruence: &ProjectionCongruence,
        source: PortId,
        leader: PortId,
        facts: &GuardFacts,
    ) {
        let routes = congruence
            .projections
            .range((source, CallField::Field(0))..)
            .take_while(|&(&(holder, _), _)| holder == source);
        for (&(_, field), &route) in routes {
            #[cfg(feature = "benchmark_counters")]
            {
                self.adjacency_visits += 1;
            }
            self.add_route(leader, field, route, facts);
        }
    }

    fn bind_cell(&mut self, cell: PortId, incoming: PortId) {
        let first = *self.incoming.entry(cell).or_insert(incoming);
        if first != incoming {
            self.pending
                .push((IdentityKind::Allocation, first, incoming));
        }
    }

    fn add_route(
        &mut self,
        holder: PortId,
        field: CallField,
        route: Projection,
        facts: &GuardFacts,
    ) {
        let existing = self
            .holders
            .entry(holder)
            .or_default()
            .entry(field)
            .or_default();
        if let Some(cell) = route.cell {
            let first = *existing.cell.get_or_insert(cell);
            if first != cell {
                self.pending.push((IdentityKind::Cell, first, cell));
            }
        }
        if let Some(incoming) = route.incoming {
            let first = *existing.incoming.get_or_insert(incoming);
            if first != incoming {
                self.pending
                    .push((IdentityKind::Allocation, first, incoming));
            }
        }
        // A holder group can acquire its cell and incoming value through
        // separate declared routes.
        if let (Some(cell), Some(incoming)) = (existing.cell, existing.incoming) {
            self.bind_cell(facts.representative(IdentityKind::Cell, cell), incoming);
        }
    }
}

impl ProjectionCongruence {
    pub(crate) fn empty() -> &'static Self {
        static EMPTY: ProjectionCongruence = ProjectionCongruence {
            projections: BTreeMap::new(),
            origins: BTreeMap::new(),
        };
        &EMPTY
    }

    pub(crate) fn new(ports: &[EntryPort]) -> Self {
        if !ports.iter().any(|port| match port {
            EntryPort::Value { path, .. } => !path.is_empty(),
            EntryPort::Edge(_, field) => !field.is_collapsed(),
            _ => false,
        }) {
            return Self::default();
        }
        let named = |path: &[CallField]| !path.iter().any(|field| field.is_collapsed());
        let mut relations = Self::default();
        let mut values = BTreeMap::new();
        for (index, port) in ports.iter().enumerate() {
            match port {
                EntryPort::Value { parameter, path } if named(path) => {
                    values.insert((*parameter, &path[..]), PortId(index as u32));
                }
                EntryPort::Edge(holder, field) if !field.is_collapsed() => {
                    if matches!(ports.get(holder.0 as usize),
                        Some(EntryPort::Value { path, .. }) if named(path))
                    {
                        relations
                            .projections
                            .entry((*holder, *field))
                            .or_default()
                            .cell = Some(PortId(index as u32));
                    }
                }
                _ => {}
            }
        }
        for ((parameter, path), incoming) in &values {
            if let Some((&field, prefix)) = path.split_last()
                && let Some(&holder) = values.get(&(*parameter, prefix))
            {
                relations
                    .projections
                    .entry((holder, field))
                    .or_default()
                    .incoming = Some(*incoming);
            }
        }
        for (&(holder, field), projection) in &relations.projections {
            if let Some(cell) = projection.cell {
                relations.origins.insert(cell, (holder, field, Some(cell)));
            }
            if let Some(incoming) = projection.incoming {
                relations
                    .origins
                    .insert(incoming, (holder, field, projection.cell));
            }
        }
        relations
    }

    pub(crate) fn value_projections(
        &self,
    ) -> impl Iterator<Item = (PortId, CallField, PortId)> + '_ {
        self.projections
            .iter()
            .filter_map(|(&(holder, field), route)| {
                route.incoming.map(|value| (holder, field, value))
            })
    }

    fn cell_value(&self, cell: PortId) -> Option<PortId> {
        let &(holder, field, declared_cell) = self.origins.get(&cell)?;
        if declared_cell != Some(cell) {
            return None;
        }
        self.projections[&(holder, field)].incoming
    }

    pub(crate) fn visit_ancestry(
        &self,
        mut port: PortId,
        mut visit: impl FnMut(IdentityKind, PortId),
    ) {
        while let Some(&(holder, _, cell)) = self.origins.get(&port) {
            if let Some(cell) = cell {
                visit(IdentityKind::Cell, cell);
            }
            visit(IdentityKind::Allocation, holder);
            port = holder;
        }
    }

    pub(crate) fn close(&self, path: &[Literal]) -> Option<GuardFacts> {
        let mut facts = GuardFacts::from_literals(path.iter().copied())?;
        if self.projections.len() < 2
            || !facts
                .parents
                .keys()
                .any(|(kind, _)| *kind != IdentityKind::Wrapper)
        {
            return Some(facts);
        }

        let mut work = ProjectionWork::default();
        // Only named routes leaving an active equality class can imply
        // anything. Leave singleton buckets in the declaration until a
        // projected equality reaches them.
        for (&(kind, member), _) in facts.parents.range((IdentityKind::Cell, PortId(0))..) {
            let leader = facts.representative(kind, member);
            match kind {
                IdentityKind::Cell => {
                    if let Some(value) = self.cell_value(member) {
                        work.bind_cell(leader, value);
                    }
                }
                IdentityKind::Allocation => work.add_holder(self, member, leader, &facts),
                IdentityKind::Wrapper => unreachable!("wrappers do not project a named field"),
            }
        }
        while let Some((kind, left, right)) = work.pending.pop() {
            let Some((leader, absorbed)) = facts.merge(kind, left, right) else {
                continue;
            };
            // Only the absorbed class's projection bucket changes key.
            match kind {
                IdentityKind::Allocation => {
                    if !work.holders.contains_key(&leader) {
                        work.add_holder(self, leader, leader, &facts);
                    }
                    if let Some(routes) = work.holders.remove(&absorbed) {
                        for (field, route) in routes {
                            work.add_route(leader, field, route, &facts);
                        }
                    } else {
                        work.add_holder(self, absorbed, leader, &facts);
                    }
                }
                IdentityKind::Cell => {
                    if !work.incoming.contains_key(&leader)
                        && let Some(value) = self.cell_value(leader)
                    {
                        work.bind_cell(leader, value);
                    }
                    if let Some(incoming) = work
                        .incoming
                        .remove(&absorbed)
                        .or_else(|| self.cell_value(absorbed))
                    {
                        work.bind_cell(leader, incoming);
                    }
                }
                IdentityKind::Wrapper => unreachable!("wrappers do not project a named field"),
            }
        }
        #[cfg(feature = "benchmark_counters")]
        if work.adjacency_visits != 0 {
            add_frontend_counter(
                FrontendCounter::BorrowProjectionAdjacencyVisits,
                work.adjacency_visits,
            );
        }
        facts
            .unequal
            .iter()
            .all(|&(kind, left, right)| {
                facts.representative(kind, left) != facts.representative(kind, right)
            })
            .then_some(facts)
    }
}

/// Equality stays separated by object kind. A different parameter spelling
/// is never, on its own, a disequality.
#[derive(Default)]
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub(crate) struct GuardFacts {
    parents: BTreeMap<(IdentityKind, PortId), PortId>,
    unequal: Vec<(IdentityKind, PortId, PortId)>,
    pub(super) roles: BTreeMap<PortId, u8>,
    pub(super) access: BTreeMap<Predicate, bool>,
}

enum GuardUndo {
    Merge {
        kind: IdentityKind,
        leader: PortId,
        absorbed: PortId,
        inserted_leader: bool,
        previous_parent: Option<PortId>,
    },
    Disequality,
    Role(PortId, Option<u8>),
    Access(Predicate),
}

impl GuardFacts {
    pub(super) fn under(path: &[Literal]) -> Self {
        Self::from_literals(path.iter().copied()).expect("feasible schema-free guard path")
    }

    fn from_literals(literals: impl IntoIterator<Item = Literal>) -> Option<Self> {
        let mut facts = Self::default();
        for literal in literals {
            if !facts.assume(literal) {
                return None;
            }
        }
        Some(facts)
    }

    pub(crate) fn representative(&self, kind: IdentityKind, mut port: PortId) -> PortId {
        while let Some(&parent) = self.parents.get(&(kind, port)) {
            if parent == port {
                break;
            }
            port = parent;
        }
        port
    }

    pub(crate) fn links(&self) -> impl Iterator<Item = (IdentityKind, PortId, PortId)> + '_ {
        self.parents.iter().filter_map(|(&(kind, child), &parent)| {
            (child != parent).then_some((kind, child, parent))
        })
    }

    /// `(member, leader)` for every member of each non-singleton allocation class.
    pub(crate) fn allocation_members(&self) -> impl Iterator<Item = (PortId, PortId)> + '_ {
        self.parents
            .range((IdentityKind::Allocation, PortId(0))..)
            .map(|(&(_, member), _)| {
                (
                    member,
                    self.representative(IdentityKind::Allocation, member),
                )
            })
    }

    fn merge(
        &mut self,
        kind: IdentityKind,
        left: PortId,
        right: PortId,
    ) -> Option<(PortId, PortId)> {
        let (leader, absorbed) = self.ordered_roots(kind, left, right);
        if leader == absorbed {
            return None;
        }
        self.link_roots(kind, leader, absorbed);
        Some((leader, absorbed))
    }

    fn ordered_roots(&self, kind: IdentityKind, left: PortId, right: PortId) -> (PortId, PortId) {
        let left = self.representative(kind, left);
        let right = self.representative(kind, right);
        (left.min(right), left.max(right))
    }

    fn link_roots(
        &mut self,
        kind: IdentityKind,
        leader: PortId,
        absorbed: PortId,
    ) -> (bool, Option<PortId>) {
        let inserted_leader = match self.parents.entry((kind, leader)) {
            Entry::Vacant(entry) => {
                entry.insert(leader);
                true
            }
            Entry::Occupied(_) => false,
        };
        let previous_parent = self.parents.insert((kind, absorbed), leader);
        (inserted_leader, previous_parent)
    }

    fn role_bit(role: Role) -> u8 {
        1 << role as u8
    }

    pub(crate) fn meaning(&self, predicate: Predicate) -> Option<bool> {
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
        self.add_undecided((predicate, holds));
        true
    }

    fn add_undecided(&mut self, (predicate, holds): Literal) -> GuardUndo {
        match predicate {
            Predicate::Equal(kind, left, right) if holds => {
                let (leader, absorbed) = self.ordered_roots(kind, left, right);
                debug_assert_ne!(leader, absorbed);
                let (inserted_leader, previous_parent) = self.link_roots(kind, leader, absorbed);
                GuardUndo::Merge {
                    kind,
                    leader,
                    absorbed,
                    inserted_leader,
                    previous_parent,
                }
            }
            Predicate::Equal(kind, left, right) => {
                self.unequal.push((kind, left, right));
                GuardUndo::Disequality
            }
            Predicate::Role(port, role) => {
                let bit = Self::role_bit(role);
                let mask = if holds { bit } else { !bit };
                let previous = match self.roles.entry(port) {
                    Entry::Occupied(mut entry) => {
                        let previous = *entry.get();
                        *entry.get_mut() &= mask;
                        Some(previous)
                    }
                    Entry::Vacant(entry) => {
                        entry.insert(0b111 & mask);
                        None
                    }
                };
                GuardUndo::Role(port, previous)
            }
            _ => {
                self.access.insert(predicate, holds);
                GuardUndo::Access(predicate)
            }
        }
    }

    /// Extend a schema-free prefix after `meaning` returned `None`. Either
    /// truth remains feasible. Undo only this arm's changes on normal return.
    pub(super) fn with_undecided<R>(
        &mut self,
        literal: Literal,
        walk: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let undo = self.add_undecided(literal);
        let result = walk(self);
        match undo {
            GuardUndo::Merge {
                kind,
                leader,
                absorbed,
                inserted_leader,
                previous_parent,
            } => {
                if let Some(previous) = previous_parent {
                    self.parents.insert((kind, absorbed), previous);
                } else {
                    self.parents.remove(&(kind, absorbed));
                }
                if inserted_leader {
                    self.parents.remove(&(kind, leader));
                }
            }
            GuardUndo::Disequality => {
                self.unequal.pop();
            }
            GuardUndo::Role(port, Some(previous)) => {
                self.roles.insert(port, previous);
            }
            GuardUndo::Role(port, None) => {
                self.roles.remove(&port);
            }
            GuardUndo::Access(predicate) => {
                self.access.remove(&predicate);
            }
        }
        result
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Guard(pub(super) Vec<Literal>);

impl Guard {
    pub(crate) fn literals(&self) -> &[Literal] {
        &self.0
    }

    pub(crate) fn new(literals: impl IntoIterator<Item = Literal>) -> Option<Self> {
        let facts = GuardFacts::from_literals(literals)?;
        let mut normalised = Vec::new();
        for (kind, port, _) in facts.links() {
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

    /// This guard without the test at `index`, and one guard for each other outcome of that test.
    ///
    /// The shorter guard covers exactly the entries that this guard and those others cover
    /// between them.
    pub(crate) fn without_test(&self, index: usize) -> (Self, impl Iterator<Item = Self> + '_) {
        let (test, truth) = self.0[index];
        let others = match test {
            Predicate::Role(port, role) if truth => {
                [Role::Slot, Role::WholeAlias, Role::ProjectedAlias]
                    .into_iter()
                    .filter(move |&other| other != role)
                    .map(move |other| (Predicate::Role(port, other), true))
                    .collect()
            }
            _ => vec![(test, !truth)],
        };
        let mut rest = self.0.clone();
        rest.remove(index);
        let siblings = others.into_iter().map(move |literal| {
            let mut sibling = self.0.clone();
            sibling[index] = literal;
            sibling.sort_unstable();
            Self(sibling)
        });
        (Self(rest), siblings)
    }
}
