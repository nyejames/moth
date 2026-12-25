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
    CallPublicationPhase, CapturedEdit, CapturedPost,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::observations::ValueObservations;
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
                    .flat_map(|dep| dep.entries())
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
        may_suspend: false,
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
                    deps: vec![ReceiverDependency::Lookup {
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
                        deps: vec![ReceiverDependency::Lookup {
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
                        let [receiver] = loan.entries() else {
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
            streams: Box::new([OrderedStream::Scalar {
                support: typed::SupportId(1),
                ports: steps.into_iter().collect(),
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
        deps: vec![ReceiverDependency::Lookup {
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
            assert_eq!(
                super::sparse_lane_mode(&lane),
                (super::OrderedFlavor::Scalar, false)
            );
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
                super::visit_ordered_tuples::<()>(
                    &input,
                    &lane,
                    Some(&[]),
                    None,
                    (),
                    Default::default,
                    |conditions, posts, ()| {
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
                    },
                )
                .unwrap();
                receipt.unwrap()
            } else {
                let captured = match_ordered_lane(&input, &lane, None, Default::default).unwrap();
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
        deps: vec![ReceiverDependency::Lookup {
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
    assert_eq!(
        super::sparse_lane_mode(&plain),
        (super::OrderedFlavor::None, true)
    );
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
    assert_eq!(
        super::sparse_lane_mode(&unguarded),
        (super::OrderedFlavor::Scalar, false)
    );
    assert_eq!(
        super::sparse_lane_mode(&lane),
        (super::OrderedFlavor::Scalar, true)
    );
    let input = typed_test_input(&before, &entries);
    let target = CellId::Projected(first, FieldKey::Field(0));
    let peer = CellId::Projected(first, FieldKey::Field(1));
    for sparse in [true, false] {
        let mut state = before.clone();
        ORDERED_SCALAR_TRACE.with(|trace| *trace.borrow_mut() = Some(Vec::new()));
        let receipt = if sparse {
            let mut receipt = None;
            super::visit_ordered_tuples::<()>(
                &input,
                &lane,
                Some(&[test]),
                None,
                (),
                Default::default,
                |conditions, posts, ()| {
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
                },
            )
            .unwrap();
            receipt.unwrap()
        } else {
            let captured = match_ordered_lane(&input, &lane, None, Default::default).unwrap();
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

struct FreshCallReceiver<'a, 'hir> {
    context: &'a super::BorrowTransferContext<'hir>,
    view: super::OperationView<'a>,
    block: super::BlockId,
    pair_actual: crate::compiler_frontend::hir::ids::HirValueId,
    types: [TypeId; 6],
}

fn with_fresh_call_receiver(run: impl FnOnce(FreshCallReceiver<'_, '_>)) {
    use crate::compiler_frontend::analysis::borrow_checker::engine::BorrowChecker;
    use crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture;

    let fixture = PreparedHirFixture::new(
        r#"Node = (flag Bool)
Holder = (f Node, mark Bool)
Outer = (child Holder)
Pair = (left Holder, right Holder, tail Holder, branch Outer, peer Outer)
Branch = (left Outer, right Outer)
Spare = (mark Bool)
probe {p ~Pair, h ~Holder, n ~Node, o ~Outer, b ~Branch, x ~Spare, y ~Holder, z ~Holder  -> Pair:
    return p
}
"#,
    );
    let module = &fixture.hir;
    let projection = fixture.type_projection();
    let checker = BorrowChecker::new(
        module,
        &module.type_environment,
        &fixture.packages,
        &fixture.paths,
        &fixture.strings,
    )
    .with_type_projection(&projection);
    let function = module
        .functions
        .iter()
        .find(|f| f.params.len() == 8)
        .unwrap();
    let reachable = checker.collect_reachable_blocks(function).unwrap();
    let layout = checker.build_function_layout(function, &reachable).unwrap();
    let context = checker.transfer_context(function.id);
    let types = std::array::from_fn(|parameter| {
        let local = function.params[parameter];
        module
            .blocks
            .iter()
            .flat_map(|block| &block.locals)
            .find(|declared| declared.id == local)
            .unwrap()
            .ty
    });
    let pair_actual = (0..module.expressions.expression_count())
        .map(|at| crate::compiler_frontend::hir::ids::HirValueId(at as u32))
        .find(|&id| {
            matches!(
                &module.expressions.expression(id).kind,
                crate::compiler_frontend::hir::expressions::HirExpressionKind::Load(place)
                    if place.root == function.params[0]
            )
        })
        .expect("the returning load of Pair is a real place argument");
    run(FreshCallReceiver {
        context: &context,
        view: super::OperationView::from_layout(&layout),
        block: function.entry,
        pair_actual,
        types,
    });
}

impl FreshCallReceiver<'_, '_> {
    fn field(&self, ty: TypeId, field: u32) -> (FieldKey, TypeId) {
        super::super::call_capture::boundary_child(self.context, ty, CallField::Field(field))
            .unwrap()
    }

    fn receive(
        &self,
        phase: CallPublicationPhase,
        state: &BorrowState,
        lane: &typed::lane::Lane,
        ports: &[typed::EntryPort],
        entries: &[EntryCapture],
    ) -> Vec<(super::Rc<BorrowState>, ValueObservations)> {
        self.receive_selected(phase, state, lane, ports, entries, None)
    }

    fn capture_projected_pair(
        &self,
        state: &BorrowState,
        lane: &typed::lane::Lane,
        ports: &[typed::EntryPort],
        owners: &[typed::SupportId],
        selection: &[typed::SupportId],
    ) -> super::InlineVec<EntryCapture> {
        use super::super::call_capture::{
            CallActuals, capture_typed_actuals, qualified_ordered_factor,
        };
        use super::super::operands::CallArgumentTransfer;
        use crate::compiler_frontend::analysis::borrow_checker::transfer::call_semantics::ArgEffect;
        use crate::compiler_frontend::analysis::borrow_checker::transfer::{
            BlockTransferStats, SparseCallProjection,
        };

        let mut state = state.clone();
        let projected = SparseCallProjection {
            success: lane.clone(),
            ports: owners.into(),
            permissions: Default::default(),
            observed: Default::default(),
        };
        let mut stats = BlockTransferStats {
            sparse: true,
            ..Default::default()
        };
        let mut input = super::CallTransferContext::new(
            self.context,
            self.view,
            &mut state,
            self.block,
            17,
            None,
            &mut stats,
            None,
        );
        input.projected_call = Some(&projected);
        input.call_components = Some(selection);
        let args = [CallArgumentTransfer {
            argument: self.pair_actual,
            effect: ArgEffect::MutableBorrow,
        }];
        capture_typed_actuals(
            &mut input,
            &mut CallActuals::new(&args),
            ports,
            || qualified_ordered_factor(lane, Some(selection)),
            None,
            false,
        )
        .expect("projected actuals capture named predecessors")
    }

    fn receive_selected(
        &self,
        phase: CallPublicationPhase,
        state: &BorrowState,
        lane: &typed::lane::Lane,
        ports: &[typed::EntryPort],
        entries: &[EntryCapture],
        selection: Option<&[typed::SupportId]>,
    ) -> Vec<(super::Rc<BorrowState>, ValueObservations)> {
        use crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::{
            apply_captured_call_batch, with_call_observation_probe,
        };

        let congruence = typed::guard::ProjectionCongruence::new(ports);
        let mut delivered = Vec::new();
        let observations = super::Rc::new(std::cell::RefCell::new(Vec::new()));
        let probe = super::Rc::clone(&observations);
        let order = 17;
        with_call_observation_probe(
            move |observed_phase, _, observed_order, _, observation| {
                assert_eq!(observed_phase, phase);
                assert_eq!(observed_order, order);
                probe.borrow_mut().push(observation.clone());
            },
            || match phase {
                CallPublicationPhase::Sparse => super::replay_sparse_call::<()>(
                    self.context,
                    self.block,
                    &[],
                    self.view,
                    super::SparseCall {
                        actuals: super::Rc::new(super::SparseActuals {
                            entries: entries.iter().cloned().collect(),
                            parameters: super::InlineVec::One(self.types[0]),
                            basis: None,
                            congruence,
                            selection: selection.map(|supports| supports.iter().copied().collect()),
                        }),
                        lane: lane.clone(),
                        error: false,
                        result_types: super::InlineVec::Empty,
                        destinations: super::InlineVec::Empty,
                    },
                    &[],
                    order,
                    super::Rc::new(state.clone()),
                    (),
                    None,
                    |state, ()| delivered.push(state),
                    #[cfg(feature = "detailed_timers")]
                    None,
                )
                .unwrap(),
                CallPublicationPhase::Mandatory => {
                    let site = super::CallMatchSite {
                        context: self.context,
                        state,
                        operations: self.view,
                        block: self.block,
                        order,
                    };
                    let captured = super::with_call_match(
                        site,
                        entries,
                        &congruence,
                        &[self.types[0]],
                        &[],
                        lane,
                        false,
                        None,
                        false,
                        |input| {
                            super::super::call_match::match_ordered_lane(input, lane, None, || {
                                site.ordered_fresh_storage(false)
                            })
                        },
                    )
                    .unwrap();
                    let mut state = state.clone();
                    apply_captured_call_batch(
                        self.view,
                        super::CapturedCallBatch {
                            post: captured,
                            destinations: super::InlineVec::Empty,
                            checkpoints: Vec::new(),
                            member_reads: super::Demand::default(),
                            detachment: None,
                        },
                        [],
                        order,
                        &mut state,
                    )
                    .unwrap();
                    delivered.push(super::Rc::new(state));
                }
            },
        );
        let observations = observations.take();
        assert_eq!(observations.len(), delivered.len());
        delivered.into_iter().zip(observations).collect()
    }
}

fn fresh_named_value(path: &[u32]) -> typed::EntryPort {
    typed::EntryPort::Value {
        parameter: 0,
        path: path.iter().copied().map(CallField::Field).collect(),
    }
}

fn fresh_named_lane(
    ports: &[typed::EntryPort],
    authored: [typed::PortId; 2],
    snapshot: Option<typed::PortId>,
) -> typed::lane::Lane {
    use super::super::call_match::tests::fresh_receiver_lane;
    use typed::lane::{Lane, OrderedFactor};

    let Lane::Ordered(factor) = fresh_receiver_lane(authored) else {
        unreachable!()
    };
    let mut descriptor = (*factor.descriptor).clone();
    descriptor.ports = ports.into();
    if let Some(snapshot) = snapshot {
        descriptor.support_count = 2;
        descriptor.snapshot_cells = Box::new([(typed::SupportId(1), snapshot)]);
    }
    Lane::Ordered(std::sync::Arc::new(OrderedFactor {
        descriptor: std::sync::Arc::new(descriptor),
        stream: factor.stream,
    }))
}

fn with_ordered_scalar_sibling(lane: typed::lane::Lane, port: typed::PortId) -> typed::lane::Lane {
    use std::sync::Arc;
    use typed::{
        SupportId,
        lane::{Lane, OrderedFactor, OrderedStream},
    };

    let Lane::Ordered(factor) = lane else {
        unreachable!()
    };
    let mut descriptor = (*factor.descriptor).clone();
    descriptor.support_count = 2;
    descriptor.streams = descriptor
        .streams
        .into_vec()
        .into_iter()
        .chain([OrderedStream::Scalar {
            support: SupportId(1),
            ports: Box::new([port; 2]),
            permissions: Box::new([]),
        }])
        .collect();
    let descriptor = Arc::new(descriptor);
    Lane::compose_supports(
        (0..2)
            .map(|stream| {
                Lane::Ordered(Arc::new(OrderedFactor {
                    stream,
                    descriptor: Arc::clone(&descriptor),
                }))
            })
            .collect(),
    )
}

fn fresh_allocation_capture(
    ids: &[AllocId],
    ty: TypeId,
    coverage: Coverage,
    address: impl Into<Option<AddressSet>>,
) -> EntryCapture {
    EntryCapture {
        ty: Some(ty),
        value: CapturedValue::new(
            ids.iter()
                .map(|&id| StoredValue { id, writable: true })
                .collect(),
            Vec::new(),
        ),
        allocation_coverage: Some(coverage),
        address: address.into(),
        writable: Some(true),
        ..Default::default()
    }
}

fn fresh_address(cell: CellId) -> AddressSet {
    AddressSet::from_cells([cell], Coverage::Complete).with_singleton_proof()
}

fn fresh_payload(id: AllocId) -> ValueAlt {
    ValueAlt::plain(ValueKind::Allocation(StoredValue { id, writable: true }))
}

fn seed_absent_allocation(state: &mut BorrowState, cell: CellId) {
    state.publish_store(&TypedStore::replace_cells(
        fresh_address(cell),
        CapturedValue {
            alternatives: vec![ValueAlt::plain(ValueKind::Absent)],
            ..Default::default()
        },
    ));
}

fn seed_optional_allocation(state: &mut BorrowState, cell: CellId, value: AllocId) {
    let CellId::Projected(holder, key) = cell else {
        unreachable!()
    };
    seed_absent_allocation(state, cell);
    // Construct the union without removing the represented absence edge.
    state.record_constructed_value(holder, key, &CapturedValue::fresh(value), false);
}

fn seed_unknown_allocation(state: &mut BorrowState, cell: CellId, known: &[AllocId]) {
    state.publish_store(&TypedStore::replace_cells(
        fresh_address(cell),
        CapturedValue {
            values: known
                .iter()
                .map(|&id| StoredValue { id, writable: true })
                .collect(),
            alternatives: known
                .iter()
                .copied()
                .map(fresh_payload)
                .chain([ValueAlt::plain(ValueKind::Unknown)])
                .collect(),
            ..Default::default()
        },
    ));
}

fn fresh_kill(state: &BorrowState, cell: CellId) -> super::Demand {
    use crate::compiler_frontend::analysis::borrow_checker::transfer::facts::{
        Carrier, CarrierValue,
    };

    let rows = state.value_cell(cell);
    assert!(
        !rows.is_empty(),
        "the control must seed a real entry preimage"
    );
    rows.iter()
        .map(|value| {
            assert!(
                !value.deps.is_empty(),
                "the control must seed an actual carrier"
            );
            Carrier::Cell(cell, CarrierValue::of(value), value.deps.clone())
        })
        .collect()
}

fn assert_fresh_receipt(observations: &ValueObservations, kills: super::Demand) {
    assert!(observations.splits.is_empty(), "no introductions or rekeys");
    assert!(observations.tail.upward_reads.is_empty());
    assert_eq!(observations.tail.definite_kills, kills);
}

fn fresh_cell_payload(state: &BorrowState, cell: CellId) -> Vec<ValueAlt> {
    let CellId::Projected(holder, key) = cell else {
        panic!("an ordered fresh store targets a projected cell");
    };
    let rows = state.value_cell(cell);
    let edges = state
        .retained_edge_group(holder, key)
        .iter()
        .map(|edge| edge.value_alternative());
    if rows.is_empty() {
        // Dependency-free exact stores can represent the complete payload
        // solely in the allocation graph, without a separate carrier row.
        return edges.collect();
    }
    let allocation_kinds = |rows: &[ValueAlt]| {
        let mut kinds: Vec<_> = rows
            .iter()
            .map(|value| value.kind)
            .filter(|kind| matches!(kind, ValueKind::Allocation(_)))
            .collect();
        kinds.sort_unstable();
        kinds.dedup();
        kinds
    };
    assert_eq!(
        allocation_kinds(rows),
        allocation_kinds(&edges.collect::<Vec<_>>())
    );
    rows.to_vec()
}

/// Compare the whole affected value rows and the retained constructor fields.
fn fresh_objects(
    state: &BorrowState,
    cell: CellId,
    mut remaining: Vec<ValueAlt>,
    fresh_count: usize,
    field: FieldKey,
    exact: bool,
) -> Vec<AllocId> {
    let mut objects = Vec::new();
    for row in fresh_cell_payload(state, cell) {
        if let Some(index) = remaining.iter().position(|expected| expected == &row) {
            remaining.swap_remove(index);
        } else {
            let ValueKind::Allocation(value) = row.kind else {
                panic!("a named fresh store introduced a non-allocation payload: {row:?}");
            };
            assert_eq!(row, fresh_payload(value.id));
            assert_eq!(state.alloc_singular(value.id), exact);
            assert_eq!(
                fresh_cell_payload(state, CellId::Projected(value.id, field)),
                [ValueAlt::plain(ValueKind::Scalar)],
            );
            objects.push(value.id);
        }
    }
    assert!(
        remaining.is_empty(),
        "entry alternatives must survive exactly where not killed"
    );
    assert_eq!(objects.len(), fresh_count);
    objects
}

#[test]
fn fresh_holders_respect_the_named_predecessor_domains_in_both_receivers() {
    use super::super::call_match::tests::seed_fresh_preimage;
    use typed::{EntryPort::Edge, PortId};

    with_fresh_call_receiver(|receiver| {
        let [pair_ty, holder_ty, node_ty, ..] = receiver.types;
        let keys = [0, 1].map(|field| receiver.field(pair_ty, field).0);
        let field = receiver.field(holder_ty, 0).0;
        let child = receiver.field(node_ty, 0).0;
        let ports = [
            fresh_named_value(&[0]),
            fresh_named_value(&[1]),
            Edge(PortId(0), CallField::Field(0)),
            Edge(PortId(1), CallField::Field(0)),
            fresh_named_value(&[]),
        ];
        let lane = fresh_named_lane(&ports, [PortId(3), PortId(2)], None);
        for equal in [true, false] {
            let (mut before, [_, first, second, a, b, old, dep, _]) = parameter_allocations::<8>();
            let root = CellId::Slot(WrapperId::current(0));
            let candidates = [a, b];
            let parents = [first, second];
            let mut root_actual = fresh_allocation_capture(
                &parents,
                pair_ty,
                Coverage::Complete,
                fresh_address(root),
            );
            root_actual.value.alternatives = parents.map(fresh_payload).into();
            before.publish_store(&TypedStore::replace_cells(
                fresh_address(root),
                root_actual.value.clone(),
            ));
            assert_eq!(before.local_alloc_ids(0).0, parents);
            assert_eq!(before.value_cell(root), parents.map(fresh_payload));
            for (index, parent) in parents.into_iter().enumerate() {
                for (position, key) in keys.into_iter().enumerate() {
                    let holder = if equal {
                        candidates[index]
                    } else {
                        candidates[(index + position) % 2]
                    };
                    before.record_constructed_value(
                        parent,
                        key,
                        &CapturedValue::fresh(holder),
                        true,
                    );
                }
            }
            let cells = candidates.map(|holder| CellId::Projected(holder, field));
            for cell in cells {
                seed_fresh_preimage(&mut before, fresh_address(cell), old, dep);
            }
            let result_type = || EntryCapture {
                ty: Some(node_ty),
                ..Default::default()
            };
            let entries = [
                fresh_allocation_capture(&candidates, holder_ty, Coverage::Complete, None),
                fresh_allocation_capture(&candidates, holder_ty, Coverage::Complete, None),
                result_type(),
                result_type(),
                root_actual,
            ];

            // The root observation has no selected writer support. The
            // production capture must nevertheless materialize its ABI port.
            let selected = [typed::SupportId(0)];
            let mut owners = [selected[0]; 5];
            owners[4] = typed::SupportId(1);
            let projected =
                receiver.capture_projected_pair(&before, &lane, &ports, &owners, &selected);
            assert_eq!(
                projected[4].address.as_ref().and_then(AddressSet::definite),
                Some(root)
            );
            assert_eq!(
                projected[4]
                    .value
                    .values
                    .iter()
                    .map(|value| value.id)
                    .collect::<Vec<_>>(),
                parents
            );
            let sparse = receiver.receive_selected(
                CallPublicationPhase::Sparse,
                &before,
                &lane,
                &ports,
                &projected,
                Some(&selected),
            );
            assert_eq!(
                sparse.len(),
                2,
                "the two unrepresented crossed choices must be rejected"
            );
            let mut reached = Vec::new();
            for (state, receipt) in &sparse {
                let index = parents
                    .iter()
                    .position(|&parent| state.local_alloc_ids(0).0 == [parent])
                    .expect("publication must restrict the real predecessor slot");
                assert_eq!(state.value_cell(root), [fresh_payload(parents[index])]);
                reached.push(index);
                let mut killed = super::Demand::default();
                let mut objects = Vec::new();
                for (at, cell) in cells.into_iter().enumerate() {
                    if !equal || at == index {
                        killed.extend(fresh_kill(&before, cell));
                        objects.extend(fresh_objects(state, cell, Vec::new(), 1, child, true));
                    } else {
                        assert_eq!(
                            fresh_cell_payload(state, cell),
                            fresh_cell_payload(&before, cell)
                        );
                    }
                }
                if !equal {
                    assert_ne!(
                        objects[0], objects[1],
                        "equal recipes are distinct constructions"
                    );
                }
                assert_fresh_receipt(receipt, killed);
            }
            reached.sort_unstable();
            assert_eq!(reached, [0, 1]);

            let [(state, receipt)] = receiver
                .receive(
                    CallPublicationPhase::Mandatory,
                    &before,
                    &lane,
                    &ports,
                    &entries,
                )
                .try_into()
                .unwrap_or_else(|_| panic!("one joined mandatory publication"));
            assert_eq!(state.local_alloc_ids(0).0, parents);
            assert_eq!(state.value_cell(root), before.value_cell(root));
            for cell in cells {
                let mut expected: Vec<_> = sparse
                    .iter()
                    .flat_map(|(state, _)| fresh_cell_payload(state, cell))
                    .collect();
                expected.sort_unstable();
                expected.dedup();
                assert_eq!(fresh_cell_payload(&state, cell), expected);
            }
            assert_fresh_receipt(
                &receipt,
                if equal {
                    super::Demand::default()
                } else {
                    cells
                        .into_iter()
                        .flat_map(|cell| fresh_kill(&before, cell))
                        .collect()
                },
            );
        }
    });
}

#[test]
fn partial_fresh_candidates_follow_the_complete_sibling_in_both_receivers() {
    check_partial_fresh_predecessor(false, false);
}

#[test]
fn transitive_partial_fresh_receivers_distinguish_absence_from_unknown() {
    check_partial_fresh_predecessor(true, false);
    check_partial_fresh_predecessor(true, true);
}

fn check_partial_fresh_predecessor(transitive: bool, unknown: bool) {
    use super::super::call_match::tests::seed_fresh_preimage;
    use typed::{EntryPort::Edge, PortId, SupportId};

    with_fresh_call_receiver(|receiver| {
        let [pair_ty, holder_ty, node_ty, outer_ty, ..] = receiver.types;
        let left = receiver.field(pair_ty, 0).0;
        let right = receiver.field(pair_ty, if transitive { 3 } else { 1 }).0;
        let field = receiver.field(holder_ty, 0).0;
        let child = receiver.field(node_ty, 0).0;
        let mut ports = vec![
            fresh_named_value(&[0]),
            fresh_named_value(if transitive { &[3, 0] } else { &[1] }),
            Edge(PortId(0), CallField::Field(0)),
            Edge(PortId(1), CallField::Field(0)),
            fresh_named_value(&[]),
        ];
        if transitive {
            ports.push(fresh_named_value(&[3]));
        }
        let lane = fresh_named_lane(&ports, [PortId(2), PortId(3)], None);
        let (mut before, [x, p, q, a, b, old, dep, y]) = parameter_allocations::<8>();
        let root = CellId::Slot(WrapperId::current(0));
        let parents = [p, q];
        let cells = [a, b].map(|holder| CellId::Projected(holder, field));
        let mut root_value =
            fresh_allocation_capture(&parents, pair_ty, Coverage::Complete, None).value;
        root_value.alternatives = parents.map(fresh_payload).into();
        before.publish_store(&TypedStore::replace_cells(fresh_address(root), root_value));
        for (parent, holder) in [(p, a), (q, b)] {
            before.record_constructed_value(parent, left, &CapturedValue::fresh(holder), true);
        }
        let (optional_receiver, optional_referent) = if transitive {
            let child = receiver.field(outer_ty, 0).0;
            before.record_constructed_value(x, child, &CapturedValue::fresh(a), true);
            seed_optional_allocation(&mut before, CellId::Projected(y, child), b);
            before.record_constructed_value(q, right, &CapturedValue::fresh(y), true);
            (CellId::Projected(p, right), x)
        } else {
            before.record_constructed_value(p, right, &CapturedValue::fresh(a), true);
            (CellId::Projected(q, right), b)
        };
        let alternative = if unknown {
            ValueKind::Unknown
        } else {
            ValueKind::Absent
        };
        let mut optional_preimage = [
            ValueAlt::plain(alternative),
            fresh_payload(optional_referent),
        ];
        optional_preimage.sort_unstable();
        if unknown {
            seed_unknown_allocation(&mut before, optional_receiver, &[optional_referent]);
        } else {
            seed_optional_allocation(&mut before, optional_receiver, optional_referent);
        }
        assert_eq!(
            fresh_cell_payload(&before, optional_receiver),
            optional_preimage
        );
        for cell in cells {
            seed_fresh_preimage(&mut before, fresh_address(cell), old, dep);
        }
        let selected = [SupportId(0)];
        let mut owners = vec![SupportId(0); ports.len()];
        owners[4..].fill(SupportId(1));
        let entries = receiver.capture_projected_pair(&before, &lane, &ports, &owners, &selected);
        assert_eq!(entries[0].allocation_coverage, Some(Coverage::Complete));
        assert_eq!(entries[1].allocation_coverage, Some(Coverage::Partial));
        assert_eq!(
            entries[1]
                .value
                .values
                .iter()
                .map(|value| value.id)
                .collect::<Vec<_>>(),
            [a, b]
        );
        if transitive {
            assert_eq!(entries[5].allocation_coverage, Some(Coverage::Partial));
        }
        assert_eq!(
            entries[1]
                .value
                .alternatives
                .iter()
                .any(|row| row.kind == ValueKind::Unknown),
            unknown,
        );
        let (sparse, occurrences) = trace_fresh_stores(|| {
            receiver.receive_selected(
                CallPublicationPhase::Sparse,
                &before,
                &lane,
                &ports,
                &entries,
                Some(&selected),
            )
        });
        assert_eq!(sparse.len(), 2);
        assert_eq!(occurrences.len(), 4);
        let mut seen = [false; 2];
        for ((state, receipt), observed) in sparse.iter().zip(occurrences.as_chunks::<2>().0) {
            let at = parents
                .iter()
                .position(|&parent| state.local_alloc_ids(0).0 == [parent])
                .expect("the real predecessor slot is restricted by the complete receiver");
            assert!(!std::mem::replace(&mut seen[at], true));
            let [(PortId(2), Some(exact)), (PortId(3), Some(partial))] = observed else {
                panic!("both authored fresh writes must have a known receiver");
            };
            assert!(state.alloc_singular(*exact));
            assert!(!state.alloc_singular(*partial));
            let mut expected = [*exact, *partial].map(fresh_payload);
            expected.sort_unstable();
            assert_eq!(fresh_cell_payload(state, cells[at]), expected);
            for id in [*exact, *partial] {
                assert_eq!(
                    fresh_cell_payload(state, CellId::Projected(id, child)),
                    [ValueAlt::plain(ValueKind::Scalar)],
                );
            }
            let other = cells[1 - at];
            let mut other_rows = fresh_cell_payload(&before, other);
            if unknown && at == 0 {
                // An actual unknown prefix can still reach the known
                // candidate also seen under the other parent.
                other_rows.push(fresh_payload(*partial));
                other_rows.sort_unstable();
            }
            assert_eq!(fresh_cell_payload(state, other), other_rows);
            assert_eq!(
                fresh_cell_payload(state, optional_receiver),
                optional_preimage
            );
            assert_fresh_receipt(receipt, fresh_kill(&before, cells[at]));
        }
        assert_eq!(seen, [true; 2]);
        let [(state, receipt)] = receiver
            .receive(
                CallPublicationPhase::Mandatory,
                &before,
                &lane,
                &ports,
                &entries,
            )
            .try_into()
            .unwrap_or_else(|_| panic!("one mandatory joined publication"));
        assert_eq!(state.local_alloc_ids(0).0, parents);
        assert_eq!(
            fresh_cell_payload(&state, optional_receiver),
            optional_preimage
        );
        for cell in cells {
            let mut expected: Vec<_> = sparse
                .iter()
                .flat_map(|(state, _)| fresh_cell_payload(state, cell))
                .collect();
            expected.sort_unstable();
            expected.dedup();
            assert_eq!(fresh_cell_payload(&state, cell), expected);
        }
        assert_fresh_receipt(&receipt, super::Demand::default());
    });
}

#[test]
fn fresh_exact_cell_survives_a_partial_ordered_scalar_sibling_in_both_receivers() {
    use super::super::call_match::tests::seed_fresh_preimage;
    use crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::ORDERED_SCALAR_TRACE;
    use typed::{EntryPort::Edge, PortId, SupportId};

    with_fresh_call_receiver(|receiver| {
        let [pair_ty, holder_ty, node_ty, ..] = receiver.types;
        let field = receiver.field(holder_ty, 0).0;
        let child = receiver.field(node_ty, 0).0;
        let mark = receiver.field(holder_ty, 1).0;
        let ports = [
            fresh_named_value(&[0]),
            fresh_named_value(&[1]),
            Edge(PortId(0), CallField::Field(0)),
            Edge(PortId(1), CallField::Field(0)),
            fresh_named_value(&[]),
            fresh_named_value(&[2]),
            Edge(PortId(5), CallField::Field(1)),
        ];
        let lane = with_ordered_scalar_sibling(
            fresh_named_lane(&ports, [PortId(2), PortId(3)], None),
            PortId(6),
        );
        let (mut before, [pair, holder, old, dep, ..]) = parameter_allocations::<8>();
        for ordinal in [0, 1] {
            let key = receiver.field(pair_ty, ordinal).0;
            before.record_constructed_value(pair, key, &CapturedValue::fresh(holder), true);
        }
        let tail = CellId::Projected(pair, receiver.field(pair_ty, 2).0);
        seed_optional_allocation(&mut before, tail, holder);
        let cell = CellId::Projected(holder, field);
        let peer = CellId::Projected(holder, mark);
        seed_fresh_preimage(&mut before, fresh_address(cell), old, dep);
        let dependent_scalar = ValueAlt {
            kind: ValueKind::Scalar,
            deps: vec![ReceiverDependency::Lookup {
                entries: SmallSet::One(dep),
                coverage: Coverage::Complete,
            }],
        };
        before.publish_store(&TypedStore::replace_cells(
            fresh_address(peer),
            CapturedValue {
                alternatives: vec![dependent_scalar.clone()],
                ..Default::default()
            },
        ));
        let selected = [SupportId(0), SupportId(1)];
        let owners = [
            SupportId(0),
            SupportId(0),
            SupportId(0),
            SupportId(0),
            SupportId(2),
            SupportId(1),
            SupportId(1),
        ];
        let entries = receiver.capture_projected_pair(&before, &lane, &ports, &owners, &selected);
        assert_eq!(entries[0].allocation_coverage, Some(Coverage::Complete));
        assert_eq!(entries[1].allocation_coverage, Some(Coverage::Complete));
        assert_eq!(entries[5].allocation_coverage, Some(Coverage::Partial));
        assert_eq!(entries[4].ty, Some(pair_ty));
        assert!(entries[4].address.is_none());
        assert_eq!(entries[4].allocation_coverage, None);
        for phase in [
            CallPublicationPhase::Sparse,
            CallPublicationPhase::Mandatory,
        ] {
            ORDERED_SCALAR_TRACE.with(|trace| *trace.borrow_mut() = Some(Vec::new()));
            let (received, trace) = trace_fresh_stores(|| {
                receiver.receive_selected(phase, &before, &lane, &ports, &entries, Some(&selected))
            });
            assert_eq!(
                ORDERED_SCALAR_TRACE.with(|trace| trace.borrow_mut().take().unwrap()),
                [(PortId(6), None); 2],
            );
            let [(state, receipt)] = received
                .try_into()
                .unwrap_or_else(|_| panic!("one mixed ordered tuple"));
            let [(PortId(2), None), (PortId(3), Some(last))] = trace.as_slice() else {
                panic!("the independent partial marker must not weaken the fresh winner");
            };
            assert_eq!(
                fresh_objects(&state, cell, Vec::new(), 1, child, true),
                [*last]
            );
            assert_eq!(
                state.value_cell(peer),
                [ValueAlt::plain(ValueKind::Scalar), dependent_scalar.clone()]
            );
            assert_fresh_receipt(&receipt, fresh_kill(&before, cell));
        }
    });
}

#[test]
fn certified_partial_scalar_writes_follow_fresh_predecessor_splits() {
    use super::super::call_match::tests::seed_fresh_preimage;
    use typed::{
        CellPort, CellPost,
        EntryPort::Edge,
        ObjectRef, PortId, ScalarSource, SupportId, ValueSource,
        lane::{Component, Lane, Product},
    };

    with_fresh_call_receiver(|receiver| {
        let [pair_ty, holder_ty, node_ty, ..] = receiver.types;
        let left = receiver.field(pair_ty, 0).0;
        let tail = receiver.field(pair_ty, 2).0;
        let field = receiver.field(holder_ty, 0).0;
        let mark = receiver.field(holder_ty, 1).0;
        let child = receiver.field(node_ty, 0).0;
        let ports = [
            fresh_named_value(&[0]),
            fresh_named_value(&[2]),
            Edge(PortId(0), CallField::Field(0)),
            Edge(PortId(1), CallField::Field(1)),
            fresh_named_value(&[]),
        ];
        let selected = [SupportId(0), SupportId(1)];
        let owners = [
            SupportId(0),
            SupportId(1),
            SupportId(0),
            SupportId(1),
            SupportId(2),
        ];
        let (mut before, [_, p, q, a, b, c, d, old]) = parameter_allocations::<8>();
        let root = CellId::Slot(WrapperId::current(0));
        let parents = [p, q];
        let cells = [a, b].map(|holder| CellId::Projected(holder, field));
        let markers = [c, d].map(|holder| CellId::Projected(holder, mark));
        let mut root_value =
            fresh_allocation_capture(&parents, pair_ty, Coverage::Complete, None).value;
        root_value.alternatives = parents.map(fresh_payload).into();
        before.publish_store(&TypedStore::replace_cells(fresh_address(root), root_value));
        for (parent, holder) in [(p, a), (q, b)] {
            before.record_constructed_value(parent, left, &CapturedValue::fresh(holder), true);
        }
        before.record_constructed_value(p, tail, &CapturedValue::fresh(c), true);
        seed_optional_allocation(&mut before, CellId::Projected(q, tail), d);
        let dependent = ValueAlt {
            kind: ValueKind::Scalar,
            deps: vec![ReceiverDependency::Lookup {
                entries: SmallSet::One(old),
                coverage: Coverage::Complete,
            }],
        };
        let marker_rows = [ValueAlt::plain(ValueKind::Scalar), dependent.clone()];
        for (cell, marker) in cells.into_iter().zip(markers) {
            seed_fresh_preimage(&mut before, fresh_address(cell), old, old);
            before.publish_store(&TypedStore::replace_cells(
                fresh_address(marker),
                CapturedValue {
                    alternatives: vec![dependent.clone()],
                    ..Default::default()
                },
            ));
        }
        for ordered_scalar in [false, true] {
            let marker = PortId(3);
            let fresh =
                fresh_named_lane(&ports, [PortId(2); 2], (!ordered_scalar).then_some(marker));
            let lane = if ordered_scalar {
                with_ordered_scalar_sibling(fresh, marker)
            } else {
                let snapshot = Lane::Returning(
                    Product::new(vec![Component {
                        support: SupportId(1),
                        alternatives: vec![typed::Post {
                            cells: vec![(
                                CellPort::Edge(ObjectRef::Entry(PortId(1)), CallField::Field(1)),
                                CellPost::Replace(vec![Some(typed_test_value(
                                    ValueSource::Scalar(ScalarSource::Independent),
                                ))]),
                            )],
                            ..Default::default()
                        }],
                    }])
                    .unwrap(),
                );
                Lane::compose_supports(vec![fresh, snapshot])
            };
            let entries =
                receiver.capture_projected_pair(&before, &lane, &ports, &owners, &selected);
            assert_eq!(entries[0].allocation_coverage, Some(Coverage::Complete));
            assert_eq!(entries[1].allocation_coverage, Some(Coverage::Partial));
            let sparse = receiver.receive_selected(
                CallPublicationPhase::Sparse,
                &before,
                &lane,
                &ports,
                &entries,
                Some(&selected),
            );
            assert_eq!(sparse.len(), 2);
            let mut seen = [false; 2];
            for (state, receipt) in &sparse {
                let at = parents
                    .iter()
                    .position(|&parent| state.local_alloc_ids(0).0 == [parent])
                    .expect("fresh choices restrict the real predecessor slot");
                assert!(!std::mem::replace(&mut seen[at], true));
                fresh_objects(state, cells[at], Vec::new(), 1, child, true);
                assert_eq!(
                    fresh_cell_payload(state, cells[1 - at]),
                    fresh_cell_payload(&before, cells[1 - at])
                );
                assert_eq!(state.value_cell(markers[at]), marker_rows);
                assert_eq!(
                    state.value_cell(markers[1 - at]),
                    std::slice::from_ref(&dependent)
                );
                assert_fresh_receipt(receipt, fresh_kill(&before, cells[at]));
            }
            assert_eq!(seen, [true; 2]);
            let [(state, receipt)] = receiver
                .receive(
                    CallPublicationPhase::Mandatory,
                    &before,
                    &lane,
                    &ports,
                    &entries,
                )
                .try_into()
                .unwrap_or_else(|_| panic!("one joined mandatory publication"));
            assert_eq!(state.local_alloc_ids(0).0, parents);
            for (cell, marker) in cells.into_iter().zip(markers) {
                let mut expected: Vec<_> = sparse
                    .iter()
                    .flat_map(|(state, _)| fresh_cell_payload(state, cell))
                    .collect();
                expected.sort_unstable();
                expected.dedup();
                assert_eq!(fresh_cell_payload(&state, cell), expected);
                assert_eq!(state.value_cell(marker), marker_rows);
            }
            assert_fresh_receipt(&receipt, super::Demand::default());
        }
    });
}

#[test]
fn qualified_unknown_receivers_never_claim_an_exact_preimage() {
    use super::super::call_match::tests::seed_fresh_preimage;
    use typed::{
        CellPort, CellPost,
        EntryPort::Edge,
        ObjectRef, PortId, ScalarSource, SupportId, ValueSource,
        lane::{Component, Lane, Product},
    };

    with_fresh_call_receiver(|receiver| {
        let [pair_ty, holder_ty, node_ty, ..] = receiver.types;
        let [left, right, tail] = [0, 1, 2].map(|field| receiver.field(pair_ty, field).0);
        let field = receiver.field(holder_ty, 0).0;
        let mark = receiver.field(holder_ty, 1).0;
        let child = receiver.field(node_ty, 0).0;
        let ports = [
            fresh_named_value(&[0]),
            fresh_named_value(&[1]),
            Edge(PortId(0), CallField::Field(0)),
            Edge(PortId(1), CallField::Field(0)),
            fresh_named_value(&[]),
            fresh_named_value(&[2]),
            Edge(PortId(5), CallField::Field(1)),
        ];
        let supports = [SupportId(0), SupportId(1)];
        let owners = [
            SupportId(0),
            SupportId(0),
            SupportId(0),
            SupportId(0),
            SupportId(2),
            SupportId(1),
            SupportId(1),
        ];
        let (mut before, [p, a, b, c, old, dep, extra, _]) = parameter_allocations::<8>();
        let marker = CellId::Projected(c, mark);
        let exact = CellId::Projected(b, field);
        before.record_constructed_value(p, right, &CapturedValue::fresh(b), true);
        seed_unknown_allocation(&mut before, CellId::Projected(p, tail), &[c]);
        let dependent = ValueAlt {
            kind: ValueKind::Scalar,
            deps: vec![ReceiverDependency::Lookup {
                entries: SmallSet::One(dep),
                coverage: Coverage::Complete,
            }],
        };
        before.publish_store(&TypedStore::replace_cells(
            fresh_address(marker),
            CapturedValue {
                alternatives: vec![dependent.clone()],
                ..Default::default()
            },
        ));
        for id in [a, b, extra] {
            seed_fresh_preimage(
                &mut before,
                fresh_address(CellId::Projected(id, field)),
                old,
                dep,
            );
        }
        for known in [&[a][..], &[a, extra][..]] {
            let mut before = before.clone();
            seed_unknown_allocation(&mut before, CellId::Projected(p, left), known);
            for sibling in [None, Some(false), Some(true)] {
                let fresh = fresh_named_lane(
                    &ports,
                    [PortId(2), PortId(3)],
                    (sibling == Some(false)).then_some(PortId(6)),
                );
                let lane = match sibling {
                    None => fresh,
                    Some(true) => with_ordered_scalar_sibling(fresh, PortId(6)),
                    Some(false) => Lane::compose_supports(vec![
                        fresh,
                        Lane::Returning(
                            Product::new(vec![Component {
                                support: SupportId(1),
                                alternatives: vec![typed::Post {
                                    cells: vec![(
                                        CellPort::Edge(
                                            ObjectRef::Entry(PortId(5)),
                                            CallField::Field(1),
                                        ),
                                        CellPost::Replace(vec![Some(typed_test_value(
                                            ValueSource::Scalar(ScalarSource::Independent),
                                        ))]),
                                    )],
                                    ..Default::default()
                                }],
                            }])
                            .unwrap(),
                        ),
                    ]),
                };
                let selected = if sibling.is_some() {
                    &supports[..]
                } else {
                    &supports[..1]
                };
                let entries =
                    receiver.capture_projected_pair(&before, &lane, &ports, &owners, selected);
                let raw_unknown = |port: usize| {
                    let entry = &entries[port];
                    assert_eq!(entry.allocation_coverage, Some(Coverage::Partial));
                    assert!(
                        entry
                            .value
                            .alternatives
                            .iter()
                            .any(|row| row.kind == ValueKind::Unknown)
                    );
                };
                raw_unknown(0);
                assert_eq!(entries[0].value.values.len(), known.len());
                assert_eq!(entries[1].allocation_coverage, Some(Coverage::Complete));
                if sibling.is_some() {
                    raw_unknown(5);
                }
                for phase in [
                    CallPublicationPhase::Sparse,
                    CallPublicationPhase::Mandatory,
                ] {
                    let (received, trace) = trace_fresh_stores(|| {
                        receiver.receive_selected(
                            phase,
                            &before,
                            &lane,
                            &ports,
                            &entries,
                            Some(selected),
                        )
                    });
                    let [(state, receipt)] = received.try_into().unwrap_or_else(|_| {
                        panic!("a known candidate of an unknown load is not a tuple choice")
                    });
                    let [(PortId(2), Some(residual)), (PortId(3), Some(exact_object))] =
                        trace.as_slice()
                    else {
                        panic!("both authored stores must execute");
                    };
                    for &id in known {
                        let cell = CellId::Projected(id, field);
                        assert_eq!(
                            fresh_objects(
                                &state,
                                cell,
                                before.value_cell(cell).to_vec(),
                                1,
                                child,
                                false
                            ),
                            [*residual],
                        );
                    }
                    assert_eq!(
                        fresh_objects(&state, exact, Vec::new(), 1, child, true),
                        [*exact_object]
                    );
                    assert_fresh_receipt(&receipt, fresh_kill(&before, exact));
                    if sibling.is_some() {
                        assert_eq!(
                            state.value_cell(marker),
                            [ValueAlt::plain(ValueKind::Scalar), dependent.clone()],
                        );
                    }
                }
            }
        }
    });
}

#[test]
fn fresh_exact_cell_survives_a_certified_partial_snapshot_sibling_in_both_receivers() {
    use super::super::call_match::tests::seed_fresh_preimage;
    use typed::{
        CellPort, CellPost,
        EntryPort::Edge,
        ObjectRef, PortId, ScalarSource, SupportId, ValueSource,
        lane::{Component, Lane, Product},
    };

    with_fresh_call_receiver(|receiver| {
        let [pair_ty, holder_ty, node_ty, _, _, spare_ty] = receiver.types;
        let (field, _) = receiver.field(holder_ty, 0);
        let markers = [(holder_ty, 1), (spare_ty, 0), (node_ty, 0)];
        let child = receiver.field(node_ty, 0).0;
        for (kind, certified, known_prefix, preserves_exact) in [
            (0, true, true, true),   // one caller-space group
            (1, true, true, true),   // independently factored callers
            (0, false, true, false), // ordinary unqualified sibling
            (0, true, false, false), // unresolved receiver prefix
            (2, true, true, false),  // terminal intersects a required prefix
        ] {
            let (mut before, [pair, holder, old, dep, spare, ..]) = parameter_allocations::<8>();
            let cell = CellId::Projected(holder, field);
            let (peer_ty, selector) = markers[kind];
            let (marker, marker_ty) = receiver.field(peer_ty, selector);
            let (peer_route, peer_holder) = match kind {
                0 => (fresh_named_value(&[2]), holder),
                1 => (
                    typed::EntryPort::Value {
                        parameter: 1,
                        path: Box::new([]),
                    },
                    spare,
                ),
                2 => (fresh_named_value(&[0, 0]), old),
                _ => unreachable!(),
            };
            let selector = CallField::Field(selector);
            let peer = CellId::Projected(peer_holder, marker);
            seed_fresh_preimage(&mut before, fresh_address(cell), old, dep);
            let dependent_scalar = ValueAlt {
                kind: ValueKind::Scalar,
                deps: vec![ReceiverDependency::Lookup {
                    entries: SmallSet::One(dep),
                    coverage: Coverage::Complete,
                }],
            };
            before.publish_store(&TypedStore::replace_cells(
                fresh_address(peer),
                CapturedValue {
                    alternatives: vec![dependent_scalar.clone()],
                    ..Default::default()
                },
            ));
            let before_peer = [ValueAlt::plain(ValueKind::Scalar), dependent_scalar];
            let ports = [
                fresh_named_value(&[0]),
                fresh_named_value(&[1]),
                Edge(PortId(0), CallField::Field(0)),
                Edge(PortId(1), CallField::Field(0)),
                fresh_named_value(&[]),
                peer_route,
                Edge(PortId(5), selector),
            ];
            let mut root = fresh_allocation_capture(&[pair], pair_ty, Coverage::Complete, None);
            if !known_prefix {
                root.ty = None;
            }
            let entries = [
                fresh_allocation_capture(&[holder], holder_ty, Coverage::Complete, None),
                fresh_allocation_capture(&[holder], holder_ty, Coverage::Complete, None),
                EntryCapture {
                    ty: Some(node_ty),
                    ..Default::default()
                },
                EntryCapture {
                    ty: Some(node_ty),
                    ..Default::default()
                },
                root,
                fresh_allocation_capture(&[peer_holder], peer_ty, Coverage::Partial, None),
                EntryCapture {
                    ty: Some(marker_ty),
                    ..Default::default()
                },
            ];
            let snapshot = Lane::Returning(
                Product::new(vec![Component {
                    support: SupportId(1),
                    alternatives: vec![typed::Post {
                        cells: vec![(
                            CellPort::Edge(ObjectRef::Entry(PortId(5)), selector),
                            CellPost::Replace(vec![Some(typed_test_value(ValueSource::Scalar(
                                ScalarSource::Independent,
                            )))]),
                        )],
                        ..Default::default()
                    }],
                }])
                .unwrap(),
            );
            let ordered = fresh_named_lane(
                &ports,
                [PortId(3), PortId(2)],
                certified.then_some(PortId(6)),
            );
            let lane = Lane::compose_supports(vec![ordered, snapshot]);
            for phase in [
                CallPublicationPhase::Sparse,
                CallPublicationPhase::Mandatory,
            ] {
                let (received, occurrences) = trace_fresh_stores(|| {
                    receiver.receive(phase, &before, &lane, &ports, &entries)
                });
                let [(state, receipt)] = received
                    .try_into()
                    .unwrap_or_else(|_| panic!("one mixed physical receiver tuple"));
                let [(PortId(3), first), (PortId(2), Some(last))] = occurrences.as_slice() else {
                    panic!("the ordered stream must execute both authored stores");
                };
                assert_eq!(state.value_cell(peer), before_peer);
                if preserves_exact {
                    assert_eq!(*first, None);
                    assert_eq!(
                        fresh_objects(&state, cell, Vec::new(), 1, child, true),
                        [*last]
                    );
                    assert_fresh_receipt(&receipt, fresh_kill(&before, cell));
                } else {
                    let first = first.expect("without the named proof both occurrences survive");
                    let objects = fresh_objects(
                        &state,
                        cell,
                        before.value_cell(cell).to_vec(),
                        2,
                        child,
                        false,
                    );
                    assert!(objects.contains(&first) && objects.contains(last));
                    assert_fresh_receipt(&receipt, super::Demand::default());
                }
            }
        }
    });
}

#[test]
fn fresh_residual_occurrences_share_only_a_definite_caller_load_in_both_receivers() {
    use super::super::call_match::tests::seed_fresh_preimage;
    use typed::{EntryPort::Edge, PortId};

    with_fresh_call_receiver(|receiver| {
        let [_, holder_ty, node_ty, outer_ty, branch_ty, _] = receiver.types;
        let [left, right] = [0, 1].map(|field| receiver.field(branch_ty, field).0);
        let prefix = receiver.field(outer_ty, 0).0;
        let field = receiver.field(holder_ty, 0).0;
        let child = receiver.field(node_ty, 0).0;
        let ports = [
            fresh_named_value(&[0, 0]),
            fresh_named_value(&[1, 0]),
            Edge(PortId(0), CallField::Field(0)),
            Edge(PortId(1), CallField::Field(0)),
            fresh_named_value(&[]),
            fresh_named_value(&[0]),
            fresh_named_value(&[1]),
        ];
        let lane = fresh_named_lane(&ports, [PortId(2), PortId(3)], None);
        for (shared_load, different_candidates) in [(true, false), (true, true), (false, false)] {
            let (mut before, [branch, first, second, a, b, old, dep, _]) =
                parameter_allocations::<8>();
            let outer = if shared_load { first } else { second };
            for (key, id) in [(left, first), (right, outer)] {
                before.record_constructed_value(branch, key, &CapturedValue::fresh(id), true);
            }
            let ids = [a, b];
            let captures = std::array::from_fn(|index| {
                let id = [first, outer][index];
                let address = fresh_address(CellId::Projected(id, prefix));
                let mut captured =
                    fresh_allocation_capture(&ids, holder_ty, Coverage::Partial, address.clone());
                captured
                    .value
                    .alternatives
                    .push(ValueAlt::plain(ValueKind::Unknown));
                before.publish_store(&TypedStore::replace_cells(address, captured.value.clone()));
                if different_candidates {
                    captured.value.values.retain(|value| value.id == ids[index]);
                    captured.value.alternatives.retain(|value| {
                        !matches!(value.kind, ValueKind::Allocation(value) if value.id != ids[index])
                    });
                }
                captured
            });
            let cells = [a, b].map(|id| CellId::Projected(id, field));
            seed_fresh_preimage(&mut before, fresh_address(cells[0]), old, dep);
            seed_absent_allocation(&mut before, cells[1]);
            let [empty] = before.retained_edge_group(b, field) else {
                panic!("the absent preimage must also exist in the allocation graph");
            };
            assert_eq!(
                empty.value_alternative(),
                ValueAlt::plain(ValueKind::Absent)
            );
            let [left_load, right_load] = captures;
            let entries = [
                left_load,
                right_load,
                EntryCapture {
                    ty: Some(node_ty),
                    ..Default::default()
                },
                EntryCapture {
                    ty: Some(node_ty),
                    ..Default::default()
                },
                fresh_allocation_capture(&[branch], branch_ty, Coverage::Complete, None),
                fresh_allocation_capture(&[first], outer_ty, Coverage::Complete, None),
                fresh_allocation_capture(&[outer], outer_ty, Coverage::Complete, None),
            ];
            for phase in [
                CallPublicationPhase::Sparse,
                CallPublicationPhase::Mandatory,
            ] {
                let (received, occurrences) = trace_fresh_stores(|| {
                    receiver.receive(phase, &before, &lane, &ports, &entries)
                });
                let [(state, receipt)] = received
                    .try_into()
                    .unwrap_or_else(|_| panic!("one residual physical receiver tuple"));
                let [(PortId(2), first_occurrence), (PortId(3), Some(last))] =
                    occurrences.as_slice()
                else {
                    panic!("the ordered stream must execute both authored stores");
                };
                let objects = cells.map(|cell| {
                    fresh_objects(
                        &state,
                        cell,
                        before.value_cell(cell).to_vec(),
                        if shared_load { 1 } else { 2 },
                        child,
                        false,
                    )
                });
                assert_eq!(
                    objects[0], objects[1],
                    "each occurrence shares its identity over candidate routes"
                );
                assert!(objects[0].contains(last));
                if shared_load {
                    assert_eq!(*first_occurrence, None);
                } else {
                    let early = first_occurrence.expect(
                        "distinct, potentially overlapping loads preserve both occurrences",
                    );
                    assert_ne!(early, *last);
                    assert!(objects[0].contains(&early));
                }
                for id in [first, outer] {
                    let cell = CellId::Projected(id, prefix);
                    assert_eq!(state.value_cell(cell), before.value_cell(cell));
                }
                assert_fresh_receipt(&receipt, super::Demand::default());
            }
        }
    });
}

#[test]
fn acquired_named_load_from_an_open_parent_cannot_coalesce_residual_fresh_stores() {
    use super::super::call_match::tests::seed_fresh_preimage;
    use typed::{EntryPort::Edge, PortId, SupportId};

    with_fresh_call_receiver(|receiver| {
        let [pair_ty, holder_ty, node_ty, outer_ty, ..] = receiver.types;
        let [branch, peer] = [3, 4].map(|field| receiver.field(pair_ty, field).0);
        let child = receiver.field(outer_ty, 0).0;
        let field = receiver.field(holder_ty, 0).0;
        let flag = receiver.field(node_ty, 0).0;
        let ports = [
            fresh_named_value(&[3, 0]),
            fresh_named_value(&[4, 0]),
            Edge(PortId(0), CallField::Field(0)),
            Edge(PortId(1), CallField::Field(0)),
            fresh_named_value(&[]),
            fresh_named_value(&[3]),
            fresh_named_value(&[4]),
        ];
        let lane = fresh_named_lane(&ports, [PortId(2), PortId(3)], None);
        let owners = [SupportId(0); 7];
        let selected = [SupportId(0)];

        for open_parent in [false, true] {
            let (mut before, [pair, outer, a, b, old, dep, ..]) = parameter_allocations::<8>();
            let branch_cell = CellId::Projected(pair, branch);
            let supplying_cell = CellId::Projected(outer, child);
            before.record_constructed_value(pair, peer, &CapturedValue::fresh(outer), true);
            if open_parent {
                seed_unknown_allocation(&mut before, branch_cell, &[outer]);
            } else {
                before.record_constructed_value(pair, branch, &CapturedValue::fresh(outer), true);
            }
            seed_unknown_allocation(&mut before, supplying_cell, &[a, b]);
            let cells = [a, b].map(|holder| CellId::Projected(holder, field));
            for cell in cells {
                seed_fresh_preimage(&mut before, fresh_address(cell), old, dep);
            }

            let entries =
                receiver.capture_projected_pair(&before, &lane, &ports, &owners, &selected);
            let address = |port: usize| entries[port].address.as_ref().unwrap();
            assert_eq!(address(5).definite(), Some(branch_cell));
            assert_eq!(address(0).cells(), &[supplying_cell]);
            assert_eq!(address(1).cells(), &[supplying_cell]);
            assert_eq!(
                address(0).definite(),
                (!open_parent).then_some(supplying_cell)
            );
            assert_eq!(address(1).definite(), Some(supplying_cell));
            assert_eq!(
                address(0).may_coverage(),
                if open_parent {
                    Coverage::Partial
                } else {
                    Coverage::Complete
                },
            );
            for entry in &entries[..2] {
                assert_eq!(entry.allocation_coverage, Some(Coverage::Partial));
                assert_eq!(
                    entry
                        .value
                        .values
                        .iter()
                        .map(|value| value.id)
                        .collect::<Vec<_>>(),
                    [a, b],
                );
            }

            for phase in [
                CallPublicationPhase::Sparse,
                CallPublicationPhase::Mandatory,
            ] {
                let (received, trace) = trace_fresh_stores(|| {
                    receiver.receive_selected(
                        phase,
                        &before,
                        &lane,
                        &ports,
                        &entries,
                        Some(&selected),
                    )
                });
                let [(state, receipt)] = received.try_into().unwrap_or_else(|_| {
                    panic!("an open supplying path is not a complete tuple choice")
                });
                let [(PortId(2), first), (PortId(3), Some(last))] = trace.as_slice() else {
                    panic!("both ordered stores must be visited");
                };
                assert_eq!(first.is_some(), open_parent);
                let mut expected = vec![*last];
                if let Some(first) = first {
                    assert_ne!(first, last);
                    expected.push(*first);
                }
                expected.sort_unstable();
                for cell in cells {
                    let mut actual = fresh_objects(
                        &state,
                        cell,
                        before.value_cell(cell).to_vec(),
                        expected.len(),
                        flag,
                        false,
                    );
                    actual.sort_unstable();
                    assert_eq!(actual, expected);
                }
                for cell in [branch_cell, supplying_cell] {
                    assert_eq!(state.value_cell(cell), before.value_cell(cell));
                }
                assert_fresh_receipt(&receipt, super::Demand::default());
            }
        }
    });
}

#[test]
fn fresh_projected_pin_preserves_open_address_after_source_replacement() {
    use super::super::call_capture::{
        CallActuals, boundary_child, capture_typed_actuals, qualified_ordered_factor,
    };
    use super::super::operands::{CallArgumentTransfer, transfer_staged_definition};
    use crate::compiler_frontend::analysis::borrow_checker::engine::BorrowChecker;
    use crate::compiler_frontend::analysis::borrow_checker::transfer::{
        BlockTransferStats,
        call_semantics::{ArgEffect, resolve_call_semantics},
    };
    use crate::compiler_frontend::hir::hir_side_table::{CallOperandCallee, CallOperandStageKind};
    use crate::compiler_frontend::hir::statements::HirStatementKind;
    use crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture;

    let fixture = PreparedHirFixture::new(
        r#"Box = (tag I32)
Holder = (f Box)
TwoHolders = (left Holder, right Holder)
Outer = (child TwoHolders)
Pair = (branch Outer)
replace_twice {target ~TwoHolders, amount I32  -> I32:
    ~target.left.f = Box(1)
    ~target.right.f = Box(2)
    return 7
}
later {flag Bool  -> I32, Error!:
    if flag {
        return! Error("later")
    }
    return 1
}
probe {pair ~Pair, outer ~Outer, spare ~Outer, flag Bool  -> I32:
    value = replace_twice(~pair.branch.child, later(flag)) catch then 0
    return value
}
"#,
    );
    let module = &fixture.hir;
    let projection = fixture.type_projection();
    let mut checker = BorrowChecker::new(
        module,
        &module.type_environment,
        &fixture.packages,
        &fixture.paths,
        &fixture.strings,
    )
    .with_type_projection(&projection);
    checker.build_public_call_summaries().unwrap();
    let probe = module
        .functions
        .iter()
        .find(|function| function.params.len() == 4)
        .unwrap();
    let reachable = checker.collect_reachable_blocks(probe).unwrap();
    let layout = checker.build_function_layout(probe, &reachable).unwrap();
    let context = checker.transfer_context(probe.id);
    let schedule = module.side_table.call_operands();
    let (block, target, value, stage) = module
        .blocks
        .iter()
        .find_map(|block| {
            block.statements.iter().find_map(|statement| {
                let stage = schedule.at_stage(statement.id)?;
                if stage.kind == CallOperandStageKind::ProjectedPin
                    && let HirStatementKind::Write { target, value } = &statement.kind
                {
                    Some((block.id, target, *value, *stage))
                } else {
                    None
                }
            })
        })
        .expect("the mutable source is pinned before the fallible operand");
    let site = schedule.site(stage.key.site).unwrap();
    let CallOperandCallee::Callable(callee) = &site.callee else {
        panic!("user call")
    };
    let call = resolve_call_semantics(&context, callee, site.arity as usize).unwrap();
    let facts = call.user_summary().unwrap().return_alias.facts().unwrap();
    assert!(qualified_ordered_factor(&facts.success, None).is_some());
    let pair_ty = module
        .blocks
        .iter()
        .flat_map(|block| &block.locals)
        .find(|local| local.id == probe.params[0])
        .unwrap()
        .ty;
    let (branch, outer_ty) = boundary_child(&context, pair_ty, CallField::Field(0)).unwrap();
    let (child, _) = boundary_child(&context, outer_ty, CallField::Field(0)).unwrap();
    let view = super::OperationView::from_layout(&layout);
    let ports = [fresh_named_value(&[])];

    for open in [false, true] {
        let mut state = BorrowState::new_uninitialized(layout.local_count());
        let [pair, outer, spare] = std::array::from_fn(|at| {
            let local = layout.index_of(probe.params[at]).unwrap();
            state.initialize_parameter(local);
            state.local_alloc_ids(local).0[0]
        });
        if open {
            seed_unknown_allocation(&mut state, CellId::Projected(pair, branch), &[outer]);
        } else {
            state.record_constructed_value(pair, branch, &CapturedValue::fresh(outer), true);
        }
        let mut stats = BlockTransferStats::default();
        let mut input = super::CallTransferContext::new(
            &context, view, &mut state, block, 17, None, &mut stats, None,
        );
        let supplying = CellId::Projected(outer, child);
        let assert_address = |entry: &EntryCapture| {
            let address = entry.address.as_ref().unwrap();
            assert_eq!(address.cells(), &[supplying]);
            assert_eq!(address.definite(), (!open).then_some(supplying));
            assert_eq!(
                entry.allocation_coverage,
                Some(if open {
                    Coverage::Partial
                } else {
                    Coverage::Complete
                }),
            );
        };
        let raw_args = [CallArgumentTransfer {
            argument: value,
            effect: ArgEffect::MutableBorrow,
        }];
        let raw = capture_typed_actuals(
            &mut input,
            &mut CallActuals::new(&raw_args),
            &ports,
            || qualified_ordered_factor(&facts.success, None),
            None,
            false,
        )
        .unwrap();
        assert_address(&raw[0]);

        transfer_staged_definition(&mut input, stage, target, value).unwrap();
        input
            .state
            .record_constructed_value(pair, branch, &CapturedValue::fresh(spare), true);
        let args = [CallArgumentTransfer {
            argument: stage.presentation,
            effect: ArgEffect::MutableBorrow,
        }];
        let mut actuals = CallActuals::new(&args);
        let held = input.state.held_call_operand(stage.key).unwrap();
        actuals.install_presentation(&input, 0, held).unwrap();
        let pinned = capture_typed_actuals(
            &mut input,
            &mut actuals,
            &ports,
            || qualified_ordered_factor(&facts.success, None),
            Some(stage.key.site),
            false,
        )
        .unwrap();
        assert_address(&pinned[0]);
    }
}

fn trace_fresh_stores<T>(run: impl FnOnce() -> T) -> (T, Vec<(typed::PortId, Option<AllocId>)>) {
    use crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::ORDERED_FRESH_TRACE;

    ORDERED_FRESH_TRACE.with(|trace| assert!(trace.replace(Some(Vec::new())).is_none()));
    let result = run();
    let occurrences = ORDERED_FRESH_TRACE.with(|trace| trace.take().unwrap());
    (result, occurrences)
}
