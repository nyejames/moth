use super::super::call_capture::EntryCapture;
use super::super::call_match::tests::{
    typed_test_allocation, typed_test_captured_store, typed_test_field_store, typed_test_input,
    typed_test_lane, typed_test_product, typed_test_value,
};
use super::super::call_match::{MatchInput, match_typed_lane};
use super::visit_sparse_tuples;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::bindings::BindingSpec;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::{
    AllocId, CellId, FieldKey, WrapperId,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::places::AddressSet;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::transfer_tests::{
    parameter_allocations, publish_projected_fixture,
};
use crate::compiler_frontend::analysis::borrow_checker::state::store::TypedStore;
use crate::compiler_frontend::analysis::borrow_checker::state::{
    BorrowState, CapturedValue, Coverage, ReceiverDependency, SmallSet, StoredValue, ValueAlt,
    ValueKind,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::{
    CapturedEdit, CapturedPost,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::{ReplayEntry, ReplayReach};
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::public_call_summary::{
    CallField, FunctionReturnAliasSummary, PublicCallMutationEffect, PublicCallParameterAccess,
    PublicCallParameterSummary, PublicCallSummary, PublicCallSummaryTransition, typed,
    validate_call_allocation_transition,
};
use std::collections::BTreeMap;

fn typed_test_either_allocation(first: AllocId, second: AllocId) -> EntryCapture {
    EntryCapture {
        value: CapturedValue::new(
            [first, second]
                .map(|id| StoredValue { id, writable: true })
                .to_vec(),
            Vec::new(),
        ),
        ..typed_test_allocation(first, Coverage::Complete)
    }
}

#[test]
fn sparse_replay_projects_omitted_group_reach() {
    check_factored_scalar_reach(false);
}

#[test]
fn sparse_replay_projects_other_selected_group_reach() {
    check_factored_scalar_reach(true);
}

fn check_factored_scalar_reach(select_peer_post: bool) {
    use super::SPARSE_TUPLE_STREAM_COUNTS;
    use typed::guard::{Guard, Predicate, ProjectionCongruence};
    use typed::lane::{Component, Lane, Product};
    use typed::{EntryPort, PortId, Post, ScalarSource, ScalarSourceBound, SupportId, ValueSource};

    let (mut state, _) = parameter_allocations::<2>();
    let wrapper = WrapperId::current(0);
    let source = PortId(1);
    let address = state.resolve_cells(1);
    state.initialize_entry_scalar(&address, source.0);
    let captures = [
        EntryCapture {
            ty: Some(TypeId(1)),
            route_wrapper: Some(wrapper),
            ..Default::default()
        },
        EntryCapture {
            ty: Some(TypeId(0)),
            value: state.capture_jump_value(1, true, false).unwrap(),
            address: Some(address),
            ..Default::default()
        },
    ];
    let predicate = Predicate::Writable(PortId(0));
    let guarded = |product| Lane::guarded(Guard::new([(predicate, true)]).unwrap(), product);
    let prerequisite = guarded(Product::default());
    let result = Post {
        results: vec![(
            0,
            typed_test_value(ValueSource::Scalar(ScalarSource::Unresolved(
                ScalarSourceBound::Values(vec![source]),
            ))),
        )],
        ..Default::default()
    };
    let peer = Post {
        results: vec![(
            1,
            typed_test_value(ValueSource::Scalar(ScalarSource::Independent)),
        )],
        ..Default::default()
    };
    let ports = [
        EntryPort::Wrapper(0),
        EntryPort::Value {
            parameter: 1,
            path: Box::new([]),
        },
    ];
    let congruence = ProjectionCongruence::new(&ports);
    let facts = congruence.close(&[]).unwrap();
    let mut replay = ReplayEntry::for_test(&facts, &congruence, &ports);
    replay.wrappers.insert(wrapper, PortId(0));
    let input = typed_test_input(&state, &captures);
    let peer_component = || Component {
        support: SupportId(1),
        alternatives: vec![peer.clone()],
    };
    let peer_product = || {
        if select_peer_post {
            Product::new(vec![peer_component()]).unwrap()
        } else {
            Product::default()
        }
    };
    let factored = Lane::compose_supports(vec![
        typed_test_lane(vec![result.clone()]),
        guarded(peer_product()),
    ]);
    let unfactored = {
        let mut components = vec![Component {
            support: SupportId(0),
            alternatives: vec![result],
        }];
        if select_peer_post {
            components.push(peer_component());
        }
        guarded(Product::new(components).unwrap())
    };
    assert_eq!(factored.factors().len(), 2);
    let expected_reach = ReplayReach::from_lane(prerequisite);
    let mut expected = None;
    for lane in [unfactored, factored] {
        SPARSE_TUPLE_STREAM_COUNTS.with(|counts| counts.set((0, 0)));
        let mut delivered = 0;
        visit_sparse_tuples::<ReplayReach>(
            &input,
            &lane,
            &[predicate],
            None,
            &replay,
            |conditions, posts, reach| {
                assert!(conditions.is_empty());
                assert_eq!(reach, expected_reach);
                assert_eq!(posts.len(), if select_peer_post { 2 } else { 1 });
                assert_eq!(posts[0].results.len(), 1);
                let [value] = posts[0].results[0].value.alternatives.as_slice() else {
                    panic!("the guarded result carries one bounded scalar");
                };
                assert_eq!(value.kind, ValueKind::Scalar);
                let sources: Vec<_> = value
                    .deps
                    .iter()
                    .flat_map(|dep| dep.entries.as_slice())
                    .map(|&id| state.entry_scalar_source(id).unwrap())
                    .collect();
                assert_eq!(sources, [source.0]);
                if select_peer_post {
                    assert_eq!(posts[1].results.len(), 1);
                    assert_eq!(posts[1].results[0].slot, 1);
                }
                if let Some(expected) = &expected {
                    assert_eq!(expected, &posts);
                } else {
                    expected = Some(posts);
                }
                delivered += 1;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(delivered, 1);
        let expected_stream = if select_peer_post && lane.factors().len() == 2 {
            (2, 1)
        } else {
            (0, 0)
        };
        SPARSE_TUPLE_STREAM_COUNTS.with(|counts| assert_eq!(counts.get(), expected_stream));
    }
}

#[test]
fn sparse_inequality_with_a_missing_terminal_does_not_provide_a_write_target() {
    use typed::{
        CellPort, CellPost, PortId,
        guard::{Guard, IdentityKind, Predicate},
        lane::Lane,
    };

    let (state, _) = parameter_allocations::<2>();
    let entries = [
        EntryCapture {
            address: Some(AddressSet::from_cells(
                [
                    CellId::Slot(WrapperId::current(0)),
                    CellId::Slot(WrapperId::current(1)),
                ],
                Coverage::Complete,
            )),
            ..Default::default()
        },
        EntryCapture {
            address: Some(AddressSet::from_cells([], Coverage::Complete)),
            ..Default::default()
        },
    ];
    let equality = Predicate::Equal(IdentityKind::Cell, PortId(0), PortId(1));
    let lane = Lane::guarded(
        Guard::new([(equality, false)]).unwrap(),
        typed_test_product(vec![typed::Post {
            cells: vec![(
                CellPort::Terminal(PortId(1)),
                CellPost::Replace(vec![Some(typed_test_value(typed::ValueSource::Scalar(
                    typed::ScalarSource::Independent,
                )))]),
            )],
            ..Default::default()
        }]),
    );
    let mut reached = 0;
    visit_sparse_tuples::<()>(
        &typed_test_input(&state, &entries),
        &lane,
        &[equality],
        None,
        (),
        |_, tuple, _| {
            let [CapturedEdit::Cell(store)] = tuple[0].edits.as_slice() else {
                panic!("expected one recorded formal replacement");
            };
            assert!(store.captured_address().unwrap().cells().is_empty());
            reached += 1;
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(reached, 1);
}

#[test]
fn sparse_matcher_prunes_repeated_singleton_actuals_before_enumerating_truths() {
    use std::cell::Cell;
    use typed::{
        PortId,
        guard::{IdentityKind, Predicate},
        lane::{Lane, Product},
    };

    struct Counted<'a> {
        state: &'a BorrowState,
        entries: &'a [EntryCapture],
        work: Cell<usize>,
    }

    impl MatchInput for Counted<'_> {
        fn state(&self) -> &BorrowState {
            self.state
        }
        fn entry(&self, port: PortId) -> Option<&EntryCapture> {
            let work = self.work.get() + 1;
            assert!(
                work <= 4096,
                "two feasible presentations must not enumerate infeasible prefixes"
            );
            self.work.set(work);
            self.entries.get(port.0 as usize)
        }
        fn retained(&self, _: &typed::ObjectRef) -> Option<&EntryCapture> {
            None
        }
        fn field(&self, _: TypeId, _: CallField) -> Option<FieldKey> {
            None
        }
    }

    let (mut state, [a, b, c, d]) = parameter_allocations::<4>();
    state.bind_alloc_ids(0, &[a, b], false);
    state.bind_alloc_ids(2, &[c, d], false);
    let mut entries = vec![typed_test_either_allocation(a, b)];
    entries[0].address = Some(state.resolve_cells(0));
    entries.extend(std::iter::repeat_n(
        typed_test_allocation(a, Coverage::Complete),
        32,
    ));
    let unrelated = PortId(entries.len() as u32);
    entries.push(typed_test_either_allocation(c, d));
    entries[unrelated.0 as usize].address = Some(state.resolve_cells(2));
    let basis: Vec<_> = (0..entries.len() as u32)
        .flat_map(|left| {
            ((left + 1)..entries.len() as u32).map(move |right| {
                Predicate::Equal(IdentityKind::Allocation, PortId(left), PortId(right))
            })
        })
        .collect();
    let input = Counted {
        state: &state,
        entries: &entries,
        work: Cell::new(0),
    };
    let mut values = Vec::new();
    visit_sparse_tuples::<()>(
        &input,
        &Lane::Returning(Product::default()),
        &basis,
        Some(&[]),
        (),
        |conditions, _, _| {
            let mut successor = state.clone();
            for condition in conditions {
                condition.apply(&mut successor);
            }
            let ids = successor.local_alloc_ids(0).0;
            let &[candidate] = ids.as_slice() else {
                panic!("expected a conditioned actual");
            };
            values.push(candidate);
            assert_eq!(successor.local_alloc_ids(2), state.local_alloc_ids(2));
            Ok(())
        },
    )
    .unwrap();
    values.sort_unstable();
    assert_eq!(values, [a, b]);
}

#[test]
fn sparse_matcher_preserves_conditioned_stores_when_widening_exposes_equality() {
    use typed::{
        EntryPort, PortId, TypedCallAllocationFacts,
        guard::{Guard, IdentityKind, Predicate},
        lane::Lane,
    };

    let (mut state, [a, b, source]) = parameter_allocations::<3>();
    let address = state.resolve_cells(0);
    state.publish_store(&TypedStore::replace_cells(
        address.clone(),
        CapturedValue::new(
            [a, b].map(|id| StoredValue { id, writable: true }).into(),
            Vec::new(),
        ),
    ));
    let mut entries = [
        typed_test_either_allocation(a, b),
        typed_test_allocation(a, Coverage::Complete),
        typed_test_allocation(source, Coverage::Complete),
    ];
    entries[0].address = Some(address);
    let input = typed_test_input(&state, &entries);
    let equality = Predicate::Equal(IdentityKind::Allocation, PortId(0), PortId(1));
    let basis = [equality];

    let old_product = typed_test_product(vec![typed_test_field_store(0, 0, 2)]);
    let arm = |equal| {
        Lane::guarded(
            Guard::new([(equality, equal)]).unwrap(),
            old_product.clone(),
        )
    };
    let compressed = arm(false).union(&arm(true));
    assert_eq!(compressed, Lane::Returning(old_product));
    let equal_addition = Lane::guarded(
        Guard::new([(equality, true)]).unwrap(),
        typed_test_product(vec![typed_test_field_store(0, 1, 2)]),
    );
    let widened = compressed.union(&equal_addition);
    assert!(matches!(widened, Lane::Decision(_)));

    let previous = TypedCallAllocationFacts {
        ports: (0..3)
            .map(|parameter| EntryPort::Value {
                parameter,
                path: Box::default(),
            })
            .collect(),
        support_count: 1,
        success: compressed,
        ..Default::default()
    };
    let next = TypedCallAllocationFacts {
        success: widened,
        ..previous.clone()
    };
    let declaration = PublicCallSummary {
        parameters: vec![
            PublicCallParameterSummary {
                access: PublicCallParameterAccess::Mutable,
                mutation: PublicCallMutationEffect::NoWrite,
            };
            3
        ],
        return_alias: FunctionReturnAliasSummary::Pending,
        escapes_builtin_failure: false,
        uses_fast_semantics: false,
        may_trap: false,
        may_fail: false,
    };
    let previous_row = PublicCallSummary {
        return_alias: FunctionReturnAliasSummary::Known(Box::new(previous)),
        ..declaration.clone()
    };
    let next_row = PublicCallSummary {
        return_alias: FunctionReturnAliasSummary::Known(Box::new(next)),
        ..declaration
    };
    assert_eq!(
        validate_call_allocation_transition(Some(&previous_row), &next_row, Some((Some(0), false)))
            .unwrap(),
        PublicCallSummaryTransition::Widened
    );
    let previous = previous_row.return_alias.facts().unwrap();
    let next = next_row.return_alias.facts().unwrap();
    assert!(!previous.contains_transfer(next));

    let capture = |lane: &Lane| {
        let mut rows = BTreeMap::new();
        visit_sparse_tuples::<()>(&input, lane, &basis, None, (), |_, mut tuple, _| {
            assert_eq!(tuple.len(), 1);
            let post = tuple.pop().unwrap();
            let (store, cell) = typed_test_captured_store(&post);
            assert_eq!(
                store.captured_value().unwrap().values,
                [StoredValue {
                    id: source,
                    writable: true,
                }]
            );
            assert!(rows.insert(cell, post).is_none());
            Ok(())
        })
        .unwrap();
        rows
    };
    let before = capture(&previous.success);
    assert_eq!(before.len(), 2);
    for holder in [a, b] {
        assert!(before.contains_key(&CellId::Projected(holder, FieldKey::Field(0))));
    }
    let mut after = capture(&next.success);
    assert!(
        after
            .remove(&CellId::Projected(a, FieldKey::Field(1)))
            .is_some()
    );
    assert_eq!(after, before);

    let mut reaching_holders = Vec::new();
    visit_sparse_tuples::<()>(
        &input,
        &equal_addition,
        &basis,
        Some(&[]),
        (),
        |conditions, tuple, _| {
            assert!(tuple.is_empty());
            let mut successor = state.clone();
            for condition in conditions {
                condition.apply(&mut successor);
            }
            assert_eq!(successor.local_alloc_ids(0).0, [a]);
            assert_eq!(state.local_alloc_ids(0).0.len(), 2);
            reaching_holders.extend(successor.local_alloc_ids(0).0);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(reaching_holders, [a]);
}

#[test]
fn sparse_reach_conditions_covered_wrapper_and_terminal_routes() {
    use typed::{
        PortId,
        guard::{Guard, IdentityKind, Predicate},
        lane::{Lane, Product},
    };

    let (mut state, _) = parameter_allocations::<4>();
    let (owner, a, b, disjoint) = (
        WrapperId::current(0),
        WrapperId::current(1),
        WrapperId::current(2),
        WrapperId::current(3),
    );
    let mut other = state.clone();
    for (branch, source) in [(&mut state, a), (&mut other, b)] {
        branch.initialize_entry_binding(
            0,
            BindingSpec::Link {
                source,
                writable: false,
            },
        );
    }
    state.join_in_place(&other);
    assert_eq!(
        state.resolve_cells(0).cells(),
        [CellId::Slot(a), CellId::Slot(b)]
    );

    for kind in [IdentityKind::Wrapper, IdentityKind::Cell] {
        for peer in [a, disjoint] {
            let entries = [
                EntryCapture {
                    route_wrapper: Some(owner),
                    wrapper_coverage: Some(Coverage::Complete),
                    wrappers: [a, b].into_iter().collect(),
                    address: Some(state.resolve_cells(0)),
                    ..Default::default()
                },
                EntryCapture {
                    wrapper_coverage: Some(Coverage::Complete),
                    wrappers: SmallSet::One(peer),
                    address: Some(state.resolve_cells(peer.local)),
                    ..Default::default()
                },
            ];
            let equality = Predicate::Equal(kind, PortId(0), PortId(1));
            let lane = Lane::guarded(Guard::new([(equality, true)]).unwrap(), Product::default());
            let mut reached = 0;
            visit_sparse_tuples::<()>(
                &typed_test_input(&state, &entries),
                &lane,
                &[equality],
                Some(&[]),
                (),
                |conditions, posts, _| {
                    assert!(posts.is_empty());
                    let mut successor = state.clone();
                    for condition in conditions {
                        condition.apply(&mut successor);
                    }
                    assert_eq!(successor.resolve_cells(0).definite(), Some(CellId::Slot(a)));
                    let [binding] = successor.boundary_binding(owner).alternatives else {
                        panic!("the guard must retain exactly one existing binding");
                    };
                    assert!(!binding.writable);
                    reached += 1;
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(reached, usize::from(peer == a), "{kind:?}");
        }
    }
}

#[test]
fn sparse_matcher_uses_one_equality_choice_across_supports() {
    use typed::{
        PortId, SupportId,
        guard::{Guard, IdentityKind, Predicate},
        lane::{Component, Lane, Product},
    };

    let (state, [a, b, source]) = parameter_allocations::<3>();
    let either = typed_test_either_allocation(a, b);
    let entries = [
        either.clone(),
        either,
        typed_test_allocation(source, Coverage::Complete),
    ];
    let equality = Predicate::Equal(IdentityKind::Allocation, PortId(0), PortId(1));
    let supports = [SupportId(0), SupportId(1)];
    let lane = Lane::guarded(
        Guard::new([(equality, true)]).unwrap(),
        Product::new(vec![
            Component {
                support: supports[0],
                alternatives: vec![typed_test_field_store(0, 0, 2)],
            },
            Component {
                support: supports[1],
                alternatives: vec![typed_test_field_store(1, 1, 2)],
            },
        ])
        .unwrap(),
    );

    let mut pairs = Vec::new();
    visit_sparse_tuples::<()>(
        &typed_test_input(&state, &entries),
        &lane,
        &[equality],
        Some(&supports),
        (),
        |_, tuple, _| {
            assert_eq!(tuple.len(), 2);
            let pair = [0, 1].map(|index| {
                let (_, CellId::Projected(holder, field)) =
                    typed_test_captured_store(&tuple[index])
                else {
                    panic!("expected a projected store");
                };
                assert_eq!(field, FieldKey::Field(index as u32));
                holder
            });
            pairs.push(pair);
            Ok(())
        },
    )
    .unwrap();
    pairs.sort_unstable();
    let mut expected = [[a, a], [b, b]];
    expected.sort_unstable();
    assert_eq!(pairs, expected);
}

#[test]
fn sparse_matcher_reuses_one_value_choice_in_results_and_stores() {
    use typed::{CellPort, CellPost, ObjectRef, PortId, ValueSource};
    let (state, [a, b, c, d, reserved, destination]) = parameter_allocations::<6>();
    let pair = |left, right| EntryCapture {
        value: CapturedValue::new(
            [left, right]
                .map(|id| StoredValue { id, writable: true })
                .to_vec(),
            Vec::new(),
        ),
        ..typed_test_allocation(left, Coverage::Complete)
    };
    let entries = [
        pair(a, b),
        pair(c, d),
        EntryCapture {
            address: Some(state.resolve_cells(5)),
            ..typed_test_allocation(destination, Coverage::Complete)
        },
        EntryCapture {
            value: CapturedValue {
                values: vec![StoredValue {
                    id: reserved,
                    writable: true,
                }],
                alternatives: vec![ValueAlt {
                    kind: ValueKind::Allocation(StoredValue {
                        id: reserved,
                        writable: true,
                    }),
                    deps: vec![ReceiverDependency {
                        entries: SmallSet::One(reserved),
                        coverage: Coverage::Complete,
                    }],
                }],
                ..Default::default()
            },
            ..typed_test_allocation(reserved, Coverage::Complete)
        },
    ];
    let source = |port| typed_test_value(ValueSource::Allocation(ObjectRef::Entry(PortId(port))));
    let lane = typed_test_lane(vec![typed::Post {
        results: vec![(0, source(0)), (1, source(1)), (2, source(0))],
        cells: vec![(
            CellPort::Terminal(PortId(2)),
            CellPost::Replace(vec![Some(source(0))]),
        )],
        ..Default::default()
    }]);
    let mut rows = Vec::new();
    visit_sparse_tuples::<()>(
        &typed_test_input(&state, &entries),
        &lane,
        &[],
        None,
        (),
        |_, tuple, _| {
            let [row] = &*tuple else {
                panic!("one support")
            };
            let [first, second, repeated] = row.results.as_slice() else {
                panic!("complete result tuple")
            };
            let member = |value: &CapturedValue| {
                let [value] = value.values.as_slice() else {
                    panic!("expected one selected allocation")
                };
                value.id
            };
            let left = member(&first.value);
            assert_eq!(member(&repeated.value), left);
            let [CapturedEdit::Cell(edit)] = row.edits.as_slice() else {
                panic!("one store")
            };
            assert_eq!(member(edit.captured_value().unwrap()), left);
            assert!(
                row.results
                    .iter()
                    .flat_map(|result| &result.value.alternatives)
                    .all(|alt| alt.deps.is_empty())
            );
            assert!(row.uncertainty.is_none());
            rows.push((left, member(&second.value)));
            Ok(())
        },
    )
    .unwrap();
    rows.sort_unstable();
    let mut expected = vec![(a, c), (a, d), (b, c), (b, d)];
    expected.sort_unstable();
    assert_eq!(rows, expected);
}

#[test]
fn sparse_matcher_weakens_only_the_tuple_with_a_physical_collision() {
    use typed::{
        SupportId,
        lane::{Component, Lane, Product},
    };

    let (mut state, [a, b, old, new_first, new_second]) = parameter_allocations::<5>();
    let field = FieldKey::Field(0);
    for holder in [a, b] {
        publish_projected_fixture(
            &mut state,
            holder,
            field,
            &[StoredValue {
                id: old,
                writable: true,
            }],
        );
    }
    // Ports 0 and 1 have separate typed locations but resolve to the same
    // physical cell. The alternative through port 2 does not alias either.
    let entries =
        [a, a, b, new_first, new_second].map(|id| typed_test_allocation(id, Coverage::Complete));
    let lane = Lane::Returning(
        Product::new(vec![
            Component {
                support: SupportId(0),
                alternatives: vec![typed_test_field_store(0, 0, 3)],
            },
            Component {
                support: SupportId(1),
                alternatives: vec![
                    typed_test_field_store(2, 0, 4),
                    typed_test_field_store(1, 0, 4),
                ],
            },
        ])
        .unwrap(),
    );

    let mut destinations = Vec::new();
    visit_sparse_tuples::<()>(
        &typed_test_input(&state, &entries),
        &lane,
        &[],
        None,
        (),
        |_, tuple, _| {
            assert_eq!(tuple.len(), 2);
            let (first, first_cell) = typed_test_captured_store(&tuple[0]);
            let (second, second_cell) = typed_test_captured_store(&tuple[1]);
            assert_eq!(first_cell, CellId::Projected(a, field));
            destinations.push(second_cell);
            let collision = first_cell == second_cell;
            let mut replay = state.clone();
            for store in [first, second] {
                replay.publish_store(store);
            }
            let values = replay.resolve_alloc_path(0, &[true; 5], [field]).ids;
            assert!(values.contains(&new_first));
            assert_eq!(values.contains(&new_second), collision);
            assert_eq!(values.contains(&old), collision);
            Ok(())
        },
    )
    .unwrap();
    destinations.sort_unstable();
    let mut expected = [CellId::Projected(a, field), CellId::Projected(b, field)];
    expected.sort_unstable();
    assert_eq!(destinations, expected);
}

#[test]
fn independent_guard_arms_only_multiply_distinct_scalar_results() {
    use super::SPARSE_TUPLE_STREAM_COUNTS;
    use crate::compiler_frontend::public_call_summary::allocation_error;
    use typed::{
        PortId, ScalarSource,
        guard::{Guard, IdentityKind, Predicate},
        lane::{Component, Lane, Product},
    };

    fn measure_matcher<T>(matcher: &str, width: usize, run: impl FnOnce() -> T) -> T {
        #[cfg(all(feature = "timers", feature = "benchmark_counters"))]
        {
            use crate::compiler_frontend::instrumentation::{
                FrontendCounter, capture_counters_for_test, frontend_counter_test_values,
                lock_counter_test,
            };

            let _lock = lock_counter_test();
            let _capture = capture_counters_for_test();
            let counters = [
                FrontendCounter::BorrowMatcherProductVisits,
                FrontendCounter::BorrowCapturePostVisits,
            ];
            let before = frontend_counter_test_values(&counters);
            let result = run();
            let after = frontend_counter_test_values(&counters);
            for (index, counter) in ["product", "post"].into_iter().enumerate() {
                let visits = after[index] - before[index];
                assert!(
                    visits <= 8 * width,
                    "{matcher} at width {width}: {visits} {counter} visits",
                );
            }
            result
        }
        #[cfg(not(all(feature = "timers", feature = "benchmark_counters")))]
        {
            let _ = (matcher, width);
            run()
        }
    }

    fn scalar_rows(post: &CapturedPost) -> impl Iterator<Item = (usize, ValueAlt)> + '_ {
        post.results.iter().map(|result| {
            assert!(result.value.values.is_empty());
            let [scalar] = result.value.alternatives.as_slice() else {
                panic!("expected one scalar provenance alternative: {result:?}");
            };
            assert_eq!(scalar.kind, ValueKind::Scalar);
            (result.slot, scalar.clone())
        })
    }

    let (state, allocations) = parameter_allocations::<40>();
    for (width, distinct_slots, stop_early) in [
        (2, 0, false),
        (4, 0, false),
        (8, 0, false),
        (2, 1, false),
        (3, 3, false),
        (20, 20, true),
    ] {
        let mut entries = Vec::new();
        let mut basis = Vec::new();
        let mut factors = Vec::new();
        let mut expected = vec![Vec::new(); if stop_early { 0 } else { 1 << distinct_slots }];
        for (slot, &[left, right]) in allocations
            .as_chunks::<2>()
            .0
            .iter()
            .take(width)
            .enumerate()
        {
            let holder_type = TypeId(slot as u32);
            let base = entries.len() as u32;
            let ab = Predicate::Equal(IdentityKind::Allocation, PortId(base), PortId(base + 1));
            let ac = Predicate::Equal(IdentityKind::Allocation, PortId(base), PortId(base + 2));
            basis.extend([ab, ac]);
            // Partial domains keep both equalities symbolic to the sparse matcher.
            // Only this factor can observe these allocations or this nominal type.
            entries.extend(
                [
                    typed_test_either_allocation(left, right),
                    typed_test_allocation(left, Coverage::Partial),
                    typed_test_allocation(right, Coverage::Partial),
                ]
                .map(|entry| EntryCapture {
                    ty: Some(holder_type),
                    allocation_coverage: Some(Coverage::Partial),
                    ..entry
                }),
            );

            let sources = if slot < distinct_slots {
                [left, right].map(|receiver| {
                    let port = PortId(entries.len() as u32);
                    let alternative = ValueAlt {
                        kind: ValueKind::Scalar,
                        deps: vec![ReceiverDependency {
                            entries: SmallSet::One(receiver),
                            coverage: Coverage::Complete,
                        }],
                    };
                    entries.push(EntryCapture {
                        ty: Some(TypeId((width + slot) as u32)),
                        address: Some(AddressSet::from_cells(
                            [CellId::Projected(receiver, FieldKey::Field(0))],
                            Coverage::Complete,
                        )),
                        value: CapturedValue {
                            alternatives: vec![alternative.clone()],
                            ..Default::default()
                        },
                        ..Default::default()
                    });
                    (ScalarSource::EntryValue(port), alternative)
                })
            } else {
                for tuple in &mut expected {
                    tuple.push((slot, ValueAlt::plain(ValueKind::Scalar)));
                }
                [(); 2].map(|()| {
                    (
                        ScalarSource::Independent,
                        ValueAlt::plain(ValueKind::Scalar),
                    )
                })
            };
            if slot < distinct_slots {
                for (choice, tuple) in expected.iter_mut().enumerate() {
                    let arm = (choice >> slot) & 1;
                    tuple.push((slot, sources[arm].1.clone()));
                }
            }
            let [(first, _), (second, _)] = sources;
            let guarded_result = |guard: Guard, source| {
                let product = Product::new(vec![Component {
                    support: typed::SupportId(slot as u32),
                    alternatives: vec![typed::Post {
                        results: vec![(slot, typed_test_value(typed::ValueSource::Scalar(source)))],
                        ..Default::default()
                    }],
                }])
                .unwrap();
                Lane::guarded(guard, product)
            };
            let first = guarded_result(Guard::new([(ab, true)]).unwrap(), first);
            let second = guarded_result(Guard::new([(ab, false), (ac, true)]).unwrap(), second);
            factors.push(first.union(&second));
        }
        expected.sort_unstable();
        let lane = Lane::compose_supports(factors);
        let input = typed_test_input(&state, &entries);

        if stop_early {
            let stop = allocation_error("stop after the first sparse tuple");
            let mut deliveries = 0;
            let failure = measure_matcher("sparse", width, || {
                visit_sparse_tuples::<()>(&input, &lane, &basis, None, (), |_, tuple, _| {
                    deliveries += 1;
                    assert_eq!(tuple.len(), width);
                    for (index, post) in tuple.iter().enumerate() {
                        let mut rows = scalar_rows(post);
                        let (slot, value) = rows.next().unwrap();
                        assert_eq!(slot, index);
                        assert!(rows.next().is_none());
                        let [loan] = value.deps.as_slice() else {
                            panic!("expected the scalar's receiver");
                        };
                        let [receiver] = loan.entries.as_slice() else {
                            panic!("expected one receiver");
                        };
                        assert!(allocations[2 * slot..2 * slot + 2].contains(receiver));
                    }
                    // All retained rows are local to one factor; only this
                    // tuple has been assembled from the million-way product.
                    let (retained, assembled) =
                        SPARSE_TUPLE_STREAM_COUNTS.with(std::cell::Cell::get);
                    assert_eq!(retained, 2 * width);
                    assert_eq!(assembled, 1);
                    Err(stop.clone())
                })
            })
            .unwrap_err();
            assert_eq!(failure.message, stop.message);
            assert_eq!(deliveries, 1);
            continue;
        }

        let matched =
            measure_matcher("mandatory", width, || match_typed_lane(&input, &lane)).unwrap();
        let mut mandatory = Vec::new();
        for stratum in matched {
            let mut tuples = vec![Vec::new()];
            for component in &*stratum.components {
                tuples = tuples
                    .into_iter()
                    .flat_map(|prefix| {
                        component.alternatives.iter().map(move |post| {
                            let mut tuple = prefix.clone();
                            tuple.extend(scalar_rows(post));
                            tuple
                        })
                    })
                    .collect();
            }
            for tuple in &mut tuples {
                tuple.sort_unstable();
            }
            mandatory.extend(tuples);
        }
        mandatory.sort_unstable();
        assert_eq!(mandatory, expected, "mandatory matcher at width {width}");

        let mut sparse = Vec::new();
        measure_matcher("sparse", width, || {
            visit_sparse_tuples::<()>(&input, &lane, &basis, None, (), |_, tuple, _| {
                let mut rows: Vec<_> = tuple.iter().flat_map(scalar_rows).collect();
                rows.sort_unstable();
                sparse.push(rows);
                Ok(())
            })
        })
        .unwrap();
        sparse.sort_unstable();
        assert_eq!(sparse, expected, "sparse matcher at width {width}");
    }
}

#[test]
fn sparse_group_rows_condition_each_independent_transport() {
    use super::SPARSE_TUPLE_STREAM_COUNTS;
    use typed::{
        ObjectRef, PortId, ValueSource,
        guard::{Guard, IdentityKind, Predicate},
        lane::{Component, Lane, Product},
    };

    let (mut state, [a, b, c, d]) = parameter_allocations::<4>();
    let mut entries = Vec::new();
    let mut basis = Vec::new();
    let factors = [(0, a, b), (2, c, d)]
        .into_iter()
        .enumerate()
        .map(|(slot, (local, first, second))| {
            state.bind_alloc_ids(local, &[first, second], false);
            let actual = PortId(entries.len() as u32);
            let guard_left = PortId(actual.0 + 1);
            let guard_right = PortId(actual.0 + 2);
            let ty = Some(TypeId(slot as u32));
            entries.push(EntryCapture {
                ty,
                address: Some(state.resolve_cells(local)),
                ..typed_test_either_allocation(first, second)
            });
            entries.extend([first, second].map(|id| EntryCapture {
                ty,
                ..typed_test_allocation(id, Coverage::Partial)
            }));
            let equal = Predicate::Equal(IdentityKind::Allocation, guard_left, guard_right);
            basis.push(equal);
            let post = typed::Post {
                results: vec![(
                    slot,
                    typed_test_value(ValueSource::Allocation(ObjectRef::Entry(actual))),
                )],
                ..Default::default()
            };
            Lane::guarded(
                Guard::new([(equal, true)]).unwrap(),
                Product::new(vec![Component {
                    support: typed::SupportId(slot as u32),
                    alternatives: vec![post],
                }])
                .unwrap(),
            )
        })
        .collect();
    let lane = Lane::compose_supports(factors);
    assert_eq!(lane.factors().len(), 2);
    let mut rows = Vec::new();
    SPARSE_TUPLE_STREAM_COUNTS.with(|counts| counts.set((0, 0)));
    visit_sparse_tuples::<()>(
        &typed_test_input(&state, &entries),
        &lane,
        &basis,
        None,
        (),
        |conditions, posts, _| {
            assert_eq!(conditions.len(), 2);
            let mut successor = state.clone();
            for condition in conditions {
                condition.apply(&mut successor);
            }
            let pair = [0, 2].map(|local| {
                let ids = successor.local_alloc_ids(local).0;
                let &[id] = ids.as_slice() else {
                    panic!("each transported cell has one selected value")
                };
                id
            });
            assert_eq!(posts.len(), pair.len());
            for (post, id) in posts.iter().zip(pair) {
                assert_eq!(
                    post.results[0].value.values,
                    [StoredValue { id, writable: true }]
                );
            }
            rows.push(pair);
            Ok(())
        },
    )
    .unwrap();
    SPARSE_TUPLE_STREAM_COUNTS.with(|counts| assert_eq!(counts.get(), (4, 4)));
    rows.sort_unstable();
    let mut expected = [[a, c], [a, d], [b, c], [b, d]];
    expected.sort_unstable();
    assert_eq!(rows, expected);
}

fn ordered_fixture(
    ports: &[typed::EntryPort],
    steps: impl IntoIterator<Item = typed::PortId>,
) -> typed::lane::Lane {
    use crate::compiler_frontend::hir::ids::FunctionId;
    use std::sync::Arc;
    use typed::lane::{Lane, OrderedDescriptor, OrderedFactor, OrderedProvider, OrderedStream};

    Lane::Ordered(Arc::new(OrderedFactor {
        descriptor: Arc::new(OrderedDescriptor {
            provider: OrderedProvider::Local(FunctionId(0)),
            support_count: 2,
            ports: ports.into(),
            streams: Box::new([OrderedStream {
                support: typed::SupportId(1),
                steps: steps.into_iter().collect(),
                permissions: Box::new([]),
            }]),
            snapshot_cells: Box::new([]),
            result_supports: Box::new([]),
            helpers: Box::new([]),
        }),
        stream: 0,
    }))
}

#[test]
fn sparse_receiver_executes_ordered_scalars_in_authored_order() {
    check_ordered_scalar_receiver(true);
}

#[test]
fn mandatory_receiver_executes_ordered_scalars_in_authored_order() {
    check_ordered_scalar_receiver(false);
}

fn check_ordered_scalar_receiver(sparse: bool) {
    use super::super::super::call_publication::{CapturedPosts, ORDERED_SCALAR_TRACE};
    use super::super::call_match::match_ordered_lane;
    use std::borrow::Cow;
    use typed::{EntryPort, PortId};

    let (entry, [first, second]) = parameter_allocations::<2>();
    let key = FieldKey::Field(0);
    let field = CallField::Field(0);
    let [a, b] = [PortId(2), PortId(3)];
    let ports = [
        EntryPort::Value {
            parameter: 0,
            path: Box::new([]),
        },
        EntryPort::Value {
            parameter: 1,
            path: Box::new([]),
        },
        EntryPort::Edge(PortId(0), field),
        EntryPort::Edge(PortId(1), field),
    ];
    let preimage = ValueAlt {
        kind: ValueKind::Scalar,
        deps: vec![ReceiverDependency {
            entries: SmallSet::One(second),
            coverage: Coverage::Complete,
        }],
    };
    for (actual, coverage, expected_kills) in [
        (first, Coverage::Complete, 1),
        (second, Coverage::Complete, 2),
        (first, Coverage::Partial, 0),
    ] {
        let entries = [
            typed_test_allocation(first, coverage),
            typed_test_allocation(actual, coverage),
            EntryCapture::default(),
            EntryCapture::default(),
        ];
        for authored in [[b, a], [a, b]] {
            let lane = ordered_fixture(&ports, authored);
            assert_eq!(super::sparse_lane_mode(&lane), (true, false));
            let mut before = entry.clone();
            for holder in [first, second] {
                before.publish_store(&TypedStore::replace_cells(
                    AddressSet::from_cells([CellId::Projected(holder, key)], Coverage::Complete)
                        .with_singleton_proof(),
                    CapturedValue {
                        alternatives: vec![preimage.clone()],
                        ..Default::default()
                    },
                ));
            }
            let input = typed_test_input(&before, &entries);
            let mut state = before.clone();
            ORDERED_SCALAR_TRACE.with(|trace| *trace.borrow_mut() = Some(Vec::new()));
            let receipt = if sparse {
                let mut receipt = None;
                visit_sparse_tuples::<()>(&input, &lane, &[], None, (), |conditions, posts, ()| {
                    assert!(conditions.is_empty());
                    assert!(receipt.is_none());
                    receipt = Some(
                        <super::InlineVec<CapturedPost> as CapturedPosts>::apply_capture(
                            Cow::Owned(posts),
                            &mut state,
                            &[true; 2],
                            1,
                        )?
                        .1,
                    );
                    Ok(())
                })
                .unwrap();
                receipt.unwrap()
            } else {
                let captured = match_ordered_lane(&input, &lane, None).unwrap();
                crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::CapturedLane::apply_capture(
                    Cow::Owned(captured), &mut state, &[true; 2], 1,
                )
                    .unwrap().1
            };
            let trace = ORDERED_SCALAR_TRACE.with(|trace| trace.borrow_mut().take().unwrap());
            let target = |port| {
                (coverage == Coverage::Complete).then_some(CellId::Projected(
                    if port == a { first } else { actual },
                    key,
                ))
            };
            assert_eq!(trace, authored.map(|port| (port, target(port))));
            assert_eq!(receipt.definite_old.len(), expected_kills);
            assert!(receipt.introduced.is_empty());
            let written = state.value_cell(CellId::Projected(first, key));
            assert!(written.contains(&ValueAlt::plain(ValueKind::Scalar)));
            assert_eq!(written.contains(&preimage), coverage == Coverage::Partial);
        }
    }
}

#[test]
fn substituted_ordered_group_shares_refinement_and_snapshot_carriers() {
    use super::super::super::call_publication::{CapturedPosts, ORDERED_SCALAR_TRACE};
    use super::super::call_match::match_ordered_lane;
    use std::borrow::Cow;
    use typed::{
        CellPort, CellPost, EntryPort, ObjectRef, PortId, ScalarSource, ValueSource,
        guard::{Guard, IdentityKind, Predicate},
        lane::Lane,
    };

    let (mut before, [first, second, dependency]) = parameter_allocations::<3>();
    let field = CallField::Field(0);
    let sibling = CallField::Field(1);
    let location = before.resolve_cells(2).with_singleton_proof();
    let mut ambiguous = typed_test_either_allocation(first, second);
    ambiguous.address = Some(location.clone());
    before.publish_store(&TypedStore::replace_cells(
        location,
        ambiguous.value.clone(),
    ));
    let source = ValueAlt {
        kind: ValueKind::Scalar,
        deps: vec![ReceiverDependency {
            entries: SmallSet::One(dependency),
            coverage: Coverage::Complete,
        }],
    };
    let entries = [
        ambiguous.clone(),
        EntryCapture {
            ty: Some(TypeId(1)),
            address: Some(AddressSet::from_cells(
                [first, second].map(|id| CellId::Projected(id, FieldKey::Field(0))),
                Coverage::Complete,
            )),
            ..Default::default()
        },
        // Separate provider holder, identical caller value observation.
        ambiguous,
        typed_test_allocation(first, Coverage::Complete),
        EntryCapture {
            ty: Some(TypeId(2)),
            value: CapturedValue {
                alternatives: vec![source.clone()],
                ..Default::default()
            },
            ..Default::default()
        },
    ];
    let ports = [
        EntryPort::Value {
            parameter: 0,
            path: Box::new([]),
        },
        EntryPort::Edge(PortId(0), field),
        EntryPort::Value {
            parameter: 1,
            path: Box::new([]),
        },
        EntryPort::Value {
            parameter: 2,
            path: Box::new([]),
        },
        EntryPort::Value {
            parameter: 3,
            path: Box::new([]),
        },
    ];
    let step = PortId(1);
    let ordered = ordered_fixture(&ports, [step, step]);
    let test = Predicate::Equal(IdentityKind::Allocation, PortId(2), PortId(3));
    let snapshot = Lane::guarded(
        Guard::new([(test, true)]).unwrap(),
        typed_test_product(vec![typed::Post {
            cells: vec![(
                CellPort::Edge(ObjectRef::Entry(PortId(2)), sibling),
                CellPost::Replace(vec![Some(typed_test_value(ValueSource::Scalar(
                    ScalarSource::EntryValue(PortId(4)),
                )))]),
            )],
            ..Default::default()
        }]),
    );
    let plain = Lane::compose_supports(vec![
        snapshot.clone(),
        Lane::Returning(
            typed::lane::Product::new(vec![typed::lane::Component {
                support: typed::SupportId(1),
                alternatives: vec![typed::Post {
                    results: vec![(
                        0,
                        typed_test_value(ValueSource::Scalar(ScalarSource::Independent)),
                    )],
                    ..Default::default()
                }],
            }])
            .unwrap(),
        ),
    ]);
    assert!(matches!(plain, Lane::Conjunction(_)));
    assert_eq!(super::sparse_lane_mode(&plain), (false, true));
    let lane = Lane::compose_supports(vec![ordered.clone(), snapshot]);
    let unguarded = Lane::compose_supports(vec![
        ordered,
        typed_test_lane(vec![typed::Post {
            results: vec![(
                0,
                typed_test_value(ValueSource::Scalar(ScalarSource::Independent)),
            )],
            ..Default::default()
        }]),
    ]);
    assert_eq!(super::sparse_lane_mode(&unguarded), (true, false));
    assert_eq!(super::sparse_lane_mode(&lane), (true, true));
    let input = typed_test_input(&before, &entries);
    let target = CellId::Projected(first, FieldKey::Field(0));
    let peer = CellId::Projected(first, FieldKey::Field(1));
    for sparse in [true, false] {
        let mut state = before.clone();
        ORDERED_SCALAR_TRACE.with(|trace| *trace.borrow_mut() = Some(Vec::new()));
        let receipt = if sparse {
            let mut receipt = None;
            visit_sparse_tuples::<()>(&input, &lane, &[test], None, (), |conditions, posts, ()| {
                assert_eq!(conditions.len(), 1);
                assert_eq!(posts.len(), 2);
                for condition in conditions {
                    condition.apply(&mut state);
                }
                assert!(receipt.is_none());
                receipt = Some(
                    <super::InlineVec<CapturedPost> as CapturedPosts>::apply_capture(
                        Cow::Owned(posts),
                        &mut state,
                        &[true; 3],
                        1,
                    )?
                    .1,
                );
                Ok(())
            })
            .unwrap();
            receipt.unwrap()
        } else {
            let captured = match_ordered_lane(&input, &lane, None).unwrap();
            crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::CapturedLane::apply_capture(
                Cow::Owned(captured), &mut state, &[true; 3], 1,
            )
                .unwrap().1
        };
        assert_eq!(
            ORDERED_SCALAR_TRACE.with(|trace| trace.borrow_mut().take().unwrap()),
            [(step, Some(target)); 2]
        );
        assert_eq!(
            state.value_cell(target),
            [ValueAlt::plain(ValueKind::Scalar)]
        );
        assert!(
            state
                .value_cell(CellId::Projected(second, FieldKey::Field(0)))
                .is_empty()
        );
        assert_eq!(state.value_cell(peer), std::slice::from_ref(&source));
        assert_eq!(receipt.introduced, [(peer, vec![source.clone()])]);
    }
}
