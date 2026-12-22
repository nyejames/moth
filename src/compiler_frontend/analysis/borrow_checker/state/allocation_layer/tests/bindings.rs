use super::super::super::StoredValue;
use super::super::super::{BorrowState, Coverage, LocalState, ValueKind};
use super::super::identity::{AllocId, CellId, WrapperId};
use super::{BindingSpec, BindingTarget, OWN_SLOT};

impl BorrowState {
    /// Record that `local_index` holds `ids`, replacing any earlier override.
    pub(in super::super::super::super) fn bind_alloc_ids(
        &mut self,
        local_index: usize,
        ids: &[AllocId],
        readonly: bool,
    ) {
        let slot = WrapperId::current(local_index);
        self.clear_slot_payload(slot);
        self.layer.clear_detachments(local_index);
        if ids.is_empty() {
            self.layer
                .set_bound(slot, vec![StoredValue::new(AllocId::EMPTY, !readonly)]);
        } else {
            self.layer
                .extend_bound(slot, ids.iter().map(|&id| StoredValue::new(id, !readonly)));
        }
    }
}

#[test]
fn boundary_observes_the_immediate_link_and_the_resolved_cell_separately() {
    let mut state = BorrowState::new_uninitialized(3);
    for local in 0..3 {
        state.rebind_local(local, LocalState::slot(3), 0);
    }
    let source = WrapperId::current(0);
    let intermediate = WrapperId::current(1);
    let alias = WrapperId::current(2);
    state.install_binding_spec(
        1,
        BindingSpec::Link {
            source,
            writable: true,
        },
    );
    state.install_binding_spec(
        2,
        BindingSpec::Link {
            source: intermediate,
            writable: false,
        },
    );

    let binding = state.boundary_binding(alias);
    assert_eq!(binding.coverage, Coverage::Complete);
    assert_eq!(
        binding.alternatives[0].target,
        BindingTarget::Link(intermediate)
    );
    assert!(!binding.alternatives[0].writable);
    assert_eq!(state.boundary_binding(source).alternatives, &[OWN_SLOT]);
    let place = state.resolve_place_path(2, &[true; 3], []);
    assert_eq!(place.address.definite(), Some(CellId::Slot(source)));
    assert!(place.content.is_none());
    assert_eq!(place.wrapper_readonly_source(), Some(2));
    assert!(state.layer.table.borrow().infos.is_empty());
}

#[test]
fn boundary_keeps_implicit_and_explicit_slot_alternatives_distinct() {
    let mut state = BorrowState::new_uninitialized(2);
    let slot = WrapperId::current(0);
    assert!(state.boundary_binding(slot).alternatives.is_empty());
    assert_eq!(state.boundary_binding(slot).coverage, Coverage::Partial);
    state.rebind_local(0, LocalState::slot(2), 0);
    assert_eq!(state.boundary_binding(slot).coverage, Coverage::Complete);
    assert!(state.retained_slot_payload(slot, false).is_none());
    assert!(state.layer.table.borrow().infos.is_empty());
    let allocation = state.layer.table.borrow_mut().root(0);
    assert_eq!(
        state.retained_slot_payload(slot, true).unwrap().next(),
        Some(ValueKind::Allocation(StoredValue::new(allocation, true))),
    );

    state
        .layer
        .set_bound(slot, vec![StoredValue::new(AllocId::EMPTY, true)]);
    assert_eq!(
        state
            .retained_slot_payload(slot, true)
            .unwrap()
            .collect::<Vec<_>>(),
        [ValueKind::Absent],
    );
    state
        .layer
        .extend_bound(slot, [StoredValue::new(allocation, false)]);
    assert_eq!(
        state
            .retained_slot_payload(slot, true)
            .unwrap()
            .collect::<Vec<_>>(),
        [
            ValueKind::Allocation(StoredValue::new(allocation, false)),
            ValueKind::Absent
        ],
    );
    assert_eq!(state.layer.table.borrow().infos.len(), 1);
    state.assert_allocation_incidence();
}
