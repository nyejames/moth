use super::{
    AllocationFunction, AllocationGraph, BorrowCheckReport, ConvergenceModel, ConvergenceNode,
    DiagnosticBag, FunctionId, FunctionReturnAliasSummary, GeneratedFunctionTransaction,
    GeneratedRequestEntry, GeneratedRequestFacts, HirModule, HirStatementKind, PreparedHirFixture,
    PublicCallSummaryTransition, PublishedBoundary, cold_fixture_metadata,
    collect_module_function_link_facts, drive_fixture_final_allocations, fixture_function,
    generated_identity, publish_allocation_row, seed_call_summaries, solve_fixture_metadata,
    stabilize_call_metadata, test_module, validate_public_call_summary_transition,
};
use crate::compiler_frontend::analysis::borrow_checker::{
    check_borrows_attributed, snapshot_quotient_for_test,
    summarize_call_allocations_with_projection, with_snapshot_terms_for_test,
};
use crate::compiler_frontend::compiler_messages::PreparedFailure;
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::module_compilation::GeneratedFunctionSidecar;
use crate::compiler_frontend::public_call_summary::typed::{
    BindingPost, CellPort, CellPost, EntryPort, ObjectRef, PathAccess, Permission,
    PermissionTarget, PortId, Post, RetainedRoute, SupportId, TypedCallAllocationFacts,
    ValueSource,
    guard::{Guard, IdentityKind, Predicate, Role},
    lane::{Component, Lane, Product, with_reference_snapshot_fold},
};
use crate::compiler_frontend::public_call_summary::{CallField, PublicCallSummary};
use crate::compiler_frontend::source::SourceSpan;
use rustc_hash::{FxHashMap, FxHashSet};
use std::convert::Infallible;
use std::sync::Arc;

#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
use crate::compiler_frontend::instrumentation::{
    FrontendCounter, capture_counters_for_test, frontend_counter_test_values, lock_counter_test,
    reset_frontend_counters,
};

const SOURCE: &str = r#"
Holder = |tag I32|
Other = |tag I32|
Pair = |left Holder, right Holder|
choose |a Holder, b Holder, c Holder, d Holder| -> Holder:
    if a.tag is 0:
        return d
    ;
    return a
;
writer |a Holder, b Holder, c Holder, d Holder| -> Holder:
    return choose(a, b, c, d)
;
relay |a Holder, b Holder, c Holder, d Holder, spare Other| -> Holder, Other:
    value = writer(a, b, c, d)
    return value, spare
;
projected |a Holder, b Holder, c Holder, d Holder, spare Other| -> Holder:
    value, unused = relay(a, b, c, d, spare)
    return value
;
scheduled |a Holder, b Holder, c Holder, d Holder| -> I32:
    unused = writer(a, b, c, d)
    return 5
;
update_and_read |target ~I32, observed I32|:
    ~target = copy observed
;
rejected |pair ~Pair, b Holder, c Holder| -> I32:
    spare ~= 15
    value = writer(pair.left, b, c, pair.right)
    update_and_read(~pair.left.tag, value.tag)
    ~pair.right.tag = 17
    return value.tag
;
"#;

const FIRST_CONFLICT: &str = "~pair.left.tag, value.tag";
const DISJOINT_FIRST: &str = "~spare, value.tag";
const SECOND_CONFLICT: &str = "~pair.right.tag = 17";
const DISJOINT_SECOND: &str = "~spare = 17";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Schedule {
    LeftFirst,
    RightFirst,
    Batched,
    Cold,
    Uniform,
}

impl Schedule {
    fn stages(self) -> &'static [u8] {
        match self {
            Self::LeftFirst => &[0b001, 0b011, 0b111],
            Self::RightFirst => &[0b001, 0b101, 0b111],
            Self::Batched | Self::Cold | Self::Uniform => &[0b111],
        }
    }
}

// Take both complete posts from the ordinary body. The test changes only their
// guard stream, not the load/return layout, support ownership, or actual custody.
struct Witness {
    ports: Vec<EntryPort>,
    support: SupportId,
    rows: [(Guard, Product); 3],
}

impl Witness {
    fn from_provider(summary: &PublicCallSummary) -> Self {
        let facts = summary.return_alias.facts().unwrap();
        let ports = [0, 1, 2, 3].map(|parameter| {
            PortId(
                facts
                    .ports
                    .binary_search(&EntryPort::Value {
                        parameter,
                        path: Box::new([]),
                    })
                    .unwrap_or_else(|_| {
                        panic!("writer must name formal {parameter}: {:?}", facts.ports)
                    }) as u32,
            )
        });
        let [a, b, c, d] = ports;
        let mut posts = [None, None];
        facts
            .success
            .visit_products(|_, product| {
                for component in product.components() {
                    for post in &component.alternatives {
                        let [(0, value)] = post.results.as_slice() else {
                            continue;
                        };
                        if let ValueSource::Allocation(ObjectRef::Entry(port)) = &value.source
                            && let Some(index) = [a, d].iter().position(|entry| entry == port)
                        {
                            let row = (component.support, post.clone());
                            if posts[index].as_ref().is_none_or(|old| &row < old) {
                                posts[index] = Some(row);
                            }
                        }
                    }
                }
                Ok::<_, Infallible>(())
            })
            .unwrap();
        let [(support, r), (other, q)] =
            posts.map(|post| post.expect("writer's actual result post"));
        assert_eq!(support, other);
        assert_ne!(r, q);
        let whole = |post| {
            Product::new(vec![Component {
                support,
                alternatives: vec![post],
            }])
            .unwrap()
        };
        let r = whole(r);
        let equal = |x, y| Predicate::Equal(IdentityKind::Allocation, x, y);
        let guard = |ab, ac| {
            Guard::new([(equal(a, b), ab), (equal(a, c), ac), (equal(b, d), false)]).unwrap()
        };
        Self {
            ports: facts.ports.clone(),
            support,
            rows: [
                (guard(false, false), r.clone()),
                (guard(true, false), r),
                (guard(true, true), whole(q)),
            ],
        }
    }

    fn extract<T>(
        &self,
        writer: FunctionId,
        stage: u8,
        uniform: bool,
        run: impl FnOnce() -> T,
    ) -> T {
        let Self {
            ports,
            support,
            rows,
        } = self;
        let (ports, support, rows) = (ports.clone(), *support, rows.clone());
        with_snapshot_terms_for_test(
            writer,
            move |selected, schema| {
                assert_eq!(schema, ports.as_slice());
                (selected == support).then(|| {
                    let success = if uniform {
                        vec![(Guard::default(), rows[0].1.clone())]
                    } else {
                        rows.iter()
                            .enumerate()
                            .filter(|(index, _)| stage & (1 << *index) != 0)
                            .map(|(_, row)| row.clone())
                            .collect()
                    };
                    [success, Vec::new()]
                })
            },
            run,
        )
    }
}

#[derive(Debug, PartialEq, Eq)]
struct DeliveryStep {
    provider_row: PublicCallSummary,
    caller_rows: [FxHashMap<FunctionId, PublicCallSummary>; 2],
    transitions: [PublicCallSummaryTransition; 2],
    notifications: [Vec<FunctionId>; 2],
    visits: [Vec<usize>; 2],
    publication_work: Vec<usize>,
    extraction_work: Vec<usize>,
    redelivery_work: Vec<usize>,
}

type Validation = Result<BorrowCheckReport, (&'static str, Option<SourceSpan>, String)>;

struct DeliveryRun {
    steps: Vec<DeliveryStep>,
    reports: [BorrowCheckReport; 3],
    validation: [Validation; 2],
    caller_controls: [Vec<usize>; 2],
}

fn pending(report: &BorrowCheckReport) -> Vec<FunctionId> {
    let mut ids: Vec<_> = report.metadata.pending().iter().copied().collect();
    ids.sort_unstable_by_key(|id| id.0);
    ids
}

fn reset_work() {
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    reset_frontend_counters();
}

fn publication_work() -> Vec<usize> {
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    return frontend_counter_test_values(&[
        FrontendCounter::BorrowAllocationAdmissions,
        FrontendCounter::BorrowAllocationPreflights,
        FrontendCounter::BorrowAllocationExactBottomChecks,
    ]);
    #[cfg(not(all(feature = "benchmark_counters", feature = "timers")))]
    Vec::new()
}

#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
const PROJECTION: usize = 0;
#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
const SCHEDULE_UNIFORM: usize = 1;
#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
const SCHEDULE_MATCHED: usize = 2;
#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
const ENTRY_PRESENTATIONS: usize = 3;
#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
const MATCHED_PRODUCTS: usize = 4;
#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
const CAPTURED_POSTS: usize = 5;

fn extraction_work() -> Vec<usize> {
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    return frontend_counter_test_values(&[
        FrontendCounter::BorrowSnapshotProjectedCalls,
        FrontendCounter::BorrowSnapshotScheduleUniform,
        FrontendCounter::BorrowSnapshotScheduleMatched,
        FrontendCounter::BorrowEntryGuardPresentations,
        FrontendCounter::BorrowMatcherProductVisits,
        FrontendCounter::BorrowCapturePostVisits,
        FrontendCounter::BorrowAllocationAdmissions,
        FrontendCounter::BorrowAllocationPreflights,
        FrontendCounter::BorrowFirstExtractions,
        FrontendCounter::BorrowDirtyReextractions,
        FrontendCounter::BorrowDependencyRevisits,
        FrontendCounter::BorrowIndexRebuildFunctions,
        FrontendCounter::BorrowProjectionAdjacencyVisits,
        FrontendCounter::BorrowMatcherGuardTests,
        FrontendCounter::BorrowEntryIdentityAlternativeRuns,
        FrontendCounter::BorrowEntryIdentityAlternativeBlockVisits,
        FrontendCounter::BorrowStatementVisitCount,
        FrontendCounter::BorrowTerminatorVisitCount,
        FrontendCounter::BorrowValidationRowsCloned,
        FrontendCounter::BorrowValidationRowsJoined,
    ]);
    #[cfg(not(all(feature = "benchmark_counters", feature = "timers")))]
    Vec::new()
}

fn validate(
    fixture: &PreparedHirFixture,
    hir: &HirModule,
    report: &BorrowCheckReport,
) -> Validation {
    check_borrows_attributed(
        hir,
        &fixture.hir.type_environment,
        &fixture.packages,
        &fixture.paths,
        &fixture.strings,
        (
            report.analysis.public_call_summaries.clone(),
            &fixture.type_projection(),
            &report.metadata,
        ),
        #[cfg(feature = "detailed_timers")]
        None,
    )
    .map_err(|error| {
        let draft = error.into_draft_or_infrastructure().unwrap();
        (draft.code(), draft.primary_span(), format!("{draft:?}"))
    })
}

fn caller_control(
    fixture: &PreparedHirFixture,
    hir: &HirModule,
    report: &BorrowCheckReport,
    function: FunctionId,
) -> Vec<usize> {
    let mut replay = report.clone();
    replay.metadata.refresh_inputs([function]);
    reset_work();
    let changed = stabilize_call_metadata(
        hir,
        &fixture.hir.type_environment,
        &fixture.packages,
        &fixture.paths,
        &fixture.strings,
        &fixture.type_projection(),
        &mut replay,
        Some(&FxHashSet::from_iter([function])),
    )
    .unwrap();
    assert!(changed.is_empty());
    assert!(pending(&replay).is_empty());
    assert_eq!(
        replay.analysis.public_call_summaries,
        report.analysis.public_call_summaries
    );
    extraction_work()
}

fn run_delivery(
    fixture: &PreparedHirFixture,
    schedule: Schedule,
    diagnostic_caller: bool,
) -> DeliveryRun {
    let writer = fixture_function(fixture, "writer");
    let choose = fixture_function(fixture, "choose");
    let relay = fixture_function(fixture, "relay");
    let projected = fixture_function(fixture, "projected");
    let scheduled = fixture_function(fixture, "scheduled");
    let bad = fixture_function(fixture, "rejected");
    let identity = generated_identity("snapshot_writer");
    let mirror = generated_identity("snapshot_mirror");
    let target = CallTarget::Generated(Box::new(identity.clone()));
    let mut base = fixture.hir.hir_module.clone();
    let mut provider = test_module();
    let executable = &mut provider.executable;
    executable.hir = base.clone();
    executable
        .hir
        .functions
        .retain(|function| [writer, choose].contains(&function.id));
    executable.hir.start_function = None;
    executable
        .hir
        .function_ids_by_generated
        .insert(identity.clone(), writer);
    executable.type_environment = fixture.hir.type_environment.clone();
    provider.link_facts.external_package_registry = Arc::clone(&fixture.packages);
    provider.link_facts.functions = collect_module_function_link_facts(&executable.hir).unwrap();
    let natural = cold_fixture_metadata(fixture, &executable.hir);
    let witness = Witness::from_provider(&natural.analysis.public_call_summaries[&writer]);
    executable.borrow_analysis =
        seed_call_summaries(&executable.hir, &fixture.paths, &fixture.strings).unwrap();
    let pending_writer = executable.borrow_analysis.analysis.public_call_summaries[&writer].clone();
    assert_eq!(
        pending_writer.return_alias,
        FunctionReturnAliasSummary::Pending
    );
    let contract = executable
        .hir
        .functions
        .iter()
        .find(|f| f.id == writer)
        .unwrap()
        .return_contract
        .clone();

    base.functions.retain(|function| {
        ![writer, choose].contains(&function.id) && (diagnostic_caller || function.id != bad)
    });
    for statement in base
        .blocks
        .iter_mut()
        .flat_map(|block| &mut block.statements)
    {
        if let HirStatementKind::Call { target: input, .. } = &mut statement.kind
            && *input == CallTarget::Local(writer)
        {
            *input = target.clone();
        }
    }
    base.call_result_contracts.insert(target.clone(), contract);
    base.generated_call_summaries
        .insert(identity.clone(), pending_writer.clone());
    let base_links = collect_module_function_link_facts(&base).unwrap();
    let mut base_report = seed_call_summaries(&base, &fixture.paths, &fixture.strings).unwrap();
    // Only the cold path starts without a settled caller. On ordinary delivery,
    // each receiver must be requeued from an empty worklist.
    if schedule != Schedule::Cold {
        solve_fixture_metadata(fixture, &base, &mut base_report);
        assert!(pending(&base_report).is_empty());
    }

    let mut receiver = test_module();
    receiver.link_facts.external_package_registry = Arc::clone(&fixture.packages);
    receiver.link_facts.functions = base_links.clone();
    receiver.executable.hir = base.clone();
    receiver
        .executable
        .hir
        .function_ids_by_generated
        .insert(mirror.clone(), projected);
    receiver.executable.type_environment = fixture.hir.type_environment.clone();
    receiver.executable.borrow_analysis = base_report.clone();
    let pending_mirror = base_report.analysis.public_call_summaries[&projected].clone();

    let published = PublishedBoundary::empty();
    let mut transaction = GeneratedFunctionTransaction::new(published.view());
    for (name, id, initial, module) in [
        ("snapshot_writer", &identity, pending_writer, provider),
        ("snapshot_mirror", &mirror, pending_mirror, receiver),
    ] {
        let request = transaction.register_requests([GeneratedRequestFacts {
            identity: id.clone(),
            display_name: name.to_owned(),
            call_span: None,
        }])[0];
        assert_eq!(
            transaction.enter(request),
            GeneratedRequestEntry::Materialise
        );
        transaction.complete(
            request,
            initial,
            GeneratedFunctionSidecar::new(id.clone(), module),
            DiagnosticBag::new(),
        );
    }
    let model = ConvergenceModel::from_link_facts(&base_links, transaction.completed_link_facts());
    let graph = AllocationGraph::new(&base, &base_links, &transaction, &model);
    let owner = |id| {
        model
            .node_id(&ConvergenceNode::Generated(Box::new(id)))
            .unwrap()
    };
    let source = AllocationFunction(owner(identity.clone()), writer);
    let mirror_source = AllocationFunction(owner(mirror.clone()), projected);
    let mut direct = vec![relay, scheduled];
    if diagnostic_caller {
        direct.push(bad);
    }
    direct.sort_unstable_by_key(|id| id.0);
    assert_eq!(graph.inputs(source).count(), 2);
    for input in graph.inputs(source) {
        assert_eq!(input.callers, direct);
        assert_eq!(input.target, target);
    }

    let caller_ids: Vec<_> = base.functions.iter().map(|function| function.id).collect();
    let visit_counts = |report: &BorrowCheckReport| {
        caller_ids
            .iter()
            .map(|&id| report.metadata.visit_count(id))
            .collect::<Vec<_>>()
    };
    let mut steps = Vec::new();
    for &stage in schedule.stages() {
        let before = transaction.summary(&identity).unwrap().clone();
        let before_visits = [
            visit_counts(&base_report),
            visit_counts(
                &transaction
                    .sidecar(&mirror)
                    .module
                    .executable
                    .borrow_analysis,
            ),
        ];
        reset_work();
        let provider = &mut transaction.sidecar_mut(&identity).module.executable;
        witness.extract(writer, stage, schedule == Schedule::Uniform, || {
            if schedule == Schedule::Cold {
                provider.borrow_analysis = cold_fixture_metadata(fixture, &provider.hir);
            } else {
                provider.borrow_analysis.metadata.refresh_inputs([writer]);
                solve_fixture_metadata(fixture, &provider.hir, &mut provider.borrow_analysis);
            }
        });
        let producer_work = extraction_work();
        let row = provider.borrow_analysis.analysis.public_call_summaries[&writer].clone();
        let widened = validate_public_call_summary_transition(&before, &row).unwrap();
        assert_eq!(widened, PublicCallSummaryTransition::Widened);
        reset_work();
        publish_allocation_row(
            &mut base,
            &mut base_report,
            &mut transaction,
            &model,
            &graph,
            source,
        )
        .expect("ordinary generated publication admits the extracted witness");
        let publication_work_for_stage = publication_work();
        assert_eq!(transaction.summary(&identity), Some(&row));
        let installed = &transaction.sidecar(&mirror).module.executable;
        assert_eq!(base.generated_call_summaries[&identity], row);
        assert_eq!(installed.hir.generated_call_summaries[&identity], row);
        let notifications = [pending(&base_report), pending(&installed.borrow_analysis)];
        if schedule != Schedule::Cold {
            assert_eq!(notifications, [direct.clone(), direct.clone()]);
        }
        reset_work();
        if schedule == Schedule::Cold {
            base_report = cold_fixture_metadata(fixture, &base);
            let executable = &mut transaction.sidecar_mut(&mirror).module.executable;
            executable.borrow_analysis = cold_fixture_metadata(fixture, &executable.hir);
            publish_allocation_row(
                &mut base,
                &mut base_report,
                &mut transaction,
                &model,
                &graph,
                mirror_source,
            )
            .unwrap();
        } else {
            drive_fixture_final_allocations(
                fixture,
                &mut base,
                &mut transaction,
                &mut base_report,
                &model,
                &graph,
            )
            .expect("production convergence must settle the notified caller closure");
        }
        let mut work = producer_work;
        work.extend(extraction_work());
        let receiver = &transaction
            .sidecar(&mirror)
            .module
            .executable
            .borrow_analysis;
        let after_visits = [visit_counts(&base_report), visit_counts(receiver)];
        let visits = std::array::from_fn(|owner| {
            after_visits[owner]
                .iter()
                .zip(&before_visits[owner])
                .map(|(new, old)| new - old)
                .collect::<Vec<_>>()
        });
        if schedule != Schedule::Cold {
            for function in direct.iter().chain([&projected]) {
                let index = caller_ids.iter().position(|id| id == function).unwrap();
                assert!(visits.iter().all(|owner| owner[index] > 0), "{function:?}");
            }
        }
        let caller_rows = [
            base_report.analysis.public_call_summaries.clone(),
            receiver.analysis.public_call_summaries.clone(),
        ];
        assert_eq!(caller_rows[0], caller_rows[1]);
        assert_eq!(
            transaction.summary(&mirror),
            Some(&caller_rows[1][&projected])
        );
        assert!(pending(&base_report).is_empty());
        assert!(pending(receiver).is_empty());

        let unchanged =
            validate_public_call_summary_transition(transaction.summary(&identity).unwrap(), &row)
                .unwrap();
        assert_eq!(unchanged, PublicCallSummaryTransition::Unchanged);
        reset_work();
        publish_allocation_row(
            &mut base,
            &mut base_report,
            &mut transaction,
            &model,
            &graph,
            source,
        )
        .expect("identical retained redelivery must be admitted without notification");
        let redelivery_work = publication_work();
        assert!(pending(&base_report).is_empty());
        assert!(
            pending(
                &transaction
                    .sidecar(&mirror)
                    .module
                    .executable
                    .borrow_analysis
            )
            .is_empty()
        );
        assert_eq!(transaction.summary(&identity), Some(&row));
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
        {
            assert_eq!(&publication_work_for_stage[..2], [1, 3]);
            assert_eq!(redelivery_work, [1, 3, 0]);
        }
        steps.push(DeliveryStep {
            provider_row: row,
            caller_rows,
            transitions: [widened, unchanged],
            notifications,
            visits,
            publication_work: publication_work_for_stage,
            extraction_work: work,
            redelivery_work,
        });
    }

    let facts = steps
        .last()
        .unwrap()
        .provider_row
        .return_alias
        .facts()
        .unwrap();
    if schedule == Schedule::Uniform {
        assert_eq!(facts.success.structural_reach(), Some(true));
    } else {
        assert_eq!(facts.success.structural_reach(), None);
        assert_eq!(facts.success.decision_count(), 5);
    }
    assert_eq!(facts.error, Lane::Bottom);
    for function in [projected, scheduled] {
        let facts = base_report.analysis.public_call_summaries[&function]
            .return_alias
            .facts()
            .unwrap();
        assert!(facts.success.for_presentation(|_| false).is_some());
        assert_eq!(
            facts.success.for_presentation(|_| true).is_some(),
            schedule == Schedule::Uniform
        );
    }
    let caller_controls = [projected, scheduled]
        .map(|function| caller_control(fixture, &base, &base_report, function));
    let receiver = &transaction.sidecar(&mirror).module.executable;
    reset_work();
    let validation = [
        validate(fixture, &base, &base_report),
        validate(fixture, &receiver.hir, &receiver.borrow_analysis),
    ];
    if !diagnostic_caller {
        for result in &validation {
            let accepted = result
                .as_ref()
                .expect("shared callers can validate against the witness");
            assert!(!accepted.analysis.statement_facts.is_empty());
            assert!(!accepted.analysis.terminator_facts.is_empty());
            assert!(!accepted.analysis.value_facts.is_empty());
        }
    }
    let validation_work = extraction_work();
    // Validation (as distinct from extraction) has its own physical identity replay.
    steps
        .last_mut()
        .unwrap()
        .extraction_work
        .extend(validation_work);
    DeliveryRun {
        steps,
        reports: [
            transaction
                .sidecar(&identity)
                .module
                .executable
                .borrow_analysis
                .clone(),
            base_report,
            receiver.borrow_analysis.clone(),
        ],
        validation,
        caller_controls,
    }
}

fn compare_final(left: &DeliveryRun, right: &DeliveryRun) {
    compare_reports(&left.reports, &right.reports);
    for (left, right) in left.validation.iter().zip(&right.validation) {
        compare_validation(left, right);
    }
}

fn compare_reports(left: &[BorrowCheckReport], right: &[BorrowCheckReport]) {
    assert_eq!(left.len(), right.len());
    for (left, right) in left.iter().zip(right) {
        assert_eq!(
            left.analysis.public_call_summaries,
            right.analysis.public_call_summaries
        );
        assert!(pending(left).is_empty());
        assert!(pending(right).is_empty());
        for &function in left.analysis.public_call_summaries.keys() {
            assert!(
                left.metadata
                    .has_same_canonical_schema(&right.metadata, function),
                "schema for {function:?}"
            );
        }
    }
}

fn compare_validation(left: &Validation, right: &Validation) {
    match (left, right) {
        (Ok(left), Ok(right)) => {
            let (left, right) = (&left.analysis, &right.analysis);
            assert_eq!(left.public_call_summaries, right.public_call_summaries);
            assert_eq!(left.statement_facts, right.statement_facts);
            assert_eq!(left.terminator_facts, right.terminator_facts);
            assert_eq!(left.value_facts, right.value_facts);
            assert_eq!(left.advisory_drop_sites, right.advisory_drop_sites);
        }
        (Err(left), Err(right)) => assert_eq!(left, right),
        _ => panic!("mandatory validation outcomes differ: {left:?}, {right:?}"),
    }
}

fn compare_schedule(
    fixture: &PreparedHirFixture,
    schedule: Schedule,
    diagnostic_caller: bool,
) -> DeliveryRun {
    let current = run_delivery(fixture, schedule, diagnostic_caller);
    let reference =
        with_reference_snapshot_fold(|| run_delivery(fixture, schedule, diagnostic_caller));
    assert_eq!(current.steps, reference.steps, "{schedule:?}");
    assert_eq!(
        current.caller_controls, reference.caller_controls,
        "{schedule:?}"
    );
    compare_final(&current, &reference);
    current
}

#[test]
fn snapshot_witness_generated_delivery() {
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    let (_lock, _capture) = (lock_counter_test(), capture_counters_for_test());
    let fixture = PreparedHirFixture::new(SOURCE);
    let batched = compare_schedule(&fixture, Schedule::Batched, false);
    for schedule in [Schedule::LeftFirst, Schedule::RightFirst, Schedule::Cold] {
        compare_final(&batched, &compare_schedule(&fixture, schedule, false));
    }
    let uniform = compare_schedule(&fixture, Schedule::Uniform, false);
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    {
        assert!(batched.caller_controls[0][PROJECTION] > 0);
        assert!(batched.caller_controls[1][SCHEDULE_MATCHED] > 0);
        assert!(batched.caller_controls[1][MATCHED_PRODUCTS] > 0);
        assert_eq!(batched.caller_controls[1][CAPTURED_POSTS], 0);
        assert!(uniform.caller_controls[1][SCHEDULE_UNIFORM] > 0);
        assert_eq!(uniform.caller_controls[1][SCHEDULE_MATCHED], 0);
        assert_eq!(uniform.caller_controls[1][MATCHED_PRODUCTS], 0);
        assert!(
            uniform.caller_controls[1][ENTRY_PRESENTATIONS]
                < batched.caller_controls[1][ENTRY_PRESENTATIONS]
        );
    }
    #[cfg(not(all(feature = "benchmark_counters", feature = "timers")))]
    let _ = uniform;
}

#[test]
fn snapshot_witness_generated_diagnostics() {
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    let (_lock, _capture) = (lock_counter_test(), capture_counters_for_test());
    // Both entry presentations reach this one writer call. In the baseline
    // b and c are disjoint from pair.left, so the result conflicts with the
    // reservation on pair.left.tag. When b and c alias pair.left, the result
    // instead aliases pair.right, conflicting only with the later store.
    // Redirecting the first reservation leaves both presentations intact.
    let without_first = SOURCE.replace(FIRST_CONFLICT, DISJOINT_FIRST);
    let disjoint = without_first.replace(SECOND_CONFLICT, DISJOINT_SECOND);
    for (source, conflict) in [
        (SOURCE, Some((FIRST_CONFLICT, 11..14))),
        (without_first.as_str(), Some((SECOND_CONFLICT, 16..17))),
        (disjoint.as_str(), None),
    ] {
        let fixture = PreparedHirFixture::new(source);
        let batched = compare_schedule(&fixture, Schedule::Batched, true);
        for result in &batched.validation {
            if let Some((operation, offset)) = &conflict {
                let (code, span, _) = result.as_ref().expect_err("presentation conflicts");
                let start = source.find(operation).unwrap() as u32;
                let range = span.unwrap().local().inline_range().unwrap();
                assert_eq!(*code, "MOTH-BORROW-0007");
                assert_eq!(
                    range.start()..range.end(),
                    start + offset.start..start + offset.end
                );
            } else {
                result.as_ref().expect("both presentations are disjoint");
            }
        }
        for schedule in [Schedule::LeftFirst, Schedule::RightFirst, Schedule::Cold] {
            compare_final(&batched, &compare_schedule(&fixture, schedule, true));
        }
    }
}

const QUOTIENT_SOURCE: &str = r#"
Holder = |items {I32}|
put |h ~Holder, a {I32}, b {I32}, c {I32}, d {I32}, choose_a Bool, tag I32|:
    if choose_a:
        ~h.items = a
    else
        ~h.items = b
    ;
;
relay |h ~Holder, a {I32}, b {I32}, c {I32}, d {I32}, choose_a Bool|:
    put(~h, a, b, c, d, choose_a, 0)
;
probe || -> I32:
    a = {1}
    b ~= {2}
    c = {3}
    d = {4}
    h ~= Holder(a)
    relay(~h, a, b, c, d, true)
    ~b.push(9)
    return h.items.length()
;
"#;

const SHORT_QUOTIENT_SOURCE: &str = r#"
Holder = |items {I32}|
put |h ~Holder, a {I32}, b {I32}, choose_a Bool, tag I32|:
    if choose_a:
        ~h.items = a
    else
        ~h.items = b
    ;
;
relay |h ~Holder, a {I32}, b {I32}, choose_a Bool|:
    put(~h, a, b, choose_a, 0)
;
probe || -> I32:
    a = {1}
    b = {2}
    h ~= Holder(a)
    relay(~h, a, b, true)
    return h.items.length()
;
"#;

const NESTED_QUOTIENT_SOURCE: &str = r#"
Holder = |items {I32}|
put |h ~Holder, k ~Holder, a {I32}, b {I32}, c {I32}, d {I32}, first Bool|:
    if first:
        ~h.items = a
        ~k.items = c
    else
        ~h.items = b
        ~k.items = a
    ;
;
relay |h ~Holder, k ~Holder, a {I32}, b {I32}, c {I32}, d {I32}, first Bool|:
    put(~h, ~k, a, b, c, d, first)
;
probe || -> I32:
    a = {1}
    b = {2}
    c = {3}
    d ~= {4}
    h ~= Holder(a)
    k ~= Holder(b)
    relay(~h, ~k, a, b, c, d, true)
    ~d.push(9)
    return k.items.length()
;
"#;

const RETURNED_LOAN_SOURCE: &str = r#"
Leaf = |items {I32}|
Pair = |left Leaf, right Leaf|
put |p ~Pair, v {I32}, tag I32| -> {I32}:
    ~p.left.items = v
    return p.right.items
;
relay |p ~Pair, v {I32}| -> {I32}:
    return put(~p, v, 1)
;
probe || -> I32:
    x ~= Leaf({1})
    pr ~= Pair(x, x)
    vv ~= {5}
    r = relay(~pr, vv)
    ~vv.push(1)
    return r.length()
;
"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QuotientDelivery {
    Bottom,
    SamePreimage,
    NestedHolders,
    Equivalent,
    Widening,
    MultiDescriptor,
    GuardedOutcome,
    ReturnedLoan,
    SparseError,
}

fn root_value(ports: &[EntryPort], parameter: usize) -> PortId {
    PortId(
        ports
            .binary_search(&EntryPort::Value {
                parameter,
                path: Box::new([]),
            })
            .unwrap() as u32,
    )
}

fn replacement_source(post: &Post) -> Option<PortId> {
    let [(_, CellPost::Replace(values))] = post.cells.as_slice() else {
        return None;
    };
    let [Some(value)] = values.as_slice() else {
        return None;
    };
    match value.source {
        ValueSource::Allocation(ObjectRef::Entry(port)) => Some(port),
        _ => None,
    }
}

fn quotient_provider_row(
    natural: &PublicCallSummary,
    delivery: QuotientDelivery,
) -> PublicCallSummary {
    let mut row = natural.clone();
    let FunctionReturnAliasSummary::Known(facts) = &mut row.return_alias else {
        panic!("the fixture provider has a solved row");
    };
    if delivery == QuotientDelivery::NestedHolders {
        assert!(matches!(facts.success, Lane::Decision(_)));
        assert!(
            facts
                .permissions
                .iter()
                .any(|row| !row.guard.literals().is_empty())
        );
        return row;
    }
    if delivery == QuotientDelivery::ReturnedLoan {
        return row;
    }
    if delivery == QuotientDelivery::SparseError {
        // Terminal is ABI-valid as a projected binding source. On the Slot
        // presentation it captures only an owned slot, so sparse replay must
        // return its original internal error, not publish a partial transfer.
        **facts = TypedCallAllocationFacts {
            ports: vec![EntryPort::Wrapper(0), EntryPort::Terminal(0)],
            support_count: 1,
            success: Lane::Returning(
                Product::new(vec![Component {
                    support: SupportId(0),
                    alternatives: vec![Post {
                        bindings: vec![(
                            ObjectRef::Entry(PortId(0)),
                            BindingPost::Projected(
                                CellPort::Terminal(PortId(1)),
                                RetainedRoute {
                                    access: PathAccess {
                                        restriction: Some(Permission::ReadOnly),
                                        derived_from: None,
                                    },
                                    dependencies: Vec::new(),
                                },
                            ),
                        )],
                        ..Post::default()
                    }],
                }])
                .unwrap(),
            ),
            ..Default::default()
        };
        return row;
    }

    let a = root_value(&facts.ports, 1);
    let b = root_value(&facts.ports, 2);
    let Lane::Returning(product) = &facts.success else {
        panic!("the provider chooses between whole returning posts");
    };
    let [component] = product.components() else {
        panic!("both alternatives edit the same named cell");
    };
    let support = component.support;
    let named_post = |source| {
        component
            .alternatives
            .iter()
            .find(|post| replacement_source(post) == Some(source))
            .expect("ordinary extraction preserves the two formal source names")
            .clone()
    };
    let first = named_post(a);
    let second = named_post(b);
    let returning = |alternatives| {
        Lane::Returning(
            Product::new(vec![Component {
                support,
                alternatives,
            }])
            .unwrap(),
        )
    };
    let source_test =
        || Guard::new([(Predicate::Equal(IdentityKind::Allocation, a, b), true)]).unwrap();
    assert_eq!(facts.error, Lane::Bottom);
    let [permission] = facts.permissions.as_slice() else {
        panic!("one direct named cell permission");
    };
    assert!(matches!(permission.target, PermissionTarget::Cell(_)));
    assert_eq!(permission.guard, Guard::default());
    assert!(permission.prefix.is_none());
    let mut redundant = permission.clone();
    redundant.guard = source_test();
    if delivery == QuotientDelivery::Equivalent {
        // Admission keeps exact bytes, not just the coverage of these clauses.
        facts.permissions.push(redundant);
        facts.permissions.sort_unstable();
    }
    facts.success = match delivery {
        QuotientDelivery::SamePreimage | QuotientDelivery::Equivalent => {
            facts.may_retain.retain(|&formal| formal == 1);
            returning(vec![first])
        }
        QuotientDelivery::Widening => returning(vec![first, second]),
        QuotientDelivery::MultiDescriptor => {
            let mut multi = first.clone();
            let (CellPost::Replace(values), CellPost::Replace(other)) =
                (&mut multi.cells[0].1, &second.cells[0].1)
            else {
                unreachable!("both source posts are strong replacements");
            };
            values.extend(other.iter().cloned());
            values.sort_unstable();
            returning(vec![first, multi])
        }
        QuotientDelivery::GuardedOutcome => {
            let Lane::Returning(guarded) = returning(vec![second]) else {
                unreachable!("one complete guarded alternative");
            };
            returning(vec![first]).union(&Lane::guarded(source_test(), guarded))
        }
        QuotientDelivery::Bottom
        | QuotientDelivery::NestedHolders
        | QuotientDelivery::ReturnedLoan
        | QuotientDelivery::SparseError => {
            unreachable!()
        }
    };
    row
}

#[derive(Debug, PartialEq, Eq)]
struct QuotientDeliveryStep {
    installed: [PublicCallSummary; 3],
    transition: PublicCallSummaryTransition,
    notifications: [Vec<FunctionId>; 2],
    visits: [[usize; 2]; 2],
    caller_rows: [FxHashMap<FunctionId, PublicCallSummary>; 2],
    sparse_error: Option<String>,
}

struct QuotientDeliveryRun {
    steps: Vec<QuotientDeliveryStep>,
    reports: [BorrowCheckReport; 2],
    validations: Vec<Option<[Validation; 2]>>,
}

fn install_quotient_dispatch(
    hir: &mut HirModule,
    writer: FunctionId,
    relay: FunctionId,
    target: &CallTarget,
) {
    let entry = hir.functions.iter().find(|f| f.id == relay).unwrap().entry;
    let block = hir
        .blocks
        .iter_mut()
        .find(|block| block.id == entry)
        .unwrap();
    let dispatch = block
        .statements
        .iter_mut()
        .find_map(|statement| match &mut statement.kind {
            HirStatementKind::Call { target, .. } if *target == CallTarget::Local(writer) => {
                Some(target)
            }
            _ => None,
        });
    *dispatch.expect("the relay dispatches once to the fixture provider") = target.clone();
}

fn run_quotient_delivery(
    fixture: &PreparedHirFixture,
    deliveries: &[QuotientDelivery],
    cold: bool,
    force_full: bool,
) -> QuotientDeliveryRun {
    let writer = fixture_function(fixture, "put");
    let relay = fixture_function(fixture, "relay");
    let probe = fixture_function(fixture, "probe");
    let identity = generated_identity("quotient_put");
    let mirror = generated_identity("quotient_relay");
    let target = CallTarget::Generated(Box::new(identity.clone()));
    let mut base = fixture.hir.hir_module.clone();
    let mut provider = test_module();
    provider.executable.hir = base.clone();
    provider.executable.hir.functions.retain(|f| f.id == writer);
    provider.executable.hir.start_function = None;
    provider
        .executable
        .hir
        .function_ids_by_generated
        .insert(identity.clone(), writer);
    provider.executable.type_environment = fixture.hir.type_environment.clone();
    provider.link_facts.external_package_registry = Arc::clone(&fixture.packages);
    provider.link_facts.functions =
        collect_module_function_link_facts(&provider.executable.hir).unwrap();
    provider.executable.borrow_analysis = cold_fixture_metadata(fixture, &provider.executable.hir);
    let natural = provider
        .executable
        .borrow_analysis
        .analysis
        .public_call_summaries[&writer]
        .clone();
    let contract = provider.executable.hir.functions[0].return_contract.clone();
    let initial = seed_call_summaries(&provider.executable.hir, &fixture.paths, &fixture.strings)
        .unwrap()
        .analysis
        .public_call_summaries
        .remove(&writer)
        .unwrap();

    base.functions.retain(|f| f.id != writer);
    install_quotient_dispatch(&mut base, writer, relay, &target);
    base.call_result_contracts.insert(target, contract);
    base.generated_call_summaries
        .insert(identity.clone(), initial.clone());
    let base_links = collect_module_function_link_facts(&base).unwrap();
    let mut report = seed_call_summaries(&base, &fixture.paths, &fixture.strings).unwrap();
    if !cold {
        solve_fixture_metadata(fixture, &base, &mut report);
        assert!(pending(&report).is_empty());
    }
    let mirror_initial = report.analysis.public_call_summaries[&relay].clone();
    let mut receiver = test_module();
    receiver.executable.hir = base.clone();
    receiver
        .executable
        .hir
        .function_ids_by_generated
        .insert(mirror.clone(), relay);
    receiver.executable.type_environment = fixture.hir.type_environment.clone();
    receiver.executable.borrow_analysis = report.clone();
    receiver.link_facts.external_package_registry = Arc::clone(&fixture.packages);
    receiver.link_facts.functions = base_links.clone();

    let published = PublishedBoundary::empty();
    let mut transaction = GeneratedFunctionTransaction::new(published.view());
    for (name, id, row, module) in [
        ("quotient_put", &identity, initial, provider),
        ("quotient_relay", &mirror, mirror_initial, receiver),
    ] {
        let request = transaction.register_requests([GeneratedRequestFacts {
            identity: id.clone(),
            display_name: name.to_owned(),
            call_span: None,
        }])[0];
        assert_eq!(
            transaction.enter(request),
            GeneratedRequestEntry::Materialise
        );
        transaction.complete(
            request,
            row,
            GeneratedFunctionSidecar::new(id.clone(), module),
            DiagnosticBag::new(),
        );
    }
    let model = ConvergenceModel::from_link_facts(&base_links, transaction.completed_link_facts());
    let graph = AllocationGraph::new(&base, &base_links, &transaction, &model);
    let owner = |id| {
        model
            .node_id(&ConvergenceNode::Generated(Box::new(id)))
            .unwrap()
    };
    let source = AllocationFunction(owner(identity.clone()), writer);
    let mirror_source = AllocationFunction(owner(mirror.clone()), relay);
    assert_eq!(graph.inputs(source).count(), 2);
    assert!(graph.inputs(source).all(|input| input.callers == [relay]));
    let visits = |report: &BorrowCheckReport| {
        [relay, probe].map(|function| report.metadata.visit_count(function))
    };

    let mut steps: Vec<QuotientDeliveryStep> = Vec::new();
    let mut validations = Vec::new();
    for &delivery in deliveries {
        let previous = transaction.summary(&identity).unwrap();
        let candidate = if delivery == QuotientDelivery::Bottom {
            // Containment fixes the port and support domain even for an
            // empty transfer. Start in the eventual delivery's domain.
            let mut row = quotient_provider_row(&natural, *deliveries.last().unwrap());
            let FunctionReturnAliasSummary::Known(facts) = &mut row.return_alias else {
                unreachable!("a provider delivery has a solved row");
            };
            **facts = TypedCallAllocationFacts {
                ports: std::mem::take(&mut facts.ports),
                support_count: facts.support_count,
                ..Default::default()
            };
            row
        } else {
            quotient_provider_row(&natural, delivery)
        };
        let transition = validate_public_call_summary_transition(previous, &candidate).unwrap();
        assert_eq!(
            transition,
            PublicCallSummaryTransition::Widened,
            "{delivery:?}"
        );
        if let Some(previous) = previous.return_alias.facts() {
            let candidate = candidate.return_alias.facts().unwrap();
            assert!(candidate.contains_transfer(previous));
            assert_eq!(
                previous.contains_transfer(candidate),
                delivery == QuotientDelivery::Equivalent,
                "{delivery:?}"
            );
        }
        transaction
            .sidecar_mut(&identity)
            .module
            .executable
            .borrow_analysis
            .analysis
            .public_call_summaries
            .insert(writer, candidate.clone());
        publish_allocation_row(
            &mut base,
            &mut report,
            &mut transaction,
            &model,
            &graph,
            source,
        )
        .expect("the generated root and both caller copies must admit the row");

        let receiver = &transaction.sidecar(&mirror).module.executable;
        let installed = [
            transaction.summary(&identity).unwrap().clone(),
            base.generated_call_summaries[&identity].clone(),
            receiver.hir.generated_call_summaries[&identity].clone(),
        ];
        assert!(installed.iter().all(|row| *row == candidate));
        let notifications = [pending(&report), pending(&receiver.borrow_analysis)];
        if !cold {
            let notified = if delivery == QuotientDelivery::Bottom {
                Vec::new()
            } else {
                vec![relay]
            };
            assert_eq!(notifications, [notified.clone(), notified]);
        }
        let before = [visits(&report), visits(&receiver.borrow_analysis)];

        let (result, observations) = snapshot_quotient_for_test(force_full, || {
            if !cold {
                return drive_fixture_final_allocations(
                    fixture,
                    &mut base,
                    &mut transaction,
                    &mut report,
                    &model,
                    &graph,
                );
            }
            let fresh = |hir| {
                summarize_call_allocations_with_projection(
                    hir,
                    &fixture.hir.type_environment,
                    &fixture.packages,
                    &fixture.paths,
                    &fixture.strings,
                    &fixture.type_projection(),
                )
                .map_err(|error| {
                    PreparedFailure::from(error.into_draft_or_infrastructure().unwrap_err())
                })
            };
            report = fresh(&base)?;
            let receiver = &mut transaction.sidecar_mut(&mirror).module.executable;
            receiver.borrow_analysis = fresh(&receiver.hir)?;
            publish_allocation_row(
                &mut base,
                &mut report,
                &mut transaction,
                &model,
                &graph,
                mirror_source,
            )?;
            Ok(())
        });
        if !force_full {
            let relay_eligible = observations.contains(&(relay, true));
            assert_eq!(
                relay_eligible,
                matches!(
                    delivery,
                    QuotientDelivery::SamePreimage
                        | QuotientDelivery::Widening
                        | QuotientDelivery::NestedHolders
                ),
                "{delivery:?}: {observations:?}"
            );
            if matches!(
                delivery,
                QuotientDelivery::Equivalent
                    | QuotientDelivery::MultiDescriptor
                    | QuotientDelivery::GuardedOutcome
            ) {
                assert!(
                    observations.contains(&(relay, false)),
                    "{delivery:?}: {observations:?}"
                );
            }
        }
        let sparse_error = match result {
            Ok(()) => {
                assert_ne!(delivery, QuotientDelivery::SparseError);
                None
            }
            Err(PreparedFailure::Infrastructure(errors)) => {
                assert_eq!(delivery, QuotientDelivery::SparseError);
                let failure = format!("{errors:?}");
                assert!(
                    failure.contains("a projected binding has only owned slots"),
                    "{failure}"
                );
                Some(failure)
            }
            Err(error) => panic!("unexpected generated extraction diagnostic: {error:?}"),
        };
        let receiver = &transaction.sidecar(&mirror).module.executable;
        let after = [visits(&report), visits(&receiver.borrow_analysis)];
        let visits = std::array::from_fn(|owner| {
            std::array::from_fn(|caller| after[owner][caller] - before[owner][caller])
        });
        let caller_rows = [
            report.analysis.public_call_summaries.clone(),
            receiver
                .borrow_analysis
                .analysis
                .public_call_summaries
                .clone(),
        ];
        if sparse_error.is_none() {
            assert_eq!(caller_rows[0], caller_rows[1]);
            assert_eq!(transaction.summary(&mirror), Some(&caller_rows[1][&relay]));
            assert!(pending(&report).is_empty());
            assert!(pending(&receiver.borrow_analysis).is_empty());
            if !cold && delivery != QuotientDelivery::Bottom {
                assert!(visits.iter().all(|owner| owner[0] > 0), "{delivery:?}");
            }
        }
        if let Some(previous) = steps.last() {
            match delivery {
                QuotientDelivery::Equivalent => assert_eq!(previous.caller_rows, caller_rows),
                QuotientDelivery::Widening => {
                    assert_ne!(previous.caller_rows[0][&relay], caller_rows[0][&relay]);
                    assert!(visits.iter().all(|owner| owner[1] > 0));
                }
                _ => {}
            }
        }
        validations.push(sparse_error.is_none().then(|| {
            let results = [
                validate(fixture, &base, &report),
                validate(fixture, &receiver.hir, &receiver.borrow_analysis),
            ];
            compare_validation(&results[0], &results[1]);
            results
        }));
        steps.push(QuotientDeliveryStep {
            installed,
            transition,
            notifications,
            visits,
            caller_rows,
            sparse_error,
        });
    }
    let receiver = &transaction.sidecar(&mirror).module.executable;
    QuotientDeliveryRun {
        steps,
        reports: [report, receiver.borrow_analysis.clone()],
        validations,
    }
}

fn compare_quotient_final(left: &QuotientDeliveryRun, right: &QuotientDeliveryRun) {
    let left_final = left.steps.last().unwrap();
    let right_final = right.steps.last().unwrap();
    assert_eq!(left_final.installed, right_final.installed);
    assert_eq!(left_final.sparse_error, right_final.sparse_error);
    let left_validation = left.validations.last().unwrap();
    let right_validation = right.validations.last().unwrap();
    if left_validation.is_some() {
        compare_reports(&left.reports, &right.reports);
    }
    compare_delivery_validation(left_validation.as_ref(), right_validation.as_ref());
}

fn compare_delivery_validation(left: Option<&[Validation; 2]>, right: Option<&[Validation; 2]>) {
    match (left, right) {
        (Some(left), Some(right)) => {
            for (left, right) in left.iter().zip(right) {
                compare_validation(left, right);
            }
        }
        (None, None) => {}
        _ => panic!("only one schedule finished sparse extraction"),
    }
}

fn compare_quotient_delivery(
    fixture: &PreparedHirFixture,
    deliveries: &[QuotientDelivery],
    cold: bool,
) -> QuotientDeliveryRun {
    let production = run_quotient_delivery(fixture, deliveries, cold, false);
    let full = run_quotient_delivery(fixture, deliveries, cold, true);
    assert_eq!(production.steps, full.steps, "{deliveries:?}, cold={cold}");
    for (left, right) in production.validations.iter().zip(&full.validations) {
        compare_delivery_validation(left.as_ref(), right.as_ref());
    }
    compare_quotient_final(&production, &full);
    production
}

fn assert_named_preimage_replacement(fixture: &PreparedHirFixture, step: &QuotientDeliveryStep) {
    let relay = fixture_function(fixture, "relay");
    let facts = step.caller_rows[0][&relay].return_alias.facts().unwrap();
    let holder = root_value(&facts.ports, 0);
    let source = root_value(&facts.ports, 1);
    let preimage = PortId(
        facts
            .ports
            .binary_search(&EntryPort::Value {
                parameter: 0,
                path: Box::new([CallField::Field(0)]),
            })
            .unwrap() as u32,
    );
    let wrapper = PortId(facts.ports.binary_search(&EntryPort::Wrapper(0)).unwrap() as u32);
    for equal in [false, true] {
        let product = facts
            .success
            .for_presentation(|test| {
                test == Predicate::Role(wrapper, Role::Slot)
                    || equal && test == Predicate::Equal(IdentityKind::Allocation, preimage, source)
            })
            .expect("the named replacement returns whether or not it aliases the preimage");
        assert!(
            product
                .components()
                .iter()
                .flat_map(|component| &component.alternatives)
                .any(|post| replacement_source(post) == Some(source)
                    && post.cells[0].0
                        == CellPort::Edge(ObjectRef::Entry(holder), CallField::Field(0))),
            "{equal}: {product:?}"
        );
    }
}

fn assert_quotient_diagnostic(run: &QuotientDeliveryRun, source: &str, operation: &str, len: u32) {
    for validation in run.validations.last().unwrap().as_ref().unwrap() {
        let (code, span, _) = validation
            .as_ref()
            .expect_err("retained shared source is live");
        let start = source.find(operation).unwrap() as u32 + 1;
        let range = span.unwrap().local().inline_range().unwrap();
        assert_eq!(*code, "MOTH-BORROW-0007");
        assert_eq!(range.start()..range.end(), start..start + len);
    }
}

#[test]
fn snapshot_quotient_generated_delivery() {
    use QuotientDelivery::{Equivalent, GuardedOutcome, MultiDescriptor, SamePreimage, Widening};
    let fixture = PreparedHirFixture::new(QUOTIENT_SOURCE);
    let eligible = compare_quotient_delivery(&fixture, &[SamePreimage], false);
    assert_named_preimage_replacement(&fixture, &eligible.steps[0]);
    for validation in eligible.validations[0].as_ref().unwrap() {
        validation
            .as_ref()
            .expect("the unrelated source can still be mutated");
    }
    let staged = compare_quotient_delivery(&fixture, &[SamePreimage, Equivalent, Widening], false);
    assert_quotient_diagnostic(&staged, QUOTIENT_SOURCE, "~b.push(9)", 1);
    let equivalent = compare_quotient_delivery(&fixture, &[SamePreimage, Equivalent], false);
    for cold in [false, true] {
        let batched = compare_quotient_delivery(&fixture, &[Widening], cold);
        compare_quotient_final(&staged, &batched);
        let same_preimage = compare_quotient_delivery(&fixture, &[SamePreimage], cold);
        compare_quotient_final(&eligible, &same_preimage);
        let equivalent_once = compare_quotient_delivery(&fixture, &[Equivalent], cold);
        compare_quotient_final(&equivalent, &equivalent_once);
    }
    for delivery in [MultiDescriptor, GuardedOutcome] {
        let staged = compare_quotient_delivery(&fixture, &[SamePreimage, delivery], false);
        for cold in [false, true] {
            let batched = compare_quotient_delivery(&fixture, &[delivery], cold);
            compare_quotient_final(&staged, &batched);
        }
    }
}

#[test]
fn snapshot_quotient_generated_rejects_short_nonempty_candidate() {
    use QuotientDelivery::{Equivalent, SamePreimage};
    let fixture = PreparedHirFixture::new(SHORT_QUOTIENT_SOURCE);
    let staged = compare_quotient_delivery(&fixture, &[SamePreimage, Equivalent], false);
    // The same five operands and nonempty posts were eligible one delivery ago.
    // Only the redundant guard changes; it is not an empty/absent-provider exit.
    for cold in [false, true] {
        let batched = compare_quotient_delivery(&fixture, &[Equivalent], cold);
        compare_quotient_final(&staged, &batched);
    }
}

#[test]
fn snapshot_quotient_generated_nested_holder_conditions() {
    use QuotientDelivery::{Bottom, NestedHolders};
    let fixture = PreparedHirFixture::new(NESTED_QUOTIENT_SOURCE);
    let staged = compare_quotient_delivery(&fixture, &[Bottom, NestedHolders], false);
    for cold in [false, true] {
        let terminal = compare_quotient_delivery(&fixture, &[NestedHolders], cold);
        compare_quotient_final(&staged, &terminal);
    }
}

#[test]
fn snapshot_quotient_generated_sparse_error_and_returned_loan() {
    for (source, delivery) in [
        (QUOTIENT_SOURCE, QuotientDelivery::SparseError),
        (RETURNED_LOAN_SOURCE, QuotientDelivery::ReturnedLoan),
    ] {
        let fixture = PreparedHirFixture::new(source);
        let staged =
            compare_quotient_delivery(&fixture, &[QuotientDelivery::Bottom, delivery], false);
        let warm = compare_quotient_delivery(&fixture, &[delivery], false);
        let cold = compare_quotient_delivery(&fixture, &[delivery], true);
        compare_quotient_final(&warm, &cold);
        compare_quotient_final(&staged, &warm);
        if delivery == QuotientDelivery::ReturnedLoan {
            assert_quotient_diagnostic(&warm, source, "~vv.push(1)", 2);
        }
    }
}
