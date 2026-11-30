//! Author direct family operations at the receiver coordinates used by transfer.

use super::dispatch::{DispatchFrontier, FreshProof};
use super::{Certificate, DemandBuilder, InlineVec, Origin, ResultDemand, Wanted, Writer};
use crate::compiler_frontend::analysis::borrow_checker::return_alias::index::{
    CallContinuation, IndexedSite, Input,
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
        Permission, PermissionRequirement, PermissionTarget, Post, ReceiverDependency,
        ScalarSource, SupportId, ValueRef, ValueSource, guard::Guard,
    },
};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(in super::super) enum FamilyEdit {
    Append(HirValueId),
    Reset,
}

#[derive(Default)]
pub(super) struct FamilyWrites {
    pub(super) edits: Vec<(SupportId, FamilyPort, IndexedSite, FamilyEdit)>,
    pub(super) permissions: Vec<(IndexedSite, PermissionRequirement)>,
}

impl FamilyWrites {
    pub(super) fn retained_values(&self) -> impl Iterator<Item = (IndexedSite, HirValueId)> + '_ {
        self.edits.iter().filter_map(|(_, _, at, edit)| match edit {
            FamilyEdit::Append(member) => Some((*at, *member)),
            FamilyEdit::Reset => None,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum FamilyBase {
    Entry,
    Reset,
    Dispatch(usize),
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(in super::super) struct FamilyDemand {
    pub(super) location: usize,
    base: FamilyBase,
    dispatched: Vec<(usize, bool)>,
    native: InlineVec<usize>,
}

impl FamilyDemand {
    pub(super) fn new(location: usize) -> Self {
        Self {
            location,
            base: FamilyBase::Entry,
            dispatched: Vec::new(),
            native: InlineVec::Empty,
        }
    }

    pub(super) fn active(&self) -> bool {
        self.base == FamilyBase::Entry
    }

    pub(super) fn record_dispatch(&mut self, key: usize, certificate: &Certificate) -> Option<()> {
        fn replaces(certificate: &Certificate) -> Option<bool> {
            match certificate {
                Certificate::Covered(edit, _) => replaces(edit),
                Certificate::Family(edit, _) => Some(edit.replaces_predecessor()),
                Certificate::Opaque(_) => Some(false),
                _ => None,
            }
        }
        if replaces(certificate)? {
            self.base = FamilyBase::Dispatch(key);
        } else {
            match self.dispatched.binary_search_by_key(&key, |&(key, _)| key) {
                // Additional traversals of the same loop edit cannot weaken
                // the occurrence past MaybeMany.
                Ok(at) => self.dispatched[at].1 = true,
                Err(at) => self.dispatched.insert(at, (key, false)),
            }
        }
        Some(())
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(in super::super) struct FamilyOutput {
    base: FamilyBase,
    dispatched: Vec<(usize, bool)>,
    native: Vec<Origin>,
}

pub(super) fn apply_family_writer(
    uses: &mut InlineVec<Wanted>,
    column: usize,
    edit: FamilyEdit,
) -> Option<bool> {
    let member = uses.len();
    let Wanted::EntryFamily(demand) = &mut uses[column] else {
        return None;
    };
    match edit {
        FamilyEdit::Reset => {
            demand.base = FamilyBase::Reset;
            Some(false)
        }
        FamilyEdit::Append(value) => {
            demand.native.push(member);
            uses.push(Wanted::Value(ResultDemand::Value(value, Box::default())));
            Some(true)
        }
    }
}

pub(super) fn finish_family_demand(uses: &mut InlineVec<Wanted>, column: usize) -> Option<()> {
    let Wanted::EntryFamily(demand) = &mut uses[column] else {
        return None;
    };
    let base = demand.base;
    let dispatched = std::mem::take(&mut demand.dispatched);
    let members = std::mem::take(&mut demand.native);
    if base == FamilyBase::Entry && dispatched.is_empty() && members.is_empty() {
        uses[column] = Wanted::Source(Origin::Preserve);
        return Some(());
    }
    let mut native = Vec::with_capacity(members.len());
    for member in members {
        let Wanted::Source(origin) =
            std::mem::replace(&mut uses[member], Wanted::Source(Origin::Preserve))
        else {
            return None;
        };
        native.push(origin);
    }
    uses[column] = Wanted::Source(Origin::Family(Box::new(FamilyOutput {
        base,
        dispatched,
        native,
    })));
    Some(())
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
    pub(super) fn track_family_lookup(
        &self,
        uses: &mut InlineVec<Wanted>,
        value: usize,
        writer: Writer,
    ) {
        let Writer::Define(_, input) = writer else {
            return;
        };
        let receiver = match input {
            // Map Remove is excluded by authored_family_writes.
            Input::Member(receiver) => receiver,
            Input::CallResult(call, Some(0)) => {
                let indexed = &self.snapshot.calls[call];
                if !matches!(CallStorage::for_target(indexed.target), CallStorage::Get) {
                    return;
                }
                let Some(&receiver) = indexed.args.first() else {
                    return;
                };
                receiver
            }
            _ => return,
        };
        let receiver_column = uses.len();
        uses.push(Wanted::Value(ResultDemand::Value(receiver, Box::default())));
        uses.push(Wanted::Lookup {
            value,
            receiver: receiver_column,
        });
    }

    pub(super) fn finish_family_lookups(
        &self,
        frontier: &mut DispatchFrontier,
        uses: &mut InlineVec<Wanted>,
        columns: usize,
    ) -> Option<()> {
        // A receiver may itself be a prior lookup. Its proof was appended
        // later in the reverse walk, so qualify it before its dependent.
        for index in (columns..uses.len()).rev() {
            let Wanted::Lookup { value, receiver } = uses[index] else {
                continue;
            };
            let Wanted::Source(receiver) = &uses[receiver] else {
                return None;
            };
            let receiver = match receiver {
                Origin::Certified(key) => match frontier.certificate(*key) {
                    Certificate::Value(value) | Certificate::CutEntry(value) => value.clone(),
                    _ => return None,
                },
                origin => self.authored_exact_value(origin.clone(), true)?,
            };
            let ValueSource::Allocation(object @ ObjectRef::Entry(_)) = receiver.source else {
                return None;
            };
            let Wanted::Source(origin) = &uses[value] else {
                return None;
            };
            let mut certificate = match origin {
                Origin::Certified(key) => match frontier.certificate(*key) {
                    Certificate::Value(value) | Certificate::CutEntry(value) => {
                        Certificate::Value(value.clone())
                    }
                    Certificate::Fresh(proof) => Certificate::Fresh(FreshProof {
                        site: proof.site,
                        recurring: proof.recurring,
                        value: proof.value.clone(),
                        storage: proof.storage.clone(),
                    }),
                    _ => return None,
                },
                native => Certificate::Value(self.authored_exact_value(native.clone(), true)?),
            };
            let payload = match &mut certificate {
                Certificate::Value(value) => value,
                Certificate::Fresh(proof) => &mut proof.value,
                _ => unreachable!(),
            };
            if matches!(payload.source, ValueSource::Allocation(_)) {
                payload.access.restriction = Some(Permission::ReadOnly);
            }
            payload.dependencies.extend(receiver.dependencies);
            payload
                .dependencies
                .push(ReceiverDependency::Known(vec![object]));
            payload.dependencies.sort_unstable();
            payload.dependencies.dedup();
            uses[value] = frontier.intern(certificate);
        }
        Some(())
    }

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
            match CallStorage::for_map_op(operation) {
                CallStorage::Get => continue,
                CallStorage::ClearMap => {}
                _ => return None,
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
                .push((at, unconditional(PermissionTarget::Cell(edge))));
        }
        let receiver = self.authored_port(EntryPort::Value {
            parameter: formal,
            path: place.path,
        })?;
        writes
            .permissions
            .push((at, unconditional(PermissionTarget::Referent(receiver))));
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

    pub(super) fn publish_family(
        &self,
        frontier: &DispatchFrontier,
        family: &FamilyPort,
        output: FamilyOutput,
        support: SupportId,
        owners: &[SupportId],
        post: &mut Post,
    ) -> Option<()> {
        match output.base {
            FamilyBase::Entry => {}
            FamilyBase::Reset => {
                post.families
                    .push((family.clone(), FamilyPost::ReplaceAll(Vec::new())));
            }
            FamilyBase::Dispatch(key) => {
                publish_dispatched_family(post, family, frontier.certificate(key), false)?;
            }
        }
        for (key, repeated) in output.dispatched {
            publish_dispatched_family(post, family, frontier.certificate(key), repeated)?;
        }
        if output.native.is_empty()
            && (output.base != FamilyBase::Entry
                || !post.families.iter().any(|(target, edit)| {
                    target == family
                        && matches!(edit, FamilyPost::Extend(members) if !members.is_empty())
                }))
        {
            return Some(());
        }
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
        // The stable, named entry receiver is singular, and native operations
        // cannot recur. Only heap members have a counted allocation edge.
        let occurrence = if heap {
            Occurrence::AtMostOnce
        } else {
            Occurrence::MaybeMany
        };
        for origin in output.native {
            let value = match origin {
                Origin::Certified(key) => match frontier.certificate(key) {
                    Certificate::Value(value) | Certificate::CutEntry(value) => value.clone(),
                    // A fresh/opaque member needs its own occurrence anchor at this write.
                    _ => return None,
                },
                native => self.authored_exact_value(native, false)?,
            };
            publish_member(family, value, occurrence, post);
        }
        if output.base != FamilyBase::Entry {
            return Some(());
        }
        // A named member already belongs to the entry snapshot. Only an
        // unseeded predecessor is materialized as an extra extension row.
        if self.ports.iter().zip(owners).any(|(port, &owner)| {
            matches!(port, EntryPort::Value { parameter: formal, path: member }
                if owner == support && formal == parameter
                    && member.strip_suffix(&[selector]) == Some(path.as_ref()))
        }) {
            return Some(());
        }
        let source = if heap {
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
            ValueSource::Allocation(object)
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

fn publish_dispatched_family(
    post: &mut Post,
    family: &FamilyPort,
    certificate: &Certificate,
    repeated: bool,
) -> Option<()> {
    use crate::compiler_frontend::public_call_summary::typed::{OpaqueDestination, OutputPort};
    let opaque = match certificate {
        Certificate::Covered(prefix, opaque) => {
            publish_dispatched_family(post, family, prefix, repeated)?;
            Some(opaque)
        }
        Certificate::Opaque(opaque) => Some(opaque),
        Certificate::Family(edit, retained) => {
            for object in retained {
                let retained = (object.clone(), None);
                if !post.retained.contains(&retained) {
                    post.retained.push(retained);
                }
            }
            let members = match edit {
                FamilyPost::Extend(members) => members,
                FamilyPost::ReplaceAll(members) => {
                    post.families
                        .push((family.clone(), FamilyPost::ReplaceAll(Vec::new())));
                    members
                }
            };
            for (member, occurrence) in members {
                publish_member(
                    family,
                    member.clone(),
                    if repeated {
                        Occurrence::MaybeMany
                    } else {
                        *occurrence
                    },
                    post,
                );
            }
            None
        }
        _ => return None,
    };
    if let Some(opaque) = opaque {
        let mut opaque = opaque.clone();
        opaque.destination = OpaqueDestination::Location(OutputPort::Family(family.clone()));
        super::values::publish_opaque(post, opaque);
    }
    Some(())
}

fn publish_member(family: &FamilyPort, value: ValueRef, occurrence: Occurrence, post: &mut Post) {
    if let Some((_, edit)) = post
        .families
        .iter_mut()
        .find(|(target, _)| target == family)
    {
        let (FamilyPost::Extend(members) | FamilyPost::ReplaceAll(members)) = edit;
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
