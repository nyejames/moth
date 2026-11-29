use super::super::CallTransferContext;
use super::super::call_capture::EntryCapture;
use super::super::call_sparse::visit_sparse_tuples;
use super::super::operand_index::StatementAccessTracker;
use super::super::operands::CallArgumentTransfer;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::{
    AllocId, CellId, FieldKey, WrapperId,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::places::AddressSet;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::publication::Replacement;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::transfer_tests::{
    parameter_allocations, publish_projected_fixture,
};
use crate::compiler_frontend::analysis::borrow_checker::state::store::TypedStore;
use crate::compiler_frontend::analysis::borrow_checker::state::{
    BorrowState, CapturedValue, Coverage, SmallSet, StoredValue,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_match::{
    ExplicitMatchInput, MatchInput, match_typed_lane,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::{
    CapturedEdit, CapturedPost,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::call_semantics::ArgEffect;
use crate::compiler_frontend::analysis::borrow_checker::transfer::facts::ValueFactBuffer;
use crate::compiler_frontend::analysis::borrow_checker::transfer::{
    BlockTransferStats, OperationView, ValidationSink,
};
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::hir::expressions::HirExpressionKind;
use crate::compiler_frontend::hir::ids::HirValueId;
use crate::compiler_frontend::public_call_summary::typed::TypedCallAllocationFacts;
use crate::compiler_frontend::public_call_summary::typed::lane::{Lane, Product};
use crate::compiler_frontend::public_call_summary::{CallField, typed};

pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn typed_test_lane(
    posts: Vec<typed::Post>,
) -> typed::lane::Lane {
    typed::lane::Lane::Returning(typed_test_product(posts))
}

pub(in crate::compiler_frontend::analysis::borrow_checker::transfer::access) fn typed_test_product(
    alternatives: Vec<typed::Post>,
) -> typed::lane::Product {
    typed::lane::Product::new(vec![typed::lane::Component {
        support: typed::SupportId(0),
        alternatives,
    }])
    .unwrap()
}

pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn typed_test_allocation(
    id: AllocId,
    coverage: Coverage,
) -> EntryCapture {
    EntryCapture {
        ty: Some(TypeId(0)),
        value: CapturedValue::new(vec![StoredValue { id, writable: true }], Vec::new()),
        allocation_coverage: Some(coverage),
        writable: Some(true),
        ..Default::default()
    }
}

pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn typed_test_value(
    source: typed::ValueSource,
) -> typed::ValueRef {
    typed::ValueRef {
        source,
        access: typed::PathAccess {
            restriction: None,
            derived_from: None,
        },
        dependencies: Vec::new(),
    }
}

pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn typed_test_input<'a>(
    state: &'a BorrowState,
    entries: &'a [EntryCapture],
) -> ExplicitMatchInput<'a> {
    ExplicitMatchInput {
        state,
        entries,
        retained: &[],
        uncertainty: &[],
    }
}

pub(in crate::compiler_frontend::analysis::borrow_checker::transfer) fn typed_test_post(
    input: &impl MatchInput,
    lane: &typed::lane::Lane,
) -> CapturedPost {
    match_typed_lane(input, lane)
        .unwrap()
        .pop()
        .unwrap()
        .components
        .pop()
        .unwrap()
        .alternatives
        .pop()
        .unwrap()
}

pub(in crate::compiler_frontend::analysis::borrow_checker::transfer::access) fn typed_test_field_store(
    holder: u32,
    field: u32,
    source: u32,
) -> typed::Post {
    use typed::{CellPort, CellPost, ObjectRef, PortId, ValueSource};

    typed::Post {
        cells: vec![(
            CellPort::Edge(ObjectRef::Entry(PortId(holder)), CallField::Field(field)),
            CellPost::Replace(vec![Some(typed_test_value(ValueSource::Allocation(
                ObjectRef::Entry(PortId(source)),
            )))]),
        )],
        ..Default::default()
    }
}

pub(in crate::compiler_frontend::analysis::borrow_checker::transfer::access) fn typed_test_captured_store(
    post: &CapturedPost,
) -> (&TypedStore, CellId) {
    let [CapturedEdit::Cell(store)] = post.edits.as_slice() else {
        panic!("expected one captured cell store, got {post:?}");
    };
    let [cell] = store.captured_address().unwrap().cells() else {
        panic!("expected one conditioned store destination, got {store:?}");
    };
    (store, *cell)
}

#[test]
fn typed_matcher_selects_equal_distinct_or_partial_predecessor_observations() {
    use typed::{
        CellPort, CellPost, ObjectRef, Permission, PortId, ScalarSource, ValueSource,
        guard::{Guard, IdentityKind, Predicate},
    };
    let (state, [first, second]) = parameter_allocations::<2>();
    let equality = Predicate::Equal(IdentityKind::Allocation, PortId(0), PortId(1));
    let replace = |port| {
        (
            CellPort::Edge(ObjectRef::Entry(PortId(port)), CallField::Field(0)),
            CellPost::Replace(vec![Some(typed_test_value(ValueSource::Scalar(
                ScalarSource::Independent,
            )))]),
        )
    };
    let mut read_only = typed_test_value(ValueSource::Allocation(ObjectRef::Entry(PortId(1))));
    read_only.access.restriction = Some(Permission::ReadOnly);
    let product = |equal| {
        typed_test_product(vec![typed::Post {
            cells: if equal {
                vec![replace(1)]
            } else {
                vec![replace(0), replace(1)]
            },
            results: vec![(
                0,
                if equal {
                    read_only.clone()
                } else {
                    typed_test_value(ValueSource::Allocation(ObjectRef::Entry(PortId(1))))
                },
            )],
            ..Default::default()
        }])
    };
    let lane =
        typed::lane::Lane::guarded(Guard::new(vec![(equality, true)]).unwrap(), product(true))
            .union(&typed::lane::Lane::guarded(
                Guard::new(vec![(equality, false)]).unwrap(),
                product(false),
            ));
    let select = |second, coverage| {
        match_typed_lane(
            &typed_test_input(
                &state,
                &[
                    typed_test_allocation(first, Coverage::Complete),
                    typed_test_allocation(second, coverage),
                ],
            ),
            &lane,
        )
        .unwrap()
    };
    let equal = select(first, Coverage::Complete);
    let distinct = select(second, Coverage::Complete);
    let partial = select(second, Coverage::Partial);
    assert_eq!(equal.len(), 1);
    let equal = &equal[0].components[0].alternatives[0];
    assert_eq!(equal.edits.len(), 1);
    assert!(equal.results[0].value.readonly());
    assert_eq!(distinct.len(), 1);
    let distinct = &distinct[0].components[0].alternatives[0];
    assert_eq!(distinct.edits.len(), 2);
    assert!(!distinct.results[0].value.readonly());
    assert_eq!(partial.len(), 2);

    // An unguarded pair can resolve to the same actual as well. It must weaken
    // rather than reject the substituted storage geometry.
    let colliding = typed_test_post(
        &typed_test_input(
            &state,
            &[
                typed_test_allocation(first, Coverage::Complete),
                typed_test_allocation(first, Coverage::Complete),
            ],
        ),
        &typed::lane::Lane::Returning(product(false)),
    );
    assert_eq!(colliding.edits.len(), 2);
}

#[test]
fn substituted_wrapper_collision_weakens_both_supports() {
    use typed::{BindingPost, ObjectRef, PortId};

    let (state, _) = parameter_allocations::<2>();
    let lane = typed::lane::Lane::Returning(
        typed::lane::Product::new(
            (0..2)
                .map(|port| typed::lane::Component {
                    support: typed::SupportId(port),
                    alternatives: vec![typed::Post {
                        bindings: vec![(ObjectRef::Entry(PortId(port)), BindingPost::OwnSlot)],
                        ..Default::default()
                    }],
                })
                .collect(),
        )
        .unwrap(),
    );

    for same in [false, true] {
        let entries = [0, usize::from(!same)].map(|local| EntryCapture {
            wrappers: SmallSet::One(WrapperId::current(local)),
            wrapper_coverage: Some(Coverage::Complete),
            ..Default::default()
        });
        let matched = match_typed_lane(&typed_test_input(&state, &entries), &lane).unwrap();
        let replacement = if same {
            Replacement::May
        } else {
            Replacement::Must
        };
        let [stratum] = matched.as_slice() else {
            panic!("expected one matched stratum");
        };
        let [first, second] = &*stratum.components else {
            panic!("expected both supports to match");
        };
        for component in [first, second] {
            assert_eq!(component.alternatives[0].bindings[0].replace, replacement);
        }
    }
}

#[test]
fn typed_matcher_rejects_infeasible_triangle_and_captures_its_feasible_edits() {
    use typed::{
        CellPort, CellPost, ObjectRef, PortId,
        guard::{Guard, IdentityKind, Predicate},
    };
    let (state, [left, right]) = parameter_allocations::<2>();
    let equality = |a, b| Predicate::Equal(IdentityKind::Allocation, PortId(a), PortId(b));
    let product = |field| {
        typed_test_product(vec![typed::Post {
            cells: vec![(
                CellPort::Edge(ObjectRef::Entry(PortId(0)), CallField::Field(field)),
                CellPost::Replace(vec![None]),
            )],
            ..Default::default()
        }])
    };
    let infeasible = Guard::new(vec![(equality(0, 1), true), (equality(0, 2), true)]).unwrap();
    let feasible = Guard::new(vec![(equality(0, 1), true), (equality(0, 2), false)]).unwrap();
    let lane = typed::lane::Lane::guarded(infeasible, product(1))
        .union(&typed::lane::Lane::guarded(feasible, product(0)));
    let mut a = typed_test_allocation(left, Coverage::Complete);
    a.value = CapturedValue::new(
        vec![
            StoredValue {
                id: left,
                writable: true,
            },
            StoredValue {
                id: right,
                writable: true,
            },
        ],
        Vec::new(),
    );
    let rows = match_typed_lane(
        &typed_test_input(
            &state,
            &[
                a,
                typed_test_allocation(left, Coverage::Complete),
                typed_test_allocation(right, Coverage::Complete),
            ],
        ),
        &lane,
    )
    .unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].guard.iter().any(|(predicate, truth)| {
        matches!(predicate, Predicate::Equal(IdentityKind::Allocation, _, _)) && !truth
    }));
    let [CapturedEdit::Cell(write)] = rows[0].components[0].alternatives[0].edits.as_slice() else {
        panic!("the selected presentation must capture a single edit");
    };
    assert_eq!(
        write.captured_address().unwrap().cells(),
        [CellId::Projected(left, FieldKey::Field(0))]
    );
}

#[test]
fn substituted_guard_factors_share_partial_actuals_for_reach_and_permissions() {
    use super::visit_permission_presentations;
    use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
    use typed::{
        PermissionRequirement, PermissionTarget, PortId,
        guard::{Guard, IdentityKind, Predicate},
        lane::{Lane, Product},
    };

    let (state, _) = parameter_allocations::<6>();
    let equal = |a, b| Predicate::Equal(IdentityKind::Allocation, PortId(a), PortId(b));
    let positive = |other| {
        Lane::guarded(
            Guard::new([(equal(0, other), true)]).unwrap(),
            Product::default(),
        )
    };
    let either = positive(1).union(&positive(2));
    let neither = Guard::new([(equal(3, 4), false), (equal(3, 5), false)]).unwrap();
    let lane = Lane::compose_supports(vec![
        either.clone(),
        Lane::guarded(neither.clone(), Product::default()),
    ]);
    let requirement = PermissionRequirement {
        target: PermissionTarget::Referent(PortId(3)),
        guard: neither,
        prefix: Some(either),
    };
    let basis = [equal(0, 1), equal(0, 2), equal(3, 4), equal(3, 5)];
    for (locals, returns) in [([0, 1, 2, 0, 1, 2], false), ([0, 1, 2, 3, 4, 5], true)] {
        let entries = locals.map(|local| EntryCapture {
            ty: Some(TypeId(0)),
            address: Some(
                AddressSet::from_cells(
                    [CellId::Slot(WrapperId::current(local))],
                    Coverage::Complete,
                )
                .with_singleton_proof(),
            ),
            allocation_coverage: Some(Coverage::Partial),
            ..Default::default()
        });
        let input = typed_test_input(&state, &entries);
        assert_eq!(
            !match_typed_lane(&input, &lane).unwrap().is_empty(),
            returns
        );
        let mut sparse_returns = false;
        visit_sparse_tuples(&input, &lane, &basis, None, |_, _| {
            sparse_returns = true;
            Ok(())
        })
        .unwrap();
        assert_eq!(sparse_returns, returns);
        let mut requires_write = false;
        visit_permission_presentations(&input, &requirement, |_| {
            requires_write = true;
            Ok::<_, InfrastructureFailure>(())
        })
        .unwrap();
        assert_eq!(requires_write, returns);
    }
}

#[test]
fn one_named_cell_has_one_partial_payload_in_every_call_lane() {
    use typed::{
        PortId,
        guard::{Guard, IdentityKind, Predicate},
    };

    let (state, [holder, other, known, unresolved]) = parameter_allocations::<4>();
    let partial = |holder| EntryCapture {
        address: Some(
            AddressSet::from_cells(
                [CellId::Projected(holder, FieldKey::Field(0))],
                Coverage::Complete,
            )
            .with_singleton_proof(),
        ),
        ..typed_test_allocation(known, Coverage::Partial)
    };
    let equal = |port| Predicate::Equal(IdentityKind::Allocation, PortId(port), PortId(2));
    // Canonicalising an all-equal guard can name the two partial ports directly.
    let basis = [
        Predicate::Equal(IdentityKind::Allocation, PortId(0), PortId(1)),
        equal(0),
        equal(1),
    ];
    for (second_holder, truth, expected) in [
        (holder, true, true),
        (holder, false, false),
        (other, false, true),
    ] {
        let entries = [
            partial(holder),
            partial(second_holder),
            typed_test_allocation(unresolved, Coverage::Complete),
        ];
        let input = typed_test_input(&state, &entries);
        let lane = Lane::guarded(
            Guard::new([(equal(0), true), (equal(1), truth)]).unwrap(),
            Product::default(),
        );
        assert_eq!(
            !match_typed_lane(&input, &lane).unwrap().is_empty(),
            expected
        );
        let mut returned = false;
        visit_sparse_tuples(&input, &lane, &basis, None, |_, _| {
            returned = true;
            Ok(())
        })
        .unwrap();
        assert_eq!(returned, expected);
    }
}

#[test]
fn collapsed_elements_do_not_prove_a_guarded_cell_equality() {
    use typed::{
        PortId, ScalarSource, ValueSource,
        guard::{Guard, IdentityKind, Predicate},
    };
    let (state, [holder]) = parameter_allocations::<1>();
    let cell = CellId::Projected(holder, FieldKey::Elem);
    let port = EntryCapture {
        address: Some(AddressSet::from_cells([cell], Coverage::Complete)),
        ..Default::default()
    };
    let equal = Predicate::Equal(IdentityKind::Cell, PortId(0), PortId(1));
    let product = |slot| {
        typed_test_product(vec![typed::Post {
            results: vec![(
                slot,
                typed_test_value(ValueSource::Scalar(ScalarSource::Independent)),
            )],
            ..Default::default()
        }])
    };
    let lane =
        typed::lane::Lane::guarded(Guard::new(vec![(equal, false)]).unwrap(), product(0)).union(
            &typed::lane::Lane::guarded(Guard::new(vec![(equal, true)]).unwrap(), product(1)),
        );
    let rows = match_typed_lane(&typed_test_input(&state, &[port.clone(), port]), &lane).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().any(|row| row.guard.contains(&(equal, false))));
    assert!(rows.iter().any(|row| row.guard.contains(&(equal, true))));
}

#[test]
fn typed_matcher_weakens_exact_and_partial_write_collisions_in_both_orders() {
    use typed::{CellPort, CellPost, PortId};
    let (state, [left, right]) = parameter_allocations::<2>();
    let target = |holder| CellId::Projected(holder, FieldKey::Field(0));
    let exact = EntryCapture {
        address: Some(
            AddressSet::from_cells([target(left)], Coverage::Complete).with_singleton_proof(),
        ),
        ..Default::default()
    };
    let partial = EntryCapture {
        address: Some(AddressSet::from_cells(
            [target(left), target(right)],
            Coverage::Partial,
        )),
        ..Default::default()
    };
    let lane = typed_test_lane(vec![typed::Post {
        cells: (0..2)
            .map(|port| {
                (
                    CellPort::Terminal(PortId(port)),
                    CellPost::Replace(vec![None]),
                )
            })
            .collect(),
        ..Default::default()
    }]);
    for entries in [
        [exact.clone(), exact.clone()],
        [exact.clone(), partial.clone()],
        [partial, exact],
    ] {
        let mut replay = state.clone();
        publish_projected_fixture(
            &mut replay,
            left,
            FieldKey::Field(0),
            &[StoredValue {
                id: right,
                writable: true,
            }],
        );
        let row = typed_test_post(&typed_test_input(&replay, &entries), &lane);
        assert_eq!(row.edits.len(), 2);
        for edit in row.edits {
            let CapturedEdit::Cell(store) = edit else {
                panic!("expected a cell write")
            };
            assert!(replay.publish_store(&store).definite_old.is_empty());
        }
        assert!(
            replay
                .resolve_alloc_path(0, &[true; 2], [FieldKey::Field(0)])
                .ids
                .contains(&right)
        );
    }
}

#[test]
fn distinct_guard_preserves_both_permutations_of_a_two_cell_swap() {
    use typed::{
        CellPort, CellPost, ObjectRef, PortId, ValueSource,
        guard::{Guard, IdentityKind, Predicate},
    };
    let (mut entry, [x, y]) = parameter_allocations::<2>();
    let key = FieldKey::Field(0);
    for holder in [x, y] {
        publish_projected_fixture(
            &mut entry,
            holder,
            key,
            &[StoredValue {
                id: holder,
                writable: true,
            }],
        );
    }
    let either = EntryCapture {
        value: CapturedValue::new(
            [x, y].map(|id| StoredValue { id, writable: true }).to_vec(),
            Vec::new(),
        ),
        ..typed_test_allocation(x, Coverage::Complete)
    };
    let distinct = Predicate::Equal(IdentityKind::Allocation, PortId(0), PortId(1));
    let object = |port| ObjectRef::Entry(PortId(port));
    let value = |port| typed_test_value(ValueSource::Allocation(object(port)));
    let post = typed::Post {
        cells: [0, 1]
            .map(|port| {
                (
                    CellPort::Edge(object(port), CallField::Field(0)),
                    CellPost::Replace(vec![Some(value(1 - port))]),
                )
            })
            .to_vec(),
        results: vec![(0, value(0)), (1, value(1))],
        ..Default::default()
    };
    let lane = typed::lane::Lane::guarded(
        Guard::new(vec![(distinct, false)]).unwrap(),
        typed_test_product(vec![post]),
    );
    let entries = [either.clone(), either];
    let strata = match_typed_lane(&typed_test_input(&entry, &entries), &lane).unwrap();
    assert_eq!(strata.len(), 1);
    let mut placements = Vec::new();
    for row in strata[0].components[0].alternatives.iter() {
        let mut replay = entry.clone();
        assert_eq!(row.edits.len(), 2);
        for edit in &row.edits {
            let CapturedEdit::Cell(store) = edit else {
                panic!("expected a cell write")
            };
            replay.publish_store(store);
        }
        assert_eq!(replay.resolve_alloc_path(0, &[true; 2], [key]).ids, [y]);
        assert_eq!(replay.resolve_alloc_path(1, &[true; 2], [key]).ids, [x]);
        placements.push([0, 1].map(|slot| {
            let result = row
                .results
                .iter()
                .find(|result| result.slot == slot)
                .unwrap();
            let [value] = result.value.values.as_slice() else {
                panic!("one selected source")
            };
            value.id
        }));
    }
    placements.sort_unstable();
    let mut expected = [[x, y], [y, x]];
    expected.sort_unstable();
    assert_eq!(placements, expected);
}

#[test]
fn typed_matcher_weakens_may_sharing_writes_across_supports() {
    use typed::{CellPort, CellPost, ObjectRef, PortId};
    let (mut state, [root]) = parameter_allocations::<1>();
    let view = state.call_view_id(3, false, 1);
    state.relate_views(root, view, true);
    assert!(state.alloc_paths_may_share(&[root], &[], &[view], &[]));
    let lane = typed::lane::Lane::Returning(
        typed::lane::Product::new(
            (0..2)
                .map(|port| typed::lane::Component {
                    support: typed::SupportId(port),
                    alternatives: vec![typed::Post {
                        cells: vec![(
                            CellPort::Edge(ObjectRef::Entry(PortId(port)), CallField::Field(0)),
                            CellPost::Replace(vec![None]),
                        )],
                        ..Default::default()
                    }],
                })
                .collect(),
        )
        .unwrap(),
    );
    let strata = match_typed_lane(
        &typed_test_input(
            &state,
            &[
                typed_test_allocation(root, Coverage::Complete),
                typed_test_allocation(view, Coverage::Complete),
            ],
        ),
        &lane,
    )
    .unwrap();
    assert_eq!(strata[0].components.len(), 2);
}

#[test]
fn typed_link_keeps_partial_wrapper_coverage_and_canonical_occurrence() {
    use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::bindings::Origin;
    use crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::BindingEdit;
    use typed::{BindingPost, Derivation, ObjectRef, PathAccess, PortId, RetainedRoute};
    let (state, [_]) = parameter_allocations::<1>();
    let target = WrapperId::current(0);
    let source = WrapperId::current(1);
    let origin = Origin {
        wrapper: source,
        owner: Some(target),
        isolated: true,
    };
    let entries = [
        EntryCapture {
            wrappers: SmallSet::One(target),
            wrapper_coverage: Some(Coverage::Complete),
            ..Default::default()
        },
        EntryCapture {
            wrappers: SmallSet::One(source),
            wrapper_coverage: Some(Coverage::Partial),
            origin: Some(origin),
            writable: Some(true),
            ..Default::default()
        },
    ];
    let lane = typed_test_lane(vec![typed::Post {
        bindings: vec![(
            ObjectRef::Entry(PortId(0)),
            BindingPost::Link(
                ObjectRef::Entry(PortId(1)),
                RetainedRoute {
                    access: PathAccess {
                        restriction: None,
                        derived_from: Some(Derivation::Entry(PortId(1))),
                    },
                    dependencies: Vec::new(),
                },
            ),
        )],
        ..Default::default()
    }]);
    let row = typed_test_post(&typed_test_input(&state, &entries), &lane);
    assert!(matches!(
        &row.bindings[0].update,
        BindingEdit::Link { coverage: Coverage::Partial, origin: Some(actual), .. } if *actual == origin
    ));
}

#[test]
fn absorbed_permission_guard_does_not_restrict_a_writable_heap_copy() {
    use crate::compiler_frontend::analysis::borrow_checker::engine::BorrowChecker;
    use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::InvalidMutableAccessView;
    use crate::compiler_frontend::public_call_summary::{
        CallField, PublicCallParameterAccess,
        typed::{
            EntryPort, PermissionRequirement, PermissionTarget, PortId,
            guard::{Guard, Predicate},
        },
    };
    use crate::compiler_frontend::tests::borrow_fixture_support::assert_borrow_error_view;
    use crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture;

    let fixture = PreparedHirFixture::new(
        "Pair = |flags {Bool}|\nprobe |item ~Pair| -> Pair:\n    return copy item\n;",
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
    let probe = module
        .functions
        .iter()
        .find(|function| function.params.len() == 1)
        .unwrap();
    let (argument, source) = (0..module.expressions.expression_count())
        .find_map(|index| {
            let id = HirValueId(index as u32);
            match &module.expressions.expression(id).kind {
                HirExpressionKind::Copy(place) => Some((id, place.root)),
                _ => None,
            }
        })
        .expect("the actual is a heap copy without a caller cell");
    let args = [CallArgumentTransfer {
        argument,
        effect: ArgEffect::MutableBorrow,
    }];
    let reachable = checker.collect_reachable_blocks(probe).unwrap();
    let layout = checker.build_function_layout(probe, &reachable).unwrap();
    let source = layout.index_of(source).unwrap();
    let context = checker.transfer_context(probe.id);
    let mut state = BorrowState::new_uninitialized(layout.local_count());
    state.initialize_parameter(source);
    let holder = state.local_alloc_ids(source).0[0];
    let field = CallField::Field(0);
    let (key, _) = crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_capture::boundary_child(
        &context,
        module.expressions.expression(argument).ty,
        field,
    )
    .unwrap();
    let child = state.site_id(argument.0, probe.entry, &layout.block_successors);
    state.record_constructed_value(
        holder,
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
    let [wrapper, value, projected] = [PortId(0), PortId(1), PortId(2)];
    let writable = Predicate::Writable(value);
    let derived = Predicate::DerivedFrom(value, wrapper);
    let guard = |predicate, truth| Guard::new([(predicate, truth)]).unwrap();
    let lane = |predicate, truth| Lane::guarded(guard(predicate, truth), Product::default());
    let mut facts = TypedCallAllocationFacts {
        ports: vec![
            EntryPort::Wrapper(0),
            EntryPort::Value {
                parameter: 0,
                path: Box::new([]),
            },
            EntryPort::Value {
                parameter: 0,
                path: Box::new([field]),
            },
        ],
        success: Lane::Returning(Product::default()),
        permissions: vec![PermissionRequirement {
            target: PermissionTarget::Referent(projected),
            guard: guard(derived, true),
            prefix: Some(lane(writable, true).union(&lane(derived, true))),
        }],
        ..Default::default()
    };
    facts
        .validate(&facts.shape(&[PublicCallParameterAccess::Mutable], Some(0), false))
        .unwrap();
    let mut tracker = StatementAccessTracker::new(layout.local_count());
    let mut value_facts = ValueFactBuffer::new(layout.local_count());
    let mut stats = BlockTransferStats::default();
    let mut input = CallTransferContext::new(
        &context,
        OperationView::from_layout(&layout),
        &mut state,
        probe.entry,
        1,
        None,
        &mut stats,
        Some(ValidationSink {
            layout: &layout,
            tracker: &mut tracker,
            value_facts: &mut value_facts,
        }),
    );
    let entries = crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_capture::capture_typed_actuals(
        &mut input,
        &mut crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_capture::CallActuals::new(&args),
        &facts.ports,
        None,
        true,
    )
    .unwrap();
    assert_eq!(entries[value.0 as usize].writable, None);
    assert_eq!(entries[projected.0 as usize].value.values.len(), 1);
    assert!(entries[projected.0 as usize].value.values[0].writable);

    crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_match::account_permissions(&mut input, &facts, &entries, &args, None)
        .expect("(writable OR derived) AND derived only tests derivation");

    facts.permissions[0].prefix = Some(lane(writable, false));
    let error = crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_match::account_permissions(&mut input, &facts, &entries, &args, None)
        .expect_err("a surviving negative writable guard restricts the projected referent");
    assert_borrow_error_view::<InvalidMutableAccessView>(error);
}
