use super::super::access::call_capture::EntryCapture;
use super::super::access::call_match::ExplicitMatchInput;
use super::super::access::call_match::tests::{
    typed_test_allocation, typed_test_input, typed_test_lane, typed_test_post, typed_test_value,
};
use super::super::access::operand_index::tests::graph_access;
use super::super::access::overlap::{Overlap, PlaceUse, footprint, overlap};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::bindings::BindingSpec;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::{
    CellId, FieldKey, WrapperId,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::places::AddressSet;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::publication::{
    EntryFamilies, FamilyMember, FamilyUpdate, Replacement,
};
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::transfer_tests::{
    parameter_allocations, roots, set_link, slot, writable_value,
};
use crate::compiler_frontend::analysis::borrow_checker::state::roots::RootSet;
use crate::compiler_frontend::analysis::borrow_checker::state::store::TypedStore;
use crate::compiler_frontend::analysis::borrow_checker::state::{
    BorrowState, CapturedValue, Coverage, ReceiverDependency, SmallSet, StoredValue, ValueAlt,
    ValueKind,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::{
    CapturedEdit, CapturedPost,
};
use crate::compiler_frontend::canonical_type_identity::CanonicalTypeIdentity;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::hir::ids::BlockId;
use crate::compiler_frontend::public_call_summary::{CallField, CallResultPath, typed};
use crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture;

#[test]
fn weakened_family_coverage_reaches_other_supports_before_publication() {
    use super::super::access::call_match::{MatchedComponent, MatchedLane, MatchedStratum};
    use super::CapturedPosts;
    use std::borrow::Cow;

    let (base, [family, other, scalar, filler_one, filler_two]) = parameter_allocations::<5>();
    let field = |holder| CellId::Projected(holder, FieldKey::Field(0));
    let target = field(scalar);
    let address = |cell| AddressSet::from_cells([cell], Coverage::Complete).with_singleton_proof();
    let old = ValueAlt {
        kind: ValueKind::Scalar,
        deps: vec![ReceiverDependency::Lookup {
            entries: SmallSet::One(scalar),
            coverage: Coverage::Complete,
        }],
    };
    let scalar_value = |value| CapturedValue {
        alternatives: vec![value],
        ..Default::default()
    };
    let cell_write = |holder| {
        CapturedEdit::Cell(TypedStore::replace_cells(
            address(field(holder)),
            scalar_value(ValueAlt::plain(ValueKind::Scalar)),
        ))
    };
    let family_write = |holder| CapturedEdit::Family {
        receivers: vec![holder],
        coverage: Coverage::Complete,
        key: FieldKey::Elem,
        replace: Replacement::Must,
        members: Vec::new(),
    };

    for width in [4, 5] {
        for reverse in [false, true] {
            for rekey in [false, true] {
                for collides in [false, true] {
                    let mut state = base.clone();
                    state.publish_store(&TypedStore::replace_cells(
                        address(target),
                        scalar_value(old.clone()),
                    ));
                    let mut components = vec![
                        MatchedComponent {
                            support: typed::SupportId(0),
                            alternatives: super::super::InlineVec::One(CapturedPost {
                                edits: vec![
                                    family_write(family),
                                    family_write(if collides { family } else { other }),
                                ],
                                ..Default::default()
                            }),
                        },
                        MatchedComponent {
                            support: typed::SupportId(1),
                            alternatives: super::super::InlineVec::One(CapturedPost {
                                edits: [scalar, filler_one, filler_two]
                                    .into_iter()
                                    .take(width - 2)
                                    .map(cell_write)
                                    .collect(),
                                ..Default::default()
                            }),
                        },
                    ];
                    if reverse {
                        components.reverse();
                    }
                    let mut lane: MatchedLane = vec![MatchedStratum {
                        guard: Vec::new(),
                        components: components.into_iter().collect(),
                    }];
                    if rekey {
                        let retirement = state.retire_binding_allocation(0, 1);
                        lane.remap(&state, retirement);
                    }
                    let (_, receipt) =
                        MatchedLane::apply_capture(Cow::Owned(lane), &mut state, &[true; 5], 2)
                            .unwrap();
                    assert_eq!(
                        receipt.definite_old.iter().any(|(cell, _)| *cell == target),
                        !collides,
                        "width {width}, reverse {reverse}, rekey {rekey}"
                    );
                    assert_eq!(state.value_cell(target).contains(&old), collides);
                }
            }
        }
    }
}

#[test]
fn alias_acquisition_preserves_selection_and_lookup_until_a_write() {
    use super::super::observations::mutation_checkpoint;

    let (mut state, [holder, _]) = parameter_allocations::<2>();
    let selected = CellId::Projected(holder, FieldKey::Field(0));
    let saved = CellId::Slot(WrapperId::current(1));
    state.publish_store(
        &TypedStore::replace_cells(
            AddressSet::from_cells([saved], Coverage::Complete).with_singleton_proof(),
            CapturedValue {
                alternatives: vec![ValueAlt {
                    kind: ValueKind::Scalar,
                    deps: vec![
                        ReceiverDependency::Lookup {
                            entries: SmallSet::One(holder),
                            coverage: Coverage::Complete,
                        },
                        ReceiverDependency::Selection(selected),
                    ],
                }],
                ..Default::default()
            },
        )
        .with_explicit_slot_payload(),
    );

    let place = state.resolve_place_path(0, &[true; 2], [FieldKey::Field(0)]);
    for (acquisition, mutation) in [
        (
            footprint(&place, PlaceUse::Acquire),
            footprint(&place, PlaceUse::Replace),
        ),
        (
            graph_access(holder, Vec::new(), PlaceUse::Acquire),
            graph_access(holder, Vec::new(), PlaceUse::WriteEntries),
        ),
    ] {
        assert!(mutation_checkpoint(&state, &acquisition, Some(0), None, 0, None, true).is_none());
        assert!(mutation_checkpoint(&state, &mutation, Some(0), None, 1, None, true).is_some());
    }
}

#[test]
fn typed_scalar_matcher_expresses_all_seven_receiver_dependency_probes() {
    use super::super::OperationView;
    use super::super::access::operand_index::{AccessReservation, StatementAccessTracker};
    use super::super::observations::{
        CallObservationEffects, ValueObservations, record_call_observations,
    };
    use super::apply_captured_call_batch;
    use crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::{
        CapturedCallBatch, CapturedDestination,
    };
    use crate::compiler_frontend::canonical_type_identity::ModulePrivateNominalIdentity;
    use crate::compiler_frontend::hir::ids::LocalId;
    use crate::compiler_frontend::public_call_summary::{CallEndpoint, PublicCallParameterAccess};
    use crate::compiler_frontend::semantic_identity::{
        ModuleRootRole, OriginTypeCategory, StableModuleOriginIdentity, StablePackageIdentity,
    };
    use typed::{
        CellPort, CellPost, EntryPort, ExportPort, ObjectRef, PortId, ScalarSource, ValueSource,
        validation::Layout,
    };

    struct ProbeLayout<'a> {
        parameters: &'a [TypeId],
        result: Option<TypeId>,
        saved: &'a CanonicalTypeIdentity,
    }
    const SCALAR: TypeId = TypeId(0);
    const SAVED: TypeId = TypeId(1);
    fn endpoint(ty: TypeId) -> CallEndpoint<TypeId> {
        CallEndpoint {
            ty,
            allocation: ty == SAVED,
        }
    }
    impl Layout for ProbeLayout<'_> {
        type Type = TypeId;
        fn parameter(&self, index: usize) -> Option<CallEndpoint<TypeId>> {
            self.parameters.get(index).copied().map(endpoint)
        }
        fn result(&self, error: bool, slot: usize) -> Option<CallEndpoint<TypeId>> {
            if error || slot != 0 {
                return None;
            }
            self.result.map(endpoint)
        }
        fn child(&self, ty: &TypeId, field: CallField) -> Option<CallEndpoint<TypeId>> {
            (*ty == SAVED && matches!(field, CallField::Field(0 | 1))).then(|| endpoint(SCALAR))
        }
        fn stable(&self, ty: &CanonicalTypeIdentity) -> Option<CallEndpoint<TypeId>> {
            (ty == self.saved).then(|| endpoint(SAVED))
        }
        fn children(&self, ty: &TypeId, visit: &mut dyn FnMut(CallEndpoint<TypeId>)) {
            if *ty == SAVED {
                visit(endpoint(SCALAR));
                visit(endpoint(SCALAR));
            }
        }
    }
    let saved = CanonicalTypeIdentity::ModulePrivateNominal(ModulePrivateNominalIdentity::new(
        StableModuleOriginIdentity::from_portable_path(
            StablePackageIdentity::project_local("i3"),
            "probe".to_owned(),
            ModuleRootRole::Normal,
        ),
        "Saved".to_owned(),
        OriginTypeCategory::Custom,
    ));
    let locals = [LocalId(0), LocalId(1), LocalId(2), LocalId(3), LocalId(4)];
    let indices = locals
        .into_iter()
        .enumerate()
        .map(|(index, local)| (local, index))
        .collect();
    let operations = OperationView {
        local_ids: &locals,
        local_indices: &indices,
        local_mutable: &[true; 5],
        local_has_in_place_mutation_surface: &[true, false, false, true, false],
        block_successors: &Default::default(),
        local_first_write_order: &[0; 5],
        acyclic_entry_block: None,
        entry_roots: None,
    };
    let view = operations;
    let value_path = |parameter, fields: &[CallField]| EntryPort::Value {
        parameter,
        path: fields.into(),
    };
    let scalar = |source| typed_test_value(ValueSource::Scalar(source));
    let pack = ObjectRef::Exact(ExportPort::Result(CallResultPath {
        slot: 0,
        path: Vec::new(),
    }));
    let run = |state: &mut BorrowState,
               post: typed::Post,
               ports: &[EntryPort],
               args: &[(usize, TypeId, PublicCallParameterAccess)],
               result: Option<(usize, TypeId)>,
               retained: &[(ObjectRef, EntryCapture)]| {
        let parameters: Vec<_> = args.iter().map(|arg| arg.1).collect();
        let access: Vec<_> = args.iter().map(|arg| arg.2).collect();
        let layout = ProbeLayout {
            parameters: &parameters,
            result: result.map(|(_, ty)| ty),
            saved: &saved,
        };
        let facts = typed::TypedCallAllocationFacts {
            success: typed_test_lane(vec![post]),
            ..Default::default()
        };
        facts
            .validate_layout(
                &typed::validation::Shape {
                    parameters: &access,
                    ports,
                    support_count: 1,
                    success_slots: Some(usize::from(result.is_some())),
                    error_slot: false,
                },
                &layout,
            )
            .unwrap();
        let actuals: Vec<_> = args.iter().map(|arg| (arg.0, arg.1)).collect();
        let entries = crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_capture::capture_local_value_ports(
            state,
            operations.local_mutable,
            ports,
            &actuals,
            |ty, field| {
                layout.child(&ty, field).map(|child| match field {
                    CallField::Field(field) => (FieldKey::Field(field), child.ty),
                    _ => unreachable!(),
                })
            },
            |ty| ty != SCALAR,
        )
        .unwrap();
        let post = typed_test_post(
            &ExplicitMatchInput {
                retained,
                ..typed_test_input(state, &entries)
            },
            &facts.success,
        );
        let destinations = result
            .into_iter()
            .map(|(local, _)| CapturedDestination::Define(local))
            .collect();
        apply_captured_call_batch(
            view,
            CapturedCallBatch {
                post,
                destinations,
                member_reads: Default::default(),
                checkpoints: Vec::new(),
                detachment: None,
            },
            [],
            5,
            state,
        )
        .unwrap();
    };
    let shared = PublicCallParameterAccess::Shared;
    let mutable = PublicCallParameterAccess::Mutable;
    for (probe, reject) in [
        ("fresh_unrelated", false),
        ("fresh_length", false),
        ("call_scalar_field_independent", false),
        ("pack_count_arg", false),
        ("call_scalar_field", true),
        ("call_scalar_store", true),
        ("pack_then_extract", true),
    ] {
        for (lookup_success, live) in [(true, true), (false, true), (true, false)] {
            let mut state = BorrowState::new_uninitialized(5);
            for local in [0, 1, 2] {
                state.initialize_parameter(local);
            }
            let scores = state.local_alloc_ids(0).0[0];
            let fresh =
                state.call_site_id(5, false, 0, false, BlockId(0), operations.block_successors);
            let dependency = ReceiverDependency::Lookup {
                entries: SmallSet::One(scores),
                coverage: Coverage::Complete,
            };
            let score = ValueAlt {
                kind: ValueKind::Scalar,
                deps: lookup_success.then_some(dependency).into_iter().collect(),
            };
            let score_slot = CellId::Slot(WrapperId::current(1));
            state.publish_store(
                &TypedStore::replace_cells(
                    AddressSet::from_cells([score_slot], Coverage::Complete).with_singleton_proof(),
                    CapturedValue {
                        alternatives: vec![score],
                        ..Default::default()
                    },
                )
                .with_explicit_slot_payload(),
            );
            let mut read_local = 4;
            let mut read_key = None;
            if matches!(probe, "fresh_unrelated" | "fresh_length") {
                run(
                    &mut state,
                    typed::Post {
                        results: vec![(0, scalar(ScalarSource::Independent))],
                        ..Default::default()
                    },
                    &[value_path(0, &[])],
                    &[(1, SCALAR, shared)],
                    Some((4, SCALAR)),
                    &[],
                );
            } else if probe == "call_scalar_store" {
                state.initialize_parameter(3);
                read_local = 3;
                read_key = Some(FieldKey::Field(0));
                run(
                    &mut state,
                    typed::Post {
                        cells: vec![(
                            CellPort::Edge(ObjectRef::Entry(PortId(0)), CallField::Field(0)),
                            CellPost::Replace(vec![Some(scalar(ScalarSource::EntryValue(
                                PortId(1),
                            )))]),
                        )],
                        ..Default::default()
                    },
                    &[value_path(0, &[]), value_path(1, &[])],
                    &[(3, SAVED, mutable), (1, SCALAR, shared)],
                    None,
                    &[],
                );
            } else {
                let takes_count = probe == "pack_count_arg";
                let count = if takes_count {
                    ScalarSource::EntryValue(PortId(1))
                } else {
                    ScalarSource::Independent
                };
                let mut retained = typed_test_allocation(fresh, Coverage::Complete);
                retained.ty = Some(SAVED);
                let args = [(1, SCALAR, shared), (2, SCALAR, shared)];
                let ports = [value_path(0, &[]), value_path(1, &[])];
                let width = if takes_count { 2 } else { 1 };
                run(
                    &mut state,
                    typed::Post {
                        cells: vec![
                            (
                                CellPort::Edge(pack.clone(), CallField::Field(0)),
                                CellPost::Replace(vec![Some(scalar(ScalarSource::EntryValue(
                                    PortId(0),
                                )))]),
                            ),
                            (
                                CellPort::Edge(pack.clone(), CallField::Field(1)),
                                CellPost::Replace(vec![Some(scalar(count))]),
                            ),
                        ],
                        results: vec![(0, typed_test_value(ValueSource::Allocation(pack.clone())))],
                        retained: vec![(pack.clone(), Some(saved.clone()))],
                        ..Default::default()
                    },
                    &ports[..width],
                    &args[..width],
                    Some((3, SAVED)),
                    &[(pack.clone(), retained)],
                );
                assert_eq!(state.local_alloc_ids(3).0, [fresh], "{probe}");
                if probe == "pack_then_extract" {
                    run(
                        &mut state,
                        typed::Post {
                            results: vec![(0, scalar(ScalarSource::EntryValue(PortId(0))))],
                            ..Default::default()
                        },
                        &[value_path(0, &[CallField::Field(0)])],
                        &[(3, SAVED, shared)],
                        Some((4, SCALAR)),
                        &[],
                    );
                } else {
                    read_local = 3;
                    read_key = Some(FieldKey::Field(if reject { 0 } else { 1 }));
                }
            }
            let mut tracker = StatementAccessTracker::new(5);
            tracker.reserve(AccessReservation {
                footprint: graph_access(scores, Vec::new(), PlaceUse::WriteEntries),
                actor: Some(0),
                span: None,
                operand_order: None,
                whole_reservation: false,
            });
            let mut observation = ValueObservations::default();
            let checkpoints = record_call_observations(
                &mut observation,
                &state,
                &tracker,
                0,
                None,
                CallObservationEffects {
                    user_call: false,
                    observed_entry_field: None,
                    key_writes: None,
                    defer_writes: true,
                },
            );
            if live {
                let read = state.resolve_place_path(read_local, operations.local_mutable, read_key);
                observation.tail.observe(
                    &state,
                    &footprint(&read, PlaceUse::Read),
                    true,
                    None,
                    None,
                );
            }
            let conflicts = checkpoints.iter().any(|checkpoint| {
                checkpoint
                    .candidates
                    .iter()
                    .any(|carrier| observation.tail.upward_reads.contains(carrier))
            });
            assert_eq!(
                conflicts,
                reject && lookup_success && live,
                "{probe}: {lookup_success}/{live}"
            );
        }
    }
}

#[test]
fn typed_lane_matches_inlined_transfer_on_both_outcomes() {
    use super::super::OperationView;
    use super::super::facts::{Carrier, CarrierValue};
    use super::super::observations::ValueObservations;
    use super::apply_captured_call_batch;
    use crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::{
        CapturedCallBatch, CapturedDestination,
    };
    use crate::compiler_frontend::hir::ids::LocalId;
    use typed::{
        CellPort, CellPost, FamilyPort, FamilyPost, ObjectRef, PortId, ScalarSource, ValueSource,
    };

    let (mut predecessor, [holder, receiver, other, _]) = parameter_allocations::<4>();
    let old = ValueAlt {
        kind: ValueKind::Scalar,
        deps: vec![ReceiverDependency::Lookup {
            entries: SmallSet::One(receiver),
            coverage: Coverage::Complete,
        }],
    };
    let captured = |alternative| CapturedValue {
        alternatives: vec![alternative],
        ..Default::default()
    };
    let old_cell = CellId::Projected(holder, FieldKey::Field(0));
    let exact = |cell| AddressSet::from_cells([cell], Coverage::Complete).with_singleton_proof();
    predecessor.publish_store(&TypedStore::replace_cells(
        exact(old_cell),
        captured(old.clone()),
    ));
    let keys = [FieldKey::Elem, FieldKey::MapKey];
    for key in keys {
        predecessor.publish_store(&TypedStore::Family {
            receivers: SmallSet::One(holder),
            coverage: Coverage::Complete,
            update: FamilyUpdate::Extend(
                key,
                FamilyMember {
                    value: captured(old.clone()),
                    at_most_once: true,
                },
            ),
        });
    }

    let local_ids = [LocalId(0), LocalId(1), LocalId(2), LocalId(3)];
    let view = OperationView {
        local_ids: &local_ids,
        local_indices: &Default::default(),
        local_mutable: &[true; 4],
        local_has_in_place_mutation_surface: &[false; 4],
        block_successors: &Default::default(),
        local_first_write_order: &[0; 4],
        acyclic_entry_block: None,
        entry_roots: None,
    };
    for candidates in [vec![holder], vec![holder, other]] {
        let candidate_cell = |holder| CellId::Projected(holder, FieldKey::Field(0));
        let singleton = candidates.len() == 1;
        let addresses = if singleton {
            exact(old_cell)
        } else {
            AddressSet::from_cells(
                candidates.iter().copied().map(candidate_cell),
                Coverage::Complete,
            )
        };
        let mut allocation = typed_test_allocation(holder, Coverage::Complete);
        allocation.value = CapturedValue::new(
            candidates
                .iter()
                .map(|&id| StoredValue { id, writable: true })
                .collect(),
            Vec::new(),
        );
        let entries = [
            allocation,
            EntryCapture {
                address: Some(addresses.clone()),
                ..Default::default()
            },
            EntryCapture {
                value: captured(old.clone()),
                ..Default::default()
            },
        ];
        for success in [false, true] {
            let scalar = |source| typed_test_value(ValueSource::Scalar(source));
            let mut post = typed::Post {
                results: vec![(0, scalar(ScalarSource::EntryValue(PortId(2))))],
                ..Default::default()
            };
            if success {
                post.cells.push((
                    CellPort::Terminal(PortId(1)),
                    CellPost::Replace(vec![Some(scalar(ScalarSource::Independent))]),
                ));
                post.families
                    .extend([CallField::Elem, CallField::MapKey].map(|selector| {
                        (
                            FamilyPort {
                                receiver: ObjectRef::Entry(PortId(0)),
                                selector,
                            },
                            FamilyPost::ReplaceAll(Vec::new()),
                        )
                    }));
            }
            let matched = typed_test_post(
                &typed_test_input(&predecessor, &entries),
                &typed_test_lane(vec![post]),
            );
            let mut typed = predecessor.clone();
            let destination = typed.resolve_cells(3);
            let actual = apply_captured_call_batch(
                view,
                CapturedCallBatch {
                    post: matched,
                    destinations: [CapturedDestination::Update {
                        actor: 3,
                        address: destination.clone(),
                    }]
                    .into_iter()
                    .collect(),
                    member_reads: Default::default(),
                    checkpoints: Vec::new(),
                    detachment: None,
                },
                [],
                1,
                &mut typed,
            )
            .unwrap();

            let mut inline = predecessor.clone();
            let mut expected = ValueObservations::default();
            if success {
                let value = captured(ValueAlt::plain(ValueKind::Scalar));
                let write = if singleton {
                    TypedStore::replace_cells(addresses.clone(), value)
                } else {
                    TypedStore::write_cells(addresses.clone(), value)
                };
                let mut receipt = inline.publish_store(&write);
                receipt.append(inline.publish_store(&TypedStore::reset_families(
                    candidates.clone(),
                    Coverage::Complete,
                    EntryFamilies::MapEntries,
                )));
                expected.publish(receipt);
            }
            expected.publish(
                inline.publish_store(
                    &TypedStore::receive_result(destination, captured(old.clone()), 3, false)
                        .with_explicit_slot_payload()
                        .with_slot_roots(RootSet::empty(4)),
                ),
            );
            assert_eq!(actual, expected);
            let result = CellId::Slot(WrapperId::current(3));
            assert_eq!(typed.value_cell(result), std::slice::from_ref(&old));
            for cell in [
                old_cell,
                candidate_cell(other),
                CellId::Projected(holder, keys[0]),
                CellId::Projected(holder, keys[1]),
            ] {
                assert_eq!(typed.value_cell(cell), inline.value_cell(cell));
                let carrier = Carrier::Cell(cell, CarrierValue::Scalar, old.deps.clone());
                assert_eq!(
                    actual.tail.definite_kills.contains(&carrier)
                        || actual
                            .splits
                            .iter()
                            .any(|(segment, _)| segment.definite_kills.contains(&carrier)),
                    cell != candidate_cell(other) && success && singleton,
                );
            }
        }
    }
}

#[test]
fn call_result_preserves_sharing_at_a_possible_whole_referent() {
    const WHOLE: usize = 0;
    const HOLDER: usize = 1;
    const RESULT: usize = 2;
    const OBSERVER: usize = 3;
    const WRITER: usize = 4;
    const LOCAL_COUNT: usize = 5;
    let mut state = BorrowState::new_uninitialized(LOCAL_COUNT);
    for slot in [WHOLE, HOLDER, RESULT, OBSERVER] {
        state.initialize_parameter(slot);
    }
    let old_whole = state.local_alloc_ids(WHOLE).0[0];
    state.bind_alloc_ids(OBSERVER, &[old_whole], false);
    let holder = state.local_alloc_ids(HOLDER).0[0];
    let field = FieldKey::Field(0);
    let old_field = state.alloc_child(holder, field);
    let result_parent = state.local_alloc_ids(RESULT).0[0];
    let result = state.alloc_child(result_parent, field);

    let mut projected_path = state.clone();
    set_link(&mut state, LOCAL_COUNT, WRITER, WHOLE, true);
    projected_path.set_binding(
        WRITER,
        BindingSpec::Projected {
            addresses: AddressSet::from_cells(
                [CellId::Projected(holder, field)],
                Coverage::Complete,
            ),
            origin: WrapperId::current(HOLDER),
            owner: Some(WrapperId::current(HOLDER)),
            writable: true,
            isolated: false,
            route_roots: roots(LOCAL_COUNT, &[HOLDER]),
        },
        RootSet::empty(LOCAL_COUNT),
        RootSet::empty(LOCAL_COUNT),
    );
    assert!(state.join_in_place(&projected_path));

    // The implicit whole-slot value must survive a possible receiving store.
    assert!(!state.has_layer_binding(WHOLE));
    let addresses = state.resolve_cells(WRITER);
    assert_eq!(
        addresses.cells(),
        &[slot(WHOLE), CellId::Projected(holder, field)]
    );
    assert_eq!(addresses.coverage, Coverage::Complete);
    assert_eq!(addresses.definite(), None);
    let store = TypedStore::receive_result(addresses, writable_value(result), WRITER, false)
        .with_slot_roots(roots(LOCAL_COUNT, &[RESULT]));
    state.publish_store(&store);

    assert_eq!(state.local_alloc_ids(WRITER).0, [result]);
    let (whole_ids, _) = state.local_alloc_ids(WHOLE);
    assert_eq!(whole_ids.len(), 2);
    assert!(!whole_ids.contains(&result_parent));
    for (slot, path, old) in [
        (WHOLE, &[][..], old_whole),
        (HOLDER, &[field][..], old_field),
    ] {
        let contents = state.resolve_alloc_path(slot, &[true; LOCAL_COUNT], path.iter().copied());
        assert!(contents.ids.contains(&old));
        assert!(contents.ids.contains(&result));
    }
    let mut observer = state.resolve_place_path(OBSERVER, &[true; LOCAL_COUNT], []);
    let mut writer = state.resolve_place_path(WHOLE, &[true; LOCAL_COUNT], []);
    state.load_place_content(&mut observer, &[true; LOCAL_COUNT], false);
    state.load_place_content(&mut writer, &[true; LOCAL_COUNT], false);
    assert!(
        overlap(
            &state,
            &footprint(&observer, PlaceUse::Read),
            &footprint(&writer, PlaceUse::Mutate { deep: false }),
        ) == Overlap::Yes,
        "a later mutation of the possible whole referent must still see the old live observer"
    );
}

#[test]
fn publication_distinguishes_identical_old_and_new_carriers() {
    use super::super::facts::{Carrier, CarrierValue, Demand};
    use super::super::observations::{
        ObservationBoundary, ObservationCheckpoint, ValueObservations,
    };
    use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::publication::PublicationCarriers;

    let (mut state, [receiver, holder, copy_holder]) = parameter_allocations::<3>();
    let cell = CellId::Projected(holder, FieldKey::Elem);
    let detached = CellId::Projected(copy_holder, FieldKey::Elem);
    let value = ValueAlt {
        kind: ValueKind::Scalar,
        deps: vec![ReceiverDependency::Lookup {
            entries: [receiver].into_iter().collect(),
            coverage: Coverage::Complete,
        }],
    };
    let captured = CapturedValue {
        alternatives: vec![value.clone()],
        ..Default::default()
    };
    for holder in [holder, copy_holder] {
        state.record_constructed_value(holder, FieldKey::Elem, &captured, true);
    }
    let carrier = |cell| Carrier::Cell(cell, CarrierValue::Scalar, value.deps.clone());
    let mut observations = ValueObservations::default();
    let checkpoint = |order| {
        ObservationBoundary::Checkpoint(ObservationCheckpoint {
            order,
            actor: None,
            span: None,
            candidates: Demand::default(),
            pending: Default::default(),
        })
    };

    let receipt = state.publish_family_members(
        &[holder],
        Coverage::Complete,
        FieldKey::Elem,
        Replacement::Must,
        &[
            crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::publication::FamilyMember {
                value: captured,
                at_most_once: true,
            },
        ],
    );
    observations.split(checkpoint(0));
    observations.publish(receipt);
    observations.split(checkpoint(1));
    observations.tail.read([carrier(cell), carrier(detached)]);

    let mut demand = Default::default();
    observations.backward(&mut demand, |checkpoint, demand| {
        assert!(demand.contains(&carrier(detached)));
        assert_eq!(demand.contains(&carrier(cell)), checkpoint.order == 1);
    });
    assert_eq!(demand.len(), 1);
    assert!(demand.contains(&carrier(detached)));

    let mut weak = PublicationCarriers::default();
    weak.record(
        cell,
        std::slice::from_ref(&value),
        cell,
        state.value_cell(cell),
        false,
    );
    assert!(weak.definite_old.is_empty() && weak.introduced.is_empty());
}

#[test]
fn fresh_call_stores_at_a_collapsed_entry_selector_are_not_singular() {
    use crate::compiler_frontend::analysis::borrow_checker::{
        diagnostics::BorrowDiagnostics, engine::BorrowChecker, transfer::BorrowTransferContext,
        transfer::transfer_block,
    };

    let source = "\
Holder = (items [I32])\n\
fill {rows ~[Holder] :\n\
    ~rows.push(Holder([1]))\n\
    ~rows.push(Holder([2]))\n\
}\n\
probe {rows ~[Holder]  -> I32:\n\
    fill(~rows)\n\
    return rows.length()\n\
}";
    let fixture = PreparedHirFixture::new(source);
    let module = &fixture.hir;
    let types = &module.type_environment;
    let projection = fixture.type_projection();
    let probe = module
        .functions
        .iter()
        .find(|function| {
            module
                .side_table
                .function_name_path(function.id)
                .and_then(|path| fixture.paths.component(path))
                .is_some_and(|name| fixture.strings.resolve(name) == "probe")
        })
        .expect("authored probe");
    let mut checker = BorrowChecker::new(
        module,
        types,
        &fixture.packages,
        &fixture.paths,
        &fixture.strings,
    )
    .with_type_projection(&projection);
    checker
        .build_public_call_summaries()
        .expect("summarize the two pushes");
    let blocks = checker.collect_reachable_blocks(probe).unwrap();
    let layout = checker.build_function_layout(probe, &blocks).unwrap();
    #[cfg(feature = "detailed_timers")]
    let _timing_lock = crate::timing::lock_instrumentation_tests();
    #[cfg(feature = "detailed_timers")]
    let (session, module_key) = {
        use crate::timing::{
            TimingBoundaryKind, register_timing_boundary, register_timing_module,
            start_benchmark_collection,
        };
        let session = start_benchmark_collection(true).unwrap();
        let boundary =
            register_timing_boundary(TimingBoundaryKind::MainProject, || "borrow".into());
        let module_key =
            register_timing_module(boundary, 0, "immediate call", 1, source.len() as u64);
        (session, module_key)
    };
    let context = BorrowTransferContext {
        external_package_registry: &fixture.packages,
        public_call_summaries: &checker.public_call_summaries,
        imported_call_summaries: &module.imported_call_summaries,
        callback_call_summaries: &module.callback_call_summaries,
        module_private_call_summaries: &module.module_private_call_summaries,
        generated_call_summaries: &module.generated_call_summaries,
        local_types: &checker.local_types,
        structs: &module.structs,
        choices: &module.choices,
        expressions: &module.expressions,
        call_operands: None,
        guard_selections: &module.side_table,
        retention_ports: None,
        scoped_operand_holders: None,
        type_environment: types,
        type_projection: fixture.type_projection(),
        diagnostics: BorrowDiagnostics::new(module, &fixture.paths, &fixture.strings),
        typed_call_cache: Default::default(),
        #[cfg(feature = "detailed_timers")]
        timing: Some(crate::compiler_frontend::analysis::borrow_checker::transfer::BorrowTiming {
            owner: crate::compiler_frontend::analysis::borrow_checker::transfer::BorrowTimingOwner::BaseConverge,
            context: Some(crate::timing::TimingContext::for_module(module_key)),
        }),
    };
    let mut state = BorrowState::new_uninitialized(layout.local_count());
    let rows = layout.index_of(probe.params[0]).unwrap();
    state.initialize_parameter(rows);
    let block = checker.block_by_id_or_error(probe.entry, probe.id).unwrap();
    let mut capture_only = state.clone();
    let mut stats =
        crate::compiler_frontend::analysis::borrow_checker::transfer::BlockTransferStats::default();
    let (statement, target, args, results) = block
        .statements
        .iter()
        .find_map(|statement| match &statement.kind {
            crate::compiler_frontend::hir::statements::HirStatementKind::Call {
                target: target @ crate::compiler_frontend::external_packages::CallTarget::Local(_),
                args,
                results,
            } => Some((statement, target, *args, results)),
            _ => None,
        })
        .expect("the authored fill call");
    crate::compiler_frontend::analysis::borrow_checker::transfer::access::call::transfer_immediate_call(
        &mut crate::compiler_frontend::analysis::borrow_checker::transfer::access::CallTransferContext::new(
            &context,
            crate::compiler_frontend::analysis::borrow_checker::transfer::OperationView::from_layout(&layout),
            &mut capture_only,
            block.id,
            layout.statement_order_or_unknown(statement.id),
            None,
            &mut stats,
            None,
        ),
        target,
        context.expressions.values(args),
        results,
        None,
    )
    .expect("capture and publish the append without a validation sink");
    #[cfg(feature = "detailed_timers")]
    {
        use crate::timing::TimingMetric;
        let snapshot = session.finish();
        let module = snapshot
            .modules
            .iter()
            .find(|module| module.key == module_key)
            .unwrap();
        let samples = |metric| {
            module
                .timings
                .iter()
                .find(|row| row.metric == metric)
                .unwrap()
                .samples
        };
        assert_eq!(samples(TimingMetric::FrontendBorrowConvergePublication), 1);
        assert_eq!(samples(TimingMetric::FrontendGeneratedBorrowPublication), 0);
    }
    assert_eq!(stats.conflicts_checked, 0);
    assert!(stats.statement_facts.is_empty());
    transfer_block(
        &context,
        &layout,
        block,
        &mut state,
        &mut crate::compiler_frontend::analysis::borrow_checker::transfer::facts::ValueFactBuffer::new(layout.local_count()),
        true,
    )
    .expect("transfer the authored append");
    let (root_ids, _) = state.local_alloc_ids(rows);
    let [holder] = root_ids.as_slice() else {
        panic!("the incoming rows must have one root");
    };
    let original_element = state.alloc_child(*holder, FieldKey::Elem);
    let values = state
        .resolve_alloc_path(rows, &layout.local_mutable, [FieldKey::Elem])
        .ids;
    assert_eq!(
        capture_only
            .resolve_alloc_path(rows, &layout.local_mutable, [FieldKey::Elem])
            .ids,
        values,
    );
    let appended: Vec<_> = values
        .into_iter()
        .filter(|&id| id != original_element)
        .collect();
    assert!(
        !appended.is_empty(),
        "the published store must install its fresh allocations"
    );
    assert!(appended.into_iter().all(|id| !state.alloc_singular(id)));
}

#[test]
fn ordered_scalar_receiver_uses_rekeyed_predecessor_not_reused_outcome_slot() {
    use super::super::OperationView;
    use super::{
        CapturedCallBatch, CapturedDestination, ORDERED_SCALAR_TRACE, OrderedScalar,
        OrderedScalarStep, apply_captured_call_batch,
    };
    use crate::compiler_frontend::hir::ids::LocalId;

    let (mut predecessor, [holder, dependency]) = parameter_allocations::<2>();
    let view = OperationView {
        local_ids: &[LocalId(0), LocalId(1)],
        local_indices: &Default::default(),
        local_mutable: &[true; 2],
        local_has_in_place_mutation_surface: &[false; 2],
        block_successors: &Default::default(),
        local_first_write_order: &[0; 2],
        acyclic_entry_block: None,
        entry_roots: None,
    };
    let old_cell = CellId::Projected(holder, FieldKey::Field(0));
    let address = AddressSet::from_cells([old_cell], Coverage::Complete).with_singleton_proof();
    let dependent = ValueAlt {
        kind: ValueKind::Scalar,
        deps: vec![ReceiverDependency::Lookup {
            entries: SmallSet::One(dependency),
            coverage: Coverage::Complete,
        }],
    };
    predecessor.publish_store(&TypedStore::replace_cells(
        address.clone(),
        CapturedValue {
            alternatives: vec![dependent.clone()],
            ..Default::default()
        },
    ));
    let step = typed::PortId(0);
    let post = CapturedPost {
        edits: vec![CapturedEdit::OrderedScalar(Box::new(OrderedScalar {
            steps: [address.clone(), address]
                .into_iter()
                .map(|address| OrderedScalarStep {
                    address,
                    port: step,
                })
                .collect(),
            replace: Replacement::Must,
        }))],
        ..Default::default()
    };
    ORDERED_SCALAR_TRACE.with(|trace| *trace.borrow_mut() = Some(Vec::new()));
    let observations = apply_captured_call_batch(
        view,
        CapturedCallBatch {
            post,
            destinations: std::iter::empty::<CapturedDestination>().collect(),
            member_reads: Default::default(),
            checkpoints: Vec::new(),
            detachment: None,
        },
        [0],
        1,
        &mut predecessor,
    )
    .unwrap();
    let retired = predecessor.remap_retired_alloc_id(holder, 1, |local| local == 0);
    let exit_cell = CellId::Projected(retired, FieldKey::Field(0));
    assert_ne!(exit_cell, old_cell);
    assert_eq!(
        ORDERED_SCALAR_TRACE.with(|trace| trace.borrow_mut().take().unwrap()),
        [(step, Some(exit_cell)); 2]
    );
    assert!(predecessor.value_cell(old_cell).is_empty());
    assert!(predecessor.value_cell(exit_cell).contains(&dependent));
    assert!(
        predecessor
            .value_cell(exit_cell)
            .contains(&ValueAlt::plain(ValueKind::Scalar))
    );
    assert_eq!(
        observations.splits.len(),
        1,
        "only the carrier rekey crosses the boundary"
    );
}
