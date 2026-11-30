use super::super::super::roots::RootSet;
use super::super::super::store::TypedStore;
use super::super::super::{
    BorrowState, CapturedValue, Coverage, ReceiverDependency, SmallSet, ValueAlt, ValueKind,
};
use super::super::bindings::{BindingReplacement, BindingSpec, OWN_SLOT};
use super::super::identity::{CellId, FieldKey, WrapperId};
use super::super::places::AddressSet;
use super::super::publication::{Observation, Replacement};
use crate::compiler_frontend::hir::ids::BlockId;

#[test]
fn recurring_call_retains_prior_wrapper_and_allocation_separately() {
    let block = BlockId(0);
    let successors = [(block, vec![BlockId(1)]), (BlockId(1), vec![block])]
        .into_iter()
        .collect();
    let order = 3;
    let mut state = BorrowState::new_uninitialized(1);
    let recent = state.call_site_id(order, false, 0, false, block, &successors);
    let wrapper = state.call_wrapper_id(order, false, 1, false, block, &successors);
    assert!(state.alloc_singular(recent));
    assert!(wrapper.is_singleton());
    state.publish_captured_binding(
        wrapper,
        SmallSet::One(OWN_SLOT),
        Coverage::Complete,
        Default::default(),
        BindingReplacement::Known(Replacement::Must),
        None,
    );
    let cell = CellId::Slot(wrapper);
    state.publish_store(
        &TypedStore::replace_cells(
            AddressSet::from_cells([cell], Coverage::Complete).with_singleton_proof(),
            CapturedValue::fresh(recent),
        )
        .with_explicit_slot_payload(),
    );
    state.initialize_entry_binding(
        0,
        BindingSpec::Link {
            source: wrapper,
            writable: true,
        },
    );

    state.age_call_storage(order);
    let prior = state.aged_call_allocation(recent, order);
    let prior_wrapper = state.aged_call_wrapper(wrapper, order);
    assert_ne!(prior, recent);
    assert_ne!(prior_wrapper, wrapper);
    assert!(!state.alloc_singular(prior));
    assert!(!prior_wrapper.is_singleton());
    assert_eq!(
        state.resolve_cells(0).cells(),
        &[CellId::Slot(prior_wrapper)]
    );
    assert_eq!(
        state
            .slot_values(prior_wrapper)
            .map(|value| value.id)
            .collect::<Vec<_>>(),
        [prior]
    );
    assert!(!state.owns_slot(wrapper));
    assert_eq!(
        state.call_site_id(order, false, 0, false, block, &successors),
        recent
    );
    assert_eq!(
        state.call_wrapper_id(order, false, 1, false, block, &successors),
        wrapper
    );
    state.age_call_storage(order);
    assert_eq!(
        state.resolve_cells(0).cells(),
        &[CellId::Slot(prior_wrapper)]
    );
}

#[test]
fn retirement_moves_only_rows_incident_on_the_old_base() {
    let mut state = BorrowState::new_uninitialized(3);
    for local in 0..3 {
        state.initialize_parameter(local);
    }
    let [old, survivor, other] = [0, 1, 2].map(|local| state.local_alloc_ids(local).0[0]);
    let view = state.call_view_id(1, false, 0);
    let field = FieldKey::Field(0);
    state.add_view_member(view, old);
    state.add_view_member(view, survivor);
    state.relate_views(old, survivor, true);
    state.link_view(view, field, old);
    state.link_view(view, FieldKey::Field(1), other);
    state.bind_detached_holders(2, [old, survivor]);
    state.bind_alloc_ids(1, &[old, other], false);
    state.record_observation(
        Observation {
            local: 2,
            values: Vec::new(),
            views: Default::default(),
            alternatives: vec![ValueAlt {
                kind: ValueKind::Scalar,
                deps: vec![ReceiverDependency {
                    entries: SmallSet::from_iter([old]),
                    coverage: Coverage::Complete,
                }],
            }],
            readonly: true,
        },
        &[],
    );
    state.assert_allocation_incidence();

    state.retire_slot_value(0, 2);
    let rebased = state.remap_retired_alloc_id(old, 2, |local| local == 0);
    assert_ne!(old, rebased);
    assert!(state.layer.sharing.members(view).any(|id| id == rebased));
    assert!(state.layer.sharing.members(view).any(|id| id == survivor));
    assert_eq!(
        state.layer.sharing.possible_pair(rebased, survivor),
        Some(true)
    );
    assert_eq!(
        state.layer.sharing.projections(view, field).next(),
        Some(rebased)
    );
    assert_eq!(
        state
            .layer
            .sharing
            .projections(view, FieldKey::Field(1))
            .next(),
        Some(other)
    );
    assert_eq!(state.detached_holders(2).collect::<Vec<_>>(), [survivor]);
    assert_eq!(
        state.layer.observation(2).unwrap().alternatives[0].deps[0]
            .entries
            .as_slice(),
        &[rebased],
    );
    assert!(
        state
            .layer
            .bound_of(WrapperId::current(1))
            .iter()
            .any(|value| value.id == rebased)
    );
    state.assert_allocation_incidence();

    state.bind_slot_views(WrapperId::current(1), &[view]);
    let mut joined = state.clone();
    joined.join_in_place(&state);
    joined.assert_allocation_incidence();
    let mut visible = RootSet::empty(3);
    visible.insert(1);
    joined.kill_invisible(&visible);
    assert!(joined.layer.observation(2).is_none());
    assert!(joined.detached_holders(2).next().is_none());
    assert!(joined.layer.sharing.members(view).any(|id| id == rebased));
    joined.assert_allocation_incidence();
}
