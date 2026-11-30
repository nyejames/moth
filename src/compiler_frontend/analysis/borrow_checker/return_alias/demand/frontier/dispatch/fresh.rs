//! Keep retained storage attached to the selected donor witness, not its result ordinal.

use super::{DispatchRoute, ValueRef};
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::public_call_summary::{CallField, typed};
use std::collections::BTreeSet;
use typed::{CellPort, CellPost, Derivation, ObjectRef, Post, ReceiverDependency, ValueSource};

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(in super::super) struct FreshProof {
    pub(in super::super) site: usize,
    pub(in super::super) recurring: bool,
    pub(in super::super) value: ValueRef,
    pub(in super::super) storage: Post,
}

impl DispatchRoute<'_, '_, '_, '_> {
    pub(super) fn fresh(
        &mut self,
        post: &Post,
        value: &ValueRef,
        tail: &[CallField],
    ) -> Option<FreshProof> {
        let mut value = value;
        for &field in tail {
            let ValueSource::Allocation(object) = &value.source else {
                return None;
            };
            let cell = CellPort::Edge(object.clone(), field);
            let index = post
                .cells
                .binary_search_by(|(other, _)| other.cmp(&cell))
                .ok()?;
            let CellPost::Replace(values) = &post.cells[index].1 else {
                return None;
            };
            let [Some(child)] = values.as_slice() else {
                return None;
            };
            value = child;
        }
        let mut pending = Vec::new();
        let value = self.retained_value(value, &mut pending)?;
        let mut visited = BTreeSet::new();
        let mut storage = Post::default();
        while let Some(object) = pending.pop() {
            if !visited.insert(object.clone()) {
                continue;
            }
            let index = post
                .retained
                .binary_search_by(|(other, _)| other.cmp(&object))
                .ok()?;
            storage
                .retained
                .push((object.clone(), post.retained[index].1.clone()));
            for (cell, edit) in &post.cells {
                if !matches!(cell, CellPort::Edge(holder, _) if *holder == object) {
                    continue;
                }
                let CellPost::Replace(values) = edit else {
                    return None;
                };
                let mut rebased = Vec::with_capacity(values.len());
                for value in values {
                    rebased.push(match value {
                        Some(value) => Some(self.retained_value(value, &mut pending)?),
                        None => None,
                    });
                }
                rebased.sort_unstable();
                rebased.dedup();
                storage
                    .cells
                    .push((cell.clone(), CellPost::Replace(rebased)));
            }
            for (family, edit) in &post.families {
                if family.receiver != object {
                    continue;
                }
                use typed::FamilyPost::{Extend, ReplaceAll};
                let (Extend(members) | ReplaceAll(members)) = edit;
                let mut rebased = Vec::with_capacity(members.len());
                for (value, occurrence) in members {
                    rebased.push((self.retained_value(value, &mut pending)?, *occurrence));
                }
                rebased.sort_unstable();
                rebased.dedup();
                let edit = match edit {
                    Extend(_) => Extend(rebased),
                    ReplaceAll(_) => ReplaceAll(rebased),
                };
                storage.families.push((family.clone(), edit));
            }
            // An opaque descendant needs its own rebased typed clause, not
            // the containing fresh object's retained identity.
            if post
                .coverage
                .clauses()
                .iter()
                .any(|clause| match &clause.destination {
                    typed::OpaqueDestination::Location(typed::OutputPort::Cell(
                        CellPort::Edge(holder, _),
                    )) => *holder == object,
                    typed::OpaqueDestination::Location(typed::OutputPort::Family(family)) => {
                        family.receiver == object
                    }
                    _ => false,
                })
            {
                return None;
            }
        }
        storage.cells.sort_unstable();
        storage.families.sort_unstable();
        storage.retained.sort_unstable();
        let at = self.builder.snapshot.calls[self.position].site;
        let recurring = self
            .builder
            .transfer
            .recurring
            .contains(&crate::compiler_frontend::hir::ids::BlockId(at.0));
        Some(FreshProof {
            site: self.position,
            recurring,
            value,
            storage,
        })
    }

    fn retained_value(
        &mut self,
        value: &ValueRef,
        pending: &mut Vec<ObjectRef>,
    ) -> Option<ValueRef> {
        let mut value = value.clone();
        let object = match &mut value.source {
            ValueSource::Allocation(ObjectRef::Entry(port)) => {
                *port = self.port(*port)?;
                None
            }
            ValueSource::Allocation(object) => {
                pending.push(object.clone());
                Some(object.clone())
            }
            _ => return self.value(value),
        };
        match &mut value.access.derived_from {
            Some(Derivation::Entry(port)) => *port = self.port(*port)?,
            Some(Derivation::Retained(object)) => pending.push(object.as_ref().clone()),
            None => {}
        }
        for loan in &mut value.dependencies {
            match loan {
                ReceiverDependency::Known(objects) => {
                    for object in &mut *objects {
                        match object {
                            ObjectRef::Entry(port) => *port = self.port(*port)?,
                            _ => pending.push(object.clone()),
                        }
                    }
                    objects.sort_unstable();
                    objects.dedup();
                }
                ReceiverDependency::Unresolved(bound) => self.bound(bound)?,
            }
        }
        value.dependencies.sort_unstable();
        value.dependencies.dedup();
        if let Some(object) = object {
            value.source = ValueSource::Allocation(object);
        }
        Some(value)
    }
}

pub(in super::super) fn retained_identity<'a>(
    object: &'a ObjectRef,
    witness: Option<&'a CanonicalTypeIdentity>,
) -> Option<&'a CanonicalTypeIdentity> {
    match object {
        ObjectRef::Exact(_) => witness,
        ObjectRef::RoutedFamily(_, identity) | ObjectRef::Family(_, identity) => Some(identity),
        ObjectRef::Entry(_) => None,
    }
}
