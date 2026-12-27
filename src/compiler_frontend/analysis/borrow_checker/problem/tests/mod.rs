//! Hand-authored normalized BorrowProblem fixtures and invariant tests.

mod fixtures;

use super::{
    AccessKind, BindingDestination, BindingId, BlockId, BorrowProblem, Call, CallArgument,
    CallEffect, CallId, CallResult, CallResultProvenance, CallResultUnknownReason, Event, EventId,
    EventKind, EventSource, OriginKind, PlaceId, PlaceOverlap, PointId, ProgramPoint,
    ProjectionElem, RebindValue, TerminatorEventKind, Use, UseId, UseKind, ValueOrigin,
    ValueOriginId, from_hir,
};
use crate::compiler_frontend::ast::const_values::store::ConstStringPiece;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailureKind;
use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{TypeId, builtin_type_ids};
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::blocks::{HirBlock, HirLocal};
use crate::compiler_frontend::hir::expression_store::HirExpressionStore;
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, HirMapOp, ValueKind};
use crate::compiler_frontend::hir::functions::{HirFunction, HirFunctionReturnContract};
use crate::compiler_frontend::hir::hir_side_table::{
    CallOperandCallee, CallOperandDispatch, CallOperandEdge, CallOperandStage,
    CallOperandStageKind, CallOperandSuccessor, HirLocalOriginKind,
};
use crate::compiler_frontend::hir::ids::{
    BlockId as HirBlockId, FunctionId, HirNodeId, HirValueId, LocalId, RegionId,
};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::operators::HirBinOp;
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::regions::HirRegion;
use crate::compiler_frontend::hir::statements::{
    CallOperandKey, HirLocalDestination, HirStatement, HirStatementKind, HirWriteTarget,
};
use crate::compiler_frontend::hir::terminators::{
    HirFallibleOperation, HirJumpArgument, HirTerminator, RuntimeFailureKind,
};
use crate::compiler_frontend::public_call_summary::typed::{
    EntryPort, ExportPort, ObjectRef, PathAccess, PortId, Post, SupportId,
    TypedCallAllocationFacts, ValueRef, ValueSource,
    lane::{Component, Lane, Product},
};
use crate::compiler_frontend::public_call_summary::{
    CallResultPath, FunctionReturnAliasSummary, PublicCallMutationEffect,
    PublicCallParameterAccess, PublicCallParameterSummary, PublicCallSummary,
};
use crate::compiler_frontend::semantic_identity::{
    GeneratedDeclarationIdentity, GeneratedFunctionIdentity, ModulePrivateExecutableCategory,
    ModulePrivateExecutableIdentity, ModuleRootRole, OriginFunctionId, StableModuleOriginIdentity,
    StablePackageIdentity,
};
use fixtures::{
    branch_join, copy, empty, field_accesses, loop_with_rebind, old_alias_after_rebind,
    same_statement_access_order,
};
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};
use rustc_hash::FxHashMap;

use crate::compiler_frontend::analysis::borrow_checker::last_use::{
    FutureUseStatus, LastUseAnalysis, LastUseLocation, LastUseSubject, LastUseWitness,
};

#[test]
fn borrow_problem_copy_fixture_validates_and_keeps_source_and_result_origins_distinct() {
    let problem = BorrowProblem::new(copy()).expect("copy fixture should validate");

    assert_eq!(problem.origins().len(), 2);
    assert!(matches!(
        &problem.events()[1].kind,
        EventKind::Copy {
            origin,
            ..
        } if *origin == ValueOriginId::new(1)
    ));
    assert_eq!(problem.events()[2].id.raw(), 2);
}

#[test]
fn borrow_problem_fresh_rebind_fixture_preserves_old_alias_after_new_definition() {
    let problem = BorrowProblem::new(old_alias_after_rebind())
        .expect("old alias after rebind fixture should validate");

    assert!(matches!(
        &problem.events()[1].kind,
        EventKind::Alias {
            origins,
            ..
        } if origins.as_ref() == [ValueOriginId::new(0)]
    ));
    assert!(matches!(
        &problem.events()[2].kind,
        EventKind::Rebind {
            value: RebindValue::Fresh(origin),
            ..
        } if *origin == ValueOriginId::new(1)
    ));
}

#[test]
fn borrow_problem_branch_join_fixture_retains_explicit_join_origin() {
    let problem = BorrowProblem::new(branch_join()).expect("branch fixture should validate");

    assert_eq!(problem.control_flow().edges.len(), 4);
    assert!(matches!(
        &problem.origins()[3].kind,
        OriginKind::Join(origins)
            if origins.as_ref() == [ValueOriginId::new(1), ValueOriginId::new(2)]
    ));
}

#[test]
fn borrow_problem_loop_fixture_accepts_a_back_edge_without_flattening_the_cfg() {
    let problem = BorrowProblem::new(loop_with_rebind()).expect("loop fixture should validate");

    assert!(
        problem
            .control_flow()
            .edges
            .iter()
            .any(|edge| edge.from.raw() == 1 && edge.to.raw() == 1)
    );
}

#[test]
fn borrow_problem_field_fixture_keeps_disjoint_fields_and_base_overlap_explicit() {
    let problem = BorrowProblem::new(field_accesses()).expect("field fixture should validate");
    let base = &problem.places()[0];
    let left = &problem.places()[1];
    let right = &problem.places()[2];

    assert_eq!(left.overlap(right), PlaceOverlap::Disjoint);
    assert_eq!(base.overlap(left), PlaceOverlap::Overlap);
    assert_eq!(
        problem.places()[1].projections.as_ref(),
        [ProjectionElem::Field(0)]
    );
}

#[test]
fn custom_projection_overlap_preserves_selected_cells() {
    let root = BindingId::new(0);
    let place = |id, projections| super::Place::new(PlaceId::new(id), root, projections);
    let subject = place(0, vec![]);
    let tag = place(5, vec![ProjectionElem::Discriminant]);
    let common = place(1, vec![ProjectionElem::Field(0)]);
    let payload = place(
        2,
        vec![ProjectionElem::Payload {
            variant: 1,
            field: 0,
        }],
    );
    let sibling = place(
        3,
        vec![ProjectionElem::Payload {
            variant: 1,
            field: 1,
        }],
    );
    let other_variant = place(
        4,
        vec![ProjectionElem::Payload {
            variant: 2,
            field: 0,
        }],
    );

    assert_eq!(subject.overlap(&payload), PlaceOverlap::Overlap);
    assert_eq!(subject.overlap(&tag), PlaceOverlap::Overlap);
    assert_eq!(tag.overlap(&common), PlaceOverlap::Disjoint);
    assert_eq!(tag.overlap(&payload), PlaceOverlap::Disjoint);
    assert_eq!(common.overlap(&payload), PlaceOverlap::Disjoint);
    assert_eq!(payload.overlap(&sibling), PlaceOverlap::Disjoint);
    assert_eq!(payload.overlap(&other_variant), PlaceOverlap::Conservative);
}

#[test]
fn borrow_problem_rejects_projected_binding_definitions() {
    let mut parts = field_accesses();
    parts.uses[0].kind = UseKind::Write;
    parts.uses[0].definition = true;

    let error = BorrowProblem::new(parts).expect_err("projected definitions must be rejected");
    assert!(format!("{error:?}").contains("projected place"));
}

#[test]
fn borrow_problem_rejects_typed_definition_of_projected_place() {
    let mut parts = copy();
    let projected = PlaceId::new(1);
    parts.places[projected.index()] =
        super::Place::new(projected, BindingId::new(0), vec![ProjectionElem::Field(0)]);
    let EventKind::Fresh { destination, .. } = &mut parts.events[0].kind else {
        unreachable!("copy fixture starts with a fresh writer")
    };
    *destination = BindingDestination::Define(projected);

    let error = BorrowProblem::new(parts).expect_err("a definition must name a local binding");
    assert!(matches!(error.kind, InfrastructureFailureKind::Internal));
    assert!(error.message.contains("cannot define projected place"));
}

#[test]
fn borrow_problem_same_statement_access_fixture_preserves_event_order_at_one_point() {
    let problem = BorrowProblem::new(same_statement_access_order())
        .expect("same-statement access fixture should validate");

    assert_eq!(problem.events()[0].point, problem.events()[1].point);
    assert_eq!(
        problem.control_flow().blocks[0].events.as_ref(),
        [EventId::new(0), EventId::new(1), EventId::new(2),]
    );
    assert!(matches!(
        &problem.events()[0].kind,
        EventKind::Access { use_id } if *use_id == UseId::new(0)
    ));
    assert!(matches!(
        &problem.events()[1].kind,
        EventKind::Access { use_id } if *use_id == UseId::new(1)
    ));
}

#[test]
fn borrow_problem_malformed_dense_ids_fail_through_the_internal_infrastructure_failure_lane() {
    let mut parts = empty();
    parts.points[0].id = PointId::new(1);

    let error = BorrowProblem::new(parts).expect_err("non-dense point IDs must be rejected");

    assert!(matches!(error.kind, InfrastructureFailureKind::Internal));
    assert!(error.message.contains("program-point IDs must be dense"));
}

#[test]
fn borrow_problem_malformed_unowned_event_fails_atomic_construction() {
    let mut parts = empty();
    parts.events.push(Event::new(
        EventId::new(1),
        PointId::new(1),
        EventKind::Fresh {
            destination: BindingDestination::Define(PlaceId::new(0)),
            origin: ValueOriginId::new(0),
        },
        EventSource::none(),
    ));

    let error = BorrowProblem::new(parts).expect_err("every event must belong to one block");

    assert!(matches!(error.kind, InfrastructureFailureKind::Internal));
    assert!(error.message.contains("every normalized event"));
}

#[test]
fn borrow_problem_rejects_exit_block_without_a_terminator() {
    let mut parts = empty();
    parts.events.clear();
    parts.blocks[0].events = Vec::new().into_boxed_slice();

    let error = BorrowProblem::new(parts).expect_err("exit blocks need terminal events");

    assert!(error.message.contains("must end in a terminator event"));
}

#[test]
fn borrow_problem_rejects_nonterminal_terminator_on_an_exit_block() {
    let mut parts = empty();
    parts.events[0].kind = EventKind::Terminator {
        kind: TerminatorEventKind::Jump {
            target: BlockId::new(0),
            arguments: Box::new([]),
        },
    };

    let error = BorrowProblem::new(parts).expect_err("exit blocks need terminal terminators");

    assert!(error.message.contains("must end in a terminal terminator"));
}

#[test]
fn borrow_problem_rejects_terminator_edges_that_disagree_with_the_cfg() {
    let mut parts = branch_join();
    if let EventKind::Terminator {
        kind: TerminatorEventKind::Branch { targets },
    } = &mut parts.events[4].kind
    {
        *targets = vec![BlockId::new(1)].into_boxed_slice();
    }

    let error = BorrowProblem::new(parts).expect_err("terminator edges must match the CFG");

    assert!(error.message.contains("do not match its outgoing edges"));
}

#[test]
fn borrow_problem_rejects_never_call_with_an_outgoing_edge() {
    let mut parts = branch_join();
    parts.events[4].kind = EventKind::Terminator {
        kind: TerminatorEventKind::NeverCall,
    };

    let error =
        BorrowProblem::new(parts).expect_err("a NeverCall block cannot have a normal successor");

    assert!(
        error.message.contains("do not match its outgoing edges"),
        "unexpected NeverCall successor error: {}",
        error.message
    );
}

#[test]
fn borrow_problem_rejects_points_outside_their_block_range() {
    let mut parts = empty();
    parts
        .points
        .push(ProgramPoint::new(PointId::new(2), BlockId::new(0), 2));

    let error = BorrowProblem::new(parts).expect_err("point range must be coherent");

    assert!(matches!(error.kind, InfrastructureFailureKind::Internal));
    assert!(error.message.contains("outside the entry/exit range"));
}

#[test]
fn borrow_problem_rejects_call_effect_without_granular_arguments() {
    let mut parts = granular_call_parts();
    parts.events.remove(0);
    parts.events[0].id = EventId::new(0);
    parts.events[1].id = EventId::new(1);
    parts.blocks[0].events = vec![EventId::new(0), EventId::new(1)].into();

    let error = BorrowProblem::new(parts).expect_err("non-empty calls need argument events");

    assert!(error.message.contains("no granular argument events"));
}

#[test]
fn borrow_problem_rejects_granular_argument_after_call_effect() {
    let mut parts = granular_call_parts();
    parts.events[0].point = PointId::new(2);
    parts.events[1].point = PointId::new(1);
    parts.uses[0].point = PointId::new(2);
    parts.blocks[0].events = vec![EventId::new(1), EventId::new(0), EventId::new(2)].into();

    let error = BorrowProblem::new(parts).expect_err("argument events must precede the effect");

    assert!(error.message.contains("must precede its CallEffect"));
}

#[test]
fn borrow_problem_rejects_call_argument_with_inconsistent_access_kind() {
    let mut parts = granular_call_parts();
    if let EventKind::CallArgument { argument, .. } = &mut parts.events[0].kind {
        argument.access = AccessKind::Exclusive;
    }
    if let EventKind::CallEffect(effect) = &mut parts.events[1].kind {
        effect.arguments[0].access = AccessKind::Exclusive;
    }

    let error = BorrowProblem::new(parts).expect_err("call argument access must match its use");

    assert!(error.message.contains("access kind inconsistent"));
}

#[test]
fn borrow_problem_rejects_granular_argument_without_call_effect() {
    let mut parts = granular_call_parts();
    parts.events.remove(1);
    parts.events[1].id = EventId::new(1);
    parts.blocks[0].events = vec![EventId::new(0), EventId::new(1)].into();

    let error = BorrowProblem::new(parts).expect_err("argument events need a call effect");

    assert!(error.message.contains("no CallEffect event"));
}

#[test]
fn borrow_problem_accepts_granular_arguments_in_authored_not_abi_order() {
    let mut parts = two_argument_call_parts();
    parts.uses[0].point = PointId::new(2);
    parts.uses[1].point = PointId::new(1);
    let first_argument = match &parts.events[0].kind {
        EventKind::CallArgument { argument, .. } => argument.clone(),
        _ => panic!("first event should be a call argument"),
    };
    let second_argument = match &parts.events[1].kind {
        EventKind::CallArgument { argument, .. } => argument.clone(),
        _ => panic!("second event should be a call argument"),
    };
    parts.events[0].kind = EventKind::CallArgument {
        call: CallId::new(0),
        index: 1,
        argument: second_argument,
    };
    parts.events[1].kind = EventKind::CallArgument {
        call: CallId::new(0),
        index: 0,
        argument: first_argument,
    };

    BorrowProblem::new(parts).expect("a non-ABI permutation must retain its original event order");
}

#[test]
fn borrow_problem_rejects_duplicate_granular_abi_slots() {
    let mut parts = two_argument_call_parts();
    let EventKind::CallArgument { index, .. } = &mut parts.events[1].kind else {
        panic!("second argument event must exist");
    };
    *index = 0;
    let error = BorrowProblem::new(parts).expect_err("one ABI slot cannot be filled twice");
    assert!(
        error
            .message
            .contains("do not exactly match its CallEffect")
    );
}

#[test]
fn borrow_problem_rejects_call_result_alias_parameter_out_of_range() {
    let mut parts = granular_call_parts();
    parts.origins.push(ValueOrigin::new(
        ValueOriginId::new(1),
        OriginKind::CallResult {
            call: CallId::new(0),
            provenance: CallResultProvenance::AliasParams(vec![1].into_boxed_slice()),
        },
    ));
    if let EventKind::CallEffect(effect) = &mut parts.events[1].kind {
        effect.results = Box::new([CallResult {
            destination: BindingDestination::Define(PlaceId::new(0)),
            origin: ValueOriginId::new(1),
        }]);
    }

    let error = BorrowProblem::new(parts).expect_err("call result parameter index must be valid");

    assert!(error.message.contains("outside call"));
}

#[test]
fn borrow_problem_rejects_empty_alias_params() {
    let mut parts = granular_call_parts();
    parts.origins.push(ValueOrigin::new(
        ValueOriginId::new(1),
        OriginKind::CallResult {
            call: CallId::new(0),
            provenance: CallResultProvenance::AliasParams(Vec::new().into_boxed_slice()),
        },
    ));
    if let EventKind::CallEffect(effect) = &mut parts.events[1].kind {
        effect.results = Box::new([CallResult {
            destination: BindingDestination::Define(PlaceId::new(0)),
            origin: ValueOriginId::new(1),
        }]);
    }

    // WHAT: an empty AliasParams index list claims an argument derivation without naming
    // any argument.
    // WHY: that is malformed normalized input. Accepting it let the solver publish the
    // call-result origin as a fresh independent generation; the invariant must fail at
    // validation with an InfrastructureFailure naming the origin, call, event and result place.
    let error = BorrowProblem::new(parts).expect_err("empty AliasParams is malformed input");

    assert!(
        error.message.contains("empty AliasParams")
            && error.message.contains("CallEffect event")
            && error.message.contains("result place")
            && error.message.contains("EventId(1)")
            && error.message.contains("PlaceId(0)"),
        "expected the rejection to name origin, call, event and result place, got: {error:?}"
    );
}

#[test]
fn borrow_problem_rejects_detached_call_result_origin() {
    let mut parts = granular_call_parts();
    parts.origins.push(ValueOrigin::new(
        ValueOriginId::new(1),
        OriginKind::CallResult {
            call: CallId::new(0),
            provenance: CallResultProvenance::AliasParams(vec![0].into_boxed_slice()),
        },
    ));

    let error = BorrowProblem::new(parts).expect_err("call result origins need an owning effect");

    assert!(error.message.contains("not attached to a CallEffect"));
}

#[test]
fn borrow_problem_rejects_call_result_origin_from_another_call() {
    let mut parts = granular_call_parts();
    parts.calls.push(Call {
        id: CallId::new(1),
        label: "other-call".to_owned(),
        opaque_stores: false,
    });
    parts.origins.push(ValueOrigin::new(
        ValueOriginId::new(1),
        OriginKind::CallResult {
            call: CallId::new(1),
            provenance: CallResultProvenance::Fresh,
        },
    ));
    if let EventKind::CallEffect(effect) = &mut parts.events[1].kind {
        effect.results = Box::new([CallResult {
            destination: BindingDestination::Define(PlaceId::new(0)),
            origin: ValueOriginId::new(1),
        }]);
    }

    let error = BorrowProblem::new(parts).expect_err("result origin must belong to its call");

    assert!(error.message.contains("inconsistent call ownership"));
}

#[test]
fn borrow_problem_deterministic_debug_dump_is_stable_for_equal_problems() {
    let first = BorrowProblem::new(copy()).expect("copy fixture should validate");
    let second = BorrowProblem::new(copy()).expect("copy fixture should validate");

    assert_eq!(first.debug_dump(), second.debug_dump());
}

#[test]
fn authored_short_circuit_guard_keeps_jump_transfers_atomic() {
    use crate::compiler_frontend::tests::external_package_support::default_external_package_registry;
    use crate::compiler_frontend::tests::parse_support::parse_single_file_ast;
    use crate::compiler_frontend::tests::type_id_fixture_support::lower_ast;

    let source = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/cases/custom_type_guard_access/input/@entry.moth"
    ));
    let (ast, mut paths, mut strings) = parse_single_file_ast(source);
    let packages = default_external_package_registry(&mut strings);
    let (module, types) =
        lower_ast(ast, &mut strings, &mut paths, &packages).expect("guard fixture should lower");
    let run = module
        .functions
        .iter()
        .find(|function| {
            module
                .side_table
                .function_name_path(function.id)
                .and_then(|path| paths.component(path))
                .is_some_and(|name| strings.resolve(name) == "run")
        })
        .expect("guard fixture has run");
    let problem = from_hir(&module, run, None, Some(&packages), Some(&types))
        .expect("short-circuit guard must normalize");

    assert!(
        problem.control_flow().blocks.iter().any(|block| {
            let has_selection = block.events.iter().any(|id| {
                matches!(
                    problem.events()[id.index()].kind,
                    EventKind::LoanIssue { .. }
                )
            });
            let has_arguments = block.events.last().is_some_and(|id| {
                matches!(&problem.events()[id.index()].kind,
                EventKind::Terminator { kind: TerminatorEventKind::Jump { arguments, .. } }
                    if !arguments.is_empty())
            });
            has_selection && has_arguments
        }),
        "fixture must exercise a guarded argument-bearing continuation"
    );
}

#[test]
fn authored_guard_invoke_and_loop_end_each_selection_interval() {
    use crate::compiler_frontend::tests::external_package_support::default_external_package_registry;
    use crate::compiler_frontend::tests::parse_support::parse_single_file_ast;
    use crate::compiler_frontend::tests::type_id_fixture_support::lower_ast;

    let source = r#"
Event = (tries I32 : Open = (id I32), Closed)
touch {value ~I32 -> Bool, Error!:
    ~value += 1
    return true
}
violate {event ~Event -> I32, Error!:
    if event {
        case Open |tries| if touch(~event.tries)!: return tries
        case Open: return 0
        case Closed: return 0
    }
    return 0
}
run {event ~Event -> I32, Error!:
    loop true {
        if event {
            case Open |id| if touch(~event.tries)! and id > 0:
                if id > 2 { continue }
                return id
            case Open: ~event = Event::Closed(0)
            case Closed: break
        }
    }
    return 0
}
"#;
    let (ast, mut paths, mut strings) = parse_single_file_ast(source);
    let packages = default_external_package_registry(&mut strings);
    let (module, types) =
        lower_ast(ast, &mut strings, &mut paths, &packages).expect("loop fixture should lower");
    let run = module
        .functions
        .iter()
        .find(|function| {
            module
                .side_table
                .function_name_path(function.id)
                .and_then(|path| paths.component(path))
                .is_some_and(|name| strings.resolve(name) == "run")
        })
        .expect("loop fixture has run");
    let problem = from_hir(&module, run, None, Some(&packages), Some(&types))
        .expect("fallible guard must normalize");

    let outcome_blocks = problem
        .control_flow()
        .blocks
        .iter()
        .filter(|block| {
            block
                .events
                .iter()
                .any(|id| matches!(problem.events()[id.index()].kind, EventKind::CallEffect(_)))
                && block.events.iter().any(|id| {
                    matches!(
                        problem.events()[id.index()].kind,
                        EventKind::LoanIssue { .. }
                    )
                })
        })
        .collect::<Vec<_>>();
    assert_eq!(
        outcome_blocks.len(),
        2,
        "both Invoke outcomes need protected call effects"
    );
    for block in outcome_blocks {
        let call = block
            .events
            .iter()
            .position(|id| matches!(problem.events()[id.index()].kind, EventKind::CallEffect(_)))
            .unwrap();
        for (position, id) in block.events.iter().enumerate() {
            if let EventKind::LoanIssue { loan } = problem.events()[id.index()].kind {
                let row = &problem.loans()[loan.index()];
                assert!(position < call);
                assert_eq!(row.kills.len(), 1);
                let kill = block
                    .events
                    .iter()
                    .position(|id| problem.events()[id.index()].point == row.kills[0])
                    .expect("kill belongs to outcome block");
                assert!(kill > call);
            }
        }
    }
    assert!(
        problem
            .control_flow()
            .edges
            .iter()
            .any(|edge| edge.to.raw() <= edge.from.raw()),
        "fixture must retain a loop backedge"
    );
    assert!(
        problem.loans().iter().all(|loan| loan.kills.len() == 1),
        "every guard interval must end before another iteration"
    );

    #[cfg(feature = "boracle")]
    {
        use crate::compiler_frontend::analysis::borrow_checker::boracle::BoracleSolver;

        let subject = problem
            .bindings()
            .iter()
            .find(|binding| binding.hir_local == Some(run.params[0]))
            .expect("subject parameter")
            .id;
        let replacement = problem
            .events()
            .iter()
            .find(|event| {
                if let EventKind::Access { use_id } = event.kind {
                    let row = &problem.uses()[use_id.index()];
                    let place = &problem.places()[row.place.index()];
                    place.root == subject
                        && place.projections.is_empty()
                        && row.kind.is_write()
                        && row.definition
                } else {
                    false
                }
            })
            .expect("body replacement");
        let report = BoracleSolver::solve(&problem).expect("loop should solve");
        assert!(
            report
                .loans
                .decisions()
                .iter()
                .any(|decision| { decision.event == replacement.id && decision.allowed }),
            "a previous guard iteration must not protect the successful body"
        );

        let violate = module
            .functions
            .iter()
            .find(|function| {
                module
                    .side_table
                    .function_name_path(function.id)
                    .and_then(|path| paths.component(path))
                    .is_some_and(|name| strings.resolve(name) == "violate")
            })
            .expect("overlapping guard function");
        let problem = from_hir(&module, violate, None, Some(&packages), Some(&types))
            .expect("overlapping guard must normalize");
        let report = BoracleSolver::solve(&problem).expect("overlapping guard should solve");
        let outcomes =
            problem
                .control_flow()
                .blocks
                .iter()
                .filter(|block| {
                    block.events.iter().any(|id| {
                        matches!(problem.events()[id.index()].kind, EventKind::CallEffect(_))
                    }) && block.events.iter().any(|id| {
                        matches!(
                            problem.events()[id.index()].kind,
                            EventKind::LoanIssue { .. }
                        )
                    })
                })
                .collect::<Vec<_>>();
        assert_eq!(outcomes.len(), 2);
        for block in outcomes {
            assert!(
                report
                    .loans
                    .conflicts()
                    .iter()
                    .any(|conflict| { block.events.contains(&conflict.access_event) }),
                "overlapping guard mutation must conflict on either Invoke outcome"
            );
        }
    }
}

#[test]
fn authored_body_capture_keeps_its_subject_dependency() {
    use crate::compiler_frontend::tests::external_package_support::default_external_package_registry;
    use crate::compiler_frontend::tests::parse_support::parse_single_file_ast;
    use crate::compiler_frontend::tests::type_id_fixture_support::lower_ast;

    let source = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/cases/custom_type_live_capture_replacement_rejected/input/@entry.moth"
    ));
    let (ast, mut paths, mut strings) = parse_single_file_ast(source);
    let packages = default_external_package_registry(&mut strings);
    let (module, types) =
        lower_ast(ast, &mut strings, &mut paths, &packages).expect("capture fixture should lower");
    let start = &module.functions[module.start_function.expect("fixture entry").0 as usize];
    let problem = from_hir(&module, start, None, Some(&packages), Some(&types))
        .expect("capture body must normalize");
    assert!(
        problem
            .bindings()
            .iter()
            .any(|binding| binding.pattern_capture_subject.is_some()),
        "the body capture must retain its subject validity dependency"
    );
    #[cfg(feature = "boracle")]
    {
        let subject = problem
            .bindings()
            .iter()
            .find_map(|binding| binding.pattern_capture_subject)
            .expect("capture subject");
        let replacement = problem
            .events()
            .iter()
            .find(|event| {
                if let EventKind::Access { use_id } = event.kind {
                    let use_row = &problem.uses()[use_id.index()];
                    use_row.kind == UseKind::BindingWrite(BindingDestination::Update(subject))
                } else {
                    false
                }
            })
            .expect("subject replacement access");
        let report =
            crate::compiler_frontend::analysis::borrow_checker::boracle::BoracleSolver::solve(
                &problem,
            )
            .expect("capture problem should solve");
        assert!(
            report
                .loans
                .conflicts()
                .iter()
                .any(|conflict| conflict.access_event == replacement.id),
            "replacing the subject before a live capture's final use must conflict"
        );
    }
}

#[test]
fn borrow_problem_hir_extractor_preserves_ordered_events_and_scope_exit() {
    let (module, function) = hir_literal_fixture();
    let first = from_hir(&module, &function, None, None, None).expect("HIR fixture should extract");
    let second =
        from_hir(&module, &function, None, None, None).expect("HIR fixture should re-extract");

    assert_eq!(first.debug_dump(), second.debug_dump());
    assert_eq!(first.bindings().len(), 1);
    assert_eq!(first.places().len(), 1);
    assert!(
        first
            .events()
            .iter()
            .any(|event| matches!(event.kind, EventKind::Fresh { .. }))
    );
    assert!(
        first
            .events()
            .iter()
            .any(|event| matches!(event.kind, EventKind::Access { .. }))
    );
    assert!(
        first
            .events()
            .iter()
            .any(|event| matches!(event.kind, EventKind::Terminator { .. }))
    );
    assert!(
        first
            .events()
            .iter()
            .any(|event| matches!(event.kind, EventKind::ScopeExit { .. }))
    );
    assert!(
        first
            .events()
            .iter()
            .any(|event| event.source.hir_node == Some(HirNodeId(0)))
    );
    assert!(
        first
            .points()
            .windows(2)
            .all(|points| points[0].id.raw() < points[1].id.raw())
    );
}

#[test]
fn borrow_problem_hir_extractor_keeps_direct_self_update_as_non_defining_access() {
    let (module, function) = hir_direct_self_update_fixture();
    let problem =
        from_hir(&module, &function, None, None, None).expect("self-update HIR should extract");
    let self_update_events = problem
        .events()
        .iter()
        .filter(|event| event.source.hir_node == Some(HirNodeId(1)))
        .collect::<Vec<_>>();

    assert_eq!(
        self_update_events.len(),
        2,
        "a direct self-update should only read the place and check its write"
    );
    let EventKind::Access {
        use_id: read_use_id,
    } = &self_update_events[0].kind
    else {
        panic!("the self-update should read its source before writing")
    };
    let EventKind::Access {
        use_id: write_use_id,
    } = &self_update_events[1].kind
    else {
        panic!("the self-update should end with an ordinary write access")
    };
    let read_use = &problem.uses()[(*read_use_id).index()];
    let write_use = &problem.uses()[(*write_use_id).index()];

    assert_eq!(read_use.kind, UseKind::Read);
    assert_eq!(write_use.kind, UseKind::Write);
    assert_eq!(read_use.place, write_use.place);
    assert!(!write_use.definition);
    assert!(
        problem.places()[write_use.place.index()]
            .projections
            .is_empty()
    );
}

#[test]
fn borrow_problem_hir_extractor_handles_constant_and_runtime_structural_strings() {
    let (module, function) = hir_structural_string_return_fixture(ValueKind::Const);
    let constant = from_hir(&module, &function, None, None, None)
        .expect("constant structural string should extract");
    assert!(
        !constant
            .events()
            .iter()
            .any(|event| matches!(event.kind, EventKind::Fresh { .. })),
        "constant structural strings must not create runtime storage"
    );

    let (module, function) = hir_structural_string_return_fixture(ValueKind::RValue);
    let runtime = from_hir(&module, &function, None, None, None)
        .expect("runtime structural string should extract");
    assert!(
        runtime
            .events()
            .iter()
            .any(|event| matches!(event.kind, EventKind::Fresh { .. })),
        "runtime structural strings must receive fresh value storage"
    );
}

#[test]
fn borrow_problem_hir_extractor_reads_the_returned_value_before_scope_exit() {
    let local = LocalId(0);
    let region = RegionId(0);
    let mut expressions = HirExpressionStore::default();
    let returned = load_expression(&mut expressions, local, region);
    let module = module_with_block(
        HirBlock {
            id: HirBlockId(0),
            region,
            locals: vec![hir_local(local, region)],
            statements: Vec::new(),
            terminator: HirTerminator::Return(
                expressions
                    .append_values(&[returned], None)
                    .expect("return slots should fit"),
            ),
        },
        expressions,
    );
    let function = HirFunction {
        id: FunctionId(0),
        entry: HirBlockId(0),
        params: vec![local],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            [builtin_type_ids::fixed_scalar(FixedScalar::I32)],
            None,
        )),
    };
    let problem =
        from_hir(&module, &function, None, None, None).expect("returning HIR should extract");

    let position = |predicate: &dyn Fn(&Event) -> bool| {
        problem
            .events()
            .iter()
            .position(predicate)
            .expect("event should be emitted")
    };
    let returned_read = position(&|event| match event.kind {
        EventKind::Access { use_id } => {
            let use_row = &problem.uses()[use_id.index()];
            !use_row.definition && use_row.kind == UseKind::Read
        }
        _ => false,
    });
    let scope_exit = position(&|event| matches!(event.kind, EventKind::ScopeExit { .. }));
    let terminator = position(&|event| matches!(event.kind, EventKind::Terminator { .. }));

    // The returned value is read while its binding is still live, and the terminator stays last.
    assert!(returned_read < scope_exit);
    assert!(scope_exit < terminator);
    assert_eq!(terminator, problem.events().len() - 1);
}

#[test]
fn borrow_problem_hir_extractor_transfers_jump_argument_before_edge_scope_exit() {
    let source_local = LocalId(0);
    let destination_local = LocalId(1);
    let (module, function) = jump_argument_fixture(vec![HirJumpArgument {
        source: source_local,
        destination: destination_local,
    }]);
    let problem =
        from_hir(&module, &function, None, None, None).expect("jump argument HIR should extract");

    let place_for_local = |local| {
        let binding = if local == source_local {
            BindingId::new(0)
        } else {
            BindingId::new(1)
        };
        problem
            .places()
            .iter()
            .find(|place| place.root == binding && place.projections.is_empty())
            .map(|place| place.id)
            .expect("local place should be interned")
    };
    let source_place = place_for_local(source_local);
    let destination_place = place_for_local(destination_local);
    let position = |predicate: &dyn Fn(&Event) -> bool| {
        problem
            .events()
            .iter()
            .position(predicate)
            .expect("event should be emitted")
    };
    let argument_read = position(&|event| match &event.kind {
        EventKind::Access { use_id } => {
            let use_row = &problem.uses()[use_id.index()];
            use_row.place == source_place && use_row.kind == UseKind::Read && !use_row.definition
        }
        _ => false,
    });
    let destination_write = position(&|event| match &event.kind {
        EventKind::Access { use_id } => {
            let use_row = &problem.uses()[use_id.index()];
            use_row.place == destination_place
                && use_row.kind
                    == UseKind::BindingWrite(BindingDestination::Define(destination_place))
                && use_row.definition
        }
        _ => false,
    });
    let edge_scope_exit = position(&|event| {
        matches!(
            &event.kind,
            EventKind::ScopeExit { bindings } if bindings.as_ref() == [BindingId::new(0)]
        )
    });
    let jump_terminator = position(&|event| {
        matches!(
            &event.kind,
            EventKind::Terminator {
                kind: TerminatorEventKind::Jump { .. }
            }
        )
    });

    assert!(argument_read < destination_write);
    assert!(destination_write < jump_terminator);
    assert!(jump_terminator < edge_scope_exit);
}

#[test]
fn borrow_problem_hir_extractor_records_jump_as_atomic_edge_definition() {
    let source_local = LocalId(0);
    let (module, function) = jump_argument_fixture(vec![HirJumpArgument {
        source: source_local,
        destination: LocalId(1),
    }]);
    let problem =
        from_hir(&module, &function, None, None, None).expect("jump argument HIR should extract");

    let source_place = problem
        .places()
        .iter()
        .find(|place| place.root == BindingId::new(0) && place.projections.is_empty())
        .expect("source place should be interned")
        .id;
    let destination_place = problem
        .places()
        .iter()
        .find(|place| place.root == BindingId::new(1) && place.projections.is_empty())
        .expect("destination place should be interned")
        .id;

    let jump_index = problem
        .events()
        .iter()
        .position(|event| {
            matches!(
                &event.kind,
                EventKind::Terminator {
                    kind: TerminatorEventKind::Jump { .. }
                }
            )
        })
        .expect("jump terminator should be emitted");
    let arguments = match &problem.events()[jump_index].kind {
        EventKind::Terminator {
            kind: TerminatorEventKind::Jump { arguments, .. },
        } => arguments,
        _ => unreachable!(),
    };
    assert_eq!(
        arguments.as_ref(),
        [super::JumpArgument {
            source: source_place,
            destination: BindingDestination::Define(destination_place),
        }]
    );
    assert!(!problem.events().iter().any(|event| matches!(
        &event.kind,
        EventKind::AliasFromPlace { .. } | EventKind::ExclusiveAliasFromPlace { .. }
    )));
    let source_read = problem
        .events()
        .iter()
        .position(|event| match &event.kind {
            EventKind::Access { use_id } => {
                let use_row = &problem.uses()[use_id.index()];
                use_row.place == source_place && use_row.kind == UseKind::Read
            }
            _ => false,
        })
        .expect("jump must read its source before the edge transfer");
    let destination_write = problem
        .events()
        .iter()
        .position(|event| match &event.kind {
            EventKind::Access { use_id } => {
                let use_row = &problem.uses()[use_id.index()];
                use_row.kind == UseKind::BindingWrite(BindingDestination::Define(destination_place))
            }
            _ => false,
        })
        .expect("jump must record its edge destination definition");
    assert!(source_read < destination_write);
    assert!(destination_write < jump_index);
}

#[test]
fn borrow_problem_hir_extractor_rejects_duplicate_jump_destinations() {
    let duplicate = HirJumpArgument {
        source: LocalId(0),
        destination: LocalId(1),
    };
    let (module, function) = jump_argument_fixture(vec![duplicate, duplicate]);
    let error = from_hir(&module, &function, None, None, None)
        .expect_err("an edge cannot define one destination more than once");
    let super::ProblemExtractionError::Infrastructure(error) = error else {
        panic!("duplicate jump destinations must remain infrastructure failures");
    };

    assert!(matches!(error.kind, InfrastructureFailureKind::Internal));
    assert!(error.message.contains("destination"));
}

#[test]
fn borrow_problem_hir_extractor_lowers_multiple_disjoint_jump_arguments() {
    let (module, function) = multi_jump_argument_fixture();
    let problem = from_hir(&module, &function, None, None, None)
        .expect("multiple jump arguments should extract");

    let place_for_local = |local| {
        let binding = problem
            .bindings()
            .iter()
            .find(|binding| binding.hir_local == Some(local))
            .expect("fixture local should have a normalized binding")
            .id;
        problem
            .places()
            .iter()
            .find(|place| place.root == binding && place.projections.is_empty())
            .map(|place| place.id)
            .expect("fixture local should have a normalized place")
    };
    let source_left = place_for_local(LocalId(0));
    let source_right = place_for_local(LocalId(1));
    let destination_left = place_for_local(LocalId(2));
    let destination_right = place_for_local(LocalId(3));

    let arguments = problem
        .events()
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::Terminator {
                kind: TerminatorEventKind::Jump { arguments, .. },
            } if !arguments.is_empty() => Some(arguments),
            _ => None,
        })
        .next()
        .expect("back edge should retain its parallel argument pairs");
    assert_eq!(
        arguments.as_ref(),
        [
            super::JumpArgument {
                source: source_right,
                destination: BindingDestination::Define(destination_left),
            },
            super::JumpArgument {
                source: source_left,
                destination: BindingDestination::Define(destination_right),
            },
        ]
    );
}
#[test]
fn borrow_problem_hir_extractor_defines_self_and_disjoint_jump_arguments() {
    let (module, function) = self_copy_and_disjoint_jump_argument_fixture();
    let problem =
        from_hir(&module, &function, None, None, None).expect("jump arguments should extract");

    let place_for_local = |local| {
        let binding = problem
            .bindings()
            .iter()
            .find(|binding| binding.hir_local == Some(local))
            .expect("fixture local should have a normalized binding")
            .id;
        problem
            .places()
            .iter()
            .find(|place| place.root == binding && place.projections.is_empty())
            .map(|place| place.id)
            .expect("fixture local should have a normalized place")
    };
    let self_copy_place = place_for_local(LocalId(1));
    let source_place = place_for_local(LocalId(0));
    let destination_place = place_for_local(LocalId(2));

    let arguments = problem
        .events()
        .iter()
        .find_map(|event| match &event.kind {
            EventKind::Terminator {
                kind: TerminatorEventKind::Jump { arguments, .. },
            } => Some(arguments),
            _ => None,
        })
        .expect("jump edge should retain both argument definitions");
    assert_eq!(
        arguments.as_ref(),
        [
            super::JumpArgument {
                source: self_copy_place,
                destination: BindingDestination::Define(self_copy_place),
            },
            super::JumpArgument {
                source: source_place,
                destination: BindingDestination::Define(destination_place),
            },
        ]
    );
}

#[test]
fn borrow_problem_hir_extractor_keeps_cross_pair_jump_swaps_atomic() {
    let (module, function) = overlapping_jump_argument_fixture();
    let problem = from_hir(&module, &function, None, None, None)
        .expect("cross-pair source and destination reuse is a parallel swap");
    let place_for_local = |local| {
        let binding = problem
            .bindings()
            .iter()
            .find(|binding| binding.hir_local == Some(local))
            .expect("fixture local should have a normalized binding")
            .id;
        problem
            .places()
            .iter()
            .find(|place| place.root == binding && place.projections.is_empty())
            .map(|place| place.id)
            .expect("fixture local should have a normalized place")
    };
    let left = place_for_local(LocalId(0));
    let right = place_for_local(LocalId(1));
    let arguments = problem
        .events()
        .iter()
        .find_map(|event| match &event.kind {
            EventKind::Terminator {
                kind: TerminatorEventKind::Jump { arguments, .. },
            } if !arguments.is_empty() => Some(arguments),
            _ => None,
        })
        .expect("back edge should retain its parallel swap arguments");
    assert_eq!(
        arguments.as_ref(),
        [
            super::JumpArgument {
                source: right,
                destination: BindingDestination::Define(left),
            },
            super::JumpArgument {
                source: left,
                destination: BindingDestination::Define(right),
            },
        ]
    );
}

#[test]
fn borrow_problem_hir_extractor_seeds_parameter_origins() {
    let local = LocalId(0);
    let region = RegionId(0);
    let mut expressions = HirExpressionStore::default();
    let returned = load_expression(&mut expressions, local, region);
    let module = module_with_block(
        HirBlock {
            id: HirBlockId(0),
            region,
            locals: vec![hir_local(local, region)],
            statements: Vec::new(),
            terminator: HirTerminator::Return(
                expressions
                    .append_values(&[returned], None)
                    .expect("return slots should fit"),
            ),
        },
        expressions,
    );
    let function = HirFunction {
        id: FunctionId(0),
        entry: HirBlockId(0),
        params: vec![local],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            [builtin_type_ids::fixed_scalar(FixedScalar::I32)],
            None,
        )),
    };
    let problem =
        from_hir(&module, &function, None, None, None).expect("parameter HIR should extract");

    assert!(
        problem
            .origins()
            .iter()
            .any(|origin| matches!(origin.kind, OriginKind::Parameter { index: 0 }))
    );
    assert!(problem.events().iter().any(|event| matches!(
        event.kind,
        EventKind::Fresh { destination, .. } if destination.place().raw() == 0
    )));
}

#[test]
fn borrow_problem_hir_extractor_places_scope_exit_on_the_losing_edge() {
    let parent = RegionId(0);
    let child = RegionId(1);
    let local = LocalId(0);
    let mut expressions = HirExpressionStore::default();
    let condition = hir_expression(
        &mut expressions,
        HirExpressionKind::Bool(true),
        builtin_type_ids::BOOL,
        ValueKind::RValue,
        child,
    );
    let then_value = int_expression(&mut expressions, 1, child);
    let else_value = int_expression(&mut expressions, 2, parent);
    let module = module_with_blocks(
        vec![
            HirBlock {
                id: HirBlockId(0),
                region: child,
                locals: vec![hir_local(local, child)],
                statements: Vec::new(),
                terminator: HirTerminator::If {
                    condition,
                    then_block: HirBlockId(1),
                    else_block: HirBlockId(2),
                },
            },
            HirBlock {
                id: HirBlockId(1),
                region: child,
                locals: Vec::new(),
                statements: Vec::new(),
                terminator: HirTerminator::Return(
                    expressions
                        .append_values(&[then_value], None)
                        .expect("return slots should fit"),
                ),
            },
            HirBlock {
                id: HirBlockId(2),
                region: parent,
                locals: Vec::new(),
                statements: Vec::new(),
                terminator: HirTerminator::Return(
                    expressions
                        .append_values(&[else_value], None)
                        .expect("return slots should fit"),
                ),
            },
        ],
        vec![
            HirRegion::lexical(parent, None),
            HirRegion::lexical(child, Some(parent)),
        ],
        expressions,
    );
    let function = function_for(HirBlockId(0));
    let problem =
        from_hir(&module, &function, None, None, None).expect("edge scope HIR should extract");

    let scope_exit_blocks = problem
        .control_flow()
        .blocks
        .iter()
        .filter(|block| {
            block.events.iter().any(|event_id| {
                problem.events()[event_id.index()]
                    .kind
                    .eq(&EventKind::ScopeExit {
                        bindings: vec![BindingId::new(0)].into_boxed_slice(),
                    })
            })
        })
        .map(|block| block.id)
        .collect::<Vec<_>>();
    assert_eq!(scope_exit_blocks.len(), 2);
    let edge_block = scope_exit_blocks
        .iter()
        .copied()
        .find(|block_id| {
            problem.control_flow().blocks[block_id.index()]
                .events
                .iter()
                .any(|event_id| {
                    matches!(
                        problem.events()[event_id.index()].kind,
                        EventKind::Terminator {
                            kind: TerminatorEventKind::Jump { .. }
                        }
                    )
                })
        })
        .expect("losing edge should have a synthetic jump block");
    let incoming_edges = problem
        .control_flow()
        .edges
        .iter()
        .filter(|edge| edge.to == edge_block)
        .collect::<Vec<_>>();
    let outgoing_edges = problem
        .control_flow()
        .edges
        .iter()
        .filter(|edge| edge.from == edge_block)
        .collect::<Vec<_>>();
    assert_eq!(incoming_edges.len(), 1);
    assert_eq!(outgoing_edges.len(), 1);

    let edge_events = &problem.control_flow().blocks[edge_block.index()].events;
    assert_eq!(edge_events.len(), 2);
    assert!(matches!(
        &problem.events()[edge_events[0].index()].kind,
        EventKind::ScopeExit { bindings }
            if bindings.as_ref() == [BindingId::new(0)]
    ));
    assert!(matches!(
        &problem.events()[edge_events[1].index()].kind,
        EventKind::Terminator {
            kind: TerminatorEventKind::Jump {
                target,
                arguments,
            }
        } if *target == outgoing_edges[0].to && arguments.is_empty()
    ));
}

#[test]
fn borrow_problem_hir_extractor_carries_ancestor_scope_exit_to_later_blocks() {
    let parent = RegionId(0);
    let child = RegionId(1);
    let local = LocalId(0);
    let mut expressions = HirExpressionStore::default();
    let condition = hir_expression(
        &mut expressions,
        HirExpressionKind::Bool(true),
        builtin_type_ids::BOOL,
        ValueKind::RValue,
        child,
    );
    let child_value = int_expression(&mut expressions, 2, child);
    let parent_value = int_expression(&mut expressions, 3, parent);
    let module = module_with_blocks(
        vec![
            HirBlock {
                id: HirBlockId(0),
                region: child,
                locals: vec![hir_local(local, child)],
                statements: Vec::new(),
                terminator: HirTerminator::Jump {
                    target: HirBlockId(1),
                    args: Vec::new(),
                },
            },
            HirBlock {
                id: HirBlockId(1),
                region: child,
                locals: Vec::new(),
                statements: Vec::new(),
                terminator: HirTerminator::If {
                    condition,
                    then_block: HirBlockId(2),
                    else_block: HirBlockId(3),
                },
            },
            HirBlock {
                id: HirBlockId(2),
                region: child,
                locals: Vec::new(),
                statements: Vec::new(),
                terminator: HirTerminator::Return(
                    expressions
                        .append_values(&[child_value], None)
                        .expect("return slots should fit"),
                ),
            },
            HirBlock {
                id: HirBlockId(3),
                region: parent,
                locals: Vec::new(),
                statements: Vec::new(),
                terminator: HirTerminator::Return(
                    expressions
                        .append_values(&[parent_value], None)
                        .expect("return slots should fit"),
                ),
            },
        ],
        vec![
            HirRegion::lexical(parent, None),
            HirRegion::lexical(child, Some(parent)),
        ],
        expressions,
    );
    let function = function_for(HirBlockId(0));
    let problem = from_hir(&module, &function, None, None, None)
        .expect("ancestor scope should survive through the intermediate block");

    let scope_exit_blocks = problem
        .control_flow()
        .blocks
        .iter()
        .filter(|block| {
            block.events.iter().any(|event_id| {
                matches!(
                    &problem.events()[event_id.index()].kind,
                    EventKind::ScopeExit { bindings }
                        if bindings.as_ref() == [BindingId::new(0)]
                )
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(scope_exit_blocks.len(), 2);
    assert!(scope_exit_blocks.iter().any(|block| {
        matches!(
            problem.events()[block.events.last().expect("edge block has jump").index()].kind,
            EventKind::Terminator {
                kind: TerminatorEventKind::Jump { .. }
            }
        )
    }));
    assert!(scope_exit_blocks.iter().any(|block| {
        matches!(
            problem.events()[block
                .events
                .last()
                .expect("return block has terminator")
                .index()]
            .kind,
            EventKind::Terminator {
                kind: TerminatorEventKind::Return
            }
        )
    }));
}

#[test]
fn borrow_problem_hir_extractor_deduplicates_repeated_scope_exit_successors() {
    let parent = RegionId(0);
    let child = RegionId(1);
    let local = LocalId(0);
    let mut expressions = HirExpressionStore::default();
    let condition = hir_expression(
        &mut expressions,
        HirExpressionKind::Bool(true),
        builtin_type_ids::BOOL,
        ValueKind::RValue,
        child,
    );
    let returned = int_expression(&mut expressions, 1, parent);
    let module = module_with_blocks(
        vec![
            HirBlock {
                id: HirBlockId(0),
                region: child,
                locals: vec![hir_local(local, child)],
                statements: Vec::new(),
                terminator: HirTerminator::If {
                    condition,
                    then_block: HirBlockId(1),
                    else_block: HirBlockId(1),
                },
            },
            HirBlock {
                id: HirBlockId(1),
                region: parent,
                locals: Vec::new(),
                statements: Vec::new(),
                terminator: HirTerminator::Return(
                    expressions
                        .append_values(&[returned], None)
                        .expect("return slots should fit"),
                ),
            },
        ],
        vec![
            HirRegion::lexical(parent, None),
            HirRegion::lexical(child, Some(parent)),
        ],
        expressions,
    );
    let function = function_for(HirBlockId(0));
    let problem = from_hir(&module, &function, None, None, None)
        .expect("repeated branch targets should share one edge block");

    let branch_targets = problem
        .events()
        .iter()
        .find_map(|event| match &event.kind {
            EventKind::Terminator {
                kind: TerminatorEventKind::Branch { targets },
            } => Some(targets),
            _ => None,
        })
        .expect("HIR branch should be normalized");
    assert_eq!(branch_targets.len(), 1);
    assert_eq!(
        problem
            .control_flow()
            .edges
            .iter()
            .filter(|edge| edge.from.raw() == 0)
            .count(),
        1
    );
}

#[test]
fn borrow_problem_hir_extractor_emits_aggregate_storage_events() {
    let region = RegionId(0);
    let target = LocalId(0);
    let mut expressions = HirExpressionStore::default();
    let first = int_expression(&mut expressions, 1, region);
    let second = int_expression(&mut expressions, 2, region);
    let elements = expressions
        .append_values(&[first, second], None)
        .expect("collection elements should fit the expression store");
    let collection = hir_expression(
        &mut expressions,
        HirExpressionKind::Collection(elements),
        builtin_type_ids::fixed_scalar(FixedScalar::I32),
        ValueKind::RValue,
        region,
    );
    let returned = load_expression(&mut expressions, target, region);
    let module = module_with_block(
        HirBlock {
            id: HirBlockId(0),
            region,
            locals: vec![hir_local(target, region)],
            statements: vec![HirStatement {
                id: HirNodeId(0),
                kind: HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(target),
                    value: collection,
                },
                span: None,
            }],
            terminator: HirTerminator::Return(
                expressions
                    .append_values(&[returned], None)
                    .expect("return slots should fit"),
            ),
        },
        expressions,
    );
    let function = function_for(HirBlockId(0));
    let problem =
        from_hir(&module, &function, None, None, None).expect("aggregate HIR should extract");

    let (destination, fields) = problem
        .events()
        .iter()
        .find_map(|event| match &event.kind {
            EventKind::Aggregate {
                destination,
                fields,
                ..
            } if fields.len() == 2 => Some((destination.place(), fields)),
            _ => None,
        })
        .expect("aggregate event should retain its children");
    let destination_place = &problem.places()[destination.index()];
    for field in fields {
        assert!(problem.places().iter().any(|place| {
            place.root == destination_place.root && place.projections.as_ref() == [field.projection]
        }));
    }
}

#[test]
fn borrow_problem_hir_extractor_maps_oversized_index_to_dynamic_projection() {
    let region = RegionId(0);
    let source = LocalId(0);
    let target = LocalId(1);

    // Above `u32::MAX`, so the `FixedIndex` path cannot represent it.
    let mut expressions = HirExpressionStore::default();
    let index = i64_expression(&mut expressions, i64::from(u32::MAX) + 1, region);
    let indexed_place = HirPlace::local(source)
        .with_index(index, &mut expressions, None)
        .expect("index projection should fit the expression store");
    let indexed_load = hir_expression(
        &mut expressions,
        HirExpressionKind::Load(indexed_place),
        builtin_type_ids::fixed_scalar(FixedScalar::I32),
        ValueKind::RValue,
        region,
    );
    let returned = load_expression(&mut expressions, target, region);
    let module = module_with_block(
        HirBlock {
            id: HirBlockId(0),
            region,
            locals: vec![hir_local(source, region), hir_local(target, region)],
            statements: vec![HirStatement {
                id: HirNodeId(0),
                kind: HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(target),
                    value: indexed_load,
                },
                span: None,
            }],
            terminator: HirTerminator::Return(
                expressions
                    .append_values(&[returned], None)
                    .expect("return slots should fit"),
            ),
        },
        expressions,
    );
    let function = function_for(HirBlockId(0));
    let problem =
        from_hir(&module, &function, None, None, None).expect("indexed load should extract");

    assert!(
        problem
            .places()
            .iter()
            .any(|place| place.projections.as_ref() == [ProjectionElem::DynamicIndex]),
        "an index above u32 range must lower to the dynamic projection path"
    );
}

fn returning_post(post: Post) -> Lane {
    Lane::Returning(
        Product::new(vec![Component {
            support: SupportId(0),
            alternatives: vec![post],
        }])
        .unwrap(),
    )
}

fn allocation_result(source: ObjectRef) -> (usize, ValueRef) {
    (
        0,
        ValueRef {
            source: ValueSource::Allocation(source),
            access: PathAccess {
                restriction: None,
                derived_from: None,
            },
            dependencies: Vec::new(),
        },
    )
}

fn fresh_result(ty: CanonicalTypeIdentity) -> Lane {
    let result = ObjectRef::Exact(ExportPort::Result(CallResultPath {
        slot: 0,
        path: Vec::new(),
    }));
    returning_post(Post {
        results: vec![allocation_result(result.clone())],
        retained: vec![(result, Some(ty))],
        ..Default::default()
    })
}

#[test]
fn borrow_problem_hir_extractor_imports_call_access_and_result_alias_facts() {
    let region = RegionId(0);
    let source_local = LocalId(0);
    let result_local = LocalId(1);
    let mut expressions = HirExpressionStore::default();
    let value_type = builtin_type_ids::STRING;
    let pieces = expressions
        .append_string_pieces(&[ConstStringPiece::SiteRoot(0)], None)
        .expect("string piece should fit the expression store");
    let initial_value = hir_expression(
        &mut expressions,
        HirExpressionKind::StructuralString { pieces },
        value_type,
        ValueKind::RValue,
        region,
    );
    let load = |expressions: &mut HirExpressionStore, local| {
        hir_expression(
            expressions,
            HirExpressionKind::Load(HirPlace::local(local)),
            value_type,
            ValueKind::Place,
            region,
        )
    };
    let call_argument = load(&mut expressions, source_local);
    let call_arguments = expressions
        .append_values(&[call_argument], None)
        .expect("call argument should fit the expression store");
    let returned = load(&mut expressions, result_local);
    let module = module_with_block(
        HirBlock {
            id: HirBlockId(0),
            region,
            locals: [source_local, result_local]
                .into_iter()
                .map(|local| HirLocal {
                    ty: value_type,
                    ..hir_local(local, region)
                })
                .collect(),
            statements: vec![
                HirStatement {
                    id: HirNodeId(0),
                    kind: HirStatementKind::Write {
                        target: HirWriteTarget::DefineLocal(source_local),
                        value: initial_value,
                    },
                    span: None,
                },
                HirStatement {
                    id: HirNodeId(1),
                    kind: HirStatementKind::Call {
                        target: CallTarget::Local(FunctionId(9)),
                        args: call_arguments,
                        results: vec![HirLocalDestination::Define(result_local)],
                    },
                    span: None,
                },
            ],
            terminator: HirTerminator::Return(
                expressions
                    .append_values(&[returned], None)
                    .expect("return slots should fit"),
            ),
        },
        expressions,
    );
    let mut function = function_for(HirBlockId(0));
    function.return_contract =
        HirFunctionReturnContract::Returns(CallableReturnShape::from_slots([value_type], None));
    let mut summaries = rustc_hash::FxHashMap::default();
    summaries.insert(
        FunctionId(9),
        PublicCallSummary {
            parameters: vec![PublicCallParameterSummary {
                access: PublicCallParameterAccess::Mutable,
                mutation: PublicCallMutationEffect::Writes,
            }],
            return_alias: FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
                ports: vec![EntryPort::Value {
                    parameter: 0,
                    path: Box::new([]),
                }],
                support_count: 1,
                success: returning_post(Post {
                    results: vec![allocation_result(ObjectRef::Entry(PortId(0)))],
                    ..Default::default()
                }),
                ..Default::default()
            })),
            escapes_builtin_failure: false,
            uses_fast_semantics: false,
            may_trap: false,
            may_fail: false,
            may_suspend: false,
        },
    );
    let problem = from_hir(&module, &function, Some(&summaries), None, None)
        .expect("call HIR should extract");

    let call = problem
        .events()
        .iter()
        .find_map(|event| match &event.kind {
            EventKind::CallEffect(effect) => Some(effect),
            _ => None,
        })
        .expect("call effect should be present");
    assert_eq!(call.arguments.len(), 1);
    assert_eq!(call.arguments[0].access, AccessKind::Exclusive);
    assert!(problem.origins().iter().any(|origin| matches!(
        &origin.kind,
        OriginKind::CallResult {
            provenance: CallResultProvenance::AliasParams(indices),
            ..
        } if indices.as_ref() == [0]
    )));

    let FunctionReturnAliasSummary::Known(facts) =
        &mut summaries.get_mut(&FunctionId(9)).unwrap().return_alias
    else {
        unreachable!("the fixture supplies a known call contract");
    };
    facts.success = fresh_result(CanonicalTypeIdentity::string());
    let problem = from_hir(&module, &function, Some(&summaries), None, None)
        .expect("the supported fresh-root contract should extract");
    assert!(problem.origins().iter().any(|origin| matches!(
        &origin.kind,
        OriginKind::CallResult {
            provenance: CallResultProvenance::Fresh,
            ..
        }
    )));
}

#[test]
fn borrow_problem_hir_extractor_uses_conservative_generated_fallback_without_summary() {
    let region = RegionId(0);
    let source_local = LocalId(0);
    let result_local = LocalId(1);
    let generated_identity = GeneratedFunctionIdentity::new(
        GeneratedDeclarationIdentity::ModulePrivate(ModulePrivateExecutableIdentity::new(
            StableModuleOriginIdentity::from_portable_path(
                StablePackageIdentity::project_local("boracle-generated-fallback"),
                "main".to_owned(),
                ModuleRootRole::Normal,
            ),
            "@entry.moth".to_owned(),
            ModulePrivateExecutableCategory::GenericFunction,
            "identity".to_owned(),
            None,
        )),
        Box::new([CanonicalTypeIdentity::Builtin(
            CanonicalBuiltinType::FixedScalar(FixedScalar::I32),
        )]),
        Box::new([]),
    );
    let mut expressions = HirExpressionStore::default();
    let initial = int_expression(&mut expressions, 1, region);
    let argument = load_expression(&mut expressions, source_local, region);
    let arguments = expressions
        .append_values(&[argument], None)
        .expect("call argument should fit the expression store");
    let returned = load_expression(&mut expressions, result_local, region);
    let module = module_with_block(
        HirBlock {
            id: HirBlockId(0),
            region,
            locals: vec![
                hir_local(source_local, region),
                hir_local(result_local, region),
            ],
            statements: vec![
                HirStatement {
                    id: HirNodeId(0),
                    kind: HirStatementKind::Write {
                        target: HirWriteTarget::DefineLocal(source_local),
                        value: initial,
                    },
                    span: None,
                },
                HirStatement {
                    id: HirNodeId(1),
                    kind: HirStatementKind::Call {
                        target: CallTarget::Generated(Box::new(generated_identity)),
                        args: arguments,
                        results: vec![HirLocalDestination::Define(result_local)],
                    },
                    span: None,
                },
            ],
            terminator: HirTerminator::Return(
                expressions
                    .append_values(&[returned], None)
                    .expect("return slots should fit"),
            ),
        },
        expressions,
    );
    let function = function_for(HirBlockId(0));
    let problem = from_hir(&module, &function, None, None, None)
        .expect("generated call without a summary should extract conservatively");
    let effect = problem
        .events()
        .iter()
        .find_map(|event| match &event.kind {
            EventKind::CallEffect(effect) => Some(effect),
            _ => None,
        })
        .expect("generated call effect should be present");

    assert!(
        problem.calls()[effect.call.index()]
            .label
            .starts_with("Generated(")
    );
    assert!(matches!(
        effect.arguments.as_ref(),
        [argument] if argument.access == AccessKind::Exclusive
    ));
    let result = effect
        .results
        .first()
        .expect("generated call should retain its result row");
    assert!(matches!(
        &problem.origins()[result.origin.index()].kind,
        OriginKind::CallResult {
            provenance: CallResultProvenance::Unknown(CallResultUnknownReason::MissingSummary),
            ..
        }
    ));
}

#[test]
fn borrow_problem_hir_extractor_rejects_missing_imported_summary() {
    let region = RegionId(0);
    let source_local = LocalId(0);
    let result_local = LocalId(1);
    let imported_identity = OriginFunctionId::new_free(
        StableModuleOriginIdentity::from_portable_path(
            StablePackageIdentity::project_local("boracle-imported-summary"),
            "provider".to_owned(),
            ModuleRootRole::Normal,
        ),
        "missing".to_owned(),
    );
    let mut expressions = HirExpressionStore::default();
    let initial = int_expression(&mut expressions, 1, region);
    let argument = load_expression(&mut expressions, source_local, region);
    let arguments = expressions
        .append_values(&[argument], None)
        .expect("call argument should fit the expression store");
    let returned = load_expression(&mut expressions, result_local, region);
    let module = module_with_block(
        HirBlock {
            id: HirBlockId(0),
            region,
            locals: vec![
                hir_local(source_local, region),
                hir_local(result_local, region),
            ],
            statements: vec![
                HirStatement {
                    id: HirNodeId(0),
                    kind: HirStatementKind::Write {
                        target: HirWriteTarget::DefineLocal(source_local),
                        value: initial,
                    },
                    span: None,
                },
                HirStatement {
                    id: HirNodeId(1),
                    kind: HirStatementKind::Call {
                        target: CallTarget::CrossModule(imported_identity),
                        args: arguments,
                        results: vec![HirLocalDestination::Define(result_local)],
                    },
                    span: None,
                },
            ],
            terminator: HirTerminator::Return(
                expressions
                    .append_values(&[returned], None)
                    .expect("return slots should fit"),
            ),
        },
        expressions,
    );
    let function = function_for(HirBlockId(0));
    let error = from_hir(&module, &function, None, None, None)
        .expect_err("missing imported call summaries must fail extraction");

    assert!(format!("{error:?}").contains("provider call summary"));
}

#[test]
fn borrow_problem_hir_extractor_preserves_native_map_lane_effects() {
    let region = RegionId(0);
    let map_local = LocalId(0);
    let success_local = LocalId(1);
    let error_local = LocalId(2);
    let scalar = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let mut type_environment = TypeEnvironment::new();
    let map_type = type_environment.intern_map(scalar, scalar);
    let mut paths = crate::compiler_frontend::symbols::path_interner::PathInternerFork::empty();
    let mut strings = crate::compiler_frontend::symbols::string_interning::StringTable::new();
    let error_path = crate::compiler_frontend::builtins::error_type::builtin_error_type_path(
        &mut paths,
        &mut strings,
    );
    let message_path = paths
        .try_intern_child(error_path, strings.intern("message"))
        .expect("builtin Error message path should fit");
    let code_path = paths
        .try_intern_child(error_path, strings.intern("code"))
        .expect("builtin Error code path should fit");
    use crate::compiler_frontend::datatypes::definitions::{CustomTypeDefinition, FieldDefinition};
    use crate::compiler_frontend::datatypes::ids::NominalTypeId;
    let (_, error_type) = type_environment.register_nominal_custom(CustomTypeDefinition {
        id: NominalTypeId(0),
        path: error_path,
        fields: Box::new([
            FieldDefinition {
                name: message_path,
                type_id: builtin_type_ids::STRING,
                span: None,
            },
            FieldDefinition {
                name: code_path,
                type_id: builtin_type_ids::fixed_scalar(FixedScalar::U32),
                span: None,
            },
        ]),
        generic_parameters: None,
        variants: Box::new([]),
    });
    let mut expressions = HirExpressionStore::default();
    let receiver = hir_expression(
        &mut expressions,
        HirExpressionKind::Load(HirPlace::local(map_local)),
        map_type,
        ValueKind::Place,
        region,
    );
    let key = int_expression(&mut expressions, 1, region);
    let args = expressions
        .append_values(&[key], None)
        .expect("map arguments should fit");
    let set_args = expressions.append_values(&[key, key], None).unwrap();
    let no_results = expressions.append_values(&[], None).unwrap();
    let success_value = load_expression(&mut expressions, success_local, region);
    let returned = expressions
        .append_values(&[success_value], None)
        .expect("map success return should fit");
    let error_value = hir_expression(
        &mut expressions,
        HirExpressionKind::Load(HirPlace::local(error_local)),
        error_type,
        ValueKind::Place,
        region,
    );
    let mut map_binding = hir_local(map_local, region);
    map_binding.ty = map_type;
    let mut error_binding = hir_local(error_local, region);
    error_binding.ty = error_type;
    let mut module = module_with_blocks(
        vec![
            HirBlock {
                id: HirBlockId(0),
                region,
                locals: vec![map_binding, hir_local(success_local, region), error_binding],
                statements: Vec::new(),
                terminator: HirTerminator::Invoke {
                    id: HirNodeId(0),
                    span: None,
                    operation: HirFallibleOperation::MapOp {
                        op: HirMapOp::Get,
                        receiver,
                        args,
                    },
                    success: HirBlockId(1),
                    success_results: vec![success_local],
                    failure: HirBlockId(2),
                    error_result: error_local,
                },
            },
            HirBlock {
                id: HirBlockId(1),
                region,
                locals: Vec::new(),
                statements: Vec::new(),
                terminator: HirTerminator::Return(returned),
            },
            HirBlock {
                id: HirBlockId(2),
                region,
                locals: Vec::new(),
                statements: Vec::new(),
                terminator: HirTerminator::ReturnError(error_value),
            },
        ],
        vec![HirRegion::lexical(region, None)],
        expressions,
    );
    let mut function = function_for(HirBlockId(0));
    function.params = vec![map_local];
    function
        .return_contract
        .ordinary_mut()
        .expect("fixture function is ordinary")
        .set_error(Some(error_type));
    let problem = from_hir(&module, &function, None, None, None)
        .expect("native map Get should normalize without a public call summary");
    let effects = problem
        .events()
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::CallEffect(effect) => Some(effect),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(effects.len(), 2);
    for effect in &effects {
        assert_eq!(effect.arguments.len(), 2);
        assert!(
            effect
                .arguments
                .iter()
                .all(|argument| argument.access == AccessKind::Shared)
        );
        assert_eq!(
            problem.places()[effect.arguments[0].place.index()].root,
            BindingId::new(0)
        );
        assert_eq!(effect.results.len(), 1);
    }
    assert!(effects.iter().any(|effect| matches!(
        &problem.origins()[effect.results[0].origin.index()].kind,
        OriginKind::CallResult { provenance: CallResultProvenance::AliasParams(indices), .. }
            if indices.as_ref() == [0]
    )));
    assert!(effects.iter().any(|effect| matches!(
        &problem.origins()[effect.results[0].origin.index()].kind,
        OriginKind::CallResult {
            provenance: CallResultProvenance::Fresh,
            ..
        }
    )));
    assert!(problem.calls().iter().all(|call| !call.opaque_stores));

    let HirTerminator::Invoke {
        operation,
        success_results,
        ..
    } = &mut module.blocks[0].terminator
    else {
        panic!("expected a map invoke");
    };
    *operation = HirFallibleOperation::MapOp {
        op: HirMapOp::Set,
        receiver,
        args: set_args,
    };
    success_results.clear();
    module.blocks[1].terminator = HirTerminator::Return(no_results);
    function.return_contract =
        HirFunctionReturnContract::Returns(CallableReturnShape::from_slots([], Some(error_type)));
    let problem =
        from_hir(&module, &function, None, None, None).expect("native map Set must normalize");
    let mut lanes = problem
        .events()
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::CallEffect(effect) => Some((
                effect.results.len(),
                problem.calls()[effect.call.index()].opaque_stores,
            )),
            _ => None,
        })
        .collect::<Vec<_>>();
    lanes.sort_unstable();
    assert_eq!(lanes, [(0, true), (1, false)]);
}

#[test]
fn authored_call_store_reaches_only_the_normalized_failure_effect() {
    use crate::compiler_frontend::analysis::borrow_checker::summarize_call_allocations;
    use crate::compiler_frontend::tests::external_package_support::default_external_package_registry;
    use crate::compiler_frontend::tests::parse_support::parse_single_file_ast;
    use crate::compiler_frontend::tests::type_id_fixture_support::lower_ast;

    let source = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/cases/runtime_call_store_failure_lane_rejected/input/@entry.moth"
    ));
    let (ast, mut paths, mut strings) = parse_single_file_ast(source);
    let packages = default_external_package_registry(&mut strings);
    let (module, types) =
        lower_ast(ast, &mut strings, &mut paths, &packages).expect("fixture should lower");
    let entry = paths
        .try_intern_portable_path("@entry.moth", &mut strings)
        .unwrap();
    let mut function = |name: &str| {
        let path = paths.try_intern_child(entry, strings.intern(name)).unwrap();
        module
            .functions
            .iter()
            .find(|function| module.side_table.function_name_path(function.id) == Some(path))
            .expect("authored fixture function")
    };
    let store = function("store").id;
    let probe = function("probe");
    let (success, failure) = module
        .blocks
        .iter()
        .find_map(|block| match &block.terminator {
            HirTerminator::Invoke {
                operation:
                    HirFallibleOperation::Call {
                        target: CallTarget::Local(callee),
                        ..
                    },
                success_results,
                error_result,
                ..
            } if *callee == store => {
                let [value] = success_results.as_slice() else {
                    panic!("one success result")
                };
                Some((*value, *error_result))
            }
            _ => None,
        })
        .expect("fixture should invoke its store helper");
    let report = summarize_call_allocations(&module, &types, &packages, &paths, &strings)
        .expect("summarize the fixture without validating its deliberately conflicting borrow");
    let problem = from_hir(
        &module,
        probe,
        Some(&report.analysis.public_call_summaries),
        Some(&packages),
        Some(&types),
    )
    .expect("fixture probe should normalize");
    let label = format!("{:?}", CallTarget::Local(store));
    let mut outcomes = Vec::new();
    for event in problem.events() {
        if let EventKind::CallEffect(effect) = &event.kind {
            let call = &problem.calls()[effect.call.index()];
            if call.label == label {
                let [result] = effect.results.as_ref() else {
                    panic!("one outcome per call edge")
                };
                let place = &problem.places()[result.destination.place().index()];
                let local = problem.bindings()[place.root.index()]
                    .hir_local
                    .expect("HIR outcome");
                outcomes.push((local, call.opaque_stores));
            }
        }
    }
    assert_eq!(outcomes.len(), 2);
    assert!(outcomes.contains(&(success, false)));
    assert!(outcomes.contains(&(failure, true)));
}

#[test]
fn boracle_refuses_family_only_store_on_selected_outcome() {
    use crate::compiler_frontend::public_call_summary::{
        CallField,
        typed::{FamilyPort, FamilyPost, Occurrence, ScalarSource},
    };
    let region = RegionId(0);
    let map = LocalId(0);
    let error = LocalId(1);
    let mut types = TypeEnvironment::new();
    let map_ty = types.intern_map(builtin_type_ids::STRING, builtin_type_ids::BOOL);
    let string = builtin_type_ids::STRING;
    let mut expressions = HirExpressionStore::default();
    let mut load = |local, ty| {
        hir_expression(
            &mut expressions,
            HirExpressionKind::Load(HirPlace::local(local)),
            ty,
            ValueKind::Place,
            region,
        )
    };
    let receiver = load(map, map_ty);
    let error_value = load(error, string);
    let args = expressions.append_values(&[receiver], None).unwrap();
    let no_results = expressions.append_values(&[], None).unwrap();
    let target = FunctionId(9);
    let root = HirBlock {
        id: HirBlockId(0),
        region,
        locals: vec![
            HirLocal {
                ty: map_ty,
                ..hir_local(map, region)
            },
            HirLocal {
                ty: string,
                ..hir_local(error, region)
            },
        ],
        statements: Vec::new(),
        terminator: HirTerminator::Invoke {
            id: HirNodeId(0),
            span: None,
            operation: HirFallibleOperation::Call {
                target: CallTarget::Local(target),
                args,
            },
            success: HirBlockId(1),
            success_results: Vec::new(),
            failure: HirBlockId(2),
            error_result: error,
        },
    };
    let exit = |id, terminator| HirBlock {
        id: HirBlockId(id),
        region,
        locals: Vec::new(),
        statements: Vec::new(),
        terminator,
    };
    let success = exit(1, HirTerminator::Return(no_results));
    let failure = exit(2, HirTerminator::ReturnError(error_value));
    let mut function = function_for(root.id);
    function.params = vec![map];
    function.return_contract =
        HirFunctionReturnContract::Returns(CallableReturnShape::from_slots([], Some(string)));

    let member = ValueRef {
        source: ValueSource::Scalar(ScalarSource::Independent),
        access: PathAccess {
            restriction: None,
            derived_from: None,
        },
        dependencies: Vec::new(),
    };
    for update in [
        FamilyPost::ReplaceAll(Vec::new()),
        FamilyPost::Extend(vec![(member, Occurrence::AtMostOnce)]),
    ] {
        let summaries = rustc_hash::FxHashMap::from_iter([(
            target,
            PublicCallSummary {
                parameters: vec![PublicCallParameterSummary {
                    access: PublicCallParameterAccess::Mutable,
                    mutation: PublicCallMutationEffect::Writes,
                }],
                return_alias: FunctionReturnAliasSummary::Known(Box::new(
                    TypedCallAllocationFacts {
                        ports: vec![EntryPort::Value {
                            parameter: 0,
                            path: Box::new([]),
                        }],
                        support_count: 1,
                        success: returning_post(Post {
                            families: vec![(
                                FamilyPort {
                                    receiver: ObjectRef::Entry(PortId(0)),
                                    selector: CallField::Elem,
                                },
                                update,
                            )],
                            ..Default::default()
                        }),
                        error: fresh_result(CanonicalTypeIdentity::string()),
                        ..Default::default()
                    },
                )),
                escapes_builtin_failure: false,
                uses_fast_semantics: false,
                may_trap: false,
                may_fail: true,
                may_suspend: false,
            },
        )]);
        for exits in [
            [success.clone(), failure.clone()],
            [failure.clone(), success.clone()],
        ] {
            let module = module_with_blocks(
                std::iter::once(root.clone()).chain(exits).collect(),
                vec![HirRegion::lexical(region, None)],
                expressions.clone(),
            );
            let problem =
                from_hir(&module, &function, Some(&summaries), None, Some(&types)).unwrap();
            let effects: Vec<_> = problem
                .events()
                .iter()
                .filter_map(|event| match &event.kind {
                    EventKind::CallEffect(effect) => Some((event, effect)),
                    _ => None,
                })
                .collect();
            assert_eq!(effects.len(), 2);
            for (event, effect) in effects {
                let selected = problem.points()[event.point.index()].block;
                assert!(
                    problem.control_flow().edges.iter().any(|edge| edge.from
                        == problem.control_flow().entry
                        && edge.to == selected)
                );
                let call = &problem.calls()[effect.call.index()];
                match effect.results.as_ref() {
                    [] => assert!(call.opaque_stores),
                    [result] => {
                        assert!(!call.opaque_stores);
                        assert!(matches!(
                            &problem.origins()[result.origin.index()].kind,
                            OriginKind::CallResult {
                                provenance: CallResultProvenance::Fresh,
                                ..
                            }
                        ));
                    }
                    _ => panic!("unexpected Invoke results"),
                }
                #[cfg(feature = "boracle")]
                {
                    use super::super::boracle::{
                        OracleBounds, OracleLimitReason, OracleOutcome, execute_bounded,
                    };
                    // Isolate one existing edge without rebuilding its normalised events.
                    let mut isolated = problem.clone();
                    let flow = &mut isolated.control_flow;
                    let entry = flow.entry;
                    flow.edges = flow
                        .edges
                        .iter()
                        .copied()
                        .filter(|edge| edge.from != entry || edge.to == selected)
                        .collect();
                    let branch = flow.blocks[entry.index()].events.last().unwrap();
                    isolated.events[branch.index()].kind = EventKind::Terminator {
                        kind: TerminatorEventKind::Branch {
                            targets: Box::new([selected]),
                        },
                    };
                    let outcome = execute_bounded(&isolated, OracleBounds::default()).unwrap();
                    match (call.opaque_stores, outcome) {
                        (
                            true,
                            OracleOutcome::Inconclusive {
                                reason: OracleLimitReason::OpaqueCallStores { call: refused },
                                ..
                            },
                        ) => assert_eq!(refused, call.id),
                        (
                            false,
                            OracleOutcome::CompleteSafe {
                                executions: 1,
                                trace,
                            },
                        ) => {
                            assert!(trace.entries().iter().any(|row| row.event == event.id));
                        }
                        (_, outcome) => panic!("unexpected isolated outcome: {outcome:?}"),
                    }
                }
            }
        }
    }
}

#[test]
fn borrow_problem_hir_extractor_preserves_invoke_edge_definitions_and_return_channels() {
    let region = RegionId(0);
    let success_locals = [LocalId(0), LocalId(1)];
    let error_local = LocalId(2);
    // Normalization preserves any authored error type, not only builtin Error.
    let error_type = builtin_type_ids::STRING;
    let mut expressions = HirExpressionStore::default();
    let args = expressions
        .append_values(&[], None)
        .expect("empty call arguments should fit the expression store");
    let success_values = success_locals
        .iter()
        .map(|local| load_expression(&mut expressions, *local, region))
        .collect::<Vec<_>>();
    let success_values = expressions
        .append_values(&success_values, None)
        .expect("success return slots should fit");
    let error_value = hir_expression(
        &mut expressions,
        HirExpressionKind::Load(HirPlace::local(error_local)),
        error_type,
        ValueKind::Place,
        region,
    );
    let mut error_binding = hir_local(error_local, region);
    error_binding.ty = error_type;
    let branch = HirBlock {
        id: HirBlockId(0),
        region,
        locals: vec![
            hir_local(success_locals[0], region),
            hir_local(success_locals[1], region),
            error_binding,
        ],
        statements: vec![],
        terminator: HirTerminator::Invoke {
            id: HirNodeId(0),
            span: None,
            operation: HirFallibleOperation::Call {
                target: CallTarget::Local(FunctionId(9)),
                args,
            },
            success: HirBlockId(1),
            success_results: success_locals.to_vec(),
            failure: HirBlockId(2),
            error_result: error_local,
        },
    };
    let success = HirBlock {
        id: HirBlockId(1),
        region,
        locals: vec![],
        statements: vec![],
        terminator: HirTerminator::Return(success_values),
    };
    let error = HirBlock {
        id: HirBlockId(2),
        region,
        locals: vec![],
        statements: vec![],
        terminator: HirTerminator::ReturnError(error_value),
    };
    let module = module_with_blocks(
        vec![branch, success, error],
        vec![HirRegion::lexical(region, None)],
        expressions,
    );
    let mut function = function_for(HirBlockId(0));
    function.return_contract = HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
        [builtin_type_ids::fixed_scalar(FixedScalar::I32); 2],
        None,
    ));
    function
        .return_contract
        .ordinary_mut()
        .expect("fixture function is ordinary")
        .set_error(Some(error_type));
    let mut summaries = rustc_hash::FxHashMap::default();
    summaries.insert(
        FunctionId(9),
        PublicCallSummary {
            parameters: Vec::new(),
            return_alias: FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
                support_count: 1,
                success: Lane::Returning(Product::default()),
                error: fresh_result(CanonicalTypeIdentity::string()),
                ..Default::default()
            })),
            escapes_builtin_failure: false,
            uses_fast_semantics: false,
            may_trap: false,
            may_fail: false,
            may_suspend: false,
        },
    );
    let problem = from_hir(&module, &function, Some(&summaries), None, None)
        .expect("native Invoke control-flow HIR should extract");

    let targets = problem
        .events()
        .iter()
        .find_map(|event| match &event.kind {
            EventKind::Terminator {
                kind: TerminatorEventKind::Branch { targets },
            } => Some(targets),
            _ => None,
        })
        .expect("Invoke should retain both outcomes");
    assert_eq!(targets.len(), 2);
    assert_ne!(targets[0], targets[1]);
    for (target, expected_results) in targets.iter().zip([2, 1]) {
        let events = problem.control_flow().blocks[target.index()]
            .events
            .iter()
            .map(|event| &problem.events()[event.index()])
            .collect::<Vec<_>>();
        let kill = events.iter().position(|event| matches!(
            &event.kind,
            EventKind::ScopeExit { bindings }
                if bindings.as_ref() == [BindingId::new(0), BindingId::new(1), BindingId::new(2)]
        )).expect("each outcome must retire both channels before defining its own");
        let effect = events
            .iter()
            .position(|event| matches!(&event.kind, EventKind::CallEffect(_)))
            .expect("selected outcome must define its ordered call results");
        assert!(kill < effect);
        let EventKind::CallEffect(effect) = &events[effect].kind else {
            unreachable!("the selected event is a call effect")
        };
        assert_eq!(effect.results.len(), expected_results);
        assert!(
            effect
                .results
                .iter()
                .all(|result| matches!(result.destination, BindingDestination::Define(_)))
        );
        if expected_results == 2 {
            assert_eq!(effect.results[0].origin, effect.results[1].origin);
        }
        assert!(
            events
                .iter()
                .all(|event| event.source.hir_node == Some(HirNodeId(0)))
        );
    }
    assert!(problem.events().iter().any(|event| matches!(
        event.kind,
        EventKind::Terminator {
            kind: TerminatorEventKind::Return
        }
    )));
    assert!(problem.events().iter().any(|event| matches!(
        event.kind,
        EventKind::Terminator {
            kind: TerminatorEventKind::ReturnError
        }
    )));
}

fn jump_argument_fixture(args: Vec<HirJumpArgument>) -> (HirModule, HirFunction) {
    let parent = RegionId(0);
    let child = RegionId(1);
    let source_local = LocalId(0);
    let destination_local = LocalId(1);
    let mut expressions = HirExpressionStore::default();
    let initial = int_expression(&mut expressions, 7, child);
    let returned = load_expression(&mut expressions, destination_local, parent);
    let mut module = module_with_blocks(
        vec![
            HirBlock {
                id: HirBlockId(0),
                region: child,
                locals: vec![hir_local(source_local, child)],
                statements: vec![HirStatement {
                    id: HirNodeId(0),
                    kind: HirStatementKind::Write {
                        target: HirWriteTarget::DefineLocal(source_local),
                        value: initial,
                    },
                    span: None,
                }],
                terminator: HirTerminator::Jump {
                    target: HirBlockId(1),
                    args,
                },
            },
            HirBlock {
                id: HirBlockId(1),
                region: parent,
                locals: vec![hir_local(destination_local, parent)],
                statements: Vec::new(),
                terminator: HirTerminator::Return(
                    expressions
                        .append_values(&[returned], None)
                        .expect("return slots should fit"),
                ),
            },
        ],
        vec![
            HirRegion::lexical(parent, None),
            HirRegion::lexical(child, Some(parent)),
        ],
        expressions,
    );
    // Merge locals are compiler temporaries, whose load assignments use shared alias provenance.
    module.side_table.bind_local_origin(
        destination_local,
        HirLocalOriginKind::CompilerTemp,
        None,
        None,
    );
    (module, function_for(HirBlockId(0)))
}

fn self_copy_and_disjoint_jump_argument_fixture() -> (HirModule, HirFunction) {
    let parent = RegionId(0);
    let child = RegionId(1);
    let source = LocalId(0);
    let self_copy = LocalId(1);
    let destination = LocalId(2);
    let mut expressions = HirExpressionStore::default();
    let initial = int_expression(&mut expressions, 7, child);
    let returned = load_expression(&mut expressions, destination, parent);
    let mut module = module_with_blocks(
        vec![
            HirBlock {
                id: HirBlockId(0),
                region: child,
                locals: vec![hir_local(source, child)],
                statements: vec![HirStatement {
                    id: HirNodeId(0),
                    kind: HirStatementKind::Write {
                        target: HirWriteTarget::DefineLocal(source),
                        value: initial,
                    },
                    span: None,
                }],
                terminator: HirTerminator::Jump {
                    target: HirBlockId(1),
                    args: vec![
                        HirJumpArgument {
                            source: self_copy,
                            destination: self_copy,
                        },
                        HirJumpArgument {
                            source,
                            destination,
                        },
                    ],
                },
            },
            HirBlock {
                id: HirBlockId(1),
                region: parent,
                locals: vec![hir_local(self_copy, parent), hir_local(destination, parent)],
                statements: Vec::new(),
                terminator: HirTerminator::Return(
                    expressions
                        .append_values(&[returned], None)
                        .expect("return slots should fit"),
                ),
            },
        ],
        vec![
            HirRegion::lexical(parent, None),
            HirRegion::lexical(child, Some(parent)),
        ],
        expressions,
    );
    for local in [self_copy, destination] {
        module
            .side_table
            .bind_local_origin(local, HirLocalOriginKind::CompilerTemp, None, None);
    }
    (module, function_for(HirBlockId(0)))
}

fn multi_jump_argument_fixture() -> (HirModule, HirFunction) {
    let parent = RegionId(0);
    let child = RegionId(1);
    let source_left = LocalId(0);
    let source_right = LocalId(1);
    let destination_left = LocalId(2);
    let destination_right = LocalId(3);
    let mut expressions = HirExpressionStore::default();
    let left_value = int_expression(&mut expressions, 7, child);
    let right_value = int_expression(&mut expressions, 9, child);
    let returned = load_expression(&mut expressions, destination_left, parent);
    let mut module = module_with_blocks(
        vec![
            HirBlock {
                id: HirBlockId(0),
                region: child,
                locals: vec![
                    hir_local(source_left, child),
                    hir_local(source_right, child),
                ],
                statements: vec![
                    HirStatement {
                        id: HirNodeId(0),
                        kind: HirStatementKind::Write {
                            target: HirWriteTarget::DefineLocal(source_left),
                            value: left_value,
                        },
                        span: None,
                    },
                    HirStatement {
                        id: HirNodeId(1),
                        kind: HirStatementKind::Write {
                            target: HirWriteTarget::DefineLocal(source_right),
                            value: right_value,
                        },
                        span: None,
                    },
                ],
                terminator: HirTerminator::Jump {
                    target: HirBlockId(1),
                    args: vec![
                        HirJumpArgument {
                            source: source_right,
                            destination: destination_left,
                        },
                        HirJumpArgument {
                            source: source_left,
                            destination: destination_right,
                        },
                    ],
                },
            },
            HirBlock {
                id: HirBlockId(1),
                region: parent,
                locals: vec![
                    hir_local(destination_left, parent),
                    hir_local(destination_right, parent),
                ],
                statements: Vec::new(),
                terminator: HirTerminator::Return(
                    expressions
                        .append_values(&[returned], None)
                        .expect("return slots should fit"),
                ),
            },
        ],
        vec![
            HirRegion::lexical(parent, None),
            HirRegion::lexical(child, Some(parent)),
        ],
        expressions,
    );
    for local in [destination_left, destination_right] {
        module
            .side_table
            .bind_local_origin(local, HirLocalOriginKind::CompilerTemp, None, None);
    }
    (module, function_for(HirBlockId(0)))
}

fn overlapping_jump_argument_fixture() -> (HirModule, HirFunction) {
    let parent = RegionId(0);
    let child = RegionId(1);
    let left = LocalId(0);
    let right = LocalId(1);
    let mut expressions = HirExpressionStore::default();
    let left_value = int_expression(&mut expressions, 1, parent);
    let right_value = int_expression(&mut expressions, 2, parent);
    let condition = hir_expression(
        &mut expressions,
        HirExpressionKind::Bool(false),
        builtin_type_ids::BOOL,
        ValueKind::Const,
        parent,
    );
    let returned = load_expression(&mut expressions, left, parent);
    let module = module_with_blocks(
        vec![
            HirBlock {
                id: HirBlockId(0),
                region: parent,
                locals: vec![hir_local(left, parent), hir_local(right, parent)],
                statements: vec![
                    HirStatement {
                        id: HirNodeId(0),
                        kind: HirStatementKind::Write {
                            target: HirWriteTarget::DefineLocal(left),
                            value: left_value,
                        },
                        span: None,
                    },
                    HirStatement {
                        id: HirNodeId(1),
                        kind: HirStatementKind::Write {
                            target: HirWriteTarget::DefineLocal(right),
                            value: right_value,
                        },
                        span: None,
                    },
                ],
                terminator: HirTerminator::If {
                    condition,
                    then_block: HirBlockId(1),
                    else_block: HirBlockId(2),
                },
            },
            HirBlock {
                id: HirBlockId(1),
                region: child,
                locals: Vec::new(),
                statements: Vec::new(),
                terminator: HirTerminator::Jump {
                    target: HirBlockId(1),
                    args: vec![
                        HirJumpArgument {
                            source: right,
                            destination: left,
                        },
                        HirJumpArgument {
                            source: left,
                            destination: right,
                        },
                    ],
                },
            },
            HirBlock {
                id: HirBlockId(2),
                region: parent,
                locals: Vec::new(),
                statements: Vec::new(),
                terminator: HirTerminator::Return(
                    expressions
                        .append_values(&[returned], None)
                        .expect("return slots should fit"),
                ),
            },
        ],
        vec![
            HirRegion::lexical(parent, None),
            HirRegion::lexical(child, Some(parent)),
        ],
        expressions,
    );
    (module, function_for(HirBlockId(0)))
}

fn hir_structural_string_return_fixture(value_kind: ValueKind) -> (HirModule, HirFunction) {
    let region = RegionId(0);
    let mut expressions = HirExpressionStore::default();
    let pieces = expressions
        .append_string_pieces(&[ConstStringPiece::SiteRoot(0)], None)
        .expect("structural-string piece should fit the expression store");
    let expression = hir_expression(
        &mut expressions,
        HirExpressionKind::StructuralString { pieces },
        builtin_type_ids::STRING,
        value_kind,
        region,
    );
    let module = module_with_blocks(
        vec![HirBlock {
            id: HirBlockId(0),
            region,
            locals: Vec::new(),
            statements: Vec::new(),
            terminator: HirTerminator::Return(
                expressions
                    .append_values(&[expression], None)
                    .expect("return slots should fit"),
            ),
        }],
        vec![HirRegion::lexical(region, None)],
        expressions,
    );
    let function = HirFunction {
        id: FunctionId(0),
        entry: HirBlockId(0),
        params: Vec::new(),
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            [builtin_type_ids::STRING],
            None,
        )),
    };
    (module, function)
}

fn hir_direct_self_update_fixture() -> (HirModule, HirFunction) {
    let local = LocalId(0);
    let region = RegionId(0);
    let mut expressions = HirExpressionStore::default();
    let initial_value = int_expression(&mut expressions, 1, region);
    let self_value = load_expression(&mut expressions, local, region);
    let module = module_with_block(
        HirBlock {
            id: HirBlockId(0),
            region,
            locals: vec![hir_local(local, region)],
            statements: vec![
                HirStatement {
                    id: HirNodeId(0),
                    kind: HirStatementKind::Write {
                        target: HirWriteTarget::DefineLocal(local),
                        value: initial_value,
                    },
                    span: None,
                },
                HirStatement {
                    id: HirNodeId(1),
                    kind: HirStatementKind::Write {
                        target: HirWriteTarget::AssignPlace(HirPlace::local(local)),
                        value: self_value,
                    },
                    span: None,
                },
            ],
            terminator: HirTerminator::RuntimeFailure {
                message: "self-update fixture complete".to_owned(),
                cause: None,
                kind: RuntimeFailureKind::NoMatchFallback,
            },
        },
        expressions,
    );
    (module, function_for(HirBlockId(0)))
}

fn hir_literal_fixture() -> (HirModule, HirFunction) {
    let local = LocalId(0);
    let region = RegionId(0);
    let mut expressions = HirExpressionStore::default();
    let literal = int_expression(&mut expressions, 7, region);
    let load = load_expression(&mut expressions, local, region);
    let module = module_with_blocks(
        vec![HirBlock {
            id: HirBlockId(0),
            region,
            locals: vec![HirLocal {
                id: local,
                ty: builtin_type_ids::fixed_scalar(FixedScalar::I32),
                mutable: true,
                region,
                span: None,
            }],
            statements: vec![HirStatement {
                id: HirNodeId(0),
                kind: HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(local),
                    value: literal,
                },
                span: None,
            }],
            terminator: HirTerminator::Return(
                expressions
                    .append_values(&[load], None)
                    .expect("return slots should fit"),
            ),
        }],
        vec![HirRegion::lexical(region, None)],
        expressions,
    );
    let function = HirFunction {
        id: FunctionId(0),
        entry: HirBlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            [builtin_type_ids::fixed_scalar(FixedScalar::I32)],
            None,
        )),
    };
    (module, function)
}

/// Extraction must finish on a 1 MiB stack for a left-deep `BinOp` chain whose depth exceeds
/// that stack's budget for recursion per nesting level.
#[test]
fn borrow_problem_hir_extractor_lowers_deep_binop_chain_on_a_small_stack() {
    const DEPTH: usize = 4096;

    std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| {
            let source = LocalId(0);
            let target = LocalId(1);
            let region = RegionId(0);
            let mut expressions = HirExpressionStore::default();
            let seed = int_expression(&mut expressions, 1, region);
            let mut chain = load_expression(&mut expressions, source, region);
            for _ in 0..DEPTH {
                let right = int_expression(&mut expressions, 1, region);
                chain = hir_expression(
                    &mut expressions,
                    HirExpressionKind::BinOp {
                        left: chain,
                        op: HirBinOp::Eq,
                        right,
                    },
                    builtin_type_ids::BOOL,
                    ValueKind::RValue,
                    region,
                );
            }
            let returned = load_expression(&mut expressions, target, region);
            let return_values = expressions
                .append_values(&[returned], None)
                .expect("return slots should fit");
            let module = module_with_block(
                HirBlock {
                    id: HirBlockId(0),
                    region,
                    locals: vec![hir_local(source, region), hir_local(target, region)],
                    statements: vec![
                        HirStatement {
                            id: HirNodeId(0),
                            kind: HirStatementKind::Write {
                                target: HirWriteTarget::DefineLocal(source),
                                value: seed,
                            },
                            span: None,
                        },
                        HirStatement {
                            id: HirNodeId(1),
                            kind: HirStatementKind::Write {
                                target: HirWriteTarget::DefineLocal(target),
                                value: chain,
                            },
                            span: None,
                        },
                    ],
                    terminator: HirTerminator::Return(return_values),
                },
                expressions,
            );
            let function = function_for(HirBlockId(0));
            let problem = from_hir(&module, &function, None, None, None)
                .expect("deep binop chain should extract without a depth limit");
            let fresh_events = problem
                .events()
                .iter()
                .filter(|event| matches!(event.kind, EventKind::Fresh { .. }))
                .count();
            assert_eq!(fresh_events, 2 * DEPTH + 1);
        })
        .expect("deep binop test thread should spawn")
        .join()
        .expect("deep binop extraction should not overflow the stack");
}

fn module_with_block(block: HirBlock, expressions: HirExpressionStore) -> HirModule {
    let region = block.region;
    module_with_blocks(
        vec![block],
        vec![HirRegion::lexical(region, None)],
        expressions,
    )
}

fn module_with_blocks(
    blocks: Vec<HirBlock>,
    regions: Vec<HirRegion>,
    mut expressions: HirExpressionStore,
) -> HirModule {
    expressions.freeze();
    HirModule {
        expressions,
        blocks,
        regions,
        ..HirModule::new()
    }
}

fn function_for(entry: HirBlockId) -> HirFunction {
    HirFunction {
        id: FunctionId(0),
        entry,
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            [builtin_type_ids::fixed_scalar(FixedScalar::I32)],
            None,
        )),
    }
}

fn hir_local(id: LocalId, region: RegionId) -> HirLocal {
    HirLocal {
        id,
        ty: builtin_type_ids::fixed_scalar(FixedScalar::I32),
        mutable: true,
        region,
        span: None,
    }
}

fn int_expression(
    expressions: &mut HirExpressionStore,
    value: i64,
    region: RegionId,
) -> HirValueId {
    crate::compiler_frontend::tests::hir_fixture_support::expression(
        HirExpressionKind::FixedScalar(
            FixedScalarValue::signed(FixedScalar::I32, value).expect("I32 literal in range"),
        ),
        builtin_type_ids::fixed_scalar(FixedScalar::I32),
        region,
        ValueKind::RValue,
        expressions,
    )
}

fn i64_expression(
    expressions: &mut HirExpressionStore,
    value: i64,
    region: RegionId,
) -> HirValueId {
    crate::compiler_frontend::tests::hir_fixture_support::expression(
        HirExpressionKind::FixedScalar(
            FixedScalarValue::signed(FixedScalar::I64, value).expect("I64 literal in range"),
        ),
        builtin_type_ids::fixed_scalar(FixedScalar::I64),
        region,
        ValueKind::RValue,
        expressions,
    )
}

fn hir_expression(
    expressions: &mut HirExpressionStore,
    kind: HirExpressionKind,
    type_id: TypeId,
    value_kind: ValueKind,
    region: RegionId,
) -> HirValueId {
    crate::compiler_frontend::tests::hir_fixture_support::expression(
        kind,
        type_id,
        region,
        value_kind,
        expressions,
    )
}

fn load_expression(
    expressions: &mut HirExpressionStore,
    local: LocalId,
    region: RegionId,
) -> HirValueId {
    crate::compiler_frontend::tests::hir_fixture_support::expression(
        HirExpressionKind::Load(HirPlace::local(local)),
        builtin_type_ids::fixed_scalar(FixedScalar::I32),
        region,
        ValueKind::Place,
        expressions,
    )
}

fn granular_call_parts() -> super::BorrowProblemParts {
    let argument = CallArgument {
        place: PlaceId::new(0),
        access: AccessKind::Shared,
        reserve_then_activate: false,
        use_id: UseId::new(0),
    };
    super::BorrowProblemParts {
        bindings: vec![super::Binding::synthetic(BindingId::new(0))],
        points: vec![
            ProgramPoint::new(PointId::new(0), BlockId::new(0), 0),
            ProgramPoint::new(PointId::new(1), BlockId::new(0), 1),
            ProgramPoint::new(PointId::new(2), BlockId::new(0), 2),
            ProgramPoint::new(PointId::new(3), BlockId::new(0), 3),
        ],
        blocks: vec![super::CfgBlock::new(
            BlockId::new(0),
            PointId::new(0),
            PointId::new(3),
            vec![EventId::new(0), EventId::new(1), EventId::new(2)],
        )],
        entry: BlockId::new(0),
        exits: vec![BlockId::new(0)],
        places: vec![super::Place::new(
            PlaceId::new(0),
            BindingId::new(0),
            Vec::new(),
        )],
        origins: vec![ValueOrigin::fresh(ValueOriginId::new(0))],
        uses: vec![Use {
            id: UseId::new(0),
            point: PointId::new(1),
            place: PlaceId::new(0),
            kind: UseKind::Read,
            definition: false,
        }],
        calls: vec![Call {
            id: super::CallId::new(0),
            label: "malformed-call".to_owned(),
            opaque_stores: false,
        }],
        events: vec![
            Event::new(
                EventId::new(0),
                PointId::new(1),
                EventKind::CallArgument {
                    call: super::CallId::new(0),
                    index: 0,
                    argument: argument.clone(),
                },
                EventSource::none(),
            ),
            Event::new(
                EventId::new(1),
                PointId::new(2),
                EventKind::CallEffect(CallEffect {
                    call: super::CallId::new(0),
                    arguments: vec![argument].into_boxed_slice(),
                    results: Box::new([]),
                }),
                EventSource::none(),
            ),
            Event::new(
                EventId::new(2),
                PointId::new(3),
                EventKind::Terminator {
                    kind: TerminatorEventKind::Return,
                },
                EventSource::none(),
            ),
        ],
        ..super::BorrowProblemParts::default()
    }
}

fn two_argument_call_parts() -> super::BorrowProblemParts {
    let first_argument = CallArgument {
        place: PlaceId::new(0),
        access: AccessKind::Shared,
        reserve_then_activate: false,
        use_id: UseId::new(0),
    };
    let second_argument = CallArgument {
        place: PlaceId::new(1),
        access: AccessKind::Shared,
        reserve_then_activate: false,
        use_id: UseId::new(1),
    };
    super::BorrowProblemParts {
        bindings: vec![
            super::Binding::synthetic(BindingId::new(0)),
            super::Binding::synthetic(BindingId::new(1)),
        ],
        points: vec![
            ProgramPoint::new(PointId::new(0), BlockId::new(0), 0),
            ProgramPoint::new(PointId::new(1), BlockId::new(0), 1),
            ProgramPoint::new(PointId::new(2), BlockId::new(0), 2),
            ProgramPoint::new(PointId::new(3), BlockId::new(0), 3),
            ProgramPoint::new(PointId::new(4), BlockId::new(0), 4),
        ],
        blocks: vec![super::CfgBlock::new(
            BlockId::new(0),
            PointId::new(0),
            PointId::new(4),
            vec![
                EventId::new(0),
                EventId::new(1),
                EventId::new(2),
                EventId::new(3),
            ],
        )],
        entry: BlockId::new(0),
        exits: vec![BlockId::new(0)],
        places: vec![
            super::Place::new(PlaceId::new(0), BindingId::new(0), Vec::new()),
            super::Place::new(PlaceId::new(1), BindingId::new(1), Vec::new()),
        ],
        origins: vec![ValueOrigin::fresh(ValueOriginId::new(0))],
        uses: vec![
            Use {
                id: UseId::new(0),
                point: PointId::new(1),
                place: PlaceId::new(0),
                kind: UseKind::Read,
                definition: false,
            },
            Use {
                id: UseId::new(1),
                point: PointId::new(2),
                place: PlaceId::new(1),
                kind: UseKind::Read,
                definition: false,
            },
        ],
        calls: vec![Call {
            id: CallId::new(0),
            label: "two-argument-call".to_owned(),
            opaque_stores: false,
        }],
        events: vec![
            Event::new(
                EventId::new(0),
                PointId::new(1),
                EventKind::CallArgument {
                    call: CallId::new(0),
                    index: 0,
                    argument: first_argument.clone(),
                },
                EventSource::none(),
            ),
            Event::new(
                EventId::new(1),
                PointId::new(2),
                EventKind::CallArgument {
                    call: CallId::new(0),
                    index: 1,
                    argument: second_argument.clone(),
                },
                EventSource::none(),
            ),
            Event::new(
                EventId::new(2),
                PointId::new(3),
                EventKind::CallEffect(CallEffect {
                    call: CallId::new(0),
                    arguments: vec![first_argument, second_argument].into_boxed_slice(),
                    results: Box::new([]),
                }),
                EventSource::none(),
            ),
            Event::new(
                EventId::new(3),
                PointId::new(4),
                EventKind::Terminator {
                    kind: TerminatorEventKind::Return,
                },
                EventSource::none(),
            ),
        ],
        ..super::BorrowProblemParts::default()
    }
}

#[test]
fn borrow_problem_never_call_ends_argument_liveness_at_the_terminator() {
    let (module, function) = hir_never_call_fixture();
    let target = FunctionId(1);
    let mut summaries = FxHashMap::default();
    summaries.insert(
        target,
        PublicCallSummary {
            parameters: vec![PublicCallParameterSummary {
                access: PublicCallParameterAccess::Shared,
                mutation: PublicCallMutationEffect::NoWrite,
            }],
            return_alias: FunctionReturnAliasSummary::Known(Box::default()),
            escapes_builtin_failure: false,
            uses_fast_semantics: false,
            may_trap: false,
            may_fail: false,
            may_suspend: false,
        },
    );
    let problem = from_hir(&module, &function, Some(&summaries), None, None)
        .expect("NeverCall HIR should extract");

    assert!(
        problem.control_flow().edges.is_empty(),
        "a terminating call contributes no edge"
    );
    assert_eq!(
        problem.control_flow().exits.as_ref(),
        [problem.control_flow().entry]
    );
    let (argument_event, argument_place) = problem
        .events()
        .iter()
        .find_map(|event| match &event.kind {
            EventKind::CallArgument { argument, .. } => Some((event.id, argument.place)),
            _ => None,
        })
        .expect("the terminating call should retain its granular argument");
    assert!(matches!(
        &problem
            .events()
            .last()
            .expect("events must not be empty")
            .kind,
        EventKind::Terminator {
            kind: TerminatorEventKind::NeverCall,
        }
    ));

    let analysis = LastUseAnalysis::from_problem(&problem)
        .expect("the terminating-call problem should analyze");
    let result = analysis
        .query(
            LastUseSubject::Place(argument_place),
            LastUseLocation::after_event(
                argument_event,
                problem.events()[argument_event.index()].point,
            ),
        )
        .expect("last-use query should succeed");
    assert_eq!(
        result.status,
        FutureUseStatus::NoFutureUse,
        "liveness must end at the terminating call"
    );
    assert!(matches!(
        result.witness,
        LastUseWitness::NoFutureUse { explored_exits }
            if explored_exits.as_ref() == [problem.control_flow().entry]
    ));
}

fn hir_never_call_fixture() -> (HirModule, HirFunction) {
    let region = RegionId(0);
    let parameter = LocalId(0);
    let fatal = FunctionId(1);
    let mut expressions = HirExpressionStore::default();
    let argument = hir_expression(
        &mut expressions,
        HirExpressionKind::Load(HirPlace::local(parameter)),
        builtin_type_ids::STRING,
        ValueKind::Place,
        region,
    );
    let args = expressions
        .append_values(&[argument], None)
        .expect("NeverCall argument range should fit");
    let module = module_with_block(
        HirBlock {
            id: HirBlockId(0),
            region,
            locals: vec![HirLocal {
                id: parameter,
                ty: builtin_type_ids::STRING,
                mutable: false,
                region,
                span: None,
            }],
            statements: Vec::new(),
            terminator: HirTerminator::NeverCall {
                target: CallTarget::Local(fatal),
                args,
            },
        },
        expressions,
    );
    let function = HirFunction {
        id: FunctionId(0),
        entry: HirBlockId(0),
        params: vec![parameter],
        return_contract: HirFunctionReturnContract::Never,
    };
    (module, function)
}

#[cfg(feature = "boracle")]
#[test]
fn borrow_problem_hir_extractor_keeps_authored_order_and_abi_effect_slots() {
    use crate::compiler_frontend::analysis::borrow_checker::boracle::{
        BoracleSolver, OracleBounds, OracleOutcome, execute_bounded,
    };
    use crate::compiler_frontend::hir::utils::{
        collect_reachable_blocks, for_each_terminator_target,
    };

    for (name, declarations, parameters, body, arguments, copy_slot, authored, projected) in [
        (
            "whole_then_copy",
            "",
            "target ~I32, number I32",
            "    slot ~= 2\n",
            "~slot, copy slot",
            1,
            [0, 1],
            false,
        ),
        (
            "projected_then_copy",
            "Pair = (left I32, right I32)\n",
            "target ~I32, number I32",
            "    pair ~= Pair(2, 4)\n",
            "~pair.left, copy pair.left",
            1,
            [0, 1],
            true,
        ),
        (
            "copy_then_whole_positional",
            "",
            "number I32, target ~I32",
            "    slot ~= 2\n",
            "copy slot, ~slot",
            0,
            [0, 1],
            false,
        ),
        (
            "projected_then_copy_named",
            "Pair = (left I32, right I32)\n",
            "number I32, target ~I32",
            "    pair ~= Pair(2, 4)\n",
            "target = ~pair.left, number = copy pair.left",
            0,
            [1, 0],
            true,
        ),
        (
            "copy_then_projected_named",
            "Pair = (left I32, right I32)\n",
            "target ~I32, number I32",
            "    pair ~= Pair(2, 4)\n",
            "number = copy pair.left, target = ~pair.left",
            1,
            [1, 0],
            true,
        ),
    ] {
        let source = format!(
            "{declarations}observe {{{parameters} -> I32:\n    return target + number\n}}\n\
             probe {{  -> I32:\n{body}    return observe({arguments})\n}}\n\
             $runtime\n[:[probe()]]\n"
        );
        let input = lower_boracle_source(&source);
        let module = &input.hir;
        let (block, dispatch, callee) = module
            .blocks
            .iter()
            .find_map(|block| {
                block.statements.iter().find_map(|statement| {
                    let HirStatementKind::Call {
                        target: CallTarget::Local(callee),
                        args,
                        ..
                    } = &statement.kind
                    else {
                        return None;
                    };
                    (module.expressions.values(*args).len() == 2).then_some((
                        block.id,
                        statement.id,
                        *callee,
                    ))
                })
            })
            .unwrap_or_else(|| panic!("{name}: expected the two-operand observe dispatch"));
        let schedule = module
            .side_table
            .call_operands()
            .at_dispatch(CallOperandDispatch::Statement(dispatch));
        assert_eq!(
            schedule.is_none(),
            authored == [0, 1],
            "{name}: only the named permutation needs an authored order schedule"
        );
        let function = module
            .functions
            .iter()
            .find(|function| {
                collect_reachable_blocks(function.entry, |id, visit| {
                    let block = module.blocks.iter().find(|block| block.id == id).unwrap();
                    for_each_terminator_target(&block.terminator, visit);
                    Ok::<_, std::convert::Infallible>(())
                })
                .unwrap()
                .contains(&block)
            })
            .unwrap();
        let summaries = FxHashMap::from_iter([(
            callee,
            no_store_call_summary(
                (0..2).map(|slot| {
                    if slot == copy_slot {
                        PublicCallParameterAccess::Shared
                    } else {
                        PublicCallParameterAccess::Mutable
                    }
                }),
                true,
            ),
        )]);
        let problem = from_hir(
            module,
            function,
            Some(&summaries),
            Some(input.external_package_registry.as_ref()),
            Some(&input.type_environment),
        )
        .unwrap();
        assert_eq!(problem.calls().len(), 1, "{name}");
        let call = &problem.calls()[0];
        assert!(
            !call.opaque_stores,
            "{name}: the selected effect must be supported"
        );
        let issues = problem
            .events()
            .iter()
            .filter_map(|event| match &event.kind {
                EventKind::CallArgument {
                    call: id,
                    index,
                    argument,
                } if *id == call.id => Some((event.id, *index, argument)),
                _ => None,
            })
            .collect::<Vec<_>>();
        let [
            (first, first_slot, first_arg),
            (second, second_slot, second_arg),
        ] = issues.as_slice()
        else {
            panic!("{name}: expected exactly two operand issue events");
        };
        assert_eq!([*first_slot, *second_slot], authored, "{name}");
        let copy_first = *first_slot as usize == copy_slot;
        let (exclusive, exclusive_arg, copied, copied_arg) = if copy_first {
            (second, second_arg, first, first_arg)
        } else {
            (first, first_arg, second, second_arg)
        };
        assert_eq!(exclusive_arg.access, AccessKind::Exclusive, "{name}");
        assert_eq!(exclusive_arg.reserve_then_activate, !projected, "{name}");
        assert_eq!(copied_arg.access, AccessKind::Shared, "{name}");
        let (copy_event, source_place, copy_anchor) = problem
            .events()
            .iter()
            .find_map(|event| match event.kind {
                EventKind::Copy {
                    source,
                    destination,
                    ..
                } if destination.place() == copied_arg.place => {
                    Some((event.id, source, event.source.hir_node))
                }
                _ => None,
            })
            .expect("the copy argument must use its independent destination");
        let pinned = schedule.is_some_and(|site| {
            let mut stages = module.side_table.call_operands().site(site).unwrap().stages();
            let stage = stages.next().expect("the first named operand is staged");
            assert!(stages.next().is_none(), "{name}");
            assert_eq!(stage.key.abi_slot, *first_slot, "{name}");
            let issue = problem
                .events()
                .iter()
                .find(|event| event.id == *first)
                .unwrap();
            assert_eq!(issue.source.hir_node, Some(stage.statement), "{name}");
            if copy_first {
                assert_eq!(stage.kind, CallOperandStageKind::Value, "{name}");
                assert_eq!(issue.source.hir_node, copy_anchor, "{name}");
            } else {
                assert_eq!(stage.kind, CallOperandStageKind::ProjectedPin, "{name}");
                assert!(
                    problem.events().iter().any(|event| {
                        event.source.hir_node == Some(stage.statement)
                            && matches!(event.kind, EventKind::ExclusiveAliasFromPlace { source, destination }
                                if source == source_place && destination.place() == exclusive_arg.place)
                    }),
                    "{name}: the pin aliases the same field that the copy reads"
                );
            }
            !copy_first
        });
        if !pinned {
            assert_eq!(source_place, exclusive_arg.place, "{name}");
        }
        let read = problem
            .events()
            .iter()
            .rev()
            .find(|event| {
                matches!(event.kind, EventKind::Access { use_id }
                if event.id < copy_event
                    && problem.uses()[use_id.index()].place == source_place
                    && problem.uses()[use_id.index()].kind == UseKind::Read)
            })
            .expect("expected the ordinary copy-source access");
        let effect = problem
            .events()
            .iter()
            .find_map(|event| match &event.kind {
                EventKind::CallEffect(effect) if effect.call == call.id => Some((event.id, effect)),
                _ => None,
            })
            .expect("the dispatch retains its CallEffect");
        let abi_arguments = if authored == [0, 1] {
            [*first_arg, *second_arg]
        } else {
            [*second_arg, *first_arg]
        };
        assert!(
            effect.1.arguments.iter().eq(abi_arguments),
            "{name}: CallEffect arguments must match the authored issues in ABI order",
        );
        assert!(*copied < effect.0 && *exclusive < effect.0, "{name}");
        assert!(read.id < copy_event && copy_event < *copied, "{name}");
        let reference = BoracleSolver::solve(&problem).unwrap();
        let outcome = execute_bounded(&problem, OracleBounds::default()).unwrap();
        if !projected || copy_first {
            if copy_first {
                assert!(*copied < *exclusive, "{name}");
            } else {
                assert!(*exclusive < read.id, "{name}");
            }
            assert!(reference.loans.conflicts().is_empty(), "{name}");
            assert!(
                matches!(outcome, OracleOutcome::CompleteSafe { .. }),
                "{name}: {outcome:?}"
            );
        } else {
            assert!(*exclusive < read.id, "{name}");
            assert_eq!(
                reference.loans.conflicts()[0].access_event,
                read.id,
                "{name}"
            );
            let OracleOutcome::RuntimeConflict { trace } = outcome else {
                panic!("{name}: expected a copy-source conflict, got {outcome:?}");
            };
            let conflict = trace
                .conflict
                .as_ref()
                .expect("the conflict must name its access");
            assert_eq!(conflict.access_event, read.id, "{name}");
            let capability = &trace.capabilities[conflict.capability_id.raw() as usize];
            assert_eq!(capability.issue_event, *exclusive, "{name}");
            assert!(
                !trace.entries[conflict.access_index]
                    .access
                    .as_ref()
                    .unwrap()
                    .exercised
                    .contains(&conflict.capability_id),
                "{name}"
            );
        }
    }
}

#[cfg(feature = "boracle")]
fn lower_boracle_source(
    source: &str,
) -> crate::compiler_frontend::module_compilation::BoracleModuleInput {
    use crate::build_system::build::{BuildBootstrap, bootstrap_project_build};
    use crate::build_system::create_project_modules::compile_single_file_boracle;
    use crate::compiler_frontend::build_config::BuildConfigInputSet;
    use crate::compiler_frontend::compiler_errors::CompilationOutcome;
    use crate::projects::html_project::html_project_builder::HtmlProjectBuilder;

    let directory = tempfile::tempdir().unwrap();
    let entry = directory.path().join("main.moth");
    std::fs::write(&entry, source).unwrap();
    let BuildBootstrap {
        config,
        style_directives,
        mut frontend_surface,
        mut string_table,
        ..
    } = bootstrap_project_build(
        &HtmlProjectBuilder::new(),
        entry,
        &BuildConfigInputSet::new(),
        None,
    )
    .unwrap_or_else(|_| panic!("Boracle fixture bootstrap failed"));
    match compile_single_file_boracle(
        &config,
        &style_directives,
        &mut frontend_surface,
        &mut string_table,
    )
    .unwrap()
    {
        CompilationOutcome::Success { value, .. } => value,
        CompilationOutcome::Diagnosed(_) => panic!("Boracle fixture did not lower:\n{source}"),
    }
}

fn no_store_call_summary(
    accesses: impl IntoIterator<Item = PublicCallParameterAccess>,
    returns_scalar: bool,
) -> PublicCallSummary {
    use crate::compiler_frontend::public_call_summary::typed::ScalarSource;

    let mut post = Post::default();
    if returns_scalar {
        post.results.push((
            0,
            ValueRef {
                source: ValueSource::Scalar(ScalarSource::Independent),
                access: PathAccess {
                    restriction: None,
                    derived_from: None,
                },
                dependencies: Vec::new(),
            },
        ));
    }
    PublicCallSummary {
        parameters: accesses
            .into_iter()
            .map(|access| PublicCallParameterSummary {
                access,
                mutation: PublicCallMutationEffect::NoWrite,
            })
            .collect(),
        return_alias: FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            support_count: 1,
            success: returning_post(post),
            ..Default::default()
        })),
        escapes_builtin_failure: false,
        uses_fast_semantics: false,
        may_trap: false,
        may_fail: false,
        may_suspend: false,
    }
}

#[cfg(feature = "boracle")]
#[test]
fn borrow_problem_activation_rejects_anonymous_lookup_argument_on_call_and_invoke() {
    use crate::compiler_frontend::analysis::borrow_checker::boracle::{
        BoracleSolver, OracleBounds, OracleOutcome, execute_bounded,
    };
    use crate::compiler_frontend::public_call_summary::typed::ScalarSource;

    for invoke in [false, true] {
        let region = RegionId(0);
        let values = LocalId(0);
        let lookup = LocalId(1);
        let error = LocalId(2);
        let mut expressions = HirExpressionStore::default();
        let receiver = load_expression(&mut expressions, values, region);
        let anonymous = hir_expression(
            &mut expressions,
            HirExpressionKind::Load(HirPlace::local(lookup)),
            builtin_type_ids::fixed_scalar(FixedScalar::I32),
            ValueKind::RValue,
            region,
        );
        let get_args = expressions.append_values(&[receiver], None).unwrap();
        let outer_args = expressions
            .append_values(&[receiver, anonymous], None)
            .unwrap();
        let returns = expressions.append_values(&[receiver], None).unwrap();
        let getter = FunctionId(10);
        let outer = FunctionId(11);
        let dispatch = HirNodeId(1);
        let mut statements = vec![HirStatement {
            id: HirNodeId(0),
            span: None,
            kind: HirStatementKind::Call {
                target: CallTarget::Local(getter),
                args: get_args,
                results: vec![HirLocalDestination::Define(lookup)],
            },
        }];
        let terminator = if invoke {
            HirTerminator::Invoke {
                id: dispatch,
                span: None,
                operation: HirFallibleOperation::Call {
                    target: CallTarget::Local(outer),
                    args: outer_args,
                },
                success: HirBlockId(1),
                success_results: Vec::new(),
                failure: HirBlockId(2),
                error_result: error,
            }
        } else {
            statements.push(HirStatement {
                id: dispatch,
                span: None,
                kind: HirStatementKind::Call {
                    target: CallTarget::Local(outer),
                    args: outer_args,
                    results: Vec::new(),
                },
            });
            HirTerminator::Return(returns)
        };
        let mut blocks = vec![HirBlock {
            id: HirBlockId(0),
            region,
            statements,
            terminator,
            locals: vec![
                hir_local(values, region),
                hir_local(lookup, region),
                hir_local(error, region),
            ],
        }];
        if invoke {
            for id in [HirBlockId(1), HirBlockId(2)] {
                blocks.push(HirBlock {
                    id,
                    region,
                    locals: Vec::new(),
                    statements: Vec::new(),
                    terminator: HirTerminator::Return(returns),
                });
            }
        }
        let module =
            module_with_blocks(blocks, vec![HirRegion::lexical(region, None)], expressions);
        let mut function = function_for(HirBlockId(0));
        function.params.push(values);
        let mut get_summary = no_store_call_summary([PublicCallParameterAccess::Shared], false);
        get_summary.return_alias =
            FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
                ports: vec![EntryPort::Value {
                    parameter: 0,
                    path: Box::new([]),
                }],
                support_count: 1,
                success: returning_post(Post {
                    results: vec![(
                        0,
                        ValueRef {
                            source: ValueSource::Scalar(ScalarSource::EntryValue(PortId(0))),
                            access: PathAccess {
                                restriction: None,
                                derived_from: None,
                            },
                            dependencies: Vec::new(),
                        },
                    )],
                    ..Default::default()
                }),
                ..Default::default()
            }));
        let summaries = FxHashMap::from_iter([
            (getter, get_summary),
            (
                outer,
                no_store_call_summary(
                    [
                        PublicCallParameterAccess::Mutable,
                        PublicCallParameterAccess::Shared,
                    ],
                    false,
                ),
            ),
        ]);
        let problem = from_hir(&module, &function, Some(&summaries), None, None).unwrap();
        let activations = problem
            .events()
            .iter()
            .filter_map(|event| match &event.kind {
                EventKind::CallEffect(effect) if effect.arguments.len() == 2 => {
                    assert!(effect.arguments[0].reserve_then_activate);
                    assert_eq!(effect.arguments[1].access, AccessKind::Shared);
                    assert!(!problem.calls()[effect.call.index()].opaque_stores);
                    Some(event.id)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(activations.len(), if invoke { 2 } else { 1 });
        let report = BoracleSolver::solve(&problem).unwrap();
        let conflicts = report.loans.conflicts();
        assert!(!conflicts.is_empty());
        assert!(
            conflicts
                .iter()
                .all(|witness| activations.contains(&witness.access_event))
        );
        let outcome = execute_bounded(&problem, OracleBounds::default()).unwrap();
        let OracleOutcome::RuntimeConflict { trace } = outcome else {
            panic!("lookup must still be carried at activation (invoke={invoke}): {outcome:?}");
        };
        let witness = trace.conflict.as_ref().unwrap();
        assert!(activations.contains(&witness.access_event));
        assert_eq!(witness.access_kind, AccessKind::Exclusive);
        assert_eq!(witness.capability_kind, AccessKind::Shared);
    }
}

#[test]
fn borrow_problem_hir_extractor_issues_staged_whole_at_anchor_or_declines_abandonment() {
    for abandons in [false, true] {
        let (mut module, function) = hir_never_call_fixture();
        let HirTerminator::NeverCall { target, args } = &module.blocks[0].terminator else {
            unreachable!()
        };
        let operand = module.expressions.values(*args)[0];
        let schedule = module.side_table.call_operands_mut();
        let site = schedule
            .insert_site(
                function.id,
                CallOperandCallee::Callable(target.clone()),
                1,
                None,
            )
            .unwrap();
        let key = CallOperandKey { site, abi_slot: 0 };
        let anchor = HirNodeId(0);
        schedule
            .insert_stage(CallOperandStage {
                key,
                statement: anchor,
                kind: CallOperandStageKind::Whole,
                presentation: operand,
            })
            .unwrap();
        let block = &mut module.blocks[0];
        block.locals[0].mutable = true;
        block.statements.push(HirStatement {
            id: anchor,
            span: None,
            kind: HirStatementKind::ReserveCallOperand { key, operand },
        });
        if abandons {
            block.terminator = HirTerminator::RuntimeFailure {
                message: "abandon operand evaluation".to_owned(),
                cause: None,
                kind: RuntimeFailureKind::Conversion,
            };
            schedule
                .set_exits(
                    CallOperandEdge {
                        source: block.id,
                        successor: CallOperandSuccessor::Terminal,
                    },
                    &[site],
                )
                .unwrap();
        } else {
            schedule
                .set_dispatch(site, CallOperandDispatch::Terminator(block.id))
                .unwrap();
            block.statements.push(HirStatement {
                id: HirNodeId(1),
                span: None,
                kind: HirStatementKind::Call {
                    target: CallTarget::Local(FunctionId(2)),
                    args: crate::compiler_frontend::hir::expression_store::HirValueRange::empty(),
                    results: Vec::new(),
                },
            });
        }
        let summaries = FxHashMap::from_iter([(
            FunctionId(1),
            no_store_call_summary([PublicCallParameterAccess::Mutable], false),
        )]);
        let result = from_hir(&module, &function, Some(&summaries), None, None);
        if abandons {
            assert!(matches!(
                result,
                Err(super::ProblemExtractionError::UnsupportedCallOperandScope { site: found })
                    if found == site
            ));
            #[cfg(feature = "boracle")]
            {
                use crate::compiler_frontend::analysis::borrow_checker::boracle::{
                    BoracleDump, BoracleRuleSelection, BoracleServiceOptions, run_hir_module,
                };
                use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
                use crate::compiler_frontend::module_compilation::BoracleModuleInput;

                let function_id = function.id.0;
                module.functions.push(function);
                let input = BoracleModuleInput {
                    hir: module,
                    type_environment: TypeEnvironment::new(),
                    external_package_registry: std::sync::Arc::new(ExternalPackageRegistry::new()),
                    source_path: "abandon.moth".into(),
                };
                for dump in [BoracleDump::Problem, BoracleDump::Differential] {
                    let output = run_hir_module(
                        &input,
                        BoracleServiceOptions {
                            dump,
                            rule_selection: BoracleRuleSelection::default(),
                        },
                    )
                    .unwrap();
                    assert!(output.ends_with(&format!(
                        "\nfunction {function_id}\nunsupported = UnsupportedCallOperandScope {{ site: {} }}\n",
                        site.0,
                    )), "{output}");
                    assert!(!output.contains("CompleteSafe"), "{output}");
                }
            }
        } else {
            let problem = result.expect("same-block reservation can be represented");
            let issues = problem
                .events()
                .iter()
                .filter(|event| matches!(event.kind, EventKind::CallArgument { index: 0, .. }))
                .collect::<Vec<_>>();
            assert_eq!(issues.len(), 1);
            assert_eq!(issues[0].source.hir_node, Some(anchor));
            let effects = problem
                .events()
                .iter()
                .filter_map(|event| match &event.kind {
                    EventKind::CallEffect(effect) => Some((event.id, effect)),
                    _ => None,
                })
                .collect::<Vec<_>>();
            let [(nested_event, nested), (own_event, own)] = effects.as_slice() else {
                panic!("the two distinct dispatches must each publish their effect");
            };
            let EventKind::CallArgument { call, .. } = issues[0].kind else {
                unreachable!()
            };
            assert_ne!(nested.call, call);
            assert_eq!(own.call, call);
            assert!(issues[0].id < *nested_event && nested_event < own_event);
            assert!(!problem.calls()[0].opaque_stores);
        }
    }
}
