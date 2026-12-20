use super::super::CallTransferContext;
use super::super::call_capture::EntryCapture;
use super::super::call_sparse::visit_sparse_tuples;
use super::super::operand_index::StatementAccessTracker;
use super::super::operands::CallArgumentTransfer;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::{
    AllocId, CellId, FieldKey, WrapperId,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::places::AddressSet;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::publication::PublicationCarriers;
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
    use super::{ReplayEntry, ReplayReach, visit_permission_presentations};
    use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
    use typed::{
        PermissionRequirement, PermissionTarget, PortId,
        guard::{Guard, IdentityKind, Predicate, ProjectionCongruence},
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
        visit_sparse_tuples::<()>(&input, &lane, &basis, None, (), |_, _, _| {
            sparse_returns = true;
            Ok(())
        })
        .unwrap();
        assert_eq!(sparse_returns, returns);
        let mut requires_write = false;
        visit_permission_presentations(&input, &requirement, None, |_, _| {
            requires_write = true;
            Ok::<_, InfrastructureFailure>(())
        })
        .unwrap();
        assert_eq!(requires_write, returns);

        let congruence = ProjectionCongruence::empty();
        let facts = congruence.close(&[]).unwrap();
        let replay = ReplayEntry::for_test(&facts, congruence, &[]);
        let mut captured = false;
        visit_permission_presentations(&input, &requirement, Some(&replay), |_, reach| {
            captured = true;
            assert_eq!(reach, ReplayReach::Unknown);
            assert_eq!(reach.permission_prefix(&[], congruence, None), Err(()));
            Ok::<_, InfrastructureFailure>(())
        })
        .unwrap();
        assert_eq!(captured, returns);
    }
}

#[test]
fn executed_matcher_permission_waits_for_the_complete_incoming_prerequisite() {
    use super::super::super::{PermissionEntries, ReplayEntry, ReplayReach, record_sparse_events};
    use super::{CallerMatch, PermissionRecording, visit_permission_restrictions};
    use crate::compiler_frontend::analysis::borrow_checker::engine::BorrowChecker;
    use crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture;
    use typed::{
        EntryPort, PermissionRequirement, PermissionTarget, PortId,
        guard::{Guard, Predicate, ProjectionCongruence},
    };

    let fixture = PreparedHirFixture::new("probe {out ~I32 :\n    return\n}");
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
    let context = checker.transfer_context(probe.id);
    let state = BorrowState::new_uninitialized(2);
    let cells = [0, 1].map(|index| CellId::Slot(WrapperId::current(index)));
    let actuals = cells.map(|cell| EntryCapture {
        ty: Some(TypeId(0)),
        address: Some(AddressSet::from_cells([cell], Coverage::Complete).with_singleton_proof()),
        ..Default::default()
    });
    let ports = [EntryPort::Terminal(0), EntryPort::Terminal(1)];
    let congruence = ProjectionCongruence::new(&ports);
    let matched = CallerMatch {
        state: &state,
        context: &context,
        actuals: &actuals,
        retained: Default::default(),
        result_types: &[],
        local_mutable: &[true; 2],
        reach: None,
        congruence: &congruence,
    };
    let facts = congruence.close(&[]).unwrap();
    let mut replay = ReplayEntry::for_test(&facts, &congruence, &ports);
    replay.cells.insert(cells[0], Some(PortId(0)));
    let entries = PermissionEntries {
        cells: [(cells[0], SmallSet::One(PortId(0)))].into_iter().collect(),
        ..Default::default()
    };
    let [known, unknown] = [0, 1].map(|index| Predicate::Writable(PortId(index)));
    let p = Lane::guarded(Guard::new([(known, true)]).unwrap(), Product::default());
    let incoming = replay.extend(&ReplayReach::Unknown, ReplayReach::from_lane(p.clone()));
    assert_eq!(incoming, ReplayReach::unresolved(p.clone()));

    for local_unknown in [false, true] {
        let mut literals = vec![(known, false)];
        if local_unknown {
            literals.push((unknown, true));
        }
        let requirement = PermissionRequirement {
            target: PermissionTarget::Cell(PortId(0)),
            guard: Guard::new(literals).unwrap(),
            prefix: None,
        };
        let record = |incoming: &ReplayReach| {
            let mut direct = Default::default();
            let mut stats = BlockTransferStats::default();
            visit_permission_restrictions(
                &matched,
                &ports,
                &requirement,
                &mut None,
                &mut Some((&entries, &mut direct)),
                Some(&mut PermissionRecording {
                    replay: Some(&replay),
                    foreign: None,
                    conditioned: &mut stats.conditioned_permissions,
                    key_writes: None,
                }),
                |_, _, _| {},
            )
            .expect("the matcher cannot decide feasibility without incoming reach");
            assert_eq!(stats.conditioned_permissions.len(), 1);
            let mut permissions = Default::default();
            record_sparse_events(
                Some(&replay),
                incoming,
                direct,
                &mut stats,
                &mut permissions,
                false,
                |_, _| {},
            )?;
            Ok::<_, crate::compiler_frontend::analysis::borrow_checker::BorrowCheckError>(
                permissions,
            )
        };
        assert!(
            record(&incoming).unwrap().is_empty(),
            "unknown then p rules out !p"
        );
        assert!(
            record(&ReplayReach::from_lane(p.clone()))
                .unwrap()
                .is_empty(),
            "exact incoming p rules out a locally unresolved !p",
        );
        // An unresolvable incoming reach keeps the permission under its
        // upper bound instead of erroring: the prerequisite's necessary
        // lane becomes the recorded condition, broader than a resolved
        // presentation would narrow it but never dropping the requirement.
        assert_eq!(
            record(&ReplayReach::Unknown).unwrap().len(),
            1,
            "unresolved incoming keeps the permission under its upper bound",
        );
        assert_eq!(
            record(&ReplayReach::Any).unwrap().len(),
            1,
            "the local unknown keeps the permission under its upper bound",
        );
    }
}

#[test]
fn entry_permission_prefix_rejection_preserves_admission_order() {
    use super::{CallerMatch, ReadOnlyAccess, Restriction, scan_entry_permissions};
    use crate::compiler_frontend::analysis::borrow_checker::engine::BorrowChecker;
    use crate::compiler_frontend::public_call_summary::PublicCallParameterAccess;
    use crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture;
    use typed::{
        EntryPort, PermissionRequirement, PermissionTarget, PortId, TypedCallAllocationFacts,
        guard::{Guard, Predicate, ProjectionCongruence, Role},
        lane::{Lane, Product},
    };

    let fixture =
        PreparedHirFixture::new("probe {priya ~I32, rob ~I32, emmy ~I32 :\n    return\n}");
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
        .find(|function| function.params.len() == 3)
        .unwrap();
    let context = checker.transfer_context(probe.id);
    let state = BorrowState::new_uninitialized(3);
    let ports = [
        EntryPort::Wrapper(0),
        EntryPort::Terminal(0),
        EntryPort::Terminal(1),
        EntryPort::Terminal(2),
    ];
    let congruence = ProjectionCongruence::new(&ports);
    let mut actuals = [0, 0, 1, 2].map(|index| EntryCapture {
        ty: Some(TypeId(0)),
        address: Some(
            AddressSet::from_cells(
                [CellId::Slot(WrapperId::current(index))],
                Coverage::Complete,
            )
            .with_singleton_proof(),
        ),
        writable: Some(true),
        ..Default::default()
    });
    actuals[0].role = Some(Role::Slot);
    actuals[1].writable = None;
    actuals[3].address = None;

    let role = (Predicate::Role(PortId(0), Role::Slot), true);
    // The first opposing observation follows an unknown one.
    let unknown = (Predicate::Writable(PortId(1)), true);
    let writable = Predicate::Writable(PortId(2));
    let prerequisite = (Predicate::Writable(PortId(3)), true);
    let rejected = Guard::new([role, unknown, (writable, false)]).unwrap();
    let feasible = Guard::new([role, unknown, (writable, true)]).unwrap();
    let extended_rejection = Guard::new([role, unknown, (writable, false), prerequisite]).unwrap();
    let prerequisite = Lane::guarded(Guard::new([prerequisite]).unwrap(), Product::default());
    let cell = |index, guard, prefix| PermissionRequirement {
        target: PermissionTarget::Cell(PortId(index)),
        guard,
        prefix,
    };
    let contract = TypedCallAllocationFacts {
        ports: ports.to_vec(),
        permissions: vec![
            cell(1, rejected.clone(), None),
            cell(
                1,
                rejected.clone(),
                Some(Lane::Returning(Product::default())),
            ),
            cell(1, extended_rejection, None),
            cell(1, feasible.clone(), None),
            cell(2, rejected, None),
            cell(2, feasible.clone(), Some(prerequisite)),
            cell(3, feasible, None),
        ],
        ..Default::default()
    };
    contract
        .validate(&contract.shape(&[PublicCallParameterAccess::Mutable; 3], None, false))
        .unwrap();
    let requirements = &contract.permissions;

    let check = |actuals: &[EntryCapture], requirements: &[PermissionRequirement]| {
        let matched = CallerMatch {
            state: &state,
            context: &context,
            actuals,
            retained: Default::default(),
            result_types: &[],
            local_mutable: &[true; 3],
            reach: None,
            congruence: &congruence,
        };
        let skipped = scan_entry_permissions::<true>(&matched, &ports, requirements)
            .map_err(|error| format!("{error:?}"));
        let unskipped = scan_entry_permissions::<false>(&matched, &ports, requirements)
            .map_err(|error| format!("{error:?}"));
        assert_eq!(skipped, unskipped);
        skipped
    };

    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    {
        use crate::compiler_frontend::instrumentation::{
            FrontendCounter, capture_counters_for_test, frontend_counter_test_values,
            lock_counter_test, reset_frontend_counters,
        };
        let (_lock, _capture) = (lock_counter_test(), capture_counters_for_test());
        reset_frontend_counters();
        assert_eq!(check(&actuals, &requirements[..6]), Ok(true));
        assert_eq!(
            frontend_counter_test_values(&[
                FrontendCounter::BorrowEntryPermissionClausesScanned,
                FrontendCounter::BorrowEntryPermissionClausesSkipped,
            ]),
            [4, 2],
        );
        // This two-row scan pays for the unsuccessful successor probe.
        reset_frontend_counters();
        assert_eq!(check(&actuals, &requirements[4..6]), Ok(true));
        assert_eq!(
            frontend_counter_test_values(&[
                FrontendCounter::BorrowEntryPermissionClausesScanned,
                FrontendCounter::BorrowEntryPermissionClausesSkipped,
            ]),
            [2, 0],
        );
    }
    #[cfg(not(all(feature = "benchmark_counters", feature = "timers")))]
    assert_eq!(check(&actuals, &requirements[..6]), Ok(true));

    let error = check(&actuals, requirements).unwrap_err();
    assert!(
        error.contains("typed call capture is missing a required observation"),
        "{error}",
    );
    actuals[2].authority.cell = Some(Restriction {
        kind: ReadOnlyAccess::Inherited,
        source: Some(1),
    });
    assert_eq!(check(&actuals, requirements), Ok(false));
    actuals[3].writable = Some(false);
    assert_eq!(check(&actuals, requirements), Err(error));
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
        visit_sparse_tuples::<()>(&input, &lane, &basis, None, (), |_, _, _| {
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
fn family_guard_projection_requires_the_whole_entry_occurrence() {
    use super::{ReplayEntry, ReplayReach, observe_typed_guard, project_matched_path};
    use typed::{
        EntryPort, PortId,
        guard::{Guard, IdentityKind, Predicate, ProjectionCongruence},
    };

    let (mut state, [left, right, other]) = parameter_allocations::<3>();
    let cell = |holder| CellId::Projected(holder, FieldKey::Elem);
    let address = |holder, coverage| Some(AddressSet::from_cells([cell(holder)], coverage));
    let [first, second, third] =
        [left, right, other].map(|holder| state.alloc_child(holder, FieldKey::Elem));
    let [view_a, view_b, view_c] = [0, 1, 2].map(|index| state.entry_view_id(index));
    state.add_view_member(view_a, first);
    state.add_view_member(view_b, second);
    let members = [first, second].map(|id| StoredValue { id, writable: true });
    let entry = |holder| EntryCapture {
        address: address(holder, Coverage::Complete),
        value: CapturedValue::new(members.to_vec(), vec![view_a, view_b]),
        allocation_coverage: Some(Coverage::Complete),
        ..Default::default()
    };
    let caller_ports = [0, 1].map(|parameter| EntryPort::Value {
        parameter,
        path: Box::new([CallField::Elem]),
    });
    let entries = [(PortId(0), entry(left)), (PortId(1), entry(right))];
    let congruence = ProjectionCongruence::empty();
    let facts = congruence.close(&[]).unwrap();
    let mut replay = ReplayEntry::for_test(&facts, congruence, &caller_ports);
    replay.allocations.insert(first, Some(PortId(0)));
    replay.entry_values = &entries;
    replay
        .value_cells
        .extend([(cell(left), Some(0)), (cell(right), Some(1))]);
    let equal = Predicate::Equal(IdentityKind::Allocation, PortId(0), PortId(1));
    let project = |replay: &ReplayEntry<'_>, actual: EntryCapture| {
        let actuals = [actual, entry(right)];
        let input = typed_test_input(&state, &actuals);
        assert_eq!(observe_typed_guard(&input, equal).unwrap(), None);
        project_matched_path(&input, replay, [(equal, false)]).unwrap()
    };
    let projected = ReplayReach::Condition(Lane::guarded(
        Guard::new([(equal, false)]).unwrap(),
        Product::default(),
    ));
    for scope in [None, Some(PortId(0))] {
        let original = EntryCapture {
            scoped_entry_value: scope,
            ..entry(left)
        };
        assert_eq!(project(&replay, original.clone()), projected);
        for (mismatch, actual) in [
            (
                "address",
                EntryCapture {
                    address: address(other, Coverage::Complete),
                    ..original.clone()
                },
            ),
            (
                "partial address",
                EntryCapture {
                    address: address(left, Coverage::Partial),
                    ..original.clone()
                },
            ),
            (
                "multiple addresses",
                EntryCapture {
                    address: Some(AddressSet::from_cells(
                        [cell(left), cell(other)],
                        Coverage::Complete,
                    )),
                    ..original.clone()
                },
            ),
            (
                "members",
                EntryCapture {
                    value: CapturedValue::new(
                        vec![
                            members[0],
                            StoredValue {
                                id: third,
                                writable: true,
                            },
                        ],
                        vec![view_a, view_b],
                    ),
                    ..original.clone()
                },
            ),
            (
                "occurrence views",
                EntryCapture {
                    value: CapturedValue::new(members.to_vec(), vec![view_a, view_c]),
                    ..original.clone()
                },
            ),
            (
                "partial value",
                EntryCapture {
                    allocation_coverage: Some(Coverage::Partial),
                    ..original
                },
            ),
        ] {
            assert_eq!(
                project(&replay, actual),
                ReplayReach::Unknown,
                "{scope:?}: {mismatch}",
            );
        }
    }

    replay.value_cells.insert(cell(left), None);
    assert_eq!(project(&replay, entry(left)), ReplayReach::Unknown);
    assert_eq!(
        project(
            &replay,
            EntryCapture {
                scoped_entry_value: Some(PortId(0)),
                ..entry(left)
            },
        ),
        projected,
        "the unchanged named formal is not a choice between physical candidates"
    );
    assert_eq!(
        project(&replay, entry(right)),
        ReplayReach::Unknown,
        "substitution to the same family coordinate does not settle equality"
    );
    replay.views.insert(view_a, PortId(0));
    for views in [vec![], vec![view_a]] {
        assert_eq!(
            project(
                &replay,
                EntryCapture {
                    value: CapturedValue::new(vec![members[0]], views),
                    ..entry(left)
                },
            ),
            ReplayReach::Unknown,
            "neither a selected member nor its view proves the entry family"
        );
    }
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
        "Pair = (flags [Bool])\nprobe {item ~Pair  -> Pair:\n    return copy item\n}",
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
        || None,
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

#[test]
fn bounded_scalar_transport_uses_only_delivered_sources() {
    use super::capture_typed_value;
    use crate::compiler_frontend::analysis::borrow_checker::state::ValueKind;
    use typed::{PortId, ScalarSource, ScalarSourceBound, ValueSource};

    let (mut state, _) = parameter_allocations::<3>();
    let captures = [0, 1, 2].map(|local| {
        let address = AddressSet::from_cells(
            [CellId::Slot(WrapperId::current(local))],
            Coverage::Complete,
        );
        state.initialize_entry_scalar(&address, local as u32);
        EntryCapture {
            value: state.capture_jump_value(local, true, false).unwrap(),
            address: Some(address),
            ..Default::default()
        }
    });
    let [left, unrelated, right] = captures;
    let actuals = [right, left, unrelated];
    let input = typed_test_input(&state, &actuals);
    let delivered = typed_test_value(ValueSource::Scalar(ScalarSource::Unresolved(
        ScalarSourceBound::Values(vec![PortId(0), PortId(1)]),
    )));
    let selected = capture_typed_value(&input, &delivered).unwrap();
    let [value] = selected.value.alternatives.as_slice() else {
        panic!("one bounded scalar alternative")
    };
    assert_eq!(value.kind, ValueKind::Scalar);
    let sources: std::collections::BTreeSet<_> = value
        .deps
        .iter()
        .flat_map(|dep| dep.entries.as_slice())
        .map(|&id| state.entry_scalar_source(id).unwrap())
        .collect();
    assert_eq!(sources, [0, 2].into());
}

pub(in crate::compiler_frontend::analysis::borrow_checker::transfer::access) fn fresh_receiver_lane(
    authored: [typed::PortId; 2],
) -> Lane {
    use crate::compiler_frontend::canonical_type_identity::{
        CanonicalBuiltinType, CanonicalTypeIdentity,
    };
    use crate::compiler_frontend::hir::ids::FunctionId;
    use crate::compiler_frontend::semantic_identity::{
        OriginTypeCategory, OriginTypeId, StableModuleOriginIdentity, StablePackageIdentity,
    };
    use std::sync::Arc;
    use typed::lane::{
        OrderedDescriptor, OrderedFactor, OrderedFreshRecipe, OrderedOperation, OrderedProvider,
        OrderedStream,
    };
    use typed::{EntryPort, PortId};

    let recipe = Arc::new(OrderedFreshRecipe {
        allocation: CanonicalTypeIdentity::SourceNominal(OriginTypeId::new(
            StableModuleOriginIdentity::project_context(StablePackageIdentity::project_local(
                "fresh-receiver",
            )),
            "Box".into(),
            OriginTypeCategory::Custom,
        )),
        fields: Box::new([CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Bool)]),
    });
    Lane::Ordered(Arc::new(OrderedFactor {
        descriptor: Arc::new(OrderedDescriptor {
            provider: OrderedProvider::Local(FunctionId(0)),
            support_count: 1,
            ports: Box::new([
                EntryPort::Value {
                    parameter: 0,
                    path: Box::new([CallField::Field(0)]),
                },
                EntryPort::Value {
                    parameter: 0,
                    path: Box::new([CallField::Field(1)]),
                },
                EntryPort::Edge(PortId(0), CallField::Field(0)),
                EntryPort::Edge(PortId(1), CallField::Field(0)),
            ]),
            streams: Box::new([OrderedStream::Qualified {
                support: typed::SupportId(0),
                operations: Box::new(
                    authored.map(|port| OrderedOperation::Fresh(port, recipe.clone())),
                ),
                permissions: Box::new([]),
            }]),
            snapshot_cells: Box::new([]),
            result_supports: Box::new([]),
            helpers: Box::new([]),
        }),
        stream: 0,
    }))
}

fn fresh_receiver_branches(
    before: &BorrowState,
    entries: &[EntryCapture],
    lane: &Lane,
    sparse: bool,
    storage: super::OrderedFreshStorage,
) -> Vec<(BorrowState, PublicationCarriers)> {
    use super::super::call_sparse::visit_ordered_tuples;
    use crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::{
        CapturedLane, CapturedPosts,
    };
    use std::borrow::Cow;

    let input = typed_test_input(before, entries);
    if !sparse {
        let mut state = before.clone();
        let captured = super::match_ordered_lane(&input, lane, None, || storage).unwrap();
        let (_, receipt) = CapturedLane::apply_capture(
            Cow::Owned(captured),
            &mut state,
            &[true; 3],
            storage.order,
        )
        .unwrap();
        return vec![(state, receipt)];
    }
    let mut branches = Vec::new();
    visit_ordered_tuples::<()>(
        &input,
        lane,
        Some(&[]),
        None,
        (),
        || storage,
        |conditions, posts, ()| {
            let mut state = before.clone();
            for condition in conditions {
                condition.apply(&mut state);
            }
            let (_, receipt) = super::InlineVec::<CapturedPost>::apply_capture(
                Cow::Owned(posts),
                &mut state,
                &[true; 3],
                storage.order,
            )?;
            branches.push((state, receipt));
            Ok(())
        },
    )
    .unwrap();
    branches
}

fn fresh_receiver_entries(left: EntryCapture, right: EntryCapture) -> [EntryCapture; 4] {
    let destination = || EntryCapture {
        ty: Some(TypeId(1)),
        ..Default::default()
    };
    [left, right, destination(), destination()]
}

fn stored_objects(state: &BorrowState, holder: AllocId, key: FieldKey) -> Vec<AllocId> {
    use crate::compiler_frontend::analysis::borrow_checker::state::ValueKind;
    state
        .retained_family_values(holder, key)
        .filter_map(|(value, _)| match value.kind {
            ValueKind::Allocation(allocation) => Some(allocation.id),
            _ => None,
        })
        .collect()
}

pub(in crate::compiler_frontend::analysis::borrow_checker::transfer::access) fn seed_fresh_preimage(
    state: &mut BorrowState,
    address: AddressSet,
    id: AllocId,
    dependency: AllocId,
) {
    use crate::compiler_frontend::analysis::borrow_checker::state::{
        ReceiverDependency, ValueAlt, ValueKind,
    };
    let allocation = StoredValue { id, writable: true };
    state.publish_store(&TypedStore::replace_cells(
        address,
        CapturedValue {
            values: vec![allocation],
            views: Vec::new(),
            alternatives: vec![ValueAlt {
                kind: ValueKind::Allocation(allocation),
                deps: vec![ReceiverDependency {
                    entries: SmallSet::One(dependency),
                    coverage: Coverage::Complete,
                }],
            }],
        },
    ));
}

#[test]
fn fresh_opposed_port_order_survivor() {
    use crate::compiler_frontend::analysis::borrow_checker::state::{ValueAlt, ValueKind};
    use crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::ORDERED_FRESH_TRACE;
    use crate::compiler_frontend::public_call_summary::CallParameterPath;
    use typed::{ExportPort, ObjectRef, PortId};

    let (mut before, [left, right, old]) = parameter_allocations::<3>();
    let key = FieldKey::Field(0);
    for holder in [left, right] {
        seed_fresh_preimage(
            &mut before,
            AddressSet::from_cells([CellId::Projected(holder, key)], Coverage::Complete)
                .with_singleton_proof(),
            old,
            old,
        );
    }
    for sparse in [false, true] {
        for apart in [false, true] {
            for authored in [[PortId(3), PortId(2)], [PortId(2), PortId(3)]] {
                let entries = fresh_receiver_entries(
                    typed_test_allocation(left, Coverage::Complete),
                    typed_test_allocation(if apart { right } else { left }, Coverage::Complete),
                );
                ORDERED_FRESH_TRACE.with(|trace| *trace.borrow_mut() = Some(Vec::new()));
                let [(after, receipt)] = fresh_receiver_branches(
                    &before,
                    &entries,
                    &fresh_receiver_lane(authored),
                    sparse,
                    Default::default(),
                )
                .try_into()
                .unwrap_or_else(|_| panic!("singular actuals must select one tuple"));
                let trace = ORDERED_FRESH_TRACE.with(|trace| trace.borrow_mut().take().unwrap());
                assert_eq!(trace.iter().map(|row| row.0).collect::<Vec<_>>(), authored);
                assert_eq!(trace[0].1.is_some(), apart);
                let winner = trace[1].1.unwrap();
                let anchor = ObjectRef::Exact(ExportPort::Cell(CallParameterPath {
                    index: 0,
                    path: vec![CallField::Field(0), CallField::Field(0)],
                }));
                let left_id = after.call_storage_id(
                    0,
                    false,
                    after.call_export_coordinate(&anchor),
                    false,
                    false,
                );
                assert_eq!(stored_objects(&after, left, key), [left_id]);
                if apart {
                    let right_objects = stored_objects(&after, right, key);
                    assert_eq!(right_objects.len(), 1);
                    assert_ne!(
                        left_id, right_objects[0],
                        "equal literals are not equal objects"
                    );
                    assert_eq!(
                        after.value_cell(CellId::Projected(right_objects[0], key)),
                        [ValueAlt::plain(ValueKind::Scalar),]
                    );
                } else {
                    assert_eq!(winner, left_id);
                    assert_eq!(stored_objects(&after, right, key), [old]);
                }
                assert_eq!(
                    after.value_cell(CellId::Projected(left_id, key)),
                    [ValueAlt::plain(ValueKind::Scalar),]
                );
                assert_eq!(receipt.definite_old.len(), if apart { 2 } else { 1 });
                assert!(
                    receipt
                        .definite_old
                        .iter()
                        .all(|(cell, preimages)| { preimages == before.value_cell(*cell) })
                );
                assert!(
                    receipt.introduced.is_empty(),
                    "a dependency-free graph is not a loan"
                );
            }
        }
    }
}

#[test]
fn fresh_partial_refinement_preserves_residual_and_exact_complement() {
    let (mut before, [left, right, entry_slot]) = parameter_allocations::<3>();
    let key = FieldKey::Field(0);
    let actual_address = before.resolve_cells(2).with_singleton_proof();
    let mut ambiguous = typed_test_allocation(left, Coverage::Complete);
    ambiguous.address = Some(actual_address.clone());
    ambiguous.value.values.push(StoredValue {
        id: right,
        writable: true,
    });
    before.publish_store(&TypedStore::replace_cells(
        actual_address,
        ambiguous.value.clone(),
    ));
    for holder in [left, right] {
        seed_fresh_preimage(
            &mut before,
            AddressSet::from_cells([CellId::Projected(holder, key)], Coverage::Complete)
                .with_singleton_proof(),
            entry_slot,
            entry_slot,
        );
    }
    let entries = fresh_receiver_entries(ambiguous, typed_test_allocation(left, Coverage::Partial));
    let lane = fresh_receiver_lane([typed::PortId(2), typed::PortId(3)]);
    let sparse = fresh_receiver_branches(&before, &entries, &lane, true, Default::default());
    assert_eq!(
        sparse.len(),
        2,
        "the complete holder must split without a guard clique"
    );
    assert_ne!(sparse[0].1.definite_old[0].0, sparse[1].1.definite_old[0].0);
    for (state, receipt) in &sparse {
        let [(killed, preimages)] = receipt.definite_old.as_slice() else {
            panic!("exact complement")
        };
        assert_eq!(preimages, before.value_cell(*killed));
        let equal_arm = *killed == CellId::Projected(left, key);
        let left_objects = stored_objects(state, left, key);
        assert_eq!(left_objects.len(), 2);
        assert!(
            left_objects.iter().any(|&id| !state.alloc_singular(id)),
            "residual remains nonsingular"
        );
        assert_eq!(left_objects.contains(&entry_slot), !equal_arm);
        let right_objects = stored_objects(state, right, key);
        assert_eq!(right_objects.len(), 1);
        assert_eq!(right_objects.contains(&entry_slot), equal_arm);
        assert!(receipt.introduced.is_empty());
    }

    let [(mandatory, receipt)] =
        fresh_receiver_branches(&before, &entries, &lane, false, Default::default())
            .try_into()
            .unwrap_or_else(|_| panic!("one joined mandatory state"));
    assert!(receipt.definite_old.is_empty());
    assert!(receipt.introduced.is_empty());
    for holder in [left, right] {
        let mut expected: Vec<_> = sparse
            .iter()
            .flat_map(|(state, _)| stored_objects(state, holder, key))
            .collect();
        expected.sort_unstable();
        expected.dedup();
        assert_eq!(stored_objects(&mandatory, holder, key), expected);
    }
}

#[test]
fn fresh_same_site_ageing_preserves_live_prior_graph_and_preimage() {
    let (entry, [holder, _, observer]) = parameter_allocations::<3>();
    let entries = fresh_receiver_entries(
        typed_test_allocation(holder, Coverage::Complete),
        typed_test_allocation(holder, Coverage::Complete),
    );
    let lane = fresh_receiver_lane([typed::PortId(3), typed::PortId(2)]);
    let key = FieldKey::Field(0);
    let destination = CellId::Projected(holder, key);
    let retained = CellId::Projected(observer, key);
    let storage = super::OrderedFreshStorage {
        order: 17,
        error: false,
        recent: true,
    };
    for sparse in [false, true] {
        let [(mut first, _)] = fresh_receiver_branches(&entry, &entries, &lane, sparse, storage)
            .try_into()
            .unwrap_or_else(|_| panic!("one first invocation"));
        let recent = stored_objects(&first, holder, key)[0];
        for cell in [destination, retained] {
            seed_fresh_preimage(
                &mut first,
                AddressSet::from_cells([cell], Coverage::Complete).with_singleton_proof(),
                recent,
                recent,
            );
        }
        first.age_call_storage(storage.order);
        let aged = first.aged_call_allocation(recent, storage.order);
        assert_ne!(aged, recent);
        assert_eq!(stored_objects(&first, observer, key), [aged]);
        let aged_preimage = first.value_cell(retained).to_vec();
        assert_eq!(aged_preimage[0].deps[0].entries.as_slice(), [aged]);
        let [(second, receipt)] = fresh_receiver_branches(&first, &entries, &lane, sparse, storage)
            .try_into()
            .unwrap_or_else(|_| panic!("one second invocation"));
        assert_eq!(
            stored_objects(&second, holder, key),
            [recent],
            "reuse the same named key"
        );
        assert_eq!(
            stored_objects(&second, observer, key),
            [aged],
            "prior object remains distinct and live"
        );
        assert_eq!(
            second.value_cell(CellId::Projected(aged, key)),
            first.value_cell(CellId::Projected(aged, key))
        );
        assert_eq!(second.value_cell(retained), aged_preimage);
        assert_eq!(receipt.definite_old, [(destination, aged_preimage)]);
        assert!(receipt.introduced.is_empty());
    }
}

#[test]
fn fresh_stream_and_scalar_snapshot_share_a_holder_not_a_cell() {
    use crate::compiler_frontend::analysis::borrow_checker::state::{
        ReceiverDependency, ValueAlt, ValueKind,
    };
    use std::sync::Arc;
    use typed::lane::{Component, OrderedFactor};
    use typed::{CellPort, CellPost, EntryPort, ObjectRef, PortId, ScalarSource, ValueSource};

    let (mut before, [holder, old, dependency]) = parameter_allocations::<3>();
    let [fresh_key, scalar_key] = [FieldKey::Field(0), FieldKey::Field(1)];
    let address = |key| {
        AddressSet::from_cells([CellId::Projected(holder, key)], Coverage::Complete)
            .with_singleton_proof()
    };
    seed_fresh_preimage(&mut before, address(fresh_key), old, dependency);
    before.publish_store(&TypedStore::replace_cells(
        address(scalar_key),
        CapturedValue {
            alternatives: vec![ValueAlt {
                kind: ValueKind::Scalar,
                deps: vec![ReceiverDependency {
                    entries: SmallSet::One(dependency),
                    coverage: Coverage::Complete,
                }],
            }],
            ..Default::default()
        },
    ));

    let Lane::Ordered(factor) = fresh_receiver_lane([PortId(3), PortId(2)]) else {
        panic!("ordered fixture");
    };
    let mut descriptor = (*factor.descriptor).clone();
    let scalar_port = PortId(descriptor.ports.len() as u32);
    let mut ports = descriptor.ports.into_vec();
    ports.push(EntryPort::Edge(PortId(1), CallField::Field(1)));
    descriptor.ports = ports.into_boxed_slice();
    descriptor.support_count = 2;
    descriptor.snapshot_cells = Box::new([(typed::SupportId(1), scalar_port)]);
    let ordered = Lane::Ordered(Arc::new(OrderedFactor {
        descriptor: Arc::new(descriptor),
        stream: factor.stream,
    }));
    let scalar = ValueAlt::plain(ValueKind::Scalar);
    let snapshot = Lane::Returning(
        Product::new(vec![Component {
            support: typed::SupportId(1),
            alternatives: vec![typed::Post {
                cells: vec![(
                    CellPort::Edge(ObjectRef::Entry(PortId(1)), CallField::Field(1)),
                    CellPost::Replace(vec![Some(typed_test_value(ValueSource::Scalar(
                        ScalarSource::Independent,
                    )))]),
                )],
                ..Default::default()
            }],
        }])
        .unwrap(),
    );
    let lane = Lane::compose_supports(vec![ordered, snapshot]);
    let entries = fresh_receiver_entries(
        typed_test_allocation(holder, Coverage::Complete),
        typed_test_allocation(holder, Coverage::Complete),
    )
    .into_iter()
    .chain([EntryCapture {
        ty: Some(TypeId(2)),
        ..Default::default()
    }])
    .collect::<Vec<_>>();
    for sparse in [false, true] {
        let [(after, receipt)] =
            fresh_receiver_branches(&before, &entries, &lane, sparse, Default::default())
                .try_into()
                .unwrap_or_else(|_| panic!("one compatible mixed tuple"));
        let objects = stored_objects(&after, holder, fresh_key);
        assert_eq!(objects.len(), 1);
        assert_ne!(objects[0], old);
        assert_eq!(
            after.value_cell(CellId::Projected(objects[0], fresh_key)),
            std::slice::from_ref(&scalar)
        );
        assert_eq!(
            after.value_cell(CellId::Projected(holder, scalar_key)),
            std::slice::from_ref(&scalar)
        );
        assert_eq!(receipt.definite_old.len(), 2);
        assert!(
            receipt
                .definite_old
                .iter()
                .all(|(cell, rows)| rows.as_slice() == before.value_cell(*cell))
        );
        assert!(receipt.introduced.is_empty());
    }
}

#[test]
fn fresh_repeated_residual_route_shares_only_its_last_occurrence() {
    use crate::compiler_frontend::analysis::borrow_checker::state::{ValueAlt, ValueKind};
    use crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::ORDERED_FRESH_TRACE;
    use typed::PortId;

    let (mut before, [left, right, old]) = parameter_allocations::<3>();
    let key = FieldKey::Field(0);
    let left_cell = CellId::Projected(left, key);
    let right_cell = CellId::Projected(right, key);
    seed_fresh_preimage(
        &mut before,
        AddressSet::from_cells([left_cell], Coverage::Complete).with_singleton_proof(),
        old,
        old,
    );
    before.record_constructed_absence(right, key);
    let mut partial = typed_test_allocation(left, Coverage::Partial);
    partial.value.values.push(StoredValue {
        id: right,
        writable: true,
    });
    let entries = fresh_receiver_entries(partial, EntryCapture::default());
    let port = PortId(2);
    let lane = fresh_receiver_lane([port, port]);
    for sparse in [false, true] {
        ORDERED_FRESH_TRACE.with(|trace| *trace.borrow_mut() = Some(Vec::new()));
        let [(after, receipt)] =
            fresh_receiver_branches(&before, &entries, &lane, sparse, Default::default())
                .try_into()
                .unwrap_or_else(|_| panic!("one residual presentation"));
        let trace = ORDERED_FRESH_TRACE.with(|trace| trace.borrow_mut().take().unwrap());
        let [(first, None), (second, Some(survivor))] = trace.as_slice() else {
            panic!("the first occurrence is shadowed wherever the repeated route points");
        };
        assert_eq!([*first, *second], [port; 2]);
        assert!(!after.alloc_singular(*survivor));
        let fresh = ValueAlt::plain(ValueKind::Allocation(StoredValue {
            id: *survivor,
            writable: true,
        }));
        let mut expected_left = before.value_cell(left_cell).to_vec();
        expected_left.push(fresh.clone());
        expected_left.sort_unstable();
        let mut expected_right = [ValueAlt::plain(ValueKind::Absent), fresh];
        expected_right.sort_unstable();
        assert_eq!(after.value_cell(left_cell), expected_left);
        assert_eq!(after.value_cell(right_cell), expected_right);
        assert_eq!(stored_objects(&after, right, key), [*survivor]);
        assert_eq!(stored_objects(&after, left, key), [old, *survivor]);
        assert!(receipt.definite_old.is_empty());
        assert!(receipt.introduced.is_empty());
        assert!(receipt.definite_old_routes.is_empty());
        assert!(receipt.introduced_routes.is_empty());
    }
}
