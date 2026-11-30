//! Compare declared authority with a delivered post in one presentation.
//! This is intentionally not transfer containment: a first delivery may omit
//! a permitted edit, but a later delivery must still contain its old effects.

use super::super::super::sorted_subset;
use super::super::guard::{GuardFacts, IdentityKind};
use super::super::lane::Component;
use super::super::validation::Shape;
use super::super::{
    BindingPost, CellPort, CellPost, EntryPort, FamilyPort, FamilyPost, ObjectRef, OpaqueClause,
    OpaqueDestination, OpaqueSource, OutputPort, PermissionTarget, Post, ReceiverDependency,
    RetainedRoute, ScalarSource, ScalarSourceBound, ValueRef, ValueSource,
};
use super::BoundaryWitness;
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};
use std::cell::OnceCell;
use std::collections::BTreeMap;

pub(super) fn permission_target_covers(upper: &PermissionTarget, lower: &PermissionTarget) -> bool {
    match (upper, lower) {
        (PermissionTarget::Reach(upper), PermissionTarget::Reach(lower)) => {
            upper.covers_exact_routes(lower)
        }
        _ => upper == lower,
    }
}

pub(super) struct WitnessMatch<'a> {
    ports: &'a [EntryPort],
    facts: &'a GuardFacts,
    cells: OnceCell<BTreeMap<CellPort, CellPort>>,
}

impl<'a> WitnessMatch<'a> {
    pub(super) fn new(ports: &'a [EntryPort], facts: &'a GuardFacts) -> Self {
        Self {
            ports,
            facts,
            cells: OnceCell::new(),
        }
    }

    /// Partition this guard leaf by one explicit component's alternatives.
    /// A witness in any case must also cover every alternative of every
    /// other component. No tuples of independently varying alternatives are
    /// materialised; allowing more than one deciding component is the same
    /// disjunctive coverage problem as allowing several obligation groups.
    pub(super) fn visit_obligations(
        &self,
        components: &[&Component],
        witnesses: &[BoundaryWitness],
        live: &mut Vec<usize>,
        mut visit: impl FnMut(&[usize]),
    ) {
        let pivot = components
            .iter()
            .position(|component| component.alternatives.len() > 1)
            .unwrap_or(0);
        for (index, component) in components.iter().enumerate() {
            if index == pivot {
                continue;
            }
            for post in &component.alternatives {
                self.filter_witnesses(post, witnesses, live);
            }
        }
        if let [post] = components[pivot].alternatives.as_slice() {
            self.filter_witnesses(post, witnesses, live);
            visit(live);
            return;
        }
        let mut selected = Vec::new();
        for post in &components[pivot].alternatives {
            selected.clone_from(live);
            self.filter_witnesses(post, witnesses, &mut selected);
            visit(&selected);
        }
    }

    fn filter_witnesses(&self, post: &Post, witnesses: &[BoundaryWitness], live: &mut Vec<usize>) {
        increment_frontend_counter(FrontendCounter::BorrowAllocationJointBranches);
        if post != &Post::default() {
            live.retain(|&index| {
                witnesses
                    .get(index)
                    .is_some_and(|upper| self.covers_post(&upper.post, post))
            });
        }
    }

    pub(super) fn covers_post(&self, upper: &Post, lower: &Post) -> bool {
        increment_frontend_counter(FrontendCounter::BorrowAllocationWitnessAttempts);
        upper == lower
            || (sorted_subset(&lower.retained, &upper.retained)
                && lower.results.iter().all(|(slot, value)| {
                    upper
                        .results
                        .binary_search_by_key(slot, |(slot, _)| *slot)
                        .is_ok_and(|index| self.value(&upper.results[index].1, value))
                })
                && lower.bindings.iter().all(|(object, edit)| {
                    upper.bindings.iter().any(|(other, allowed)| {
                        self.object(other, object, IdentityKind::Wrapper)
                            && self.binding(allowed, edit)
                    })
                })
                && lower.cells.iter().all(|(cell, edit)| {
                    upper.cells.iter().any(|(other, allowed)| {
                        self.cell(other, cell) && self.cell_edit(allowed, edit)
                    })
                })
                && lower.families.iter().all(|(family, edit)| {
                    upper.families.iter().any(|(other, allowed)| {
                        self.family(other, family) && self.family_edit(allowed, edit)
                    })
                })
                && lower.coverage.clauses().iter().all(|clause| {
                    upper
                        .coverage
                        .clauses()
                        .iter()
                        .any(|allowed| self.opaque(allowed, clause))
                }))
    }

    // As in Shape's location canonicalisation, identity is used only for
    // physical destinations: a wrapper, or a receiver plus its selector.
    fn object(&self, left: &ObjectRef, right: &ObjectRef, kind: IdentityKind) -> bool {
        match (left, right) {
            (ObjectRef::Entry(left), ObjectRef::Entry(right)) => {
                left == right
                    || self.facts.representative(kind, *left)
                        == self.facts.representative(kind, *right)
            }
            _ => left == right,
        }
    }

    fn cell(&self, left: &CellPort, right: &CellPort) -> bool {
        // A concrete terminal write to a slot can retain lookup loans, while
        // a direct slot edit does not. Named opaque destinations only use the
        // physical cells and may match either spelling.
        if matches!(
            (left, right),
            (CellPort::Terminal(_), CellPort::Slot(_)) | (CellPort::Slot(_), CellPort::Terminal(_))
        ) {
            return false;
        }
        self.same_cell_location(left, right)
    }

    fn same_cell_location(&self, left: &CellPort, right: &CellPort) -> bool {
        if left == right {
            return true;
        }
        let equivalents = self
            .cells
            .get_or_init(|| Shape::cell_equivalences(self.ports, self.facts));
        Shape::canonical_cell_location(left.clone(), self.facts, equivalents)
            == Shape::canonical_cell_location(right.clone(), self.facts, equivalents)
    }

    fn family(&self, left: &FamilyPort, right: &FamilyPort) -> bool {
        left.selector == right.selector
            && self.object(&left.receiver, &right.receiver, IdentityKind::Allocation)
    }

    fn dependencies(upper: &[ReceiverDependency], lower: &[ReceiverDependency]) -> bool {
        fn covers(upper: &ReceiverDependency, lower: &ReceiverDependency) -> bool {
            match (upper, lower) {
                (ReceiverDependency::Unresolved(upper), ReceiverDependency::Unresolved(lower)) => {
                    upper.covers_exact_routes(lower)
                }
                _ => upper == lower,
            }
        }

        upper == lower
            || (lower
                .iter()
                .all(|dependency| upper.iter().any(|allowed| covers(allowed, dependency)))
                && upper
                    .iter()
                    .all(|allowed| lower.iter().any(|dependency| covers(allowed, dependency))))
    }

    fn value(&self, upper: &ValueRef, lower: &ValueRef) -> bool {
        if upper == lower {
            return true;
        }
        // Transport copies route state as well as the payload: equal
        // allocations need not carry the same access, derivation or loans.
        if upper.access != lower.access
            || !Self::dependencies(&upper.dependencies, &lower.dependencies)
        {
            return false;
        }
        match (&upper.source, &lower.source) {
            (
                ValueSource::Scalar(ScalarSource::Unresolved(ScalarSourceBound::Values(upper))),
                ValueSource::Scalar(ScalarSource::Unresolved(ScalarSourceBound::Values(lower))),
            ) => sorted_subset(lower, upper),
            (
                ValueSource::Scalar(ScalarSource::Unresolved(ScalarSourceBound::Reach(upper))),
                ValueSource::Scalar(ScalarSource::Unresolved(ScalarSourceBound::Reach(lower))),
            ) => upper.covers_exact_routes(lower),
            (upper, lower) => upper == lower,
        }
    }

    fn binding(&self, upper: &BindingPost, lower: &BindingPost) -> bool {
        let route = |upper: &RetainedRoute, lower: &RetainedRoute| {
            upper.access == lower.access
                && Self::dependencies(&upper.dependencies, &lower.dependencies)
        };
        match (upper, lower) {
            (BindingPost::Link(upper, authored), BindingPost::Link(lower, actual)) => {
                upper == lower && route(authored, actual)
            }
            (BindingPost::Projected(upper, authored), BindingPost::Projected(lower, actual)) => {
                upper == lower && route(authored, actual)
            }
            (BindingPost::OwnSlot, BindingPost::OwnSlot) => true,
            _ => false,
        }
    }

    fn cell_edit(&self, upper: &CellPost, lower: &CellPost) -> bool {
        let (upper, lower) = match (upper, lower) {
            (CellPost::Replace(a), CellPost::Replace(b) | CellPost::WeakJoin(b))
            | (CellPost::WeakJoin(a), CellPost::WeakJoin(b)) => (a, b),
            _ => return false,
        };
        lower.iter().all(|value| {
            upper.iter().any(|allowed| match (allowed, value) {
                (Some(upper), Some(lower)) => self.value(upper, lower),
                (None, None) => true,
                _ => false,
            })
        })
    }

    fn family_edit(&self, upper: &FamilyPost, lower: &FamilyPost) -> bool {
        let (upper, lower) = match (upper, lower) {
            (FamilyPost::Extend(a), FamilyPost::Extend(b))
            | (FamilyPost::ReplaceAll(a), FamilyPost::ReplaceAll(b)) => (a, b),
            _ => return false,
        };
        lower.iter().all(|(value, occurrence)| {
            upper
                .iter()
                .any(|(allowed, maximum)| maximum >= occurrence && self.value(allowed, value))
        })
    }

    fn opaque(&self, upper: &OpaqueClause, lower: &OpaqueClause) -> bool {
        let destination = match (&upper.destination, &lower.destination) {
            (OpaqueDestination::Location(upper), OpaqueDestination::Location(lower)) => {
                match (upper, lower) {
                    (OutputPort::Binding(a), OutputPort::Binding(b)) => {
                        self.object(a, b, IdentityKind::Wrapper)
                    }
                    (OutputPort::Cell(a), OutputPort::Cell(b)) => self.same_cell_location(a, b),
                    (OutputPort::Family(a), OutputPort::Family(b)) => self.family(a, b),
                    _ => upper == lower,
                }
            }
            (OpaqueDestination::WritableReach(upper), OpaqueDestination::WritableReach(lower)) => {
                upper.covers_exact_routes(lower)
            }
            (
                OpaqueDestination::WritableReach(bound),
                OpaqueDestination::Location(OutputPort::Cell(CellPort::Terminal(port))),
            )
            | (
                OpaqueDestination::Location(OutputPort::Cell(CellPort::Terminal(port))),
                OpaqueDestination::WritableReach(bound),
            ) => {
                // The ABI layout check validates the bound's type even when
                // only the other spelling names the terminal directly.
                bound.terminal_cell().is_some_and(|(root, _)| root == *port)
            }
            _ => false,
        };
        destination
            && upper.access == lower.access
            && Self::opaque_sources(&upper.sources.values, &lower.sources.values)
            && Self::opaque_sources(&upper.sources.dependencies, &lower.sources.dependencies)
            && sorted_subset(&lower.sources.links, &upper.sources.links)
            && Self::dependencies(&upper.sources.loans, &lower.sources.loans)
    }

    fn opaque_sources(upper: &[OpaqueSource], lower: &[OpaqueSource]) -> bool {
        // These coordinates select captured routes (including their loans and
        // access), not just the allocation compared by an equality guard.
        lower.iter().all(|source| match source {
            OpaqueSource::Value(_) => upper.binary_search(source).is_ok(),
            // A typed bound denotes a Cartesian product. Do not pool roots
            // and types from separate certificates, or move across tags.
            OpaqueSource::Reach(bound) => bound.roots.iter().all(|&root| {
                bound.types.iter().all(|ty| {
                    upper.iter().any(|allowed| {
                        matches!(allowed, OpaqueSource::Reach(allowed)
                        if allowed.region == bound.region
                            && allowed.includes_pair(root, ty))
                    })
                })
            }),
        })
    }
}
