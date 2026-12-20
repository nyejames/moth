use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::{
    CellId, FieldKey,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::places::AddressSet;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::publication::Replacement;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::transfer_tests::{
    roots, writable_value,
};
use crate::compiler_frontend::analysis::borrow_checker::state::roots::RootSet;
use crate::compiler_frontend::analysis::borrow_checker::state::store::TypedStore;
use crate::compiler_frontend::analysis::borrow_checker::state::{
    BorrowState, CapturedValue, Coverage, StoredValue,
};

#[test]
fn projected_capture_keeps_its_cell_and_reads_updated_conservative_payloads() {
    for field in [
        FieldKey::Field(0),
        FieldKey::Payload {
            variant: 1,
            field: 0,
        },
    ] {
        assert_projected_capture_retains_cell(field);
    }
}

fn assert_projected_capture_retains_cell(field: FieldKey) {
    const HOLDER: usize = 0;
    const REPLACEMENT: usize = 1;
    const OLD: usize = 2;
    const NEW: usize = 3;
    const WRITER: usize = 4;
    const COUNT: usize = 5;
    let mut state = BorrowState::new_uninitialized(COUNT);
    for slot in [HOLDER, REPLACEMENT, OLD, NEW] {
        state.initialize_parameter(slot);
    }
    let holder = state.local_alloc_ids(HOLDER).0[0];
    let replacement = state.local_alloc_ids(REPLACEMENT).0[0];
    let old = state.local_alloc_ids(OLD).0[0];
    let new = state.local_alloc_ids(NEW).0[0];
    state.record_constructed_value(
        holder,
        field,
        &CapturedValue::new(
            vec![StoredValue {
                id: old,
                writable: true,
            }],
            Vec::new(),
        ),
        true,
    );
    state.record_constructed_value(
        replacement,
        field,
        &CapturedValue::new(
            vec![StoredValue {
                id: old,
                writable: true,
            }],
            Vec::new(),
        ),
        true,
    );
    let place = state.resolve_place_path(HOLDER, &[true; COUNT], [field]);
    let cell = CellId::Projected(holder, field);
    let (binding, payload) =
        crate::compiler_frontend::analysis::borrow_checker::transfer::access::layer::capture_projected_binding(&state, &[true; COUNT], place, true, false, false);
    assert!(
        payload.is_none(),
        "writable acquisition does not snapshot the payload"
    );
    state.set_binding(
        WRITER,
        binding,
        roots(COUNT, &[HOLDER]),
        RootSet::empty(COUNT),
    );
    assert_eq!(state.resolve_cells(WRITER).definite(), Some(cell));
    let retirement = state.retire_slot_value(HOLDER, 0);
    let mut retired_holder = holder;
    retirement.remap_id(&state, &mut retired_holder);
    state.publish_store(&TypedStore::replace_cells(
        state.resolve_cells(HOLDER),
        writable_value(replacement),
    ));

    let addresses = state.resolve_cells(WRITER);
    assert_ne!(retired_holder, holder);
    assert_ne!(retired_holder, replacement);
    assert_eq!(
        addresses.cells(),
        &[CellId::Projected(retired_holder, field)]
    );
    assert_eq!(state.local_alloc_ids(WRITER).0, [old]);
    // The retained address still names only the old holder. Its retired allocation
    // is not singular, so an ordinary store joins the new payload with the old.
    let retained_cell = CellId::Projected(retired_holder, field);
    state.publish_store(&TypedStore::replace_cells(
        AddressSet::from_cells([retained_cell], Coverage::Complete).with_singleton_proof(),
        writable_value(replacement),
    ));
    let mut payloads = [old, replacement];
    payloads.sort_unstable();
    assert_eq!(state.local_alloc_ids(WRITER).0, payloads);
    let store =
        TypedStore::write_through(addresses, writable_value(new), Replacement::Must, WRITER);
    state.publish_store(&store);
    assert_eq!(state.local_alloc_ids(WRITER).0, [new]);
    assert_eq!(
        state
            .resolve_alloc_path(HOLDER, &[true; COUNT], [field])
            .ids,
        [old]
    );
}
