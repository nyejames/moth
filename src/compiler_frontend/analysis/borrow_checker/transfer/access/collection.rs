//! Collection operation policy and receiver/member effect capture.

#[cfg(test)]
mod tests;

use super::super::call_publication::{
    CapturedCallBatch, CapturedDetachment, CapturedEdit, CapturedLane, CapturedPost, CapturedResult,
};
use super::super::call_semantics::ArgEffect;
use super::super::facts::{Demand, collect_selected_members};
use super::CallTransferContext;
use super::call::{call_result_index, capture_call_destinations};
use super::call_capture::{CallActuals, capture_graph_values};
use super::layer::needs_layer_store_capture;
use super::operands::{CallArgumentTransfer, call_argument_value_roots};
use super::overlap::PlaceUse;
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckError;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::{
    AllocId, FieldKey,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::places::ResolvedPlace;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::publication::{
    FamilyMember, FamilyUpdate,
};
use crate::compiler_frontend::analysis::borrow_checker::state::store::TypedStore;
use crate::compiler_frontend::analysis::borrow_checker::state::{
    CapturedValue, Coverage, ReceiverDependency, SmallSet, ValueAlt, ValueKind as PayloadKind,
};
use crate::compiler_frontend::builtins::CollectionBuiltinOp;
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::expressions::HirMapOp;
use crate::compiler_frontend::hir::ids::HirValueId;
use crate::compiler_frontend::hir::statements::{CallOperandSiteId, HirLocalDestination};
use crate::compiler_frontend::public_call_summary::CallField;

pub(super) fn map_call_arguments(
    op: HirMapOp,
    receiver: HirValueId,
    args: &[HirValueId],
) -> Vec<CallArgumentTransfer> {
    let mut arguments = Vec::with_capacity(args.len() + 1);
    arguments.push(CallArgumentTransfer {
        argument: receiver,
        effect: map_slot_effect(op, 0),
    });
    arguments.extend(args.iter().copied().enumerate().map(|(index, argument)| {
        CallArgumentTransfer {
            argument,
            effect: map_slot_effect(op, index + 1),
        }
    }));
    arguments
}

/// How a call moves values between its arguments' allocations.
#[derive(Clone, Copy)]
pub(in crate::compiler_frontend::analysis::borrow_checker) enum CallStorage {
    /// A user function may write through any field a mutable argument reaches.
    User,
    Plain,
    Native,
    /// No reference is stored or returned from the receiver.
    Builtin,
    /// Encoding writes fresh scalar members and retains no part of the argument.
    EncodeBytes,
    /// Decode stored scalar values without returning a loan of their storage.
    ReadScalarEntries,
    MapContains,
    /// A builtin stores these argument positions into its receiver, argument 0.
    Store(&'static [(usize, FieldKey)]),
    ClearMap,
    /// A builtin takes one of its receiver's elements out as its result.
    Remove {
        map: bool,
    },
    /// A builtin returns one of its receiver's elements.
    Get {
        map: bool,
    },
}

pub(in crate::compiler_frontend::analysis::borrow_checker) fn call_member_result(
    target: &CallTarget,
) -> Option<usize> {
    matches!(
        CallStorage::for_target(target),
        CallStorage::Get { .. } | CallStorage::Remove { .. }
    )
    .then_some(0)
}

/// Member cells whose stored contents or family membership may change, not every write
/// to entry storage.
pub(in crate::compiler_frontend::analysis::borrow_checker) fn call_member_writes(
    target: &CallTarget,
) -> &'static [CallField] {
    match CallStorage::for_target(target) {
        CallStorage::Store(_) | CallStorage::Remove { .. } | CallStorage::EncodeBytes => {
            &[CallField::Elem]
        }
        _ => &[],
    }
}

impl CallStorage {
    pub(in crate::compiler_frontend::analysis::borrow_checker) fn for_target(
        target: &CallTarget,
    ) -> Self {
        let CallTarget::External(id) = target else {
            return Self::User;
        };
        match CollectionBuiltinOp::from_external_function_id(*id) {
            Some(
                CollectionBuiltinOp::PushGrowable
                | CollectionBuiltinOp::PushFixed
                | CollectionBuiltinOp::AppendProven,
            ) => Self::Store(&[(1, FieldKey::Elem)]),
            Some(CollectionBuiltinOp::Set) => Self::Store(&[(2, FieldKey::Elem)]),
            Some(CollectionBuiltinOp::Remove) => Self::Remove { map: false },
            Some(CollectionBuiltinOp::Get) => Self::Get { map: false },
            Some(CollectionBuiltinOp::ByteGet(_)) => Self::ReadScalarEntries,
            Some(
                CollectionBuiltinOp::BytePushGrowable(_)
                | CollectionBuiltinOp::BytePushFixed(_)
                | CollectionBuiltinOp::ByteSet(_),
            ) => Self::EncodeBytes,
            Some(CollectionBuiltinOp::Length) => Self::Builtin,
            None => Self::Native,
        }
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn for_map_op(op: HirMapOp) -> Self {
        match op {
            // Arguments follow the receiver: a key, then a value.
            HirMapOp::Set => Self::Store(&[(1, FieldKey::MapKey), (2, FieldKey::Elem)]),
            HirMapOp::Clear => Self::ClearMap,
            HirMapOp::Remove => Self::Remove { map: true },
            HirMapOp::Get => Self::Get { map: true },
            HirMapOp::Contains => Self::MapContains,
            _ => Self::Builtin,
        }
    }

    /// Receiver entries observed at dispatch, independently of what a call keeps or returns.
    pub(super) fn observed_entry_field(self) -> Option<FieldKey> {
        match self {
            Self::ReadScalarEntries => Some(FieldKey::Elem),
            Self::MapContains | Self::Get { map: true } | Self::Remove { map: true } => {
                Some(FieldKey::MapKey)
            }
            Self::Store(positions) if positions.iter().any(|&(_, key)| key == FieldKey::MapKey) => {
                Some(FieldKey::MapKey)
            }
            _ => None,
        }
    }

    pub(super) fn reaches_children(self) -> bool {
        matches!(self, Self::User)
    }

    pub(in crate::compiler_frontend::analysis::borrow_checker) fn argument_usage(
        self,
        slot: usize,
        writes: bool,
    ) -> PlaceUse {
        let receiver = slot == 0 && !matches!(self, Self::User | Self::Native | Self::Plain);
        match (writes, receiver) {
            (false, false)
                if slot == 1 && self.observed_entry_field() == Some(FieldKey::MapKey) =>
            {
                PlaceUse::ReadValue
            }
            (false, false) => PlaceUse::Read,
            (false, true) => PlaceUse::ReadEntries,
            (true, true) => PlaceUse::WriteEntries,
            (true, false) => PlaceUse::Mutate {
                deep: self.reaches_children(),
            },
        }
    }
}

/// Allocations the receiver argument reaches, when the layer has anything to say about them.
pub(super) fn call_receiver_allocs(
    input: &CallTransferContext<'_, '_, '_, '_, '_, '_>,
    actuals: &mut CallActuals<'_>,
) -> Result<Option<ResolvedPlace>, BorrowCheckError> {
    let Some(place) = actuals.entry_place(input, 0)? else {
        return Ok(None);
    };
    input
        .state
        .load_place_content(place, input.view.local_mutable, false);
    Ok(place.content.clone())
}

/// A fallible builtin stores nothing when it fails.
pub(super) fn capture_builtin_store(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    actuals: &mut CallActuals<'_>,
    positions: &[(usize, FieldKey)],
) -> Result<Vec<CapturedEdit>, BorrowCheckError> {
    let Some(holders) = call_receiver_allocs(input, actuals)? else {
        return Ok(Vec::new());
    };
    let mut ops = Vec::new();
    for &(index, key) in positions {
        let Some(argument) = actuals.arguments().get(index) else {
            continue;
        };
        if !input.stats.sparse
            && !needs_layer_store_capture(
                input.context,
                input.state,
                &holders.ids,
                key,
                argument.argument,
            )?
        {
            continue;
        }
        let value = actuals.root(input, index)?.clone();
        ops.push(CapturedEdit::Cell(TypedStore::Family {
            receivers: holders.ids.iter().copied().collect(),
            coverage: holders.holder_coverage(),
            update: FamilyUpdate::Extend(
                key,
                FamilyMember {
                    value,
                    at_most_once: true,
                },
            ),
        }));
    }
    Ok(ops)
}

/// One write can supply several independent bytes. As for ordinary `set`, the
/// unindexed family cannot prove which old members were replaced, so join them.
pub(super) fn capture_encoded_bytes(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    actuals: &mut CallActuals<'_>,
) -> Result<Vec<CapturedEdit>, BorrowCheckError> {
    let Some(holders) = call_receiver_allocs(input, actuals)? else {
        return Ok(Vec::new());
    };
    if holders.ids.is_empty() {
        return Ok(Vec::new());
    }
    let tracked = input.stats.sparse
        || holders
            .ids
            .iter()
            .any(|&holder| input.state.alloc_group_is_explicit(holder, FieldKey::Elem));
    if !tracked {
        return Ok(Vec::new());
    }
    let member = FamilyMember {
        // The family publisher supplies a plain scalar for a member with no sources.
        value: CapturedValue::default(),
        at_most_once: false,
    };
    Ok(vec![CapturedEdit::Cell(TypedStore::Family {
        receivers: holders.ids.iter().copied().collect(),
        coverage: holders.holder_coverage(),
        update: FamilyUpdate::Extend(FieldKey::Elem, member),
    })])
}

#[derive(Default)]
struct BuiltinElementCapture {
    result: Option<CapturedValue>,
    removal: Option<(Vec<AllocId>, bool)>,
}

fn capture_builtin_element(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    result: Option<HirLocalDestination>,
    storage: CallStorage,
    member_reads: &mut Demand,
    receiver: Option<ResolvedPlace>,
) -> BuiltinElementCapture {
    let heap_result = result
        .and_then(|result| input.view.index_of(result.local()))
        .is_some_and(|index| input.view.local_has_in_place_mutation_surface[index]);
    if !heap_result && input.state.layer_is_empty() && !matches!(storage, CallStorage::Get { .. }) {
        return BuiltinElementCapture::default();
    }
    let Some(mut elements) = receiver else {
        return BuiltinElementCapture::default();
    };
    if input.validation.is_some() && input.state.has_dependency_carriers() {
        collect_selected_members(input.state, &elements, member_reads);
    }
    let holders = if matches!(storage, CallStorage::Remove { .. })
        && elements.holder_coverage() == Coverage::Complete
    {
        elements.ids.clone()
    } else {
        Vec::new()
    };
    let lookup = matches!(storage, CallStorage::Get { .. });
    let value =
        if result.is_some_and(|_| lookup || heap_result || input.state.has_value_alternatives()) {
            let dependency = lookup.then(|| ReceiverDependency::Lookup {
                entries: SmallSet::from_iter(elements.ids.iter().copied()),
                coverage: elements.holder_coverage(),
            });
            let mut value = if heap_result {
                input
                    .state
                    .step_collection_member(&mut elements, input.view.local_mutable);
                capture_graph_values(elements)
            } else {
                input
                    .state
                    .capture_scalar_projection(&elements, FieldKey::Elem)
            };
            value.restrict_permission(lookup || value.readonly());
            if let Some(dependency) = dependency {
                // The selected value may inherit dependencies from both its holder and its payload.
                value
                    .alternatives
                    .retain(|alt| !matches!(alt.kind, PayloadKind::Absent));
                if value.alternatives.is_empty() {
                    if heap_result {
                        value.alternatives.extend(
                            value
                                .values
                                .iter()
                                .copied()
                                .map(|value| ValueAlt::plain(PayloadKind::Allocation(value))),
                        );
                    }
                    if value.alternatives.is_empty() {
                        value.alternatives.push(ValueAlt::plain(if heap_result {
                            PayloadKind::Unknown
                        } else {
                            PayloadKind::Scalar
                        }));
                    }
                }
                for alt in &mut value.alternatives {
                    if let Err(index) = alt.deps.binary_search(&dependency) {
                        alt.deps.insert(index, dependency.clone());
                    }
                }
            }
            Some(value)
        } else {
            None
        };
    let removal = match storage {
        CallStorage::Remove { map } => Some((holders, map)),
        _ => None,
    };
    BuiltinElementCapture {
        result: value,
        removal,
    }
}

pub(super) fn capture_typed_builtin_element_batch(
    input: &mut CallTransferContext<'_, '_, '_, '_, '_, '_>,
    actuals: &mut CallActuals<'_>,
    result: Option<HirLocalDestination>,
    storage: CallStorage,
    site: Option<CallOperandSiteId>,
) -> Result<Option<CapturedCallBatch<CapturedLane>>, BorrowCheckError> {
    let mut member_reads = Demand::default();
    let receiver = if actuals.entry_place(input, 0)?.is_none() {
        Some(ResolvedPlace::from_capture(actuals.root(input, 0)?))
    } else {
        call_receiver_allocs(input, actuals)?
    };
    // A proven empty family has no member to return or detach on success.
    // Leave implicit and partial families alone: they can still supply a member.
    if matches!(
        storage,
        CallStorage::Get { .. } | CallStorage::Remove { .. }
    ) && receiver.as_ref().is_some_and(|receiver| {
        receiver.holder_coverage() == Coverage::Complete
            && !receiver.ids.is_empty()
            && receiver
                .ids
                .iter()
                .all(|&holder| input.state.alloc_group_proves_empty(holder, FieldKey::Elem))
    }) {
        input.consume_site(site);
        return Ok(None);
    }
    let capture = capture_builtin_element(input, result, storage, &mut member_reads, receiver);
    input.consume_site(site);
    let mut post = CapturedPost::default();
    if let Some(destination) = result {
        let (roots, derivation) = if matches!(storage, CallStorage::Get { .. }) {
            let receiver = actuals.expression(0).ok_or_else(|| {
                input
                    .context
                    .diagnostics
                    .internal_error("builtin lookup has no captured receiver")
            })?;
            let location = input
                .context
                .diagnostics
                .value_error_span(receiver, input.location);
            let roots = call_argument_value_roots(
                input.context,
                input.view,
                input.validation.as_ref().map(|sink| sink.layout),
                input.state,
                receiver,
                location,
            )?;
            let derivation = crate::compiler_frontend::analysis::borrow_checker::transfer::access::alias_derivation_roots_from_expression(
                input.view,
                input.state,
                input.context.expressions,
                receiver,
            );
            (
                Some(roots),
                Some(crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::CapturedDerivation::Roots(derivation)),
            )
        } else {
            (None, None)
        };
        let actor = call_result_index(input, destination.local())?;
        let mut value = capture.result.unwrap_or_default();
        let heap_result = input.view.local_has_in_place_mutation_surface[actor];
        // A successful heap removal with captured holders needs a concrete member to detach.
        // An unknown result here would lose that identity during summary substitution.
        if heap_result
            && value.values.is_empty()
            && value.views.is_empty()
            && capture
                .removal
                .as_ref()
                .is_some_and(|(holders, _)| !holders.is_empty())
            && (value.alternatives.is_empty()
                || value
                    .alternatives
                    .iter()
                    .any(|alt| alt.kind == PayloadKind::Unknown))
        {
            return Err(input.context.diagnostics.internal_error(
                "Removal from an enumerated family reached success without a member identity",
            ));
        }
        if value.is_empty() {
            value.alternatives.push(ValueAlt::plain(if heap_result {
                PayloadKind::Unknown
            } else {
                PayloadKind::Scalar
            }));
        }
        post.results.push(CapturedResult {
            slot: 0,
            value,
            roots,
            explicit_slot_payload: true,
            derivation,
        });
    }
    Ok(Some(CapturedCallBatch {
        post: CapturedLane::Single(post),
        destinations: capture_call_destinations(input, result.into_iter())?,
        member_reads,
        checkpoints: Vec::new(),
        detachment: capture.removal.map(|(holders, map)| CapturedDetachment {
            holders,
            map,
            result: result.map(|_| 0),
        }),
    }))
}

pub(super) fn map_slot_effect(op: HirMapOp, slot: usize) -> ArgEffect {
    if slot == 0 {
        return if op.requires_mutable_receiver() {
            ArgEffect::MutableBorrow
        } else {
            ArgEffect::SharedBorrow
        };
    }
    if matches!(op, HirMapOp::Set) && matches!(slot, 1 | 2) {
        ArgEffect::MayConsumeShared
    } else {
        ArgEffect::SharedBorrow
    }
}
