//! Native Invoke edge-local initialization and repeated-outcome retirement invariants.

use crate::compiler_frontend::analysis::borrow_checker::state::{
    BorrowState, CapturedValue, Coverage, LocalState, ReceiverDependency, StoredValue, ValueAlt,
    ValueKind,
    allocation_layer::identity::{CellId, FieldKey, WrapperId},
    allocation_layer::places::AddressSet,
    allocation_layer::publication::{EntryFamilies, FamilyMember, FamilyUpdate},
    layout::{FunctionLayout, FunctionLayoutInputs},
    roots::RootSet,
    store::TypedStore,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::facts::{Carrier, CarrierValue};
use crate::compiler_frontend::analysis::borrow_checker::types::LocalMode;
use crate::compiler_frontend::hir::ids::{BlockId, HirNodeId, LocalId};
use crate::compiler_frontend::hir::numeric::LoopStepFailureCause;
use crate::compiler_frontend::hir::terminators::{HirFallibleOperation, HirTerminator};

use crate::compiler_frontend::analysis::borrow_checker::transfer::OperationView;
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_opaque::CapturedUncertainty;
use crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::apply_captured_call_batch;
use crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::{
    CapturedCallBatch, CapturedDestination, CapturedDetachment, CapturedEdit, CapturedLane,
    CapturedPost, CapturedResult,
};

fn call_batch(post: CapturedPost, destinations: Vec<CapturedDestination>) -> CapturedCallBatch {
    CapturedCallBatch {
        post,
        destinations: destinations.into_iter().collect(),
        member_reads: Default::default(),
        checkpoints: Vec::new(),
        detachment: None,
    }
}

#[test]
fn reverse_postorder_consumes_only_stable_regions_around_a_loop() {
    use super::ForwardWorklist;
    use rustc_hash::FxHashMap;

    let [entry, header, body, back, exit, tail] =
        std::array::from_fn(|index| BlockId(index as u32));
    let successors: FxHashMap<_, _> = [
        (entry, vec![header]),
        (header, vec![body, exit]),
        (body, vec![back]),
        (back, vec![header]),
        (exit, vec![tail]),
        (tail, vec![]),
    ]
    .into_iter()
    .collect();
    let worklist = ForwardWorklist::new(entry, &successors);
    let revisitable_until = worklist.revisitable_until(&successors);
    let can_consume = |block| {
        let rank = worklist.ranks[&block];
        rank >= revisitable_until[rank]
    };
    for block in [entry, exit, tail] {
        assert!(can_consume(block));
    }
    for block in [header, body, back] {
        assert!(!can_consume(block));
    }
}

#[test]
fn invoke_replay_states_keep_arrival_order_and_reject_exact_duplicates() {
    use crate::compiler_frontend::analysis::borrow_checker::transfer::{ReplayState, ReplayStates};
    use std::rc::Rc;

    assert_eq!(size_of::<ReplayState<()>>(), size_of::<Rc<BorrowState>>());
    assert_eq!(
        size_of::<Option<ReplayState<()>>>(),
        size_of::<Rc<BorrowState>>()
    );

    let entry = BorrowState::new_uninitialized(5);
    let states: Vec<_> = (0..5)
        .map(|local| {
            let mut state = entry.clone();
            state.initialize_parameter(local);
            Rc::new(state)
        })
        .collect();
    for revisits in [false, true] {
        let mut replay = ReplayStates::<()>::default();
        for state in &states {
            assert!(replay.insert(Rc::clone(state).into(), revisits, ()));
            assert!(!replay.insert(Rc::new((**state).clone()).into(), revisits, ()));
        }
        if revisits {
            assert!(
                replay
                    .take_pending()
                    .into_iter()
                    .map(|branch| branch.state)
                    .eq(states.iter().cloned())
            );
            assert!(!replay.insert(Rc::new((*states[0]).clone()).into(), true, ()));
            assert!(replay.insert(Rc::new(entry.clone()).into(), true, ()));
            assert!(
                replay
                    .into_iter()
                    .map(|branch| branch.state)
                    .eq([Rc::new(entry.clone())])
            );
        } else {
            assert!(
                replay
                    .into_iter()
                    .map(|branch| branch.state)
                    .eq(states.iter().cloned())
            );
        }
    }
}

#[test]
fn replay_joins_the_alternatives_beyond_its_limit() {
    use crate::compiler_frontend::analysis::borrow_checker::transfer::ReplayStates;
    use std::rc::Rc;

    const LOCALS: usize = 40;
    let initialized = |locals: &[usize]| {
        let mut state = BorrowState::new_uninitialized(LOCALS);
        for &local in locals {
            state.initialize_parameter(local);
        }
        state
    };
    let mut replay = ReplayStates::<()>::default();
    for local in 0..LOCALS {
        replay.insert(Rc::new(initialized(&[local])).into(), false, ());
    }
    let states: Vec<_> = replay.into_iter().map(|branch| branch.state).collect();
    assert!(
        states.len() < LOCALS,
        "the alternatives must stop multiplying"
    );
    let (joined, exact) = states.split_last().unwrap();
    for (local, state) in exact.iter().enumerate() {
        assert_eq!(**state, initialized(&[local]));
    }
    for local in exact.len()..LOCALS {
        let mut covering = (**joined).clone();
        covering.join_in_place(&initialized(&[local]));
        assert_eq!(covering, **joined, "local {local} was dropped");
    }
}

#[test]
fn invoke_replay_requeues_only_new_presentations_of_the_same_state() {
    use crate::compiler_frontend::analysis::borrow_checker::transfer::{
        ReplayEntry, ReplayReach, ReplayState, ReplayStates,
    };
    use crate::compiler_frontend::public_call_summary::typed::{
        EntryPort, PortId,
        guard::{Guard, Predicate, ProjectionCongruence},
        lane::Lane,
    };
    use std::rc::Rc;

    let ports = [EntryPort::Terminal(0)];
    let congruence = ProjectionCongruence::new(&ports);
    let facts = congruence.close(&[]).unwrap();
    let entry = ReplayEntry::for_test(&facts, &congruence, &ports);
    let predicate = Predicate::Writable(PortId(0));
    let reach = |truth| {
        ReplayReach::Condition(Lane::guarded(
            Guard::new([(predicate, truth)]).unwrap(),
            Default::default(),
        ))
    };
    let mixed = reach(true).union(ReplayReach::unresolved(
        reach(false).possible_lane().unwrap().clone(),
    ));
    assert_eq!(mixed.permission_prefix(&ports, &congruence, None), Err(()));
    assert_eq!(
        entry
            .extend(&mixed, reach(true))
            .permission_prefix(&ports, &congruence, None),
        Ok(reach(true).possible_lane().cloned()),
        "an unresolved alternative must not hide the proof for the other arm",
    );
    let state = Rc::new(BorrowState::new_uninitialized(1));
    let branch = |reach| ReplayState {
        state: Rc::clone(&state),
        reach,
    };
    let mut replay = ReplayStates::default();
    assert!(replay.insert(branch(reach(true)), true, &entry));
    assert_eq!(
        replay.take_pending().into_iter().next().unwrap().reach,
        reach(true)
    );
    assert!(replay.insert(branch(ReplayReach::Any), true, &entry));
    assert_eq!(
        replay.take_pending().into_iter().next().unwrap().reach,
        reach(false)
    );
    assert!(!replay.insert(branch(reach(true)), true, &entry));
    assert!(!replay.insert(branch(reach(false)), true, &entry));

    let mut joined = ReplayStates::default();
    assert!(joined.insert(branch(reach(true)), false, &entry));
    assert!(joined.insert(branch(reach(false)), false, &entry));
    assert!(
        joined
            .into_iter()
            .map(|branch| branch.reach)
            .eq([ReplayReach::Any])
    );

    // A full queue must still schedule every reach of the state it is about to join.
    let distinct = |local| {
        let mut state = BorrowState::new_uninitialized(20);
        state.initialize_parameter(local);
        Rc::new(state)
    };
    let fill = |count| {
        let mut full = ReplayStates::default();
        for local in 0..count {
            full.insert(
                ReplayState {
                    state: distinct(local),
                    reach: reach(true),
                },
                false,
                &entry,
            );
        }
        full
    };
    let last = |reach| ReplayState {
        state: distinct(15),
        reach,
    };
    let mut full = fill(16);
    full.insert(last(reach(false)), false, &entry);
    assert!(
        full.into_iter()
            .any(|branch| branch == last(ReplayReach::Any))
    );

    let mut split = fill(15);
    split.insert(last(mixed.clone()), false, &entry);
    let scheduled = split
        .into_iter()
        .filter(|branch| branch.state == distinct(15))
        .map(|branch| branch.reach)
        .reduce(|left, right| left.union(right));
    assert_eq!(
        scheduled,
        Some(mixed),
        "neither half of a split reach may be lost"
    );

    let mut repeated = fill(16);
    assert!(!repeated.insert(
        ReplayState {
            state: distinct(3),
            reach: reach(true),
        },
        false,
        &entry,
    ));
    assert_eq!(repeated.into_iter().count(), 16, "a repeat joins nothing");
}

#[test]
fn replay_absorbs_unprocessed_any_and_keeps_processed_residuals_factored() {
    use crate::compiler_frontend::analysis::borrow_checker::transfer::{
        ReplayEntry, ReplayReach, ReplayState, ReplayStates,
    };
    use crate::compiler_frontend::public_call_summary::typed::{
        EntryPort, PortId,
        guard::{Guard, Predicate, ProjectionCongruence},
        lane::Lane,
    };
    use std::rc::Rc;

    for width in [4, 8, 12, 16] {
        let ports: Vec<_> = (0..2 * width).map(EntryPort::Terminal).collect();
        let congruence = ProjectionCongruence::new(&ports);
        let facts = congruence.close(&[]).unwrap();
        let entry = ReplayEntry::for_test(&facts, &congruence, &ports);
        let arm = |port| {
            Lane::guarded(
                Guard::new([(Predicate::Writable(PortId(port as u32)), true)]).unwrap(),
                Default::default(),
            )
        };
        // Interleaving the first and second arms makes a flat joint decision
        // diagram distinguish all subsets of the initial half of the tests.
        let narrow =
            Lane::compose_supports((0..width).map(|i| arm(i).union(&arm(i + width))).collect());
        let unresolved = entry.extend(
            &ReplayReach::Unknown,
            ReplayReach::from_lane(narrow.clone()),
        );
        let mut factors = 0;
        unresolved
            .possible_lane()
            .unwrap()
            .visit_factors(|_| factors += 1);
        assert_eq!(
            factors, width,
            "unresolved reach must keep its independent factors",
        );
        let refutes_first_factor = ReplayReach::guard(
            [0, width]
                .map(|port| (Predicate::Writable(PortId(port as u32)), false))
                .into_iter()
                .collect(),
        );
        assert!(entry.extend(&unresolved, refutes_first_factor).impossible());
        assert!(
            ReplayReach::Condition(Lane::Bottom)
                .union(unresolved.clone())
                .has_unknown(),
            "bottom does not prove any returning presentation",
        );
        assert_eq!(ReplayReach::Any.union(unresolved.clone()), ReplayReach::Any);
        let state = Rc::new(BorrowState::new_uninitialized(1));
        let branch = |reach| ReplayState {
            state: Rc::clone(&state),
            reach,
        };
        let mut unresolved_first = ReplayStates::default();
        assert!(unresolved_first.insert(branch(unresolved), true, &entry));
        let _ = unresolved_first.take_pending();
        assert!(
            unresolved_first.insert(branch(ReplayReach::from_lane(narrow.clone())), true, &entry,),
            "a necessary condition is not already proved reach",
        );
        let mut queued = ReplayStates::default();
        assert!(queued.insert(
            branch(ReplayReach::Condition(narrow.clone())),
            false,
            &entry
        ));
        assert!(queued.insert(branch(ReplayReach::Any), false, &entry));
        assert!(!queued.insert(
            branch(ReplayReach::Condition(narrow.clone())),
            false,
            &entry
        ));
        assert!(
            queued
                .into_iter()
                .map(|branch| branch.reach)
                .eq([ReplayReach::Any])
        );

        let mut processed = ReplayStates::default();
        assert!(processed.insert(branch(ReplayReach::Condition(narrow.clone())), true, &entry));
        assert!(
            processed
                .take_pending()
                .into_iter()
                .map(|branch| branch.reach)
                .eq([ReplayReach::Condition(narrow)])
        );
        assert!(processed.insert(branch(ReplayReach::Any), true, &entry));
        let residuals: Vec<_> = processed
            .take_pending()
            .into_iter()
            .map(|branch| {
                let ReplayReach::Condition(lane) = branch.reach else {
                    panic!("the residual must exclude the already processed reach");
                };
                lane
            })
            .collect();
        assert_eq!(residuals.len(), width, "width {width}");
        let mut factor_visits = 0;
        for residual in &residuals {
            residual.visit_factors(|_| factor_visits += 1);
        }
        assert_eq!(factor_visits, width * (width + 1) / 2, "width {width}");
        for missing in (0..width).map(Some).chain([None]) {
            for second_arm in [false, true] {
                let hits = residuals
                    .iter()
                    .filter(|residual| {
                        residual
                            .for_presentation(|predicate| {
                                let Predicate::Writable(PortId(port)) = predicate else {
                                    unreachable!();
                                };
                                let port = port as usize;
                                Some(port % width) != missing && (port >= width) == second_arm
                            })
                            .is_some()
                    })
                    .count();
                assert_eq!(hits, usize::from(missing.is_some()), "width {width}");
            }
        }
        assert!(!processed.insert(branch(ReplayReach::Any), true, &entry));
    }
}

#[test]
fn retirement_skips_carrier_snapshot_only_when_the_carrier_is_unchanged() {
    use crate::compiler_frontend::analysis::borrow_checker::state::SmallSet;
    use crate::compiler_frontend::analysis::borrow_checker::transfer::observations::ValueObservations;

    let mut entry = BorrowState::new_uninitialized(3);
    for index in 0..3 {
        entry.initialize_parameter(index);
    }
    let holder = entry.local_alloc_ids(0).0[0];
    let cell = CellId::Slot(WrapperId::current(2));
    entry.publish_store(
        &TypedStore::replace_cells(
            AddressSet::from_cells([cell], Coverage::Complete).with_singleton_proof(),
            CapturedValue {
                alternatives: vec![ValueAlt {
                    kind: ValueKind::Scalar,
                    deps: vec![ReceiverDependency::Lookup {
                        entries: SmallSet::One(holder),
                        coverage: Coverage::Complete,
                    }],
                }],
                ..Default::default()
            },
        )
        .with_explicit_slot_payload(),
    );

    for (target, binding, changes_carrier) in [(1, true, false), (0, false, true), (2, true, true)]
    {
        let mut state = entry.clone();
        let mut full = ValueObservations::default();
        let mut gated = ValueObservations::default();
        let full_before = full.before_rekey(&state);
        let gated_before = gated.before_retirement(&state, target, binding);
        assert_eq!(full_before.len(), 1);
        assert_eq!(gated_before.is_empty(), !changes_carrier);
        let retirement = if binding {
            state.retire_binding_allocation(target, 1)
        } else {
            state.retire_slot_value(target, 1)
        };
        full.after_retirement(full_before, &state, retirement);
        gated.after_retirement(gated_before, &state, retirement);
        assert_eq!(gated, full);
        assert_eq!(gated.is_empty(), !changes_carrier);
    }
}

#[cfg(feature = "detailed_timers")]
#[test]
fn selected_invoke_outcome_records_one_attributed_publication() {
    use super::{BorrowCheckReport, BorrowChecker};
    use crate::compiler_frontend::analysis::borrow_checker::{BorrowTiming, BorrowTimingOwner};
    use crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture;
    use crate::timing::{
        TimingBoundaryKind, TimingContext, TimingMetric, register_timing_boundary,
        register_timing_module, start_benchmark_collection,
    };

    let _timing_lock = crate::timing::lock_instrumentation_tests();
    for (body, is_success, timing_owner, measured, other) in [
        (
            "return 1",
            true,
            BorrowTimingOwner::BaseConverge,
            TimingMetric::FrontendBorrowConvergePublication,
            TimingMetric::FrontendGeneratedBorrowPublication,
        ),
        (
            "return! Error(\"missing\")",
            false,
            BorrowTimingOwner::GeneratedRecheck,
            TimingMetric::FrontendGeneratedBorrowPublication,
            TimingMetric::FrontendBorrowConvergePublication,
        ),
    ] {
        let source = format!(
            "sample {{  -> I32, Error!:\n    {body}\n}}\n\
             probe {{  -> I32:\n    return sample() catch then 0\n}}"
        );
        let fixture = PreparedHirFixture::new(&source);
        let module = &fixture.hir;
        let mut checker = BorrowChecker::new(
            module,
            &module.type_environment,
            &fixture.packages,
            &fixture.paths,
            &fixture.strings,
        )
        .with_type_projection(&fixture.type_projection());
        checker.build_public_call_summaries().unwrap();
        let (probe_index, probe) = module
            .functions
            .iter()
            .enumerate()
            .find(|(_, function)| {
                module
                    .side_table
                    .function_name_path(function.id)
                    .and_then(|path| fixture.paths.component(path))
                    .is_some_and(|component| fixture.strings.resolve(component) == "probe")
            })
            .unwrap();
        let (success, error) = checker
            .collect_reachable_blocks(probe)
            .unwrap()
            .into_iter()
            .find_map(|id| {
                match &checker
                    .block_by_id_or_error(id, probe.id)
                    .unwrap()
                    .terminator
                {
                    HirTerminator::Invoke {
                        success, failure, ..
                    } => Some((*success, *failure)),
                    _ => None,
                }
            })
            .expect("the explicitly fallible call must lower to Invoke");

        let session = start_benchmark_collection(true).unwrap();
        let boundary =
            register_timing_boundary(TimingBoundaryKind::MainProject, || "borrow".into());
        let module_key = register_timing_module(boundary, 0, "invoke", 1, source.len() as u64);
        let checker = checker.with_timing(Some(BorrowTiming {
            owner: timing_owner,
            context: Some(TimingContext::for_module(module_key)),
        }));
        let mut report = BorrowCheckReport::default();
        checker.analyze_function(probe_index, &mut report).unwrap();
        assert_eq!(
            report.analysis.block_entry_states.contains_key(&success),
            is_success
        );
        assert_eq!(
            report.analysis.block_entry_states.contains_key(&error),
            !is_success
        );

        let snapshot = session.finish();
        let timing = snapshot
            .modules
            .iter()
            .find(|module| module.key == module_key)
            .unwrap();
        let samples = |metric| {
            timing
                .timings
                .iter()
                .find(|row| row.metric == metric)
                .unwrap()
                .samples
        };
        assert_eq!(
            samples(measured),
            1,
            "only the reached typed outcome publishes: {body}"
        );
        assert_eq!(
            samples(other),
            0,
            "the active stage owns the publication: {body}"
        );
    }
}

#[test]
fn typed_invoke_retires_both_outcomes_and_rebases_retained_entry_cell() {
    use crate::compiler_frontend::analysis::borrow_checker::state::{
        SmallSet, allocation_layer::bindings::BindingSpec,
    };
    let (layout, _) = invoke_fixture(5);
    let view = OperationView::from_layout(&layout);
    let mut predecessor = BorrowState::new_uninitialized(5);
    for index in 0..5 {
        predecessor.initialize_parameter(index);
    }
    let receiver = predecessor.local_alloc_ids(0).0[0];
    let old_value = ValueAlt {
        kind: ValueKind::Scalar,
        deps: vec![ReceiverDependency::Lookup {
            entries: SmallSet::One(receiver),
            coverage: Coverage::Complete,
        }],
    };
    let old_slot = CellId::Slot(WrapperId::current(1));
    predecessor.publish_store(
        &TypedStore::replace_cells(
            AddressSet::from_cells([old_slot], Coverage::Complete).with_singleton_proof(),
            CapturedValue {
                alternatives: vec![old_value.clone()],
                ..Default::default()
            },
        )
        .with_explicit_slot_payload(),
    );
    predecessor.initialize_entry_binding(
        3,
        BindingSpec::Link {
            source: WrapperId::current(1),
            writable: false,
        },
    );

    for result in [1, 2] {
        let mut edge = predecessor.clone();
        let target = CellId::Projected(receiver, FieldKey::Field(9));
        let write = TypedStore::replace_cells(
            AddressSet::from_cells([target], Coverage::Complete).with_singleton_proof(),
            CapturedValue {
                alternatives: edge.value_cell(old_slot).to_vec(),
                ..Default::default()
            },
        );
        let post = CapturedPost {
            edits: vec![CapturedEdit::Cell(write)],
            results: vec![CapturedResult {
                slot: 0,
                value: CapturedValue {
                    alternatives: vec![ValueAlt::plain(ValueKind::Scalar)],
                    ..Default::default()
                },
                roots: None,
                derivation: None,
                explicit_slot_payload: true,
            }],
            ..Default::default()
        };
        apply_captured_call_batch(
            view,
            call_batch(post, vec![CapturedDestination::Define(result)]),
            [1, 2],
            1,
            &mut edge,
        )
        .unwrap();

        let held = edge.resolve_cells(3);
        assert_eq!(held.cells().len(), 1);
        assert_ne!(held.cells()[0], old_slot);
        assert_eq!(
            edge.value_cell(held.cells()[0]),
            std::slice::from_ref(&old_value)
        );
        assert_eq!(edge.value_cell(target), std::slice::from_ref(&old_value));
        assert_eq!(
            edge.value_cell(CellId::Slot(WrapperId::current(result))),
            &[ValueAlt::plain(ValueKind::Scalar)]
        );
        assert_eq!(
            edge.binding_mode(if result == 1 { 2 } else { 1 }),
            LocalMode::UNINIT
        );
    }
}

#[test]
fn typed_receiving_preserves_each_selected_write_result_tuple() {
    use crate::compiler_frontend::analysis::borrow_checker::state::SmallSet;
    let (layout, _) = invoke_fixture(3);
    let view = OperationView::from_layout(&layout);
    let mut predecessor = BorrowState::new_uninitialized(3);
    predecessor.initialize_parameter(0);
    let holder = predecessor.local_alloc_ids(0).0[0];
    let field = CellId::Projected(holder, FieldKey::Field(0));
    let receiver = CellId::Slot(WrapperId::current(1));
    let plain = ValueAlt::plain(ValueKind::Scalar);
    let dependent = ValueAlt {
        kind: ValueKind::Scalar,
        deps: vec![ReceiverDependency::Lookup {
            entries: SmallSet::One(holder),
            coverage: Coverage::Complete,
        }],
    };
    let capture = |value: &ValueAlt| CapturedValue {
        alternatives: vec![value.clone()],
        ..Default::default()
    };
    for (stored, returned) in [(&dependent, &plain), (&plain, &dependent)] {
        let post = CapturedPost {
            edits: vec![CapturedEdit::Cell(TypedStore::replace_cells(
                AddressSet::from_cells([field], Coverage::Complete).with_singleton_proof(),
                capture(stored),
            ))],
            results: vec![CapturedResult {
                slot: 0,
                value: capture(returned),
                roots: None,
                derivation: None,
                explicit_slot_payload: true,
            }],
            ..Default::default()
        };
        let mut edge = predecessor.clone();
        apply_captured_call_batch(
            view,
            call_batch(post, vec![CapturedDestination::Define(1)]),
            [1, 2],
            1,
            &mut edge,
        )
        .unwrap();
        assert_eq!(edge.value_cell(field), std::slice::from_ref(stored));
        assert_eq!(edge.value_cell(receiver), std::slice::from_ref(returned));
    }
}

#[test]
fn typed_strong_write_kills_old_carrier_but_unresolved_suffix_preserves_it() {
    use crate::compiler_frontend::analysis::borrow_checker::state::SmallSet;
    let (layout, _) = invoke_fixture(1);
    let view = OperationView::from_layout(&layout);
    let mut predecessor = BorrowState::new_uninitialized(1);
    predecessor.initialize_parameter(0);
    let holder = predecessor.local_alloc_ids(0).0[0];
    let cell = CellId::Projected(holder, FieldKey::Field(3));
    let old = ValueAlt {
        kind: ValueKind::Scalar,
        deps: vec![ReceiverDependency::Lookup {
            entries: SmallSet::One(holder),
            coverage: Coverage::Complete,
        }],
    };
    let store = |value: ValueAlt| {
        TypedStore::replace_cells(
            AddressSet::from_cells([cell], Coverage::Complete).with_singleton_proof(),
            CapturedValue {
                alternatives: vec![value],
                ..Default::default()
            },
        )
    };
    predecessor.publish_store(&store(old.clone()));
    let plain = ValueAlt::plain(ValueKind::Scalar);
    for (replace, unresolved) in [(true, false), (false, false), (true, true)] {
        let mut edge = predecessor.clone();
        let mut post = CapturedPost::default();
        let write = if replace {
            store(plain.clone())
        } else {
            TypedStore::write_cells(
                AddressSet::from_cells([cell], Coverage::Complete).with_singleton_proof(),
                CapturedValue {
                    alternatives: vec![plain.clone()],
                    ..Default::default()
                },
            )
        };
        let edit = CapturedEdit::Cell(write);
        if unresolved {
            post.uncertainty = Some(Box::new(CapturedUncertainty {
                edits: vec![edit],
                ..Default::default()
            }));
        } else {
            post.edits.push(edit);
        }
        let observations =
            apply_captured_call_batch(view, call_batch(post, Vec::new()), [], 1, &mut edge)
                .unwrap();
        assert!(edge.value_cell(cell).contains(&plain));
        let killed = replace && !unresolved;
        assert_eq!(edge.value_cell(cell).contains(&old), !killed);
        let old_carrier = Carrier::Cell(cell, CarrierValue::Scalar, old.deps.clone());
        assert_eq!(
            observations.tail.definite_kills.contains(&old_carrier)
                || observations
                    .splits
                    .iter()
                    .any(|(segment, _)| segment.definite_kills.contains(&old_carrier)),
            killed,
        );
    }
}

#[test]
fn mixed_lane_unknown_starts_at_its_own_prefix() {
    let (layout, _) = invoke_fixture(5);
    let view = OperationView::from_layout(&layout);
    let mut predecessor = BorrowState::new_uninitialized(5);
    for index in 0..5 {
        predecessor.initialize_parameter(index);
    }
    let [holder, old, success, error, suffix] =
        std::array::from_fn(|index| predecessor.local_alloc_ids(index).0[0]);
    let inside = FieldKey::Field(0);
    let outside = FieldKey::Field(1);
    let stored = |id| StoredValue { id, writable: true };
    let replace = |key, id| {
        CapturedEdit::Cell(TypedStore::replace_cells(
            AddressSet::from_cells([CellId::Projected(holder, key)], Coverage::Complete)
                .with_singleton_proof(),
            CapturedValue::new(vec![stored(id)], Vec::new()),
        ))
    };
    for key in [inside, outside] {
        let CapturedEdit::Cell(store) = replace(key, old) else {
            unreachable!()
        };
        predecessor.publish_store(&store);
    }

    for order in [[success, error], [error, success]] {
        for prefix in order {
            let mut edge = predecessor.clone();
            let post = CapturedPost {
                edits: vec![replace(inside, prefix), replace(outside, prefix)],
                uncertainty: Some(Box::new(CapturedUncertainty {
                    edits: vec![replace(inside, suffix)],
                    ..Default::default()
                })),
                ..Default::default()
            };
            apply_captured_call_batch(view, call_batch(post, Vec::new()), [], 1, &mut edge)
                .unwrap();
            assert_eq!(
                edge.resolve_alloc_path(0, &[true; 5], [outside]).ids,
                [prefix]
            );
            let values = edge.resolve_alloc_path(0, &[true; 5], [inside]).ids;
            assert_eq!(values.len(), 2);
            assert!(values.contains(&prefix) && values.contains(&suffix));
        }
    }
}

#[test]
fn family_replacement_replays_clear_only_and_refill_in_both_lane_orders() {
    use crate::compiler_frontend::analysis::borrow_checker::state::SmallSet;
    use crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_capture::EntryCapture;
    use crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_match::{
        ExplicitMatchInput, match_typed_lane,
    };
    use crate::compiler_frontend::datatypes::ids::TypeId;
    use crate::compiler_frontend::public_call_summary::{
        CallField,
        typed::{
            FamilyPort, FamilyPost, ObjectRef, Occurrence, PathAccess, PortId, Post, ScalarSource,
            SupportId, ValueRef, ValueSource,
            lane::{Component, Lane, Product},
        },
    };

    let (layout, _) = invoke_fixture(4);
    let view = OperationView::from_layout(&layout);
    let mut predecessor = BorrowState::new_uninitialized(4);
    for local in 0..4 {
        predecessor.initialize_parameter(local);
    }
    let [holder, old_source, new_source, another] =
        std::array::from_fn(|local| predecessor.local_alloc_ids(local).0[0]);
    let alternative = |source| ValueAlt {
        kind: ValueKind::Scalar,
        deps: vec![ReceiverDependency::Lookup {
            entries: SmallSet::One(source),
            coverage: Coverage::Complete,
        }],
    };
    let old = alternative(old_source);
    let new = alternative(new_source);
    let capture = |value: ValueAlt| CapturedValue {
        alternatives: vec![value],
        ..Default::default()
    };
    let selectors = [
        (CallField::Elem, FieldKey::Elem),
        (CallField::MapKey, FieldKey::MapKey),
    ];
    for (_, key) in selectors {
        for receiver in [holder, old_source] {
            predecessor.publish_store(&TypedStore::Family {
                receivers: SmallSet::One(receiver),
                coverage: Coverage::Complete,
                update: FamilyUpdate::Extend(
                    key,
                    FamilyMember {
                        value: capture(old.clone()),
                        at_most_once: true,
                    },
                ),
            });
        }
    }
    let value = ValueRef {
        source: ValueSource::Scalar(ScalarSource::EntryValue(PortId(1))),
        access: PathAccess {
            restriction: None,
            derived_from: None,
        },
        dependencies: Vec::new(),
    };
    let lanes = [false, true].map(|success| {
        Lane::Returning(
            Product::new(vec![Component {
                support: SupportId(0),
                alternatives: vec![Post {
                    families: selectors
                        .into_iter()
                        .map(|(selector, _)| {
                            (
                                FamilyPort {
                                    receiver: ObjectRef::Entry(PortId(0)),
                                    selector,
                                },
                                FamilyPost::ReplaceAll(
                                    success
                                        .then(|| (value.clone(), Occurrence::AtMostOnce))
                                        .into_iter()
                                        .collect(),
                                ),
                            )
                        })
                        .collect(),
                    ..Default::default()
                }],
            }])
            .unwrap(),
        )
    });
    for (receivers, coverage, strong) in [
        (vec![holder], Coverage::Complete, true),
        (vec![holder], Coverage::Partial, false),
        (vec![holder, another], Coverage::Complete, false),
    ] {
        let entries = [
            EntryCapture {
                ty: Some(TypeId(0)),
                writable: Some(true),
                value: CapturedValue::new(
                    receivers
                        .into_iter()
                        .map(|id| StoredValue { id, writable: true })
                        .collect(),
                    Vec::new(),
                ),
                allocation_coverage: Some(coverage),
                ..Default::default()
            },
            EntryCapture {
                value: capture(new.clone()),
                ..Default::default()
            },
        ];
        let input = ExplicitMatchInput {
            state: &predecessor,
            entries: &entries,
            retained: &[],
            uncertainty: &[],
        };
        for extract in [[0, 1], [1, 0]] {
            let [first, second] =
                extract.map(|lane| (lane, match_typed_lane(&input, &lanes[lane]).unwrap()));
            let mut batches = [first, second];
            batches.sort_by_key(|(lane, _)| *lane);
            for delivery in [[0, 1], [1, 0]] {
                for lane in delivery {
                    let mut replay = predecessor.clone();
                    let observations = apply_captured_call_batch(
                        view,
                        CapturedCallBatch {
                            post: batches[lane].1.clone(),
                            destinations: Default::default(),
                            member_reads: Default::default(),
                            checkpoints: Vec::new(),
                            detachment: None,
                        },
                        [],
                        1,
                        &mut replay,
                    )
                    .unwrap();
                    for (_, key) in selectors {
                        let cell = CellId::Projected(holder, key);
                        assert_eq!(replay.value_cell(cell).contains(&old), !strong);
                        assert_eq!(replay.value_cell(cell).contains(&new), lane == 1);
                        let carrier = Carrier::Cell(cell, CarrierValue::Scalar, old.deps.clone());
                        assert_eq!(
                            observations.tail.definite_kills.contains(&carrier)
                                || observations
                                    .splits
                                    .iter()
                                    .any(|(segment, _)| segment.definite_kills.contains(&carrier)),
                            strong
                        );
                        let unrelated = CellId::Projected(old_source, key);
                        assert_eq!(
                            replay.value_cell(unrelated),
                            predecessor.value_cell(unrelated)
                        );
                        let untouched =
                            Carrier::Cell(unrelated, CarrierValue::Scalar, old.deps.clone());
                        assert!(!observations.tail.definite_kills.contains(&untouched));
                        assert!(
                            observations
                                .splits
                                .iter()
                                .all(|(segment, _)| !segment.definite_kills.contains(&untouched))
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn typed_removal_reads_entry_member_and_detaches_after_receiving() {
    use crate::compiler_frontend::analysis::borrow_checker::state::{
        SmallSet,
        allocation_layer::publication::{FamilyMember, Replacement},
    };
    let (layout, _) = invoke_fixture(5);
    let view = OperationView::from_layout(&layout);
    let mut state = BorrowState::new_uninitialized(5);
    for index in 0..5 {
        state.initialize_parameter(index);
    }
    let holder = state.local_alloc_ids(0).0[0];
    let item_id = state.local_alloc_ids(3).0[0];
    let loan = state.local_alloc_ids(4).0[0];
    let item = StoredValue {
        id: item_id,
        writable: true,
    };
    let captured = CapturedValue {
        values: vec![item],
        alternatives: vec![ValueAlt {
            kind: ValueKind::Allocation(item),
            deps: vec![ReceiverDependency::Lookup {
                entries: SmallSet::One(loan),
                coverage: Coverage::Complete,
            }],
        }],
        ..Default::default()
    };
    state.publish_family_members(
        &[holder],
        Coverage::Complete,
        FieldKey::Elem,
        Replacement::Must,
        &[FamilyMember {
            value: captured.clone(),
            at_most_once: true,
        }],
    );
    let mut batch = call_batch(
        CapturedPost {
            results: vec![CapturedResult {
                slot: 0,
                value: captured,
                roots: None,
                derivation: None,
                explicit_slot_payload: true,
            }],
            ..Default::default()
        },
        vec![CapturedDestination::Define(1)],
    );
    batch.member_reads.insert(Carrier::Cell(
        CellId::Projected(holder, FieldKey::Elem),
        CarrierValue::Allocation(item_id),
        vec![ReceiverDependency::Lookup {
            entries: SmallSet::One(loan),
            coverage: Coverage::Complete,
        }],
    ));
    batch.detachment = Some(CapturedDetachment {
        holders: vec![holder],
        map: false,
        result: Some(0),
    });
    let observations = apply_captured_call_batch(view, batch, [1, 2], 1, &mut state).unwrap();
    assert!(observations.tail.upward_reads.iter().chain(
        observations.splits.iter().flat_map(|(segment, _)| segment.upward_reads.iter())
    ).any(|carrier| matches!(carrier, Carrier::Cell(CellId::Projected(id, FieldKey::Elem), _, _) if *id == holder)));
    assert_eq!(state.local_alloc_ids(1).0, [item_id]);
    assert_eq!(state.detached_holders(1).collect::<Vec<_>>(), [holder]);
    assert!(
        state
            .resolve_alloc_path(0, &[true; 5], [FieldKey::Elem])
            .ids
            .is_empty()
    );
}

#[test]
fn typed_receive_uses_predecessor_address_and_follows_callee_writes() {
    use crate::compiler_frontend::analysis::borrow_checker::state::{
        allocation_layer::bindings::BindingSpec, allocation_layer::publication::Replacement,
    };
    use crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::{
        BindingEdit, CapturedBinding,
    };
    let (layout, _) = invoke_fixture(5);
    let view = OperationView::from_layout(&layout);
    let mut state = BorrowState::new_uninitialized(5);
    for local in 0..5 {
        state.initialize_parameter(local);
    }
    let holder = state.local_alloc_ids(0).0[0];
    let initial = state.local_alloc_ids(2).0[0];
    let callee = state.local_alloc_ids(3).0[0];
    let received = state.local_alloc_ids(4).0[0];
    let first = FieldKey::Field(0);
    let second = FieldKey::Field(1);
    let address = |key| {
        AddressSet::from_cells([CellId::Projected(holder, key)], Coverage::Complete)
            .with_singleton_proof()
    };
    let stored = |id| StoredValue { id, writable: true };
    let capture = |id| CapturedValue::new(vec![stored(id)], Vec::new());
    for key in [first, second] {
        state.publish_store(&TypedStore::replace_cells(address(key), capture(initial)));
    }
    state.initialize_entry_binding(
        1,
        BindingSpec::Alias {
            addresses: address(first),
            route_roots: RootSet::empty(5),
        },
    );
    let update = CapturedDestination::Update {
        actor: 1,
        address: state.resolve_place_path(1, &[true; 5], []).address,
    };
    let post = CapturedPost {
        bindings: vec![CapturedBinding {
            target: WrapperId::current(1),
            update: BindingEdit::Projected {
                addresses: address(second),
                writable: true,
                origin: None,
            },
            replace: Replacement::Must,
            roots: None,
        }],
        edits: vec![CapturedEdit::Cell(TypedStore::replace_cells(
            address(first),
            capture(callee),
        ))],
        results: vec![CapturedResult {
            slot: 0,
            value: capture(received),
            roots: None,
            derivation: None,
            explicit_slot_payload: true,
        }],
        ..Default::default()
    };
    apply_captured_call_batch(view, call_batch(post, vec![update]), [], 1, &mut state).unwrap();
    assert_eq!(
        state.resolve_cells(1).cells(),
        &[CellId::Projected(holder, second)]
    );
    assert_eq!(
        state.resolve_alloc_path(0, &[true; 5], [first]).ids,
        [received]
    );
    assert_eq!(
        state.resolve_alloc_path(0, &[true; 5], [second]).ids,
        [initial]
    );
}

fn invoke_fixture(local_count: usize) -> (FunctionLayout, HirTerminator) {
    let layout = FunctionLayout::new(FunctionLayoutInputs {
        local_ids: (0..local_count as u32).map(LocalId).collect(),
        local_index_by_id: (0..local_count as u32).map(LocalId).zip(0..).collect(),
        local_mutable: vec![true; local_count],
        local_has_in_place_mutation_surface: vec![true; local_count],
        local_first_write_order: vec![0; local_count],
        local_last_use_order: vec![0; local_count],
        statement_order_by_id: Default::default(),
        terminator_order_by_block: Default::default(),
        block_local_max_use_order: Default::default(),
        block_successors: Default::default(),
        visible_locals_by_block: Default::default(),
        may_use_from_block: Default::default(),
        must_use_from_block: Default::default(),
        may_assign_from_block: Default::default(),
    });
    let terminator = HirTerminator::Invoke {
        id: HirNodeId(0),
        span: None,
        operation: HirFallibleOperation::LoopStepFailure {
            cause: LoopStepFailureCause::ZeroStep,
        },
        success: BlockId(1),
        success_results: vec![LocalId(1)],
        failure: BlockId(2),
        error_result: LocalId(2),
    };
    (layout, terminator)
}

fn native_call_batch(
    destination: usize,
    value: CapturedValue,
    roots: Option<RootSet>,
    stores: impl IntoIterator<Item = TypedStore>,
) -> CapturedCallBatch<CapturedLane> {
    CapturedCallBatch {
        post: CapturedLane::Single(CapturedPost {
            edits: stores.into_iter().map(CapturedEdit::Cell).collect(),
            results: vec![CapturedResult {
                slot: 0,
                value,
                roots,
                derivation: None,
                explicit_slot_payload: false,
            }],
            ..Default::default()
        }),
        destinations: [CapturedDestination::Define(destination)]
            .into_iter()
            .collect(),
        member_reads: Default::default(),
        checkpoints: Vec::new(),
        detachment: None,
    }
}
#[test]
fn native_result_publication_preserves_receipts_on_immediate_and_invoke_paths() {
    use crate::compiler_frontend::analysis::borrow_checker::state::SmallSet;
    use crate::compiler_frontend::analysis::borrow_checker::transfer::observations::ObservationBoundary;
    let (layout, _) = invoke_fixture(3);
    let view = OperationView::from_layout(&layout);
    for update in [false, true] {
        let mut predecessor = BorrowState::new_uninitialized(3);
        predecessor.initialize_parameter(0);
        if update {
            predecessor.initialize_parameter(1);
        }
        let cell = CellId::Slot(WrapperId::current(1));
        let dependency = ValueAlt {
            kind: ValueKind::Scalar,
            deps: vec![ReceiverDependency::Lookup {
                entries: SmallSet::One(predecessor.local_alloc_ids(0).0[0]),
                coverage: Coverage::Complete,
            }],
        };
        let mut batch = native_call_batch(
            1,
            CapturedValue {
                alternatives: vec![dependency.clone()],
                ..Default::default()
            },
            None,
            [],
        );
        if update {
            batch.destinations[0] = CapturedDestination::Update {
                actor: 1,
                address: predecessor.resolve_cells(1),
            };
        }
        let mut immediate = predecessor.clone();
        let immediate_receipts =
            apply_captured_call_batch(view, batch.clone(), [], 0, &mut immediate).unwrap();
        // An Invoke update writes through a captured address; that actor is
        // not one of the synthetic previous outcome bindings.
        let outcomes: &[usize] = if update { &[2] } else { &[1, 2] };
        let invoke_receipts =
            apply_captured_call_batch(view, batch, outcomes.iter().copied(), 0, &mut predecessor)
                .unwrap();
        assert_eq!(immediate, predecessor);
        assert_eq!(
            predecessor.value_cell(cell),
            std::slice::from_ref(&dependency)
        );
        assert_eq!(immediate_receipts, invoke_receipts);
        assert!(invoke_receipts.splits.iter().any(|(_, boundary)| {
            matches!(boundary, ObservationBoundary::Publication(introduced)
                if introduced.contains(&Carrier::Cell(cell, CarrierValue::Scalar, dependency.deps.clone())))
        }));
    }
}

#[test]
fn native_mixed_results_freeze_implicit_definition_before_receiving_update() {
    let (layout, _) = invoke_fixture(3);
    let view = OperationView::from_layout(&layout);
    let mut state = BorrowState::new_uninitialized(3);
    state.initialize_parameter(0);
    state.initialize_parameter(2);
    let initial = state.local_alloc_ids(0).0[0];
    let replacement = state.local_alloc_ids(2).0[0];
    let mut roots = RootSet::empty(3);
    roots.insert(0);
    let mut batch = native_call_batch(1, CapturedValue::default(), Some(roots), []);
    let CapturedLane::Single(post) = &mut batch.post else {
        unreachable!()
    };
    post.results[0].slot = 1;
    post.results.insert(
        0,
        CapturedResult {
            slot: 0,
            value: CapturedValue::fresh(replacement),
            roots: None,
            explicit_slot_payload: false,
            derivation: None,
        },
    );
    batch.destinations = [
        CapturedDestination::Update {
            actor: 0,
            address: state.resolve_cells(0),
        },
        CapturedDestination::Define(1),
    ]
    .into_iter()
    .collect();

    apply_captured_call_batch(view, batch, [], 1, &mut state).unwrap();

    let retired = state.remap_retired_alloc_id(initial, 1, |local| local == 0);
    assert_ne!(retired, initial);
    assert_eq!(
        state
            .retained_slot_payload(WrapperId::current(1), true)
            .unwrap()
            .collect::<Vec<_>>(),
        [ValueKind::Allocation(StoredValue {
            id: retired,
            writable: true,
        })]
    );
    assert_eq!(state.local_alloc_ids(0).0, [replacement]);
}

#[test]
fn native_update_uses_the_retained_call_wrapper_not_a_layout_local() {
    use crate::compiler_frontend::analysis::borrow_checker::state::{
        SmallSet,
        allocation_layer::bindings::{BindingAlt, BindingSpec, BindingTarget},
        allocation_layer::publication::Replacement,
    };
    let (layout, _) = invoke_fixture(2);
    let view = OperationView::from_layout(&layout);
    let mut state = BorrowState::new_uninitialized(2);
    state.initialize_parameter(1);
    let replacement = state.local_alloc_ids(1).0[0];
    let successors = Default::default();
    let initial = state.call_site_id(0, false, 0, false, BlockId(0), &successors);
    let wrapper = state.call_wrapper_id(0, false, 1, false, BlockId(0), &successors);
    assert!(wrapper.is_call_owned());
    assert!(wrapper.local >= layout.local_count());
    state.publish_captured_binding(
        wrapper,
        SmallSet::One(BindingAlt {
            target: BindingTarget::OwnSlot,
            origin: None,
            writable: true,
        }),
        Coverage::Complete,
        Default::default(),
        Replacement::Must,
        None,
    );
    let cell = CellId::Slot(wrapper);
    state.publish_store(
        &TypedStore::replace_cells(
            AddressSet::from_cells([cell], Coverage::Complete).with_singleton_proof(),
            CapturedValue::fresh(initial),
        )
        .with_explicit_slot_payload(),
    );
    state.initialize_entry_binding(
        0,
        BindingSpec::Link {
            source: wrapper,
            writable: true,
        },
    );
    let address = state.resolve_cells(0);
    assert_eq!(address.definite(), Some(cell));
    assert_eq!(state.local_alloc_ids(0).0, [initial]);
    let mut batch = native_call_batch(0, CapturedValue::fresh(replacement), None, []);
    batch.destinations[0] = CapturedDestination::Update { actor: 0, address };

    apply_captured_call_batch(view, batch, [], 1, &mut state).unwrap();

    assert_eq!(state.resolve_cells(0).definite(), Some(cell));
    assert_eq!(state.local_alloc_ids(0).0, [replacement]);
    assert_eq!(state.local_alloc_ids(1).0, [replacement]);
}

#[test]
fn invoke_edges_retire_both_previous_outcomes_before_selected_definitions() {
    let (layout, _) = invoke_fixture(3);
    let view = OperationView::from_layout(&layout);
    let mut output = BorrowState::new_uninitialized(3);
    output.initialize_parameter(0);
    let mut roots = RootSet::empty(3);
    roots.insert(0);
    output.update_local_state(1, LocalState::slot_from_value_roots(roots.clone()));
    output.update_local_state(2, LocalState::slot(3));

    let success_lane = native_call_batch(1, CapturedValue::default(), Some(roots), []);
    let error_lane = native_call_batch(2, CapturedValue::default(), None, []);
    let mut success = output.clone();
    apply_captured_call_batch(view, success_lane.clone(), [1, 2], 0, &mut success).unwrap();
    assert_eq!(success.binding_mode(2), LocalMode::UNINIT);
    assert!(success.binding(1).value_roots().contains(0));
    assert!(success.binding(2).value_roots().is_empty());

    // A following failure cannot observe the preceding successful iteration's payload.
    let mut failure = success;
    apply_captured_call_batch(view, error_lane, [1, 2], 0, &mut failure).unwrap();
    assert_eq!(failure.binding_mode(1), LocalMode::UNINIT);
    assert!(failure.binding(1).value_roots().is_empty());
    assert_eq!(failure.binding_mode(2), LocalMode::SLOT);
    assert!(failure.binding(2).value_roots().is_empty());

    // Returning to success similarly discards the preceding error.
    apply_captured_call_batch(view, success_lane, [1, 2], 0, &mut failure).unwrap();
    assert_eq!(failure.binding_mode(2), LocalMode::UNINIT);
    assert!(failure.binding(1).value_roots().contains(0));
}

#[test]
fn invoke_success_rebases_captures_through_reused_outcomes() {
    let (layout, _) = invoke_fixture(6);
    let view = OperationView::from_layout(&layout);
    let mut state = BorrowState::new_uninitialized(layout.local_count());
    for index in [0, 1, 2, 5] {
        state.initialize_parameter(index);
    }
    for (observer, outcome) in [(3, 1), (4, 2)] {
        let mut roots = RootSet::empty(layout.local_count());
        roots.insert(outcome);
        state.update_local_state(observer, LocalState::slot_from_value_roots(roots));
    }

    let holder = state.local_alloc_ids(0).0[0];
    let previous_success = state.local_alloc_ids(1).0[0];
    let previous_error = state.local_alloc_ids(2).0[0];
    let marker = state.local_alloc_ids(5).0[0];
    let marker_value = StoredValue {
        id: marker,
        writable: true,
    };
    let field = FieldKey::Field(0);
    let stored = FieldKey::Field(1);
    let contributed = FieldKey::Field(2);
    let previous_error_child = state.alloc_child(previous_error, field);
    state.record_constructed_value(
        previous_success,
        FieldKey::Elem,
        &CapturedValue::new(vec![marker_value], Vec::new()),
        true,
    );
    state.record_constructed_value(
        holder,
        FieldKey::Elem,
        &CapturedValue::new(vec![marker_value], Vec::new()),
        true,
    );

    let captured =
        |id, writable| CapturedValue::new(vec![StoredValue { id, writable }], Vec::new());
    let projected =
        |holder, key, coverage| AddressSet::from_cells([CellId::Projected(holder, key)], coverage);
    let success_lane = native_call_batch(
        1,
        captured(previous_error_child, false),
        None,
        [
            TypedStore::write_through(
                projected(previous_success, stored, Coverage::Complete),
                captured(previous_error_child, false),
                super::super::state::allocation_layer::publication::Replacement::May,
                1,
            ),
            TypedStore::write_cells(
                projected(holder, contributed, Coverage::Partial),
                captured(previous_success, true),
            ),
            TypedStore::reset_families(
                vec![previous_success],
                Coverage::Partial,
                EntryFamilies::Elements,
            ),
            TypedStore::reset_families(vec![holder], Coverage::Complete, EntryFamilies::Elements),
        ],
    );
    let error_only = FieldKey::Field(3);
    let previous_success_child = state.alloc_child(previous_success, field);
    let error_lane = native_call_batch(
        2,
        captured(previous_success_child, true),
        None,
        [TypedStore::write_through(
            projected(previous_error, error_only, Coverage::Complete),
            captured(previous_success_child, true),
            super::super::state::allocation_layer::publication::Replacement::May,
            2,
        )],
    );
    let mut failure = state.clone();
    apply_captured_call_batch(view, error_lane, [1, 2], 1, &mut failure).unwrap();
    let retired_success = failure.local_alloc_ids(3).0[0];
    assert_ne!(retired_success, previous_success);
    let retired_error = failure.local_alloc_ids(4).0[0];
    assert_ne!(retired_error, previous_error);
    let retired_success_child = failure.alloc_child(retired_success, field);
    assert_ne!(retired_success_child, previous_success_child);
    assert_eq!(failure.local_alloc_ids(2).0, [retired_success_child]);
    assert!(
        failure
            .resolve_alloc_path(4, &layout.local_mutable, [error_only])
            .ids
            .contains(&retired_success_child)
    );
    assert!(!failure.alloc_group_is_explicit(previous_error, error_only));
    assert!(!failure.alloc_group_is_explicit(retired_success, stored));
    assert!(!failure.alloc_group_is_explicit(holder, contributed));
    assert_eq!(
        failure
            .resolve_alloc_path(0, &layout.local_mutable, [FieldKey::Elem])
            .ids,
        [marker],
    );

    apply_captured_call_batch(view, success_lane, [1, 2], 1, &mut state).unwrap();
    let observed_error = state.resolve_alloc_path(4, &layout.local_mutable, [field]);
    let observed_store = state.resolve_alloc_path(3, &layout.local_mutable, [stored]);
    assert_ne!(observed_error.ids, [previous_error_child]);
    assert_eq!(state.local_alloc_ids(1).0, observed_error.ids);
    assert!(state.resolve_local_allocs(1).readonly);
    assert!(observed_store.ids.contains(&observed_error.ids[0]));
    assert!(
        observed_store
            .ids
            .contains(&state.alloc_child(retired_success, stored))
    );
    assert!(observed_store.readonly);
    assert!(!state.alloc_group_is_explicit(previous_success, stored));
    assert!(!state.alloc_group_is_explicit(retired_error, error_only));
    let contributed_values = state
        .resolve_alloc_path(0, &layout.local_mutable, [contributed])
        .ids;
    let lazy = state.alloc_child(holder, contributed);
    // A weak contribution adds the rebased referent without overwriting the entry field.
    assert_eq!(contributed_values.len(), 2);
    assert!(contributed_values.contains(&retired_success));
    assert!(contributed_values.contains(&lazy));
    assert!(!contributed_values.contains(&previous_success));
    // Removing from the retired summary cannot prove it emptied every instance.
    assert_eq!(
        state
            .resolve_alloc_path(3, &layout.local_mutable, [FieldKey::Elem])
            .ids,
        [marker],
    );
    assert!(
        state
            .resolve_alloc_path(0, &layout.local_mutable, [FieldKey::Elem])
            .ids
            .is_empty()
    );
}

#[test]
fn invoke_weak_cell_store_does_not_replace_a_new_outcome_slot() {
    let (layout, _) = invoke_fixture(4);
    let view = OperationView::from_layout(&layout);
    let mut state = BorrowState::new_uninitialized(layout.local_count());
    for slot in [0, 1, 3] {
        state.initialize_parameter(slot);
    }
    let marker = state.local_alloc_ids(0).0[0];
    let live_slot = state.local_alloc_ids(3).0[0];
    let success = native_call_batch(
        1,
        CapturedValue::default(),
        None,
        [TypedStore::write_cells(
            AddressSet::from_cells(
                [1, 3].map(|slot| CellId::Slot(WrapperId::current(slot))),
                Coverage::Complete,
            ),
            CapturedValue::new(
                vec![StoredValue {
                    id: marker,
                    writable: true,
                }],
                Vec::new(),
            ),
        )],
    );
    apply_captured_call_batch(view, success, [1, 2], 1, &mut state).unwrap();
    assert!(!state.local_alloc_ids(1).0.contains(&marker));
    let (live_contents, _) = state.local_alloc_ids(3);
    assert!(live_contents.contains(&marker));
    assert!(live_contents.contains(&live_slot));
}

#[test]
fn invoke_erase_clears_key_and_element_families_only_on_complete_success() {
    let (layout, _) = invoke_fixture(3);
    let view = OperationView::from_layout(&layout);
    let mut entry = BorrowState::new_uninitialized(layout.local_count());
    entry.initialize_parameter(0);
    let receiver = entry.local_alloc_ids(0).0[0];
    let keys = [FieldKey::Elem, FieldKey::MapKey];
    let old_members = keys.map(|key| {
        let id = entry.alloc_child(receiver, key);
        entry.record_constructed_value(
            receiver,
            key,
            &CapturedValue::new(vec![StoredValue { id, writable: true }], Vec::new()),
            true,
        );
        id
    });

    let lane = |coverage| {
        native_call_batch(
            1,
            CapturedValue::default(),
            None,
            [TypedStore::reset_families(
                vec![receiver],
                coverage,
                EntryFamilies::MapEntries,
            )],
        )
    };
    let failure_lane = native_call_batch(2, CapturedValue::default(), None, []);
    for (selected, erased) in [
        (lane(Coverage::Complete), true),
        (lane(Coverage::Partial), false),
        (failure_lane, false),
    ] {
        let mut state = entry.clone();
        apply_captured_call_batch(view, selected, [1, 2], 1, &mut state).unwrap();
        for (key, old) in keys.into_iter().zip(old_members) {
            let mut place = state.resolve_place_path(0, &layout.local_mutable, [key]);
            state.load_place_content(&mut place, &layout.local_mutable, false);
            let contents = place.content.expect("loaded receiver member").ids;
            if erased {
                assert!(contents.is_empty());
            } else {
                assert_eq!(contents, [old]);
            }
        }
    }
}

#[test]
fn invoke_success_observes_entry_member_and_rebases_lookup_payload() {
    let (layout, _) = invoke_fixture(3);
    let view = OperationView::from_layout(&layout);
    let mut entry = BorrowState::new_uninitialized(layout.local_count());
    entry.initialize_parameter(0);
    entry.initialize_parameter(1);
    let old_outcome = entry.local_alloc_ids(1).0[0];
    let receiver = entry.local_alloc_ids(0).0[0];
    let dependency = |id| ReceiverDependency::Lookup {
        entries: [id].into_iter().collect(),
        coverage: Coverage::Complete,
    };
    let member = CellId::Projected(old_outcome, FieldKey::Elem);
    let member_deps = vec![dependency(receiver)];
    entry.record_constructed_value(
        old_outcome,
        FieldKey::Elem,
        &CapturedValue {
            alternatives: vec![ValueAlt {
                kind: ValueKind::Scalar,
                deps: member_deps.clone(),
            }],
            ..Default::default()
        },
        true,
    );
    let observed = Carrier::Cell(member, CarrierValue::Scalar, member_deps.clone());
    let mut result_deps = member_deps;
    result_deps.push(dependency(old_outcome));
    let mut success = native_call_batch(
        1,
        CapturedValue {
            alternatives: vec![ValueAlt {
                kind: ValueKind::Scalar,
                deps: result_deps,
            }],
            ..Default::default()
        },
        None,
        [],
    );
    success.member_reads = [observed.clone()].into_iter().collect();
    let failure = native_call_batch(2, CapturedValue::default(), None, []);
    for (lane, succeeds) in [(success, true), (failure, false)] {
        let mut state = entry.clone();
        let summary = apply_captured_call_batch(view, lane, [1, 2], 7, &mut state).unwrap();
        let mut reads = Default::default();
        summary.backward(&mut reads, |_, _| {
            panic!("a lookup does not mutate its receiver")
        });
        assert_eq!(reads.contains(&observed), succeeds);
        let output = state.capture_jump_value(1, true, false);
        if succeeds {
            let payload = output.expect("success binds the dependent value");
            let rebased = state.remap_retired_alloc_id(old_outcome, 7, |local| local == 1);
            assert_ne!(rebased, old_outcome);
            assert_eq!(payload.alternatives.len(), 1);
            assert!(payload.alternatives[0].deps.contains(&dependency(receiver)));
            assert!(payload.alternatives[0].deps.contains(&dependency(rebased)));
        } else {
            assert!(output.is_none());
        }
    }
}

#[test]
fn held_operands_merge_by_outcome_and_survive_retirement() {
    use crate::compiler_frontend::analysis::borrow_checker::transfer::access::operand_index::HeldCallOperand;
    use crate::compiler_frontend::analysis::borrow_checker::transfer::access::overlap::{
        AccessFootprint, PlaceUse,
    };
    use crate::compiler_frontend::hir::statements::{CallOperandKey, CallOperandSiteId};
    let key = CallOperandKey {
        site: CallOperandSiteId(1),
        abi_slot: 0,
    };
    let held = || HeldCallOperand {
        key,
        access: Some(AccessFootprint::cells(
            AddressSet::from_cells([CellId::Slot(WrapperId::current(0))], Coverage::Complete),
            PlaceUse::Acquire,
        )),
        actor: Some(0),
        presentation: Some(WrapperId::current(0)),
        issue: None,
        start_order: 4,
    };
    let fresh = || {
        let mut state = BorrowState::new_uninitialized(2);
        state.initialize_parameter(0);
        state.hold_call_operand(held());
        state
    };
    let replay = |mut state: BorrowState, close: bool| {
        if close {
            state.close_call_operand_site(key.site);
        }
        state
    };
    for (close_success, close_failure) in
        [(false, false), (false, true), (true, false), (true, true)]
    {
        let entry = fresh();
        let mut success = replay(entry.clone(), close_success);
        let failure = replay(entry, close_failure);
        success.join_in_place(&failure);
        assert_eq!(
            success.held_call_operand(key).is_some(),
            !close_success && !close_failure,
            "{close_success}/{close_failure}",
        );
        assert_eq!(
            success.held_call_operands().count(),
            usize::from(!close_success || !close_failure),
            "{close_success}/{close_failure}",
        );
    }
    let mut retired = fresh();
    retired.retire_binding_allocation(0, 9);
    let held = retired
        .held_call_operand(key)
        .expect("retirement does not close");
    let prior = WrapperId::current(0).retired(|_| true);
    assert_eq!(held.presentation, Some(prior));
    assert_eq!(
        held.access.as_ref().unwrap().address.cells(),
        &[CellId::Slot(prior)]
    );
}
