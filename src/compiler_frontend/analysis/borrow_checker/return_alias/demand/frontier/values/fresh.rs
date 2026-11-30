//! Name one retained allocation at its first surviving boundary coordinate.

use super::super::dispatch::{FreshProof, retained_identity};
use crate::compiler_frontend::analysis::borrow_checker::return_alias::export::extend_export_port;
use crate::compiler_frontend::analysis::borrow_checker::return_alias::index::IndexedSite;
use crate::compiler_frontend::hir::ids::HirValueId;
use crate::compiler_frontend::public_call_summary::typed::{
    CellPort, CellPost, Derivation, ExportPort, FamilyPost, ObjectRef, Post, ReceiverDependency,
    StorageKind, ValueRef, ValueSource,
};
use std::collections::BTreeMap;

#[derive(Default)]
pub(in super::super) struct FreshAnchors {
    calls: BTreeMap<(usize, ObjectRef), ObjectRef>,
    pub(super) native: BTreeMap<(IndexedSite, HirValueId), ValueRef>,
}

impl FreshAnchors {
    pub(super) fn publish(
        &mut self,
        proof: &FreshProof,
        anchor: ExportPort,
        post: &mut Post,
    ) -> Option<ValueRef> {
        self.value(proof, &proof.value, anchor, post)
    }

    fn value(
        &mut self,
        proof: &FreshProof,
        value: &ValueRef,
        anchor: ExportPort,
        post: &mut Post,
    ) -> Option<ValueRef> {
        let mut value = value.clone();
        if let ValueSource::Allocation(object) = &mut value.source
            && !matches!(object, ObjectRef::Entry(_))
        {
            *object = self.object(proof, object, anchor, post)?;
        }
        if let Some(Derivation::Retained(object)) = &mut value.access.derived_from {
            let rebased = self.calls.get(&(proof.site, object.as_ref().clone()))?;
            if object.as_ref() != rebased {
                *object = rebased.clone().into();
            }
        }
        for dependency in &mut value.dependencies {
            if let ReceiverDependency::Known(objects) = dependency {
                for object in &mut *objects {
                    if !matches!(object, ObjectRef::Entry(_)) {
                        *object = self.calls.get(&(proof.site, object.clone()))?.clone();
                    }
                }
                objects.sort_unstable();
                objects.dedup();
            }
        }
        value.dependencies.sort_unstable();
        value.dependencies.dedup();
        Some(value)
    }

    fn object(
        &mut self,
        proof: &FreshProof,
        object: &ObjectRef,
        anchor: ExportPort,
        post: &mut Post,
    ) -> Option<ObjectRef> {
        let key = (proof.site, object.clone());
        if let Some(anchor) = self.calls.get(&key) {
            return Some(anchor.clone());
        }
        let index = proof
            .storage
            .retained
            .binary_search_by(|(candidate, _)| candidate.cmp(object))
            .ok()?;
        let identity = retained_identity(object, proof.storage.retained[index].1.as_ref())?;
        let route = match &anchor {
            ExportPort::Result(path) => path.path.as_slice(),
            ExportPort::Cell(path) | ExportPort::RetainedSlot(path) => path.path.as_ref(),
            ExportPort::Binding(_) | ExportPort::PrivateTerminal(_) => return None,
        };
        let (named, witness) = match object {
            ObjectRef::RoutedFamily(..) => (
                ObjectRef::RoutedFamily(anchor.clone(), identity.clone()),
                None,
            ),
            ObjectRef::Family(StorageKind::Allocation, _) => (object.clone(), None),
            ObjectRef::Exact(_) if route.iter().any(|selector| selector.is_collapsed()) => (
                ObjectRef::RoutedFamily(anchor.clone(), identity.clone()),
                None,
            ),
            ObjectRef::Exact(_) if proof.recurring => (
                ObjectRef::Family(StorageKind::Allocation, identity.clone()),
                None,
            ),
            ObjectRef::Exact(_) => (ObjectRef::Exact(anchor.clone()), Some(identity.clone())),
            _ => return None,
        };
        self.calls.insert(key, named.clone());
        post.retained.push((named.clone(), witness));
        for (cell, edit) in &proof.storage.cells {
            let CellPort::Edge(holder, selector) = cell else {
                continue;
            };
            if holder != object {
                continue;
            }
            let CellPost::Replace(values) = edit else {
                return None;
            };
            let child_anchor = extend_export_port(anchor.clone(), *selector);
            let mut rebased = Vec::with_capacity(values.len());
            for value in values {
                rebased.push(match value {
                    Some(value) => Some(self.value(proof, value, child_anchor.clone(), post)?),
                    None => None,
                });
            }
            rebased.sort_unstable();
            rebased.dedup();
            post.cells.push((
                CellPort::Edge(named.clone(), *selector),
                CellPost::retained_contents(&named, rebased),
            ));
        }
        for (family, edit) in &proof.storage.families {
            if &family.receiver != object {
                continue;
            }
            let (FamilyPost::Extend(members) | FamilyPost::ReplaceAll(members)) = edit;
            let child_anchor = extend_export_port(anchor.clone(), family.selector);
            let mut rebased = Vec::with_capacity(members.len());
            for (value, occurrence) in members {
                rebased.push((
                    self.value(proof, value, child_anchor.clone(), post)?,
                    *occurrence,
                ));
            }
            rebased.sort_unstable();
            rebased.dedup();
            let edit = if named.is_family() {
                FamilyPost::Extend(rebased)
            } else {
                FamilyPost::ReplaceAll(rebased)
            };
            let mut family = family.clone();
            family.receiver = named.clone();
            post.families.push((family, edit));
        }
        Some(named)
    }
}
