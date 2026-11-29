use super::super::super::roots::RootSet;
use super::super::super::store::TypedStore;
use super::super::super::{BorrowState, Coverage, LocalState};
use super::super::bindings::BindingSpec;
use super::super::identity::{CellId, FieldKey, WrapperId};
use super::super::places::AddressSet;
use super::Observation;
use std::collections::BTreeSet;

#[test]
fn projected_write_selects_only_observations_on_the_same_selector() {
    let mut state = BorrowState::new_uninitialized(65);
    state.initialize_parameter(0);
    let holder = state.local_alloc_ids(0).0[0];
    for local in 1..65 {
        let cell = CellId::Projected(holder, FieldKey::Field(local as _));
        state.initialize_entry_binding(
            local,
            BindingSpec::Projected {
                addresses: AddressSet::from_cells([cell], Coverage::Complete),
                origin: WrapperId::current(0),
                owner: None,
                writable: true,
                isolated: true,
                route_roots: RootSet::empty(65),
            },
        );
        state.record_observation(Observation {
            local,
            values: Vec::new(),
            views: Vec::new(),
            alternatives: Vec::new(),
            readonly: false,
        });
    }
    let cell = CellId::Projected(holder, FieldKey::Field(33));
    assert_eq!(state.observation_candidates(&[cell]), BTreeSet::from([33]));
    state.invalidate_observations(&[cell], Coverage::Complete);
    assert_eq!(state.layer.observations.len(), 63);
    assert!(!state.layer.observations.contains_key(&33));
    state.assert_allocation_incidence();
}

#[test]
fn implicit_scalar_definition_and_store_need_no_sparse_storage() {
    let mut state = BorrowState::new_uninitialized(1);
    state.rebind_local(0, LocalState::slot(1), 0);
    let addresses = state.resolve_cells(0);
    assert_eq!(
        addresses.definite(),
        Some(CellId::Slot(WrapperId::current(0)))
    );
    let write =
        TypedStore::replace_cells(addresses, Default::default()).with_slot_roots(RootSet::empty(1));
    state.publish_store(&write);
    assert_eq!(state.layer.wrappers.capacity(), 0);
    assert!(state.layer.bound.is_empty());
    assert!(state.layer.table.borrow().infos.is_empty());
}
