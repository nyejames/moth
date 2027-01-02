use super::super::overlap::{AccessFootprint, Overlap, PlaceUse, overlap};
use super::OperandAccessIndex;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::{
    AllocId, CellId, FieldKey, WrapperId,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::places::{
    AddressSet, ResolvedPlace,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::transfer_tests::{
    parameter_allocations, publish_projected_fixture,
};
use crate::compiler_frontend::analysis::borrow_checker::state::{
    BorrowState, CapturedValue, Coverage, StoredValue,
};

pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn graph_access(
    id: AllocId,
    views: Vec<AllocId>,
    usage: PlaceUse,
) -> AccessFootprint {
    let mut access = AccessFootprint::cells(AddressSet::from_cells([], Coverage::Complete), usage);
    access.content = Some(ResolvedPlace::from_values(
        &[StoredValue { id, writable: true }],
        views,
    ));
    access
}

fn projected_replacement(holder: AllocId, field: FieldKey) -> AccessFootprint {
    AccessFootprint::cells(
        AddressSet::from_cells([CellId::Projected(holder, field)], Coverage::Complete),
        PlaceUse::Replace,
    )
}

#[test]
fn partial_projected_addresses_remain_disjoint_only_from_known_slots() {
    let (state, [holder]) = parameter_allocations::<1>();
    let mut holders = ResolvedPlace::from_values(
        &[StoredValue {
            id: holder,
            writable: true,
        }],
        Vec::new(),
    );
    holders.coverage = Coverage::Partial;
    let projected = AccessFootprint::cells(
        state.project_addresses(&holders, FieldKey::Elem),
        PlaceUse::Read,
    );
    let slot = AccessFootprint::cells(
        AddressSet::from_cells([CellId::Slot(WrapperId::current(0))], Coverage::Complete),
        PlaceUse::Replace,
    );
    let unknown = AccessFootprint::cells(
        AddressSet::from_cells(
            [CellId::Projected(holder, FieldKey::Elem)],
            Coverage::Partial,
        ),
        PlaceUse::Read,
    );
    let projected_write = projected_replacement(holder, FieldKey::Elem);

    assert_eq!(overlap(&state, &slot, &projected), Overlap::No);
    assert_eq!(overlap(&state, &slot, &unknown), Overlap::Unknown);
    assert_eq!(overlap(&state, &projected_write, &projected), Overlap::Yes);
}

#[test]
fn discriminant_and_payload_reads_protect_only_selected_storage() {
    let (state, [subject, other]) = parameter_allocations::<2>();
    let payload = FieldKey::Payload {
        variant: 0,
        field: 0,
    };
    let sibling = FieldKey::Field(0);
    let selected = graph_access(subject, vec![], PlaceUse::ReadDiscriminant);
    let selected_payload = AccessFootprint::cells(
        AddressSet::from_cells([CellId::Projected(subject, payload)], Coverage::Complete),
        PlaceUse::Read,
    );
    let replace_payload = projected_replacement(subject, payload);
    let replace_sibling = projected_replacement(subject, sibling);
    let replace_other = graph_access(other, vec![], PlaceUse::Mutate { deep: true });
    let replace_subject = graph_access(subject, vec![], PlaceUse::Mutate { deep: true });

    assert_eq!(overlap(&state, &replace_subject, &selected), Overlap::Yes);
    assert_eq!(overlap(&state, &replace_other, &selected), Overlap::No);
    assert_eq!(overlap(&state, &replace_sibling, &selected), Overlap::No);
    assert_eq!(
        overlap(&state, &replace_payload, &selected_payload),
        Overlap::Yes
    );
    assert_eq!(
        overlap(&state, &replace_sibling, &selected_payload),
        Overlap::No
    );

    let child = state.alloc_child(subject, payload);
    let payload_graph = graph_access(child, vec![], PlaceUse::Read);
    let mutate_child = graph_access(child, vec![], PlaceUse::Mutate { deep: true });
    assert_eq!(overlap(&state, &mutate_child, &payload_graph), Overlap::Yes);
    assert_eq!(overlap(&state, &mutate_child, &selected), Overlap::No);
}

#[test]
fn indexed_overlap_finds_a_lazy_child_stored_in_an_option() {
    let (mut state, [holder, option]) = parameter_allocations::<2>();
    let child = state.alloc_child(holder, FieldKey::Field(0));
    let payload = FieldKey::Payload {
        variant: 0,
        field: 0,
    };
    state.record_constructed_value(
        option,
        payload,
        &CapturedValue::new(
            vec![StoredValue {
                id: child,
                writable: false,
            }],
            Vec::new(),
        ),
        true,
    );

    let write = graph_access(holder, vec![], PlaceUse::Mutate { deep: true });
    let read = graph_access(option, vec![], PlaceUse::Read);
    assert_eq!(overlap(&state, &write, &read), Overlap::Yes);
    assert_eq!(overlap(&state, &read, &write), Overlap::Yes);
    let mut index = OperandAccessIndex::new(2, std::iter::once((1, &read)));
    assert!(index.any_later(&state, 0, &write, |other| other == 1));

    let write_option = graph_access(option, vec![], PlaceUse::Mutate { deep: true });
    assert_eq!(overlap(&state, &write, &write_option), Overlap::No);
}

#[test]
fn indexed_call_operands_match_full_scan_with_sharing_and_reach() {
    let (mut state, [root, first, second, third, member, detached, disjoint]) =
        parameter_allocations::<7>();
    let field = FieldKey::Field(0);
    let lazy = state.alloc_child(root, field);
    let grandchild = state.alloc_child(detached, field);
    state.record_constructed_value(
        lazy,
        field,
        &CapturedValue::new(
            vec![StoredValue {
                id: detached,
                writable: true,
            }],
            Vec::new(),
        ),
        true,
    );
    state.add_view_member(first, member);
    state.add_view_member(second, member);
    state.relate_views(second, third, true);
    state.relate_views(first, third, false);

    let mut partial = AccessFootprint::cells(
        AddressSet::from_cells([], Coverage::Partial),
        PlaceUse::Replace,
    );
    let mut content = ResolvedPlace::from_values(&[], Vec::new());
    content.coverage = Coverage::Partial;
    partial.content = Some(content);
    let accesses = [
        graph_access(root, vec![], PlaceUse::Read),
        graph_access(first, vec![first], PlaceUse::Read),
        graph_access(second, vec![second], PlaceUse::Read),
        graph_access(third, vec![third], PlaceUse::Read),
        graph_access(lazy, vec![], PlaceUse::Read),
        graph_access(grandchild, vec![], PlaceUse::Read),
        projected_replacement(grandchild, field),
        projected_replacement(disjoint, field),
        projected_replacement(first, field),
        projected_replacement(second, field),
        partial,
    ];
    let mut probes = OperandAccessIndex::new(accesses.len(), accesses.iter().enumerate());
    for (position, access) in accesses.iter().enumerate() {
        let probe = AccessFootprint {
            address: access.address.clone(),
            traversal: access.traversal.clone(),
            traversal_coverage: access.traversal_coverage,
            content: access.content.clone(),
            usage: PlaceUse::Transfer,
        };
        let expected: Vec<_> = (position + 1..accesses.len())
            .filter(|&other| overlap(&state, &probe, &accesses[other]) != Overlap::No)
            .collect();
        let mut actual = Vec::new();
        probes.any_later(&state, position, &probe, |other| {
            if overlap(&state, &probe, &accesses[other]) != Overlap::No {
                actual.push(other);
            }
            false
        });
        actual.sort_unstable();
        assert_eq!(actual, expected, "argument {position}");
    }
    let mut indexed = OperandAccessIndex::new(accesses.len(), accesses.iter().enumerate());
    let mut examined = Vec::new();
    indexed.any_later(&state, 0, &accesses[0], |other| {
        examined.push(other);
        false
    });
    assert!(examined.contains(&4) && examined.contains(&5) && examined.contains(&6));
    assert!(
        !examined.contains(&7),
        "an unrelated holder with the same selector"
    );
}

#[test]
fn a_transfer_checks_only_operands_with_a_part_of_the_same_value() {
    const WHOLES: usize = 16;
    let (mut state, roots) = parameter_allocations::<64>();
    let (wholes, others) = roots.split_at(WHOLES);
    let (replacements, unrelated) = others.split_at(WHOLES);
    let field = FieldKey::Field(0);
    // Each whole no longer holds its first part, so no stored path relates the two.
    let taken: Vec<_> = wholes
        .iter()
        .zip(replacements)
        .map(|(&whole, &id)| {
            let part = state.alloc_child(whole, field);
            let replacement =
                CapturedValue::new(vec![StoredValue { id, writable: true }], Vec::new());
            state.record_constructed_value(whole, field, &replacement, true);
            part
        })
        .collect();
    let accesses: Vec<_> = wholes
        .iter()
        .chain(unrelated)
        .chain(&taken)
        .map(|&id| graph_access(id, vec![], PlaceUse::Read))
        .collect();
    let first_part = WHOLES + unrelated.len();
    let mut index = OperandAccessIndex::new(accesses.len(), accesses.iter().enumerate());
    for (position, &id) in wholes.iter().chain(unrelated).chain(&taken).enumerate() {
        let probe = graph_access(id, vec![], PlaceUse::Transfer);
        let mut examined = Vec::new();
        index.any_later(&state, position, &probe, |other| {
            examined.push(other);
            false
        });
        let expected = (position < WHOLES).then_some(first_part + position);
        assert_eq!(examined, Vec::from_iter(expected), "operand {position}");
        if let Some(part) = expected {
            assert_eq!(overlap(&state, &probe, &accesses[part]), Overlap::Yes);
        }
    }
}

#[test]
fn optional_operand_index_does_not_expand_unrelated_or_repeated_roots() {
    for width in [16, 64] {
        let (mut state, [broad, unrelated, separate]) = parameter_allocations::<3>();
        let field = FieldKey::Field(0);
        for slot in 0..width {
            let key = FieldKey::Field(slot as u32);
            for root in [broad, unrelated] {
                let id = state.alloc_child(root, key);
                state.record_constructed_value(
                    root,
                    key,
                    &CapturedValue::new(vec![StoredValue { id, writable: true }], Vec::new()),
                    true,
                );
            }
        }
        let read = graph_access(broad, vec![], PlaceUse::Read);
        let write = graph_access(broad, vec![], PlaceUse::Mutate { deep: true });
        let other = graph_access(separate, vec![], PlaceUse::Mutate { deep: true });
        let mut index =
            OperandAccessIndex::new(width + 1, (1..=width).map(|position| (position, &read)));
        let mut exact_checks = 0;
        assert!(index.any_later(&state, 0, &write, |other| {
            exact_checks += 1;
            other == 1 && overlap(&state, &write, &read) != Overlap::No
        }));
        assert_eq!(exact_checks, 1);
        assert_eq!(
            index.reach_work(),
            (1, false),
            "direct identity must avoid reach expansion"
        );

        let mut index =
            OperandAccessIndex::new(width + 1, (1..=width).map(|position| (position, &read)));
        assert!(!index.any_later(&state, 0, &other, |_| panic!(
            "unrelated deep root was posted"
        )));
        assert_eq!(
            index.reach_work(),
            (1, true),
            "only captured operand roots are posted"
        );

        let first = projected_replacement(unrelated, field);
        let second = projected_replacement(unrelated, FieldKey::Field(1));
        let mut index = OperandAccessIndex::new(2, [(1, &second)].into_iter());
        assert!(!index.any_later(&state, 0, &first, |_| panic!(
            "different selectors were posted"
        )));
        assert_eq!(
            index.reach_work(),
            (1, false),
            "projected scalar cells do not expand allocation reach"
        );
    }
}

#[test]
fn indexed_reach_matches_full_scan_on_small_states_and_joins() {
    let mut seed = 0x71f3_a5c9u32;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize
    };
    for _ in 0..24 {
        let (entry, parameters) = parameter_allocations::<4>();
        let mut ids = Vec::with_capacity(12);
        ids.extend(parameters);
        for index in 0..8 {
            ids.push(entry.alloc_child(ids[index], FieldKey::Field((index % 2) as u32)));
        }
        let mut arm = |mut state: BorrowState| {
            for _ in 0..12 {
                let holder = ids[next() % ids.len()];
                let target = ids[next() % ids.len()];
                let key = FieldKey::Field((next() % 3) as u32);
                let value = StoredValue {
                    id: target,
                    writable: next() & 1 != 0,
                };
                let values = [value];
                let values = if next() % 5 == 0 {
                    &[][..]
                } else {
                    &values[..]
                };
                publish_projected_fixture(&mut state, holder, key, values);
            }
            state
        };
        let mut left = arm(entry.clone());
        let mut right = arm(entry);
        // Pair widening can also introduce a new reverse posting on join.
        left.relate_views(ids[0], ids[1], false);
        right.relate_views(ids[0], ids[1], true);
        let mut joined_left = left.clone();
        let mut joined_right = right.clone();
        assert!(joined_left.join_in_place(&right));
        joined_right.join_in_place(&left);
        assert_eq!(joined_left, joined_right);
        for state in [&left, &right, &joined_left, &joined_right] {
            state.assert_allocation_incidence();
            for &source in &ids {
                for &target in &ids {
                    for writable in [false, true] {
                        assert_eq!(
                            state.alloc_reaches_typed(&[source], target, true, writable),
                            state.full_scan_typed_reach_for_test(&[source], target, writable),
                            "source {source:?}, target {target:?}, writable {writable}",
                        );
                    }
                }
            }
        }
    }
}

#[cfg(all(feature = "timers", feature = "benchmark_counters"))]
#[test]
fn operand_reach_counter_growth_is_linear_for_shared_tails_and_nested_holders() {
    use crate::compiler_frontend::instrumentation::{
        FrontendCounter, capture_counters_for_test, frontend_counter_test_values, lock_counter_test,
    };

    let _guard = lock_counter_test();
    let _capture = capture_counters_for_test();
    let row_count = |counter| frontend_counter_test_values(&[counter])[0];
    let query = |width| {
        let mut state = BorrowState::new_uninitialized(2 * width + 1);
        let mut ids = Vec::new();
        for local in 0..2 * width + 1 {
            state.initialize_parameter(local);
            ids.push(state.local_alloc_ids(local).0[0]);
        }
        let field = FieldKey::Field(0);
        for &root in &ids[..width] {
            state.record_constructed_value(
                root,
                field,
                &CapturedValue::new(
                    vec![StoredValue {
                        id: ids[width],
                        writable: true,
                    }],
                    Vec::new(),
                ),
                true,
            );
        }
        for pair in ids[width..].windows(2) {
            state.record_constructed_value(
                pair[0],
                field,
                &CapturedValue::new(
                    vec![StoredValue {
                        id: pair[1],
                        writable: true,
                    }],
                    Vec::new(),
                ),
                true,
            );
        }
        let later: Vec<_> = ids[..width]
            .iter()
            .map(|&root| graph_access(root, vec![], PlaceUse::Read))
            .collect();
        let probe = graph_access(ids[2 * width], vec![], PlaceUse::Mutate { deep: false });
        let index = || {
            OperandAccessIndex::new(
                width + 1,
                later.iter().enumerate().map(|(i, access)| (i + 1, access)),
            )
        };
        let counter = FrontendCounter::BorrowOperandReachRows;
        let before = row_count(counter);
        let mut exact = 0;
        let overlap_before = row_count(FrontendCounter::BorrowOverlapCalls);
        assert!(index().any_later(&state, 0, &probe, |other| {
            exact += 1;
            overlap(&state, &probe, &later[other - 1]) == Overlap::Yes
        }));
        assert_eq!(exact, 1);
        assert_eq!(
            row_count(FrontendCounter::BorrowOverlapCalls) - overlap_before,
            1
        );
        let short_circuit_rows = row_count(counter) - before;
        exact = 0;
        let before = row_count(counter);
        assert!(!index().any_later(&state, 0, &probe, |_| {
            exact += 1;
            false
        }));
        assert_eq!(exact, width);
        [short_circuit_rows, row_count(counter) - before]
    };
    let maintain = |width| {
        let (mut state, [root, target]) = parameter_allocations::<2>();
        let mut holders = Vec::new();
        let mut parent = root;
        for _ in 0..width {
            parent = state.alloc_child(parent, FieldKey::Field(0));
            holders.push(parent);
        }
        let counter = FrontendCounter::BorrowReachIndexMaintenanceRows;
        let before = row_count(counter);
        for holder in holders.into_iter().rev() {
            state.record_constructed_value(
                holder,
                FieldKey::Field(1),
                &CapturedValue::new(
                    vec![StoredValue {
                        id: target,
                        writable: true,
                    }],
                    Vec::new(),
                ),
                true,
            );
        }
        state.assert_allocation_incidence();
        row_count(counter) - before
    };
    let [tail_small, tail_large] = [16, 64].map(query);
    let [nested_small, nested_large] = [16, 64].map(maintain);
    for (small, large) in tail_small.into_iter().zip(tail_large) {
        assert!(small >= 16 && large >= 64 && large <= 5 * small);
    }
    assert!(nested_small >= 16 && nested_large >= 64 && nested_large <= 5 * nested_small);
    assert!(nested_large <= 4 * 64);
}
