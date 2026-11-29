//! Symbolic entry guards: role, permission and identity implications.

use super::PortId;
use std::collections::BTreeMap;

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

/// Equality is closed separately for each kind of object. A different parameter
/// spelling is never, on its own, a disequality.
#[derive(Default)]
pub(super) struct GuardFacts {
    pub(super) parents: BTreeMap<(IdentityKind, PortId), PortId>,
    unequal: Vec<(IdentityKind, PortId, PortId)>,
    pub(super) roles: BTreeMap<PortId, u8>,
    pub(super) access: BTreeMap<Predicate, bool>,
}

impl GuardFacts {
    pub(super) fn under(path: &[Literal]) -> Self {
        let mut facts = Self::default();
        for &literal in path {
            facts.assume(literal);
        }
        facts
    }

    pub(super) fn representative(&self, kind: IdentityKind, mut port: PortId) -> PortId {
        while let Some(&parent) = self.parents.get(&(kind, port)) {
            port = parent;
        }
        port
    }

    fn role_bit(role: Role) -> u8 {
        1 << role as u8
    }

    pub(super) fn meaning(&self, predicate: Predicate) -> Option<bool> {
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

    pub(super) fn assume(&mut self, (predicate, holds): Literal) -> bool {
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
pub(crate) struct Guard(pub(super) Vec<Literal>);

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
