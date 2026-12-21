use super::super::roots::RootSet;
use super::super::store::TypedStore;
use super::bindings::BindingSpec;
use super::identity::{AllocId, CellId, FieldKey, WrapperAge, WrapperId};
use super::places::AddressSet;
use super::publication::{EntryFamilies, FamilyMember, FamilyUpdate, Replacement};
use crate::compiler_frontend::analysis::borrow_checker::state::{
    BorrowState, CapturedValue, Coverage, LocalState, ReceiverDependency, SmallSet, StoredValue,
    ValueAlt, ValueKind,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::overlap::{
    Overlap, PlaceUse, footprint, overlap,
};
use crate::compiler_frontend::hir::ids::BlockId;

pub(in crate::compiler_frontend::analysis::borrow_checker) fn parameter_allocations<
    const N: usize,
>() -> (BorrowState, [AllocId; N]) {
    let mut state = BorrowState::new_uninitialized(N);
    let ids = std::array::from_fn(|local| {
        state.initialize_parameter(local);
        state.local_alloc_ids(local).0[0]
    });
    (state, ids)
}

#[test]
fn allocation_incidence_tracks_store_rekey_join_and_narrow() {
    let (mut state, [root, first, second]) = parameter_allocations::<3>();
    let field = FieldKey::Field(0);
    let holder = state.alloc_child(root, field);
    let address = || {
        AddressSet::from_cells([CellId::Projected(holder, field)], Coverage::Complete)
            .with_singleton_proof()
    };
    state.publish_store(&TypedStore::replace_cells(address(), writable_value(first)));
    state.relate_views(root, second, true);
    state.assert_allocation_incidence();
    let mut other = state.clone();
    other.publish_store(&TypedStore::replace_cells(
        address(),
        writable_value(second),
    ));
    other.assert_allocation_incidence();
    assert!(state.join_in_place(&other));
    state.assert_allocation_incidence();
    let _ = state.retire_slot_value(0, 2);
    state.assert_allocation_incidence();
    state.kill_invisible(&roots(3, &[1]));
    state.assert_allocation_incidence();
}

#[test]
fn final_family_members_preserve_occurrence_and_empty_group_evidence() {
    use super::publication::FamilyMember;

    let (mut state, [holder, old, fresh]) = parameter_allocations::<3>();
    let member = FamilyMember {
        value: writable_value(fresh),
        at_most_once: true,
    };
    let field = FieldKey::Elem;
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
    let mut weak = state.clone();
    weak.publish_family_members(
        &[holder],
        Coverage::Partial,
        field,
        Replacement::Must,
        std::slice::from_ref(&member),
    );
    assert!(weak.alloc_reaches_typed(&[holder], old, true, false));
    assert!(weak.alloc_reaches_typed(&[holder], fresh, true, false));
    weak.assert_allocation_incidence();

    for _ in 0..2 {
        state.publish_family_members(
            &[holder],
            Coverage::Complete,
            field,
            Replacement::Must,
            std::slice::from_ref(&member),
        );
        assert!(state.retained_edge_groups(holder).next().unwrap()[0].single);
    }
    assert!(!state.alloc_reaches_typed(&[holder], old, true, false));
    let mut duplicate = state.clone();
    duplicate.publish_family_members(
        &[holder],
        Coverage::Complete,
        field,
        Replacement::Must,
        &[member.clone(), member.clone()],
    );
    assert!(!duplicate.retained_edge_groups(holder).next().unwrap()[0].single);
    duplicate.remove_alloc_element(&[holder], false, None);
    assert!(duplicate.alloc_reaches_typed(&[holder], fresh, true, false));

    state.remove_alloc_element(&[holder], false, None);
    assert!(!state.alloc_reaches_typed(&[holder], fresh, true, false));
    let lazy = state.alloc_child(holder, field);
    state.publish_family_members(
        &[holder],
        Coverage::Complete,
        field,
        Replacement::May,
        std::slice::from_ref(&member),
    );
    assert!(!state.alloc_reaches_typed(&[holder], lazy, true, false));
    assert!(state.alloc_reaches_typed(&[holder], fresh, true, false));
    assert!(state.retained_edge_groups(holder).next().unwrap()[0].single);
    let mut overlapping = state.clone();
    overlapping.publish_family_members(
        &[holder],
        Coverage::Complete,
        field,
        Replacement::May,
        &[member],
    );
    assert!(!overlapping.retained_edge_groups(holder).next().unwrap()[0].single);
    overlapping.remove_alloc_element(&[holder], false, None);
    assert!(overlapping.alloc_reaches_typed(&[holder], fresh, true, false));
    state.remove_alloc_element(&[holder], false, None);
    assert!(!state.alloc_reaches_typed(&[holder], fresh, true, false));
    overlapping.assert_allocation_incidence();
    state.assert_allocation_incidence();
    duplicate.assert_allocation_incidence();
}

#[test]
fn family_batch_keeps_viewed_and_plain_members_in_the_same_projection() {
    use super::publication::FamilyMember;

    let (mut state, [holder, viewed, plain]) = parameter_allocations::<3>();
    let view = state.call_view_id(1, false, 0);
    state.add_view_member(view, viewed);
    let mut occurrence = writable_value(viewed);
    occurrence.views.push(view);
    let members = [
        FamilyMember {
            value: occurrence,
            at_most_once: true,
        },
        FamilyMember {
            value: writable_value(plain),
            at_most_once: true,
        },
    ];
    state.publish_family_members(
        &[holder],
        Coverage::Complete,
        FieldKey::Elem,
        Replacement::Must,
        &members,
    );
    let mut projected = state.resolve_local_allocs(0);
    state.step_resolved(&mut projected, FieldKey::Elem, &[true; 3]);
    assert!(projected.views.contains(&view));
    assert!(projected.views.contains(&plain));
    assert!(state.alloc_paths_may_share(&projected.ids, &projected.views, &[plain], &[]));
    state.assert_allocation_incidence();
}

#[test]
fn family_batch_retains_absence_on_a_candidate_that_may_be_skipped() {
    use super::publication::FamilyMember;

    let (mut empty, [holder, member]) = parameter_allocations::<2>();
    for family in [FieldKey::Elem, FieldKey::MapKey] {
        empty.publish_family_members(
            &[holder],
            Coverage::Complete,
            family,
            Replacement::Must,
            &[],
        );
        for coverage in [Coverage::Complete, Coverage::Partial] {
            let mut state = empty.clone();
            state.publish_family_members(
                &[holder],
                coverage,
                family,
                Replacement::May,
                &[FamilyMember {
                    value: writable_value(member),
                    at_most_once: true,
                }],
            );
            let mut projected = state.resolve_local_allocs(0);
            state.step_resolved(&mut projected, family, &[true; 2]);
            assert!(projected.ids.contains(&member));
            assert_eq!(projected.may_be_absent, coverage == Coverage::Partial);
            state.publish_family_members(
                &[holder],
                Coverage::Partial,
                family,
                Replacement::Must,
                &[],
            );
            let mut projected = state.resolve_local_allocs(0);
            state.step_resolved(&mut projected, family, &[true; 2]);
            assert!(projected.ids.contains(&member));
            assert!(projected.may_be_absent);
            state.assert_allocation_incidence();
        }
    }
}

#[cfg(all(feature = "timers", feature = "benchmark_counters"))]
#[test]
fn projected_replacement_inspects_only_the_addressed_group() {
    use crate::compiler_frontend::instrumentation::{
        FrontendCounter, capture_counters_for_test, frontend_counter_test_values, lock_counter_test,
    };

    let _guard = lock_counter_test();
    let _capture = capture_counters_for_test();

    let (mut state, [holder, old, fresh, unrelated]) = parameter_allocations::<4>();
    let replace = |state: &mut BorrowState, holder, selector, value| {
        let address = AddressSet::from_cells(
            [CellId::Projected(holder, FieldKey::Field(selector))],
            Coverage::Complete,
        )
        .with_singleton_proof();
        state.publish_store(&TypedStore::replace_cells(address, writable_value(value)));
    };
    for selector in 1..=64 {
        replace(&mut state, holder, selector, old);
        replace(&mut state, unrelated, selector, old);
    }
    let counters = [
        FrontendCounter::BorrowPublisherGroupRowsInspected,
        FrontendCounter::BorrowPublisherGroupRowsMoved,
    ];
    let before = frontend_counter_test_values(&counters);
    for selector in (1..=64).rev().chain(std::iter::once(0)) {
        replace(&mut state, holder, selector, fresh);
    }
    let after = frontend_counter_test_values(&counters);
    assert_eq!(after[0] - before[0], 64);
    assert_eq!(after[1] - before[1], 65);
    assert!(state.alloc_reaches_typed(&[unrelated], old, true, false));
    state.assert_allocation_incidence();
}

pub(in crate::compiler_frontend::analysis::borrow_checker) fn publish_projected_fixture(
    state: &mut BorrowState,
    holder: AllocId,
    key: FieldKey,
    values: &[StoredValue],
) {
    let addresses = AddressSet::from_cells([CellId::Projected(holder, key)], Coverage::Complete)
        .with_singleton_proof();
    state.publish_store(&TypedStore::replace_cells(
        addresses,
        CapturedValue::new(values.to_vec(), Vec::new()),
    ));
}

#[test]
fn allocation_incidence_join_tracks_groups_missing_from_either_predecessor() {
    let (entry, [root, target, view]) = parameter_allocations::<3>();
    let field = FieldKey::Field(0);
    let empty = FieldKey::Field(1);
    let holder = entry.alloc_child(root, field);
    let lazy = entry.alloc_child(holder, empty);
    let mut left = entry.clone();
    publish_projected_fixture(&mut left, holder, empty, &[]);
    let mut right = entry;
    right.record_constructed_value(
        holder,
        field,
        &CapturedValue::new(
            vec![StoredValue {
                id: target,
                writable: true,
            }],
            Vec::new(),
        ),
        true,
    );
    right.relate_views(root, view, true);
    assert!(!left.alloc_reaches_typed(&[root], lazy, true, false));
    assert!(!left.alloc_reaches_typed(&[root], target, true, false));
    let mut merged = left.clone();
    assert!(merged.join_in_place(&right));
    assert!(right.join_in_place(&left));
    for state in [&merged, &right] {
        state.assert_allocation_incidence();
        assert!(state.alloc_reaches_typed(&[root], lazy, true, false));
        assert!(state.alloc_reaches_typed(&[root], target, true, false));
        assert!(state.alloc_paths_may_share(&[root], &[], &[view], &[]));
    }
    assert_eq!(merged, right);
}

pub(in crate::compiler_frontend::analysis::borrow_checker) fn roots(
    count: usize,
    members: &[usize],
) -> RootSet {
    let mut roots = RootSet::empty(count);
    for &member in members {
        roots.insert(member);
    }
    roots
}

pub(in crate::compiler_frontend::analysis::borrow_checker) fn slot(local: usize) -> CellId {
    CellId::Slot(WrapperId::current(local))
}

pub(in crate::compiler_frontend::analysis::borrow_checker) fn set_link(
    state: &mut BorrowState,
    count: usize,
    local: usize,
    source: usize,
    writable: bool,
) {
    state.set_binding(
        local,
        BindingSpec::Link {
            source: WrapperId::current(source),
            writable,
        },
        RootSet::empty(count),
        RootSet::empty(count),
    );
}

pub(in crate::compiler_frontend::analysis::borrow_checker) fn writable_value(
    id: AllocId,
) -> CapturedValue {
    CapturedValue::new(vec![StoredValue { id, writable: true }], Vec::new())
}

#[test]
fn place_resolution_distinguishes_complete_many_from_partial_singleton() {
    const COUNT: usize = 4;
    let mut state = BorrowState::new_uninitialized(COUNT);
    for local in 0..COUNT {
        state.initialize_parameter(local);
    }
    let first = state.local_alloc_ids(1).0[0];
    let second = state.local_alloc_ids(2).0[0];
    let child = state.local_alloc_ids(3).0[0];
    let left = FieldKey::Field(0);
    let right = FieldKey::Field(1);
    state.bind_alloc_ids(0, &[first, second], false);

    let resolve = |state: &BorrowState, key| {
        let mut place = state.resolve_place_path(0, &[true; COUNT], [key]);
        state.load_place_content(&mut place, &[true; COUNT], false);
        place
    };
    let read = resolve(&state, left);
    let write = resolve(&state, right);
    assert_eq!(read.address.coverage, Coverage::Complete);
    assert_eq!(read.traversal_coverage, Coverage::Complete);
    assert_eq!(read.address.cells().len(), 2);
    assert_eq!(read.address.definite(), None);
    assert_eq!(
        overlap(
            &state,
            &footprint(&read, PlaceUse::Read),
            &footprint(&write, PlaceUse::WriteEntries)
        ),
        Overlap::No,
    );

    for key in [left, right] {
        state.record_constructed_value(
            first,
            key,
            &CapturedValue::new(
                vec![StoredValue {
                    id: child,
                    writable: true,
                }],
                Vec::new(),
            ),
            true,
        );
    }
    let read = resolve(&state, left);
    let write = resolve(&state, right);
    assert_eq!(
        overlap(
            &state,
            &footprint(&read, PlaceUse::Read),
            &footprint(&write, PlaceUse::WriteEntries)
        ),
        Overlap::Yes,
    );

    state.set_binding(
        0,
        BindingSpec::Alias {
            addresses: AddressSet::from_cells([slot(1)], Coverage::Partial),
            route_roots: RootSet::empty(COUNT),
        },
        RootSet::empty(COUNT),
        RootSet::empty(COUNT),
    );
    let partial = resolve(&state, left);
    assert_eq!(partial.address.cells(), [CellId::Projected(first, left)]);
    let sibling = state.resolve_place_path(1, &[true; COUNT], [right]);
    assert!(
        !sibling
            .address
            .cells()
            .contains(&partial.address.cells()[0])
    );
    assert_eq!(partial.address.coverage, Coverage::Partial);
    assert_eq!(partial.traversal_coverage, Coverage::Partial);
    assert_eq!(partial.address.definite(), None);
    assert_eq!(
        overlap(
            &state,
            &footprint(&partial, PlaceUse::Read),
            &footprint(&sibling, PlaceUse::Replace)
        ),
        Overlap::Unknown,
    );
    assert_eq!(partial.content.unwrap().coverage, Coverage::Partial);
    set_link(&mut state, COUNT, 0, 1, true);
    let through = state.resolve_place_path(0, &[true; COUNT], []);
    assert_eq!(through.address.definite(), Some(slot(1)));
    assert!(through.names_terminal_slot(WrapperId::current(1)));
    assert!(!through.names_terminal_slot(WrapperId::current(2)));
    let projected = state.resolve_place_path(0, &[true; COUNT], [left]);
    assert_eq!(projected.projection_owner(), Some(WrapperId::current(1)));
}

#[test]
fn known_address_does_not_depend_on_terminal_payload() {
    let mut state = BorrowState::new_uninitialized(2);
    state.initialize_parameter(0);
    state.initialize_parameter(1);
    let holder = state.local_alloc_ids(0).0[0];
    let readonly = state.local_alloc_ids(1).0[0];
    let field = FieldKey::Field(0);
    let cell = CellId::Projected(holder, field);
    state.record_constructed_value(
        holder,
        field,
        &CapturedValue::new(
            vec![StoredValue {
                id: readonly,
                writable: false,
            }],
            Vec::new(),
        ),
        true,
    );

    let mut place = state.resolve_place_path(0, &[true, false], [field]);
    assert_eq!(place.address.definite(), Some(cell));
    assert_eq!(place.traversal.as_slice(), [slot(0)]);
    assert!(place.content.is_none());
    state.load_place_content(&mut place, &[true, false], false);
    assert_eq!(place.address.definite(), Some(cell));
    assert_eq!(place.cell_restriction(), None);
    let content = place.content.unwrap();
    assert!(content.readonly);
    assert_eq!(content.coverage, Coverage::Complete);
    assert_eq!(content.ids, [readonly]);

    let mut scalar = state.resolve_place_path(0, &[true, false], [field]);
    state.load_place_content(&mut scalar, &[true, false], true);
    assert_eq!(scalar.address.definite(), Some(cell));
    let content = scalar.content.unwrap();
    assert!(content.ids.is_empty());
    assert!(!content.may_be_absent);
    assert_eq!(content.coverage, Coverage::Complete);

    state.publish_store(&TypedStore::replace_cells(
        place.address,
        CapturedValue::default(),
    ));
    let mut absent = state.resolve_place_path(0, &[true, false], [field]);
    state.load_place_content(&mut absent, &[true, false], false);
    assert_eq!(absent.address.definite(), Some(cell));
    let content = absent.content.unwrap();
    assert!(content.ids.is_empty());
    assert!(content.may_be_absent);
    assert_eq!(content.coverage, Coverage::Complete);
    assert_eq!(content.holder_coverage(), Coverage::Partial);
}

#[test]
fn nested_field_replacement_observes_prefixes_but_not_old_payload() {
    let mut state = BorrowState::new_uninitialized(3);
    for local in 0..3 {
        state.initialize_parameter(local);
    }
    let root = state.local_alloc_ids(0).0[0];
    let field = FieldKey::Field(0);
    let key = FieldKey::Field(1);
    let child = state.alloc_child(root, field);
    let old = state.local_alloc_ids(1).0[0];
    let new = state.local_alloc_ids(2).0[0];
    state.record_constructed_value(
        child,
        key,
        &CapturedValue::new(
            vec![StoredValue {
                id: old,
                writable: false,
            }],
            Vec::new(),
        ),
        true,
    );

    let mutability = [true, false, true];
    let destination = state.resolve_place_path(0, &mutability, [field, key]);
    assert_eq!(
        destination.traversal.as_slice(),
        [slot(0), CellId::Projected(root, field)]
    );
    assert_eq!(
        destination.address.definite(),
        Some(CellId::Projected(child, key))
    );
    assert!(destination.content.is_none());
    assert_eq!(destination.cell_restriction(), None);
    state.publish_store(&TypedStore::replace_cells(
        destination.address,
        writable_value(new),
    ));
    let captured = state.resolve_alloc_path(0, &mutability, [field, key]);
    assert_eq!(captured.ids, [new]);
    assert!(!captured.readonly);
    assert_eq!(state.local_alloc_ids(1).0, [old]);
}

#[test]
fn write_through_joined_alias_replaces_its_readonly_observation() {
    assert_joined_projected_write([(0, FieldKey::Field(0)), (1, FieldKey::Field(0))]);
    assert_joined_projected_write([(0, FieldKey::Field(0)), (0, FieldKey::Field(1))]);
}

fn assert_joined_projected_write(routes: [(usize, FieldKey); 2]) {
    const LEFT: usize = 0;
    const RIGHT: usize = 1;
    const OLD: usize = 2;
    const NEW: usize = 3;
    const WRITER: usize = 4;
    const LOCAL_COUNT: usize = 5;
    let mut state = BorrowState::new_uninitialized(LOCAL_COUNT);
    for slot in [LEFT, RIGHT, OLD, NEW] {
        state.initialize_parameter(slot);
    }
    let old = state.local_alloc_ids(OLD).0[0];
    let new = state.local_alloc_ids(NEW).0[0];
    let cells = routes.map(|(local, field)| (state.local_alloc_ids(local).0[0], field));
    for (holder, field) in cells {
        state.record_constructed_value(
            holder,
            field,
            &CapturedValue::new(
                vec![StoredValue {
                    id: old,
                    writable: false,
                }],
                Vec::new(),
            ),
            true,
        );
    }
    let mut alternate = state.clone();
    for ((branch, (origin, _)), (holder, field)) in
        [(&mut state, routes[0]), (&mut alternate, routes[1])]
            .into_iter()
            .zip(cells)
    {
        branch.set_binding(
            WRITER,
            BindingSpec::Projected {
                addresses: AddressSet::from_cells(
                    [CellId::Projected(holder, field)],
                    Coverage::Complete,
                ),
                origin: WrapperId::current(origin),
                owner: Some(WrapperId::current(origin)),
                writable: true,
                isolated: false,
                route_roots: roots(LOCAL_COUNT, &[origin]),
            },
            RootSet::empty(LOCAL_COUNT),
            RootSet::empty(LOCAL_COUNT),
        );
    }
    assert!(state.join_in_place(&alternate));

    let addresses = state.resolve_cells(WRITER);
    assert_eq!(addresses.coverage, Coverage::Complete);
    assert_eq!(addresses.cells().len(), cells.len());
    for (holder, field) in cells {
        assert!(
            addresses
                .cells()
                .contains(&CellId::Projected(holder, field))
        );
    }
    assert_eq!(addresses.definite(), None);
    let store =
        TypedStore::write_through(addresses, writable_value(new), Replacement::Must, WRITER);
    state.publish_store(&store);

    let writer = state.resolve_local_allocs(WRITER);
    assert_eq!(writer.ids, [new]);
    assert!(
        !writer.readonly,
        "the old immutable allocation is no longer observed"
    );
    for (local, field) in routes {
        let possible = state.resolve_alloc_path(local, &[true; LOCAL_COUNT], [field]);
        assert!(possible.ids.contains(&old));
        assert!(possible.ids.contains(&new));
        assert!(
            possible.readonly,
            "each possible referent may still contain the old value"
        );
    }
}

#[test]
fn diamond_keeps_a_readonly_restriction_on_a_shared_suffix() {
    let mut left = BorrowState::new_uninitialized(5);
    left.initialize_parameter(0);
    set_link(&mut left, 5, 1, 0, true);
    set_link(&mut left, 5, 2, 1, true);
    set_link(&mut left, 5, 3, 1, false);
    let mut right = left.clone();
    set_link(&mut left, 5, 4, 2, true);
    set_link(&mut right, 5, 4, 3, true);
    let mutable = [true; 5];
    assert!(
        left.resolve_place_path(4, &mutable, [])
            .wrapper_readonly_source()
            .is_none()
    );
    assert_eq!(
        right
            .resolve_place_path(4, &mutable, [])
            .wrapper_readonly_source(),
        Some(3)
    );
    let readonly_middle = [true, false, true, true, true];
    assert_eq!(
        left.resolve_place_path(4, &readonly_middle, [])
            .wrapper_readonly_source(),
        Some(1)
    );

    for (mut state, other) in [(left.clone(), &right), (right.clone(), &left)] {
        assert!(state.join_in_place(other));
        let resolved = state.resolve_place_path(4, &mutable, []);
        assert_eq!(resolved.address.cells(), &[slot(0)]);
        assert_eq!(resolved.address.definite(), Some(slot(0)));
        assert_eq!(resolved.wrapper_readonly_source(), Some(3));
        let route = state.binding(4).route_roots();
        assert!(route.contains(2) && route.contains(3));
    }
}

#[test]
fn cyclic_arm_leaves_a_known_slot_possible_but_not_definite() {
    let mut state = BorrowState::new_uninitialized(3);
    state.initialize_parameter(0);
    set_link(&mut state, 3, 1, 0, true);
    set_link(&mut state, 3, 2, 1, true);
    let mut cyclic = state.clone();
    set_link(&mut cyclic, 3, 1, 2, true);
    assert!(state.join_in_place(&cyclic));

    for local in [1, 2] {
        let addresses = state.resolve_cells(local);
        assert_eq!(addresses.cells(), &[slot(0)]);
        assert_eq!(addresses.coverage, Coverage::Partial);
        assert_eq!(addresses.definite(), None);
    }
}

#[test]
fn escaped_slot_retains_prior_address_but_pristine_definition_does_not_retire() {
    let mut state = BorrowState::new_uninitialized(3);
    state.initialize_parameter(0);
    set_link(&mut state, 3, 1, 0, true);
    let fresh_slot = || LocalState::slot_from_value_roots(RootSet::empty(3));
    state.rebind_local(0, fresh_slot(), 0);
    let addresses = state.resolve_cells(1);
    assert_eq!(
        addresses.cells(),
        &[CellId::Slot(WrapperId {
            local: 0,
            age: WrapperAge::Prior
        })],
    );
    assert_eq!(addresses.coverage, Coverage::Complete);
    assert_eq!(addresses.definite(), None);
    assert_eq!(state.resolve_cells(0).definite(), Some(slot(0)));

    assert!(state.has_pristine_alloc_binding(2));
    assert!(state.can_publish_first_definition(2));
    state.rebind_local(2, fresh_slot(), 1);
    assert!(!state.has_wrapped_binding(2));
    assert_eq!(state.resolve_cells(2).definite(), Some(slot(2)));
}

fn test_copy(state: &mut BorrowState, from: usize, to: usize, site: u32) {
    let source = state.resolve_local_allocs(from);
    let site = state.site_id(site, BlockId(0), &Default::default());
    let ids = state.copy_alloc_graph(&source, site);
    assert!(!ids.is_empty());
    state.bind_alloc_ids(to, &ids, false);
}

fn overlaps(left: &[AllocId], right: &[AllocId]) -> bool {
    left.iter().any(|value| right.contains(value))
}

#[test]
fn copied_nested_sharing_is_pairwise_not_transitive() {
    let mut state = BorrowState::new_uninitialized(4);
    for slot in 0..4 {
        state.initialize_parameter(slot);
    }
    let root = state.local_alloc_ids(0).0[0];
    let common = state.local_alloc_ids(1).0[0];
    let inner = FieldKey::Field(8);
    let mut views = Vec::new();
    for ordinal in 0..3 {
        let key = FieldKey::Field(ordinal);
        let holder = state.alloc_child(root, key);
        let view = state.call_view_id(1, false, ordinal);
        state.record_constructed_value(
            holder,
            inner,
            &CapturedValue::new(
                vec![StoredValue {
                    id: common,
                    writable: true,
                }],
                Vec::new(),
            ),
            true,
        );
        state.add_view_member(view, common);
        state.link_view(holder, inner, view);
        views.push(view);
    }
    state.relate_views(views[0], views[1], true);
    state.relate_views(views[1], views[2], true);
    state.relate_views(views[0], views[2], false);

    test_copy(&mut state, 0, 2, 80);
    test_copy(&mut state, 2, 3, 81);
    for binding in [2, 3] {
        let slots = [0, 1, 2].map(|field| {
            state
                .resolve_alloc_path(binding, &[true; 4], [FieldKey::Field(field), inner])
                .ids
        });
        assert!(overlaps(&slots[0], &slots[1]));
        assert!(overlaps(&slots[1], &slots[2]));
        assert!(!overlaps(&slots[0], &slots[2]));
        assert!(slots.iter().all(|slot| !slot.contains(&common)));
    }
}

#[test]
fn view_rows_are_exclusive_only_within_one_recent_call_support() {
    let mut state = BorrowState::new_uninitialized(1);
    state.initialize_parameter(0);
    let object = state.local_alloc_ids(0).0[0];
    let first = state.call_row_view_id(1, false, 0, 0);
    let other_row = state.call_row_view_id(1, false, 0, 1);
    let independent = state.call_row_view_id(1, false, 1, 0);
    for view in [first, other_row, independent] {
        state.add_view_member(view, object);
    }
    let share = |state: &BorrowState, left, right| {
        state.alloc_paths_may_share(&[object], &[left], &[object], &[right])
    };
    assert!(!share(&state, first, other_row));
    assert!(share(&state, first, independent));
    state.age_call_storage(1);
    assert!(share(
        &state,
        state.aged_call_allocation(first, 1),
        state.aged_call_allocation(other_row, 1),
    ));
}

#[test]
fn publisher_kills_scalar_payload_only_for_an_exact_definite_replacement() {
    let (mut entry, [receiver, holder, other]) = parameter_allocations::<3>();
    let field = FieldKey::Field(0);
    let cell = CellId::Projected(holder, field);
    let other_cell = CellId::Projected(other, field);
    let old = ValueAlt {
        kind: ValueKind::Scalar,
        deps: vec![
            ReceiverDependency::Lookup {
                entries: [receiver].into_iter().collect(),
                coverage: Coverage::Complete,
            },
            ReceiverDependency::Selection(CellId::Slot(WrapperId::current(2))),
        ],
    };
    let capture = CapturedValue {
        alternatives: vec![old.clone()],
        ..Default::default()
    };
    for candidate in [holder, other] {
        entry.record_constructed_value(candidate, field, &capture, true);
    }
    let fresh = ValueAlt::plain(ValueKind::Scalar);
    let replacement_value = CapturedValue {
        alternatives: vec![fresh.clone()],
        ..Default::default()
    };

    for (addressed, coverage, replacement, exact) in [
        (&[cell][..], Coverage::Complete, Replacement::May, false),
        (&[cell][..], Coverage::Partial, Replacement::Must, false),
        (
            &[cell, other_cell][..],
            Coverage::Complete,
            Replacement::Must,
            false,
        ),
        (&[cell][..], Coverage::Complete, Replacement::Must, true),
    ] {
        let mut state = entry.clone();
        let mut addresses = AddressSet::from_cells(addressed.iter().copied(), coverage);
        if addressed.len() == 1 {
            addresses = addresses.with_singleton_proof();
        }
        let store = match replacement {
            Replacement::May => TypedStore::write_cells(addresses, replacement_value.clone()),
            Replacement::Must => TypedStore::replace_cells(addresses, replacement_value.clone()),
        };
        let receipt = state.publish_store(&store);
        if exact {
            assert_eq!(receipt.definite_old, [(cell, vec![old.clone()])]);
            assert_eq!(state.value_cell(cell), std::slice::from_ref(&fresh));
        } else {
            assert!(receipt.definite_old.is_empty());
            assert!(state.value_cell(cell).contains(&old));
        }
        assert!(state.value_cell(cell).contains(&fresh));
        assert!(state.value_cell(other_cell).contains(&old));
        assert_eq!(
            state.value_cell(other_cell).contains(&fresh),
            addressed.contains(&other_cell)
        );
    }
}

#[test]
fn retirement_rekeys_selection_cells_in_retained_values() {
    let (mut state, [holder, selected]) = parameter_allocations::<2>();
    let field = FieldKey::Field(0);
    let selection = CellId::Projected(selected, field);
    let slot = CellId::Slot(WrapperId::current(1));
    state.record_constructed_value(
        holder,
        field,
        &CapturedValue {
            alternatives: vec![ValueAlt {
                kind: ValueKind::Scalar,
                deps: vec![
                    ReceiverDependency::Selection(selection),
                    ReceiverDependency::Selection(slot),
                ],
            }],
            ..Default::default()
        },
        true,
    );
    let retirement = state.retire_binding_allocation(1, 3);
    let mut retired = selected;
    retirement.remap_id(&state, &mut retired);
    let deps = &state.value_cell(CellId::Projected(holder, field))[0].deps;
    assert!(
        deps.contains(&ReceiverDependency::Selection(CellId::Projected(
            retired, field
        )))
    );
    assert!(deps.contains(&ReceiverDependency::Selection(CellId::Slot(
        retirement.remap_wrapper(WrapperId::current(1))
    ))));
}

#[test]
fn retirement_preserves_distinct_dependencies_on_one_allocation() {
    let mut state = BorrowState::new_uninitialized(3);
    for local in 0..3 {
        state.initialize_parameter(local);
    }
    let holder = state.local_alloc_ids(0).0[0];
    let other = state.local_alloc_ids(1).0[0];
    let child = StoredValue {
        id: state.local_alloc_ids(2).0[0],
        writable: true,
    };
    let key = FieldKey::Field(0);
    let alternatives = [holder, other].map(|receiver| ValueAlt {
        kind: ValueKind::Allocation(child),
        deps: vec![
            ReceiverDependency::Lookup {
                entries: [receiver].into_iter().collect(),
                coverage: Coverage::Complete,
            },
            ReceiverDependency::Selection(CellId::Slot(WrapperId::current(2))),
        ],
    });
    state.record_constructed_value(
        holder,
        key,
        &CapturedValue {
            values: vec![child],
            alternatives: alternatives.to_vec(),
            ..Default::default()
        },
        true,
    );
    let retirement = state.retire_slot_value(0, 1);
    let mut retired = holder;
    retirement.remap_id(&state, &mut retired);
    let (cell, retained) = state.value_cells().next().unwrap();
    assert_eq!(cell, CellId::Projected(retired, key));
    assert_ne!(holder, retired);
    assert_eq!(retained.len(), 2);
    assert!(retained.iter().all(|alt| {
        alt.kind == ValueKind::Allocation(child)
            && alt
                .deps
                .contains(&ReceiverDependency::Selection(CellId::Slot(
                    WrapperId::current(2),
                )))
    }));
    assert!(
        retained
            .iter()
            .any(|alt| alt.deps[0].entries() == [retired])
    );
    assert!(retained.iter().any(|alt| alt.deps[0].entries() == [other]));
}

#[test]
fn family_erase_receipt_distinguishes_exact_partial_and_multiple_receivers() {
    let mut entry = BorrowState::new_uninitialized(2);
    entry.initialize_parameter(0);
    entry.initialize_parameter(1);
    let receiver = entry.local_alloc_ids(0).0[0];
    let other = entry.local_alloc_ids(1).0[0];
    let payload = CapturedValue {
        alternatives: vec![ValueAlt {
            kind: ValueKind::Scalar,
            deps: vec![ReceiverDependency::Lookup {
                entries: [other].into_iter().collect(),
                coverage: Coverage::Complete,
            }],
        }],
        ..Default::default()
    };
    let keys = [FieldKey::Elem, FieldKey::MapKey];
    for key in keys {
        entry.record_constructed_value(receiver, key, &payload, true);
    }
    for (receivers, coverage, exact) in [
        (vec![receiver], Coverage::Complete, true),
        (vec![receiver], Coverage::Partial, false),
        (vec![receiver, other], Coverage::Complete, false),
    ] {
        let mut state = entry.clone();
        let receipt = state.publish_store(&TypedStore::reset_families(
            receivers,
            coverage,
            EntryFamilies::MapEntries,
        ));
        let erased = receipt
            .definite_old
            .into_iter()
            .map(|(cell, values)| {
                assert_eq!(values, payload.alternatives);
                cell
            })
            .collect::<Vec<_>>();
        if exact {
            assert_eq!(erased, keys.map(|key| CellId::Projected(receiver, key)));
        } else {
            assert!(erased.is_empty());
        }
        assert_eq!(state.value_cells().count(), if exact { 0 } else { 2 });
    }
}

#[test]
fn setting_and_clearing_entries_do_not_replace_the_receiver_slot() {
    let (mut entry, [receiver, replacement, dependency]) = parameter_allocations::<3>();
    let scalar_from = |id| ValueAlt {
        kind: ValueKind::Scalar,
        deps: vec![ReceiverDependency::Lookup {
            entries: SmallSet::One(id),
            coverage: Coverage::Complete,
        }],
    };
    let old = scalar_from(dependency);
    let new = scalar_from(replacement);
    let capture = |value: &ValueAlt| CapturedValue {
        alternatives: vec![value.clone()],
        ..Default::default()
    };
    let keys = [FieldKey::MapKey, FieldKey::Elem];
    for key in keys {
        entry.record_constructed_value(receiver, key, &capture(&old), true);
        entry.record_constructed_value(replacement, key, &capture(&new), true);
        let receipt = entry.publish_store(&TypedStore::Family {
            receivers: SmallSet::One(receiver),
            coverage: Coverage::Complete,
            update: FamilyUpdate::Extend(
                key,
                FamilyMember {
                    value: capture(&new),
                    at_most_once: true,
                },
            ),
        });
        let family = entry.value_cell(CellId::Projected(receiver, key));
        assert!(family.contains(&old) && family.contains(&new));
        assert!(receipt.definite_old.is_empty());
    }
    assert_eq!(entry.local_alloc_ids(0).0, [receiver]);

    let mut cleared = entry.clone();
    let clear = cleared.publish_store(&TypedStore::reset_families(
        vec![receiver],
        Coverage::Complete,
        EntryFamilies::MapEntries,
    ));
    assert_eq!(cleared.local_alloc_ids(0).0, [receiver]);
    for key in keys {
        let cell = CellId::Projected(receiver, key);
        assert!(cleared.value_cell(cell).is_empty());
        assert!(clear.definite_old.iter().any(|(erased, values)| {
            *erased == cell && values.contains(&old) && values.contains(&new)
        }));
        assert_eq!(
            cleared.value_cell(CellId::Projected(replacement, key)),
            std::slice::from_ref(&new)
        );
    }

    let retirement = entry.retire_slot_value(0, 2);
    let mut retained = receiver;
    retirement.remap_id(&entry, &mut retained);
    let replace = entry.publish_store(&TypedStore::replace_cells(
        entry.resolve_cells(0),
        writable_value(replacement),
    ));
    assert_eq!(entry.local_alloc_ids(0).0, [replacement]);
    for key in keys {
        let cell = CellId::Projected(retained, key);
        let family = entry.value_cell(cell);
        assert!(family.contains(&old) && family.contains(&new));
        assert!(
            replace
                .definite_old
                .iter()
                .all(|(erased, _)| *erased != cell)
        );
    }
}

#[test]
fn proven_sole_remove_erases_member_and_keeps_detachment() {
    let mut state = BorrowState::new_uninitialized(4);
    for local in 0..4 {
        state.initialize_parameter(local);
    }
    let holder = state.local_alloc_ids(0).0[0];
    let old_receiver = state.local_alloc_ids(1).0[0];
    // A lazy Elem child summarises arbitrarily many entries and cannot prove a sole member.
    let child = StoredValue {
        id: state.local_alloc_ids(3).0[0],
        writable: true,
    };
    let value = CapturedValue {
        values: vec![child],
        alternatives: vec![ValueAlt {
            kind: ValueKind::Allocation(child),
            deps: vec![ReceiverDependency::Lookup {
                entries: [old_receiver].into_iter().collect(),
                coverage: Coverage::Complete,
            }],
        }],
        ..Default::default()
    };
    state.record_constructed_value(holder, FieldKey::Elem, &value, true);
    let result = state.resolve_cells(2);
    state.publish_store(&TypedStore::receive_result(result, value.clone(), 2, false));
    let receipt = state.remove_alloc_element(&[holder], false, Some(2));
    assert_eq!(
        receipt.definite_old,
        [(
            CellId::Projected(holder, FieldKey::Elem),
            value.alternatives.clone(),
        )]
    );
    assert!(state.detached_from(2, &[holder]));
    assert_eq!(
        state
            .capture_jump_value(2, false, false)
            .unwrap()
            .alternatives,
        value.alternatives
    );
}

#[test]
fn exact_store_replaces_view_but_weak_store_preserves_old_value_and_siblings() {
    let mut state = BorrowState::new_uninitialized(6);
    for slot in 0..6 {
        state.initialize_parameter(slot);
    }
    let root = state.local_alloc_ids(0).0[0];
    let old = state.local_alloc_ids(1).0[0];
    let new = state.local_alloc_ids(2).0[0];
    let wrapper = state.local_alloc_ids(3).0[0];
    let left = FieldKey::Field(0);
    let right = FieldKey::Field(1);
    let old_view = state.call_view_id(1, false, 0);
    let right_view = state.call_view_id(1, false, 1);
    for (field, view) in [(left, old_view), (right, right_view)] {
        state.record_constructed_value(
            root,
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
        state.add_view_member(view, old);
        state.link_view(root, field, view);
    }
    state.relate_views(old_view, right_view, true);

    let old_value = state.resolve_alloc_path(0, &[true; 6], [left]);
    let right_value = state.resolve_alloc_path(0, &[true; 6], [right]);
    let cell = CellId::Projected(root, left);
    let partial = AddressSet::from_cells([cell], Coverage::Partial).with_singleton_proof();
    assert_eq!(partial.definite(), None);
    assert!(state.alloc_singular(root));
    let exact = AddressSet::from_cells([cell], Coverage::Complete).with_singleton_proof();
    let mut weak = state.clone();
    weak.publish_store(&TypedStore::replace_cells(partial, writable_value(new)));
    state.publish_store(&TypedStore::replace_cells(exact, writable_value(new)));
    let left_now = state.resolve_alloc_path(0, &[true; 6], [left]);
    let left_weak = weak.resolve_alloc_path(0, &[true; 6], [left]);
    assert!(left_weak.ids.contains(&old) && left_weak.ids.contains(&new));
    assert_eq!(weak.resolve_alloc_path(0, &[true; 6], [right]).ids, [old]);
    let shares_right = |state: &BorrowState, capture: &_| {
        let capture: &crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::places::ResolvedPlace = capture;
        state.alloc_paths_may_share(
            &capture.ids,
            &capture.views,
            &right_value.ids,
            &right_value.views,
        )
    };
    assert!(!shares_right(&state, &left_now));
    assert!(shares_right(&weak, &left_weak));
    assert!(shares_right(&state, &old_value));

    for (key, capture) in [(left, old_value), (right, right_value)] {
        for id in capture.ids {
            state.record_constructed_value(
                wrapper,
                key,
                &CapturedValue::new(vec![StoredValue { id, writable: true }], Vec::new()),
                true,
            );
        }
        for &view in &capture.views {
            state.link_view(wrapper, key, view);
        }
    }
    test_copy(&mut state, 3, 4, 82);
    let first = state.resolve_alloc_path(4, &[true; 6], [left]);
    let second = state.resolve_alloc_path(4, &[true; 6], [right]);
    assert!(overlaps(&first.ids, &second.ids));
}

#[test]
fn joining_covered_paths_does_not_intersect_joined_marginals() {
    let mut entry = BorrowState::new_uninitialized(4);
    for slot in 0..4 {
        entry.initialize_parameter(slot);
    }
    let root = entry.local_alloc_ids(0).0[0];
    let a = entry.local_alloc_ids(1).0[0];
    let b = entry.local_alloc_ids(2).0[0];
    let left = FieldKey::Field(0);
    let right = FieldKey::Field(1);
    let left_view = entry.call_view_id(3, false, 0);
    let right_view = entry.call_view_id(3, false, 1);
    let arm = |mut state: BorrowState, a, b| {
        for (field, id, view) in [(left, a, left_view), (right, b, right_view)] {
            state.record_constructed_value(
                root,
                field,
                &CapturedValue::new(vec![StoredValue { id, writable: true }], Vec::new()),
                true,
            );
            state.add_view_member(view, id);
            state.link_view(root, field, view);
        }
        state.relate_views(left_view, right_view, false);
        state
    };
    let mut state = arm(entry.clone(), a, b);
    state.join_in_place(&arm(entry, b, a));
    let a = state.resolve_alloc_path(0, &[true; 4], [left]);
    let b = state.resolve_alloc_path(0, &[true; 4], [right]);
    assert_eq!(a.ids, b.ids);
    assert!(!state.alloc_paths_may_share(&a.ids, &a.views, &b.ids, &b.views));
    test_copy(&mut state, 0, 3, 83);
    let a = state.resolve_alloc_path(3, &[true; 4], [left]);
    let b = state.resolve_alloc_path(3, &[true; 4], [right]);
    assert!(!overlaps(&a.ids, &b.ids));
}

#[test]
fn construction_revisits_keep_plain_children_next_to_tracked_occurrences() {
    let mut entry = BorrowState::new_uninitialized(2);
    for slot in 0..2 {
        entry.initialize_parameter(slot);
    }
    let root = entry.local_alloc_ids(0).0[0];
    let shared = entry.local_alloc_ids(1).0[0];
    let field = FieldKey::Field(0);
    let tracked = entry.call_view_id(3, false, 0);
    let other = entry.call_view_id(3, false, 1);
    entry.add_view_member(tracked, shared);
    entry.add_view_member(other, shared);
    entry.relate_views(tracked, other, false);
    let value = StoredValue {
        id: shared,
        writable: true,
    };
    for tracked_first in [false, true] {
        let mut state = entry.clone();
        let ordinary = |state: &mut BorrowState| {
            state.record_constructed_value(
                root,
                field,
                &CapturedValue::new(vec![value], Vec::new()),
                false,
            )
        };
        let precise = |state: &mut BorrowState| {
            state.record_constructed_value(
                root,
                field,
                &CapturedValue::new(vec![value], vec![tracked]),
                false,
            );
        };
        if tracked_first {
            precise(&mut state);
            ordinary(&mut state);
        } else {
            ordinary(&mut state);
            precise(&mut state);
        }
        let result = state.resolve_alloc_path(0, &[true; 2], [field]);
        assert!(state.alloc_paths_may_share(&result.ids, &result.views, &[shared], &[other]));
        assert!(result.views.contains(&tracked));
    }
}
