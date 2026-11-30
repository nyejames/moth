use super::super::call_capture::EntryCapture;
use super::super::call_match::tests::{
    typed_test_allocation, typed_test_input, typed_test_lane, typed_test_post, typed_test_value,
};
use super::super::call_match::{ExplicitMatchInput, MatchInput, match_typed_lane};
use super::super::operands::CallArgumentTransfer;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::{
    CellId, FieldKey, WrapperId,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::places::{
    AddressSet, ResolvedPlace,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::publication::{
    FamilyMember, FamilyUpdate,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::transfer_tests::{
    parameter_allocations, publish_projected_fixture,
};
use crate::compiler_frontend::analysis::borrow_checker::state::store::TypedStore;
use crate::compiler_frontend::analysis::borrow_checker::state::{
    BorrowState, CapturedValue, Coverage, ReceiverDependency, SmallSet, StoredValue, ValueAlt,
    ValueKind, ValueKind as PayloadKind, ViewedValue,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::CallTransferContext;
use crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::CapturedEdit;
use crate::compiler_frontend::analysis::borrow_checker::transfer::call_semantics::ArgEffect;
use crate::compiler_frontend::analysis::borrow_checker::transfer::{
    BlockTransferStats, OperationView,
};
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::compiler_messages::InvalidMutableAccessReason;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::hir::statements::HirStatementKind;
use crate::compiler_frontend::public_call_summary::typed::lane::{Component, Lane, Product};
use crate::compiler_frontend::public_call_summary::typed::{
    Coverage as TypedCoverage, OpaqueClause, OpaqueDestination, Post, SupportId,
};
use crate::compiler_frontend::public_call_summary::{CallField, CallResultPath, typed};
use crate::compiler_frontend::tests::borrow_fixture_support::run_borrow_checker_with_types;
use crate::compiler_frontend::tests::external_package_support::default_external_package_registry;
use crate::compiler_frontend::tests::parse_support::parse_single_file_ast;
use crate::compiler_frontend::tests::type_id_fixture_support::lower_ast;

#[test]
fn typed_matcher_rejects_unresolved_edits_outside_the_selected_bound() {
    use super::CapturedUncertainty;
    use typed::{CellPort, ObjectRef, OpaqueClause, OpaqueDestination, OutputPort, PortId};
    let (state, [holder]) = parameter_allocations::<1>();
    let target = CellPort::Edge(ObjectRef::Entry(PortId(0)), CallField::Field(0));
    let clause = OpaqueClause {
        access: Default::default(),
        destination: OpaqueDestination::Location(OutputPort::Cell(target)),
        sources: Default::default(),
    };
    let lane = typed_test_lane(vec![typed::Post {
        coverage: typed::Coverage::Unresolved(vec![clause.clone()]),
        ..Default::default()
    }]);
    for field in [0, 1] {
        let address = AddressSet::from_cells(
            [CellId::Projected(holder, FieldKey::Field(field))],
            Coverage::Complete,
        )
        .with_singleton_proof();
        let suffix = CapturedUncertainty {
            edits: vec![CapturedEdit::Cell(TypedStore::replace_cells(
                address,
                CapturedValue {
                    alternatives: vec![ValueAlt::plain(ValueKind::Scalar)],
                    ..Default::default()
                },
            ))],
            ..Default::default()
        };
        let entries = [typed_test_allocation(holder, Coverage::Complete)];
        let input = ExplicitMatchInput {
            uncertainty: &[(clause.clone(), suffix)],
            ..typed_test_input(&state, &entries)
        };
        assert_eq!(match_typed_lane(&input, &lane).is_ok(), field == 0);
    }
}

#[test]
fn plain_opaque_result_keeps_read_only_permission_and_live_derivation() {
    use super::super::call_capture::{ReachLayout, ReachType};
    use super::capture_uncertainty;
    use crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::{
        CapturedDerivation, CapturedPost,
    };
    use typed::{
        Derivation, ObjectRef, OpaqueSource, OpaqueSources, OutputPort, PathAccess, Permission,
        PortId,
    };

    const SLOT: usize = 3;
    const RESULT_TYPE: TypeId = TypeId(0);

    struct Input<'a> {
        state: &'a BorrowState,
        entry: EntryCapture,
        layout: ReachLayout,
    }
    impl MatchInput for Input<'_> {
        fn state(&self) -> &BorrowState {
            self.state
        }
        fn entry(&self, port: PortId) -> Option<&EntryCapture> {
            (port == PortId(0)).then_some(&self.entry)
        }
        fn retained(&self, _: &ObjectRef) -> Option<&EntryCapture> {
            None
        }
        fn field(&self, _: TypeId, _: CallField) -> Option<FieldKey> {
            None
        }
        fn reach_layout(&self) -> Option<&ReachLayout> {
            Some(&self.layout)
        }
        fn result_type(&self, slot: usize) -> Option<TypeId> {
            (slot == SLOT).then_some(RESULT_TYPE)
        }
    }

    let (mut state, [id]) = parameter_allocations::<1>();
    let wrapper = WrapperId::current(0);
    let input = Input {
        state: &state,
        entry: EntryCapture {
            derivation: Some(wrapper),
            ..typed_test_allocation(id, Coverage::Complete)
        },
        layout: ReachLayout {
            types: [(
                RESULT_TYPE,
                ReachType {
                    identity: None,
                    allocation: true,
                    children: Vec::new(),
                },
            )]
            .into_iter()
            .collect::<rustc_hash::FxHashMap<_, _>>()
            .into(),
            error: false,
        },
    };
    let clause = OpaqueClause {
        destination: OpaqueDestination::Location(OutputPort::Result(SLOT)),
        access: PathAccess {
            restriction: Some(Permission::ReadOnly),
            derived_from: Some(Derivation::Entry(PortId(0))),
        },
        sources: OpaqueSources {
            values: vec![OpaqueSource::Value(PortId(0))],
            ..Default::default()
        },
    };
    let mut post = CapturedPost {
        uncertainty: Some(Box::new(
            capture_uncertainty(&input, &[clause], None).unwrap(),
        )),
        ..Default::default()
    };
    assert!(post.names_wrapper(wrapper));

    let (results, _) = post.clone().apply(&mut state.clone(), &[true], 7).unwrap();
    let [result] = results.as_slice() else {
        panic!("the opaque destination produces one result");
    };
    assert_eq!(result.slot, SLOT);
    assert_eq!(
        result.derivation,
        Some(CapturedDerivation::Wrapper(wrapper))
    );
    assert_eq!(result.value.values.len(), 2, "source and opaque backing");
    assert!(result.value.values.iter().all(|value| !value.writable));
    assert!(result.value.occurrences().is_empty());

    let retirement = state.retire_binding_allocation(0, 7);
    post.remap(&state, retirement);
    assert!(!post.names_wrapper(wrapper));
    let (results, _) = post.apply(&mut state, &[true], 7).unwrap();
    assert_eq!(results[0].derivation, None);
    assert!(results[0].value.values.iter().all(|value| !value.writable));
}

#[test]
fn joined_opaque_results_and_bindings_keep_their_selected_cuts() {
    use super::super::call_capture::{MatchedAuthority, ReachLayout, ReachType};
    use super::super::call_sparse::visit_sparse_tuples;
    use crate::compiler_frontend::analysis::borrow_checker::return_alias::export::tests::{
        ReplayedOpaqueFixture, assert_loaded_opaque_exports, assert_opaque_binding_export,
    };
    use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::bindings::{
        BindingAlt, BindingReplacement, BindingTarget,
    };
    use crate::compiler_frontend::analysis::borrow_checker::transfer::{
        AuthoredCuts, ReplayEntry, ReplayReach,
    };
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    use crate::compiler_frontend::instrumentation::{
        FrontendCounter, capture_counters_for_test, frontend_counter_test_values,
        lock_counter_test, reset_frontend_counters,
    };
    use std::cell::RefCell;
    use std::rc::Rc;
    use typed::declaration::{AllocationDeclaration, BoundaryComponent, BoundaryWitness};
    use typed::guard::ProjectionCongruence;
    use typed::{EntryPort, ObjectRef, OpaqueSource, OpaqueSources, OutputPort, PortId};

    struct Input<'a> {
        state: &'a BorrowState,
        entries: &'a [EntryCapture],
        layout: &'a ReachLayout,
        seal: &'a AllocationDeclaration,
        replay: &'a ReplayEntry<'a>,
    }
    impl MatchInput for Input<'_> {
        fn state(&self) -> &BorrowState {
            self.state
        }
        fn entry(&self, port: PortId) -> Option<&EntryCapture> {
            self.entries.get(port.0 as usize)
        }
        fn retained(&self, _: &ObjectRef) -> Option<&EntryCapture> {
            None
        }
        fn field(&self, _: TypeId, _: CallField) -> Option<FieldKey> {
            None
        }
        fn reach_layout(&self) -> Option<&ReachLayout> {
            Some(self.layout)
        }
        fn result_type(&self, slot: usize) -> Option<TypeId> {
            (slot == 0).then_some(TypeId(1))
        }
        fn boundary_authority(&self) -> Option<MatchedAuthority<'_>> {
            Some(MatchedAuthority {
                declaration: self.seal,
                error: false,
                replay: Some((self.replay, 7)),
            })
        }
    }

    let (mut state, [left, right, result]) = parameter_allocations::<3>();
    state.track_authored_occurrences();
    let views = [state.entry_view_id(0), state.entry_view_id(1)];
    let mut entries = [left, right]
        .into_iter()
        .zip(views)
        .map(|(id, view)| {
            let mut entry = typed_test_allocation(id, Coverage::Complete);
            state.add_view_member(view, id);
            entry.value.views.push(view);
            let mut row = ViewedValue::from(ValueAlt::plain(ValueKind::Allocation(
                entry.value.values[0],
            )));
            row.view = Some(view);
            entry.value.extend_occurrences(std::iter::once(row));
            entry
        })
        .collect::<Vec<_>>();
    let binding_entry = |local, id| EntryCapture {
        wrappers: SmallSet::One(WrapperId::current(local)),
        wrapper_coverage: Some(Coverage::Complete),
        address: Some(state.resolve_cells(local)),
        ..typed_test_allocation(id, Coverage::Complete)
    };
    entries.extend([
        binding_entry(0, left),
        binding_entry(1, right),
        binding_entry(2, result),
    ]);
    let entry_values = [
        (PortId(0), entries[0].clone()),
        (PortId(1), entries[1].clone()),
    ];
    let mut ports = [0, 1]
        .map(|parameter| EntryPort::Value {
            parameter,
            path: Box::new([]),
        })
        .to_vec();
    ports.extend([
        EntryPort::Wrapper(0),
        EntryPort::Wrapper(1),
        EntryPort::Wrapper(2),
    ]);
    let reach = Lane::Returning(Product::default());
    let binding = |source| OpaqueClause {
        access: Default::default(),
        destination: OpaqueDestination::Location(OutputPort::Binding(ObjectRef::Entry(PortId(4)))),
        sources: OpaqueSources {
            links: vec![PortId(2 + source)],
            ..Default::default()
        },
    };
    let row = |source, receiver| Post {
        bindings: vec![(
            ObjectRef::Entry(PortId(4)),
            typed::BindingPost::Link(
                ObjectRef::Entry(PortId(3 - source)),
                typed::RetainedRoute {
                    access: Default::default(),
                    dependencies: Vec::new(),
                },
            ),
        )],
        coverage: TypedCoverage::Unresolved(vec![
            OpaqueClause {
                access: typed::PathAccess {
                    restriction: (source == 0).then_some(typed::Permission::ReadOnly),
                    derived_from: None,
                },
                destination: OpaqueDestination::Location(OutputPort::Result(0)),
                sources: OpaqueSources {
                    values: vec![OpaqueSource::Value(PortId(source))],
                    loans: vec![typed::ReceiverDependency::Known(vec![ObjectRef::Entry(
                        PortId(receiver),
                    )])],
                    ..Default::default()
                },
            },
            binding(source),
        ]),
        ..Default::default()
    };
    let rows = [row(0, 0), row(1, 1)];
    let seal = AllocationDeclaration {
        ports: ports.clone().into(),
        boundary: [
            vec![BoundaryComponent {
                supports: Box::new([SupportId(0)]),
                alternatives: rows
                    .iter()
                    .cloned()
                    .map(|post| BoundaryWitness {
                        condition: reach.clone(),
                        post,
                    })
                    .collect(),
            }],
            Vec::new(),
        ],
        ..Default::default()
    };
    let congruence = ProjectionCongruence::empty();
    let facts = congruence.close(&[]).unwrap();
    let cuts = RefCell::new(AuthoredCuts::default());
    let replay = ReplayEntry {
        cuts: Some(&cuts),
        facts: &facts,
        congruence,
        ports: &ports,
        seeded: reach,
        wrappers: [
            (WrapperId::current(0), PortId(2)),
            (WrapperId::current(1), PortId(3)),
            (WrapperId::current(2), PortId(4)),
        ]
        .into_iter()
        .collect(),
        cells: Default::default(),
        edges: Default::default(),
        allocations: [(left, Some(PortId(0))), (right, Some(PortId(1)))]
            .into_iter()
            .collect(),
        views: [(views[0], PortId(0)), (views[1], PortId(1))]
            .into_iter()
            .collect(),
        scoped_values: None,
        entry_values: &entry_values,
        value_cells: Default::default(),
    };
    let layout = ReachLayout {
        types: Rc::new(
            [
                (
                    TypeId(0),
                    ReachType {
                        identity: None,
                        allocation: true,
                        children: vec![],
                    },
                ),
                (
                    TypeId(1),
                    ReachType {
                        identity: None,
                        allocation: true,
                        children: vec![
                            (FieldKey::Field(0), TypeId(0)),
                            (FieldKey::Field(1), TypeId(2)),
                        ],
                    },
                ),
                (
                    TypeId(2),
                    ReachType {
                        identity: None,
                        allocation: true,
                        children: vec![(FieldKey::Elem, TypeId(0))],
                    },
                ),
            ]
            .into_iter()
            .collect(),
        ),
        error: false,
    };
    let input = Input {
        state: &state,
        entries: &entries,
        layout: &layout,
        seal: &seal,
        replay: &replay,
    };
    let result_cell = CellId::Projected(result, FieldKey::Field(0));
    let fixture = ReplayedOpaqueFixture::new();
    let mut exits = Vec::new();
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    let (_lock, _capture) = (lock_counter_test(), capture_counters_for_test());
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    reset_frontend_counters();
    // Both alternatives materialise a Pack in the same result of one call.
    // Joining those allocations must retain the selected source and loan.
    visit_sparse_tuples::<ReplayReach>(
        &input,
        &typed_test_lane(rows.to_vec()),
        &[],
        None,
        &replay,
        |_, mut posts, _| {
            let mut exit = state.clone();
            let (mut results, _) = posts.pop().unwrap().apply(&mut exit, &[true; 3], 7)?;
            let value = results.pop().unwrap().value;
            let [pack] = value.values.as_slice() else {
                panic!("only the keyed allocation has Pack's type");
            };
            let address = |holder, selector| {
                AddressSet::from_cells([CellId::Projected(holder, selector)], Coverage::Complete)
                    .with_singleton_proof()
            };
            let named = exit.resolve_captured_allocs(&address(pack.id, FieldKey::Field(0)), None);
            let collection =
                exit.resolve_captured_allocs(&address(pack.id, FieldKey::Field(1)), None);
            let [collection] = collection.ids.as_slice() else {
                panic!("one keyed collection backing");
            };
            let collapsed =
                exit.resolve_captured_allocs(&address(*collection, FieldKey::Elem), None);
            let evidence = cuts.borrow();
            let clause = evidence.opaque_clause(pack.id).unwrap();
            let [OpaqueSource::Value(route)] = clause.sources.values.as_slice() else {
                panic!("one allowed entry source");
            };
            for child in [named, collapsed] {
                let rows = child.occurrences();
                assert_eq!(
                    rows.len(),
                    2,
                    "the entry and keyed backing are both reachable"
                );
                for row in rows {
                    let ValueKind::Allocation(allocation) = row.value.kind else {
                        panic!("expected an allocation descendant");
                    };
                    assert_eq!(
                        row.value.deps[0].entries.as_slice(),
                        &[views[route.0 as usize]]
                    );
                    if let Some(view) = row.view {
                        assert_eq!(view, views[route.0 as usize]);
                    } else {
                        assert_eq!(evidence.opaque_clause(allocation.id), Some(clause));
                    }
                    assert_eq!(allocation.writable, route.0 == 1);
                }
                assert_loaded_opaque_exports(
                    &fixture, &exit, &cuts, &ports, &entries, &child, clause,
                );
            }
            let [alternative] = exit.binding_alternatives(WrapperId::current(2)) else {
                panic!("binding-only clause retained its proof");
            };
            let [key] = alternative.keys() else {
                panic!("one binding cut for the selected delivery");
            };
            let expected = binding(route.0);
            assert_eq!(evidence.clause(*key), &expected);
            assert_opaque_binding_export(&fixture, &exit, &cuts, &ports, &entries, &expected);
            exit.publish_store(&TypedStore::replace_cells(
                AddressSet::from_cells([result_cell], Coverage::Complete).with_singleton_proof(),
                value,
            ));
            exits.push(exit);
            Ok(())
        },
    )
    .unwrap();
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    assert_eq!(
        frontend_counter_test_values(&[
            FrontendCounter::BorrowAuthoredCutAlternatives,
            FrontendCounter::BorrowAuthoredCutRebases,
        ]),
        [4, 4],
    );
    let [mut joined, other] = exits
        .try_into()
        .expect("both witnessed alternatives return");
    assert!(joined.join_in_place(&other));
    let target = WrapperId::current(2);
    let alternatives = joined.binding_alternatives(target);
    assert_eq!(alternatives.len(), 2);
    for alternative in alternatives {
        let [prefix] = alternative.prefix().alternatives else {
            panic!("one exact prefix in each binding alternative");
        };
        let [key] = alternative.keys() else {
            panic!("one selected cut in each binding alternative");
        };
        let cuts = cuts.borrow();
        let [bound] = cuts.clause(*key).sources.links.as_slice() else {
            panic!("one selected source in each binding cut");
        };
        assert_eq!(
            prefix.target,
            BindingTarget::Link(WrapperId::current((3 - bound.0) as usize))
        );
    }
    joined.publish_captured_binding(
        target,
        SmallSet::One(BindingAlt {
            target: BindingTarget::OwnSlot,
            origin: None,
            writable: true,
        }),
        Coverage::Complete,
        Default::default(),
        BindingReplacement::Known(super::Replacement::Must),
        None,
    );
    assert!(
        joined.binding_alternatives(target).is_empty(),
        "a definite rebind kills the cuts"
    );
    let mut alternatives = joined
        .value_cell(result_cell)
        .iter()
        .map(|value| {
            let ValueKind::Allocation(allocation) = value.kind else {
                panic!("packed result allocation")
            };
            let cuts = cuts.borrow();
            let footprint = &cuts
                .opaque_clause(allocation.id)
                .expect("the joined allocation retains its cut")
                .sources;
            let loan = value.deps[0].entries.as_slice();
            assert_eq!(loan.len(), 1);
            (footprint.clone(), loan[0], allocation.writable)
        })
        .collect::<Vec<_>>();
    alternatives.sort_unstable();
    assert_eq!(
        alternatives,
        [
            (rows[0].coverage.clauses()[0].sources.clone(), left, false),
            (rows[1].coverage.clauses()[0].sources.clone(), right, true),
        ]
    );
    assert!(
        visit_sparse_tuples::<ReplayReach>(
            &input,
            &typed_test_lane(vec![row(0, 1)]),
            &[],
            None,
            &replay,
            |_, _, _| panic!("swapping the loans must not match either complete witness"),
        )
        .is_err()
    );
    let mut widened = rows[0].clone();
    let TypedCoverage::Unresolved(clauses) = &mut widened.coverage else {
        unreachable!("the result is opaque");
    };
    clauses[0].access.restriction = Some(typed::Permission::Writable);
    assert!(
        visit_sparse_tuples::<ReplayReach>(
            &input,
            &typed_test_lane(vec![widened]),
            &[],
            None,
            &replay,
            |_, _, _| panic!("the read-only footprint does not authorise a writable result"),
        )
        .is_err()
    );
    let mut crossed = rows[0].clone();
    let TypedCoverage::Unresolved(clauses) = &mut crossed.coverage else {
        unreachable!("the binding is opaque");
    };
    clauses[1].sources.links = binding(1).sources.links;
    assert!(
        visit_sparse_tuples::<ReplayReach>(
            &input,
            &typed_test_lane(vec![crossed]),
            &[],
            None,
            &replay,
            |_, _, _| panic!("a sibling binding source does not cover the selected result"),
        )
        .is_err()
    );
}

#[test]
fn sealed_scalar_results_and_cells_republish_their_opaque_clauses() {
    use super::super::call_capture::{MatchedAuthority, ReachLayout, ReachType};
    use super::super::call_sparse::visit_sparse_tuples;
    use crate::compiler_frontend::analysis::borrow_checker::return_alias::export::tests::{
        ReplayedOpaqueFixture, replayed_scalar_opaque_export,
    };
    use crate::compiler_frontend::analysis::borrow_checker::transfer::{
        AuthoredCuts, ReplayEntry, ReplayReach,
    };
    use std::cell::RefCell;
    use std::rc::Rc;
    use typed::declaration::{AllocationDeclaration, BoundaryComponent, BoundaryWitness};
    use typed::guard::ProjectionCongruence;
    use typed::{CellPort, EntryPort, ObjectRef, OpaqueSource, OpaqueSources, OutputPort, PortId};

    struct Input<'a> {
        state: &'a BorrowState,
        entries: &'a [EntryCapture],
        layout: &'a ReachLayout,
        seal: &'a AllocationDeclaration,
        replay: &'a ReplayEntry<'a>,
    }
    impl MatchInput for Input<'_> {
        fn state(&self) -> &BorrowState {
            self.state
        }
        fn entry(&self, port: PortId) -> Option<&EntryCapture> {
            self.entries.get(port.0 as usize)
        }
        fn retained(&self, _: &ObjectRef) -> Option<&EntryCapture> {
            None
        }
        fn field(&self, _: TypeId, _: CallField) -> Option<FieldKey> {
            None
        }
        fn reach_layout(&self) -> Option<&ReachLayout> {
            Some(self.layout)
        }
        fn result_type(&self, slot: usize) -> Option<TypeId> {
            (slot == 0).then_some(TypeId(0))
        }
        fn boundary_authority(&self) -> Option<MatchedAuthority<'_>> {
            Some(MatchedAuthority {
                declaration: self.seal,
                error: false,
                replay: Some((self.replay, 7)),
            })
        }
    }

    let (mut state, _) = parameter_allocations::<4>();
    state.track_authored_occurrences();
    let captures = [0, 1, 2].map(|local| {
        let address = state.resolve_cells(local);
        state.initialize_entry_scalar(&address, local as u32);
        EntryCapture {
            value: state.capture_jump_value(local, true, false).unwrap(),
            address: Some(address),
            ty: Some(TypeId(0)),
            writable: Some(local == 2),
            ..Default::default()
        }
    });
    let ports = [
        EntryPort::Value {
            parameter: 0,
            path: Box::new([]),
        },
        EntryPort::Value {
            parameter: 1,
            path: Box::new([]),
        },
        EntryPort::Terminal(2),
    ];
    let entries = [
        (PortId(0), captures[0].clone()),
        (PortId(1), captures[1].clone()),
    ];
    let target = CellPort::Terminal(PortId(2));
    let reach = Lane::Returning(Product::default());
    let clause = |destination, source| OpaqueClause {
        destination: OpaqueDestination::Location(destination),
        access: Default::default(),
        sources: OpaqueSources {
            values: vec![OpaqueSource::Value(PortId(source))],
            ..Default::default()
        },
    };
    let mut clauses = vec![
        clause(OutputPort::Result(0), 0),
        clause(OutputPort::Cell(target), 1),
    ];
    clauses.sort_unstable();
    let delivered = Post {
        coverage: TypedCoverage::Unresolved(clauses),
        ..Default::default()
    };
    let seal = AllocationDeclaration {
        ports: ports.clone().into(),
        boundary: [
            vec![BoundaryComponent {
                supports: Box::new([SupportId(0)]),
                alternatives: vec![BoundaryWitness {
                    condition: reach.clone(),
                    post: delivered.clone(),
                }],
            }],
            Vec::new(),
        ],
        ..Default::default()
    };
    let congruence = ProjectionCongruence::new(&ports);
    let facts = congruence.close(&[]).unwrap();
    let cuts = RefCell::new(AuthoredCuts::default());
    let replay = ReplayEntry {
        cuts: Some(&cuts),
        facts: &facts,
        congruence: &congruence,
        ports: &ports,
        seeded: reach,
        wrappers: Default::default(),
        cells: Default::default(),
        edges: Default::default(),
        allocations: Default::default(),
        views: Default::default(),
        scoped_values: None,
        entry_values: &entries,
        value_cells: Default::default(),
    };
    let layout = ReachLayout {
        types: Rc::new(
            [(
                TypeId(0),
                ReachType {
                    identity: None,
                    allocation: false,
                    children: Vec::new(),
                },
            )]
            .into_iter()
            .collect(),
        ),
        error: false,
    };
    let input = Input {
        state: &state,
        entries: &captures,
        layout: &layout,
        seal: &seal,
        replay: &replay,
    };
    let fixture = ReplayedOpaqueFixture::scalar();
    let mut exported = None;
    visit_sparse_tuples::<ReplayReach>(
        &input,
        &typed_test_lane(vec![delivered.clone()]),
        &[],
        None,
        &replay,
        |_, mut posts, _| {
            let mut exit = state.clone();
            let (mut results, _) = posts.pop().unwrap().apply(&mut exit, &[true; 4], 7)?;
            let result = results.pop().unwrap();
            let address = exit.resolve_cells(3);
            exit.publish_store(
                &TypedStore::receive_result(address, result.value, 3, false)
                    .with_explicit_slot_payload(),
            );
            let result = exit.capture_jump_value(3, true, false).unwrap();
            assert!(!result.alternatives.is_empty());
            assert!(
                result
                    .alternatives
                    .iter()
                    .all(|row| matches!(row.kind, ValueKind::ScalarCut(_)))
            );
            let cell = exit.capture_jump_value(2, true, false).unwrap();
            for before in &captures[2].value.alternatives {
                assert!(
                    cell.alternatives.contains(before),
                    "opaque stores preserve the predecessor"
                );
            }
            assert!(
                cell.alternatives
                    .iter()
                    .any(|row| matches!(row.kind, ValueKind::ScalarCut(_)))
            );
            exported = Some(replayed_scalar_opaque_export(
                &fixture, &exit, &cuts, &ports, &captures, &result, &state,
            ));
            Ok(())
        },
    )
    .unwrap();
    let exported = exported.expect("the sealed tuple returns");
    assert_eq!(exported, delivered);
    assert!(seal.visit_matched_witnesses(false, &[(SupportId(0), &exported)], &facts, |_, _| {},));
    for index in 0..exported.coverage.clauses().len() {
        let mut foreign = exported.clone();
        let TypedCoverage::Unresolved(clauses) = &mut foreign.coverage else {
            unreachable!();
        };
        let OpaqueSource::Value(source) = &mut clauses[index].sources.values[0] else {
            panic!("a selected scalar source");
        };
        *source = PortId(1 - source.0);
        let failure = visit_sparse_tuples::<ReplayReach>(
            &input,
            &typed_test_lane(vec![foreign]),
            &[],
            None,
            &replay,
            |_, _, _| panic!("a foreign scalar source must not publish a cut"),
        )
        .unwrap_err();
        assert!(
            failure
                .message
                .contains("no compatible declared boundary witness")
        );
    }
}

#[test]
fn writable_reach_materialises_after_prefix_and_refuses_injected_writes() {
    use super::super::call_capture::{ReachLayout, ReachType};
    use super::CapturedUncertainty;
    use crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::BindingEdit;
    use crate::compiler_frontend::canonical_type_identity::CanonicalBuiltinType;
    use typed::{
        CellPort, CellPost, ObjectRef, OpaqueClause, OpaqueDestination, OpaqueSource,
        OpaqueSources, PortId, ReachBound, ReachKind, ValueSource,
    };
    struct Input<'a> {
        captures: ExplicitMatchInput<'a>,
        layout: &'a ReachLayout,
    }
    impl MatchInput for Input<'_> {
        fn state(&self) -> &BorrowState {
            self.captures.state
        }
        fn entry(&self, port: PortId) -> Option<&EntryCapture> {
            self.captures.entry(port)
        }
        fn retained(&self, object: &ObjectRef) -> Option<&EntryCapture> {
            self.captures.retained(object)
        }
        fn field(&self, ty: TypeId, selector: CallField) -> Option<FieldKey> {
            self.captures.field(ty, selector)
        }
        fn uncertain_effects(&self, clause: &OpaqueClause) -> Option<&CapturedUncertainty> {
            self.captures.uncertain_effects(clause)
        }
        fn reach_layout(&self) -> Option<&ReachLayout> {
            Some(self.layout)
        }
        fn local_mutable(&self) -> &[bool] {
            &[true; 4]
        }
        fn field_value_type(&self, holder: TypeId, field: CallField) -> Option<TypeId> {
            let key = self.field(holder, field)?;
            self.layout
                .types
                .get(&holder)?
                .children
                .iter()
                .find_map(|&(field, ty)| (field == key).then_some(ty))
        }
    }
    let (mut state, [root, original, replacement, outside]) = parameter_allocations::<4>();
    let edge = FieldKey::Field(0);
    let inside = FieldKey::Field(1);
    let stored = |id| StoredValue { id, writable: true };
    publish_projected_fixture(&mut state, root, edge, &[stored(original)]);
    let scalar = CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Bool);
    let layout = ReachLayout {
        types: [
            (
                TypeId(0),
                ReachType {
                    identity: Some(CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Range)),
                    allocation: true,
                    children: vec![(edge, TypeId(1)), (FieldKey::Elem, TypeId(1))],
                },
            ),
            (
                TypeId(1),
                ReachType {
                    identity: Some(CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::String)),
                    allocation: true,
                    children: vec![(inside, TypeId(2))],
                },
            ),
            (
                TypeId(2),
                ReachType {
                    identity: Some(scalar.clone()),
                    allocation: false,
                    children: Vec::new(),
                },
            ),
        ]
        .into_iter()
        .collect::<rustc_hash::FxHashMap<_, _>>()
        .into(),
        error: false,
    };
    let mut replacement_capture = typed_test_allocation(replacement, Coverage::Complete);
    replacement_capture.ty = Some(TypeId(1));
    let dep = ReceiverDependency {
        entries: SmallSet::One(outside),
        coverage: Coverage::Complete,
    };
    let entries = [
        typed_test_allocation(root, Coverage::Complete),
        replacement_capture,
        EntryCapture {
            ty: Some(TypeId(2)),
            value: CapturedValue {
                alternatives: vec![ValueAlt {
                    kind: ValueKind::Scalar,
                    deps: vec![dep],
                }],
                ..Default::default()
            },
            ..Default::default()
        },
    ];
    let bound = OpaqueClause {
        access: Default::default(),
        destination: OpaqueDestination::WritableReach(ReachBound {
            roots: vec![PortId(0)],
            region: ReachKind::Referent,
            types: vec![scalar],
        }),
        sources: OpaqueSources {
            values: vec![OpaqueSource::Value(PortId(2))],
            dependencies: vec![OpaqueSource::Value(PortId(2))],
            ..Default::default()
        },
    };
    let root_field = CellPort::Edge(ObjectRef::Entry(PortId(0)), CallField::Field(0));
    let lane = typed_test_lane(vec![typed::Post {
        cells: vec![(
            root_field.clone(),
            CellPost::Replace(vec![Some(typed_test_value(ValueSource::Allocation(
                ObjectRef::Entry(PortId(1)),
            )))]),
        )],
        coverage: typed::Coverage::Unresolved(vec![bound.clone()]),
        ..Default::default()
    }]);
    let suffix = |holder, key, value| CapturedUncertainty {
        edits: vec![CapturedEdit::Cell(TypedStore::write_cells(
            AddressSet::from_cells([CellId::Projected(holder, key)], Coverage::Complete),
            value,
        ))],
        ..Default::default()
    };

    // A sibling whose only write is bounded reach can still overlap an exact
    // projected destination, even though their symbolic ports are distinct.
    let target = CellId::Projected(original, inside);
    let address = AddressSet::from_cells([target], Coverage::Complete).with_singleton_proof();
    let mut sibling_entries = entries.to_vec();
    sibling_entries.push(EntryCapture {
        ty: Some(TypeId(2)),
        address: Some(address.clone()),
        writable: Some(true),
        ..Default::default()
    });
    let product = typed::lane::Product::new(vec![
        typed::lane::Component {
            support: typed::SupportId(0),
            alternatives: vec![typed::Post {
                coverage: typed::Coverage::Unresolved(vec![bound.clone()]),
                ..Default::default()
            }],
        },
        typed::lane::Component {
            support: typed::SupportId(1),
            alternatives: vec![typed::Post {
                cells: vec![(CellPort::Terminal(PortId(3)), CellPost::Replace(vec![None]))],
                ..Default::default()
            }],
        },
    ])
    .unwrap();
    let matched = match_typed_lane(
        &Input {
            captures: typed_test_input(&state, &sibling_entries),
            layout: &layout,
        },
        &typed::lane::Lane::Returning(product),
    )
    .unwrap();
    let [CapturedEdit::Cell(write)] = matched[0].components[1].alternatives[0].edits.as_slice()
    else {
        panic!("the exact sibling should publish one write");
    };
    let mut suffix_state = state.clone();
    suffix_state.publish_store(&TypedStore::replace_cells(
        address,
        entries[2].value.clone(),
    ));
    assert!(suffix_state.publish_store(write).definite_old.is_empty());
    assert_eq!(suffix_state.value_cell(target).len(), 2);

    let injected = [(bound, suffix(outside, inside, entries[2].value.clone()))];
    let input = |uncertainty| Input {
        captures: ExplicitMatchInput {
            uncertainty,
            ..typed_test_input(&state, &entries)
        },
        layout: &layout,
    };
    assert!(match_typed_lane(&input(&injected), &lane).is_err());
    let locations = OpaqueClause {
        access: Default::default(),
        destination: OpaqueDestination::Location(typed::OutputPort::Cell(root_field)),
        sources: OpaqueSources {
            values: vec![OpaqueSource::Value(PortId(1))],
            ..Default::default()
        },
    };
    let graph_lane = typed_test_lane(vec![typed::Post {
        coverage: typed::Coverage::Unresolved(vec![locations.clone()]),
        ..Default::default()
    }]);
    for (value, accept) in [(root, false), (replacement, true)] {
        let injected = [(
            locations.clone(),
            suffix(
                root,
                edge,
                CapturedValue::new(vec![stored(value)], Vec::new()),
            ),
        )];
        assert_eq!(
            match_typed_lane(
                &Input {
                    captures: ExplicitMatchInput {
                        uncertainty: &injected,
                        ..typed_test_input(&state, &entries)
                    },
                    layout: &layout,
                },
                &graph_lane
            )
            .is_ok(),
            accept
        );
    }
    // Substitution aliases both certificate destinations. Each pre-lowered
    // suffix must still prove its own source, not membership in their union.
    let mut alias_entries = entries.to_vec();
    let mut same_type = typed_test_allocation(original, Coverage::Complete);
    same_type.ty = Some(TypeId(1));
    alias_entries.push(same_type);
    alias_entries.push(entries[0].clone());
    let mut other_clause = locations.clone();
    other_clause.destination = OpaqueDestination::Location(typed::OutputPort::Cell(
        CellPort::Edge(ObjectRef::Entry(PortId(4)), CallField::Field(0)),
    ));
    other_clause.sources.values = vec![OpaqueSource::Value(PortId(3))];
    let alias_lane = typed_test_lane(vec![typed::Post {
        coverage: typed::Coverage::Unresolved(vec![locations.clone(), other_clause.clone()]),
        ..Default::default()
    }]);
    let certified = [replacement, original];
    for sources in [certified, [original, replacement]] {
        let clauses = [locations.clone(), other_clause.clone()];
        let suffixes = std::array::from_fn::<_, 2, _>(|index| {
            (
                clauses[index].clone(),
                suffix(
                    root,
                    edge,
                    CapturedValue::new(vec![stored(sources[index])], Vec::new()),
                ),
            )
        });
        let input = Input {
            captures: ExplicitMatchInput {
                uncertainty: &suffixes,
                ..typed_test_input(&state, &alias_entries)
            },
            layout: &layout,
        };
        assert_eq!(
            match_typed_lane(&input, &alias_lane).is_ok(),
            sources == certified
        );
    }
    let uncertified_loan = CapturedValue {
        values: vec![stored(replacement)],
        alternatives: vec![ValueAlt {
            kind: ValueKind::Allocation(stored(replacement)),
            deps: vec![ReceiverDependency {
                entries: SmallSet::One(outside),
                coverage: Coverage::Complete,
            }],
        }],
        ..Default::default()
    };
    let injected_loan = [(locations.clone(), suffix(root, edge, uncertified_loan))];
    assert!(match_typed_lane(&input(&injected_loan), &graph_lane).is_err());
    let injected_unknown = [(
        locations.clone(),
        suffix(
            root,
            edge,
            CapturedValue {
                alternatives: vec![ValueAlt::plain(ValueKind::Unknown)],
                ..Default::default()
            },
        ),
    )];
    assert!(match_typed_lane(&input(&injected_unknown), &graph_lane).is_err());
    let mut wrappers = [root, replacement, outside]
        .into_iter()
        .enumerate()
        .map(|(index, id)| EntryCapture {
            wrappers: SmallSet::One(WrapperId::current(index)),
            wrapper_coverage: Some(Coverage::Complete),
            ty: Some(TypeId(1)),
            ..typed_test_allocation(id, Coverage::Complete)
        })
        .collect::<Vec<_>>();
    let projected = CellId::Projected(root, edge);
    wrappers[1].address = Some(AddressSet::from_cells(
        [CellId::Slot(WrapperId::current(1)), projected],
        Coverage::Complete,
    ));
    wrappers.push(entries[2].clone());
    let binding = typed_test_lane(vec![typed::Post {
        coverage: typed::Coverage::Unresolved(vec![OpaqueClause {
            access: Default::default(),
            destination: OpaqueDestination::Location(typed::OutputPort::Binding(ObjectRef::Entry(
                PortId(0),
            ))),
            sources: OpaqueSources {
                links: vec![PortId(1)],
                dependencies: vec![OpaqueSource::Value(PortId(3))],
                ..Default::default()
            },
        }]),
        ..Default::default()
    }]);
    let match_binding = |wrappers: &[EntryCapture]| {
        typed_test_post(
            &Input {
                captures: typed_test_input(&state, wrappers),
                layout: &layout,
            },
            &binding,
        )
    };
    let row = match_binding(&wrappers);
    let [slot, link] = row.uncertainty.as_ref().unwrap().bindings.as_slice() else {
        panic!("only the certified link plus an own slot")
    };
    assert_eq!(slot.update, BindingEdit::Slot);
    assert!(matches!(
        &link.update,
        BindingEdit::Link { targets, writable: false, .. } if targets.as_slice() == [WrapperId::current(1)]
    ));
    // The terminal observation retains wrapper evidence for guard matching,
    // but certifies only its projected cell as a possible alias source.
    wrappers[1].cell_only = true;
    let row = match_binding(&wrappers);
    let [slot, alias] = row.uncertainty.as_ref().unwrap().bindings.as_slice() else {
        panic!("only the certified projected route plus an own slot")
    };
    assert_eq!(slot.update, BindingEdit::Slot);
    let BindingEdit::Projected {
        addresses,
        writable: false,
        ..
    } = &alias.update
    else {
        panic!("terminal source must not bind the intermediate wrapper");
    };
    assert_eq!(addresses.cells(), [projected]);
    assert_eq!(
        addresses.retained_routes(),
        [(projected, entries[2].value.alternatives[0].deps.clone()),]
    );
    let mut partial = entries.clone();
    partial[0].allocation_coverage = Some(Coverage::Partial);
    let partial_input = Input {
        captures: typed_test_input(&state, &partial),
        layout: &layout,
    };
    let partial_reach = typed_test_lane(vec![typed::Post {
        coverage: typed::Coverage::Unresolved(vec![injected[0].0.clone()]),
        ..Default::default()
    }]);
    let mut locations_state = state.clone();
    typed_test_post(&partial_input, &graph_lane)
        .apply(&mut locations_state, &[true; 4], 5)
        .unwrap();
    let targets = locations_state
        .resolve_alloc_path(0, &[true; 4], [edge])
        .ids;
    assert!(
        targets.contains(&original)
            && targets.contains(&replacement)
            && !targets.contains(&outside)
    );
    let mut reach_state = state.clone();
    typed_test_post(&partial_input, &partial_reach)
        .apply(&mut reach_state, &[true; 4], 5)
        .unwrap();
    let graph = |id| ResolvedPlace::from_values(&[stored(id)], Vec::new());
    assert!(
        reach_state
            .capture_scalar_projection(&graph(original), inside)
            .alternatives
            .iter()
            .any(|alt| !alt.deps.is_empty())
    );
    assert!(
        reach_state
            .capture_scalar_projection(&graph(outside), inside)
            .alternatives
            .iter()
            .all(|alt| alt.deps.is_empty())
    );
    typed_test_post(&input(&[]), &lane)
        .apply(&mut state, &[true; 4], 5)
        .unwrap();
    let touched = |id| {
        let graph = graph(id);
        state
            .capture_scalar_projection(&graph, inside)
            .alternatives
            .iter()
            .any(|alt| !alt.deps.is_empty())
    };
    assert!(touched(replacement));
    assert!(!touched(original));
    assert!(!touched(outside));

    // The right route is already constructed by the known prefix. The
    // opaque edge on the left is construction, not a write through it.
    let identity = CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Range);
    let object = |slot| {
        ObjectRef::RoutedFamily(
            typed::ExportPort::Result(CallResultPath {
                slot,
                path: Vec::new(),
            }),
            identity.clone(),
        )
    };
    let routes = [0, 1].map(|slot| {
        state.opaque_route_id(
            19,
            false,
            &OpaqueDestination::Location(typed::OutputPort::Result(slot)),
            0,
        )
    });
    let [left, right] = routes;
    let retained = std::array::from_fn::<_, 2, _>(|slot| {
        (
            object(slot),
            typed_test_allocation(routes[slot], Coverage::Complete),
        )
    });
    let loan = |id| ReceiverDependency {
        entries: SmallSet::One(id),
        coverage: Coverage::Complete,
    };
    let with_loan = |id, receiver| CapturedValue {
        values: vec![stored(id)],
        alternatives: vec![ValueAlt {
            kind: ValueKind::Allocation(stored(id)),
            deps: vec![loan(receiver)],
        }],
        ..Default::default()
    };
    let inputs = [original, replacement].map(|id| EntryCapture {
        ty: Some(TypeId(1)),
        value: with_loan(id, id),
        ..typed_test_allocation(id, Coverage::Complete)
    });
    let input = Input {
        captures: ExplicitMatchInput {
            retained: &retained,
            ..typed_test_input(&state, &inputs)
        },
        layout: &layout,
    };
    let field = |object, selector| CellPort::Edge(object, selector);
    let family = |receiver| typed::FamilyPort {
        receiver,
        selector: CallField::Elem,
    };
    let source = typed_test_value(ValueSource::Allocation(ObjectRef::Entry(PortId(1))));
    for (key, family_member) in [(edge, false), (FieldKey::Elem, true)] {
        let mut post = typed::Post {
            results: vec![
                (0, typed_test_value(ValueSource::Allocation(object(0)))),
                (1, typed_test_value(ValueSource::Allocation(object(1)))),
            ],
            ..Default::default()
        };
        let target = if family_member {
            post.families.push((
                family(object(1)),
                typed::FamilyPost::Extend(vec![(source.clone(), typed::Occurrence::MaybeMany)]),
            ));
            typed::OutputPort::Family(family(object(0)))
        } else {
            post.cells.push((
                field(object(1), CallField::Field(0)),
                CellPost::WeakJoin(vec![Some(source.clone())]),
            ));
            typed::OutputPort::Cell(field(object(0), CallField::Field(0)))
        };
        post.coverage = typed::Coverage::Unresolved(vec![OpaqueClause {
            access: Default::default(),
            destination: OpaqueDestination::Location(target),
            sources: OpaqueSources {
                values: vec![OpaqueSource::Value(PortId(0))],
                ..Default::default()
            },
        }]);
        let mut branch = state.clone();
        let (results, _) = typed_test_post(&input, &typed_test_lane(vec![post]))
            .apply(&mut branch, &[true; 4], 19)
            .unwrap();
        assert_eq!(
            results
                .iter()
                .map(|result| result.value.values[0].id)
                .collect::<Vec<_>>(),
            routes
        );
        let load = |state: &BorrowState, holder| {
            state.resolve_captured_allocs(
                &AddressSet::from_cells([CellId::Projected(holder, key)], Coverage::Complete),
                None,
            )
        };
        let own = load(&branch, left);
        assert!(own.ids.contains(&original) && !own.ids.contains(&replacement));
        let sibling = load(&branch, right);
        assert_eq!(sibling.ids, [replacement]);
        assert_eq!(
            sibling.alternatives,
            with_loan(replacement, replacement).alternatives
        );
        let value = with_loan(outside, outside);
        let store = if family_member {
            TypedStore::Family {
                receivers: SmallSet::One(left),
                coverage: Coverage::Complete,
                update: FamilyUpdate::Extend(
                    key,
                    FamilyMember {
                        value,
                        at_most_once: false,
                    },
                ),
            }
        } else {
            TypedStore::write_cells(
                AddressSet::from_cells([CellId::Projected(left, key)], Coverage::Complete),
                value,
            )
        };
        branch.publish_store(&store);
        let updated = load(&branch, right);
        assert_eq!(updated.ids, [replacement, outside]);
        assert!(
            updated
                .alternatives
                .contains(&with_loan(outside, outside).alternatives[0])
        );
        assert!(
            updated
                .alternatives
                .iter()
                .all(|alt| !alt.deps.contains(&loan(original)))
        );
    }
}

#[test]
fn native_fresh_slot_excludes_actuals_but_can_share_with_another_native_slot() {
    use crate::compiler_frontend::analysis::borrow_checker::summarize_call_allocations;
    use crate::compiler_frontend::datatypes::builtin_type_ids::STRING;
    use crate::compiler_frontend::external_packages::{
        CallTarget, ExternalAbiType, ExternalAccessKind, ExternalFunctionDef,
        ExternalFunctionLowerings, ExternalNumericContract, ExternalParameter, ExternalReturnSlot,
        external_returns,
    };
    use crate::compiler_frontend::hir::expressions::{HirExpressionKind, ValueKind};
    use crate::compiler_frontend::hir::ids::HirNodeId;
    use crate::compiler_frontend::hir::places::HirPlace;
    use crate::compiler_frontend::hir::statements::{HirStatement, HirStatementKind};
    use crate::compiler_frontend::public_call_summary::FunctionReturnAliasSummary;
    use crate::compiler_frontend::tests::borrow_fixture_support::assert_invalid_mutable_access_reason;
    use crate::compiler_frontend::tests::hir_fixture_support::expression;
    use std::sync::Arc;

    // Author the result destinations through normal multi-bind lowering, then supply registry
    // contracts to exercise the opaque native boundary without requiring a backend adapter.
    let source = "\
pair |value String| -> String, String:\n\
    return value, \"fresh value\"\n\
;\n\
forward |value String| -> String, String:\n\
    left, right = pair(value)\n\
    return left, right\n\
;\n\
probe || -> String:\n\
    input ~= \"input value\"\n\
    left, right = pair(input)\n\
    return \"done\"\n\
;";
    for (mutate_result, observe_retained, accepts) in [
        (false, false, true),
        (false, true, false),
        (true, true, false),
    ] {
        let (ast, mut paths, mut strings) = parse_single_file_ast(source);
        let mut registry = default_external_package_registry(&mut strings);
        let mut register = |name: &str, access_kind, slots| {
            Arc::make_mut(&mut registry)
                .register_function(ExternalFunctionDef {
                    name: name.to_owned(),
                    parameters: vec![ExternalParameter {
                        language_type: ExternalAbiType::Utf8Str.into(),
                        access_kind,
                    }],
                    return_contract: external_returns(slots, None),
                    const_eval: None,
                    numeric_contract: ExternalNumericContract::Unknown,
                    lowerings: ExternalFunctionLowerings::default(),
                })
                .expect("native fixture registration")
        };
        let returns = register(
            "native_pair",
            ExternalAccessKind::Shared,
            vec![
                ExternalReturnSlot::alias_args(ExternalAbiType::Utf8Str, vec![0]),
                ExternalReturnSlot::fresh(ExternalAbiType::Utf8Str),
            ],
        );
        let mutates = register("native_mutates", ExternalAccessKind::Mutable, Vec::new());
        let (mut module, types) = lower_ast(ast, &mut strings, &mut paths, &registry)
            .expect("native fixture should lower");
        let entry = paths
            .try_intern_portable_path("@entry.moth", &mut strings)
            .unwrap();
        let forward_path = paths
            .try_intern_child(entry, strings.intern("forward"))
            .unwrap();
        let forward = module
            .functions
            .iter()
            .find(|function| {
                module.side_table.function_name_path(function.id) == Some(forward_path)
            })
            .expect("fixture should have a Moth forwarder");
        let forward_id = forward.id;
        let forward_parameter = forward.params[0];
        let expressions = &module.expressions;
        let mut probe_call = None;
        for block in &mut module.blocks {
            for statement in &mut block.statements {
                let HirStatementKind::Call {
                    target,
                    args,
                    results,
                } = &mut statement.kind
                else {
                    continue;
                };
                let [first, second] = results.as_slice() else {
                    continue;
                };
                *target = CallTarget::External(returns);
                let actual = expressions.values(*args)[0];
                if !matches!(&expressions.expression(actual).kind,
                    HirExpressionKind::Load(place) if place.root == forward_parameter)
                {
                    assert!(
                        probe_call
                            .replace((block.id, [first.local(), second.local()], actual))
                            .is_none()
                    );
                }
            }
        }
        let (block, slots, actual) = probe_call.expect("fixture should have a direct native probe");
        if !mutate_result && !observe_retained {
            let report = summarize_call_allocations(&module, &types, &registry, &paths, &strings)
                .expect("the Moth forwarder should summarize");
            let FunctionReturnAliasSummary::Known(facts) =
                &report.analysis.public_call_summaries[&forward_id].return_alias
            else {
                panic!("the Moth forwarder should have a known success lane");
            };
            let mut sources = Vec::new();
            facts
                .success
                .visit_compatible(
                    &typed::guard::ProjectionCongruence::new(&facts.ports),
                    |_| Ok::<_, std::convert::Infallible>(None),
                    |_, product| {
                        for post in product
                            .components()
                            .iter()
                            .flat_map(|component| &component.alternatives)
                        {
                            sources.extend(
                                post.results
                                    .iter()
                                    .filter(|(slot, _)| *slot == 1)
                                    .map(|(_, result)| result.source.clone()),
                            );
                        }
                        Ok(())
                    },
                )
                .unwrap();
            sources.sort_unstable();
            sources.dedup();
            assert!(matches!(
                sources.as_slice(),
                [typed::ValueSource::Allocation(typed::ObjectRef::Family(
                    typed::StorageKind::Allocation,
                    _
                ))]
            ));
        }
        let HirExpressionKind::Load(input) = &module.expressions.expression(actual).kind else {
            panic!("whole original actual must be a place");
        };
        let actor = if mutate_result { slots[1] } else { input.root };
        module
            .blocks
            .iter_mut()
            .flat_map(|block| &mut block.locals)
            .find(|local| local.id == actor)
            .expect("mutated slot must be declared")
            .mutable = true;
        let region = module.blocks[block.0 as usize].region;
        let place = |local| HirExpressionKind::Load(HirPlace::local(local));
        let actor = expression(
            place(actor),
            STRING,
            region,
            ValueKind::Place,
            &mut module.expressions,
        );
        let observer = expression(
            place(slots[usize::from(!observe_retained)]),
            STRING,
            region,
            ValueKind::Place,
            &mut module.expressions,
        );
        let args = module
            .expressions
            .append_values(&[actor], None)
            .expect("valid argument range");
        module.blocks[block.0 as usize].statements.extend([
            HirStatement {
                id: HirNodeId(90_000),
                span: None,
                kind: HirStatementKind::Call {
                    target: CallTarget::External(mutates),
                    args,
                    results: Vec::new(),
                },
            },
            HirStatement {
                id: HirNodeId(90_001),
                span: None,
                kind: HirStatementKind::Expr(observer),
            },
        ]);
        let decision = run_borrow_checker_with_types(&module, &types, &registry, &paths, &strings);
        if accepts {
            decision.expect("the live fresh slot cannot observe the actual's allocation");
        } else {
            assert_invalid_mutable_access_reason(
                decision.expect_err("the live native slot may observe the mutation"),
                InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
            );
        }
    }
}

#[test]
fn unknown_only_referent_reach_refuses_an_unrepresentable_bounded_write() {
    use crate::compiler_frontend::analysis::borrow_checker::engine::BorrowChecker;
    use crate::compiler_frontend::canonical_type_identity::{
        CanonicalBuiltinType, CanonicalTypeIdentity,
    };
    use crate::compiler_frontend::public_call_summary::CallField;
    use crate::compiler_frontend::public_call_summary::typed::{
        EntryPort, PortId, ReachBound, ReachKind,
    };
    use crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture;

    let fixture = PreparedHirFixture::new(
        r#"Pair = |flags {Bool}|
edit |item ~Pair|:
    ~item.flags = {true}
;
probe |item ~Pair|:
    edit(~item)
;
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
    let probe = module
        .functions
        .iter()
        .find(|function| {
            module
                .side_table
                .resolve_function_name(function.id, &fixture.paths, &fixture.strings)
                == Some("probe")
        })
        .unwrap();
    let block = &module.blocks[probe.entry.0 as usize];
    let argument = block
        .statements
        .iter()
        .find_map(|statement| match statement.kind {
            HirStatementKind::Call { args, .. } => Some(module.expressions.values(args)[0]),
            _ => None,
        })
        .unwrap();
    let ty = module.expressions.expression(argument).ty;
    let args = [CallArgumentTransfer {
        argument,
        effect: ArgEffect::MutableBorrow,
    }];
    let ports = [EntryPort::Value {
        parameter: 0,
        path: Box::new([]),
    }];
    let reachable = checker.collect_reachable_blocks(probe).unwrap();
    let layout = checker.build_function_layout(probe, &reachable).unwrap();
    let local = layout.index_of(probe.params[0]).unwrap();
    let context = checker.transfer_context(probe.id);
    let (flags_key, _) =
            crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_capture::boundary_child(&context, ty, CallField::Field(0)).unwrap();
    let flags_type = CanonicalTypeIdentity::Collection {
        element: Box::new(CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Bool)),
        fixed_capacity: None,
    };
    // The referent bound can write the field but not the root's own slot.
    for (unknown, target) in [
        (false, flags_type.clone()),
        (true, flags_type.clone()),
        (true, checker.project_type(ty).unwrap()),
    ] {
        let writes_flags = target == flags_type;
        let lane = Lane::Returning(
            Product::new(vec![Component {
                support: SupportId(0),
                alternatives: vec![Post {
                    coverage: TypedCoverage::Unresolved(vec![OpaqueClause {
                        access: Default::default(),
                        destination: OpaqueDestination::WritableReach(ReachBound {
                            roots: vec![PortId(0)],
                            region: ReachKind::Referent,
                            types: vec![target],
                        }),
                        sources: Default::default(),
                    }]),
                    ..Default::default()
                }],
            }])
            .unwrap(),
        );
        let mut state = BorrowState::new_uninitialized(layout.local_count());
        state.initialize_parameter(local);
        if unknown {
            let addresses = state.resolve_cells(local);
            state.publish_store(
                &TypedStore::replace_cells(
                    addresses,
                    CapturedValue {
                        alternatives: vec![ValueAlt::plain(PayloadKind::Unknown)],
                        ..Default::default()
                    },
                )
                .with_explicit_slot_payload(),
            );
        }
        let mut stats = BlockTransferStats::default();
        let mut input = CallTransferContext::new(
            &context,
            OperationView::from_layout(&layout),
            &mut state,
            block.id,
            1,
            None,
            &mut stats,
            None,
        );
        let entries = crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_capture::capture_typed_actuals(
                &mut input,
                &mut crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_capture::CallActuals::new(&args),
                &ports,
                None,
                false,
            )
            .unwrap();
        assert_eq!(entries[0].writable, Some(true));
        assert_eq!(entries[0].value.values.is_empty(), unknown);
        assert!(entries[0].value.views.is_empty());
        if unknown {
            assert!(
                entries[0]
                    .value
                    .alternatives
                    .iter()
                    .any(|item| item.kind == PayloadKind::Unknown)
            );
        }
        let before = input.state.clone();
        let mut matched =
                crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_match::match_call_actuals(&input, &entries, typed::guard::ProjectionCongruence::empty(), &[ty], &[], &lane, false)
                    .unwrap();
        assert_eq!(matched.len(), 1);
        let mut components = matched.pop().unwrap().components;
        assert_eq!(components.len(), 1);
        let mut alternatives = components.pop().unwrap().alternatives;
        assert_eq!(alternatives.len(), 1);
        let post = alternatives.pop().unwrap();
        let publication = post.apply(&mut state, &layout.local_mutable, 1);
        if unknown && writes_flags {
            let failure = publication.unwrap_err();
            assert!(
                failure
                    .message
                    .ends_with("bounded writable reach has an unknown target allocation")
            );
            assert_eq!(state, before);
        } else {
            publication.unwrap();
            if !writes_flags {
                assert_eq!(state, before);
                continue;
            }
            let flags = |state: &BorrowState| {
                state.resolve_alloc_path(local, &layout.local_mutable, [flags_key])
            };
            assert_ne!(flags(&state).ids, flags(&before).ids);
        }
    }
}
