use super::super::super::roots::RootSet;
use super::super::super::store::TypedStore;
use super::super::super::{
    BorrowState, Coverage, CutKey, LocalState, ReceiverDependency, SmallSet, ValueAlt, ValueKind,
    ViewedValue,
};
use super::super::bindings::BindingSpec;
use super::super::identity::{CellId, FieldKey, WrapperId};
use super::super::places::AddressSet;
use super::Observation;
use std::collections::BTreeSet;
use std::hash::{BuildHasher, RandomState};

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
        state.record_observation(
            Observation {
                local,
                values: Vec::new(),
                views: Default::default(),
                alternatives: Vec::new(),
                readonly: false,
            },
            &[],
        );
    }
    let cell = CellId::Projected(holder, FieldKey::Field(33));
    assert_eq!(state.observation_candidates(&[cell]), BTreeSet::from([33]));
    state.invalidate_observations(&[cell], Coverage::Complete);
    assert_eq!(state.layer.observations.len(), 63);
    assert!(!state.layer.observations.contains_key(&33));
    state.assert_allocation_incidence();
}

#[test]
fn only_authored_observations_keep_predecessor_rows_and_their_incidence() {
    let make_state = |authored| {
        let mut state = BorrowState::new_uninitialized(2);
        if authored {
            state.track_authored_occurrences();
        }
        state.initialize_parameter(0);
        state.initialize_parameter(1);
        state
    };
    let observation = Observation {
        local: 1,
        values: Vec::new(),
        views: Vec::new(),
        alternatives: vec![ValueAlt::plain(ValueKind::ScalarCut(CutKey(7)))],
        readonly: false,
    };
    let make_row = |state: &BorrowState, view| {
        let id = state.local_alloc_ids(0).0[0];
        let mut row = ViewedValue::from(ValueAlt {
            kind: ValueKind::ScalarCut(CutKey(7)),
            deps: vec![ReceiverDependency {
                entries: SmallSet::One(id),
                coverage: Coverage::Complete,
            }],
        });
        row.view = Some(state.entry_view_id(view));
        row.derivation = Some(WrapperId::current(0));
        row.read_from = Some((CellId::Slot(WrapperId::current(0)), 0));
        row
    };

    let mut plain = make_state(false);
    let mut plain_with_rows = plain.clone();
    let row = make_row(&plain, 0);
    plain.record_observation(observation.clone(), &[]);
    plain_with_rows.record_observation(observation.clone(), &[row]);
    let hash = RandomState::new();
    assert_eq!(plain, plain_with_rows);
    assert_eq!(hash.hash_one(&plain), hash.hash_one(&plain_with_rows));
    plain_with_rows.assert_allocation_incidence();

    let mut left = make_state(true);
    let mut right = left.clone();
    let row0 = make_row(&left, 0);
    let row1 = make_row(&right, 1);
    left.record_observation(observation.clone(), std::slice::from_ref(&row0));
    right.record_observation(observation, std::slice::from_ref(&row1));
    assert_ne!(left, right);
    assert!(left.join_in_place(&right));
    let mut expected = [row0, row1];
    for row in &mut expected {
        row.read_from = None;
    }
    expected.sort_unstable();
    assert_eq!(left.resolve_local_allocs(1).occurrences(), &expected);
    left.assert_allocation_incidence();

    let old = left.local_alloc_ids(0).0[0];
    left.retire_slot_value(0, 2);
    let rebased = left.remap_retired_alloc_id(old, 2, |local| local == 0);
    assert_ne!(old, rebased);
    let resolved = left.resolve_local_allocs(1);
    for (actual, prior) in resolved.occurrences().iter().zip(&expected) {
        assert_eq!(actual.value.kind, prior.value.kind);
        assert_eq!(actual.view, prior.view);
        assert_eq!(actual.value.deps[0].entries.as_slice(), &[rebased]);
    }
    assert_eq!(resolved.occurrences().len(), expected.len());
    left.assert_allocation_incidence();

    let mut absent = left.clone();
    absent.layer.set_observation(1, None);
    assert!(left.join_in_place(&absent));
    assert!(left.resolve_local_allocs(1).occurrences().is_empty());
    left.assert_allocation_incidence();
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
