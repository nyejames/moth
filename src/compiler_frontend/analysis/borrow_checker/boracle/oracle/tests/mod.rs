//! Focused invariants for the Boracle operational oracle.
//!
//! WHAT: builds compact validated normalized problems and checks concrete generations, holder
//!       coverage, capability intervals, projections, calls and deterministic traces.
//! WHY: these tests protect the independent runtime semantics before later path enumeration lands.

use super::super::super::problem::{
    AccessKind, AggregateField, Binding, BindingDestination, BindingId, BlockId, BorrowProblem,
    BorrowProblemParts, Call, CallArgument, CallEffect, CallId, CallResult, CallResultProvenance,
    CallResultUnknownReason, CfgBlock, CfgEdge, Event, EventId, EventKind, EventSource, KillReason,
    Loan, LoanId, OriginKind, Place, PlaceId, PointId, ProgramPoint, ProjectionElem, RebindValue,
    TerminatorEventKind, Use, UseId, UseKind, ValueOrigin, ValueOriginId,
};
#[cfg(feature = "boracle_campaign")]
mod campaign;
mod generator;
mod properties;
mod reducer;
use super::conflicts::{exercise_capabilities, find_interval_conflict};
use super::state::{
    CapabilityEndReason, CapabilitySource, DefinitionEventKind, DefinitionRole,
    DefinitionTransition, OracleState, PlaceIndex, RuntimeAccessTarget, RuntimePlaceState,
};
use super::traces::{TraceAccess, TraceEntry};
use super::{ExecutionTrace, OracleBounds, OracleLimitReason, OracleOutcome, execute_bounded};
use std::collections::{BTreeMap, BTreeSet};

use crate::compiler_frontend::compiler_errors::InfrastructureFailure;

#[test]
fn guard_selection_protects_replacement_but_not_a_sibling() {
    for replacement_before_observation in [false, true] {
        let mut fixture = Fixture::new(2);
        let subject = fixture.place(0, []);
        let tag = fixture.place(0, [ProjectionElem::Discriminant]);
        let sibling = fixture.place(0, [ProjectionElem::Field(0)]);
        let holder = fixture.place(1, []);
        fixture.fresh(subject);
        fixture.fresh(holder);
        let loan = fixture.loan_issue(tag, holder, AccessKind::Shared);
        fixture.parts.loans[loan.index()].origins = Box::new([]);
        fixture.access(sibling, UseKind::Write, false);
        if replacement_before_observation {
            fixture.access(subject, UseKind::Write, true);
        }
        let observation = fixture.access(holder, UseKind::SelectionObservation, false);
        fixture.parts.loans[loan.index()].uses = vec![observation].into_boxed_slice();
        if !replacement_before_observation {
            fixture.access(subject, UseKind::Write, true);
        }
        let problem = fixture.finish();
        let report = super::super::BoracleSolver::solve(&problem).unwrap();
        let outcome = run(problem);
        if replacement_before_observation {
            assert!(!report.loans.conflicts().is_empty());
            assert!(matches!(outcome, OracleOutcome::RuntimeConflict { .. }));
        } else {
            assert!(report.loans.conflicts().is_empty());
            assert!(matches!(outcome, OracleOutcome::CompleteSafe { .. }));
        }
    }
}

#[test]
fn guard_selection_ends_before_either_outcome() {
    let mut fixture = Fixture::new(2);
    let subject = fixture.place(0, []);
    let traversal = fixture.place(0, [ProjectionElem::Selection]);
    let holder = fixture.place(1, []);
    fixture.fresh(subject);
    fixture.fresh(holder);
    let loan = fixture.loan_issue(traversal, holder, AccessKind::Shared);
    fixture.parts.loans[loan.index()].origins = Box::new([]);
    let observation = fixture.access(holder, UseKind::SelectionObservation, false);
    fixture.parts.loans[loan.index()].uses = vec![observation].into_boxed_slice();
    fixture.branch([BlockId::new(1), BlockId::new(2)]);
    let entry = fixture.take_events();

    fixture.access(subject, UseKind::Write, true);
    fixture.terminator(TerminatorEventKind::Return);
    let success = fixture.take_events();
    fixture.access(subject, UseKind::Write, true);
    fixture.terminator(TerminatorEventKind::Return);
    let failure = fixture.take_events();
    let problem = fixture.finish_cfg(
        BTreeMap::from([
            (BlockId::new(0), entry),
            (BlockId::new(1), success),
            (BlockId::new(2), failure),
        ]),
        vec![
            CfgEdge::new(BlockId::new(0), BlockId::new(1)),
            CfgEdge::new(BlockId::new(0), BlockId::new(2)),
        ],
        BlockId::new(0),
        vec![BlockId::new(1), BlockId::new(2)],
    );
    assert!(
        super::super::BoracleSolver::solve(&problem)
            .unwrap()
            .loans
            .conflicts()
            .is_empty()
    );
    assert!(matches!(
        run(problem),
        OracleOutcome::CompleteSafe { executions: 2, .. }
    ));
}

#[test]
fn killed_selection_holder_is_fresh_on_loop_reentry() {
    let mut fixture = Fixture::new(2);
    let subject = fixture.place(0, []);
    let selection = fixture.place(0, [ProjectionElem::Selection]);
    let holder = fixture.place(1, []);
    fixture.fresh(subject);
    fixture.jump(BlockId::new(1));
    let entry = fixture.take_events();

    fixture.fresh(holder);
    let loan = fixture.loan_issue(selection, holder, AccessKind::Shared);
    fixture.parts.loans[loan.index()].origins = Box::new([]);
    let observation = fixture.access(holder, UseKind::SelectionObservation, false);
    fixture.parts.loans[loan.index()].uses = vec![observation].into_boxed_slice();
    fixture.loan_kill(loan);
    fixture.jump(BlockId::new(1));
    let body = fixture.take_events();
    fixture.terminator(TerminatorEventKind::Return);
    let exit = fixture.take_events();
    let problem = fixture.finish_cfg(
        BTreeMap::from([
            (BlockId::new(0), entry),
            (BlockId::new(1), body),
            (BlockId::new(2), exit),
        ]),
        vec![
            CfgEdge::new(BlockId::new(0), BlockId::new(1)),
            CfgEdge::new(BlockId::new(1), BlockId::new(1)),
        ],
        BlockId::new(0),
        vec![BlockId::new(2)],
    );
    assert!(matches!(
        execute_bounded(&problem, OracleBounds::new(8, 100, 2, 100))
            .expect("re-entered holder must not exercise the killed loan"),
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::BlockEntryBound { .. },
            ..
        }
    ));
}

#[test]
fn guard_selection_allows_a_disjoint_sibling_alias() {
    for shared_child in [false, true] {
        let mut fixture = Fixture::new(6);
        let subject = fixture.place(0, []);
        let traversal = fixture.place(0, [ProjectionElem::Selection]);
        let tag = fixture.place(0, [ProjectionElem::Discriminant]);
        let sibling = fixture.place(0, [ProjectionElem::Field(0)]);
        let selected = fixture.place(0, [ProjectionElem::Field(1)]);
        let sibling_alias = fixture.place(1, []);
        let sibling_member = fixture.place(1, [ProjectionElem::Field(0)]);
        let holder = fixture.place(2, []);
        let child = fixture.place(3, []);
        let selected_child = fixture.place(4, []);
        let member = fixture.place(5, []);
        fixture.fresh(member);
        fixture.aggregate(child, [(ProjectionElem::Field(0), member)]);
        fixture.fresh(selected_child);
        fixture.aggregate(
            subject,
            [
                (ProjectionElem::Field(0), child),
                (
                    ProjectionElem::Field(1),
                    if shared_child { child } else { selected_child },
                ),
            ],
        );
        fixture.alias(sibling_alias, sibling, AccessKind::Exclusive);
        fixture.fresh(holder);
        let traversal_loan = fixture.loan_issue(traversal, holder, AccessKind::Shared);
        let tag_loan = fixture.loan_issue(tag, holder, AccessKind::Shared);
        let capture_loan = fixture.loan_issue(selected, holder, AccessKind::Shared);
        for loan in [traversal_loan, tag_loan, capture_loan] {
            fixture.parts.loans[loan.index()].origins = Box::new([]);
        }
        fixture.access(sibling_member, UseKind::Write, false);
        let observation = fixture.access(holder, UseKind::SelectionObservation, false);
        for loan in [traversal_loan, tag_loan, capture_loan] {
            fixture.parts.loans[loan.index()].uses = vec![observation].into_boxed_slice();
        }
        let problem = fixture.finish();

        let report = super::super::BoracleSolver::solve(&problem).unwrap();
        let outcome = run(problem);
        if shared_child {
            assert!(!report.loans.conflicts().is_empty());
            assert!(matches!(outcome, OracleOutcome::RuntimeConflict { .. }));
        } else {
            assert!(report.loans.conflicts().is_empty());
            assert!(matches!(outcome, OracleOutcome::CompleteSafe { .. }));
        }
    }
}

#[test]
fn selected_record_detects_shared_member_through_write_and_activation() {
    for shared_member in [false, true] {
        for reserved_call in [false, true] {
            let mut fixture = Fixture::new(7);
            let root = fixture.place(0, []);
            let left = fixture.place(0, [ProjectionElem::Field(0)]);
            let selected = fixture.place(0, [ProjectionElem::Field(1)]);
            let left_alias = fixture.place(1, []);
            let member_access = fixture.place(1, [ProjectionElem::Field(0)]);
            let holder = fixture.place(2, []);
            let left_record = fixture.place(3, []);
            let selected_record = fixture.place(4, []);
            let first_member = fixture.place(5, []);
            let second_member = fixture.place(6, []);
            fixture.fresh(first_member);
            fixture.fresh(second_member);
            // Neither record's child projection is interned.
            fixture.aggregate(left_record, [(ProjectionElem::Field(0), first_member)]);
            fixture.aggregate(
                selected_record,
                [(
                    ProjectionElem::Field(0),
                    if shared_member {
                        first_member
                    } else {
                        second_member
                    },
                )],
            );
            fixture.aggregate(
                root,
                [
                    (ProjectionElem::Field(0), left_record),
                    (ProjectionElem::Field(1), selected_record),
                ],
            );
            fixture.alias(left_alias, left, AccessKind::Exclusive);
            fixture.fresh(holder);
            let loan = fixture.loan_issue(selected, holder, AccessKind::Shared);
            fixture.parts.loans[loan.index()].origins = Box::new([]);
            let access = if reserved_call {
                let call = CallId::new(0);
                fixture.parts.calls.push(Call {
                    id: call,
                    label: "member activation".to_owned(),
                    opaque_stores: false,
                });
                let (_, argument) = fixture.call_argument_with_phase(
                    call,
                    0,
                    member_access,
                    AccessKind::Exclusive,
                    true,
                );
                fixture.event(EventKind::CallEffect(CallEffect {
                    call,
                    arguments: Box::new([argument]),
                    results: Box::new([]),
                }))
            } else {
                fixture.access_event(member_access, UseKind::Write, false)
            };
            let observation = fixture.access(holder, UseKind::SelectionObservation, false);
            fixture.parts.loans[loan.index()].uses = vec![observation].into_boxed_slice();
            let problem = fixture.finish();
            let report = super::super::BoracleSolver::solve(&problem).unwrap();
            let outcome = run(problem);
            if shared_member {
                assert!(
                    report
                        .loans
                        .conflicts()
                        .iter()
                        .any(|conflict| conflict.access_event == access)
                );
                let trace = conflict_trace(outcome);
                assert_eq!(trace.conflict.unwrap().access_event, access);
            } else {
                assert!(report.loans.conflicts().is_empty());
                assert!(matches!(outcome, OracleOutcome::CompleteSafe { .. }));
            }
        }
    }
}

#[test]
fn nested_selection_observes_shared_child_identity() {
    for shared_child in [false, true] {
        let mut fixture = Fixture::new(4);
        let root = fixture.place(0, []);
        let _left = fixture.place(0, [ProjectionElem::Field(0)]);
        let left_tag = fixture.place(0, [ProjectionElem::Field(0), ProjectionElem::Discriminant]);
        let right = fixture.place(0, [ProjectionElem::Field(1)]);
        let first = fixture.place(1, []);
        let second = fixture.place(2, []);
        let holder = fixture.place(3, []);
        fixture.fresh(first);
        fixture.fresh(second);
        fixture.aggregate(
            root,
            [
                (ProjectionElem::Field(0), first),
                (
                    ProjectionElem::Field(1),
                    if shared_child { first } else { second },
                ),
            ],
        );
        fixture.fresh(holder);
        let loan = fixture.loan_issue(left_tag, holder, AccessKind::Shared);
        fixture.parts.loans[loan.index()].origins = Box::new([]);
        fixture.access(right, UseKind::Write, false);
        let observation = fixture.access(holder, UseKind::SelectionObservation, false);
        fixture.parts.loans[loan.index()].uses = vec![observation].into_boxed_slice();
        let problem = fixture.finish();
        let report = super::super::BoracleSolver::solve(&problem).unwrap();
        let outcome = run(problem);
        if shared_child {
            assert!(!report.loans.conflicts().is_empty());
            assert!(matches!(outcome, OracleOutcome::RuntimeConflict { .. }));
        } else {
            assert!(report.loans.conflicts().is_empty());
            assert!(matches!(outcome, OracleOutcome::CompleteSafe { .. }));
        }
    }
}

#[test]
fn capture_blocks_subject_replacement_until_last_use() {
    for derived in [false, true] {
        for replacement_before_use in [false, true] {
            let mut fixture = Fixture::new(4);
            let subject = fixture.place(0, []);
            let field = fixture.place(0, [ProjectionElem::Field(0)]);
            let capture = fixture.place(1, []);
            let first = fixture.place(2, []);
            let second = fixture.place(3, []);
            fixture.parts.bindings[1].pattern_capture_subject = Some(subject);
            fixture.fresh(subject);
            fixture.alias(capture, field, AccessKind::Shared);
            let last_holder = if derived {
                fixture.access(capture, UseKind::Read, false);
                fixture.alias(first, capture, AccessKind::Shared);
                fixture.access(first, UseKind::Read, false);
                fixture.alias(second, first, AccessKind::Shared);
                fixture.scope_exit([BindingId::new(1), BindingId::new(2)]);
                second
            } else {
                capture
            };
            if replacement_before_use {
                fixture.access(subject, UseKind::Write, true);
            }
            fixture.access(last_holder, UseKind::Read, false);
            if !replacement_before_use {
                fixture.access(subject, UseKind::Write, true);
            }
            let problem = fixture.finish();
            let report = super::super::BoracleSolver::solve(&problem).unwrap();
            let outcome = run(problem);
            if replacement_before_use {
                assert!(!report.loans.conflicts().is_empty(), "derived={derived}");
                assert!(
                    matches!(outcome, OracleOutcome::RuntimeConflict { .. }),
                    "derived={derived}"
                );
            } else {
                assert!(report.loans.conflicts().is_empty(), "derived={derived}");
                assert!(
                    matches!(outcome, OracleOutcome::CompleteSafe { .. }),
                    "derived={derived}"
                );
            }
        }
    }
}

#[test]
fn call_activation_respects_live_capture_subject() {
    for capture_live in [false, true] {
        for via_alias in [false, true] {
            let mut fixture = Fixture::new(4);
            let subject = fixture.place(0, []);
            let field = fixture.place(0, [ProjectionElem::Field(0)]);
            let capture = fixture.place(1, []);
            let subject_alias = fixture.place(2, []);
            fixture.parts.bindings[1].pattern_capture_subject = Some(subject);
            // A bare fresh root has no distinct payload generation. That would
            // test same-node conflicts instead of the capture's subject edge.
            let child = fixture.place(3, []);
            fixture.fresh(child);
            fixture.aggregate(subject, [(ProjectionElem::Field(0), child)]);
            if via_alias && capture_live {
                fixture.alias(subject_alias, subject, AccessKind::Exclusive);
            }
            fixture.alias(capture, field, AccessKind::Shared);
            if !capture_live {
                // Complete the read before taking the exclusive alias. Otherwise
                // that read itself competes with the alias's later call use.
                fixture.access(capture, UseKind::Read, false);
                if via_alias {
                    fixture.alias(subject_alias, subject, AccessKind::Exclusive);
                }
            }
            let call = CallId::new(0);
            fixture.parts.calls.push(Call {
                id: call,
                label: "activation".to_owned(),
                opaque_stores: false,
            });
            let argument_place = if via_alias { subject_alias } else { subject };
            let (_, argument) = fixture.call_argument_with_phase(
                call,
                0,
                argument_place,
                AccessKind::Exclusive,
                true,
            );
            let effect = fixture.event(EventKind::CallEffect(CallEffect {
                call,
                arguments: Box::new([argument]),
                results: Box::new([]),
            }));
            if capture_live {
                fixture.access(capture, UseKind::Read, false);
            }
            let problem = fixture.finish();
            let report = super::super::BoracleSolver::solve(&problem).unwrap();
            let outcome = run(problem);
            if capture_live {
                assert!(
                    report
                        .loans
                        .conflicts()
                        .iter()
                        .any(|conflict| conflict.access_event == effect)
                );
                let trace = conflict_trace(outcome);
                assert_eq!(trace.conflict.unwrap().access_event, effect);
            } else {
                assert!(
                    report.loans.conflicts().is_empty(),
                    "via_alias={via_alias}: {:?}",
                    report.loans.conflicts()
                );
                assert!(matches!(outcome, OracleOutcome::CompleteSafe { .. }));
            }
        }
    }
}

#[test]
fn derived_capture_survives_join_and_loop_reentry() {
    let mut fixture = Fixture::new(4);
    let subject = fixture.place(0, []);
    let field = fixture.place(0, [ProjectionElem::Field(0)]);
    let capture = fixture.place(1, []);
    let derived = fixture.place(2, []);
    let unrelated = fixture.place(3, []);
    fixture.parts.bindings[1].pattern_capture_subject = Some(subject);
    fixture.fresh(subject);
    fixture.fresh(unrelated);
    fixture.branch([BlockId::new(1), BlockId::new(2)]);
    let entry = fixture.take_events();

    fixture.alias(capture, field, AccessKind::Shared);
    fixture.access(capture, UseKind::Read, false);
    fixture.alias(derived, capture, AccessKind::Shared);
    fixture.scope_exit([BindingId::new(1)]);
    fixture.jump(BlockId::new(3));
    let captured = fixture.take_events();

    fixture.alias(derived, unrelated, AccessKind::Shared);
    fixture.jump(BlockId::new(3));
    let independent = fixture.take_events();

    fixture.branch([BlockId::new(1), BlockId::new(4)]);
    let join = fixture.take_events();

    fixture.access(subject, UseKind::Write, true);
    fixture.access(derived, UseKind::Read, false);
    fixture.terminator(TerminatorEventKind::Return);
    let exit = fixture.take_events();
    let problem = fixture.finish_cfg(
        BTreeMap::from([
            (BlockId::new(0), entry),
            (BlockId::new(1), captured),
            (BlockId::new(2), independent),
            (BlockId::new(3), join),
            (BlockId::new(4), exit),
        ]),
        vec![
            CfgEdge::new(BlockId::new(0), BlockId::new(1)),
            CfgEdge::new(BlockId::new(0), BlockId::new(2)),
            CfgEdge::new(BlockId::new(1), BlockId::new(3)),
            CfgEdge::new(BlockId::new(2), BlockId::new(3)),
            CfgEdge::new(BlockId::new(3), BlockId::new(1)),
            CfgEdge::new(BlockId::new(3), BlockId::new(4)),
        ],
        BlockId::new(0),
        vec![BlockId::new(4)],
    );
    let report = super::super::BoracleSolver::solve(&problem).unwrap();
    assert!(!report.loans.conflicts().is_empty());
    assert!(matches!(
        run(problem),
        OracleOutcome::RuntimeConflict { .. }
    ));
}

#[test]
fn guard_selection_tracks_subject_replacement_through_an_alias() {
    let mut fixture = Fixture::new(3);
    let subject = fixture.place(0, []);
    let traversal = fixture.place(0, [ProjectionElem::Selection]);
    let alias = fixture.place(1, []);
    let holder = fixture.place(2, []);
    fixture.fresh(subject);
    fixture.alias(alias, subject, AccessKind::Exclusive);
    fixture.fresh(holder);
    let loan = fixture.loan_issue(traversal, holder, AccessKind::Shared);
    fixture.parts.loans[loan.index()].origins = Box::new([]);
    fixture.access(alias, UseKind::Write, false);
    let observation = fixture.access(holder, UseKind::SelectionObservation, false);
    fixture.parts.loans[loan.index()].uses = vec![observation].into_boxed_slice();
    let problem = fixture.finish();

    let report = super::super::BoracleSolver::solve(&problem).unwrap();
    assert!(!report.loans.conflicts().is_empty());
    assert!(matches!(
        run(problem),
        OracleOutcome::RuntimeConflict { .. }
    ));
}

#[test]
fn resultless_call_with_opaque_stores_is_not_safe_evidence() {
    let problem = resultless_opaque_store_problem();
    let call = CallId::new(0);
    let report = super::super::BoracleSolver::solve(&problem).unwrap();
    assert_eq!(&*report.opaque_store_calls, &[call]);
    assert!(matches!(
        run(problem),
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::OpaqueCallStores { call: unresolved }, ..
        } if unresolved == call
    ));
}

#[test]
fn family_only_call_reports_opaque_call_stores_on_selected_outcome() {
    let call = CallId::new(0);
    for outcomes in [[true, false], [false, true]] {
        for success in outcomes {
            let mut fixture = Fixture::new(2);
            let map = fixture.place(0, []);
            let error = fixture.place(1, []);
            fixture.fresh(map);
            fixture.parts.calls.push(Call {
                id: call,
                label: "map-edit".to_owned(),
                opaque_stores: success,
            });
            let (_, argument) = fixture.call_argument_at(call, 0, map, AccessKind::Exclusive);
            if success {
                fixture.event(EventKind::CallEffect(CallEffect {
                    call,
                    arguments: Box::new([argument]),
                    results: Box::new([]),
                }));
                assert!(matches!(
                    run(fixture.finish()),
                    OracleOutcome::Inconclusive {
                        reason: OracleLimitReason::OpaqueCallStores { call: refused }, ..
                    } if refused == call
                ));
            } else {
                fixture.call_effect_result(
                    call,
                    vec![argument],
                    error,
                    CallResultProvenance::Fresh,
                );
                let map_read = fixture.access_event(map, UseKind::Read, false);
                let error_read = fixture.access_event(error, UseKind::Read, false);
                let OracleOutcome::CompleteSafe {
                    executions: 1,
                    trace,
                } = run(fixture.finish())
                else {
                    panic!("the unmodified error lane must execute and install its fresh result");
                };
                let node = |event| {
                    trace
                        .entries()
                        .iter()
                        .find(|entry| entry.event == event)
                        .and_then(|entry| entry.access.as_ref())
                        .unwrap()
                        .target
                        .node
                };
                assert_ne!(node(map_read), node(error_read));
            }
        }
    }
}

fn resultless_opaque_store_problem() -> BorrowProblem {
    let mut fixture = Fixture::new(1);
    let rows = fixture.place(0, []);
    fixture.fresh(rows);
    let call = CallId::new(0);
    fixture.parts.calls.push(Call {
        id: call,
        label: "retain-child".to_string(),
        opaque_stores: true,
    });
    let (_, argument) = fixture.call_argument_at(call, 0, rows, AccessKind::Exclusive);
    fixture.event(EventKind::CallEffect(CallEffect {
        call,
        arguments: Box::new([argument]),
        results: Box::new([]),
    }));

    fixture.finish()
}

#[test]
fn opaque_store_call_still_reports_overlapping_arguments() {
    let mut fixture = Fixture::new(1);
    let rows = fixture.place(0, []);
    fixture.fresh(rows);
    let call = CallId::new(0);
    fixture.parts.calls.push(Call {
        id: call,
        label: "retain-child".to_string(),
        opaque_stores: true,
    });
    let (_, exclusive) = fixture.call_argument_at(call, 0, rows, AccessKind::Exclusive);
    let (shared_event, shared) = fixture.call_argument_at(call, 1, rows, AccessKind::Shared);
    fixture.event(EventKind::CallEffect(CallEffect {
        call,
        arguments: Box::new([exclusive, shared]),
        results: Box::new([]),
    }));

    let trace = conflict_trace(run(fixture.finish()));
    assert_eq!(trace.conflict.unwrap().access_event, shared_event);
}

#[test]
fn boracle_oracle_many_shared_aliases_on_one_node_do_not_conflict() {
    let mut fixture = Fixture::new(4);
    let owner = fixture.place(0, []);
    let aliases = [
        fixture.place(1, []),
        fixture.place(2, []),
        fixture.place(3, []),
    ];
    fixture.fresh(owner);
    for alias in aliases {
        fixture.alias(alias, owner, AccessKind::Shared);
    }
    for alias in aliases {
        fixture.access(alias, UseKind::Read, false);
    }

    assert!(matches!(
        run(fixture.finish()),
        OracleOutcome::CompleteSafe { executions: 1, .. }
    ));
}
#[test]
fn boracle_oracle_interval_conflict_survives_prior_undecidable_overlap() {
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let holder = fixture.place(1, []);
    let undecidable_target = fixture.place(0, [ProjectionElem::DynamicIndex]);
    let definite_target = fixture.place(0, [ProjectionElem::MapEntry]);
    fixture.fresh(owner);
    fixture.fresh(holder);
    fixture.loan_issue(undecidable_target, holder, AccessKind::Exclusive);
    fixture.loan_issue(definite_target, holder, AccessKind::Exclusive);
    fixture.access(definite_target, UseKind::Read, false);
    fixture.access(holder, UseKind::Read, false);

    let trace = conflict_trace(run(fixture.finish()));
    let conflict = trace
        .conflict
        .as_ref()
        .expect("definite overlap should produce a runtime conflict");
    assert_eq!(
        conflict.capability_id.raw(),
        1,
        "the definite higher-numbered capability must be the witness"
    );
    assert_eq!(conflict.capability_kind, AccessKind::Exclusive);
    assert_eq!(conflict.access_kind, AccessKind::Shared);
    assert_eq!(
        conflict.access_target.path.as_ref(),
        [ProjectionElem::MapEntry]
    );
    assert_eq!(
        conflict.capability_target.path.as_ref(),
        [ProjectionElem::MapEntry]
    );
}

#[test]
fn boracle_oracle_only_undecidable_interval_overlap_is_inconclusive() {
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let holder = fixture.place(1, []);
    let undecidable_target = fixture.place(0, [ProjectionElem::DynamicIndex]);
    let access_target = fixture.place(0, [ProjectionElem::MapEntry]);
    fixture.fresh(owner);
    fixture.fresh(holder);
    fixture.loan_issue(undecidable_target, holder, AccessKind::Exclusive);
    fixture.access(access_target, UseKind::Read, false);
    fixture.access(holder, UseKind::Read, false);

    match run(fixture.finish()) {
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::UndecidableOverlap { left, right },
            ..
        } => {
            assert_eq!(left.path.as_ref(), [ProjectionElem::MapEntry]);
            assert_eq!(right.path.as_ref(), [ProjectionElem::DynamicIndex]);
        }
        outcome => panic!("only undecidable overlap should be inconclusive: {outcome:?}"),
    }
}

#[test]
fn boracle_oracle_shared_capability_then_overlapping_exclusive_access_conflicts() {
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let alias = fixture.place(1, []);
    fixture.fresh(owner);
    fixture.alias(alias, owner, AccessKind::Shared);
    fixture.access(alias, UseKind::Read, false);
    fixture.access(owner, UseKind::Write, false);
    fixture.access(alias, UseKind::Read, false);

    let trace = conflict_trace(run(fixture.finish()));
    let access = trace
        .entries
        .iter()
        .filter_map(|entry| entry.access.as_ref())
        .find(|access| access.kind == AccessKind::Exclusive)
        .expect("write access should be traced");
    assert_eq!(access.kind, AccessKind::Exclusive);
    assert_eq!(
        trace
            .conflict
            .as_ref()
            .map(|conflict| conflict.access_index),
        Some(3)
    );
}

#[test]
fn boracle_oracle_exclusive_capability_then_overlapping_shared_access_conflicts() {
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let alias = fixture.place(1, []);
    fixture.fresh(owner);
    fixture.alias(alias, owner, AccessKind::Exclusive);
    fixture.access(alias, UseKind::Read, false);
    fixture.access(owner, UseKind::Read, false);
    fixture.access(alias, UseKind::Read, false);

    let trace = conflict_trace(run(fixture.finish()));
    let conflict = trace
        .conflict
        .as_ref()
        .expect("exclusive capability should conflict");
    assert_eq!(conflict.access_index, 3);
    assert_eq!(conflict.capability_kind, AccessKind::Exclusive);
}

#[test]
fn boracle_oracle_rebinding_shared_alias_writes_through_without_killing_holder() {
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let alias = fixture.place(1, []);
    fixture.fresh(owner);
    fixture.alias(alias, owner, AccessKind::Shared);
    fixture.access(alias, UseKind::Read, false);
    fixture.access(owner, UseKind::Write, false);
    fixture.alias(alias, owner, AccessKind::Shared);

    assert!(matches!(
        run(fixture.finish()),
        OracleOutcome::CompleteSafe { executions: 1, .. }
    ));
}

#[test]
fn boracle_oracle_write_through_exclusive_alias_is_safe() {
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let alias = fixture.place(1, []);
    fixture.fresh(owner);
    fixture.alias(alias, owner, AccessKind::Exclusive);
    fixture.binding_write(BindingDestination::Update(alias));
    fixture.rebind_fresh(alias);
    fixture.access(owner, UseKind::Read, false);

    assert!(matches!(
        run(fixture.finish()),
        OracleOutcome::CompleteSafe { executions: 1, .. }
    ));
}

#[test]
fn boracle_oracle_write_through_shared_alias_conflicts_directly() {
    let mut fixture = Fixture::new(3);
    let owner = fixture.place(0, []);
    let alias = fixture.place(1, []);
    let conflicting_alias = fixture.place(2, []);
    fixture.fresh(owner);
    fixture.alias(alias, owner, AccessKind::Exclusive);
    fixture.binding_write(BindingDestination::Update(alias));
    fixture.rebind_fresh(alias);
    fixture.alias(conflicting_alias, owner, AccessKind::Shared);
    let conflicting_access_event = fixture.access_event(conflicting_alias, UseKind::Write, false);

    let trace = conflict_trace(run(fixture.finish()));
    let conflict = trace
        .conflict
        .as_ref()
        .expect("write through shared alias should trigger the direct rule");
    assert_eq!(conflict.access_event, conflicting_access_event);
    assert_eq!(conflict.capability_id.raw(), 1);
    assert_eq!(conflict.capability_kind, AccessKind::Shared);
    assert_eq!(conflict.access_kind, AccessKind::Exclusive);
}

/// A write through a covered projection of a live shared alias exercises the alias capability
/// by holder coverage, but the exercise step never retargets anything: the capability still
/// names the alias's base target while the access resolves through the alias's residual path
/// plus its own projection, so the witness must be picked by the target overlap relation rather
/// than by equality or the access falls through as legal and the completed interval scan skips
/// the capability precisely because it was exercised.
#[test]
fn boracle_oracle_write_through_covered_projection_of_shared_alias_conflicts_directly() {
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let alias = fixture.place(1, []);
    let alias_entry = fixture.place(1, [ProjectionElem::MapEntry]);
    let owner_entry = fixture.place(0, [ProjectionElem::MapEntry]);
    fixture.fresh(owner);

    // The source carries a MapEntry residual on purpose: a projection whose element materialises
    // no child node keeps the access target on the capability's node, so the defect under test is
    // the exact-equality check on a longer path and not the node disjointness a materialised
    // Field child would introduce.
    fixture.alias(alias, owner_entry, AccessKind::Shared);
    let covered_write = fixture.access_event(alias_entry, UseKind::Write, false);
    match run(fixture.finish()) {
        OracleOutcome::RuntimeConflict { trace } => {
            let conflict = trace
                .conflict
                .as_ref()
                .expect("a conflict carries its witness");
            assert_eq!(conflict.access_event, covered_write);
            assert_eq!(conflict.access_kind, AccessKind::Exclusive);
            assert_eq!(conflict.capability_kind, AccessKind::Shared);
            assert_eq!(conflict.capability_id.raw(), 0);
            assert_eq!(
                conflict.access_target.path.as_ref(),
                [ProjectionElem::MapEntry, ProjectionElem::MapEntry],
                "the access resolves the alias residual plus its own projection"
            );
            assert_eq!(
                conflict.capability_target.path.as_ref(),
                [ProjectionElem::MapEntry],
                "the witness carries the capability's own target so it replays against the \
                 capability row the trace recorded"
            );
        }
        outcome => panic!(
            "a write through a covered projection of a live shared alias must conflict directly \
             at that access, got {outcome:?}"
        ),
    }
}

#[test]
fn boracle_oracle_call_result_realias_conflicts_at_owner_write_not_definition() {
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let result_place = fixture.place(1, []);
    fixture.fresh(owner);
    fixture.alias(result_place, owner, AccessKind::Shared);
    fixture.parts.calls.push(Call {
        id: CallId::new(0),
        label: "realiased-result".to_string(),
        opaque_stores: false,
    });
    let (_, argument) = fixture.call_argument_at(CallId::new(0), 0, owner, AccessKind::Shared);
    fixture.call_effect_result(
        CallId::new(0),
        vec![argument],
        result_place,
        CallResultProvenance::AliasParams(vec![0].into_boxed_slice()),
    );
    let owner_write = fixture.access_event(owner, UseKind::Write, false);
    fixture.access(result_place, UseKind::Read, false);

    let trace = conflict_trace(run(fixture.finish()));
    let conflict = trace
        .conflict
        .as_ref()
        .expect("the still-live alias capability must conflict at the owner write");
    assert_eq!(
        conflict.access_event, owner_write,
        "the conflict must be the owner write, not the call result definition"
    );
}

/// The builder emits the confirming definition write immediately after the `CallEffect`, so a
/// pending result is bound to the exact generation that effect installed. The audit's
/// counterexample defeats an unbound entry: a result slot that another event retires before its
/// confirming write would leave a pending record behind, and that stale record suppresses the
/// direct rule and holder retirement for a later defining access that exercises a newly issued
/// live shared-alias capability instead of the retired generation.
#[test]
fn boracle_oracle_scope_exit_while_call_result_pending_is_malformed() {
    let mut fixture = Fixture::new(2);
    let result_place = fixture.place(0, []);
    let alias = fixture.place(1, []);
    fixture.parts.calls.push(Call {
        id: CallId::new(0),
        label: "unconfirmed-result".to_string(),
        opaque_stores: false,
    });

    // 1. A fresh `CallEffect` result binds the place to a new generation and registers the
    //    pending confirmation.
    fixture.call_effect_result(
        CallId::new(0),
        Vec::new(),
        result_place,
        CallResultProvenance::Fresh,
    );
    // 2. A shared alias from the result.
    fixture.alias(alias, result_place, AccessKind::Shared);
    // 3. The result binding goes out of scope while its confirmation is still pending.
    fixture.scope_exit([BindingId::new(0)]);
    // 4. The retired result place is re-installed as a shared alias from that alias.
    fixture.alias(result_place, alias, AccessKind::Shared);
    // 5. A defining exclusive write to the re-installed result place, which conflicts only if
    //    the stale pending entry no longer exempts it.
    fixture.access(result_place, UseKind::Write, true);

    let problem = fixture.finish_result().expect("fixture should validate");
    match execute_bounded(&problem, OracleBounds::default()) {
        Err(error) => {
            let message = format!("{error:?}");
            assert!(
                message.contains("pending call result"),
                "the rejection must name the pending call result: {message}"
            );
        }
        outcome => panic!(
            "retiring a pending call result's binding must be rejected as malformed, \
             got {outcome:?}"
        ),
    }
}

#[test]
fn boracle_oracle_definition_before_call_result_confirmation_is_malformed() {
    let mut fixture = Fixture::new(2);
    let result_place = fixture.place(0, []);
    let other = fixture.place(1, []);
    fixture.fresh(other);
    fixture.parts.calls.push(Call {
        id: CallId::new(0),
        label: "replaced-result".to_string(),
        opaque_stores: false,
    });
    fixture.call_effect_result(
        CallId::new(0),
        Vec::new(),
        result_place,
        CallResultProvenance::Fresh,
    );

    // A value-producing event replaces the result place before its confirming write arrived.
    // The pending entry must be rejected here, not silently dropped, because only the
    // confirming definition may consume it and any other definition is malformed builder
    // output.
    fixture.fresh(result_place);
    fixture.access(result_place, UseKind::Write, true);

    let problem = fixture.finish_result().expect("fixture should validate");
    match execute_bounded(&problem, OracleBounds::default()) {
        Err(error) => {
            let message = format!("{error:?}");
            assert!(
                message.contains("pending call result"),
                "the rejection must name the pending call result: {message}"
            );
        }
        outcome => panic!(
            "a definition replacing a pending call result must be rejected as malformed, \
             got {outcome:?}"
        ),
    }
}

#[test]
fn boracle_oracle_alias_from_place_rebind_kills_call_argument_holder() {
    let mut fixture = Fixture::new(3);
    let owner = fixture.place(0, []);
    let alias = fixture.place(1, []);
    let replacement = fixture.place(2, []);
    fixture.fresh(owner);
    fixture.fresh(replacement);
    fixture.rebind_alias_from_place_to(BindingDestination::Define(alias), owner);
    fixture.parts.calls.push(Call {
        id: CallId::new(0),
        label: "realiased-call-argument".to_string(),
        opaque_stores: false,
    });
    let (argument_event, argument) =
        fixture.call_argument_at(CallId::new(0), 0, alias, AccessKind::Shared);
    let replacement_event = fixture.rebind_alias_from_place(alias, replacement);
    let owner_write = fixture.access_event(owner, UseKind::Write, false);
    let alias_read = fixture.access_event(alias, UseKind::Read, false);
    fixture.event(EventKind::CallEffect(CallEffect {
        call: CallId::new(0),
        arguments: vec![argument].into_boxed_slice(),
        results: Box::new([]),
    }));

    let trace = match run(fixture.finish()) {
        OracleOutcome::CompleteSafe { trace, .. } => trace,
        outcome => panic!("the old call-argument holder should end at rebind: {outcome:?}"),
    };
    let replacement_index = trace
        .entries
        .iter()
        .find(|entry| entry.event == replacement_event)
        .map(|entry| entry.index)
        .expect("the replacement rebind should execute");
    let call_capability = trace
        .capabilities
        .iter()
        .find(|capability| capability.issue_event == argument_event)
        .expect("the call argument should issue a capability");
    assert_eq!(call_capability.explicit_end, Some(replacement_index));
    assert_eq!(
        call_capability.end_reason,
        Some(CapabilityEndReason::HolderRetired)
    );

    let replacement_capability = trace
        .capabilities
        .iter()
        .find(|capability| capability.issue_event == replacement_event)
        .expect("the replacement rebind should retain its incoming provenance");
    assert_eq!(replacement_capability.source, CapabilitySource::Provenance);
    assert_eq!(replacement_capability.kind, AccessKind::Shared);
    assert_eq!(replacement_capability.holders, BTreeSet::from([alias]));
    let owner_write_target = trace
        .entries
        .iter()
        .find(|entry| entry.event == owner_write)
        .and_then(|entry| entry.access.as_ref())
        .expect("the owner write should be traced")
        .target
        .clone();
    let alias_read_target = trace
        .entries
        .iter()
        .find(|entry| entry.event == alias_read)
        .and_then(|entry| entry.access.as_ref())
        .expect("the replacement alias read should be traced")
        .target
        .clone();
    assert_eq!(replacement_capability.target, alias_read_target.node);
    assert_ne!(owner_write_target.node, alias_read_target.node);
}

#[test]
fn boracle_oracle_projection_holder_liveness_ends_before_owner_write() {
    let mut fixture = Fixture::new(3);
    let owner = fixture.place(0, []);
    let owner_field = fixture.place(0, [ProjectionElem::Field(0)]);
    let projected = fixture.place(1, []);
    let replacement = fixture.place(2, []);
    fixture.fresh(owner);
    fixture.fresh(replacement);

    let projection_event = fixture.projection(owner, projected, ProjectionElem::Field(0));
    fixture.access(projected, UseKind::Read, false);
    let replacement_event = fixture.rebind_alias_from_place(projected, replacement);
    let owner_field_write = fixture.access_event(owner_field, UseKind::Write, false);
    let replacement_read_event = fixture.access_event(projected, UseKind::Read, false);

    let trace = match run(fixture.finish()) {
        OracleOutcome::CompleteSafe { trace, .. } => trace,
        outcome => panic!("the projection holder should end before the owner write: {outcome:?}"),
    };
    let replacement_index = trace
        .entries
        .iter()
        .find(|entry| entry.event == replacement_event)
        .map(|entry| entry.index)
        .expect("the replacement rebind should execute");
    let owner_field_write_index = trace
        .entries
        .iter()
        .find(|entry| entry.event == owner_field_write)
        .map(|entry| entry.index)
        .expect("the owner field write should execute");
    let projection_capability = trace
        .capabilities
        .iter()
        .find(|capability| capability.issue_event == projection_event)
        .expect("the projection should issue provenance");
    assert_eq!(
        projection_capability.explicit_end,
        Some(replacement_index),
        "replacing the destination must retire its old projection capability"
    );
    assert_eq!(
        projection_capability.end_reason,
        Some(CapabilityEndReason::HolderRetired)
    );
    assert!(replacement_index < owner_field_write_index);

    let replacement_capability = trace
        .capabilities
        .iter()
        .find(|capability| capability.issue_event == replacement_event)
        .expect("the replacement should retain independent incoming provenance");
    assert_eq!(replacement_capability.source, CapabilitySource::Provenance);
    assert_eq!(replacement_capability.kind, AccessKind::Shared);
    assert_eq!(replacement_capability.holders, BTreeSet::from([projected]));
    let replacement_read_access = trace
        .entries
        .iter()
        .find(|entry| entry.event == replacement_read_event)
        .and_then(|entry| entry.access.as_ref())
        .expect("the destination read should use the replacement relationship");
    assert_eq!(
        replacement_read_access.target.node,
        replacement_capability.target
    );
    assert_eq!(
        replacement_read_access.target.path,
        replacement_capability.path
    );
    assert_ne!(replacement_capability.target, projection_capability.target);
    let owner_field_write_target = trace
        .entries
        .iter()
        .find(|entry| entry.event == owner_field_write)
        .and_then(|entry| entry.access.as_ref())
        .expect("the owner field write should be traced")
        .target
        .clone();
    assert_ne!(
        replacement_read_access.target.node,
        owner_field_write_target.node
    );
}

#[test]
fn boracle_oracle_bare_defining_write_retires_overlapping_holders() {
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let covered = fixture.place(0, [ProjectionElem::Field(1)]);
    let watcher = fixture.place(1, []);
    fixture.fresh(owner);

    // A bare defining write has no paired provenance writer, so the writer-side slot retirement
    // never runs. The reference's Access kill still ends every capability held by a holder that
    // structurally overlaps the written place (`loans.rs:794-800`), which here is the
    // field-addressed holder and not the written root. The kill is only observable through a
    // NON-holder: the capability's own holder folds any later access back into its exercised
    // list, so the final observer must read the field's node through an independent alias while
    // a later holder read after it drags the interval over an observation that itself never
    // exercised anything. Removing the retirement therefore leaves the shared alias read inside
    // the exclusive loan's interval and produces a real conflict instead of a self-covered one.
    fixture.loan_issue(covered, covered, AccessKind::Exclusive);
    fixture.alias(watcher, covered, AccessKind::Shared);
    fixture.access_event(owner, UseKind::Write, true);
    fixture.access(watcher, UseKind::Read, false);
    fixture.access(covered, UseKind::Read, false);

    match run(fixture.finish()) {
        OracleOutcome::CompleteSafe { executions: 1, .. } => {}
        outcome => {
            panic!("the bare defining write must retire the overlapping holder: {outcome:?}")
        }
    }
}

/// The child's `Alias` state survives the retirement that ends its capability. Defining the
/// aggregate root structurally overlaps the projected holder, so `retire_overlapping_holders`
/// ends the alias capability at the root definition while the child keeps its exact `Alias`
/// state. The later exclusive write on the child therefore exercises nothing, because the only
/// capability covering that place already ended with `HolderRetired` and every covering holder
/// retired with it. Absence of a live shared capability is a legal, safe access, so the direct
/// rule must fall through instead of manufacturing a conflict from the ended capability the
/// stale state still names. Validation forbids a defining use on a projected place, so this
/// encoding keeps that write non-defining on the same place.
#[test]
fn boracle_oracle_defining_root_retires_child_alias_and_later_write_is_safe() {
    let mut fixture = Fixture::new(2);
    let source = fixture.place(0, []);
    let holder = fixture.place(1, []);
    let holder_field = fixture.place(1, [ProjectionElem::Field(0)]);
    fixture.fresh(source);
    fixture.fresh(holder);
    fixture.alias_update(holder_field, source, AccessKind::Shared);
    fixture.fresh(holder);
    fixture.access(holder_field, UseKind::Write, false);

    match run(fixture.finish()) {
        OracleOutcome::CompleteSafe { executions: 1, .. } => {}
        outcome => {
            panic!("the retired child alias must not conflict the write on it: {outcome:?}")
        }
    }
}

#[test]
fn boracle_oracle_defining_write_on_unavailable_place_installs_nothing() {
    let mut fixture = Fixture::new(1);
    let value = fixture.place(0, []);

    // The deferral design keeps role installation in the provenance writer alone. Were the
    // access itself to install a slot, the read below would resolve instead of failing, and the
    // writer for an initial alias or projection would always reach a slot-backed destination.
    fixture.access(value, UseKind::Write, true);
    fixture.access(value, UseKind::Read, false);

    let error = execute_bounded(&fixture.finish(), OracleBounds::default())
        .expect_err("a deferred defining write must not install a role");
    assert!(error.message.contains("non-defining access"), "{error:?}");
}
#[test]
fn boracle_oracle_slot_definition_write_defers_replacement_to_writer() {
    let mut fixture = Fixture::new(1);
    let owner = fixture.place(0, []);
    let problem = fixture.finish();
    let mut state = OracleState::new(&problem);
    let place_index = PlaceIndex::new(&problem);
    let seed = state
        .issue_generation(64)
        .expect("seed generation should fit the bound");
    state
        .apply_definition_transition(
            &problem,
            &place_index,
            BindingDestination::Define(owner),
            DefinitionEventKind::Value,
            DefinitionRole::Slot { current: seed },
            0,
        )
        .expect("seed install should execute");
    let pre_writer = state
        .resolve_place(&problem, &place_index, owner, 64)
        .expect("place should resolve")
        .expect("seeded slot should resolve")
        .unwrap()
        .target
        .node;
    assert_eq!(
        pre_writer, seed,
        "the defining write must see the seed slot"
    );
    let replacement = state
        .issue_generation(64)
        .expect("replacement generation should fit the bound");
    state
        .apply_definition_transition(
            &problem,
            &place_index,
            BindingDestination::Define(owner),
            DefinitionEventKind::Value,
            DefinitionRole::Slot {
                current: replacement,
            },
            1,
        )
        .expect("writer transition should execute");
    let post_writer = state
        .resolve_place(&problem, &place_index, owner, 64)
        .expect("place should resolve")
        .expect("replaced slot should resolve")
        .unwrap()
        .target
        .node;
    assert_ne!(
        pre_writer, post_writer,
        "only the writer installs the replacement generation"
    );
}
#[test]
fn boracle_oracle_slot_replacement_retires_the_destination_held_capability() {
    let mut fixture = Fixture::new(1);
    let owner = fixture.place(0, []);
    let problem = fixture.finish();
    let mut state = OracleState::new(&problem);
    let place_index = PlaceIndex::new(&problem);
    let generation = state
        .issue_generation(16)
        .expect("seed generation should fit the bound");
    state.set_state(
        owner,
        RuntimePlaceState::Slot {
            current: generation,
        },
    );
    let capability = state
        .issue_capability(
            AccessKind::Shared,
            RuntimeAccessTarget {
                node: generation,
                path: Box::new([]),
            },
            BTreeSet::from([owner]),
            0,
            EventId::new(0),
            CapabilitySource::Loan(LoanId::new(0)),
        )
        .expect("the destination-held capability should issue");

    // A multi-holder loan cannot carry this probe end to end, so the transition's
    // retirement contract is checked on the state it owns: the replaced slot row ends the
    // capability the destination held, with the holder retired at the writer's position.
    let replacement = state
        .issue_generation(16)
        .expect("replacement generation should fit the bound");
    let transition = state
        .apply_definition_transition(
            &problem,
            &place_index,
            BindingDestination::Define(owner),
            DefinitionEventKind::Value,
            DefinitionRole::Slot {
                current: replacement,
            },
            1,
        )
        .expect("a slot-backed destination must replace its slot");
    let DefinitionTransition::ReplacedSlot {
        retired_capabilities,
        ..
    } = transition
    else {
        panic!("a slot-backed destination must take the slot-replacement row")
    };
    assert_eq!(retired_capabilities.as_ref(), [capability].as_slice());
    let row = state
        .capabilities
        .get(&capability)
        .expect("the retired capability row should remain addressable");
    assert_eq!(row.explicit_end, Some(1));
}

#[test]
fn boracle_oracle_copy_result_preserves_alias_topology_and_independence() {
    let mut fixture = Fixture::new(5);
    let source = fixture.place(0, []);
    let source_field0 = fixture.place(0, [ProjectionElem::Field(0)]);
    let source_field1 = fixture.place(0, [ProjectionElem::Field(1)]);
    let source_field2 = fixture.place(0, [ProjectionElem::Field(2)]);
    let destination = fixture.place(3, []);
    let destination_field0 = fixture.place(3, [ProjectionElem::Field(0)]);
    let destination_field1 = fixture.place(3, [ProjectionElem::Field(1)]);
    let destination_field2 = fixture.place(3, [ProjectionElem::Field(2)]);
    let conflicting_alias = fixture.place(4, []);
    let repeated_child = fixture.place(1, []);
    let distinct_child = fixture.place(2, []);
    fixture.fresh(repeated_child);
    fixture.fresh(distinct_child);
    fixture.aggregate(
        source,
        [
            (ProjectionElem::Field(0), repeated_child),
            (ProjectionElem::Field(1), repeated_child),
            (ProjectionElem::Field(2), distinct_child),
        ],
    );
    fixture.copy(destination, source);
    fixture.access(source_field0, UseKind::Read, false);
    fixture.access(source_field1, UseKind::Read, false);
    fixture.access(source_field2, UseKind::Read, false);
    fixture.access(destination_field0, UseKind::Read, false);
    fixture.access(destination_field1, UseKind::Read, false);
    fixture.access(destination_field2, UseKind::Read, false);
    fixture.alias(conflicting_alias, source_field0, AccessKind::Shared);
    fixture.access(conflicting_alias, UseKind::Write, false);

    let trace = conflict_trace(run(fixture.finish()));
    let accesses = trace
        .entries
        .iter()
        .filter_map(|entry| entry.access.as_ref())
        .collect::<Vec<_>>();
    assert_eq!(accesses.len(), 7);
    assert_eq!(accesses[0].target.node, accesses[1].target.node);
    assert_ne!(accesses[0].target.node, accesses[2].target.node);
    assert_ne!(accesses[0].target.node, accesses[3].target.node);
    assert_eq!(accesses[3].target.node, accesses[4].target.node);
    assert_ne!(accesses[3].target.node, accesses[5].target.node);
    assert_ne!(accesses[2].target.node, accesses[5].target.node);
}

#[test]
fn boracle_oracle_repeated_child_alias_inside_aggregate_is_observable() {
    let mut fixture = Fixture::new(4);
    let child = fixture.place(0, []);
    let aggregate = fixture.place(1, []);
    let first_alias = fixture.place(2, []);
    let first_field = fixture.place(1, [ProjectionElem::Field(0)]);
    let second_field = fixture.place(1, [ProjectionElem::Field(1)]);
    fixture.fresh(child);
    fixture.aggregate(
        aggregate,
        [
            (ProjectionElem::Field(0), child),
            (ProjectionElem::Field(1), child),
        ],
    );
    fixture.alias(first_alias, first_field, AccessKind::Shared);
    fixture.access(first_alias, UseKind::Read, false);
    fixture.access(second_field, UseKind::Write, false);
    fixture.access(first_alias, UseKind::Read, false);

    let trace = conflict_trace(run(fixture.finish()));
    let accesses = trace
        .entries
        .iter()
        .filter_map(|entry| entry.access.as_ref())
        .collect::<Vec<_>>();
    assert_eq!(accesses.len(), 3);
    assert_eq!(accesses[0].target.node, accesses[1].target.node);
}
#[test]
fn boracle_oracle_repeated_keyless_domain_child_with_distinct_nodes_is_typed_inconclusive() {
    let mut fixture = Fixture::new(4);
    let first_child = fixture.place(0, []);
    let second_child = fixture.place(1, []);
    let aggregate = fixture.place(2, []);
    let map_entry = fixture.place(2, [ProjectionElem::MapEntry]);
    let alias = fixture.place(3, []);
    fixture.fresh(first_child);
    fixture.fresh(second_child);
    // The children map keys on the projection alone, so two distinct nodes under one MapEntry
    // would silently keep only the last one: the map observation below would then resolve
    // against the surviving child instead of the aliased first child, and the real conflict with
    // the forgotten child would be reported as safe.
    fixture.aggregate(
        aggregate,
        [
            (ProjectionElem::MapEntry, first_child),
            (ProjectionElem::MapEntry, second_child),
        ],
    );
    fixture.alias(alias, first_child, AccessKind::Exclusive);
    fixture.access(map_entry, UseKind::Read, false);
    fixture.access(alias, UseKind::Read, false);

    match run(fixture.finish()) {
        OracleOutcome::Inconclusive {
            reason:
                OracleLimitReason::RepeatedProjectionChild {
                    destination,
                    projection,
                    surviving,
                    forgotten,
                },
            explored,
            ..
        } => {
            assert_eq!(destination, aggregate);
            assert_eq!(projection, ProjectionElem::MapEntry);
            assert_ne!(surviving, forgotten);
            assert_eq!(explored, 3);
        }
        outcome => panic!("unexpected outcome: {outcome:?}"),
    }
}

#[test]
fn boracle_oracle_repeated_identified_field_with_distinct_nodes_is_typed_inconclusive() {
    let mut fixture = Fixture::new(4);
    let first_child = fixture.place(0, []);
    let second_child = fixture.place(1, []);
    let aggregate = fixture.place(2, []);
    let field = fixture.place(2, [ProjectionElem::Field(0)]);
    let alias = fixture.place(3, []);
    fixture.fresh(first_child);
    fixture.fresh(second_child);
    // The identified repeat carries reference semantics exactly like the keyless one: the
    // solver extends the projected place's alternatives with every repeated field's origins
    // (`origins.rs:1308-1317`). The runtime children map would forget the first child just as
    // silently, so the identified case shares the keyless refusal instead of an error lane.
    fixture.aggregate(
        aggregate,
        [
            (ProjectionElem::Field(0), first_child),
            (ProjectionElem::Field(0), second_child),
        ],
    );
    fixture.alias(alias, first_child, AccessKind::Exclusive);
    let field_read = fixture.access_event(field, UseKind::Read, false);
    fixture.access(alias, UseKind::Read, false);

    match run(fixture.finish()) {
        OracleOutcome::Inconclusive {
            reason:
                OracleLimitReason::RepeatedProjectionChild {
                    destination,
                    projection,
                    surviving,
                    forgotten,
                },
            explored,
            ..
        } => {
            assert_eq!(destination, aggregate, "{field_read:?}");
            assert_eq!(projection, ProjectionElem::Field(0));
            assert_ne!(surviving, forgotten);
            assert_eq!(explored, 3);
        }
        outcome => panic!("unexpected outcome: {outcome:?}"),
    }
}

#[test]
fn boracle_oracle_same_node_repeated_keyless_domain_child_still_aliases() {
    let mut fixture = Fixture::new(3);
    let child = fixture.place(0, []);
    let aggregate = fixture.place(1, []);
    let map_entry = fixture.place(1, [ProjectionElem::MapEntry]);
    let alias = fixture.place(2, []);
    fixture.fresh(child);
    // Both fields resolve to one node, so the keyless domain legitimately holds a single shared
    // edge and the refusal must not swallow it: the map observation still reaches the child the
    // exclusive alias points at.
    fixture.aggregate(
        aggregate,
        [
            (ProjectionElem::MapEntry, child),
            (ProjectionElem::MapEntry, child),
        ],
    );
    fixture.alias(alias, child, AccessKind::Exclusive);
    let map_read = fixture.access_event(map_entry, UseKind::Read, false);
    fixture.access(alias, UseKind::Read, false);

    let trace = conflict_trace(run(fixture.finish()));
    let conflict = trace
        .conflict
        .as_ref()
        .expect("the repeated same-node child must stay observable as aliasing");
    assert_eq!(
        conflict.access_event, map_read,
        "the conflict must be the map-domain observation"
    );
    assert_eq!(conflict.access_kind, AccessKind::Shared);
    assert_eq!(conflict.capability_kind, AccessKind::Exclusive);
    assert_eq!(
        conflict.access_target.node, conflict.capability_target.node,
        "the map observation must resolve to the aliased child node"
    );
}

#[test]
fn boracle_oracle_aggregate_field_provenance_conflicts_after_source_mutation() {
    let mut fixture = Fixture::new(3);
    let source = fixture.place(0, []);
    let aggregate = fixture.place(1, []);
    let field = fixture.place(1, [ProjectionElem::Field(0)]);
    fixture.fresh(source);
    fixture.aggregate(aggregate, [(ProjectionElem::Field(0), source)]);
    let source_write = fixture.access_event(source, UseKind::Write, false);
    fixture.access(field, UseKind::Read, false);

    let trace = conflict_trace(run(fixture.finish()));
    let conflict = trace
        .conflict
        .as_ref()
        .expect("aggregate provenance should witness the source mutation");
    assert_eq!(conflict.access_event, source_write);
    assert_eq!(conflict.access_kind, AccessKind::Exclusive);
    assert_eq!(conflict.capability_kind, AccessKind::Shared);
    let capability = trace
        .capabilities
        .iter()
        .find(|capability| {
            capability.source == CapabilitySource::Provenance && capability.holders.contains(&field)
        })
        .expect("aggregate field should issue a provenance capability");
    assert_eq!(capability.kind, AccessKind::Shared);
    assert_eq!(capability.holders, BTreeSet::from([field]));
    assert_eq!(capability.target, conflict.access_target.node);
}

#[test]
fn boracle_oracle_write_through_aggregate_issues_field_provenance() {
    let mut fixture = Fixture::new(3);

    let source = fixture.place(0, []);
    let destination = fixture.place(1, []);
    let initial_referent = fixture.place(2, []);
    let field = fixture.place(1, [ProjectionElem::Field(0)]);
    fixture.fresh(source);
    fixture.fresh(initial_referent);
    fixture.alias(destination, initial_referent, AccessKind::Shared);
    let aggregate_event = EventId::new(fixture.parts.events.len() as u32);
    fixture.aggregate(destination, [(ProjectionElem::Field(0), source)]);
    let source_write = fixture.access_event(source, UseKind::Write, false);
    fixture.access(field, UseKind::Read, false);

    let trace = conflict_trace(run(fixture.finish()));
    let conflict = trace
        .conflict
        .as_ref()
        .expect("write-through aggregate provenance should witness the source mutation");
    assert_eq!(conflict.access_event, source_write);
    assert_eq!(conflict.access_kind, AccessKind::Exclusive);
    assert_eq!(conflict.capability_kind, AccessKind::Shared);
    let capability = trace
        .capabilities
        .iter()
        .find(|capability| {
            capability.issue_event == aggregate_event
                && capability.source == CapabilitySource::Provenance
                && capability.holders.contains(&field)
        })
        .expect("write-through aggregate should issue field provenance");
    assert_eq!(
        conflict.capability_issue, capability.issue_index,
        "the aggregate provenance capability must witness the source mutation"
    );
    assert_eq!(capability.kind, AccessKind::Shared);
    assert_eq!(capability.holders, BTreeSet::from([field]));
    assert_eq!(capability.target, conflict.access_target.node);
}

#[test]
fn boracle_oracle_aggregate_field_provenance_falls_back_to_destination_holder() {
    let mut fixture = Fixture::new(2);
    let source = fixture.place(0, []);
    let destination = fixture.place(1, []);
    fixture.fresh(source);
    let aggregate_event = EventId::new(fixture.parts.events.len() as u32);
    fixture.aggregate(destination, [(ProjectionElem::Field(0), source)]);
    let source_write = fixture.access_event(source, UseKind::Write, false);
    fixture.access(destination, UseKind::Read, false);

    let trace = conflict_trace(run(fixture.finish()));
    let conflict = trace
        .conflict
        .as_ref()
        .expect("aggregate provenance should witness the source mutation");
    assert_eq!(conflict.access_event, source_write);
    let capability = trace
        .capabilities
        .iter()
        .find(|capability| {
            capability.issue_event == aggregate_event
                && capability.source == CapabilitySource::Provenance
        })
        .expect("aggregate should issue provenance with a fallback holder");
    assert_eq!(capability.kind, AccessKind::Shared);
    assert_eq!(capability.holders, BTreeSet::from([destination]));
}

#[test]
fn boracle_oracle_projection_access_resolves_to_child_and_checks_child_legality() {
    let mut fixture = Fixture::new(4);
    let child = fixture.place(0, []);
    let aggregate = fixture.place(1, []);
    let field = fixture.place(1, [ProjectionElem::Field(0)]);
    let alias = fixture.place(2, []);
    let conflicting_alias = fixture.place(3, []);
    fixture.fresh(child);
    fixture.aggregate(aggregate, [(ProjectionElem::Field(0), child)]);
    let projection_event = fixture.projection(aggregate, alias, ProjectionElem::Field(0));
    fixture.access(field, UseKind::Read, false);
    fixture.access(alias, UseKind::Read, false);
    fixture.alias(conflicting_alias, field, AccessKind::Shared);
    fixture.access(conflicting_alias, UseKind::Write, false);

    let trace = conflict_trace(run(fixture.finish()));
    let accesses = trace
        .entries
        .iter()
        .filter_map(|entry| entry.access.as_ref())
        .collect::<Vec<_>>();
    assert_eq!(accesses[0].target.node, accesses[1].target.node);
    let projection_capability = trace
        .capabilities
        .iter()
        .find(|capability| capability.issue_event == projection_event)
        .expect("projection should issue a capability");
    assert_eq!(projection_capability.source, CapabilitySource::Provenance);
    let conflict = trace
        .conflict
        .as_ref()
        .expect("child capability should conflict");
    assert_eq!(conflict.access_target.node, conflict.capability_target.node);
    assert!(conflict.access_target.path.is_empty());
}

#[test]
fn boracle_oracle_scope_exit_retires_places_and_ends_holder_intervals() {
    let mut fixture = Fixture::new(3);
    let owner = fixture.place(0, []);
    let alias = fixture.place(1, []);
    let conflicting_alias = fixture.place(2, []);
    fixture.fresh(owner);
    fixture.alias(alias, owner, AccessKind::Exclusive);
    let scope_exit_event = fixture.scope_exit([BindingId::new(1)]);
    fixture.access(owner, UseKind::Write, false);
    fixture.alias(conflicting_alias, owner, AccessKind::Shared);
    fixture.access(conflicting_alias, UseKind::Write, false);

    let trace = conflict_trace(run(fixture.finish()));
    let capability = trace
        .capabilities
        .first()
        .expect("alias should issue one capability");
    assert_eq!(capability.explicit_end, Some(scope_exit_event));
    assert_eq!(
        capability.end_reason,
        Some(CapabilityEndReason::HolderRetired)
    );
    assert_eq!(capability.retired_holders, BTreeSet::from([alias]));

    let mut exited = Fixture::new(2);
    let exited_owner = exited.place(0, []);
    let exited_alias = exited.place(1, []);
    exited.fresh(exited_owner);
    exited.alias(exited_alias, exited_owner, AccessKind::Exclusive);
    exited.scope_exit([BindingId::new(1)]);
    exited.access(exited_alias, UseKind::Read, false);
    let error = execute_bounded(&exited.finish(), OracleBounds::default())
        .expect_err("access through an exited alias must be rejected");
    assert!(error.message.contains("non-defining access"));
}

#[test]
fn boracle_oracle_scope_exit_with_surviving_holder_is_typed_inconclusive() {
    let mut fixture = Fixture::new(3);
    let owner = fixture.place(0, []);
    let retired_holder = fixture.place(1, []);
    let surviving_holder = fixture.place(2, []);
    fixture.fresh(owner);
    fixture.alias(retired_holder, owner, AccessKind::Shared);
    fixture.alias(surviving_holder, owner, AccessKind::Shared);
    // The surviving-holder observation of an ended capability requires holder cardinality: with
    // one holder the ended row is skipped as retired, so nothing could observe the scope exit at
    // all. No producer emits this shape, so the oracle refuses the loan row before any interval
    // semantics gets to guess which holder the capability still covers.
    fixture.loan_issue_with_holders(
        owner,
        [retired_holder, surviving_holder],
        AccessKind::Shared,
    );
    fixture.scope_exit([BindingId::new(1)]);
    fixture.access(surviving_holder, UseKind::Read, false);

    match execute_bounded(&fixture.finish(), OracleBounds::default()) {
        Ok(OracleOutcome::Inconclusive {
            reason: OracleLimitReason::MultiHolderLoan { loan, holders },
            ..
        }) => {
            assert_eq!(loan, LoanId::new(0));
            assert_eq!(holders, 2);
        }
        outcome => panic!("unexpected outcome: {outcome:?}"),
    }
}

#[test]
fn boracle_oracle_scope_exit_accumulates_retired_holders_across_stages_is_typed_inconclusive() {
    let mut fixture = Fixture::new(3);
    let owner = fixture.place(0, []);
    let first_holder = fixture.place(1, []);
    let second_holder = fixture.place(2, []);
    fixture.fresh(owner);
    fixture.fresh(first_holder);
    fixture.fresh(second_holder);
    // Accumulating retired holders across stages needs two distinct holders on one capability:
    // a single-holder row retires once and a second stage can only re-extend the same holder
    // set. The multi-holder shape this observation needs is refused at issue time, and the
    // staged retirements never execute.
    fixture.loan_issue_with_holders(owner, [first_holder, second_holder], AccessKind::Shared);
    fixture.scope_exit([BindingId::new(1)]);
    fixture.scope_exit([BindingId::new(2)]);
    fixture.fresh(second_holder);
    fixture.access(second_holder, UseKind::Read, false);

    match execute_bounded(&fixture.finish(), OracleBounds::default()) {
        Ok(OracleOutcome::Inconclusive {
            reason: OracleLimitReason::MultiHolderLoan { loan, holders },
            ..
        }) => {
            assert_eq!(loan, LoanId::new(0));
            assert_eq!(holders, 2);
        }
        outcome => panic!("unexpected outcome: {outcome:?}"),
    }
}
#[test]
fn boracle_oracle_multi_holder_loan_issue_is_typed_inconclusive() {
    let mut fixture = Fixture::new(3);
    let owner = fixture.place(0, []);
    let first_holder = fixture.place(1, []);
    let second_holder = fixture.place(2, []);
    fixture.fresh(owner);
    fixture.fresh(first_holder);
    fixture.fresh(second_holder);
    fixture.loan_issue_with_holders(owner, [first_holder, second_holder], AccessKind::Shared);

    // No producer emits a multi-holder loan row and the static solver has no per-holder
    // semantics for it, so the oracle refuses the shape at issue time instead of ending the
    // whole capability at the first holder retirement.
    match run(fixture.finish()) {
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::MultiHolderLoan { loan, holders },
            explored,
            ..
        } => {
            assert_eq!(loan, LoanId::new(0));
            assert_eq!(holders, 2);
            assert_eq!(explored, 4);
        }
        outcome => panic!("unexpected outcome: {outcome:?}"),
    }
}

#[test]
fn boracle_oracle_multi_holder_loan_surviving_hold_is_typed_inconclusive() {
    let mut fixture = Fixture::new(3);
    let owner = fixture.place(0, []);
    let retiring_holder = fixture.place(1, []);
    let surviving_holder = fixture.place(0, [ProjectionElem::Field(1)]);
    fixture.fresh(owner);
    fixture.fresh(retiring_holder);
    // The first holder's scope exit ends the whole capability, so the surviving holder's
    // continuing hold stops protecting the referent and the exclusive write below ran to
    // CompleteSafe before the refusal existed. The typed refusal carries exactly this gap.
    fixture.loan_issue_with_holders(
        owner,
        [retiring_holder, surviving_holder],
        AccessKind::Exclusive,
    );
    fixture.scope_exit([BindingId::new(1)]);
    fixture.access(owner, UseKind::Write, false);

    match run(fixture.finish()) {
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::MultiHolderLoan { loan, holders },
            ..
        } => {
            assert_eq!(loan, LoanId::new(0));
            assert_eq!(holders, 2);
        }
        outcome => panic!("unexpected outcome: {outcome:?}"),
    }
}
/// A row that repeats one place names one holder: validation does not require uniqueness and the
/// capability set collapses the duplicate, so the cardinality refusal must count distinct places
/// and the row must reach a real outcome instead of the typed inconclusive.
#[test]
fn boracle_oracle_duplicated_holder_loan_reaches_a_real_outcome() {
    let mut fixture = Fixture::new(3);
    let owner = fixture.place(0, []);
    let alias = fixture.place(1, []);
    fixture.fresh(owner);
    fixture.alias(alias, owner, AccessKind::Exclusive);
    fixture.loan_issue_with_holders(owner, [owner, owner], AccessKind::Exclusive);
    let alias_write = fixture.access_event(alias, UseKind::Write, false);
    fixture.access(owner, UseKind::Read, false);

    let trace = match run(fixture.finish()) {
        OracleOutcome::RuntimeConflict { trace } => trace,
        outcome => panic!(
            "a repeated holder must collapse to one and issue a real capability, \
             not refuse the row: {outcome:?}"
        ),
    };
    let conflict = trace
        .conflict
        .as_ref()
        .expect("the loan conflict must carry its witness");
    assert_eq!(
        conflict.access_event, alias_write,
        "the witness must be the alias write against the live loan"
    );
}
#[test]
fn boracle_oracle_unavailable_loan_place_is_infrastructure_failure_before_refusal() {
    let mut fixture = Fixture::new(3);
    let owner = fixture.place(0, []);
    let first_holder = fixture.place(1, []);
    let second_holder = fixture.place(2, []);
    fixture.fresh(first_holder);
    fixture.fresh(second_holder);
    // The loan place was never written, so the issue cannot resolve it: the authority
    // classifies that as malformed input, and the availability checks must keep their error
    // lane even though the multi-holder refusal runs right after them.
    fixture.loan_issue_with_holders(owner, [first_holder, second_holder], AccessKind::Shared);

    let error = execute_bounded(&fixture.finish(), OracleBounds::default())
        .expect_err("an unresolvable loan place must stay malformed");
    assert!(
        error.message.contains("is unavailable"),
        "unexpected error: {error:?}"
    );
}

#[test]
fn boracle_oracle_unavailable_multi_holder_loan_holder_is_infrastructure_failure() {
    let mut fixture = Fixture::new(3);
    let owner = fixture.place(0, []);
    let first_holder = fixture.place(1, []);
    let second_holder = fixture.place(2, []);
    fixture.fresh(owner);
    fixture.fresh(first_holder);
    // The second holder only becomes available after the issue, so resolution cannot name a
    // holder for the row at all. That ordering is structurally accepted by validation and
    // malformed by the authority, which the cardinality refusal must not swallow.
    fixture.loan_issue_with_holders(owner, [first_holder, second_holder], AccessKind::Shared);
    fixture.fresh(second_holder);

    let error = execute_bounded(&fixture.finish(), OracleBounds::default())
        .expect_err("an unavailable holder must keep its error lane");
    assert!(
        error.message.contains("holder") && error.message.contains("is unavailable"),
        "unexpected error: {error:?}"
    );
}
#[test]
fn boracle_oracle_killed_capability_with_different_target_is_not_superseded() {
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let holder = fixture.place(1, []);
    let body = BlockId::new(1);
    let kill = BlockId::new(2);
    let access = BlockId::new(3);

    fixture.fresh(owner);
    fixture.alias(holder, owner, AccessKind::Shared);
    let mut entry_events = fixture.take_events();
    fixture.jump(body);
    entry_events.extend(fixture.take_events());

    let loan = fixture.loan_issue(owner, holder, AccessKind::Shared);
    fixture.branch([kill, access]);
    let body_events = fixture.take_events();

    fixture.loan_kill(loan);
    fixture.rebind_fresh(owner);
    fixture.jump(body);
    let kill_events = fixture.take_events();

    fixture.access(holder, UseKind::Read, false);
    fixture.terminator(TerminatorEventKind::Return);
    let access_events = fixture.take_events();

    let problem = fixture.finish_cfg(
        BTreeMap::from([
            (BlockId::new(0), entry_events),
            (body, body_events),
            (kill, kill_events),
            (access, access_events),
        ]),
        vec![
            CfgEdge::new(BlockId::new(0), body),
            CfgEdge::new(body, kill),
            CfgEdge::new(body, access),
            CfgEdge::new(kill, body),
        ],
        BlockId::new(0),
        vec![access],
    );

    let error = execute_bounded(&problem, OracleBounds::new(256, 4096, 8, 4096))
        .expect_err("a later loan row for another generation must not supersede the ended row");
    assert!(error.message.contains("after its end"));
}

#[test]
fn boracle_oracle_killed_capability_same_generation_overlapping_projection_is_superseded() {
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let owner_dynamic = fixture.place(0, [ProjectionElem::DynamicIndex]);
    let holder = fixture.place(1, []);
    let holder_field = fixture.place(1, [ProjectionElem::Field(0)]);
    let body = BlockId::new(1);
    let kill = BlockId::new(2);
    let access = BlockId::new(3);

    fixture.fresh(owner);
    fixture.alias(holder, owner_dynamic, AccessKind::Shared);
    let mut entry_events = fixture.take_events();
    fixture.jump(body);
    entry_events.extend(fixture.take_events());

    let loan = fixture.loan_issue(owner_dynamic, holder, AccessKind::Shared);
    fixture.branch([kill, access]);
    let body_events = fixture.take_events();

    fixture.loan_kill(loan);
    fixture.jump(body);
    let kill_events = fixture.take_events();

    fixture.access(holder_field, UseKind::Read, false);
    fixture.terminator(TerminatorEventKind::Return);
    let access_events = fixture.take_events();

    let problem = fixture.finish_cfg(
        BTreeMap::from([
            (BlockId::new(0), entry_events),
            (body, body_events),
            (kill, kill_events),
            (access, access_events),
        ]),
        vec![
            CfgEdge::new(BlockId::new(0), body),
            CfgEdge::new(body, kill),
            CfgEdge::new(body, access),
            CfgEdge::new(kill, body),
        ],
        BlockId::new(0),
        vec![access],
    );
    let outcome =
        execute_bounded(&problem, OracleBounds::default()).expect("projection should be safe");
    assert!(matches!(
        outcome,
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::BlockEntryBound { block, .. },
            ..
        } if block == body
    ));
}

#[test]
fn boracle_oracle_call_argument_interval_extends_to_call_effect() {
    let mut fixture = Fixture::new(1);
    let argument_place = fixture.place(0, []);
    fixture.fresh(argument_place);
    fixture.parts.calls.push(Call {
        id: CallId::new(0),
        label: "interval".to_string(),
        opaque_stores: false,
    });
    let (first_event, first_argument) =
        fixture.call_argument_at(CallId::new(0), 0, argument_place, AccessKind::Exclusive);
    let (second_event, second_argument) =
        fixture.call_argument_at(CallId::new(0), 1, argument_place, AccessKind::Shared);
    fixture.event(EventKind::CallEffect(CallEffect {
        call: CallId::new(0),
        arguments: vec![first_argument, second_argument].into_boxed_slice(),
        results: Box::new([]),
    }));

    let trace = conflict_trace(run(fixture.finish()));
    let capability = trace
        .capabilities
        .iter()
        .find(|capability| capability.issue_event == first_event)
        .expect("first call argument should issue a capability");
    assert_eq!(capability.last_exercised, 3);
    let conflict = trace
        .conflict
        .as_ref()
        .expect("incompatible call arguments should conflict");
    assert_eq!(conflict.access_event, second_event);
    assert_eq!(conflict.access_index, 2);
    assert_eq!(conflict.capability_issue, capability.issue_index);
    assert_eq!(conflict.capability_kind, AccessKind::Exclusive);
    assert_eq!(conflict.access_kind, AccessKind::Shared);
}

#[test]
fn boracle_oracle_call_argument_reservation_conflicts_at_later_copy_source() {
    for copy_first in [false, true] {
        let mut fixture = Fixture::new(2);
        let parent = fixture.place(0, []);
        let slot = fixture.place(0, [ProjectionElem::Field(0)]);
        let independent_copy = fixture.place(1, []);
        fixture.fresh(parent);
        let call = CallId::new(0);
        fixture.parts.calls.push(Call {
            id: call,
            label: "ordered-copy".to_string(),
            opaque_stores: false,
        });
        let exclusive =
            |fixture: &mut Fixture| fixture.call_argument_at(call, 0, slot, AccessKind::Exclusive);
        let copied = |fixture: &mut Fixture| {
            let read = fixture.access_event(slot, UseKind::Read, false);
            fixture.copy(independent_copy, slot);
            let (_, argument) =
                fixture.call_argument_at(call, 1, independent_copy, AccessKind::Shared);
            (read, argument)
        };
        let ((issue, first), (read, second)) = if copy_first {
            let copied = copied(&mut fixture);
            (exclusive(&mut fixture), copied)
        } else {
            (exclusive(&mut fixture), copied(&mut fixture))
        };
        let effect = fixture.event(EventKind::CallEffect(CallEffect {
            call,
            arguments: Box::new([first, second]),
            results: Box::new([]),
        }));
        let post_effect = fixture.access_event(slot, UseKind::Read, false);
        let problem = fixture.finish();
        assert!(matches!(
            problem.events()[read.index()].kind,
            EventKind::Access { .. }
        ));
        let trace = if copy_first {
            let OracleOutcome::CompleteSafe {
                executions: 1,
                trace,
            } = run(problem)
            else {
                panic!("reading the copy source first must be safe");
            };
            trace
        } else {
            conflict_trace(run(problem))
        };
        let capability = trace
            .capabilities
            .iter()
            .find(|capability| {
                capability.issue_event == issue
                    && capability.source == CapabilitySource::CallArgument(call)
            })
            .expect("the exclusive argument should issue its reservation");
        let capability_id = trace.entries[capability.issue_index].issued_capabilities[0];
        assert_eq!(trace.entries[capability.interval_end()].event, effect);
        for event in [read, post_effect] {
            let access = trace
                .entries
                .iter()
                .find(|entry| entry.event == event)
                .and_then(|entry| entry.access.as_ref())
                .expect("the trace should preserve the ordinary read");
            assert!(!access.exercised.contains(&capability_id));
        }
        if !copy_first {
            let conflict = trace.conflict.expect("the later copy read should conflict");
            assert_eq!(conflict.access_event, read);
            assert_eq!(conflict.capability_id, capability_id);
            assert_eq!(conflict.capability_issue, capability.issue_index);
            assert_eq!(conflict.capability_kind, AccessKind::Exclusive);
        }
    }
}

#[test]
fn boracle_oracle_whole_receiver_reserves_through_nested_get_and_activates_at_push() {
    for (carry_lookup, write_kind) in [
        (false, None),
        (true, None),
        (false, Some(false)),
        (false, Some(true)),
    ] {
        let mut fixture = Fixture::new(4);
        let values = fixture.place(0, []);
        let lookup = fixture.place(1, []);
        let computed = fixture.place(2, []);
        let index = fixture.place(3, []);
        fixture.fresh(values);
        let push = CallId::new(0);
        let get = CallId::new(1);
        for (id, label) in [(push, "push"), (get, "get")] {
            fixture.parts.calls.push(Call {
                id,
                label: label.to_owned(),
                opaque_stores: false,
            });
        }
        let (reserved, receiver) =
            fixture.call_argument_with_phase(push, 0, values, AccessKind::Exclusive, true);
        let write = write_kind.map(|projected| {
            let target = if projected {
                fixture.place(0, [ProjectionElem::FixedIndex(0)])
            } else {
                values
            };
            fixture.access_event(target, UseKind::Write, !projected)
        });
        let (_, getter) = fixture.call_argument_at(get, 0, values, AccessKind::Shared);
        fixture.fresh(index);
        let (_, key) = fixture.call_argument_at(get, 1, index, AccessKind::Shared);
        fixture.call_effect_result(
            get,
            vec![getter, key],
            lookup,
            CallResultProvenance::AliasParams(Box::new([0])),
        );
        fixture.binding_write(BindingDestination::Define(lookup));
        fixture.access(lookup, UseKind::Read, false);
        fixture.fresh(computed);
        let (issued, pushed) = fixture.call_argument_at(
            push,
            1,
            if carry_lookup { lookup } else { computed },
            AccessKind::Shared,
        );
        let activated = fixture.event(EventKind::CallEffect(CallEffect {
            call: push,
            arguments: Box::new([receiver, pushed]),
            results: Box::new([]),
        }));
        let after = fixture.access_event(values, UseKind::Write, false);
        let problem = fixture.finish();
        let report = super::super::BoracleSolver::solve(&problem).unwrap();
        let outcome = run(problem);
        if let Some(expected) = write.or(carry_lookup.then_some(activated)) {
            let trace = conflict_trace(outcome);
            let witness = trace
                .conflict
                .as_ref()
                .expect("the incompatible access needs a witness");
            assert_eq!(witness.access_event, expected);
            let conflicting = &trace.capabilities[witness.capability_id.raw() as usize];
            assert_eq!(
                conflicting.issue_event,
                if carry_lookup { issued } else { reserved }
            );
            assert_eq!(report.loans.conflicts()[0].access_event, expected);
        } else {
            let OracleOutcome::CompleteSafe {
                executions: 1,
                trace,
            } = outcome
            else {
                panic!("a completed get observation does not overlap push activation: {outcome:?}");
            };
            assert!(
                report.loans.conflicts().is_empty(),
                "unexpected static conflicts: {:?}",
                report.loans.conflicts()
            );
            let reservation = trace
                .capabilities
                .iter()
                .find(|cap| cap.source == CapabilitySource::CallReservation(push))
                .unwrap();
            let reservation_id = trace.entries[reservation.issue_index].issued_capabilities[0];
            let activation = trace
                .entries
                .iter()
                .find(|entry| entry.event == activated)
                .unwrap();
            let post_access = trace
                .entries
                .iter()
                .find(|entry| entry.event == after)
                .and_then(|entry| entry.access.as_ref())
                .unwrap();
            assert!(!post_access.exercised.contains(&reservation_id));
            assert_eq!(activation.activations.as_ref(), [reservation_id]);
        }
    }
}

#[test]
fn boracle_oracle_call_argument_ends_at_call_effect_before_later_storage_access() {
    let mut fixture = Fixture::new(2);
    let argument_place = fixture.place(0, []);
    let writer = fixture.place(1, []);
    fixture.fresh(argument_place);
    fixture.parts.calls.push(Call {
        id: CallId::new(0),
        label: "call-boundary".to_string(),
        opaque_stores: false,
    });
    let (argument_event, argument) =
        fixture.call_argument_at(CallId::new(0), 0, argument_place, AccessKind::Shared);
    let effect_event = fixture.event(EventKind::CallEffect(CallEffect {
        call: CallId::new(0),
        arguments: vec![argument].into_boxed_slice(),
        results: Box::new([]),
    }));
    fixture.alias(writer, argument_place, AccessKind::Exclusive);
    let storage_write_event = fixture.access_event(writer, UseKind::Write, false);
    let post_call_access_event = fixture.access_event(argument_place, UseKind::Read, false);

    let outcome = run(fixture.finish());
    assert!(
        matches!(outcome, OracleOutcome::CompleteSafe { executions: 1, .. }),
        "a call argument capability must end at its CallEffect before a later storage write \
         and argument access: argument={argument_event:?}, effect={effect_event:?}, \
         storage_write={storage_write_event:?}, post_call_access={post_call_access_event:?}, \
         outcome={outcome:?}"
    );
}

#[test]
fn boracle_oracle_loan_holder_call_argument_exercises_loan_capability() {
    let mut fixture = Fixture::new(3);
    let loan_place = fixture.place(0, []);
    let unrelated_owner = fixture.place(1, []);
    let unrelated_alias = fixture.place(2, []);
    fixture.fresh(loan_place);
    let loan = fixture.loan_issue(loan_place, loan_place, AccessKind::Shared);
    fixture.parts.calls.push(Call {
        id: CallId::new(0),
        label: "loan-holder-argument".to_string(),
        opaque_stores: false,
    });
    let (argument_event, argument) =
        fixture.call_argument_at(CallId::new(0), 0, loan_place, AccessKind::Shared);
    fixture.event(EventKind::CallEffect(CallEffect {
        call: CallId::new(0),
        arguments: vec![argument].into_boxed_slice(),
        results: Box::new([]),
    }));

    fixture.fresh(unrelated_owner);
    fixture.alias(unrelated_alias, unrelated_owner, AccessKind::Shared);
    fixture.access(unrelated_alias, UseKind::Read, false);
    fixture.access(unrelated_owner, UseKind::Write, false);
    fixture.access(unrelated_alias, UseKind::Read, false);

    let trace = conflict_trace(run(fixture.finish()));
    let argument_entry = trace
        .entries
        .iter()
        .find(|entry| entry.event == argument_event)
        .expect("call argument should be traced");
    assert!(
        argument_entry.access.is_some(),
        "call argument should record its access"
    );
    let loan_capability = trace
        .capabilities
        .iter()
        .find(|capability| capability.source == CapabilitySource::Loan(loan))
        .expect("loan should issue a capability");
    assert_eq!(loan_capability.last_exercised, argument_entry.index);
}

#[test]
fn boracle_oracle_trace_and_debug_rendering_are_reproducible() {
    let mut fixture = Fixture::new(7);
    let owner = fixture.place(0, []);
    let owner_field0 = fixture.place(0, [ProjectionElem::Field(0)]);
    let owner_field1 = fixture.place(0, [ProjectionElem::Field(1)]);
    let shared_alias0 = fixture.place(1, []);
    let shared_alias1 = fixture.place(2, []);
    let exclusive_alias0 = fixture.place(3, []);
    let exclusive_alias1 = fixture.place(4, []);
    let child0 = fixture.place(5, []);
    let child1 = fixture.place(6, []);
    fixture.fresh(child0);
    fixture.fresh(child1);
    let aggregate_event = EventId::new(fixture.parts.events.len() as u32);
    fixture.aggregate(
        owner,
        [
            (ProjectionElem::Field(0), child0),
            (ProjectionElem::Field(1), child1),
        ],
    );
    let shared_alias0_event = fixture.alias(shared_alias0, owner_field0, AccessKind::Shared);
    let shared_alias1_event = fixture.alias(shared_alias1, owner_field0, AccessKind::Shared);
    let exclusive_alias0_event =
        fixture.alias(exclusive_alias0, owner_field1, AccessKind::Exclusive);
    let exclusive_alias1_event =
        fixture.alias(exclusive_alias1, owner_field1, AccessKind::Exclusive);
    fixture.access(shared_alias0, UseKind::Read, false);
    fixture.access(shared_alias1, UseKind::Read, false);
    let conflicting_access_event = EventId::new(fixture.parts.events.len() as u32);
    fixture.access(owner_field1, UseKind::Read, false);
    fixture.access(exclusive_alias0, UseKind::Read, false);
    fixture.access(exclusive_alias1, UseKind::Read, false);

    let problem = fixture.finish();
    let first = conflict_trace(run(problem.clone()));
    let second = conflict_trace(run(problem));
    assert_eq!(first, second);
    assert_eq!(first.debug_dump(), second.debug_dump());

    let issue_events = first
        .capabilities
        .iter()
        .map(|capability| capability.issue_event)
        .collect::<Vec<_>>();
    assert_eq!(
        issue_events,
        vec![
            aggregate_event,
            aggregate_event,
            shared_alias0_event,
            shared_alias1_event,
            exclusive_alias0_event,
            exclusive_alias1_event,
        ]
    );
    let conflict = first
        .conflict
        .as_ref()
        .expect("completed trace should report the interval conflict");
    assert_eq!(conflict.access_event, conflicting_access_event);
    let first_exclusive = first
        .capabilities
        .iter()
        .find(|capability| capability.issue_event == exclusive_alias0_event)
        .expect("first exclusive alias should issue a capability");
    assert_eq!(conflict.capability_issue, first_exclusive.issue_index);

    let dump = first.debug_dump();
    let rendered_issue_positions = dump
        .match_indices("issue_event:")
        .map(|(position, _)| position)
        .collect::<Vec<_>>();
    assert_eq!(rendered_issue_positions.len(), issue_events.len());
    assert!(
        rendered_issue_positions
            .windows(2)
            .all(|window| window[0] < window[1])
    );
}

#[test]
fn boracle_oracle_single_alias_params_result_confirmation_is_safe() {
    let mut fixture = Fixture::new(2);
    let argument_place = fixture.place(0, []);
    let result_place = fixture.place(1, []);
    fixture.fresh(argument_place);
    fixture.parts.calls.push(Call {
        id: CallId::new(0),
        label: "alias-result".to_string(),
        opaque_stores: false,
    });
    let (_, argument) =
        fixture.call_argument_at(CallId::new(0), 0, argument_place, AccessKind::Shared);
    fixture.call_effect_result(
        CallId::new(0),
        vec![argument],
        result_place,
        CallResultProvenance::AliasParams(vec![0].into_boxed_slice()),
    );
    fixture.access(result_place, UseKind::Write, true);
    fixture.access(result_place, UseKind::Read, false);

    assert!(matches!(
        run(fixture.finish()),
        OracleOutcome::CompleteSafe { executions: 1, .. }
    ));
}

#[test]
fn boracle_oracle_alias_params_result_slot_write_after_effect_is_safe() {
    let mut fixture = Fixture::new(2);
    let argument_place = fixture.place(0, []);
    let result_place = fixture.place(1, []);
    fixture.fresh(argument_place);
    fixture.parts.calls.push(Call {
        id: CallId::new(0),
        label: "alias-result-write".to_string(),
        opaque_stores: false,
    });
    let (_, argument) =
        fixture.call_argument_at(CallId::new(0), 0, argument_place, AccessKind::Shared);
    fixture.call_effect_result(
        CallId::new(0),
        vec![argument],
        result_place,
        CallResultProvenance::AliasParams(vec![0].into_boxed_slice()),
    );

    // An alias-parameters result is slot-backed: the call's hold on its argument ends at the
    // effect, so a later exclusive write through the result slot reaches the same generation
    // with no live incompatible hold across it and must stay safe. Under the closed
    // alias-installing exception this write fabricated a conflict on the shared argument
    // capability.
    fixture.access(result_place, UseKind::Write, false);
    fixture.access(result_place, UseKind::Read, false);

    assert!(matches!(
        run(fixture.finish()),
        OracleOutcome::CompleteSafe { executions: 1, .. }
    ));
}

#[test]
fn boracle_oracle_call_result_provenance_conflicts_after_argument_mutation() {
    let mut fixture = Fixture::new(2);
    let argument_place = fixture.place(0, []);
    let result_place = fixture.place(1, []);
    fixture.fresh(argument_place);
    fixture.parts.calls.push(Call {
        id: CallId::new(0),
        label: "alias-result-provenance".to_string(),
        opaque_stores: false,
    });
    let (_, argument) =
        fixture.call_argument_at(CallId::new(0), 0, argument_place, AccessKind::Exclusive);
    let effect_event = fixture.call_effect_result(
        CallId::new(0),
        vec![argument],
        result_place,
        CallResultProvenance::AliasParams(vec![0].into_boxed_slice()),
    );
    let argument_write = fixture.access_event(argument_place, UseKind::Write, false);
    fixture.access(result_place, UseKind::Read, false);

    let trace = conflict_trace(run(fixture.finish()));
    let conflict = trace
        .conflict
        .as_ref()
        .expect("call-result provenance should witness the argument mutation");
    assert_eq!(conflict.access_event, argument_write);
    assert_eq!(conflict.access_kind, AccessKind::Exclusive);
    assert_eq!(conflict.capability_kind, AccessKind::Shared);
    let capability = trace
        .capabilities
        .iter()
        .find(|capability| {
            capability.issue_event == effect_event
                && capability.source == CapabilitySource::Provenance
        })
        .expect("AliasParams should issue a provenance capability");
    assert_eq!(capability.kind, AccessKind::Shared);
    assert_eq!(capability.holders, BTreeSet::from([result_place]));
    assert_eq!(capability.target, conflict.access_target.node);
}

#[test]
fn boracle_oracle_write_through_call_result_issues_provenance() {
    let mut fixture = Fixture::new(3);
    let argument_place = fixture.place(0, []);
    let result_referent = fixture.place(1, []);
    let result_place = fixture.place(2, []);
    fixture.fresh(argument_place);
    fixture.fresh(result_referent);
    fixture.alias(result_place, result_referent, AccessKind::Shared);
    fixture.parts.calls.push(Call {
        id: CallId::new(0),
        label: "write-through-alias-result-provenance".to_string(),
        opaque_stores: false,
    });
    let (_, argument) =
        fixture.call_argument_at(CallId::new(0), 0, argument_place, AccessKind::Exclusive);
    let effect_event = fixture.call_effect_result(
        CallId::new(0),
        vec![argument],
        result_place,
        CallResultProvenance::AliasParams(vec![0].into_boxed_slice()),
    );
    let argument_write = fixture.access_event(argument_place, UseKind::Write, false);
    fixture.access(result_place, UseKind::Read, false);

    let trace = conflict_trace(run(fixture.finish()));
    let conflict = trace
        .conflict
        .as_ref()
        .expect("write-through call-result provenance should witness the argument mutation");
    assert_eq!(conflict.access_event, argument_write);
    assert_eq!(conflict.access_kind, AccessKind::Exclusive);
    assert_eq!(conflict.capability_kind, AccessKind::Shared);
    let capability = trace
        .capabilities
        .iter()
        .find(|capability| {
            capability.issue_event == effect_event
                && capability.source == CapabilitySource::Provenance
        })
        .expect("write-through AliasParams should issue a provenance capability");
    assert_eq!(
        conflict.capability_issue, capability.issue_index,
        "the call-result provenance capability must witness the argument mutation"
    );
    assert_eq!(capability.kind, AccessKind::Shared);
    assert_eq!(capability.holders, BTreeSet::from([result_place]));
    assert_eq!(capability.target, conflict.access_target.node);
}

#[test]
fn boracle_oracle_copy_of_decidable_remaining_path_executes() {
    let mut fixture = Fixture::new(3);
    let source = fixture.place(0, []);
    let source_field = fixture.place(0, [ProjectionElem::Field(0)]);
    let destination = fixture.place(1, []);
    let conflicting_alias = fixture.place(2, []);
    fixture.fresh(source);
    fixture.copy(destination, source_field);
    fixture.access(source_field, UseKind::Read, false);
    fixture.access(destination, UseKind::Read, false);
    fixture.alias(conflicting_alias, source_field, AccessKind::Shared);
    fixture.access(conflicting_alias, UseKind::Write, false);

    let trace = conflict_trace(run(fixture.finish()));
    let accesses = trace
        .entries
        .iter()
        .filter_map(|entry| entry.access.as_ref())
        .collect::<Vec<_>>();
    assert_eq!(accesses.len(), 3);
    assert_ne!(accesses[0].target.node, accesses[1].target.node);
}

#[test]
fn boracle_oracle_lazy_projection_materialisation_is_idempotent() {
    let mut fixture = Fixture::new(4);
    let source = fixture.place(0, []);
    let source_field = fixture.place(0, [ProjectionElem::Field(0)]);
    let first_alias = fixture.place(1, []);
    let second_alias = fixture.place(2, []);
    let conflicting_alias = fixture.place(3, []);
    fixture.fresh(source);
    fixture.alias(first_alias, source_field, AccessKind::Shared);
    fixture.alias(second_alias, source_field, AccessKind::Shared);
    fixture.access(first_alias, UseKind::Read, false);
    fixture.access(second_alias, UseKind::Read, false);
    fixture.alias(conflicting_alias, source_field, AccessKind::Shared);
    fixture.access(conflicting_alias, UseKind::Write, false);

    let trace = conflict_trace(run(fixture.finish()));
    let accesses = trace
        .entries
        .iter()
        .filter_map(|entry| entry.access.as_ref())
        .collect::<Vec<_>>();
    assert_eq!(accesses.len(), 3);
    assert_eq!(accesses[0].target.node, accesses[1].target.node);
    assert_eq!(accesses[1].target.node, accesses[2].target.node);
}

#[test]
fn boracle_oracle_rebind_alias_origins_is_typed_inconclusive() {
    let mut fixture = Fixture::new(1);
    let destination = fixture.place(0, []);
    let origin = fixture.origin(OriginKind::Fresh);
    fixture.rebind_alias(destination, vec![origin]);

    match run(fixture.finish()) {
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::RebindAliasOrigins { origins },
            explored,
            ..
        } => {
            assert_eq!(origins.as_ref(), [origin]);
            assert_eq!(explored, 1);
        }
        outcome => panic!("unexpected outcome: {outcome:?}"),
    }
}

#[test]
fn boracle_oracle_rebind_alias_from_place_slot_update_issues_shared_provenance() {
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let destination = fixture.place(1, []);
    fixture.fresh(owner);
    fixture.fresh(destination);
    let rebind_event = fixture.rebind_alias_from_place(destination, owner);
    fixture.access(destination, UseKind::Read, false);
    let owner_write = fixture.access_event(owner, UseKind::Write, false);
    fixture.access(destination, UseKind::Read, false);

    let trace = conflict_trace(run(fixture.finish()));
    let conflict = trace
        .conflict
        .as_ref()
        .expect("the slot update's shared provenance should conflict with the owner write");
    assert_eq!(conflict.access_event, owner_write);
    assert_eq!(conflict.access_kind, AccessKind::Exclusive);
    assert_eq!(conflict.capability_kind, AccessKind::Shared);
    let capability = trace
        .capabilities
        .iter()
        .find(|capability| capability.issue_event == rebind_event)
        .expect("the rebind should issue a capability");
    assert_eq!(capability.source, CapabilitySource::Provenance);
    assert_eq!(capability.kind, AccessKind::Shared);
    assert_eq!(capability.holders, BTreeSet::from([destination]));
    assert_eq!(capability.target, conflict.access_target.node);
    assert_eq!(capability.path, conflict.access_target.path);
}

#[test]
fn boracle_oracle_alias_update_rebind_preserves_referent_and_tracks_incoming_path() {
    let mut fixture = Fixture::new(3);
    let old_referent = fixture.place(0, []);
    let incoming_source = fixture.place(1, []);
    let incoming_dynamic = fixture.place(1, [ProjectionElem::DynamicIndex]);
    let destination = fixture.place(2, []);
    fixture.fresh(old_referent);
    fixture.fresh(incoming_source);
    let alias_event = fixture.alias(destination, old_referent, AccessKind::Exclusive);
    let rebind_event = fixture.rebind_alias_from_place(destination, incoming_dynamic);
    let destination_read = fixture.access_event(destination, UseKind::Read, false);
    let incoming_write = fixture.access_event(incoming_dynamic, UseKind::Write, false);
    fixture.access_event(destination, UseKind::Read, false);

    let trace = conflict_trace(run(fixture.finish()));
    let conflict = trace
        .conflict
        .as_ref()
        .expect("the incoming shared provenance should conflict with its source write");
    assert_eq!(conflict.access_event, incoming_write);
    assert_eq!(conflict.access_kind, AccessKind::Exclusive);
    assert_eq!(conflict.capability_kind, AccessKind::Shared);

    let alias_capability = trace
        .capabilities
        .iter()
        .find(|capability| capability.issue_event == alias_event)
        .expect("the original direct alias should remain installed");
    assert_eq!(alias_capability.source, CapabilitySource::Alias);
    assert_eq!(alias_capability.kind, AccessKind::Exclusive);
    assert_eq!(alias_capability.holders, BTreeSet::from([destination]));
    assert!(alias_capability.explicit_end.is_none());

    let incoming_capability = trace
        .capabilities
        .iter()
        .find(|capability| capability.issue_event == rebind_event)
        .expect("the alias update should retain incoming provenance");
    assert_eq!(incoming_capability.source, CapabilitySource::Provenance);
    assert_eq!(incoming_capability.kind, AccessKind::Shared);
    assert_eq!(incoming_capability.holders, BTreeSet::from([destination]));
    assert_eq!(
        incoming_capability.path.as_ref(),
        [ProjectionElem::DynamicIndex]
    );
    assert_ne!(incoming_capability.target, alias_capability.target);
    assert_eq!(incoming_capability.target, conflict.capability_target.node);
    assert_eq!(incoming_capability.path, conflict.capability_target.path);

    let destination_read = trace
        .entries
        .iter()
        .find(|entry| entry.event == destination_read)
        .and_then(|entry| entry.access.as_ref())
        .expect("the destination read should expose its preserved referent");
    assert_eq!(destination_read.target.node, alias_capability.target);
    assert_eq!(destination_read.target.path, alias_capability.path);
}

#[test]
fn boracle_oracle_direct_alias_definition_replaces_slot_with_alias_capability() {
    let mut fixture = Fixture::new(2);
    let source = fixture.place(0, []);
    let destination = fixture.place(1, []);
    fixture.fresh(source);
    fixture.fresh(destination);
    let alias_event = fixture.alias(destination, source, AccessKind::Exclusive);
    fixture.access(destination, UseKind::Read, false);
    let source_write = fixture.access_event(source, UseKind::Write, false);
    fixture.access(destination, UseKind::Read, false);

    let trace = conflict_trace(run(fixture.finish()));
    let conflict = trace
        .conflict
        .as_ref()
        .expect("the direct alias capability should witness the source mutation");
    assert_eq!(conflict.access_event, source_write);
    assert_eq!(conflict.access_kind, AccessKind::Exclusive);
    assert_eq!(conflict.capability_kind, AccessKind::Exclusive);
    let capability = trace
        .capabilities
        .iter()
        .find(|capability| {
            capability.issue_event == alias_event && capability.source == CapabilitySource::Alias
        })
        .expect("a direct alias definition over a slot should issue an alias capability");
    assert_eq!(capability.kind, AccessKind::Exclusive);
    assert_eq!(capability.holders, BTreeSet::from([destination]));
    assert_eq!(capability.target, conflict.access_target.node);
}

#[test]
fn boracle_oracle_call_result_alias_origins_is_typed_inconclusive() {
    let mut fixture = Fixture::new(1);
    let result_place = fixture.place(0, []);
    fixture.parts.calls.push(Call {
        id: CallId::new(0),
        label: "alias-origins".to_string(),
        opaque_stores: false,
    });
    let origins = vec![ValueOriginId::new(0)].into_boxed_slice();
    fixture.call_effect_result(
        CallId::new(0),
        Vec::new(),
        result_place,
        CallResultProvenance::Alias(origins.clone()),
    );

    match run(fixture.finish()) {
        OracleOutcome::Inconclusive {
            reason:
                OracleLimitReason::CallResultAliasOrigins {
                    call,
                    origins: actual,
                },
            explored,
            ..
        } => {
            assert_eq!(call, CallId::new(0));
            assert_eq!(actual, origins);
            assert_eq!(explored, 1);
        }
        outcome => panic!("unexpected outcome: {outcome:?}"),
    }
}

#[test]
fn boracle_oracle_call_result_unknown_is_typed_inconclusive() {
    let mut fixture = Fixture::new(1);
    let result_place = fixture.place(0, []);
    fixture.parts.calls.push(Call {
        id: CallId::new(0),
        label: "unknown-result".to_string(),
        opaque_stores: false,
    });
    fixture.call_effect_result(
        CallId::new(0),
        Vec::new(),
        result_place,
        CallResultProvenance::Unknown(CallResultUnknownReason::SummaryUnknown),
    );

    match run(fixture.finish()) {
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::CallResultUnknown { call, reason },
            explored,
            ..
        } => {
            assert_eq!(call, CallId::new(0));
            assert_eq!(reason, CallResultUnknownReason::SummaryUnknown);
            assert_eq!(explored, 1);
        }
        outcome => panic!("unexpected outcome: {outcome:?}"),
    }
}

#[test]
fn boracle_oracle_multiple_call_result_alias_params_issue_each_provenance_capability() {
    let mut fixture = Fixture::new(3);
    let first_place = fixture.place(0, []);
    let second_place = fixture.place(1, []);
    let result_place = fixture.place(2, []);
    fixture.fresh(first_place);
    fixture.fresh(second_place);
    fixture.parts.calls.push(Call {
        id: CallId::new(0),
        label: "multiple-results".to_string(),
        opaque_stores: false,
    });
    let (_, first_argument) =
        fixture.call_argument_at(CallId::new(0), 0, first_place, AccessKind::Exclusive);
    let (_, second_argument) =
        fixture.call_argument_at(CallId::new(0), 1, second_place, AccessKind::Exclusive);
    let effect_event = fixture.call_effect_result(
        CallId::new(0),
        vec![first_argument, second_argument],
        result_place,
        CallResultProvenance::AliasParams(vec![0, 1].into_boxed_slice()),
    );
    let first_write = fixture.access_event(first_place, UseKind::Write, false);
    fixture.access(second_place, UseKind::Write, false);
    fixture.access(result_place, UseKind::Read, false);

    let trace = conflict_trace(run(fixture.finish()));
    let conflict = trace
        .conflict
        .as_ref()
        .expect("multiple AliasParams provenance should witness a source mutation");
    assert_eq!(conflict.access_event, first_write);
    assert_eq!(conflict.access_kind, AccessKind::Exclusive);
    assert_eq!(conflict.capability_kind, AccessKind::Shared);
    let provenance_capabilities = trace
        .capabilities
        .iter()
        .filter(|capability| capability.source == CapabilitySource::Provenance)
        .collect::<Vec<_>>();
    assert_eq!(provenance_capabilities.len(), 2);
    assert!(
        provenance_capabilities
            .iter()
            .all(|capability| capability.issue_event == effect_event
                && capability.kind == AccessKind::Shared
                && capability.holders == BTreeSet::from([result_place]))
    );
    assert_ne!(
        provenance_capabilities[0].target,
        provenance_capabilities[1].target
    );
}

#[test]
fn boracle_oracle_executed_event_bound_is_typed_inconclusive() {
    let mut fixture = Fixture::new(1);
    let place = fixture.place(0, []);
    fixture.fresh(place);

    match run_with_bounds(fixture.finish(), OracleBounds::new(256, 0, 8, 4096)) {
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::EventBound { limit },
            explored,
            ..
        } => {
            assert_eq!(limit, 0);
            assert_eq!(explored, 0);
        }
        outcome => panic!("unexpected outcome: {outcome:?}"),
    }
}

#[test]
fn boracle_oracle_dynamic_generation_bound_is_typed_inconclusive() {
    let mut fixture = Fixture::new(1);
    let place = fixture.place(0, []);
    fixture.fresh(place);

    match run_with_bounds(fixture.finish(), OracleBounds::new(256, 4096, 8, 0)) {
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::GenerationBound { limit },
            explored,
            ..
        } => {
            assert_eq!(limit, 0);
            assert_eq!(explored, 1);
        }
        outcome => panic!("unexpected outcome: {outcome:?}"),
    }
}

#[test]
fn boracle_oracle_path_separates_shared_use_and_mutation() {
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let alias = fixture.place(1, []);
    fixture.fresh(owner);
    let mut entry_events = fixture.take_events();
    fixture.branch([BlockId::new(1), BlockId::new(2)]);
    entry_events.extend(fixture.take_events());

    fixture.alias(alias, owner, AccessKind::Shared);
    fixture.access(alias, UseKind::Read, false);
    fixture.terminator(TerminatorEventKind::Return);
    let shared_events = fixture.take_events();

    fixture.access(owner, UseKind::Write, false);
    fixture.terminator(TerminatorEventKind::Return);
    let mutation_events = fixture.take_events();

    let problem = fixture.finish_cfg(
        BTreeMap::from([
            (BlockId::new(0), entry_events),
            (BlockId::new(1), shared_events),
            (BlockId::new(2), mutation_events),
        ]),
        vec![
            CfgEdge::new(BlockId::new(0), BlockId::new(1)),
            CfgEdge::new(BlockId::new(0), BlockId::new(2)),
        ],
        BlockId::new(0),
        vec![BlockId::new(1), BlockId::new(2)],
    );

    match run(problem) {
        OracleOutcome::CompleteSafe { executions, .. } => assert_eq!(executions, 2),
        outcome => panic!("unexpected outcome: {outcome:?}"),
    }
}

#[test]
fn boracle_oracle_branch_join_preserves_swapped_independent_values() {
    let mut fixture = Fixture::new(4);
    let a = fixture.place(0, []);
    let b = fixture.place(1, []);
    let alias_excl = fixture.place(2, []);
    let alias_shared = fixture.place(3, []);
    let lower = BlockId::new(1);
    let higher = BlockId::new(2);
    let join = BlockId::new(3);

    fixture.fresh(a);
    fixture.fresh(b);
    let mut entry_events = fixture.take_events();
    fixture.branch([lower, higher]);
    entry_events.extend(fixture.take_events());

    fixture.alias(alias_excl, a, AccessKind::Exclusive);
    fixture.alias(alias_shared, b, AccessKind::Shared);
    fixture.jump(join);
    let lower_events = fixture.take_events();

    fixture.alias(alias_excl, b, AccessKind::Exclusive);
    fixture.alias(alias_shared, a, AccessKind::Shared);
    fixture.jump(join);
    let higher_events = fixture.take_events();

    fixture.access(alias_excl, UseKind::Write, false);
    fixture.access(alias_shared, UseKind::Read, false);
    fixture.terminator(TerminatorEventKind::Return);
    let join_events = fixture.take_events();

    let problem = fixture.finish_cfg(
        BTreeMap::from([
            (BlockId::new(0), entry_events),
            (lower, lower_events),
            (higher, higher_events),
            (join, join_events),
        ]),
        vec![
            CfgEdge::new(BlockId::new(0), lower),
            CfgEdge::new(BlockId::new(0), higher),
            CfgEdge::new(lower, join),
            CfgEdge::new(higher, join),
        ],
        BlockId::new(0),
        vec![join],
    );

    match run(problem) {
        OracleOutcome::CompleteSafe { executions, .. } => assert_eq!(executions, 2),
        outcome => panic!("unexpected outcome: {outcome:?}"),
    }
}

#[test]
fn boracle_oracle_early_return_does_not_mask_higher_arm_conflict() {
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let alias = fixture.place(1, []);
    let lower = BlockId::new(1);
    let higher = BlockId::new(2);
    fixture.fresh(owner);
    let mut entry_events = fixture.take_events();
    fixture.branch([lower, higher]);
    entry_events.extend(fixture.take_events());

    fixture.terminator(TerminatorEventKind::Return);
    let lower_events = fixture.take_events();

    fixture.alias(alias, owner, AccessKind::Shared);
    fixture.access(alias, UseKind::Read, false);
    let conflict_event = fixture.access_event(owner, UseKind::Write, false);
    fixture.access(alias, UseKind::Read, false);
    fixture.terminator(TerminatorEventKind::Return);
    let higher_events = fixture.take_events();

    let problem = fixture.finish_cfg(
        BTreeMap::from([
            (BlockId::new(0), entry_events),
            (lower, lower_events),
            (higher, higher_events),
        ]),
        vec![
            CfgEdge::new(BlockId::new(0), lower),
            CfgEdge::new(BlockId::new(0), higher),
        ],
        BlockId::new(0),
        vec![lower, higher],
    );

    let trace = conflict_trace(run(problem));
    let conflict = trace
        .conflict
        .as_ref()
        .expect("higher arm access should conflict");
    assert_eq!(conflict.access_event, conflict_event);
    assert_eq!(
        trace
            .entries
            .iter()
            .find(|entry| entry.event == conflict_event)
            .map(|entry| entry.block),
        Some(higher)
    );
}

#[test]
fn boracle_oracle_success_only_alias_does_not_leak_to_error_arm() {
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let alias = fixture.place(1, []);
    let success = BlockId::new(1);
    let error = BlockId::new(2);
    fixture.fresh(owner);
    let mut entry_events = fixture.take_events();
    fixture.branch([success, error]);
    entry_events.extend(fixture.take_events());

    fixture.alias(alias, owner, AccessKind::Shared);
    fixture.access(alias, UseKind::Read, false);
    fixture.terminator(TerminatorEventKind::Return);
    let success_events = fixture.take_events();

    fixture.access(owner, UseKind::Write, false);
    fixture.terminator(TerminatorEventKind::ReturnError);
    let error_events = fixture.take_events();

    let problem = fixture.finish_cfg(
        BTreeMap::from([
            (BlockId::new(0), entry_events),
            (success, success_events),
            (error, error_events),
        ]),
        vec![
            CfgEdge::new(BlockId::new(0), success),
            CfgEdge::new(BlockId::new(0), error),
        ],
        BlockId::new(0),
        vec![success, error],
    );

    match run(problem) {
        OracleOutcome::CompleteSafe { executions, .. } => assert_eq!(executions, 2),
        outcome => panic!("unexpected outcome: {outcome:?}"),
    }
}

#[test]
fn boracle_oracle_error_only_mutation_does_not_leak_to_success_arm() {
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let alias = fixture.place(1, []);
    let success = BlockId::new(1);
    let error = BlockId::new(2);
    fixture.fresh(owner);
    fixture.alias(alias, owner, AccessKind::Shared);
    let mut entry_events = fixture.take_events();
    fixture.branch([success, error]);
    entry_events.extend(fixture.take_events());

    fixture.access(alias, UseKind::Read, false);
    fixture.terminator(TerminatorEventKind::Return);
    let success_events = fixture.take_events();

    fixture.access(owner, UseKind::Write, false);
    fixture.terminator(TerminatorEventKind::ReturnError);
    let error_events = fixture.take_events();

    let problem = fixture.finish_cfg(
        BTreeMap::from([
            (BlockId::new(0), entry_events),
            (success, success_events),
            (error, error_events),
        ]),
        vec![
            CfgEdge::new(BlockId::new(0), success),
            CfgEdge::new(BlockId::new(0), error),
        ],
        BlockId::new(0),
        vec![success, error],
    );

    match run(problem) {
        OracleOutcome::CompleteSafe { executions, .. } => assert_eq!(executions, 2),
        outcome => panic!("unexpected outcome: {outcome:?}"),
    }
}

#[test]
fn boracle_oracle_loop_preserves_slot_role_across_alias_rebinds() {
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let alias = fixture.place(1, []);
    let exit = BlockId::new(1);
    let body = BlockId::new(2);
    fixture.fresh(owner);
    fixture.fresh(alias);
    let mut entry_events = fixture.take_events();
    fixture.branch([exit, body]);
    entry_events.extend(fixture.take_events());

    fixture.terminator(TerminatorEventKind::Return);
    let exit_events = fixture.take_events();

    fixture.alias(alias, owner, AccessKind::Shared);
    fixture.branch([exit, body]);
    let body_events = fixture.take_events();

    let problem = fixture.finish_cfg(
        BTreeMap::from([
            (BlockId::new(0), entry_events),
            (exit, exit_events),
            (body, body_events),
        ]),
        vec![
            CfgEdge::new(BlockId::new(0), exit),
            CfgEdge::new(BlockId::new(0), body),
            CfgEdge::new(body, exit),
            CfgEdge::new(body, body),
        ],
        BlockId::new(0),
        vec![exit],
    );

    // With one and two execution slots, the completed prefixes are respectively the zero-body
    // and one-body paths. Their explored-event totals pin those two paths before truncation.
    match run_with_bounds(problem.clone(), OracleBounds::new(1, 4096, 8, 4096)) {
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::ExecutionBound { limit },
            explored,
            ..
        } => {
            assert_eq!(limit, 1);
            assert_eq!(explored, 4);
        }
        outcome => panic!("unexpected zero-iteration outcome: {outcome:?}"),
    }
    match run_with_bounds(problem.clone(), OracleBounds::new(2, 4096, 8, 4096)) {
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::ExecutionBound { limit },
            explored,
            ..
        } => {
            assert_eq!(limit, 2);
            assert_eq!(explored, 7);
        }
        outcome => panic!("unexpected one-iteration outcome: {outcome:?}"),
    }

    match run(problem) {
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::BlockEntryBound { block, limit },
            explored,
            ..
        } => {
            assert_eq!(block, body);
            assert_eq!(limit, 8);
            assert_eq!(explored, 28);
        }
        outcome => panic!("expected the bounded loop to remain inconclusive: {outcome:?}"),
    }
}

#[test]
fn boracle_oracle_reissued_capability_after_scope_exit_exercises_newest_instance() {
    let mut fixture = Fixture::new(3);
    let owner = fixture.place(0, []);
    let holder = fixture.place(1, []);
    let conflict_alias = fixture.place(2, []);
    fixture.fresh(owner);
    fixture.fresh(holder);

    let first_alias = fixture.alias(holder, owner, AccessKind::Exclusive);
    let first_holder_access = fixture.access_event(holder, UseKind::Read, false);
    let scope_exit = fixture.scope_exit([BindingId::new(1)]);

    // Scope exit clears the holder place and closes its first capability. Reinitialising the
    // holder before the second alias creates a distinct capability, so the second holder access
    // must exercise the newest instance only. A separate later conflict supplies a completed
    // trace without conflating that liveness proof with the holder's own access.
    fixture.fresh(holder);
    let second_alias = fixture.alias(holder, owner, AccessKind::Exclusive);
    let second_holder_access = fixture.access_event(holder, UseKind::Read, false);
    let conflict_alias_event = fixture.alias(conflict_alias, owner, AccessKind::Exclusive);
    let conflicting_access = fixture.access_event(owner, UseKind::Read, false);
    fixture.access(conflict_alias, UseKind::Read, false);

    let trace = conflict_trace(run(fixture.finish()));
    let conflict = trace
        .conflict
        .as_ref()
        .expect("the later conflict must carry its witness");
    assert_eq!(
        conflict.access_event, conflicting_access,
        "the conflict must come from the independent later read"
    );
    let holder_capabilities = trace
        .capabilities
        .iter()
        .filter(|capability| {
            capability.source == CapabilitySource::Alias && capability.holders.contains(&holder)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        holder_capabilities.len(),
        2,
        "the holder must have exactly one capability before and after scope exit"
    );
    assert!(
        holder_capabilities[0].issue_index < holder_capabilities[1].issue_index,
        "reinitialisation must issue a newer capability"
    );
    assert_eq!(holder_capabilities[0].issue_event, first_alias);
    assert_eq!(holder_capabilities[1].issue_event, second_alias);
    assert_eq!(
        holder_capabilities[0].explicit_end,
        Some(scope_exit),
        "scope exit must end the first holder capability"
    );
    assert_eq!(
        holder_capabilities[0].end_reason,
        Some(CapabilityEndReason::HolderRetired)
    );
    assert!(
        holder_capabilities[1].explicit_end.is_none(),
        "the newest holder capability must remain live"
    );

    let first_access = trace
        .entries
        .iter()
        .find(|entry| entry.event == first_holder_access)
        .and_then(|entry| entry.access.as_ref())
        .expect("the first holder access must be traced");
    let second_access = trace
        .entries
        .iter()
        .find(|entry| entry.event == second_holder_access)
        .and_then(|entry| entry.access.as_ref())
        .expect("the second holder access must be traced");
    let holder_capability_ids = holder_capabilities
        .iter()
        .map(|capability| {
            trace
                .capabilities
                .iter()
                .position(|candidate| std::ptr::eq(candidate, *capability))
                .expect("holder capability must belong to the trace")
        })
        .collect::<Vec<_>>();
    assert_eq!(first_access.exercised.len(), 1);
    assert_eq!(
        first_access.exercised[0].raw() as usize,
        holder_capability_ids[0],
        "the first holder access must exercise the first instance"
    );
    assert_eq!(second_access.exercised.len(), 1);
    assert_eq!(
        second_access.exercised[0].raw() as usize,
        holder_capability_ids[1],
        "the second holder access must exercise the newest instance"
    );
    assert_ne!(
        second_access.exercised[0].raw() as usize,
        holder_capability_ids[0],
        "the retired instance must not be exercised after scope exit"
    );
    let witness_id = conflict.capability_id;
    let witness = &trace.capabilities[witness_id.raw() as usize];
    assert_eq!(witness.issue_event, conflict_alias_event);
    assert_eq!(witness.source, CapabilitySource::Alias);
    assert!(witness.holders.contains(&conflict_alias));
    assert!(
        !holder_capability_ids.contains(&(witness_id.raw() as usize)),
        "the independent conflict must not hide the holder exercise proof"
    );
    let _ = (first_alias, second_alias);
}
#[test]
fn boracle_oracle_loop_redefines_alias_without_writing_through() {
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let alias = fixture.place(1, []);
    let exit = BlockId::new(1);
    let body = BlockId::new(2);
    fixture.fresh(owner);
    let mut entry_events = fixture.take_events();
    fixture.branch([exit, body]);
    entry_events.extend(fixture.take_events());

    fixture.terminator(TerminatorEventKind::Return);
    let exit_events = fixture.take_events();

    // A declaration on the back-edge retires the previous binding before installing the next
    // alias. The separate write-through tests above cover explicit Update destinations.
    fixture.access(owner, UseKind::Read, false);
    fixture.alias(alias, owner, AccessKind::Exclusive);
    fixture.access(alias, UseKind::Read, false);
    fixture.branch([exit, body]);
    let body_events = fixture.take_events();

    let problem = fixture.finish_cfg(
        BTreeMap::from([
            (BlockId::new(0), entry_events),
            (exit, exit_events),
            (body, body_events),
        ]),
        vec![
            CfgEdge::new(BlockId::new(0), exit),
            CfgEdge::new(BlockId::new(0), body),
            CfgEdge::new(body, exit),
            CfgEdge::new(body, body),
        ],
        BlockId::new(0),
        vec![exit],
    );

    // The loop cannot be proven complete within either execution budget. Repeated explicit
    // Definitions remain safe prefixes; truncation must stay inconclusive rather than becoming
    // a false CompleteSafe result.
    match run_with_bounds(problem.clone(), OracleBounds::new(1, 4096, 8, 4096)) {
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::ExecutionBound { limit },
            ..
        } => {
            assert_eq!(limit, 1);
        }
        outcome => panic!("unexpected zero-iteration outcome: {outcome:?}"),
    }
    match run_with_bounds(problem.clone(), OracleBounds::new(2, 4096, 8, 4096)) {
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::ExecutionBound { limit },
            ..
        } => {
            assert_eq!(limit, 2);
        }
        outcome => panic!("unexpected one-iteration outcome: {outcome:?}"),
    }
    assert!(
        matches!(run(problem), OracleOutcome::Inconclusive { .. }),
        "repeated definitions must retire the prior alias before its old capability can conflict with a later owner read"
    );
}

#[test]
fn boracle_oracle_break_terminator_executes_exact_successor() {
    assert_single_successor_terminator(
        TerminatorEventKind::Break {
            target: BlockId::new(1),
        },
        BlockId::new(1),
    );
}

#[test]
fn boracle_oracle_continue_terminator_executes_exact_successor() {
    assert_single_successor_terminator(
        TerminatorEventKind::Continue {
            target: BlockId::new(1),
        },
        BlockId::new(1),
    );
}

fn assert_single_successor_terminator(kind: TerminatorEventKind, target: BlockId) {
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let alias = fixture.place(1, []);
    fixture.fresh(owner);
    let mut entry_events = fixture.take_events();
    fixture.terminator(kind);
    entry_events.extend(fixture.take_events());

    fixture.alias(alias, owner, AccessKind::Shared);
    fixture.access(alias, UseKind::Read, false);
    let conflict_event = fixture.access_event(owner, UseKind::Write, false);
    fixture.access(alias, UseKind::Read, false);
    fixture.terminator(TerminatorEventKind::Return);
    let target_events = fixture.take_events();

    let problem = fixture.finish_cfg(
        BTreeMap::from([(BlockId::new(0), entry_events), (target, target_events)]),
        vec![CfgEdge::new(BlockId::new(0), target)],
        BlockId::new(0),
        vec![target],
    );
    let trace = conflict_trace(run(problem));
    assert_eq!(
        trace
            .entries
            .iter()
            .find(|entry| entry.event == conflict_event)
            .map(|entry| entry.block),
        Some(target)
    );
}

#[test]
fn boracle_oracle_runtime_failure_is_explicit_trace_scanned_exit() {
    assert_failure_terminator(TerminatorEventKind::RuntimeFailure);
}

#[test]
fn boracle_oracle_assert_failure_is_explicit_trace_scanned_exit() {
    assert_failure_terminator(TerminatorEventKind::AssertFailure);
}

#[test]
fn boracle_oracle_never_call_is_explicit_trace_scanned_exit() {
    assert_failure_terminator(TerminatorEventKind::NeverCall);
}

#[test]
fn boracle_oracle_checks_arguments_before_a_terminal_call_with_no_stores() {
    for overlap in [false, true] {
        let mut fixture = Fixture::new(2);
        let first = fixture.place(0, []);
        let second = if overlap { first } else { fixture.place(1, []) };
        fixture.fresh(first);
        if !overlap {
            fixture.fresh(second);
        }
        let call = CallId::new(0);
        fixture.parts.calls.push(Call {
            id: call,
            label: "terminal".to_string(),
            opaque_stores: false,
        });
        let (_, shared) = fixture.call_argument_at(call, 0, first, AccessKind::Shared);
        let (exclusive_event, exclusive) =
            fixture.call_argument_at(call, 1, second, AccessKind::Exclusive);
        fixture.event(EventKind::CallEffect(CallEffect {
            call,
            arguments: Box::new([shared, exclusive]),
            results: Box::new([]),
        }));
        fixture.terminator(TerminatorEventKind::NeverCall);

        let entry = BlockId::new(0);
        let events = fixture.take_events();
        let outcome = run(fixture.finish_cfg(
            BTreeMap::from([(entry, events)]),
            Vec::new(),
            entry,
            vec![entry],
        ));
        if overlap {
            let trace = conflict_trace(outcome);
            assert_eq!(trace.conflict.unwrap().access_event, exclusive_event);
        } else {
            assert!(matches!(
                outcome,
                OracleOutcome::CompleteSafe { executions: 1, .. }
            ));
        }
    }
}

fn assert_failure_terminator(kind: TerminatorEventKind) {
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let alias = fixture.place(1, []);
    fixture.fresh(owner);
    fixture.alias(alias, owner, AccessKind::Shared);
    fixture.access(alias, UseKind::Read, false);
    let conflict_event = fixture.access_event(owner, UseKind::Write, false);
    fixture.access(alias, UseKind::Read, false);
    let failure_event = fixture.terminator(kind);
    let events = fixture.take_events();

    let problem = fixture.finish_cfg(
        BTreeMap::from([(BlockId::new(0), events)]),
        Vec::new(),
        BlockId::new(0),
        vec![BlockId::new(0)],
    );

    let trace = conflict_trace(run(problem));
    assert_eq!(
        trace
            .conflict
            .as_ref()
            .map(|conflict| conflict.access_event),
        Some(conflict_event)
    );
    assert_eq!(
        trace.entries.last().map(|entry| entry.event),
        Some(failure_event)
    );
}

#[test]
fn boracle_oracle_unreachable_block_never_executes_or_keeps_capability_live() {
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let alias = fixture.place(1, []);
    let mut entry_events = fixture.take_events();
    fixture.terminator(TerminatorEventKind::Return);
    entry_events.extend(fixture.take_events());

    fixture.fresh(owner);
    fixture.alias(alias, owner, AccessKind::Shared);
    fixture.access(alias, UseKind::Read, false);
    fixture.access(owner, UseKind::Write, false);
    fixture.terminator(TerminatorEventKind::Return);
    let unreachable_events = fixture.take_events();

    let problem = fixture.finish_cfg(
        BTreeMap::from([
            (BlockId::new(0), entry_events),
            (BlockId::new(1), unreachable_events),
        ]),
        Vec::new(),
        BlockId::new(0),
        vec![BlockId::new(0), BlockId::new(1)],
    );
    // The reachable entry creates no generation. Executing the unreachable block would hit this
    // zero generation budget at its Fresh event instead of completing safely.
    assert!(matches!(
        run_with_bounds(problem, OracleBounds::new(256, 4096, 8, 0)),
        OracleOutcome::CompleteSafe { executions: 1, .. }
    ));
}

#[test]
fn boracle_oracle_repeated_loan_issue_is_independent_and_kill_scoped() {
    let mut killed_fixture = Fixture::new(2);
    let owner = killed_fixture.place(0, []);
    let holder = killed_fixture.place(1, []);
    let body = BlockId::new(1);
    let exit = BlockId::new(2);
    killed_fixture.fresh(owner);
    killed_fixture.fresh(holder);
    let mut entry_events = killed_fixture.take_events();
    killed_fixture.jump(body);
    entry_events.extend(killed_fixture.take_events());

    let loan = killed_fixture.loan_issue(owner, holder, AccessKind::Shared);
    killed_fixture.loan_kill(loan);
    killed_fixture.jump(body);
    let body_events = killed_fixture.take_events();
    killed_fixture.terminator(TerminatorEventKind::Return);
    let exit_events = killed_fixture.take_events();
    let killed_problem = killed_fixture.finish_cfg(
        BTreeMap::from([
            (BlockId::new(0), entry_events),
            (body, body_events),
            (exit, exit_events),
        ]),
        vec![
            CfgEdge::new(BlockId::new(0), body),
            CfgEdge::new(body, body),
        ],
        BlockId::new(0),
        vec![exit],
    );

    // Two executions of the static issue and kill events prove that each iteration gets a fresh
    // capability: reusing the ended capability would make the second kill an InfrastructureFailure.
    match run_with_bounds(killed_problem, OracleBounds::new(256, 4096, 2, 4096)) {
        OracleOutcome::Inconclusive {
            reason:
                OracleLimitReason::BlockEntryBound {
                    block: bounded_block,
                    limit,
                },
            explored,
            ..
        } => {
            assert_eq!(bounded_block, body);
            assert_eq!(limit, 2);
            assert_eq!(explored, 9);
        }
        outcome => panic!("unexpected killed-loop outcome: {outcome:?}"),
    }
    let mut ended_fixture = Fixture::new(4);
    let ended_owner = ended_fixture.place(0, []);
    let ended_holder = ended_fixture.place(1, []);
    let ended_conflict_owner = ended_fixture.place(2, []);
    let ended_conflict_alias = ended_fixture.place(3, []);
    let ended_body = BlockId::new(1);
    let ended_exit = BlockId::new(2);
    ended_fixture.fresh(ended_owner);
    ended_fixture.fresh(ended_holder);
    ended_fixture.fresh(ended_conflict_owner);
    let mut ended_entry_events = ended_fixture.take_events();
    ended_fixture.jump(ended_body);
    ended_entry_events.extend(ended_fixture.take_events());

    let ended_loan = ended_fixture.loan_issue(ended_owner, ended_holder, AccessKind::Shared);
    let ended_kill = ended_fixture.loan_kill(ended_loan);
    ended_fixture.jump(ended_exit);
    let ended_body_events = ended_fixture.take_events();
    ended_fixture.alias(
        ended_conflict_alias,
        ended_conflict_owner,
        AccessKind::Shared,
    );
    ended_fixture.access(ended_conflict_alias, UseKind::Read, false);
    let ended_conflict = ended_fixture.access_event(ended_conflict_owner, UseKind::Write, false);
    ended_fixture.access(ended_conflict_alias, UseKind::Read, false);
    ended_fixture.terminator(TerminatorEventKind::Return);
    let ended_exit_events = ended_fixture.take_events();
    let ended_problem = ended_fixture.finish_cfg(
        BTreeMap::from([
            (BlockId::new(0), ended_entry_events),
            (ended_body, ended_body_events),
            (ended_exit, ended_exit_events),
        ]),
        vec![
            CfgEdge::new(BlockId::new(0), ended_body),
            CfgEdge::new(ended_body, ended_exit),
        ],
        BlockId::new(0),
        vec![ended_exit],
    );
    let ended_trace = conflict_trace(run(ended_problem));
    assert_eq!(
        ended_trace
            .conflict
            .as_ref()
            .map(|conflict| conflict.access_event),
        Some(ended_conflict)
    );
    let ended_capability = ended_trace
        .capabilities
        .iter()
        .find(|capability| capability.source == CapabilitySource::Loan(ended_loan))
        .expect("the killed loan should issue a capability");
    let kill_index = ended_trace
        .entries
        .iter()
        .find(|entry| entry.event == ended_kill)
        .map(|entry| entry.index);
    assert_eq!(ended_capability.explicit_end, kill_index);
    assert_eq!(
        ended_capability.end_reason,
        Some(CapabilityEndReason::LoanKill)
    );

    let mut live_fixture = Fixture::new(4);
    let owner = live_fixture.place(0, []);
    let holder = live_fixture.place(1, []);
    let conflict_owner = live_fixture.place(2, []);
    let conflict_alias = live_fixture.place(3, []);
    let exit = BlockId::new(1);
    let body = BlockId::new(2);
    live_fixture.fresh(owner);
    live_fixture.fresh(holder);
    live_fixture.fresh(conflict_owner);
    let mut entry_events = live_fixture.take_events();
    live_fixture.jump(body);
    entry_events.extend(live_fixture.take_events());

    let loan = live_fixture.loan_issue(owner, holder, AccessKind::Shared);
    live_fixture.branch([exit, body]);
    let body_events = live_fixture.take_events();
    live_fixture.alias(conflict_alias, conflict_owner, AccessKind::Shared);
    live_fixture.access(conflict_alias, UseKind::Read, false);
    let conflict_event = live_fixture.access_event(conflict_owner, UseKind::Write, false);
    live_fixture.access(conflict_alias, UseKind::Read, false);
    live_fixture.terminator(TerminatorEventKind::Return);
    let exit_events = live_fixture.take_events();
    let live_problem = live_fixture.finish_cfg(
        BTreeMap::from([
            (BlockId::new(0), entry_events),
            (exit, exit_events),
            (body, body_events),
        ]),
        vec![
            CfgEdge::new(BlockId::new(0), body),
            CfgEdge::new(body, exit),
            CfgEdge::new(body, body),
        ],
        BlockId::new(0),
        vec![exit],
    );

    let trace = conflict_trace(run(live_problem));
    assert_eq!(
        trace
            .conflict
            .as_ref()
            .map(|conflict| conflict.access_event),
        Some(conflict_event)
    );
    let live_capability = trace
        .capabilities
        .iter()
        .find(|capability| capability.source == CapabilitySource::Loan(loan))
        .expect("the un-killed loan iteration should issue a capability");
    assert_eq!(live_capability.explicit_end, None);
}

#[test]
fn boracle_oracle_live_loan_conflict_survives_expired_call_argument() {
    let mut fixture = Fixture::new(2);
    let argument_place = fixture.place(0, []);
    let support_holder = fixture.place(1, []);
    let exit = BlockId::new(1);
    let body = BlockId::new(2);
    let gap = BlockId::new(3);
    fixture.fresh(argument_place);
    fixture.fresh(support_holder);
    let mut entry_events = fixture.take_events();
    fixture.jump(body);
    entry_events.extend(fixture.take_events());

    fixture.parts.calls.push(Call {
        id: CallId::new(0),
        label: "repeated-effect".to_string(),
        opaque_stores: false,
    });
    let (argument_event, argument) =
        fixture.call_argument_at(CallId::new(0), 0, argument_place, AccessKind::Exclusive);
    let effect_event = fixture.event(EventKind::CallEffect(CallEffect {
        call: CallId::new(0),
        arguments: vec![argument].into_boxed_slice(),
        results: Box::new([]),
    }));
    fixture.jump(gap);
    let body_events = fixture.take_events();
    let support_loan = fixture.loan_issue(argument_place, support_holder, AccessKind::Exclusive);
    let support_loan_event = fixture
        .event_ids
        .last()
        .copied()
        .expect("loan issue should append an event");

    let argument_access = fixture.access_event(argument_place, UseKind::Read, false);
    let support_holder_read = fixture.access_event(support_holder, UseKind::Read, false);
    fixture.branch([exit, body]);
    let gap_events = fixture.take_events();

    fixture.terminator(TerminatorEventKind::Return);
    let exit_events = fixture.take_events();

    let problem = fixture.finish_cfg(
        BTreeMap::from([
            (BlockId::new(0), entry_events),
            (exit, exit_events),
            (body, body_events),
            (gap, gap_events),
        ]),
        vec![
            CfgEdge::new(BlockId::new(0), body),
            CfgEdge::new(body, gap),
            CfgEdge::new(gap, exit),
            CfgEdge::new(gap, body),
        ],
        BlockId::new(0),
        vec![exit],
    );

    // The argument read follows its call effect. Its conflict must come from the independent loan,
    // whose separate holder read keeps that capability live past the expired call argument.
    let trace = match run_with_bounds(problem, OracleBounds::new(256, 4096, 8, 4096)) {
        OracleOutcome::RuntimeConflict { trace } => trace,
        outcome => panic!("unexpected live-loan outcome: {outcome:?}"),
    };
    let trace_index_for = |event| {
        trace
            .entries
            .iter()
            .find(|entry| entry.event == event)
            .map(|entry| entry.index)
            .expect("the captured event should execute")
    };
    let conflict = trace
        .conflict
        .as_ref()
        .expect("a conflict outcome carries its witness");
    assert_eq!(conflict.access_event, argument_access);
    assert_eq!(conflict.access_index, trace_index_for(argument_access));
    assert_eq!(conflict.access_kind, AccessKind::Shared);
    assert_eq!(conflict.capability_kind, AccessKind::Exclusive);
    let witness = trace
        .capabilities
        .get(conflict.capability_id.raw() as usize)
        .expect("the conflict witness should name a traced capability");
    assert_eq!(witness.source, CapabilitySource::Loan(support_loan));
    assert_ne!(
        witness.source,
        CapabilitySource::CallArgument(CallId::new(0))
    );
    assert_eq!(
        conflict.capability_issue,
        trace_index_for(support_loan_event)
    );
    let loan_capability = trace
        .capabilities
        .iter()
        .find(|capability| capability.source == CapabilitySource::Loan(support_loan))
        .expect("the supporting loan should issue a capability");
    assert_eq!(
        loan_capability.issue_index,
        trace_index_for(support_loan_event)
    );
    assert_eq!(
        loan_capability.last_exercised,
        trace_index_for(support_holder_read)
    );
    let call_capability = trace
        .capabilities
        .iter()
        .find(|capability| capability.issue_event == argument_event)
        .expect("the call argument should issue a capability");
    let effect_index = trace_index_for(effect_event);
    assert!(effect_index < trace_index_for(support_loan_event));
    assert!(trace_index_for(support_loan_event) < trace_index_for(argument_access));
    assert!(trace_index_for(argument_access) < trace_index_for(support_holder_read));
    assert_eq!(call_capability.call_effect_index, Some(effect_index));
    assert_eq!(call_capability.last_exercised, effect_index);
}

/// A call argument capability's interval reaches the CallEffect of its own call and ends there.
/// The effect is both floor and ceiling, so a second invocation of the same call must be a fresh
/// dynamic instance while the first invocation's capability stays folded onto the first effect.
///
/// The fixture owes its conflict-free first pass to ordering. Each pass issues a shared loan on
/// the argument place after the effect and exercises it through the observation read, so the
/// first pass completes clean and the second invocation's exclusive argument meets the still
/// open loan from the first pass. A conflict on the first pass would end the exploration before
/// the loop edge, which is what hid repeated invocation coverage before this test existed.
#[test]
fn boracle_oracle_second_call_invocation_issues_fresh_argument_capabilities() {
    let mut fixture = Fixture::new(2);
    let argument_place = fixture.place(0, []);
    let observation = fixture.place(1, []);
    let exit = BlockId::new(1);
    let body = BlockId::new(2);
    let gap = BlockId::new(3);
    fixture.fresh(argument_place);
    fixture.fresh(observation);
    let mut entry_events = fixture.take_events();
    fixture.jump(body);
    entry_events.extend(fixture.take_events());

    fixture.parts.calls.push(Call {
        id: CallId::new(0),
        label: "second-invocation".to_string(),
        opaque_stores: false,
    });
    let (argument_event, argument) =
        fixture.call_argument_at(CallId::new(0), 0, argument_place, AccessKind::Exclusive);
    let effect_event = fixture.event(EventKind::CallEffect(CallEffect {
        call: CallId::new(0),
        arguments: vec![argument].into_boxed_slice(),
        results: Box::new([]),
    }));
    fixture.jump(gap);
    let body_events = fixture.take_events();
    let loan = fixture.loan_issue(argument_place, observation, AccessKind::Shared);
    let loan_issue_event = fixture
        .event_ids
        .last()
        .copied()
        .expect("loan issue should append an event");
    let observation_read = fixture.access_event(observation, UseKind::Read, false);
    fixture.branch([exit, body]);
    let gap_events = fixture.take_events();

    fixture.terminator(TerminatorEventKind::Return);
    let exit_events = fixture.take_events();
    let exit_event_count = exit_events.len();

    let problem = fixture.finish_cfg(
        BTreeMap::from([
            (BlockId::new(0), entry_events),
            (exit, exit_events),
            (body, body_events),
            (gap, gap_events),
        ]),
        vec![
            CfgEdge::new(BlockId::new(0), body),
            CfgEdge::new(body, gap),
            CfgEdge::new(gap, exit),
            CfgEdge::new(gap, body),
        ],
        BlockId::new(0),
        vec![exit],
    );

    // The conflict surfaces at the second invocation's argument access, whose trace carries both
    // passes. The first invocation's capability stays capped at the first effect and the loan from
    // the first gap is what survives to meet it.
    let trace = conflict_trace(run(problem.clone()));
    assert_eq!(
        trace.block_entries.get(&body),
        Some(&2),
        "the conflicting execution must run both invocations"
    );
    let argument_entries = trace
        .entries
        .iter()
        .filter(|entry| entry.event == argument_event)
        .map(|entry| entry.index)
        .collect::<Vec<_>>();
    assert_eq!(argument_entries.len(), 2);
    assert!(argument_entries[0] < argument_entries[1]);

    // The conflict is the outstanding shared loan from the first gap, never the expired argument
    // capability: a shared witness is only possible because the exclusive argument interval ended
    // at the first effect.
    let conflict = trace
        .conflict
        .as_ref()
        .expect("a conflict outcome carries its witness");
    assert_eq!(conflict.access_event, argument_event);
    assert_eq!(conflict.access_index, argument_entries[1]);
    assert_eq!(conflict.access_kind, AccessKind::Exclusive);
    assert_eq!(conflict.capability_kind, AccessKind::Shared);
    let outstanding_loan = trace
        .capabilities
        .iter()
        .find(|capability| capability.source == CapabilitySource::Loan(loan))
        .expect("the first pass should issue the outstanding loan");
    assert_eq!(conflict.capability_issue, outstanding_loan.issue_index);

    let loan_issue_entries = trace
        .entries
        .iter()
        .filter(|entry| entry.event == loan_issue_event)
        .map(|entry| entry.index)
        .collect::<Vec<_>>();
    let observation_read_entries = trace
        .entries
        .iter()
        .filter(|entry| entry.event == observation_read)
        .map(|entry| entry.index)
        .collect::<Vec<_>>();
    assert_eq!(loan_issue_entries.len(), 2);
    assert_eq!(observation_read_entries.len(), 2);
    assert_eq!(outstanding_loan.issue_index, loan_issue_entries[0]);
    assert_eq!(
        outstanding_loan.last_exercised, observation_read_entries[1],
        "the second holder read keeps the first loan live across the second invocation"
    );

    // The trace snapshots capabilities in id order, so the position doubles as the capability id.
    let call_argument_rows = trace
        .capabilities
        .iter()
        .enumerate()
        .filter(|(_, capability)| {
            capability.source == CapabilitySource::CallArgument(CallId::new(0))
        })
        .collect::<Vec<_>>();
    assert_eq!(
        call_argument_rows.len(),
        2,
        "both invocations should issue their own capability"
    );
    let (first_id, first_capability) = call_argument_rows[0];
    let (second_id, second_capability) = call_argument_rows[1];

    let effect_entries = trace
        .entries
        .iter()
        .filter(|entry| entry.event == effect_event)
        .map(|entry| entry.index)
        .collect::<Vec<_>>();
    assert_eq!(effect_entries.len(), 2);
    let first_effect_index = effect_entries[0];
    assert_eq!(first_capability.issue_index, argument_entries[0]);
    assert_eq!(first_capability.call_effect_index, Some(first_effect_index));
    assert_eq!(
        first_capability.last_exercised, first_effect_index,
        "the first invocation's capability must stay capped at the first effect across the loop"
    );

    let second_effect_index = effect_entries[1];
    assert_eq!(second_capability.issue_index, argument_entries[1]);
    assert_eq!(second_capability.issue_event, argument_event);
    assert_eq!(
        second_capability.call_effect_index,
        Some(second_effect_index),
        "the second invocation's fresh capability must reach the second effect"
    );
    assert_eq!(second_capability.last_exercised, second_effect_index);

    let second_access = trace.entries[argument_entries[1]]
        .access
        .as_ref()
        .expect("the second argument access should be traced");
    assert!(
        !second_access
            .exercised
            .iter()
            .any(|id| id.raw() == first_id as u32),
        "the first invocation's capability must be absent from the second argument access"
    );
    assert_eq!(
        second_access
            .exercised
            .iter()
            .map(|id| id.raw())
            .collect::<Vec<_>>(),
        vec![second_id as u32],
        "the second argument access must exercise its own fresh capability only"
    );

    // The first pass completes on the safe exit path before enumeration reaches the loop
    // continuation. A body bound of one then truncates before the second argument event, and the
    // explored count includes the exit-path events dispatched before that repeated body prefix.
    match run_with_bounds(problem, OracleBounds::new(256, 4096, 1, 4096)) {
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::BlockEntryBound { block, limit },
            explored,
            completed_executions,
        } => {
            assert_eq!(block, body);
            assert_eq!(limit, 1);
            assert_eq!(completed_executions, 1);
            assert_eq!(explored, argument_entries[1] + exit_event_count);
        }
        outcome => panic!("unexpected bounded second-invocation outcome: {outcome:?}"),
    }
}

/// The exercise guard is outcome-masked by the interval cap, so its contract lives in the
/// recorded exercise bookkeeping. This probes `exercise_capabilities` directly: a call argument
/// capability whose effect has run must be skipped, leaving `last_exercised` at the effect, while
/// a live capability over the same place stays exercisable at the same late index.
#[test]
fn boracle_oracle_exercise_capabilities_skip_expired_call_argument() {
    let mut fixture = Fixture::new(1);
    let argument_place = fixture.place(0, []);
    fixture.fresh(argument_place);
    fixture.parts.calls.push(Call {
        id: CallId::new(0),
        label: "expired-argument".to_string(),
        opaque_stores: false,
    });
    let (argument_event, argument) =
        fixture.call_argument_at(CallId::new(0), 0, argument_place, AccessKind::Exclusive);
    let effect_event = fixture.event(EventKind::CallEffect(CallEffect {
        call: CallId::new(0),
        arguments: vec![argument].into_boxed_slice(),
        results: Box::new([]),
    }));
    let problem = fixture.finish();
    let effect_index = effect_event.index();

    let mut state = OracleState::new(&problem);
    let generation = state
        .issue_generation(1)
        .expect("the fixture needs one runtime generation");
    state.set_state(
        argument_place,
        RuntimePlaceState::Slot {
            current: generation,
        },
    );
    let target = RuntimeAccessTarget {
        node: generation,
        path: Box::new([]),
    };
    let argument_capability = state
        .issue_capability(
            AccessKind::Exclusive,
            target.clone(),
            BTreeSet::from([argument_place]),
            argument_event.index(),
            argument_event,
            CapabilitySource::CallArgument(CallId::new(0)),
        )
        .expect("the call argument capability should issue");
    state.extend_call_capabilities(CallId::new(0), effect_index);
    let loan_capability = state
        .issue_capability(
            AccessKind::Exclusive,
            target.clone(),
            BTreeSet::from([argument_place]),
            effect_index,
            effect_event,
            CapabilitySource::Loan(LoanId::new(0)),
        )
        .expect("the loan capability should issue");

    let post_effect = effect_index + 3;
    let exercised =
        exercise_capabilities(&problem, &mut state, argument_place, &target, post_effect)
            .expect("the live loan should stay exercisable past the call effect");
    assert_eq!(
        exercised.as_ref(),
        &[loan_capability],
        "an access after the effect must not exercise the expired call argument capability"
    );
    assert_eq!(
        state
            .capabilities
            .get(&argument_capability)
            .expect("the expired capability should remain recorded")
            .last_exercised,
        effect_index,
        "a post-effect access must leave the expired call argument capability's last exercise at the effect"
    );
}

/// The interval scan owns the conflict outcome. Even if a post-effect exercise ever drags
/// `last_exercised` past the recorded effect (which the exercise guard exists to prevent), the
/// clamp in `interval_end` must fold the ceiling back onto the effect so the legal later access is
/// never reported as a conflict.
#[test]
fn boracle_oracle_call_effect_ceiling_clamps_dragged_call_argument_interval() {
    let mut fixture = Fixture::new(1);
    let argument_place = fixture.place(0, []);
    fixture.fresh(argument_place);
    fixture.parts.calls.push(Call {
        id: CallId::new(0),
        label: "ceiling".to_string(),
        opaque_stores: false,
    });
    let (argument_event, argument) =
        fixture.call_argument_at(CallId::new(0), 0, argument_place, AccessKind::Exclusive);
    let effect_event = fixture.event(EventKind::CallEffect(CallEffect {
        call: CallId::new(0),
        arguments: vec![argument].into_boxed_slice(),
        results: Box::new([]),
    }));
    let problem = fixture.finish();
    let effect_index = effect_event.index();

    let mut state = OracleState::new(&problem);
    let generation = state
        .issue_generation(1)
        .expect("the fixture needs one runtime generation");
    state.set_state(
        argument_place,
        RuntimePlaceState::Slot {
            current: generation,
        },
    );
    let target = RuntimeAccessTarget {
        node: generation,
        path: Box::new([]),
    };
    let capability = state
        .issue_capability(
            AccessKind::Exclusive,
            target.clone(),
            BTreeSet::from([argument_place]),
            argument_event.index(),
            argument_event,
            CapabilitySource::CallArgument(CallId::new(0)),
        )
        .expect("the call argument capability should issue");
    state.extend_call_capabilities(CallId::new(0), effect_index);

    // Simulate the exercise the guard prevents: a later access drags `last_exercised` past the
    // recorded effect before any scan sees the capability.
    let post_effect = effect_index + 3;
    state
        .capabilities
        .get_mut(&capability)
        .expect("the simulated capability should be recorded")
        .last_exercised = post_effect;
    assert_eq!(
        state
            .capabilities
            .get(&capability)
            .expect("the simulated capability should be recorded")
            .interval_end(),
        effect_index,
        "the recorded call effect must clamp the interval ceiling"
    );

    let dragged_entry = TraceEntry {
        index: post_effect - 1,
        event: argument_event,
        point: PointId::new(0),
        block: BlockId::new(0),
        access: Some(TraceAccess {
            place: argument_place,
            kind: AccessKind::Shared,
            target: target.clone(),
            ancestor_nodes: Box::new([]),
            definition: false,
            reservation: false,
            exercised: Box::new([]),
        }),
        issued_capabilities: Box::new([]),
        activations: Box::new([]),
        activation_ancestors: BTreeMap::new(),
        ended_capabilities: Box::new([]),
    };
    let scan = find_interval_conflict(&problem, &[dragged_entry], &state.capabilities)
        .expect("the fixture should not hold an undecidable pair");
    assert!(
        scan.is_none(),
        "the call effect ceiling must clamp the dragged interval: {scan:?}"
    );
}

#[test]
fn boracle_oracle_call_effect_respects_explicit_end() {
    let mut fixture = Fixture::new(3);
    let argument_place = fixture.place(0, []);
    let conflict_owner = fixture.place(1, []);
    let conflict_alias = fixture.place(2, []);
    fixture.fresh(argument_place);
    fixture.fresh(conflict_owner);
    fixture.parts.calls.push(Call {
        id: CallId::new(0),
        label: "ended-argument".to_string(),
        opaque_stores: false,
    });
    let (argument_event, argument) =
        fixture.call_argument_at(CallId::new(0), 0, argument_place, AccessKind::Exclusive);
    let scope_exit_event = fixture.scope_exit([BindingId::new(0)]);
    let effect_event = fixture.event(EventKind::CallEffect(CallEffect {
        call: CallId::new(0),
        arguments: vec![argument].into_boxed_slice(),
        results: Box::new([]),
    }));
    fixture.alias(conflict_alias, conflict_owner, AccessKind::Shared);
    fixture.access(conflict_alias, UseKind::Read, false);
    let conflict_event = fixture.access_event(conflict_owner, UseKind::Write, false);
    fixture.access(conflict_alias, UseKind::Read, false);
    fixture.terminator(TerminatorEventKind::Return);
    let events = fixture.take_events();

    let problem = fixture.finish_cfg(
        BTreeMap::from([(BlockId::new(0), events)]),
        Vec::new(),
        BlockId::new(0),
        vec![BlockId::new(0)],
    );
    let trace = conflict_trace(run(problem));
    let capability = trace
        .capabilities
        .iter()
        .find(|capability| capability.source == CapabilitySource::CallArgument(CallId::new(0)))
        .expect("call argument should issue a capability");
    assert_eq!(capability.explicit_end, Some(scope_exit_event));
    assert_eq!(
        capability.end_reason,
        Some(CapabilityEndReason::HolderRetired)
    );
    assert_eq!(capability.call_effect_index, Some(effect_event.index()));
    assert_eq!(capability.last_exercised, capability.issue_index);
    assert_eq!(
        trace
            .conflict
            .as_ref()
            .map(|conflict| conflict.access_event),
        Some(conflict_event)
    );
    assert!(
        trace
            .entries
            .iter()
            .any(|entry| entry.event == argument_event)
    );
}

#[test]
fn boracle_oracle_update_through_shared_alias_conflicts_at_the_write() {
    // An Update through a shared alias is a conflict-checked mutation, while a Define would
    // retire the old alias and install an independent value.
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let alias = fixture.place(1, []);
    fixture.fresh(owner);
    fixture.alias(alias, owner, AccessKind::Shared);
    let update_write = fixture.binding_write(BindingDestination::Update(alias));
    fixture.rebind_fresh(alias);

    let trace = conflict_trace(run(fixture.finish()));
    let conflict = trace
        .conflict
        .as_ref()
        .expect("an Update through a shared alias must conflict at its paired write");
    assert_eq!(conflict.access_event, update_write);
    assert_eq!(conflict.access_kind, AccessKind::Exclusive);
    assert_eq!(conflict.capability_kind, AccessKind::Shared);
}

#[test]
fn boracle_oracle_alias_params_provenance_survives_its_confirming_write() {
    // The real builder shape: `CallEffect` with `AliasParams` binds a fresh result generation
    // and issues provenance capabilities, then the builder emits the confirming defining
    // access for the result place. That confirmation must retire neither the bound generation
    // nor the provenance capabilities, or every later use degrades into a retired-holder
    // exercise and the argument mutation below reports safe.
    let mut fixture = Fixture::new(2);
    let argument_place = fixture.place(0, []);
    let result_place = fixture.place(1, []);
    fixture.fresh(argument_place);
    fixture.parts.calls.push(Call {
        id: CallId::new(0),
        label: "confirmed-alias-result".to_string(),
        opaque_stores: false,
    });
    let (_, argument) =
        fixture.call_argument_at(CallId::new(0), 0, argument_place, AccessKind::Shared);
    fixture.call_effect_result(
        CallId::new(0),
        vec![argument],
        result_place,
        CallResultProvenance::AliasParams(vec![0].into_boxed_slice()),
    );
    fixture.binding_write(BindingDestination::Define(result_place));
    let argument_mutation = fixture.access_event(argument_place, UseKind::Write, false);
    fixture.access(result_place, UseKind::Read, false);

    let trace = conflict_trace(run(fixture.finish()));
    let conflict = trace.conflict.as_ref().expect(
        "provenance capabilities issued by AliasParams must survive their confirming write \
         and witness the argument mutation",
    );
    assert_eq!(conflict.access_event, argument_mutation);
    assert_eq!(conflict.access_kind, AccessKind::Exclusive);
    assert_eq!(conflict.capability_kind, AccessKind::Shared);
    let capability = trace
        .capabilities
        .iter()
        .find(|capability| capability.source == CapabilitySource::Provenance)
        .expect("AliasParams should issue a provenance capability");
    assert_eq!(capability.holders, BTreeSet::from([result_place]));
    assert_eq!(capability.target, conflict.access_target.node);
    assert!(
        capability.explicit_end.is_none(),
        "the confirming write must not retire the provenance capability it confirms: \
         {capability:?}"
    );
}

#[test]
fn boracle_native_result_slots_preserve_shared_origin_overlap() {
    let mut fixture = Fixture::new(3);
    let first = fixture.place(0, []);
    let second = fixture.place(1, []);
    let holder = fixture.place(2, []);
    let call = CallId::new(0);
    fixture.parts.calls.push(Call {
        id: call,
        label: "shared-native-results".to_string(),
        opaque_stores: false,
    });
    let origin = fixture.origin(OriginKind::CallResult {
        call,
        provenance: CallResultProvenance::Fresh,
    });
    fixture.event(EventKind::CallEffect(CallEffect {
        call,
        arguments: Box::new([]),
        results: vec![
            CallResult {
                destination: BindingDestination::Define(first),
                origin,
            },
            CallResult {
                destination: BindingDestination::Define(second),
                origin,
            },
        ]
        .into_boxed_slice(),
    }));
    fixture.binding_write(BindingDestination::Define(first));
    fixture.binding_write(BindingDestination::Define(second));
    fixture.alias(holder, first, AccessKind::Shared);
    let mutation = fixture.access_event(second, UseKind::Write, false);
    fixture.access(holder, UseKind::Read, false);
    let problem = fixture.finish();
    let reference =
        super::super::BoracleSolver::solve(&problem).expect("native ordered results should solve");
    assert!(!reference.loans.conflicts().is_empty());
    let trace = conflict_trace(run(problem));
    assert_eq!(
        trace
            .conflict
            .expect("shared result provenance must overlap")
            .access_event,
        mutation,
    );
}

#[test]
fn boracle_call_argument_origins_follow_event_order_at_a_shared_point() {
    let mut fixture = Fixture::new(2);
    let argument_place = fixture.place(0, []);
    let result_place = fixture.place(1, []);
    let point = fixture.new_point();
    let initial = fixture.origin(OriginKind::Fresh);
    fixture.event_at(
        point,
        EventKind::Fresh {
            destination: BindingDestination::Define(argument_place),
            origin: initial,
        },
    );
    let replacement = fixture.origin(OriginKind::Fresh);
    fixture.event_at(
        point,
        EventKind::Fresh {
            destination: BindingDestination::Define(argument_place),
            origin: replacement,
        },
    );
    let call = CallId::new(0);
    fixture.parts.calls.push(Call {
        id: call,
        label: "shared-point-ordered-argument".to_string(),
        opaque_stores: false,
    });
    let use_id = UseId::new(fixture.parts.uses.len() as u32);
    fixture.parts.uses.push(Use {
        id: use_id,
        point,
        place: argument_place,
        kind: UseKind::Read,
        definition: false,
    });
    let argument = CallArgument {
        place: argument_place,
        access: AccessKind::Shared,
        reserve_then_activate: false,
        use_id,
    };
    fixture.event_at(
        point,
        EventKind::CallArgument {
            call,
            index: 0,
            argument: argument.clone(),
        },
    );
    let result_event = fixture.call_effect_result(
        call,
        vec![argument],
        result_place,
        CallResultProvenance::AliasParams(vec![0].into_boxed_slice()),
    );
    let confirmation = fixture.binding_write(BindingDestination::Define(result_place));
    let mutation = fixture.access_event(argument_place, UseKind::Write, false);
    fixture.access(result_place, UseKind::Read, false);
    let problem = fixture.finish();
    let reference = super::super::BoracleSolver::solve(&problem)
        .expect("ordered same-point call argument should solve");
    assert_eq!(
        reference
            .origin
            .origins_after_event(result_event, result_place),
        Some([replacement].as_slice()),
        "the result must retain the replacement observed by the argument event",
    );
    let provenance_loan = reference
        .loans
        .loans()
        .iter()
        .find(|loan| {
            loan.issue_event == Some(result_event) && loan.holders.as_ref() == [result_place]
        })
        .expect("the call result must retain its provenance loan");
    assert_eq!(provenance_loan.origins.as_ref(), [replacement]);
    assert!(
        !provenance_loan
            .kills
            .contains(&problem.events()[confirmation.index()].point),
        "the call's confirming write must not retire the provenance it just installed",
    );
    assert!(
        reference
            .loans
            .conflicts()
            .iter()
            .any(|conflict| conflict.access_event == mutation),
        "the reference must reject mutation while the replacement result remains observed",
    );
    let trace = conflict_trace(run(problem));
    assert_eq!(
        trace
            .conflict
            .expect("the oracle must observe the same live replacement")
            .access_event,
        mutation,
    );
}

#[test]
fn boracle_alias_result_loans_preserve_repeated_argument_event_owners() {
    let mut fixture = Fixture::new(2);
    let argument_place = fixture.place(0, []);
    let result_place = fixture.place(1, []);
    let initial = fixture.origin(OriginKind::Fresh);
    fixture.event(EventKind::Fresh {
        destination: BindingDestination::Define(argument_place),
        origin: initial,
    });
    let call = CallId::new(0);
    fixture.parts.calls.push(Call {
        id: call,
        label: "repeated-place-ordered-arguments".to_string(),
        opaque_stores: false,
    });
    let (_, first_argument) = fixture.call_argument_at(call, 0, argument_place, AccessKind::Shared);
    let replacement = fixture.origin(OriginKind::Fresh);
    fixture.event(EventKind::Fresh {
        destination: BindingDestination::Define(argument_place),
        origin: replacement,
    });
    let (_, second_argument) =
        fixture.call_argument_at(call, 1, argument_place, AccessKind::Shared);
    let result_event = fixture.call_effect_result(
        call,
        vec![first_argument, second_argument],
        result_place,
        CallResultProvenance::Alias(vec![replacement].into_boxed_slice()),
    );
    let confirmation = fixture.binding_write(BindingDestination::Define(result_place));
    let mutation = fixture.access_event(argument_place, UseKind::Write, false);
    fixture.access(result_place, UseKind::Read, false);
    let problem = fixture.finish();
    let reference = super::super::BoracleSolver::solve(&problem)
        .expect("repeated-place ordered arguments should solve");
    assert_eq!(
        reference
            .origin
            .origins_after_event(result_event, result_place),
        Some([replacement].as_slice()),
    );
    let provenance_loans = reference
        .loans
        .loans()
        .iter()
        .filter(|loan| {
            loan.issue_event == Some(result_event) && loan.holders.as_ref() == [result_place]
        })
        .collect::<Vec<_>>();
    assert_eq!(
        provenance_loans
            .iter()
            .map(|loan| loan.origins.as_ref())
            .collect::<Vec<_>>(),
        vec![[initial].as_slice(), [replacement].as_slice()],
        "each repeated-place argument must retain the origin its own event observed",
    );
    assert!(
        provenance_loans.iter().all(|loan| {
            !loan
                .kills
                .contains(&problem.events()[confirmation.index()].point)
        }),
        "the confirming write must preserve both argument provenance loans"
    );
    assert!(
        reference
            .loans
            .conflicts()
            .iter()
            .any(|conflict| conflict.access_event == mutation),
        "the replacement's result observation must block mutation of that replacement",
    );
}

#[test]
fn boracle_oracle_projection_onto_residual_path_is_typed_inconclusive() {
    // A slot stores a bare generation, so installing `target.node` for a projection whose
    // descent leaves a residual undecidable path would make the destination compare equal to
    // the whole base node and manufacture the definite overlap the contract classifies as
    // UNDECIDABLE. The Copy and Aggregate arms refuse the same shape, so the projection must
    // take the identical typed refusal before installing anything.
    let mut fixture = Fixture::new(2);
    let source = fixture.place(0, []);
    let source_dynamic = fixture.place(0, [ProjectionElem::DynamicIndex]);
    let destination = fixture.place(1, []);
    fixture.fresh(source);
    fixture.projection(source_dynamic, destination, ProjectionElem::Field(0));

    match run(fixture.finish()) {
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::UndecidableOverlap { left, right },
            ..
        } => {
            assert_eq!(left.node, right.node);
            assert!(
                left.path.as_ref()
                    == [ProjectionElem::DynamicIndex, ProjectionElem::Field(0)].as_slice(),
                "the refusal must carry the residual projection path: {left:?}"
            );
            assert!(right.path.is_empty());
        }
        outcome => panic!(
            "a residual-path projection must refuse typed before installing a slot: {outcome:?}"
        ),
    }
}

#[test]
fn boracle_oracle_rebind_alias_from_place_with_residual_path_is_typed_inconclusive() {
    // The rebind's slot generation is `resolve(place).node` by contract, so a source that
    // keeps a residual undecidable path has no generation to hand over. Collapsing it onto
    // the base node would fabricate the definite overlap the contract calls UNDECIDABLE.
    let mut fixture = Fixture::new(2);
    let source = fixture.place(0, []);
    let source_dynamic = fixture.place(0, [ProjectionElem::DynamicIndex]);
    let destination = fixture.place(1, []);
    fixture.fresh(source);
    fixture.rebind_alias_from_place(destination, source_dynamic);

    match run(fixture.finish()) {
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::UndecidableOverlap { left, right },
            ..
        } => {
            assert_eq!(left.node, right.node);
            assert_eq!(
                left.path.as_ref(),
                [ProjectionElem::DynamicIndex].as_slice()
            );
            assert!(right.path.is_empty());
        }
        outcome => panic!(
            "a residual-path rebind source must refuse typed before installing a slot: \
             {outcome:?}"
        ),
    }
}

#[test]
fn boracle_oracle_alias_replacing_slot_preserves_residual_source_path() {
    // A direct place definition replaces the old slot with an alias and keeps the residual path.
    let mut fixture = Fixture::new(2);
    let source = fixture.place(0, []);
    let source_dynamic = fixture.place(0, [ProjectionElem::DynamicIndex]);
    let destination = fixture.place(1, []);
    fixture.fresh(source);
    fixture.fresh(destination);
    fixture.alias(destination, source_dynamic, AccessKind::Shared);

    let alias_event = fixture
        .event_ids
        .last()
        .copied()
        .expect("alias event should exist");
    let trace = match run(fixture.finish()) {
        OracleOutcome::CompleteSafe { trace, .. } => trace,
        outcome => panic!("a direct alias definition should retain its residual path: {outcome:?}"),
    };
    let capability = trace
        .capabilities
        .iter()
        .find(|capability| capability.issue_event == alias_event)
        .expect("the direct alias should issue its own capability");
    assert_eq!(capability.source, CapabilitySource::Alias);
    assert_eq!(
        capability.path.as_ref(),
        [ProjectionElem::DynamicIndex].as_slice(),
        "replacing a slot must preserve the direct source's residual path"
    );

    // The same residual alias onto an unavailable destination also keeps its path.
    let mut faithful = Fixture::new(2);
    let faithful_source = faithful.place(0, []);
    let faithful_dynamic = faithful.place(0, [ProjectionElem::DynamicIndex]);
    let faithful_alias = faithful.place(1, []);
    faithful.fresh(faithful_source);
    faithful.alias(faithful_alias, faithful_dynamic, AccessKind::Shared);
    let direct = faithful.access_event(faithful_alias, UseKind::Write, false);
    let trace = conflict_trace(run(faithful.finish()));
    let conflict = trace.conflict.as_ref().unwrap_or_else(|| {
        panic!("the faithful residual alias must carry its path into the witness")
    });
    assert_eq!(conflict.access_event, direct);
    assert_eq!(
        conflict.capability_target.path.as_ref(),
        [ProjectionElem::DynamicIndex].as_slice(),
        "an installed alias must keep its residual path instead of collapsing onto the base \
         node: {conflict:?}"
    );
}

#[test]
fn boracle_oracle_bare_slot_rebind_retires_overlapping_projection_holder() {
    // The generated corpus emits a provenance capability held by a projected child place and
    // then rebinds the root with no paired defining access. The transition's slot row must
    // retire every holder that structurally overlaps the destination (`holder_kills`,
    // `loans.rs:790-805`), so the stale capability cannot be dragged across the source
    // mutation by the later holder read and fabricate a conflict.
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let owner_field = fixture.place(0, [ProjectionElem::Field(0)]);
    let source = fixture.place(1, []);
    fixture.fresh(source);
    fixture.aggregate(owner, [(ProjectionElem::Field(0), source)]);
    fixture.access(owner_field, UseKind::Read, false);
    fixture.rebind_fresh(owner);
    let source_mutation = fixture.access_event(source, UseKind::Write, false);
    fixture.access(owner_field, UseKind::Read, false);

    match run(fixture.finish()) {
        OracleOutcome::CompleteSafe { executions: 1, .. } => {}
        outcome => panic!(
            "a bare rebind of the root must end the capability held by the covered \
             projection instead of surviving the source mutation: {outcome:?}, write: \
             {source_mutation:?}"
        ),
    }
}

#[test]
fn boracle_oracle_install_definition_retires_overlapping_holder_on_unavailable_destination() {
    // Exercise the transition owner's retirement invariant directly. Normalized LoanIssue
    // requires available holders, so it cannot construct this unavailable-parent state.
    let mut fixture = Fixture::new(1);
    let value = fixture.place(0, []);
    let value_field = fixture.place(0, [ProjectionElem::Field(0)]);
    let problem = fixture.finish();
    let place_index = PlaceIndex::new(&problem);
    let mut state = OracleState::new(&problem);
    let generation = state.issue_generation(1).expect("the seed generation fits");
    let capability = state
        .issue_capability(
            AccessKind::Shared,
            RuntimeAccessTarget {
                node: generation,
                path: Box::new([]),
            },
            BTreeSet::from([value_field]),
            0,
            EventId::new(0),
            CapabilitySource::Alias,
        )
        .expect("the state-owned capability should issue");
    assert_eq!(state.state(value).unwrap(), RuntimePlaceState::Unavailable);

    let transition = state
        .apply_definition_transition(
            &problem,
            &place_index,
            BindingDestination::Define(value),
            DefinitionEventKind::Value,
            DefinitionRole::Slot {
                current: generation,
            },
            1,
        )
        .expect("the definition must install its slot and retire overlapping holders");
    let DefinitionTransition::Installed {
        retired_capabilities,
        ..
    } = transition
    else {
        panic!("an unavailable destination must take the installation row");
    };
    assert_eq!(retired_capabilities.as_ref(), [capability].as_slice());
    let capability = state
        .capabilities
        .get(&capability)
        .expect("the ended capability remains available for inspection");
    assert_eq!(capability.explicit_end, Some(1));
    assert!(capability.retired_holders.contains(&value_field));
}

fn safe_and_closed_cycle_problem() -> BorrowProblem {
    let mut fixture = Fixture::new(0);
    let safe = BlockId::new(1);
    let loop_block = BlockId::new(2);
    fixture.jump(loop_block);
    let entry_events = fixture.take_events();

    fixture.terminator(TerminatorEventKind::Return);
    let safe_events = fixture.take_events();

    fixture.branch([safe, loop_block]);
    let loop_events = fixture.take_events();

    fixture.finish_cfg(
        BTreeMap::from([
            (BlockId::new(0), entry_events),
            (safe, safe_events),
            (loop_block, loop_events),
        ]),
        vec![
            CfgEdge::new(BlockId::new(0), loop_block),
            CfgEdge::new(loop_block, loop_block),
            CfgEdge::new(loop_block, safe),
        ],
        BlockId::new(0),
        vec![safe],
    )
}

fn scope_exit_closed_cycle_problem() -> BorrowProblem {
    let mut fixture = Fixture::new(1);
    fixture.place(0, []);
    let safe = BlockId::new(1);
    let loop_block = BlockId::new(2);
    fixture.jump(loop_block);
    let entry_events = fixture.take_events();

    fixture.scope_exit([BindingId::new(0)]);
    fixture.branch([safe, loop_block]);
    let loop_events = fixture.take_events();

    fixture.terminator(TerminatorEventKind::Return);
    let safe_events = fixture.take_events();

    fixture.finish_cfg(
        BTreeMap::from([
            (BlockId::new(0), entry_events),
            (safe, safe_events),
            (loop_block, loop_events),
        ]),
        vec![
            CfgEdge::new(BlockId::new(0), loop_block),
            CfgEdge::new(loop_block, loop_block),
            CfgEdge::new(loop_block, safe),
        ],
        BlockId::new(0),
        vec![safe],
    )
}

#[test]
fn boracle_oracle_scope_exit_closed_cycle_is_non_terminating_cycle() {
    match run_with_bounds(
        scope_exit_closed_cycle_problem(),
        OracleBounds::new(256, 4096, 8, 4096),
    ) {
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::NonTerminatingCycle { block },
            ..
        } => assert_eq!(block, BlockId::new(2)),
        outcome => panic!("scope-exit cycle should be reported as a closed cycle: {outcome:?}"),
    }
}

#[test]
fn boracle_oracle_closed_cycle_precedes_exhausted_execution_bound() {
    match run_with_bounds(
        safe_and_closed_cycle_problem(),
        OracleBounds::new(1, 4096, 8, 4096),
    ) {
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::NonTerminatingCycle { block },
            explored,
            ..
        } => {
            assert_eq!(block, BlockId::new(2));
            assert_eq!(explored, 3);
        }
        outcome => panic!("unexpected cycle-precedence outcome: {outcome:?}"),
    }
}

#[test]
fn boracle_oracle_safe_branch_and_closed_cycle_is_inconclusive() {
    match run_with_bounds(
        safe_and_closed_cycle_problem(),
        OracleBounds::new(256, 4096, 8, 4096),
    ) {
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::NonTerminatingCycle { block },
            explored,
            ..
        } => {
            assert_eq!(block, BlockId::new(2));
            assert_eq!(explored, 3);
        }
        outcome => panic!("safe and cyclic arms must not be reported safe: {outcome:?}"),
    }
}

#[test]
fn boracle_oracle_non_terminating_cycle_is_inconclusive() {
    let problem = Fixture::new(0).finish_reentered();
    match run_with_bounds(problem, OracleBounds::new(256, 4096, 64, 4096)) {
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::NonTerminatingCycle { block },
            explored,
            ..
        } => {
            assert_eq!(block, BlockId::new(1));
            assert_eq!(explored, 2);
        }
        outcome => panic!("unexpected outcome: {outcome:?}"),
    }
}

#[test]
fn boracle_oracle_bound_changes_preserve_complete_outcomes() {
    let mut safe_fixture = Fixture::new(0);
    let mut safe_entry_events = safe_fixture.take_events();
    safe_fixture.branch([BlockId::new(1), BlockId::new(2)]);
    safe_entry_events.extend(safe_fixture.take_events());
    safe_fixture.terminator(TerminatorEventKind::Return);
    let safe_first_events = safe_fixture.take_events();
    safe_fixture.terminator(TerminatorEventKind::Return);
    let safe_second_events = safe_fixture.take_events();
    let safe_problem = safe_fixture.finish_cfg(
        BTreeMap::from([
            (BlockId::new(0), safe_entry_events),
            (BlockId::new(1), safe_first_events),
            (BlockId::new(2), safe_second_events),
        ]),
        vec![
            CfgEdge::new(BlockId::new(0), BlockId::new(1)),
            CfgEdge::new(BlockId::new(0), BlockId::new(2)),
        ],
        BlockId::new(0),
        vec![BlockId::new(1), BlockId::new(2)],
    );
    let safe_default = run(safe_problem.clone());
    let safe_expanded = run_with_bounds(safe_problem, OracleBounds::new(2048, 32768, 64, 32768));
    assert_eq!(safe_default, safe_expanded);

    let mut conflict_fixture = Fixture::new(2);
    let owner = conflict_fixture.place(0, []);
    let alias = conflict_fixture.place(1, []);
    conflict_fixture.fresh(owner);
    conflict_fixture.alias(alias, owner, AccessKind::Shared);
    conflict_fixture.access(alias, UseKind::Read, false);
    conflict_fixture.access(owner, UseKind::Write, false);
    conflict_fixture.access(alias, UseKind::Read, false);
    let conflict_problem = conflict_fixture.finish();
    let conflict_default = run(conflict_problem.clone());
    let conflict_expanded =
        run_with_bounds(conflict_problem, OracleBounds::new(2048, 32768, 64, 32768));
    assert_eq!(conflict_default, conflict_expanded);

    let mut truncating_fixture = Fixture::new(1);
    let value = truncating_fixture.place(0, []);
    truncating_fixture.fresh(value);
    truncating_fixture.access(value, UseKind::Read, false);
    let truncating_problem = truncating_fixture.finish();
    let truncating = run_with_bounds(
        truncating_problem.clone(),
        OracleBounds::new(256, 2, 8, 4096),
    );
    assert!(matches!(
        truncating,
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::EventBound { limit: 2 },
            explored: 2,
            ..
        }
    ));
    let truncating_default = run(truncating_problem.clone());
    assert!(matches!(
        &truncating_default,
        OracleOutcome::CompleteSafe { executions: 1, .. }
    ));
    let truncating_expanded = run_with_bounds(
        truncating_problem,
        OracleBounds::new(2048, 32768, 64, 32768),
    );
    assert_eq!(truncating_default, truncating_expanded);
}

#[test]
fn boracle_oracle_deterministic_path_order_selects_lowest_conflict() {
    let mut fixture = Fixture::new(3);
    let owner = fixture.place(0, []);
    let lower_alias = fixture.place(1, []);
    let higher_alias = fixture.place(2, []);
    let lower = BlockId::new(1);
    let higher = BlockId::new(2);
    fixture.fresh(owner);
    let mut entry_events = fixture.take_events();
    // BorrowProblem validation requires branch targets to be ascending. Keep that semantic list,
    // but make the independent CFG edge and event declaration order adversarial instead.
    fixture.branch([lower, higher]);
    entry_events.extend(fixture.take_events());

    fixture.alias(higher_alias, owner, AccessKind::Shared);
    fixture.access(higher_alias, UseKind::Read, false);
    let higher_conflict = fixture.access_event(owner, UseKind::Write, false);
    fixture.access(higher_alias, UseKind::Read, false);
    fixture.terminator(TerminatorEventKind::Return);
    let higher_events = fixture.take_events();

    fixture.alias(lower_alias, owner, AccessKind::Shared);
    fixture.access(lower_alias, UseKind::Read, false);
    let lower_conflict = fixture.access_event(owner, UseKind::Write, false);
    fixture.access(lower_alias, UseKind::Read, false);
    fixture.terminator(TerminatorEventKind::Return);
    let lower_events = fixture.take_events();

    let problem = fixture.finish_cfg(
        BTreeMap::from([
            (higher, higher_events),
            (BlockId::new(0), entry_events),
            (lower, lower_events),
        ]),
        vec![
            CfgEdge::new(BlockId::new(0), higher),
            CfgEdge::new(BlockId::new(0), lower),
        ],
        BlockId::new(0),
        vec![lower, higher],
    );

    let first = conflict_trace(run(problem.clone()));
    let second = conflict_trace(run(problem));
    let conflict = first
        .conflict
        .as_ref()
        .expect("lower arm should provide the first conflict");
    assert_eq!(conflict.access_event, lower_conflict);
    assert_ne!(conflict.access_event, higher_conflict);
    assert_eq!(
        first
            .entries
            .iter()
            .find(|entry| entry.event == lower_conflict)
            .map(|entry| entry.block),
        Some(lower)
    );
    assert_eq!(first.debug_dump(), second.debug_dump());
}

#[test]
fn boracle_oracle_execution_bound_is_typed_inconclusive() {
    let fixture = Fixture::new(0);
    match run_with_bounds(
        fixture.finish_branch([BlockId::new(1), BlockId::new(2)]),
        OracleBounds::new(1, 4096, 8, 4096),
    ) {
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::ExecutionBound { limit },
            explored,
            ..
        } => {
            assert_eq!(limit, 1);
            assert_eq!(explored, 2);
        }
        outcome => panic!("unexpected outcome: {outcome:?}"),
    }
}

#[test]
fn boracle_oracle_block_entry_bound_is_typed_inconclusive() {
    let mut fixture = Fixture::new(1);
    let owner = fixture.place(0, []);
    let body = BlockId::new(1);
    let exit = BlockId::new(2);
    fixture.jump(body);
    let entry_events = fixture.take_events();

    fixture.fresh(owner);
    fixture.jump(body);
    let body_events = fixture.take_events();

    fixture.terminator(TerminatorEventKind::Return);
    let exit_events = fixture.take_events();

    let problem = fixture.finish_cfg(
        BTreeMap::from([
            (BlockId::new(0), entry_events),
            (body, body_events),
            (exit, exit_events),
        ]),
        vec![
            CfgEdge::new(BlockId::new(0), body),
            CfgEdge::new(body, body),
        ],
        BlockId::new(0),
        vec![exit],
    );
    match run_with_bounds(problem, OracleBounds::new(256, 4096, 2, 4096)) {
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::BlockEntryBound { block, limit },
            explored,
            ..
        } => {
            assert_eq!(block, body);
            assert_eq!(limit, 2);
            assert_eq!(explored, 5);
        }
        outcome => panic!("unexpected outcome: {outcome:?}"),
    }
}

/// One writer of the transition matrix, dispatched through the real event executor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MatrixWriter {
    FreshValue,
    CopyValue,
    AggregateValue,
    RebindFresh,
    RebindAliasFromPlace,
    CallResultFresh,
    CallResultAliasParams,
    Projection,
    AliasShared,
    AliasExclusive,
    AliasOriginsShared,
    AliasOriginsExclusive,
    MutableParameter,
}

impl MatrixWriter {
    /// Direct place writers install a binding alias when they replace a slot or define a local.
    fn direct_alias_access(self) -> Option<AccessKind> {
        match self {
            Self::AliasShared | Self::AliasOriginsShared => Some(AccessKind::Shared),
            Self::AliasExclusive | Self::AliasOriginsExclusive => Some(AccessKind::Exclusive),
            Self::FreshValue
            | Self::CopyValue
            | Self::AggregateValue
            | Self::RebindFresh
            | Self::RebindAliasFromPlace
            | Self::CallResultFresh
            | Self::CallResultAliasParams
            | Self::Projection
            | Self::MutableParameter => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MatrixDestinationShape {
    Local,
    Projected,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MatrixOperation {
    Define,
    Update,
}

impl MatrixOperation {
    fn destination(self, place: PlaceId) -> BindingDestination {
        match self {
            Self::Define => BindingDestination::Define(place),
            Self::Update => BindingDestination::Update(place),
        }
    }
}

/// The destination's state before the matrix writer runs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MatrixPreState {
    Unavailable,
    Slot,
    AliasShared,
    AliasExclusive,
}

impl MatrixPreState {
    fn alias_access(self) -> Option<AccessKind> {
        match self {
            Self::AliasShared => Some(AccessKind::Shared),
            Self::AliasExclusive => Some(AccessKind::Exclusive),
            Self::Unavailable | Self::Slot => None,
        }
    }
}

/// Dispatches one matrix writer through the fixture's event stream. Call writers create their
/// own call row and argument event, then confirm the result with a tagged binding access. Other
/// writers receive their typed destination access first. Alias-origin writers carry one seed.
fn apply_matrix_writer(
    fixture: &mut Fixture,
    writer: MatrixWriter,
    destination: BindingDestination,
    seed_source: PlaceId,
    argument_source: PlaceId,
) -> (Option<EventId>, EventId) {
    let is_call = matches!(
        writer,
        MatrixWriter::CallResultFresh | MatrixWriter::CallResultAliasParams
    );
    let binding_write_before = (!is_call && writer != MatrixWriter::MutableParameter)
        .then(|| fixture.binding_write(destination));
    let writer_event = match writer {
        MatrixWriter::FreshValue => fixture.fresh_to(destination),
        MatrixWriter::CopyValue => fixture.copy_to(destination, seed_source),
        MatrixWriter::AggregateValue => {
            fixture.aggregate_to(destination, [(ProjectionElem::Field(0), seed_source)])
        }
        MatrixWriter::RebindFresh => fixture.rebind_fresh_to(destination),
        MatrixWriter::RebindAliasFromPlace => {
            fixture.rebind_alias_from_place_to(destination, seed_source)
        }
        MatrixWriter::CallResultFresh => {
            fixture.parts.calls.push(Call {
                id: CallId::new(0),
                label: "matrix-call-fresh".to_string(),
                opaque_stores: false,
            });
            let writer_event = fixture.call_effect_result_to(
                CallId::new(0),
                Vec::new(),
                destination,
                CallResultProvenance::Fresh,
            );
            return (Some(fixture.binding_write(destination)), writer_event);
        }
        MatrixWriter::CallResultAliasParams => {
            fixture.parts.calls.push(Call {
                id: CallId::new(0),
                label: "matrix-call-alias-params".to_string(),
                opaque_stores: false,
            });
            let (_, argument) =
                fixture.call_argument_at(CallId::new(0), 0, argument_source, AccessKind::Shared);
            let writer_event = fixture.call_effect_result_to(
                CallId::new(0),
                vec![argument],
                destination,
                CallResultProvenance::AliasParams(vec![0].into_boxed_slice()),
            );
            return (Some(fixture.binding_write(destination)), writer_event);
        }
        MatrixWriter::Projection => {
            fixture.projection_to(seed_source, destination, ProjectionElem::Field(0))
        }
        MatrixWriter::AliasShared => fixture.alias_to(destination, seed_source, AccessKind::Shared),
        MatrixWriter::AliasExclusive => {
            fixture.alias_to(destination, seed_source, AccessKind::Exclusive)
        }
        MatrixWriter::AliasOriginsShared => {
            fixture.alias_with_origins_to(destination, seed_source, AccessKind::Shared)
        }
        MatrixWriter::AliasOriginsExclusive => {
            fixture.alias_with_origins_to(destination, seed_source, AccessKind::Exclusive)
        }
        MatrixWriter::MutableParameter => {
            let origin = fixture.origin(OriginKind::Parameter { index: 0 });
            fixture.event(EventKind::Fresh {
                destination,
                origin,
            })
        }
    };
    (binding_write_before, writer_event)
}

#[test]
fn boracle_oracle_binding_destination_matrix_covers_local_and_projected_writes() {
    // Every normalized writer is exercised with the operation tag that owns its semantics.
    // Local Defines cover every prior state; Updates cover available local and projected places.
    // Alias-holder traces and bounded generation probes separate Update-through from Define.
    const MATRIX_WRITERS: &[(&str, MatrixWriter)] = &[
        ("Fresh", MatrixWriter::FreshValue),
        ("Copy", MatrixWriter::CopyValue),
        ("Aggregate", MatrixWriter::AggregateValue),
        ("Rebind Fresh", MatrixWriter::RebindFresh),
        ("Rebind AliasFromPlace", MatrixWriter::RebindAliasFromPlace),
        ("Call Fresh", MatrixWriter::CallResultFresh),
        ("Call AliasParams", MatrixWriter::CallResultAliasParams),
        ("Projection", MatrixWriter::Projection),
        ("Shared Alias", MatrixWriter::AliasShared),
        ("Exclusive Alias", MatrixWriter::AliasExclusive),
        ("Shared Alias Origins", MatrixWriter::AliasOriginsShared),
        (
            "Exclusive Alias Origins",
            MatrixWriter::AliasOriginsExclusive,
        ),
        ("MutableParameter", MatrixWriter::MutableParameter),
    ];
    let define_states = [
        ("Unavailable", MatrixPreState::Unavailable),
        ("Slot", MatrixPreState::Slot),
        ("Shared Alias", MatrixPreState::AliasShared),
        ("Exclusive Alias", MatrixPreState::AliasExclusive),
    ];
    // An Update needs an existing target; projected Defines are rejected by normalized-input
    // validation, so the only projected cells below are valid Updates.
    let update_states = [
        ("Slot", MatrixPreState::Slot),
        ("Shared Alias", MatrixPreState::AliasShared),
        ("Exclusive Alias", MatrixPreState::AliasExclusive),
    ];
    let matrix_cases = [
        (
            "local Define",
            MatrixDestinationShape::Local,
            MatrixOperation::Define,
            &define_states[..],
        ),
        (
            "local Update",
            MatrixDestinationShape::Local,
            MatrixOperation::Update,
            &update_states[..],
        ),
        (
            "projected Update",
            MatrixDestinationShape::Projected,
            MatrixOperation::Update,
            &update_states[..],
        ),
    ];

    for (operation_name, shape, operation, matrix_states) in matrix_cases {
        for (state_name, pre_state) in matrix_states {
            for (event_name, writer) in MATRIX_WRITERS {
                // Mutable-parameter classification belongs only to the ABI entry Define of an
                // unavailable local. It is neither a projected writer nor an Update variant.
                if *writer == MatrixWriter::MutableParameter
                    && !(shape == MatrixDestinationShape::Local
                        && operation == MatrixOperation::Define
                        && *pre_state == MatrixPreState::Unavailable)
                {
                    continue;
                }

                let mut fixture = Fixture::new(5);
                fixture.parts.bindings[1].mutable = true;
                let seed_source = fixture.place(0, []);
                let destination_root = fixture.place(1, []);
                let observer = fixture.place(2, []);
                let argument_source = fixture.place(3, []);
                let projected_slot = fixture.place(4, []);
                let destination = match shape {
                    MatrixDestinationShape::Local => destination_root,
                    MatrixDestinationShape::Projected => {
                        let projection = if pre_state.alias_access().is_some() {
                            // Keep the alias role probe on a residual path. Materialised child
                            // nodes have their own overlap contract, separate from this matrix.
                            ProjectionElem::DynamicIndex
                        } else {
                            ProjectionElem::Field(0)
                        };
                        fixture.place(1, [projection])
                    }
                };

                // Keep call arguments independent from the source used by projection and alias
                // writers. Every aggregate child already has a dynamic generation.
                for place in [seed_source, observer, argument_source, projected_slot] {
                    fixture.fresh(place);
                }
                fixture.aggregate(seed_source, [(ProjectionElem::Field(0), observer)]);
                let mut initial_generation_count = 5;

                let seeded_alias = match (shape, *pre_state) {
                    (_, MatrixPreState::Unavailable) => None,
                    (MatrixDestinationShape::Local, MatrixPreState::Slot) => {
                        fixture.fresh(destination_root);
                        initial_generation_count += 1;
                        None
                    }
                    (MatrixDestinationShape::Local, alias_state)
                        if alias_state.alias_access().is_some() =>
                    {
                        Some(fixture.alias(
                            destination_root,
                            seed_source,
                            alias_state.alias_access().unwrap(),
                        ))
                    }
                    (MatrixDestinationShape::Projected, MatrixPreState::Slot) => {
                        fixture.aggregate(
                            destination_root,
                            [(ProjectionElem::Field(0), projected_slot)],
                        );
                        initial_generation_count += 1;
                        None
                    }
                    (MatrixDestinationShape::Projected, alias_state)
                        if alias_state.alias_access().is_some() =>
                    {
                        // A projected Define is invalid. Back the projected Update with a root
                        // alias so its effective destination is alias-backed.
                        Some(fixture.alias(
                            destination_root,
                            seed_source,
                            alias_state.alias_access().unwrap(),
                        ))
                    }
                    _ => unreachable!("each matrix case lists only supported pre-states"),
                };
                let seeded_loan = if *pre_state == MatrixPreState::Unavailable {
                    None
                } else {
                    Some(fixture.loan_issue(destination, destination, AccessKind::Exclusive))
                };

                let binding_destination = operation.destination(destination);
                let (paired_write, writer_event) = apply_matrix_writer(
                    &mut fixture,
                    *writer,
                    binding_destination,
                    seed_source,
                    argument_source,
                );
                let result_read = fixture.access_event(destination, UseKind::Read, false);
                let cell = format!("{operation_name} × {state_name} × {event_name}");
                let problem = fixture.finish();

                if let Some(paired_write) = paired_write {
                    let event = problem
                        .events()
                        .iter()
                        .find(|event| event.id == paired_write)
                        .unwrap_or_else(|| panic!("{cell}: paired write event must be present"));
                    let EventKind::Access { use_id } = &event.kind else {
                        panic!("{cell}: paired write must be an Access event")
                    };
                    let use_row = &problem.uses()[use_id.index()];
                    assert_eq!(
                        use_row.kind,
                        UseKind::BindingWrite(binding_destination),
                        "{cell}: paired Access must carry the writer's explicit destination"
                    );
                    assert_eq!(
                        use_row.definition,
                        binding_destination.defines(),
                        "{cell}: Use.definition is evidence, not operation authority"
                    );
                } else {
                    assert_eq!(
                        *writer,
                        MatrixWriter::MutableParameter,
                        "only ABI parameter entry omits a paired binding access"
                    );
                }

                let shared_alias_update = operation == MatrixOperation::Update
                    && *pre_state == MatrixPreState::AliasShared;
                let outcome = if operation == MatrixOperation::Update
                    && *pre_state == MatrixPreState::AliasExclusive
                {
                    run_matrix_cell_with_bounds(
                        problem,
                        OracleBounds::new(256, 4096, 8, initial_generation_count),
                        &cell,
                    )
                } else {
                    run_matrix_cell(problem, &cell)
                };

                if shared_alias_update {
                    let trace = match outcome {
                        OracleOutcome::RuntimeConflict { trace } => trace,
                        outcome => panic!(
                            "{cell}: a shared-alias Update must conflict at its paired write: \
                             {outcome:?}"
                        ),
                    };
                    let paired_write =
                        paired_write.expect("every ordinary Update has its paired binding write");
                    let conflict = trace
                        .conflict
                        .as_ref()
                        .expect("shared-alias Update must carry a conflict witness");
                    assert_eq!(conflict.access_event, paired_write, "{cell}");
                    assert_eq!(conflict.access_kind, AccessKind::Exclusive, "{cell}");
                    assert_eq!(conflict.capability_kind, AccessKind::Shared, "{cell}");
                    let access = trace
                        .entries
                        .iter()
                        .find(|entry| entry.event == paired_write)
                        .and_then(|entry| entry.access.as_ref())
                        .expect("the paired Update must resolve through the shared alias");
                    assert_eq!(access.place, destination, "{cell}");
                    assert!(!access.definition, "{cell}: Update is not a definition");
                    let seeded_alias =
                        seeded_alias.expect("shared alias state must have a seed event");
                    let capability = trace
                        .capabilities
                        .iter()
                        .find(|capability| {
                            capability.issue_event == seeded_alias
                                && capability.source == CapabilitySource::Alias
                        })
                        .expect("the seeded alias capability must witness the conflict");
                    assert_eq!(conflict.capability_issue, capability.issue_index, "{cell}");
                    assert!(
                        capability.explicit_end.is_none(),
                        "{cell}: a rejected shared-alias Update cannot retire its holder"
                    );
                    continue;
                }

                let trace = match outcome {
                    OracleOutcome::CompleteSafe {
                        executions: 1,
                        trace,
                    } => trace,
                    OracleOutcome::RuntimeConflict { trace } => {
                        panic!("{cell}: unexpected runtime conflict: {trace:?}")
                    }
                    outcome => panic!("{cell}: unexpected bounded result: {outcome:?}"),
                };
                let writer_entry = trace
                    .entries
                    .iter()
                    .find(|entry| entry.event == writer_event)
                    .unwrap_or_else(|| panic!("{cell}: writer event must execute"));
                let result_entry = trace
                    .entries
                    .iter()
                    .find(|entry| entry.event == result_read)
                    .unwrap_or_else(|| panic!("{cell}: result read must execute"));
                let result_access = result_entry
                    .access
                    .as_ref()
                    .unwrap_or_else(|| panic!("{cell}: result read must resolve"));
                assert_eq!(result_access.place, destination, "{cell}");
                assert!(
                    writer_entry.index < result_entry.index,
                    "{cell}: writer must execute before the result read"
                );

                if let Some(paired_write) = paired_write {
                    let paired_entry = trace
                        .entries
                        .iter()
                        .find(|entry| entry.event == paired_write)
                        .unwrap_or_else(|| panic!("{cell}: paired write must execute"));
                    let confirms_call = matches!(
                        writer,
                        MatrixWriter::CallResultFresh | MatrixWriter::CallResultAliasParams
                    );
                    if confirms_call {
                        let access = paired_entry
                            .access
                            .as_ref()
                            .unwrap_or_else(|| panic!("{cell}: call confirmation must resolve"));
                        assert!(writer_entry.index < paired_entry.index, "{cell}");
                        assert_eq!(access.place, destination, "{cell}");
                        assert_eq!(access.kind, AccessKind::Exclusive, "{cell}");
                        assert_eq!(
                            access.definition,
                            operation == MatrixOperation::Define,
                            "{cell}"
                        );
                        assert_eq!(access.target, result_access.target, "{cell}");
                    } else if *pre_state == MatrixPreState::Unavailable {
                        assert!(
                            paired_entry.access.is_none(),
                            "{cell}: Define of an unavailable destination has no old target"
                        );
                    } else {
                        let access = paired_entry
                            .access
                            .as_ref()
                            .unwrap_or_else(|| panic!("{cell}: available write must resolve"));
                        assert_eq!(access.place, destination, "{cell}");
                        assert_eq!(access.kind, AccessKind::Exclusive, "{cell}");
                        assert_eq!(
                            access.definition,
                            operation == MatrixOperation::Define,
                            "{cell}: the paired tag owns the operation"
                        );
                    }
                }

                if let Some(seeded_alias) = seeded_alias {
                    let capability = trace
                        .capabilities
                        .iter()
                        .find(|capability| {
                            capability.issue_event == seeded_alias
                                && capability.source == CapabilitySource::Alias
                        })
                        .unwrap_or_else(|| panic!("{cell}: seeded alias capability must trace"));
                    if operation == MatrixOperation::Define {
                        assert!(
                            capability.explicit_end.is_some(),
                            "{cell}: Define must retire the prior alias capability"
                        );
                    } else {
                        assert!(
                            capability.explicit_end.is_none(),
                            "{cell}: Update must preserve the alias capability"
                        );
                        if shape == MatrixDestinationShape::Projected {
                            assert_eq!(
                                result_access.target.path.as_ref(),
                                &[ProjectionElem::DynamicIndex],
                                "{cell}"
                            );
                        }
                        let paired_access = paired_write
                            .and_then(|paired_write| {
                                trace
                                    .entries
                                    .iter()
                                    .find(|entry| entry.event == paired_write)
                            })
                            .and_then(|entry| entry.access.as_ref())
                            .expect("available alias Update must carry access evidence");
                        assert_eq!(
                            paired_access.target, result_access.target,
                            "{cell}: Update-through must retain the effective referent"
                        );
                    }
                }

                if let Some(seeded_loan) = seeded_loan {
                    let capability = trace
                        .capabilities
                        .iter()
                        .find(|capability| capability.source == CapabilitySource::Loan(seeded_loan))
                        .unwrap_or_else(|| panic!("{cell}: destination loan must trace"));
                    if operation == MatrixOperation::Define || *pre_state == MatrixPreState::Slot {
                        assert!(
                            capability.explicit_end.is_some(),
                            "{cell}: replacing a slot relationship must retire its holder"
                        );
                    } else {
                        assert!(
                            capability.explicit_end.is_none(),
                            "{cell}: Update-through must retain its holder capability"
                        );
                    }
                }

                let direct_alias = trace.capabilities.iter().find(|capability| {
                    capability.issue_event == writer_event
                        && capability.source == CapabilitySource::Alias
                });
                let expected_alias_access =
                    if operation == MatrixOperation::Define || *pre_state == MatrixPreState::Slot {
                        writer.direct_alias_access()
                    } else {
                        None
                    };
                assert_eq!(
                    direct_alias.map(|capability| capability.kind),
                    expected_alias_access,
                    "{cell}: only a direct-place binding writer installs a new alias here"
                );
                // These paired probes make the state transition observable: a fresh Define
                // replaces an old alias target, while a fresh Update to an alias keeps it; an
                // Update to a slot replaces the represented generation.
                if *writer == MatrixWriter::FreshValue
                    && ((operation == MatrixOperation::Define
                        && matches!(
                            pre_state,
                            MatrixPreState::AliasShared | MatrixPreState::AliasExclusive
                        ))
                        || (operation == MatrixOperation::Update
                            && *pre_state == MatrixPreState::Slot))
                {
                    let paired_write = paired_write.expect("fresh binding writer is paired");
                    let paired_target = trace
                        .entries
                        .iter()
                        .find(|entry| entry.event == paired_write)
                        .and_then(|entry| entry.access.as_ref())
                        .map(|access| &access.target)
                        .unwrap_or_else(|| panic!("{cell}: old destination target must trace"));
                    assert_ne!(
                        paired_target, &result_access.target,
                        "{cell}: Fresh must replace the previous destination generation"
                    );
                }
            }
        }
    }
}
#[test]
fn boracle_oracle_rebinding_slot_does_not_conflict_with_old_observer() {
    let mut fixture = Fixture::new(3);
    let other = fixture.place(0, []);
    let observer = fixture.place(1, []);
    let value = fixture.place(2, []);
    fixture.fresh(other);
    fixture.alias(observer, other, AccessKind::Shared);
    fixture.fresh(value);
    fixture.binding_write(BindingDestination::Define(value));
    fixture.alias(value, other, AccessKind::Exclusive);
    fixture.binding_write(BindingDestination::Define(value));
    fixture.fresh(value);
    fixture.access(observer, UseKind::Read, false);

    assert!(matches!(
        run(fixture.finish()),
        OracleOutcome::CompleteSafe { executions: 1, .. }
    ));
}

#[test]
fn boracle_oracle_write_through_alias_does_not_reissue_source_capability() {
    let mut fixture = Fixture::new(3);
    let first_value = fixture.place(0, []);
    let destination = fixture.place(1, []);
    let second_value = fixture.place(2, []);
    fixture.fresh(first_value);
    fixture.fresh(second_value);
    // The seed is exclusive so the paired Update is legal through the existing alias. The
    // second source is ignored by the Update and must not acquire a capability.
    fixture.alias(destination, first_value, AccessKind::Exclusive);

    // This is the builder's Update access before the second direct-place writer. The writer is
    // a write-through because the destination already aliases the first value.
    fixture.binding_write(BindingDestination::Update(destination));
    fixture.alias_update(destination, second_value, AccessKind::Shared);
    let second_value_write = fixture.access_event(second_value, UseKind::Write, false);
    fixture.access(destination, UseKind::Read, false);

    let outcome = run(fixture.finish());
    assert!(
        matches!(outcome, OracleOutcome::CompleteSafe { executions: 1, .. }),
        "a write-through alias must not issue a capability for its ignored source. The later \
         disjoint source write must stay safe (witness: {outcome:?}, write: {second_value_write:?})"
    );
}

#[test]
fn boracle_oracle_write_through_exclusive_alias_resolves_to_referent_node() {
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let alias = fixture.place(1, []);
    fixture.fresh(owner);
    let alias_event = fixture.alias(alias, owner, AccessKind::Exclusive);
    let before_update = fixture.access_event(alias, UseKind::Read, false);
    fixture.binding_write(BindingDestination::Update(alias));
    fixture.rebind_fresh(alias);
    let after_update = fixture.access_event(alias, UseKind::Read, false);
    let defining_write = fixture.binding_write(BindingDestination::Define(alias));
    fixture.fresh_to(BindingDestination::Define(alias));
    let owner_read = fixture.access_event(owner, UseKind::Read, false);
    let after_definition = fixture.access_event(alias, UseKind::Read, false);

    let trace = match run(fixture.finish()) {
        OracleOutcome::CompleteSafe { trace, .. } => trace,
        outcome => panic!("Update then Define over an exclusive alias should be safe: {outcome:?}"),
    };
    let read_node = |event: EventId| {
        trace
            .entries
            .iter()
            .find(|entry| entry.event == event)
            .and_then(|entry| entry.access.as_ref())
            .map(|access| access.target.node)
            .expect("every read in this fixture should be traced")
    };
    assert_eq!(
        read_node(before_update),
        read_node(after_update),
        "Update must preserve the existing alias and its referent"
    );
    assert_ne!(
        read_node(owner_read),
        read_node(after_definition),
        "Define must replace an old alias with a fresh value-backed slot"
    );
    assert!(
        trace.capabilities.iter().any(|capability| {
            capability.issue_event == alias_event
                && capability.source == CapabilitySource::Alias
                && capability.explicit_end.is_some()
        }),
        "Define must retire the old direct-alias capability"
    );
    assert!(
        trace
            .entries
            .iter()
            .find(|entry| entry.event == defining_write)
            .and_then(|entry| entry.access.as_ref())
            .is_some_and(|access| access.definition)
    );
}

#[test]
fn boracle_oracle_update_from_direct_place_turns_a_slot_into_an_alias() {
    let mut fixture = Fixture::new(2);
    let source = fixture.place(0, []);
    let destination = fixture.place(1, []);
    fixture.fresh(source);
    fixture.fresh(destination);
    fixture.binding_write(BindingDestination::Update(destination));
    let alias_event = fixture.alias_update(destination, source, AccessKind::Shared);
    let destination_read = fixture.access_event(destination, UseKind::Read, false);
    let source_write = fixture.access_event(source, UseKind::Write, false);
    fixture.access(destination, UseKind::Read, false);

    let trace = conflict_trace(run(fixture.finish()));
    let conflict = trace
        .conflict
        .as_ref()
        .expect("a direct-place Update must install an alias capability on a slot");
    assert_eq!(conflict.access_event, source_write);
    assert_eq!(conflict.capability_kind, AccessKind::Shared);
    let capability = trace
        .capabilities
        .iter()
        .find(|capability| capability.issue_event == alias_event)
        .expect("direct-place Update should issue its alias capability");
    assert_eq!(capability.source, CapabilitySource::Alias);
    assert_eq!(capability.holders, BTreeSet::from([destination]));
    let destination_target = trace
        .entries
        .iter()
        .find(|entry| entry.event == destination_read)
        .and_then(|entry| entry.access.as_ref())
        .map(|access| access.target.node)
        .expect("destination read should be traced");
    let source_target = trace
        .entries
        .iter()
        .find(|entry| entry.event == source_write)
        .and_then(|entry| entry.access.as_ref())
        .map(|access| access.target.node)
        .expect("source write should be traced");
    assert_eq!(destination_target, source_target);
}

#[test]
fn boracle_oracle_slot_update_retains_generation_evidence() {
    let mut fixture = Fixture::new(2);
    let value = fixture.place(0, []);
    let old_value = fixture.place(1, []);
    fixture.fresh(value);
    fixture.alias(old_value, value, AccessKind::Shared);
    fixture.binding_write_with_definition(BindingDestination::Update(value), true);
    fixture.fresh_to(BindingDestination::Update(value));
    let old_read = fixture.access_event(old_value, UseKind::Read, false);
    let new_read = fixture.access_event(value, UseKind::Read, false);
    let trace = match run(fixture.finish()) {
        OracleOutcome::CompleteSafe { trace, .. } => trace,
        outcome => {
            panic!("a slot-generation update must preserve the old value's alias: {outcome:?}")
        }
    };
    let target_for = |event| {
        trace
            .entries
            .iter()
            .find(|entry| entry.event == event)
            .and_then(|entry| entry.access.as_ref())
            .expect("the selected read must execute")
            .target
            .clone()
    };
    assert_ne!(target_for(old_read), target_for(new_read));
}

#[test]
fn boracle_oracle_alias_update_is_mutation_even_with_generation_evidence() {
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let alias = fixture.place(1, []);
    fixture.fresh(owner);
    fixture.alias(alias, owner, AccessKind::Shared);
    let write = fixture.binding_write_with_definition(BindingDestination::Update(alias), true);
    fixture.fresh_to(BindingDestination::Update(alias));
    fixture.access(alias, UseKind::Read, false);
    let trace = conflict_trace(run(fixture.finish()));
    assert_eq!(
        trace
            .conflict
            .as_ref()
            .expect("the shared alias must block mutation")
            .access_event,
        write
    );
}

#[test]
fn boracle_oracle_false_bit_call_update_confirmation_allows_next_definition() {
    let mut fixture = Fixture::new(1);
    let value = fixture.place(0, []);
    fixture.fresh(value);
    let call = CallId::new(0);
    fixture.parts.calls.push(Call {
        id: call,
        label: "update-result".to_string(),
        opaque_stores: false,
    });
    fixture.call_effect_result_to(
        call,
        vec![],
        BindingDestination::Update(value),
        CallResultProvenance::Fresh,
    );
    let confirmation =
        fixture.binding_write_with_definition(BindingDestination::Update(value), false);
    // An internal definition must not encounter an unconsumed confirmation from that call.
    fixture.fresh(value);
    let next_read = fixture.access_event(value, UseKind::Read, false);
    let trace = match run(fixture.finish()) {
        OracleOutcome::CompleteSafe { trace, .. } => trace,
        outcome => panic!("the tagged confirmation must clear pending call state: {outcome:?}"),
    };
    let confirmed = trace
        .entries
        .iter()
        .find(|entry| entry.event == confirmation)
        .and_then(|entry| entry.access.as_ref())
        .expect("the confirmation must resolve");
    let next = trace
        .entries
        .iter()
        .find(|entry| entry.event == next_read)
        .and_then(|entry| entry.access.as_ref())
        .expect("the later definition must be readable");
    assert_ne!(confirmed.target, next.target);
}

#[test]
fn boracle_oracle_define_retires_alias_when_use_definition_is_false() {
    let mut fixture = Fixture::new(2);
    let owner = fixture.place(0, []);
    let destination = fixture.place(1, []);
    fixture.fresh(owner);
    let alias_event = fixture.alias(destination, owner, AccessKind::Shared);
    let define_write =
        fixture.binding_write_with_definition(BindingDestination::Define(destination), false);
    fixture.fresh_to(BindingDestination::Define(destination));
    let owner_write = fixture.access_event(owner, UseKind::Write, false);
    fixture.access(destination, UseKind::Read, false);

    let problem = fixture.finish();
    let origins = super::super::OriginSolver::solve(&problem)
        .expect("the explicit Define should preserve reference origin state");
    let loans = super::super::LoanSolver::solve_with_liveness(
        &problem,
        &origins,
        super::super::ExclusiveLoanLiveness::Conservative,
    )
    .expect("the explicit Define should retire the prior alias loan");
    let define_use = problem
        .events()
        .iter()
        .find_map(|event| match &event.kind {
            EventKind::Access { use_id }
                if problem.uses()[use_id.index()].place == destination
                    && problem.uses()[use_id.index()].kind
                        == UseKind::BindingWrite(BindingDestination::Define(destination)) =>
            {
                Some(*use_id)
            }
            _ => None,
        })
        .expect("typed Define access should be present");
    assert!(
        !origins.is_write_through_use(define_use),
        "Use.definition=false must not reinterpret an explicit Define as a write-through"
    );
    assert!(
        !loans
            .conflicts()
            .iter()
            .any(|conflict| conflict.access_event == define_write),
        "the typed Define access must not conflict with the alias it replaces"
    );
    assert!(
        !loans
            .conflicts()
            .iter()
            .any(|conflict| conflict.access_event == owner_write),
        "the reference solver must end the old alias loan at a typed Define"
    );
    assert!(matches!(
        run(problem.clone()),
        OracleOutcome::CompleteSafe { executions: 1, .. }
    ));
    let trace = match run(problem) {
        OracleOutcome::CompleteSafe { trace, .. } => trace,
        outcome => {
            panic!("the operational oracle must retire the old alias on Define: {outcome:?}")
        }
    };
    assert!(trace.capabilities.iter().any(|capability| {
        capability.issue_event == alias_event && capability.explicit_end.is_some()
    }));
    assert!(
        trace
            .entries
            .iter()
            .find(|entry| entry.event == define_write)
            .and_then(|entry| entry.access.as_ref())
            .is_some_and(|access| access.definition)
    );
}

#[test]
fn boracle_oracle_mutable_parameter_write_reaches_external_generation() {
    let mut fixture = Fixture::new(2);
    fixture.parts.bindings[0].mutable = true;
    let parameter = fixture.place(0, []);
    let observer = fixture.place(1, []);
    let parameter_origin = fixture.origin(OriginKind::Parameter { index: 0 });
    fixture.event(EventKind::Fresh {
        destination: BindingDestination::Define(parameter),
        origin: parameter_origin,
    });
    fixture.alias(observer, parameter, AccessKind::Shared);
    let parameter_write = fixture.access_event(parameter, UseKind::Write, true);
    let observer_read = fixture.access_event(observer, UseKind::Read, false);
    let trace = conflict_trace(run(fixture.finish()));

    assert_eq!(
        trace
            .conflict
            .as_ref()
            .map(|conflict| conflict.access_event),
        Some(parameter_write)
    );
    let write_target = trace
        .entries
        .iter()
        .find(|entry| entry.event == parameter_write)
        .and_then(|entry| entry.access.as_ref())
        .map(|access| access.target.node)
        .expect("mutable parameter write should be traced");
    let observer_target = trace
        .entries
        .iter()
        .find(|entry| entry.event == observer_read)
        .and_then(|entry| entry.access.as_ref())
        .map(|access| access.target.node)
        .expect("observer read should be traced");
    assert_eq!(write_target, observer_target);
}

fn run(problem: BorrowProblem) -> OracleOutcome {
    execute_bounded(&problem, OracleBounds::default()).expect("fixture should execute")
}
#[test]
fn boracle_oracle_non_defining_unavailable_access_is_infrastructure_failure() {
    let mut fixture = Fixture::new(1);
    let place = fixture.place(0, []);
    fixture.access(place, UseKind::Read, false);

    let error = execute_bounded(&fixture.finish(), OracleBounds::default())
        .expect_err("an unavailable non-defining access must be rejected");
    assert!(error.message.contains("non-defining access"));
}

#[test]
fn boracle_oracle_access_after_explicit_end_is_infrastructure_failure() {
    let mut fixture = Fixture::new(1);
    let place = fixture.place(0, []);
    fixture.fresh(place);
    let loan = fixture.loan_issue(place, place, AccessKind::Shared);
    fixture.loan_kill(loan);
    fixture.access(place, UseKind::Read, false);

    let error = execute_bounded(&fixture.finish(), OracleBounds::default())
        .expect_err("an access after an explicit capability end must be rejected");
    assert!(error.message.contains("after its end"));
}

#[test]
fn boracle_oracle_concurrent_capabilities_from_same_source_are_all_exercised() {
    let mut fixture = Fixture::new(1);
    let place = fixture.place(0, []);
    let problem = fixture.finish();
    let mut state = OracleState::new(&problem);
    let generation = state
        .issue_generation(1)
        .expect("the fixture needs one runtime generation");
    state.set_state(
        place,
        RuntimePlaceState::Slot {
            current: generation,
        },
    );

    let target = RuntimeAccessTarget {
        node: generation,
        path: Box::new([]),
    };
    let holders = BTreeSet::from([place]);
    let first = state
        .issue_capability(
            AccessKind::Shared,
            target.clone(),
            holders.clone(),
            0,
            EventId::new(0),
            CapabilitySource::Alias,
        )
        .expect("the first capability should issue");
    let second = state
        .issue_capability(
            AccessKind::Shared,
            target.clone(),
            holders,
            1,
            EventId::new(1),
            CapabilitySource::Alias,
        )
        .expect("the second capability should issue");

    let exercised = exercise_capabilities(&problem, &mut state, place, &target, 2)
        .expect("live capabilities should be exercisable");
    assert_eq!(exercised.as_ref(), &[first, second]);
    assert_eq!(
        state
            .capabilities
            .get(&first)
            .expect("the first capability should remain live")
            .last_exercised,
        2
    );
    assert_eq!(
        state
            .capabilities
            .get(&second)
            .expect("the second capability should remain live")
            .last_exercised,
        2
    );
}

#[test]
fn boracle_oracle_unresolvable_event_cross_reference_is_rejected_at_construction() {
    let mut fixture = Fixture::new(1);
    let place = fixture.place(0, []);
    fixture.fresh(place);
    let point = fixture.new_point();
    let event_id = EventId::new(fixture.parts.events.len() as u32);
    fixture.parts.events.push(Event::new(
        event_id,
        point,
        EventKind::Access {
            use_id: UseId::new(1),
        },
        EventSource::none(),
    ));
    fixture.event_ids.push(event_id);

    // BorrowProblem::new validates event cross-references before the oracle can re-check them.
    let error = fixture
        .finish_result()
        .expect_err("an unresolvable event use must be rejected");
    assert!(error.message.contains("access use"));
}

#[test]
fn boracle_oracle_safe_truncation_is_never_reported_as_complete_safe() {
    let mut fixture = Fixture::new(1);
    let place = fixture.place(0, []);
    fixture.fresh(place);
    fixture.access(place, UseKind::Read, false);

    match run_with_bounds(fixture.finish(), OracleBounds::new(256, 2, 8, 4096)) {
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::EventBound { limit },
            explored,
            ..
        } => {
            assert_eq!(limit, 2);
            assert_eq!(explored, 2);
        }
        outcome => panic!("unexpected outcome: {outcome:?}"),
    }
}

#[test]
fn boracle_oracle_zero_block_entry_bound_refuses_the_entry_block() {
    let mut fixture = Fixture::new(1);
    let place = fixture.place(0, []);
    fixture.fresh(place);
    fixture.access(place, UseKind::Read, false);

    // The entry block has no recorded entry when the bound is checked, so a zero bound has to
    // refuse it from a missing count rather than from a stored one. This problem is otherwise
    // safe, so a skipped check reports CompleteSafe and truncation becomes a false safe.
    match run_with_bounds(fixture.finish(), OracleBounds::new(256, 4096, 0, 4096)) {
        OracleOutcome::Inconclusive {
            reason: OracleLimitReason::BlockEntryBound { block, limit },
            explored,
            ..
        } => {
            assert_eq!(block, BlockId::new(0));
            assert_eq!(limit, 0);
            assert_eq!(explored, 0);
        }
        outcome => panic!("unexpected outcome: {outcome:?}"),
    }
}

fn run_with_bounds(problem: BorrowProblem, bounds: OracleBounds) -> OracleOutcome {
    execute_bounded(&problem, bounds).expect("fixture should execute")
}

fn run_matrix_cell(problem: BorrowProblem, cell: &str) -> OracleOutcome {
    execute_bounded(&problem, OracleBounds::default())
        .unwrap_or_else(|error| panic!("{cell}: fixture should execute: {error:?}"))
}

fn run_matrix_cell_with_bounds(
    problem: BorrowProblem,
    bounds: OracleBounds,
    cell: &str,
) -> OracleOutcome {
    execute_bounded(&problem, bounds)
        .unwrap_or_else(|error| panic!("{cell}: fixture should execute: {error:?}"))
}

fn conflict_trace(outcome: OracleOutcome) -> ExecutionTrace {
    match outcome {
        OracleOutcome::RuntimeConflict { trace } => trace,
        OracleOutcome::CompleteSafe { .. } => panic!("expected a runtime conflict"),
        OracleOutcome::Inconclusive {
            reason, explored, ..
        } => {
            panic!("unexpected inconclusive outcome after {explored} events: {reason:?}")
        }
    }
}

struct Fixture {
    parts: BorrowProblemParts,
    next_point: u32,
    event_ids: Vec<EventId>,
}

impl Fixture {
    fn new(binding_count: u32) -> Self {
        Self {
            parts: BorrowProblemParts {
                bindings: (0..binding_count)
                    .map(|id| Binding::synthetic(BindingId::new(id)))
                    .collect(),
                points: vec![ProgramPoint::new(PointId::new(0), BlockId::new(0), 0)],
                ..BorrowProblemParts::default()
            },
            next_point: 1,
            event_ids: Vec::new(),
        }
    }

    fn place<I>(&mut self, root: u32, projections: I) -> PlaceId
    where
        I: IntoIterator<Item = ProjectionElem>,
    {
        let id = PlaceId::new(self.parts.places.len() as u32);
        self.parts.places.push(Place::new(
            id,
            BindingId::new(root),
            projections.into_iter().collect(),
        ));
        id
    }

    fn origin(&mut self, kind: OriginKind) -> ValueOriginId {
        let id = ValueOriginId::new(self.parts.origins.len() as u32);
        self.parts.origins.push(ValueOrigin::new(id, kind));
        id
    }

    fn fresh(&mut self, destination: PlaceId) {
        self.fresh_to(BindingDestination::Define(destination));
    }

    fn fresh_to(&mut self, destination: BindingDestination) -> EventId {
        let origin = self.origin(OriginKind::Fresh);
        self.event(EventKind::Fresh {
            destination,
            origin,
        })
    }
    fn branch<I>(&mut self, targets: I) -> EventId
    where
        I: IntoIterator<Item = BlockId>,
    {
        self.terminator(TerminatorEventKind::Branch {
            targets: targets.into_iter().collect::<Vec<_>>().into_boxed_slice(),
        })
    }

    fn jump(&mut self, target: BlockId) -> EventId {
        self.terminator(TerminatorEventKind::Jump {
            target,
            arguments: Box::new([]),
        })
    }

    fn terminator(&mut self, kind: TerminatorEventKind) -> EventId {
        self.event(EventKind::Terminator { kind })
    }

    fn alias(&mut self, destination: PlaceId, source: PlaceId, access: AccessKind) -> EventId {
        self.alias_to(BindingDestination::Define(destination), source, access)
    }

    fn alias_to(
        &mut self,
        destination: BindingDestination,
        source: PlaceId,
        access: AccessKind,
    ) -> EventId {
        let kind = match access {
            AccessKind::Shared => EventKind::AliasFromPlace {
                source,
                destination,
            },
            AccessKind::Exclusive => EventKind::ExclusiveAliasFromPlace {
                source,
                destination,
            },
        };
        self.event(kind)
    }

    fn alias_update(
        &mut self,
        destination: PlaceId,
        source: PlaceId,
        access: AccessKind,
    ) -> EventId {
        self.alias_to(BindingDestination::Update(destination), source, access)
    }

    fn binding_write(&mut self, destination: BindingDestination) -> EventId {
        let definition = destination.defines();
        self.binding_write_with_definition(destination, definition)
    }

    fn binding_write_with_definition(
        &mut self,
        destination: BindingDestination,
        definition: bool,
    ) -> EventId {
        self.access_event(
            destination.place(),
            UseKind::BindingWrite(destination),
            definition,
        )
    }

    /// Emits an origins-carrying alias event for the alias-origins matrix writers.
    fn alias_with_origins_to(
        &mut self,
        destination: BindingDestination,
        source: PlaceId,
        access: AccessKind,
    ) -> EventId {
        let kind = match access {
            AccessKind::Shared => EventKind::Alias {
                source,
                destination,
                origins: vec![ValueOriginId::new(0)].into_boxed_slice(),
            },
            AccessKind::Exclusive => EventKind::ExclusiveAlias {
                source,
                destination,
                origins: vec![ValueOriginId::new(0)].into_boxed_slice(),
            },
        };
        self.event(kind)
    }

    fn projection(
        &mut self,
        source: PlaceId,
        destination: PlaceId,
        projection: ProjectionElem,
    ) -> EventId {
        self.projection_to(source, BindingDestination::Define(destination), projection)
    }

    fn projection_to(
        &mut self,
        source: PlaceId,
        destination: BindingDestination,
        projection: ProjectionElem,
    ) -> EventId {
        let origin = self.origin(OriginKind::Projection {
            source: ValueOriginId::new(0),
            projection,
        });
        self.event(EventKind::Projection {
            source,
            destination,
            origin,
        })
    }

    fn rebind_alias(&mut self, destination: PlaceId, origins: Vec<ValueOriginId>) {
        self.event(EventKind::Rebind {
            destination: BindingDestination::Update(destination),
            value: RebindValue::Alias(origins.into_boxed_slice()),
        });
    }

    fn rebind_fresh(&mut self, destination: PlaceId) {
        self.rebind_fresh_to(BindingDestination::Update(destination));
    }

    fn rebind_fresh_to(&mut self, destination: BindingDestination) -> EventId {
        let origin = self.origin(OriginKind::Fresh);
        self.event(EventKind::Rebind {
            destination,
            value: RebindValue::Fresh(origin),
        })
    }

    fn rebind_alias_from_place(&mut self, destination: PlaceId, source: PlaceId) -> EventId {
        self.rebind_alias_from_place_to(BindingDestination::Update(destination), source)
    }

    fn rebind_alias_from_place_to(
        &mut self,
        destination: BindingDestination,
        source: PlaceId,
    ) -> EventId {
        self.event(EventKind::Rebind {
            destination,
            value: RebindValue::AliasFromPlace(source),
        })
    }

    fn call_effect_result(
        &mut self,
        call: CallId,
        arguments: Vec<CallArgument>,
        result_place: PlaceId,
        provenance: CallResultProvenance,
    ) -> EventId {
        self.call_effect_result_to(
            call,
            arguments,
            BindingDestination::Define(result_place),
            provenance,
        )
    }

    fn call_effect_result_to(
        &mut self,
        call: CallId,
        arguments: Vec<CallArgument>,
        destination: BindingDestination,
        provenance: CallResultProvenance,
    ) -> EventId {
        let origin = self.origin(OriginKind::CallResult { call, provenance });
        self.event(EventKind::CallEffect(CallEffect {
            call,
            arguments: arguments.into_boxed_slice(),
            results: vec![CallResult {
                destination,
                origin,
            }]
            .into_boxed_slice(),
        }))
    }

    fn copy(&mut self, destination: PlaceId, source: PlaceId) {
        self.copy_to(BindingDestination::Define(destination), source);
    }

    fn copy_to(&mut self, destination: BindingDestination, source: PlaceId) -> EventId {
        let origin = self.origin(OriginKind::Copy(
            vec![ValueOriginId::new(0)].into_boxed_slice(),
        ));
        self.event(EventKind::Copy {
            source,
            destination,
            origin,
        })
    }

    fn aggregate<I>(&mut self, destination: PlaceId, fields: I)
    where
        I: IntoIterator<Item = (ProjectionElem, PlaceId)>,
    {
        self.aggregate_to(BindingDestination::Define(destination), fields);
    }

    fn aggregate_to<I>(&mut self, destination: BindingDestination, fields: I) -> EventId
    where
        I: IntoIterator<Item = (ProjectionElem, PlaceId)>,
    {
        let origin = self.origin(OriginKind::Fresh);
        let fields = fields
            .into_iter()
            .map(|(projection, source)| AggregateField { projection, source })
            .collect::<Vec<_>>()
            .into_boxed_slice();
        self.event(EventKind::Aggregate {
            destination,
            origin,
            fields,
        })
    }

    fn scope_exit<I>(&mut self, bindings: I) -> usize
    where
        I: IntoIterator<Item = BindingId>,
    {
        let event_id = self.event(EventKind::ScopeExit {
            bindings: bindings.into_iter().collect::<Vec<_>>().into_boxed_slice(),
        });
        event_id.index()
    }

    fn loan_issue(&mut self, place: PlaceId, holder: PlaceId, kind: AccessKind) -> LoanId {
        self.loan_issue_with_holders(place, [holder], kind)
    }

    fn loan_issue_with_holders<I>(&mut self, place: PlaceId, holders: I, kind: AccessKind) -> LoanId
    where
        I: IntoIterator<Item = PlaceId>,
    {
        let id = LoanId::new(self.parts.loans.len() as u32);
        let origin = self.origin(OriginKind::Fresh);
        let point = self.new_point();
        self.parts.loans.push(Loan {
            id,
            kind,
            issued_at: point,
            place,
            origins: vec![origin].into_boxed_slice(),
            holders: holders.into_iter().collect::<Vec<_>>().into_boxed_slice(),
            uses: Box::new([]),
            kills: Box::new([]),
        });
        self.event_at(point, EventKind::LoanIssue { loan: id });
        id
    }

    fn loan_kill(&mut self, loan: LoanId) -> EventId {
        let point = self.new_point();
        self.parts.loans[loan.index()].kills = vec![point].into_boxed_slice();
        self.event_at(
            point,
            EventKind::LoanKill {
                loan,
                reason: KillReason::Explicit,
            },
        )
    }

    fn access(&mut self, place: PlaceId, kind: UseKind, definition: bool) -> UseId {
        let id = UseId::new(self.parts.uses.len() as u32);
        let point = self.new_point();
        self.parts.uses.push(Use {
            id,
            point,
            place,
            kind,
            definition,
        });
        self.event_at(point, EventKind::Access { use_id: id });
        id
    }

    fn access_event(&mut self, place: PlaceId, kind: UseKind, definition: bool) -> EventId {
        self.access(place, kind, definition);
        self.event_ids
            .last()
            .copied()
            .expect("access should append an event")
    }

    fn call_argument_at(
        &mut self,
        call: CallId,
        index: u32,
        place: PlaceId,
        access: AccessKind,
    ) -> (EventId, CallArgument) {
        self.call_argument_with_phase(call, index, place, access, false)
    }

    fn call_argument_with_phase(
        &mut self,
        call: CallId,
        index: u32,
        place: PlaceId,
        access: AccessKind,
        reserve_then_activate: bool,
    ) -> (EventId, CallArgument) {
        let use_id = UseId::new(self.parts.uses.len() as u32);
        let point = self.new_point();
        let kind = match access {
            AccessKind::Shared => UseKind::Read,
            AccessKind::Exclusive => UseKind::Write,
        };
        self.parts.uses.push(Use {
            id: use_id,
            point,
            place,
            kind,
            definition: false,
        });
        let argument = CallArgument {
            place,
            access,
            reserve_then_activate,
            use_id,
        };
        let event_id = self.event_at(
            point,
            EventKind::CallArgument {
                call,
                index,
                argument: argument.clone(),
            },
        );
        (event_id, argument)
    }

    fn new_point(&mut self) -> PointId {
        let point = PointId::new(self.next_point);
        self.parts
            .points
            .push(ProgramPoint::new(point, BlockId::new(0), self.next_point));
        self.next_point += 1;
        point
    }

    fn event(&mut self, kind: EventKind) -> EventId {
        let point = self.new_point();
        self.event_at(point, kind)
    }

    fn event_at(&mut self, point: PointId, kind: EventKind) -> EventId {
        let id = EventId::new(self.parts.events.len() as u32);
        self.parts
            .events
            .push(Event::new(id, point, kind, EventSource::none()));
        self.event_ids.push(id);
        id
    }
    fn take_events(&mut self) -> Vec<EventId> {
        std::mem::take(&mut self.event_ids)
    }

    fn finish_cfg(
        mut self,
        mut block_events: BTreeMap<BlockId, Vec<EventId>>,
        edges: Vec<CfgEdge>,
        entry: BlockId,
        exits: Vec<BlockId>,
    ) -> BorrowProblem {
        let mut blocks = Vec::with_capacity(block_events.len());
        for (block, events) in &mut block_events {
            assert!(!events.is_empty(), "CFG blocks need a terminator event");
            for (ordinal, event_id) in events.iter().copied().enumerate() {
                let point = self.parts.events[event_id.index()].point;
                let point_row = &mut self.parts.points[point.index()];
                point_row.block = *block;
                point_row.ordinal = ordinal as u32;
            }
            let entry_point = self.parts.events[events[0].index()].point;
            let exit_point = self.parts.events[events[events.len() - 1].index()].point;
            blocks.push(CfgBlock::new(
                *block,
                entry_point,
                exit_point,
                std::mem::take(events),
            ));
        }
        assert!(
            self.event_ids.is_empty(),
            "every fixture event must be assigned to a CFG block"
        );
        self.parts.blocks = blocks;
        self.parts.edges = edges;
        self.parts.entry = entry;
        self.parts.exits = exits;
        BorrowProblem::new(self.parts).expect("CFG fixture should validate")
    }

    fn finish(self) -> BorrowProblem {
        self.finish_result()
            .expect("operational fixture should validate")
    }

    fn finish_result(mut self) -> Result<BorrowProblem, InfrastructureFailure> {
        let exit_point = self.new_point();
        let terminator = Event::new(
            EventId::new(self.parts.events.len() as u32),
            exit_point,
            EventKind::Terminator {
                kind: TerminatorEventKind::Return,
            },
            EventSource::none(),
        );
        self.parts.events.push(terminator);
        self.event_ids
            .push(EventId::new(self.parts.events.len() as u32 - 1));
        self.parts.blocks.push(CfgBlock::new(
            BlockId::new(0),
            PointId::new(0),
            exit_point,
            self.event_ids,
        ));
        self.parts.entry = BlockId::new(0);
        self.parts.exits = vec![BlockId::new(0)];
        BorrowProblem::new(self.parts)
    }

    fn finish_branch(mut self, target_ids: [BlockId; 2]) -> BorrowProblem {
        let targets = target_ids.to_vec();
        let branch_point = self.new_point();
        self.event_at(
            branch_point,
            EventKind::Terminator {
                kind: TerminatorEventKind::Branch {
                    targets: targets.clone().into_boxed_slice(),
                },
            },
        );
        let block0_events = std::mem::take(&mut self.event_ids);
        let mut blocks = vec![CfgBlock::new(
            BlockId::new(0),
            PointId::new(0),
            branch_point,
            block0_events,
        )];
        let mut edges = Vec::new();
        for target in targets.iter().copied() {
            let target_point = PointId::new(self.parts.points.len() as u32);
            self.parts
                .points
                .push(ProgramPoint::new(target_point, target, 0));
            let target_event = EventId::new(self.parts.events.len() as u32);
            self.parts.events.push(Event::new(
                target_event,
                target_point,
                EventKind::Terminator {
                    kind: TerminatorEventKind::Return,
                },
                EventSource::none(),
            ));
            blocks.push(CfgBlock::new(
                target,
                target_point,
                target_point,
                vec![target_event],
            ));
            edges.push(CfgEdge::new(BlockId::new(0), target));
        }
        self.parts.blocks = blocks;
        self.parts.edges = edges;
        self.parts.exits = targets;
        BorrowProblem::new(self.parts).expect("branch fixture should validate")
    }

    fn finish_reentered(mut self) -> BorrowProblem {
        let loop_block = BlockId::new(1);
        let jump_point = self.new_point();
        self.event_at(
            jump_point,
            EventKind::Terminator {
                kind: TerminatorEventKind::Jump {
                    target: loop_block,
                    arguments: Box::new([]),
                },
            },
        );
        let block0_events = std::mem::take(&mut self.event_ids);

        let loop_point = PointId::new(self.parts.points.len() as u32);
        self.parts
            .points
            .push(ProgramPoint::new(loop_point, loop_block, 0));
        let loop_event = EventId::new(self.parts.events.len() as u32);
        self.parts.events.push(Event::new(
            loop_event,
            loop_point,
            EventKind::Terminator {
                kind: TerminatorEventKind::Jump {
                    target: loop_block,
                    arguments: Box::new([]),
                },
            },
            EventSource::none(),
        ));

        let exit_block = BlockId::new(2);
        let exit_point = PointId::new(self.parts.points.len() as u32);
        self.parts
            .points
            .push(ProgramPoint::new(exit_point, exit_block, 0));
        let exit_event = EventId::new(self.parts.events.len() as u32);
        self.parts.events.push(Event::new(
            exit_event,
            exit_point,
            EventKind::Terminator {
                kind: TerminatorEventKind::Return,
            },
            EventSource::none(),
        ));

        self.parts.blocks = vec![
            CfgBlock::new(BlockId::new(0), PointId::new(0), jump_point, block0_events),
            CfgBlock::new(loop_block, loop_point, loop_point, vec![loop_event]),
            CfgBlock::new(exit_block, exit_point, exit_point, vec![exit_event]),
        ];
        self.parts.edges = vec![
            CfgEdge::new(BlockId::new(0), loop_block),
            CfgEdge::new(loop_block, loop_block),
        ];
        self.parts.entry = BlockId::new(0);
        self.parts.exits = vec![exit_block];
        BorrowProblem::new(self.parts).expect("reentered fixture should validate")
    }
}
