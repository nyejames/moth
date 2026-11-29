//! Typed storage edits and remapping of their captured coordinates.

use super::allocation_layer::identity::{AllocId, CellId, WrapperId};
use super::allocation_layer::places::AddressSet;
use super::allocation_layer::publication::{EntryFamilies, FamilyUpdate, Replacement};
use super::allocation_layer::retirement::AllocationRetirement;
use super::roots::RootSet;
use super::{BorrowState, CapturedValue, Coverage, SmallSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in super::super) enum TypedStore {
    Write(TypedWrite),
    Family {
        receivers: SmallSet<AllocId>,
        coverage: Coverage,
        update: FamilyUpdate,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in super::super) struct TypedWrite {
    pub(super) addresses: AddressSet,
    pub(super) value: CapturedValue,
    pub(super) replace: Replacement,
    pub(super) distinct_occurrence: bool,
    pub(super) observer: Option<(usize, bool)>,
    pub(super) slot_roots: Option<RootSet>,
    pub(super) explicit_slot_payload: bool,
}

impl TypedStore {
    pub(in super::super) fn reset_families(
        receivers: Vec<AllocId>,
        coverage: Coverage,
        keys: EntryFamilies,
    ) -> Self {
        Self::Family {
            receivers: receivers.into_iter().collect(),
            coverage,
            update: FamilyUpdate::Reset(keys),
        }
    }

    pub(in super::super) fn write_cells(addresses: AddressSet, value: CapturedValue) -> Self {
        Self::Write(TypedWrite {
            addresses,
            value,
            replace: Replacement::May,
            distinct_occurrence: false,
            observer: None,
            slot_roots: None,
            explicit_slot_payload: false,
        })
    }

    pub(in super::super) fn write_through(
        addresses: AddressSet,
        value: CapturedValue,
        replace: Replacement,
        actor: usize,
    ) -> Self {
        Self::Write(TypedWrite {
            addresses,
            value,
            replace,
            distinct_occurrence: true,
            observer: (replace == Replacement::Must).then_some((actor, false)),
            slot_roots: None,
            explicit_slot_payload: false,
        })
    }

    pub(in super::super) fn receive_result(
        addresses: AddressSet,
        value: CapturedValue,
        actor: usize,
        readonly: bool,
    ) -> Self {
        Self::Write(TypedWrite {
            addresses,
            value,
            replace: Replacement::Must,
            distinct_occurrence: true,
            observer: Some((actor, readonly)),
            slot_roots: None,
            explicit_slot_payload: false,
        })
    }

    pub(in super::super) fn replace_cells(addresses: AddressSet, value: CapturedValue) -> Self {
        let Self::Write(mut write) = Self::write_cells(addresses, value) else {
            unreachable!()
        };
        write.replace = Replacement::Must;
        write.distinct_occurrence = true;
        Self::Write(write)
    }

    pub(in super::super) fn with_slot_roots(mut self, roots: RootSet) -> Self {
        if let Self::Write(write) = &mut self {
            write.slot_roots = Some(roots);
        }
        self
    }

    pub(in super::super) fn with_explicit_slot_payload(mut self) -> Self {
        if let Self::Write(write) = &mut self {
            write.explicit_slot_payload = true;
        }
        self
    }

    pub(in super::super) fn with_actor_observation(mut self, actor: usize) -> Self {
        if let Self::Write(write) = &mut self {
            write.observer = Some((actor, false));
        }
        self
    }

    pub(in super::super) fn captures_slot(&self, local: usize) -> bool {
        matches!(self, Self::Write(write)
            if write.addresses.cells().contains(&CellId::Slot(WrapperId::current(local))))
    }

    pub(in super::super) fn without_kill(mut self) -> Self {
        self.weaken();
        self
    }

    pub(in super::super) fn weaken(&mut self) {
        match self {
            Self::Write(write) => {
                write.replace = Replacement::May;
                write.distinct_occurrence = false;
            }
            Self::Family { coverage, .. } => *coverage = Coverage::Partial,
        }
    }

    pub(in super::super) fn captured_value(&self) -> Option<&CapturedValue> {
        match self {
            Self::Write(write) => Some(&write.value),
            Self::Family { .. } => None,
        }
    }

    pub(in super::super) fn captured_address(&self) -> Option<&AddressSet> {
        match self {
            Self::Write(write) => Some(&write.addresses),
            Self::Family { .. } => None,
        }
    }

    pub(in super::super) fn captures_current(
        &self,
        local: usize,
        names: &impl Fn(AllocId) -> bool,
    ) -> bool {
        match self {
            Self::Write(write) => {
                write.addresses.captures_current(local, names)
                    || write.value.names_allocation(names)
                    || write
                        .slot_roots
                        .as_ref()
                        .is_some_and(|roots| roots.contains(local))
            }
            Self::Family {
                receivers, update, ..
            } => {
                receivers.as_slice().iter().copied().any(names)
                    || matches!(update, FamilyUpdate::Extend(_, member)
                        if member.value.names_allocation(names))
            }
        }
    }

    pub(in super::super) fn remap(
        &mut self,
        state: &BorrowState,
        retirement: AllocationRetirement,
    ) {
        match self {
            Self::Write(TypedWrite {
                addresses, value, ..
            }) => {
                addresses.remap_allocations(state, retirement);
                if let Some(CellId::Projected(holder, _)) = addresses.definite()
                    && !state.alloc_singular(holder)
                {
                    addresses.definite = None;
                }
                value.remap(state, retirement);
            }
            Self::Family {
                receivers, update, ..
            } => {
                receivers.remap(|mut receiver| {
                    retirement.remap_id(state, &mut receiver);
                    receiver
                });
                if let FamilyUpdate::Extend(_, member) = update {
                    member.value.remap(state, retirement);
                }
            }
        }
    }
}
