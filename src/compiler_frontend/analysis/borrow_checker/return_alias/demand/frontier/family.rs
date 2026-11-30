//! Author direct family operations at the receiver coordinates used by transfer.

use super::{DemandBuilder, Destination, Wanted, binding::Demands};
use crate::compiler_frontend::analysis::borrow_checker::return_alias::index::{
    CallContinuation, IndexedSite,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::FieldKey;
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::collection::CallStorage;
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::ids::{BlockId, HirValueId};
use crate::compiler_frontend::public_call_summary::{
    CallField, CallParameterPath,
    typed::{
        EntryPort, ExportPort, FamilyPort, FamilyPost, ObjectRef, Occurrence, PathAccess,
        PermissionRequirement, PermissionTarget, PortId, Post, ScalarSource, SupportId, ValueRef,
        ValueSource, guard::Guard,
    },
};
use std::collections::BTreeSet;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(in super::super) enum FamilyEdit {
    Append(HirValueId),
    Reset,
}

#[derive(Default)]
pub(super) struct FamilyWrites {
    edits: Vec<(SupportId, FamilyPort, IndexedSite, FamilyEdit)>,
    pub(super) permissions: BTreeSet<PermissionRequirement>,
}

impl FamilyWrites {
    pub(super) fn extend_demands(&self, groups: &mut Demands) {
        for (support, family, at, edit) in &self.edits {
            groups.entry(*support).or_default().push((
                Destination::Family(family.clone()),
                Wanted::EntryFamily(*at, *edit),
            ));
        }
    }

    pub(super) fn retained_values(&self) -> impl Iterator<Item = (IndexedSite, HirValueId)> + '_ {
        self.edits.iter().filter_map(|(_, _, at, edit)| match edit {
            FamilyEdit::Append(member) => Some((*at, *member)),
            FamilyEdit::Reset => None,
        })
    }
}

pub(super) fn append_member(target: &CallTarget) -> Option<(usize, CallField)> {
    // This is the direct push classification. Indexed stores, removals and
    // map operations do not prove an append at this coordinate.
    match CallStorage::for_target(target) {
        CallStorage::Store(&[(1, FieldKey::Elem)]) => Some((1, CallField::Elem)),
        _ => None,
    }
}

impl DemandBuilder<'_, '_> {
    pub(super) fn authored_family_writes(&self, owners: &[SupportId]) -> Option<FamilyWrites> {
        let mut writes = FamilyWrites::default();
        for call in &self.snapshot.calls {
            let Some((member_slot, selector)) = append_member(call.target) else {
                continue;
            };
            if call.continuation != CallContinuation::Statement {
                return None;
            }
            self.record_family_edit(
                owners,
                &mut writes,
                call.site,
                *call.args.first()?,
                &[selector],
                FamilyEdit::Append(*call.args.get(member_slot)?),
            )?;
        }
        for &(at, operation, receiver, _) in &self.snapshot.maps {
            if !matches!(CallStorage::for_map_op(operation), CallStorage::ClearMap) {
                return None;
            }
            self.record_family_edit(
                owners,
                &mut writes,
                at,
                receiver,
                &[CallField::Elem, CallField::MapKey],
                FamilyEdit::Reset,
            )?;
        }
        Some(writes)
    }

    fn record_family_edit(
        &self,
        owners: &[SupportId],
        writes: &mut FamilyWrites,
        at: IndexedSite,
        receiver: HirValueId,
        selectors: &[CallField],
        edit: FamilyEdit,
    ) -> Option<()> {
        if self.transfer.recurring.contains(&BlockId(at.0)) {
            return None;
        }
        let receiver = self.checker.module.expressions.expression(receiver);
        let HirExpressionKind::Load(place) = receiver.kind else {
            return None;
        };
        let formal = *self.parameter_indices.get(&place.root)?;
        // The exact entry receiver must still name the original allocation.
        if receiver.value_kind == ValueKind::Const
            || self
                .snapshot
                .writes
                .iter()
                .any(|(_, target, _)| target.root == place.root)
        {
            return None;
        }
        let place = self.place_path(place, &[]);
        if !place.path.is_empty() {
            let (edge, _) = self.authored_location(&place)?;
            writes
                .permissions
                .insert(unconditional(PermissionTarget::Cell(edge)));
        }
        let receiver = self.authored_port(EntryPort::Value {
            parameter: formal,
            path: place.path,
        })?;
        writes
            .permissions
            .insert(unconditional(PermissionTarget::Referent(receiver)));
        let support = owners[receiver.0 as usize];
        for &selector in selectors {
            self.authored_port(EntryPort::Edge(receiver, selector))?;
            writes.edits.push((
                support,
                FamilyPort {
                    receiver: ObjectRef::Entry(receiver),
                    selector,
                },
                at,
                edit,
            ));
        }
        Some(())
    }

    /// Author the insertion and the existing member that export materialises
    /// when extending an implicit entry family.
    pub(super) fn publish_appended_member(
        &self,
        family: &FamilyPort,
        value: ValueRef,
        support: SupportId,
        owners: &[SupportId],
        post: &mut Post,
    ) -> Option<()> {
        let ObjectRef::Entry(receiver) = family.receiver else {
            return None;
        };
        let EntryPort::Value { parameter, path } = self.ports.get(receiver.0 as usize)? else {
            return None;
        };
        let selector = family.selector;
        let local = self.snapshot.function.params.get(*parameter)?;
        let mut ty = *self.checker.local_types.get(local)?;
        for &field in path.iter().chain(std::iter::once(&selector)) {
            ty = field.type_child(ty, self.checker.type_environment)?;
        }
        let heap = super::super::super::is_heap(self.checker, ty).ok()?;
        // The stable, named entry receiver is singular, and the operation
        // cannot recur. Only heap members have a counted allocation edge.
        publish_member(
            family,
            value,
            if heap {
                Occurrence::AtMostOnce
            } else {
                Occurrence::MaybeMany
            },
            post,
        );
        let predecessor = self.ports.iter().zip(owners).enumerate().find_map(
            |(index, (port, &owner))| match port {
                EntryPort::Value {
                    parameter: formal,
                    path: member,
                } if owner == support
                    && formal == parameter
                    && member.strip_suffix(&[selector]) == Some(path.as_ref()) =>
                {
                    Some(PortId(index as u32))
                }
                _ => None,
            },
        );
        let source = if heap {
            let object = if let Some(port) = predecessor {
                ObjectRef::Entry(port)
            } else {
                let mut member = Vec::with_capacity(path.len() + 1);
                member.extend_from_slice(path);
                member.push(selector);
                let object = ObjectRef::RoutedFamily(
                    ExportPort::Cell(CallParameterPath {
                        index: *parameter,
                        path: member,
                    }),
                    self.checker.project_type(ty)?,
                );
                let retained = (object.clone(), None);
                if !post.retained.contains(&retained) {
                    post.retained.push(retained);
                }
                object
            };
            ValueSource::Allocation(object)
        } else if predecessor.is_some() {
            // A seeded scalar family already has a contents row. Its old
            // member was in the entry state, so the exporter omits it.
            return Some(());
        } else {
            ValueSource::Scalar(ScalarSource::Independent)
        };
        publish_member(
            family,
            ValueRef {
                source,
                access: PathAccess {
                    restriction: None,
                    derived_from: None,
                },
                dependencies: Vec::new(),
            },
            Occurrence::MaybeMany,
            post,
        );
        Some(())
    }
}

fn unconditional(target: PermissionTarget) -> PermissionRequirement {
    PermissionRequirement {
        target,
        guard: Guard::default(),
        prefix: None,
    }
}

fn publish_member(family: &FamilyPort, value: ValueRef, occurrence: Occurrence, post: &mut Post) {
    if let Some((_, FamilyPost::Extend(members))) = post
        .families
        .iter_mut()
        .find(|(target, _)| target == family)
    {
        match members.binary_search_by(|(member, _)| member.cmp(&value)) {
            // Two executed insertions can quotient to the same descriptor.
            Ok(at) => members[at].1 = Occurrence::MaybeMany,
            Err(at) => members.insert(at, (value, occurrence)),
        }
    } else {
        post.families.push((
            family.clone(),
            FamilyPost::Extend(vec![(value, occurrence)]),
        ));
    }
}
