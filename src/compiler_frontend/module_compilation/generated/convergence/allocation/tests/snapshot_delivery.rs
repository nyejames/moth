use super::super::super::{
    direct_convergence_summaries, install_convergence_summaries_with_ordered,
};
use super::super::{
    AllocationLayouts, CommittedInputLayouts, commit_staged_allocation, reset_final_call_metadata,
};
use super::{
    AllocationFunction, AllocationGraph, BorrowCheckReport, ConvergenceModel, ConvergenceNode,
    ConvergenceNodeId, DiagnosticBag, FunctionId, FunctionReturnAliasSummary,
    GeneratedFunctionTransaction, GeneratedRequestEntry, GeneratedRequestFacts, HirModule,
    HirStatementKind, PreparedHirFixture, PublicCallSummaryTransition, PublishedBoundary,
    cold_fixture_metadata, collect_module_function_link_facts, drive_fixture_final_allocations,
    fixture_function, generated_identity, publish_allocation_row, seed_call_summaries,
    solve_fixture_metadata, stabilize_call_metadata, test_module, test_sidecar,
    validate_public_call_summary_transition,
};
use crate::compiler_frontend::analysis::borrow_checker::{
    check_borrows_attributed, final_hir_void_helper, snapshot_quotient_for_test,
    summarize_call_allocations_with_projection, with_snapshot_terms_for_test,
};
use crate::compiler_frontend::compiler_errors::InfrastructureErrors;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::{
    InvalidMutableAccessView, ReadOnlyAccess,
};
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::DurableLabelMessage;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::compiler_messages::{
    DiagnosticPlace, InvalidMutableAccessReason, PreparedFailure,
};
use crate::compiler_frontend::datatypes::FunctionReturnContract;
use crate::compiler_frontend::datatypes::ids::{FunctionTypeKey, TypeId};
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::private_failure_lane::PrivateFailureLaneReceipt;
use crate::compiler_frontend::module_compilation::GeneratedFunctionSidecar;
use crate::compiler_frontend::public_call_summary::typed::{
    BindingPost, CellPort, CellPost, EntryPort, ObjectRef, PathAccess, Permission,
    PermissionRequirement, PermissionTarget, PortId, Post, RetainedRoute, SupportId,
    TypedCallAllocationFacts, ValueSource,
    guard::{Guard, IdentityKind, Predicate, Role},
    lane::{
        Component, Lane, OrderedDescriptor, OrderedFactor, OrderedProvider, OrderedStream, Product,
        with_reference_snapshot_fold,
    },
};
use crate::compiler_frontend::public_call_summary::{
    CallField, PublicCallSummary, allocation_outcomes,
    validate_call_allocation_transition_with_ordered,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::tests::hir_fixture_support::ImportedCallFixture;
use rustc_hash::{FxHashMap, FxHashSet};
use std::convert::Infallible;
use std::sync::Arc;

#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
use crate::compiler_frontend::instrumentation::{
    FrontendCounter, capture_counters_for_test, frontend_counter_test_values, lock_counter_test,
    reset_frontend_counters,
};

const SOURCE: &str = r#"
Holder = (tag I32)
Other = (tag I32)
Pair = (left Holder, right Holder)
choose {a Holder, b Holder, c Holder, d Holder  -> Holder:
    if a.tag is 0 {
        return d
    }
    return a
}
writer {a Holder, b Holder, c Holder, d Holder  -> Holder:
    return choose(a, b, c, d)
}
relay {a Holder, b Holder, c Holder, d Holder, spare Other  -> Holder, Other:
    value = writer(a, b, c, d)
    return value, spare
}
projected {a Holder, b Holder, c Holder, d Holder, spare Other  -> Holder:
    value, unused = relay(a, b, c, d, spare)
    return value
}
scheduled {a Holder, b Holder, c Holder, d Holder  -> I32:
    unused = writer(a, b, c, d)
    return 5
}
update_and_read {target ~I32, observed I32 :
    ~target = copy observed
}
rejected {pair ~Pair, b Holder, c Holder  -> I32:
    spare ~= 15
    value = writer(pair.left, b, c, pair.right)
    update_and_read(~pair.left.tag, value.tag)
    ~pair.right.tag = 17
    return value.tag
}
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
}

type Validation = Result<BorrowCheckReport, ValidationDiagnostic>;

#[derive(Debug, PartialEq, Eq)]
struct ValidationDiagnostic {
    code: &'static str,
    span: Option<SourceSpan>,
    reason: InvalidMutableAccessReason,
    place: DiagnosticPlace,
    related_place: Option<DiagnosticPlace>,
    read_only_access: Option<ReadOnlyAccess>,
    conflicting_access: Option<SourceSpan>,
}

struct DeliveryRun {
    steps: Vec<DeliveryStep>,
    reports: [BorrowCheckReport; 3],
    validation: [Validation; 2],
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    caller_controls: [CallerWork; 2],
}

fn pending(report: &BorrowCheckReport) -> Vec<FunctionId> {
    let mut ids: Vec<_> = report.metadata.pending().iter().copied().collect();
    ids.sort_unstable_by_key(|id| id.0);
    ids
}

#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
struct CallerWork {
    projection: usize,
    uniform: usize,
    matched: usize,
    presentations: usize,
    products: usize,
    posts: usize,
}

#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
impl CallerWork {
    fn read() -> Self {
        let [projection, uniform, matched, presentations, products, posts] =
            frontend_counter_test_values(&[
                FrontendCounter::BorrowSnapshotProjectedCalls,
                FrontendCounter::BorrowSnapshotScheduleUniform,
                FrontendCounter::BorrowSnapshotScheduleMatched,
                FrontendCounter::BorrowEntryGuardPresentations,
                FrontendCounter::BorrowMatcherProductVisits,
                FrontendCounter::BorrowCapturePostVisits,
            ])
            .try_into()
            .unwrap();
        Self {
            projection,
            uniform,
            matched,
            presentations,
            products,
            posts,
        }
    }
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
        let (code, span) = (draft.code(), draft.primary_span());
        let bag = compact_bag_for_test(
            DiagnosticBag::from(draft),
            Some(&fixture.hir.type_environment),
        );
        let diagnostic = bag.first().unwrap();
        let facts = diagnostic
            .family_view::<InvalidMutableAccessView>()
            .expect("delivery fixtures reject invalid mutable access");
        let mut labels = diagnostic.durable_labels();
        let conflicting_access = labels
            .next()
            .map(|label| match (label.message, label.site) {
                (DurableLabelMessage::ConflictingAccess, SiteRef::Local(span)) => span,
                _ => panic!("expected a local conflicting-access label, got {label:?}"),
            });
        assert!(labels.next().is_none());
        ValidationDiagnostic {
            code,
            span,
            reason: facts.reason,
            place: facts.place.diagnostic_place(),
            related_place: facts.related_place.map(|place| place.diagnostic_place()),
            read_only_access: facts.read_only_access,
            conflicting_access,
        }
    })
}

fn caller_control(
    fixture: &PreparedHirFixture,
    hir: &HirModule,
    report: &BorrowCheckReport,
    function: FunctionId,
) {
    let mut replay = report.clone();
    replay.metadata.refresh_inputs([function]);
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
        let provider = &mut transaction.sidecar_mut(&identity).module.executable;
        witness.extract(writer, stage, schedule == Schedule::Uniform, || {
            if schedule == Schedule::Cold {
                provider.borrow_analysis = cold_fixture_metadata(fixture, &provider.hir);
            } else {
                provider.borrow_analysis.metadata.refresh_inputs([writer]);
                solve_fixture_metadata(fixture, &provider.hir, &mut provider.borrow_analysis);
            }
        });
        let row = provider.borrow_analysis.analysis.public_call_summaries[&writer].clone();
        let widened = validate_public_call_summary_transition(&before, &row).unwrap();
        assert_eq!(widened, PublicCallSummaryTransition::Widened);
        publish_allocation_row(
            &mut base,
            &mut base_report,
            &mut transaction,
            &model,
            &graph,
            &AllocationLayouts::fixture(fixture),
            source,
        )
        .expect("ordinary generated publication admits the extracted witness");
        assert_eq!(transaction.summary(&identity), Some(&row));
        let installed = &transaction.sidecar(&mirror).module.executable;
        assert_eq!(base.generated_call_summaries[&identity], row);
        assert_eq!(installed.hir.generated_call_summaries[&identity], row);
        let notifications = [pending(&base_report), pending(&installed.borrow_analysis)];
        if schedule != Schedule::Cold {
            assert_eq!(notifications, [direct.clone(), direct.clone()]);
        }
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
                &AllocationLayouts::fixture(fixture),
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
        publish_allocation_row(
            &mut base,
            &mut base_report,
            &mut transaction,
            &model,
            &graph,
            &AllocationLayouts::fixture(fixture),
            source,
        )
        .expect("identical retained redelivery must be admitted without notification");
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
        steps.push(DeliveryStep {
            provider_row: row,
            caller_rows,
            transitions: [widened, unchanged],
            notifications,
            visits,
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
    let check_caller = |function| caller_control(fixture, &base, &base_report, function);
    #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
    let caller_controls = [projected, scheduled].map(|function| {
        reset_frontend_counters();
        check_caller(function);
        CallerWork::read()
    });
    #[cfg(not(all(feature = "benchmark_counters", feature = "timers")))]
    [projected, scheduled].into_iter().for_each(check_caller);
    let receiver = &transaction.sidecar(&mirror).module.executable;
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
            assert!(accepted.analysis.value_facts().next().is_some());
        }
    }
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
        #[cfg(all(feature = "benchmark_counters", feature = "timers"))]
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
        let [projected, matched] = &batched.caller_controls;
        let uniform = &uniform.caller_controls[1];
        assert!(projected.projection > 0);
        assert!(matched.matched > 0);
        assert!(matched.products > 0);
        assert_eq!(matched.posts, 0);
        assert!(uniform.uniform > 0);
        assert_eq!(uniform.matched, 0);
        assert_eq!(uniform.products, 0);
        assert!(uniform.presentations < matched.presentations);
    }
    #[cfg(not(all(feature = "benchmark_counters", feature = "timers")))]
    let _ = uniform;
}

#[test]
fn snapshot_witness_generated_diagnostics() {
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
                let diagnostic = result.as_ref().expect_err("presentation conflicts");
                let start = source.find(operation).unwrap() as u32;
                let range = diagnostic.span.unwrap().local().inline_range().unwrap();
                assert_eq!(diagnostic.code, "MOTH-BORROW-0007");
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
Holder = (items [I32])
put {h ~Holder, a [I32], b [I32], c [I32], d [I32], choose_a Bool, tag I32 :
    if choose_a {
        ~h.items = a
    else:
        ~h.items = b
    }
}
relay {h ~Holder, a [I32], b [I32], c [I32], d [I32], choose_a Bool :
    put(~h, a, b, c, d, choose_a, 0)
}
probe {  -> I32:
    a = [1]
    b ~= [2]
    c = [3]
    d = [4]
    h ~= Holder(a)
    relay(~h, a, b, c, d, true)
    ~b.push(9)
    return h.items.length()
}
"#;

const SHORT_QUOTIENT_SOURCE: &str = r#"
Holder = (items [I32])
put {h ~Holder, a [I32], b [I32], choose_a Bool, tag I32 :
    if choose_a {
        ~h.items = a
    else:
        ~h.items = b
    }
}
relay {h ~Holder, a [I32], b [I32], choose_a Bool :
    put(~h, a, b, choose_a, 0)
}
probe {  -> I32:
    a = [1]
    b = [2]
    h ~= Holder(a)
    relay(~h, a, b, true)
    return h.items.length()
}
"#;

const NESTED_QUOTIENT_SOURCE: &str = r#"
Holder = (items [I32])
put {h ~Holder, k ~Holder, a [I32], b [I32], c [I32], d [I32], first Bool :
    if first {
        ~h.items = a
        ~k.items = c
    else:
        ~h.items = b
        ~k.items = a
    }
}
relay {h ~Holder, k ~Holder, a [I32], b [I32], c [I32], d [I32], first Bool :
    put(~h, ~k, a, b, c, d, first)
}
probe {  -> I32:
    a = [1]
    b = [2]
    c = [3]
    d ~= [4]
    h ~= Holder(a)
    k ~= Holder(b)
    relay(~h, ~k, a, b, c, d, true)
    ~d.push(9)
    return k.items.length()
}
"#;

const RETURNED_LOAN_SOURCE: &str = r#"
Leaf = (items [I32])
Pair = (left Leaf, right Leaf)
put {p ~Pair, v [I32], tag I32  -> [I32]:
    ~p.left.items = v
    return p.right.items
}
relay {p ~Pair, v [I32]  -> [I32]:
    return put(~p, v, 1)
}
probe {  -> I32:
    x ~= Leaf([1])
    pr ~= Pair(x, x)
    vv ~= [5]
    r = relay(~pr, vv)
    ~vv.push(1)
    return r.length()
}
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
        // Every arrangement of holders needs the same access here. Ask once per arrangement, as
        // a function whose access differs between them must.
        let mut test = None;
        facts
            .success
            .visit_guard_predicates(|predicate| test = test.or(Some(predicate)));
        let test = test.expect("a decision tests something");
        facts.permissions = facts
            .permissions
            .iter()
            .flat_map(|requirement| {
                assert!(requirement.guard.literals().is_empty());
                [false, true].map(|truth| PermissionRequirement {
                    guard: Guard::new([(test, truth)]).unwrap(),
                    ..requirement.clone()
                })
            })
            .collect();
        facts.permissions.sort_unstable();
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
    sparse_error: Option<Box<InfrastructureErrors>>,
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
            &AllocationLayouts::fixture(fixture),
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
                &AllocationLayouts::fixture(fixture),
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
                let expected = crate::compiler_frontend::public_call_summary::allocation_error(
                    "a projected binding has only owned slots",
                );
                assert!(errors.iter().any(|cause| cause == &expected), "{errors:?}");
                Some(errors)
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
        let diagnostic = validation
            .as_ref()
            .expect_err("retained shared source is live");
        let start = source.find(operation).unwrap() as u32 + 1;
        let range = diagnostic.span.unwrap().local().inline_range().unwrap();
        assert_eq!(diagnostic.code, "MOTH-BORROW-0007");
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

const ORDERED_SOURCE: &str = r#"
Leaf = (n I32)
Pair = (left Leaf, right Leaf)
writer {pair ~Pair  -> I32:
    ~pair.right.n = 17
    ~pair.left.n = 23
    return 1
}
projected {pair ~Pair  -> I32:
    return writer(~pair)
}
scheduled {pair ~Pair  -> I32:
    unused = writer(~pair)
    return 5
}
"#;

fn fixture_function_abi(fixture: &mut PreparedHirFixture, id: FunctionId) -> TypeId {
    let hir = &fixture.hir.hir_module;
    let function = hir
        .functions
        .iter()
        .find(|function| function.id == id)
        .unwrap();
    let entry = hir.block(function.entry).unwrap();
    let parameters = function
        .params
        .iter()
        .map(|parameter| {
            entry
                .locals
                .iter()
                .find(|local| local.id == *parameter)
                .unwrap()
                .ty
        })
        .collect();
    let return_contract =
        FunctionReturnContract::returns(function.return_contract.ordinary().unwrap().clone());
    fixture
        .hir
        .type_environment
        .intern_function(FunctionTypeKey {
            parameters,
            return_contract,
        })
}

const ORDERED_FORWARDING_SOURCE: &str = r#"
Leaf = (n I32)
Pair = (left Leaf, right Leaf)
Tag = (n I32)
gate {tag Tag :
    return
}
writer {pair ~Pair, tag Tag :
    gate(tag)
    ~pair.right.n = 17
    ~pair.left.n = 23
}
forward {tag Tag, pair ~Pair :
    writer(~pair, tag)
}
local_forward {tag Tag, pair ~Pair :
    forward(tag, ~pair)
}
outer {tag Tag, pair ~Pair :
    forward(tag, ~pair)
}
observe {tag Tag, pair ~Pair  -> I32:
    outer(tag, ~pair)
    return pair.left.n
}
one ~= Leaf(0)
same ~= Pair(one, one)
apart ~= Pair(Leaf(0), Leaf(0))
first = observe(Tag(0), ~same)
second = observe(Tag(0), ~apart)
$runtime
[:[first + second]]
"#;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ForwardingDelivery {
    Snapshot,
    AuthorityFirst,
    IndexFirst,
}

fn run_ordered_forwarding_delivery(
    fixture: &mut PreparedHirFixture,
    delivery: ForwardingDelivery,
) -> [BorrowCheckReport; 3] {
    use crate::compiler_frontend::semantic_identity::{
        GeneratedFunctionIdentity, ModulePrivateExecutableCategory, ModulePrivateExecutableIdentity,
    };

    let prove_gate = delivery != ForwardingDelivery::Snapshot;
    let [gate, writer, forward, local_forward, outer, observe] = [
        "gate",
        "writer",
        "forward",
        "local_forward",
        "outer",
        "observe",
    ]
    .map(|name| fixture_function(fixture, name));
    let abis = [writer, forward, outer].map(|id| (id, fixture_function_abi(fixture, id)));
    let start = fixture.hir.start_function.unwrap();
    let select = |functions: &[FunctionId]| {
        let mut hir = fixture.hir.hir_module.clone();
        hir.functions
            .retain(|function| functions.contains(&function.id));
        hir.start_function = functions.contains(&start).then_some(start);
        hir
    };
    let function = |id| {
        fixture
            .hir
            .functions
            .iter()
            .find(|function| function.id == id)
            .unwrap()
    };
    let retarget = |hir: &mut HirModule, caller, callee, target: &CallTarget| {
        let entry = function(caller).entry;
        let block = hir
            .blocks
            .iter_mut()
            .find(|block| block.id == entry)
            .unwrap();
        let called = block
            .statements
            .iter_mut()
            .find_map(|statement| match &mut statement.kind {
                HirStatementKind::Call { target, .. } if *target == CallTarget::Local(callee) => {
                    Some(target)
                }
                _ => None,
            })
            .expect("authored call");
        *called = target.clone();
        hir.call_result_contracts
            .insert(target.clone(), function(callee).return_contract.clone());
        if let Some((_, abi)) = abis.iter().find(|(id, _)| *id == callee) {
            hir.ordered_formal_abis.insert(target.clone(), *abi);
        }
    };
    let seed =
        |hir: &HirModule| seed_call_summaries(hir, &fixture.paths, &fixture.strings).unwrap();
    let [gate_key, writer_key, outer_key] =
        ["forward_gate", "forward_writer", "forward_consumer"].map(generated_identity);
    let [gate_target, writer_target, outer_target] = [&gate_key, &writer_key, &outer_key]
        .map(|key| CallTarget::Generated(Box::new(key.clone())));
    let forward_key = ModulePrivateExecutableIdentity::new(
        writer_key.declaration().module_origin().clone(),
        "@entry.moth".to_owned(),
        ModulePrivateExecutableCategory::FreeFunction,
        "forward".to_owned(),
        None,
    );
    let forward_target = CallTarget::ModulePrivate(forward_key.clone());

    let make_sidecar = |mut hir: HirModule, id, key: &GeneratedFunctionIdentity| {
        hir.function_ids_by_generated.insert(key.clone(), id);
        let mut module = test_module();
        module.link_facts.functions = collect_module_function_link_facts(&hir).unwrap();
        module.executable.borrow_analysis = seed(&hir);
        module.executable.hir = hir;
        module.executable.type_environment = fixture.hir.type_environment.clone();
        module
    };
    let mut writer_hir = select(&[writer]);
    retarget(&mut writer_hir, writer, gate, &gate_target);
    let mut base = select(&[gate, forward, local_forward, observe, start]);
    base.function_ids_by_private_origin
        .insert(forward_key.clone(), forward);
    let mut report = seed(&base);
    // The no-op helper is real in both runs; only its independent proof differs.
    let gate_hir = select(&[gate]);
    writer_hir.generated_call_summaries.insert(
        gate_key.clone(),
        cold_fixture_metadata(fixture, &gate_hir)
            .analysis
            .public_call_summaries[&gate]
            .clone(),
    );
    if prove_gate {
        assert!(final_hir_void_helper(&gate_hir, gate));
        writer_hir
            .ordered_void_helpers
            .insert(gate_key, Arc::new(()));
    }
    let provider = make_sidecar(writer_hir, writer, &writer_key);
    let mut consumer_hir = select(&[outer]);
    retarget(&mut consumer_hir, outer, forward, &forward_target);
    consumer_hir.module_private_call_summaries.insert(
        forward_key.clone(),
        report.analysis.public_call_summaries[&forward].clone(),
    );
    let consumer = make_sidecar(consumer_hir, outer, &outer_key);
    for (id, key, target, module) in [
        (writer, &writer_key, &writer_target, &provider),
        (outer, &outer_key, &outer_target, &consumer),
    ] {
        let caller = if id == writer { forward } else { observe };
        retarget(&mut base, caller, id, target);
        base.generated_call_summaries.insert(
            key.clone(),
            module
                .executable
                .borrow_analysis
                .analysis
                .public_call_summaries[&id]
                .clone(),
        );
    }
    let empty = PublishedBoundary::empty();
    let mut transaction = GeneratedFunctionTransaction::new(empty.view());
    for (id, key, module) in [
        (writer, &writer_key, provider),
        (outer, &outer_key, consumer),
    ] {
        let request = transaction.register_requests([GeneratedRequestFacts {
            identity: key.clone(),
            display_name: key.declaration().defining_name().to_owned(),
            call_span: None,
        }])[0];
        assert_eq!(
            transaction.enter(request),
            GeneratedRequestEntry::Materialise
        );
        let declaration = module
            .executable
            .borrow_analysis
            .analysis
            .public_call_summaries[&id]
            .clone();
        transaction.complete(
            request,
            declaration,
            GeneratedFunctionSidecar::new(key.clone(), module),
            DiagnosticBag::new(),
        );
    }
    let links = collect_module_function_link_facts(&base).unwrap();
    let model = ConvergenceModel::from_link_facts(&links, transaction.completed_link_facts());
    let graph = AllocationGraph::new(&base, &links, &transaction, &model);
    let writer_owner = model
        .node_id(&ConvergenceNode::Generated(Box::new(writer_key.clone())))
        .unwrap();
    let base_owner = ConvergenceNodeId(0);
    let layouts = AllocationLayouts::fixture(fixture);
    let scope = FxHashSet::from_iter([gate]);
    let solve_unrelated = |base: &HirModule, report: &mut BorrowCheckReport| {
        let changed = stabilize_call_metadata(
            base,
            &fixture.hir.type_environment,
            &fixture.packages,
            &fixture.paths,
            &fixture.strings,
            &fixture.type_projection(),
            report,
            Some(&scope),
        )
        .unwrap();
        for id in [forward, local_forward] {
            assert!(!changed.iter().any(|&(changed, _)| changed == id));
            assert_eq!(
                report.analysis.public_call_summaries[&id].return_alias,
                FunctionReturnAliasSummary::Pending,
            );
        }
        changed
    };
    if delivery == ForwardingDelivery::IndexFirst {
        assert!(!report.metadata.needs_ordered_stage(&base, &scope));
        solve_unrelated(&base, &mut report);
        assert!(report.metadata.ordered_descriptor(forward).is_none());
        assert!(report.metadata.ordered_descriptor(local_forward).is_none());
    }
    if prove_gate {
        let provider = &mut transaction.sidecar_mut(&writer_key).module.executable;
        solve_fixture_metadata(fixture, &provider.hir, &mut provider.borrow_analysis);
        publish_allocation_row(
            &mut base,
            &mut report,
            &mut transaction,
            &model,
            &graph,
            &layouts,
            AllocationFunction(writer_owner, writer),
        )
        .unwrap();
    }
    if delivery == ForwardingDelivery::AuthorityFirst {
        // An unrelated scope must stage the descriptor before the forwarder runs.
        assert!(report.metadata.ordered_descriptor(forward).is_none());
        assert!(report.metadata.needs_ordered_stage(&base, &scope));
        let mut staged = report.clone();
        let changed = solve_unrelated(&base, &mut staged);
        let frozen = staged.metadata.ordered_descriptor(forward).unwrap().clone();
        commit_staged_allocation(
            &mut base,
            &mut report,
            &mut transaction,
            &model,
            &graph,
            &layouts,
            base_owner,
            staged,
            &changed,
        )
        .unwrap();
        let consumer = &transaction.sidecar(&outer_key).module.executable;
        assert_eq!(
            consumer.hir.module_private_call_summaries[&forward_key].return_alias,
            FunctionReturnAliasSummary::Pending,
        );
        assert!(Arc::ptr_eq(
            &consumer.hir.ordered_call_descriptors[&forward_target],
            &frozen
        ));
    }

    drive_fixture_final_allocations(
        fixture,
        &mut base,
        &mut transaction,
        &mut report,
        &model,
        &graph,
    )
    .expect("writer, base forwarder and consumer converge across their real stable inputs");
    let provider = &transaction.sidecar(&writer_key).module.executable;
    let consumer = &transaction.sidecar(&outer_key).module.executable;
    for (hir, report, function, target, parameter) in [
        (&base, &provider.borrow_analysis, writer, &writer_target, 0),
        (&consumer.hir, &report, forward, &forward_target, 1),
        (&base, &consumer.borrow_analysis, outer, &outer_target, 1),
    ] {
        let summary = &report.analysis.public_call_summaries[&function];
        assert_eq!(
            super::super::installed_allocation_input(hir, target)
                .unwrap()
                .return_alias,
            summary.return_alias
        );
        let row = summary.return_alias.facts().unwrap();
        if prove_gate {
            let descriptor = report.metadata.ordered_descriptor(function).unwrap();
            assert!(descriptor.provider.matches_target(target));
            assert!(Arc::ptr_eq(
                &hir.ordered_call_descriptors[target],
                descriptor
            ));
            assert_published_scalar_stream(row, descriptor, parameter);
        } else {
            assert!(report.metadata.ordered_descriptor(function).is_none());
            assert!(!hir.ordered_call_descriptors.contains_key(target));
            assert!(row.success.can_return());
            assert!(!row.success.contains_ordered());
        }
    }
    let local_row = report.analysis.public_call_summaries[&local_forward]
        .return_alias
        .facts()
        .unwrap();
    if prove_gate {
        let descriptor = report.metadata.ordered_descriptor(local_forward).unwrap();
        assert_published_scalar_stream(local_row, descriptor, 1);
    } else {
        assert!(!local_row.success.contains_ordered());
    }
    for id in [forward, local_forward] {
        assert_eq!(report.metadata.visit_count(id), 1, "first settled row");
    }
    let consumer_before = consumer.borrow_analysis.analysis.public_call_summaries[&outer].clone();
    publish_allocation_row(
        &mut base,
        &mut report,
        &mut transaction,
        &model,
        &graph,
        &layouts,
        AllocationFunction(base_owner, forward),
    )
    .unwrap();
    let consumer = &transaction.sidecar(&outer_key).module.executable;
    assert!(consumer.borrow_analysis.metadata.pending().is_empty());
    assert_eq!(
        consumer.borrow_analysis.analysis.public_call_summaries[&outer],
        consumer_before
    );

    let provider = &transaction.sidecar(&writer_key).module.executable;
    [
        (&base, &report),
        (&provider.hir, &provider.borrow_analysis),
        (&consumer.hir, &consumer.borrow_analysis),
    ]
    .map(|(hir, published)| {
        let runtime = validate(fixture, hir, published).expect("published replay validates");
        let cold = validate(fixture, hir, &cold_fixture_metadata(fixture, hir))
            .expect("cold replay validates");
        assert_same_runtime_borrows(&runtime, &cold);
        runtime
    })
}

fn assert_same_runtime_borrows(actual: &BorrowCheckReport, expected: &BorrowCheckReport) {
    let (actual, expected) = (&actual.analysis, &expected.analysis);
    // Ordered and snapshot replay can check different numbers of conflicts.
    assert_eq!(actual.statement_facts.len(), expected.statement_facts.len());
    for (id, fact) in &actual.statement_facts {
        let other = &expected.statement_facts[id];
        assert_eq!(fact.shared_roots, other.shared_roots, "statement {id:?}");
        assert_eq!(fact.mutable_roots, other.mutable_roots, "statement {id:?}");
        assert_eq!(fact.written_roots, other.written_roots, "statement {id:?}");
        assert_eq!(fact.ruled_out, other.ruled_out, "statement {id:?}");
        assert_eq!(fact.values, other.values, "statement {id:?}");
    }
    assert_eq!(
        actual.terminator_facts.len(),
        expected.terminator_facts.len()
    );
    for (id, fact) in &actual.terminator_facts {
        let other = &expected.terminator_facts[id];
        assert_eq!(fact.shared_roots, other.shared_roots, "terminator {id:?}");
        assert_eq!(fact.mutable_roots, other.mutable_roots, "terminator {id:?}");
        assert_eq!(fact.ruled_out, other.ruled_out, "terminator {id:?}");
        assert_eq!(fact.values, other.values, "terminator {id:?}");
    }
}

fn assert_published_scalar_stream(
    row: &TypedCallAllocationFacts,
    descriptor: &Arc<OrderedDescriptor>,
    parameter: usize,
) {
    let [Lane::Ordered(factor)] = row.success.factors() else {
        panic!("write-only publication is a single ordered scalar replacement stream");
    };
    assert!(Arc::ptr_eq(&factor.descriptor, descriptor));
    row.validate_ordered_binding(descriptor).unwrap();
    let stream = factor.stream();
    let steps = stream.scalar_ports().unwrap().iter().map(|port| {
        let EntryPort::Edge(holder, field) = row.ports[port.0 as usize] else {
            panic!("the ordered replacement must target a cell");
        };
        let EntryPort::Value { parameter, path } = &row.ports[holder.0 as usize] else {
            panic!("the destination holder must be a formal's value");
        };
        (*parameter, path.as_ref(), field)
    });
    assert!(steps.eq([
        (parameter, &[CallField::Field(1)][..], CallField::Field(0)),
        (parameter, &[CallField::Field(0)][..], CallField::Field(0)),
    ]));
    assert_eq!(row.permissions, stream.permissions());
    for &step in stream.scalar_ports().unwrap() {
        assert!(row.permissions.iter().any(|requirement| {
            requirement.target == PermissionTarget::Cell(step)
                && requirement.guard == Guard::default()
                && requirement.prefix.is_none()
        }));
    }
}

#[test]
fn ordered_forwarding_two_hop_delivery_matches_ordinary_replay() {
    use crate::compiler_frontend::public_call_summary::typed::{ScalarSource, ValueRef};

    let mut fixture = PreparedHirFixture::new(ORDERED_FORWARDING_SOURCE);
    let observer = fixture_function(&fixture, "observe");
    let ordinary = run_ordered_forwarding_delivery(&mut fixture, ForwardingDelivery::Snapshot);
    let published =
        run_ordered_forwarding_delivery(&mut fixture, ForwardingDelivery::AuthorityFirst);
    for (ordinary, published) in ordinary.iter().zip(&published) {
        assert_same_runtime_borrows(published, ordinary);
    }
    let [ordinary, published] = [&ordinary[0], &published[0]].map(|report| {
        report.analysis.public_call_summaries[&observer]
            .return_alias
            .facts()
            .unwrap()
    });
    assert!(!ordinary.success.contains_ordered() && !published.success.contains_ordered());
    assert!(ordinary.contains_transfer(published) && published.contains_transfer(ordinary));
    for equal in [true, false] {
        let product = published
            .success
            .for_presentation(|predicate| matches!(predicate, Predicate::Equal(..)) && equal)
            .expect("both same-formal presentations return");
        let mut targets = Vec::new();
        for component in product.components() {
            let [post] = component.alternatives.as_slice() else {
                panic!("the presentation has one exact post per support");
            };
            for (cell, edit) in &post.cells {
                let CellPort::Edge(ObjectRef::Entry(holder), CallField::Field(0)) = cell else {
                    panic!("the observer writes only Leaf.n");
                };
                let EntryPort::Value { parameter: 1, path } = &published.ports[holder.0 as usize]
                else {
                    panic!("the observer writes through its pair formal");
                };
                let [CallField::Field(field)] = path.as_ref() else {
                    panic!("the holder is a single named Pair field");
                };
                targets.push(*field);
                assert_eq!(
                    edit,
                    &CellPost::Replace(vec![Some(ValueRef {
                        source: ValueSource::Scalar(ScalarSource::Independent),
                        access: PathAccess::default(),
                        dependencies: Vec::new(),
                    })]),
                );
            }
        }
        targets.sort_unstable();
        if equal {
            // Equality permits either route to name the one shared cell.
            assert!(matches!(targets.as_slice(), [0 | 1]));
        } else {
            assert_eq!(targets, [0, 1]);
        }
    }
}

#[test]
fn ordered_forwarding_delivery_uses_snapshot_when_input_is_unavailable() {
    let mut fixture = PreparedHirFixture::new(ORDERED_FORWARDING_SOURCE);
    run_ordered_forwarding_delivery(&mut fixture, ForwardingDelivery::Snapshot);
}

#[test]
fn ordered_forwarding_delivery_rebuilds_provisional_indices_on_first_authority() {
    let mut fixture = PreparedHirFixture::new(ORDERED_FORWARDING_SOURCE);
    let ready = run_ordered_forwarding_delivery(&mut fixture, ForwardingDelivery::AuthorityFirst);
    let late = run_ordered_forwarding_delivery(&mut fixture, ForwardingDelivery::IndexFirst);
    for (ready, late) in ready.iter().zip(&late) {
        assert_same_runtime_borrows(late, ready);
    }
}

#[test]
fn ordered_delivery_rolls_back_last_latent_mirror_and_reuses_generated_publication() {
    let mut fixture = PreparedHirFixture::new(ORDERED_SOURCE);
    let writer = fixture_function(&fixture, "writer");
    let projected = fixture_function(&fixture, "projected");
    let scheduled = fixture_function(&fixture, "scheduled");
    let identity = generated_identity("ordered_writer");
    let target = CallTarget::Generated(Box::new(identity.clone()));

    let mut provider = test_module();
    let executable = &mut provider.executable;
    executable.hir = fixture.hir.hir_module.clone();
    executable
        .hir
        .functions
        .retain(|function| function.id == writer);
    executable.hir.start_function = None;
    executable
        .hir
        .function_ids_by_generated
        .insert(identity.clone(), writer);
    executable.type_environment = fixture.hir.type_environment.clone();
    let returns = executable.hir.functions[0].return_contract.clone();
    let function = &executable.hir.functions[0];
    let pair = executable
        .hir
        .block(function.entry)
        .unwrap()
        .locals
        .iter()
        .find(|local| local.id == function.params[0])
        .unwrap()
        .ty;
    let matching_abi = fixture_function_abi(&mut fixture, writer);
    let incompatible_abi = fixture
        .hir
        .type_environment
        .intern_function(FunctionTypeKey {
            parameters: Box::new([pair]),
            return_contract: FunctionReturnContract::from_slots([pair], None),
        });
    provider.link_facts.functions = collect_module_function_link_facts(&executable.hir).unwrap();
    executable.borrow_analysis =
        seed_call_summaries(&executable.hir, &fixture.paths, &fixture.strings).unwrap();
    let declaration = executable.borrow_analysis.analysis.public_call_summaries[&writer].clone();
    let solved = cold_fixture_metadata(&fixture, &executable.hir);
    let expected = solved
        .metadata
        .ordered_descriptor(writer)
        .expect("qualified provider")
        .clone();
    let row = solved.analysis.public_call_summaries[&writer].clone();
    let mut bad_latent = declaration.clone();
    bad_latent.parameters.clear();

    let mut base = fixture.hir.hir_module.clone();
    base.functions.retain(|function| function.id != writer);
    for statement in base
        .blocks
        .iter_mut()
        .flat_map(|block| &mut block.statements)
    {
        if let HirStatementKind::Call { target: call, .. } = &mut statement.kind
            && *call == CallTarget::Local(writer)
        {
            *call = target.clone();
        }
    }
    base.call_result_contracts.insert(target.clone(), returns);
    base.ordered_formal_abis
        .insert(target.clone(), matching_abi);
    base.generated_call_summaries
        .insert(identity.clone(), declaration.clone());
    let base_links = collect_module_function_link_facts(&base).unwrap();
    let mut report = seed_call_summaries(&base, &fixture.paths, &fixture.strings).unwrap();
    solve_fixture_metadata(&fixture, &base, &mut report);
    assert!(pending(&report).is_empty());

    let empty = PublishedBoundary::empty();
    let mut transaction = GeneratedFunctionTransaction::new(empty.view());
    let request = transaction.register_requests([GeneratedRequestFacts {
        identity: identity.clone(),
        display_name: "ordered_writer".to_owned(),
        call_span: None,
    }])[0];
    assert_eq!(
        transaction.enter(request),
        GeneratedRequestEntry::Materialise
    );
    transaction.complete(
        request,
        declaration.clone(),
        GeneratedFunctionSidecar::new(identity.clone(), provider),
        DiagnosticBag::new(),
    );
    let model = ConvergenceModel::from_link_facts(&base_links, transaction.completed_link_facts());
    let graph = AllocationGraph::new(&base, &base_links, &transaction, &model);
    let owner = model
        .node_id(&ConvergenceNode::Generated(Box::new(identity.clone())))
        .unwrap();
    let source = AllocationFunction(owner, writer);
    assert_eq!(
        graph.inputs(source).count(),
        1,
        "the provider self-copy is latent"
    );
    let before = report.clone();
    let provider_before = transaction
        .sidecar(&identity)
        .module
        .executable
        .borrow_analysis
        .clone();
    transaction
        .sidecar_mut(&identity)
        .module
        .executable
        .hir
        .generated_call_summaries
        .insert(identity.clone(), bad_latent.clone());

    let Err(super::PreparedFailure::Infrastructure(errors)) = drive_fixture_final_allocations(
        &fixture,
        &mut base,
        &mut transaction,
        &mut report,
        &model,
        &graph,
    ) else {
        panic!("the last latent parameter declaration must reject the staged handoff");
    };
    assert!(
        errors.primary.message.contains("parameter declaration"),
        "{}",
        errors.primary.message
    );
    assert_eq!(
        report.analysis.public_call_summaries,
        before.analysis.public_call_summaries
    );
    assert_eq!(pending(&report), pending(&before));
    for function in &base.functions {
        assert!(
            report
                .metadata
                .has_same_canonical_schema(&before.metadata, function.id)
        );
        assert_eq!(
            report.metadata.visit_count(function.id),
            before.metadata.visit_count(function.id)
        );
    }
    assert!(base.ordered_call_descriptors.is_empty());
    assert_eq!(base.generated_call_summaries[&identity], declaration);
    assert_eq!(transaction.summary(&identity), Some(&declaration));

    let provider = &transaction.sidecar(&identity).module.executable;
    let after = &provider.borrow_analysis;
    assert_eq!(provider.hir.generated_call_summaries[&identity], bad_latent);
    assert!(provider.hir.ordered_call_descriptors.is_empty());
    assert_eq!(
        after.analysis.public_call_summaries,
        provider_before.analysis.public_call_summaries
    );
    assert!(after.metadata.ordered_descriptor(writer).is_none());
    assert!(
        !after
            .metadata
            .has_same_canonical_schema(&solved.metadata, writer)
    );
    assert_eq!(pending(after), pending(&provider_before));
    assert_eq!(
        after.metadata.visit_count(writer),
        provider_before.metadata.visit_count(writer)
    );

    transaction
        .sidecar_mut(&identity)
        .module
        .executable
        .hir
        .generated_call_summaries
        .insert(identity.clone(), declaration.clone());

    let layouts = AllocationLayouts::fixture(&fixture);
    // Its only reference to the writer is a retained, independently declared ABI. The
    // projected result channel of an executable caller cannot stand in for this mirror.
    let latent = generated_identity("zz_ordered_result_mirror");
    let latent_request = transaction.register_requests([GeneratedRequestFacts {
        identity: latent.clone(),
        display_name: "last latent result mirror".to_owned(),
        call_span: None,
    }])[0];
    assert_eq!(
        transaction.enter(latent_request),
        GeneratedRequestEntry::Materialise
    );
    let mut latent_sidecar = test_sidecar(latent.clone(), declaration.clone());
    let executable = &mut latent_sidecar.module.executable;
    executable.type_environment = fixture.hir.type_environment.clone();
    executable.hir.expressions.freeze();
    executable
        .hir
        .generated_call_summaries
        .insert(identity.clone(), declaration.clone());
    executable
        .hir
        .ordered_formal_abis
        .insert(target.clone(), incompatible_abi);
    transaction.complete(
        latent_request,
        declaration.clone(),
        latent_sidecar,
        DiagnosticBag::new(),
    );
    let model = ConvergenceModel::from_link_facts(&base_links, transaction.completed_link_facts());
    let graph = AllocationGraph::new(&base, &base_links, &transaction, &model);
    assert_eq!(
        model.node(model.all_node_ids().last().unwrap()),
        Some(&ConvergenceNode::Generated(Box::new(latent.clone()))),
    );
    assert_eq!(
        graph.inputs(source).count(),
        1,
        "the added mirror is latent"
    );
    let error = commit_staged_allocation(
        &mut base,
        &mut report,
        &mut transaction,
        &model,
        &graph,
        &layouts,
        owner,
        solved.clone(),
        &[(writer, true)],
    )
    .expect_err("the last latent result declaration is incompatible");
    assert!(
        error.message.contains("result declaration layout"),
        "{error:?}"
    );
    assert_eq!(transaction.summary(&identity), Some(&declaration));
    assert!(transaction.ordered_descriptor(&identity).is_none());
    assert_eq!(base.generated_call_summaries[&identity], declaration);
    assert!(base.ordered_call_descriptors.is_empty());
    assert_eq!(
        report.analysis.public_call_summaries,
        before.analysis.public_call_summaries
    );
    assert_eq!(pending(&report), pending(&before));
    let provider = &transaction.sidecar(&identity).module.executable;
    assert_eq!(
        provider.hir.generated_call_summaries[&identity],
        declaration
    );
    assert!(provider.hir.ordered_call_descriptors.is_empty());
    assert_eq!(
        provider.borrow_analysis.analysis.public_call_summaries,
        provider_before.analysis.public_call_summaries,
    );
    assert!(
        provider
            .borrow_analysis
            .metadata
            .ordered_descriptor(writer)
            .is_none()
    );
    assert_eq!(
        pending(&provider.borrow_analysis),
        pending(&provider_before)
    );

    let late_receiver = &mut transaction.sidecar_mut(&latent).module.executable;
    assert_eq!(
        late_receiver.hir.generated_call_summaries[&identity],
        declaration
    );
    assert!(late_receiver.hir.ordered_call_descriptors.is_empty());
    assert!(pending(&late_receiver.borrow_analysis).is_empty());
    assert_eq!(
        late_receiver
            .hir
            .ordered_formal_abis
            .insert(target.clone(), matching_abi),
        Some(incompatible_abi),
    );

    let mut staged_descriptor_only = solved.clone();
    staged_descriptor_only
        .analysis
        .public_call_summaries
        .insert(writer, declaration.clone());
    commit_staged_allocation(
        &mut base,
        &mut report,
        &mut transaction,
        &model,
        &graph,
        &layouts,
        owner,
        staged_descriptor_only,
        &[],
    )
    .expect("independent descriptor installs while root and mirrors are pending");
    assert!(Arc::ptr_eq(
        &base.ordered_call_descriptors[&target],
        &expected
    ));
    assert_eq!(base.generated_call_summaries[&identity], declaration);
    assert_eq!(transaction.summary(&identity), Some(&declaration));
    assert!(pending(&report).is_empty());
    let provider = &transaction.sidecar(&identity).module.executable;
    assert!(Arc::ptr_eq(
        &provider.hir.ordered_call_descriptors[&target],
        &expected
    ));
    assert!(pending(&provider.borrow_analysis).is_empty());

    commit_staged_allocation(
        &mut base,
        &mut report,
        &mut transaction,
        &model,
        &graph,
        &layouts,
        owner,
        solved,
        &[(writer, true)],
    )
    .expect("known delivery accepts the same revision at every receiver");
    assert_eq!(transaction.summary(&identity), Some(&row));
    assert_eq!(base.generated_call_summaries[&identity], row);
    let provider = &transaction.sidecar(&identity).module.executable;
    assert_eq!(provider.hir.generated_call_summaries[&identity], row);
    assert!(
        pending(&provider.borrow_analysis).is_empty(),
        "latent self-copy must not wake work"
    );
    assert!(report.metadata.pending().contains(&projected));
    assert!(report.metadata.pending().contains(&scheduled));
    solve_fixture_metadata(&fixture, &base, &mut report);
    validate(&fixture, &base, &report).expect("ordered projected and schedule-only calls validate");
    let cold = cold_fixture_metadata(&fixture, &base);
    assert_eq!(
        report.analysis.public_call_summaries,
        cold.analysis.public_call_summaries
    );
    publish_allocation_row(
        &mut base,
        &mut report,
        &mut transaction,
        &model,
        &graph,
        &layouts,
        source,
    )
    .unwrap();
    assert!(
        pending(&report).is_empty(),
        "unchanged delivery cannot requeue either caller"
    );

    transaction
        .sidecar_mut(&identity)
        .module
        .executable
        .hir
        .expressions
        .freeze();
    let (delta, _) = transaction.finish();
    let completed = delta
        .into_records()
        .into_iter()
        .find(|record| record.identity == identity)
        .expect("the staged provider is published");
    let known =
        PublishedBoundary::with_sidecar(completed.identity, completed.summary, completed.sidecar);
    let later = GeneratedFunctionTransaction::new(known.view());
    let model = ConvergenceModel::from_link_facts(&base_links, later.completed_link_facts());
    base.generated_call_summaries.remove(&identity);
    base.ordered_call_descriptors.clear();
    let mut later_report = seed_call_summaries(&base, &fixture.paths, &fixture.strings).unwrap();
    let inputs =
        direct_convergence_summaries(&model, ConvergenceNodeId(0), &later, &base, &later_report)
            .unwrap();
    assert!(
        Arc::ptr_eq(&inputs.ordered[&target], &expected),
        "known lookup preserves custody"
    );
    let projection = fixture.type_projection();
    let committed_layouts = || CommittedInputLayouts {
        known: later.known_functions(),
        types: &fixture.hir.type_environment,
        base_projection: Some(&projection),
        registry: &fixture.packages,
    };
    assert_eq!(
        base.ordered_formal_abis
            .insert(target.clone(), incompatible_abi),
        Some(matching_abi),
    );
    let generated_before = base.generated_call_summaries.clone();
    let imported_before = base.imported_call_summaries.clone();
    let private_before = base.module_private_call_summaries.clone();
    let error = install_convergence_summaries_with_ordered(
        &mut base,
        &inputs.generated,
        &inputs.active_public,
        &inputs.module_private,
        &inputs.ordered,
        Some(committed_layouts()),
    )
    .expect_err("committed scalar cannot be installed at an allocation result receiver");
    assert!(
        error.message.contains("result declaration layout"),
        "{error:?}"
    );
    assert_eq!(base.generated_call_summaries, generated_before);
    assert_eq!(base.imported_call_summaries, imported_before);
    assert_eq!(base.module_private_call_summaries, private_before);
    assert!(base.ordered_call_descriptors.is_empty());
    assert_eq!(later.summary(&identity), Some(&row));
    base.ordered_formal_abis
        .insert(target.clone(), matching_abi);

    install_convergence_summaries_with_ordered(
        &mut base,
        &inputs.generated,
        &inputs.active_public,
        &inputs.module_private,
        &inputs.ordered,
        Some(committed_layouts()),
    )
    .unwrap();
    assert_eq!(base.generated_call_summaries[&identity], row);
    assert!(Arc::ptr_eq(
        &base.ordered_call_descriptors[&target],
        &expected
    ));
    solve_fixture_metadata(&fixture, &base, &mut later_report);
    validate(&fixture, &base, &later_report).expect("the later receiver applies the published row");
    assert_eq!(
        later_report.analysis.public_call_summaries,
        report.analysis.public_call_summaries
    );
}

fn rebind_ordered_row(
    row: &PublicCallSummary,
    descriptor: &Arc<OrderedDescriptor>,
    stream: Option<usize>,
) -> PublicCallSummary {
    let mut row = row.clone();
    let FunctionReturnAliasSummary::Known(facts) = &mut row.return_alias else {
        panic!("known row required");
    };
    facts.success = Lane::compose_supports(
        facts
            .success
            .factors()
            .iter()
            .map(|lane| match lane {
                Lane::Ordered(factor) => Lane::Ordered(Arc::new(OrderedFactor {
                    descriptor: descriptor.clone(),
                    stream: stream.unwrap_or(factor.stream),
                })),
                lane => lane.clone(),
            })
            .collect(),
    );
    row
}

#[test]
fn imported_ordered_custody_is_independent_of_the_summary_row() {
    let donor = ImportedCallFixture::new(
        r#"
$export
Leaf = (n I32)
$export
Pair = (left Leaf, right Leaf)
$export
writer {pair ~Pair  -> I32:
    ~pair.right.n = 17
    ~pair.left.n = 23
    return 1
}
"#,
    );
    let writer = fixture_function(&donor.donor, "writer");
    let report = cold_fixture_metadata(&donor.donor, &donor.donor.hir);
    let expected = report
        .metadata
        .ordered_descriptor(writer)
        .expect("qualified public provider");
    let row = &report.analysis.public_call_summaries[&writer];
    let relay = donor.lower_relay_with_ordered(
        writer,
        row.clone(),
        r#"
@donor Pair, writer
relay {pair ~Pair  -> I32:
    return writer(~pair)
}
"#,
        Some(expected),
    );
    let OrderedProvider::Public(origin) = &expected.provider else {
        panic!("public HIR origin owns this authority");
    };
    let target = CallTarget::CrossModule(origin.clone());
    assert!(Arc::ptr_eq(
        &relay.hir.ordered_call_descriptors[&target],
        expected
    ));
    let relay_report = cold_fixture_metadata(&relay, &relay.hir);
    validate(&relay, &relay.hir, &relay_report).expect("imported ordered row validates in caller");

    let previous = &relay.hir.imported_call_summaries[origin];
    let admits = |candidate: &PublicCallSummary, descriptor: Option<&Arc<OrderedDescriptor>>| {
        validate_call_allocation_transition_with_ordered(
            Some(previous),
            candidate,
            relay
                .hir
                .call_result_contracts
                .get(&target)
                .map(allocation_outcomes),
            descriptor,
        )
    };
    assert_eq!(
        admits(row, Some(expected)).unwrap(),
        PublicCallSummaryTransition::Unchanged
    );
    assert!(admits(row, None).is_err(), "a row is not its own authority");
    let stale = Arc::new((**expected).clone());
    let stale_row = rebind_ordered_row(row, &stale, None);
    assert_eq!(
        &stale_row, row,
        "canonical equality must not hide stale revision"
    );
    assert!(admits(&stale_row, Some(expected)).is_err());

    // Both facades are internally consistent and publish the same origin and
    // canonical row. The consumer must preserve the exact provider revision.
    {
        use crate::compiler_frontend::public_interface::{
            LocalPublicInterface, ProviderDependencyKind, PublicInterfaceDraft,
            PublicSemanticInterface, SourceProviderDependency, SourceProviderDependencySet,
        };
        use crate::compiler_frontend::semantic_identity::{
            ExportBinding, ModuleRootRole, PublicExportRoute, StableModuleOriginIdentity,
            StablePackageIdentity,
        };
        use crate::compiler_frontend::source::SourceId;
        use crate::compiler_frontend::symbols::identity::DependencyShellId;

        let close = |name: &str, providers: &[&PublicSemanticInterface]| {
            let module_origin = StableModuleOriginIdentity::from_portable_path(
                StablePackageIdentity::project_local("ordered_facades"),
                format!("{name}/@mod.moth"),
                ModuleRootRole::Normal,
            );
            let export_bindings = providers[0]
                .export_bindings
                .iter()
                .map(|binding| {
                    ExportBinding::new(
                        module_origin.clone(),
                        binding.route().clone(),
                        binding.public_name().to_owned(),
                        binding.origin().clone(),
                    )
                })
                .collect();
            let dependencies = SourceProviderDependencySet::new(
                providers
                    .iter()
                    .enumerate()
                    .map(|(index, &interface)| SourceProviderDependency {
                        kind: ProviderDependencyKind::Authored {
                            shell: DependencyShellId::new(SourceId::from_index(index), 0),
                            route: PublicExportRoute::ROOT,
                        },
                        interface,
                    })
                    .collect(),
            )?;
            PublicSemanticInterface::close_from_local(
                LocalPublicInterface {
                    draft: PublicInterfaceDraft {
                        module_origin,
                        export_bindings,
                        export_diagnostic_provenance: Vec::new(),
                        binding_exports: Vec::new(),
                        declarations: Vec::new(),
                    },
                    concrete_call_summaries: Vec::new(),
                    ordered_call_descriptors: Vec::new(),
                },
                &dependencies,
                &donor.donor.packages,
            )
        };
        let provider = donor.publish_donor(writer, row.clone(), Some(expected));
        let stale_provider = donor.publish_donor(writer, stale_row.clone(), Some(&stale));
        let first = close("first", &[&provider]).unwrap();
        let second = close("second", &[&provider]).unwrap();
        let bad_second = close("second", &[&stale_provider]).unwrap();
        let consumer = close("consumer", &[&first, &second]).unwrap();
        assert!(Arc::ptr_eq(
            consumer.ordered_call_descriptor(origin).unwrap(),
            expected,
        ));
        for providers in [[&first, &bad_second], [&bad_second, &first]] {
            let failure = close("consumer", &providers)
                .expect_err("duplicate-origin re-exports must agree on the provider revision");
            assert!(
                failure
                    .message
                    .contains("disagree on concrete call summary")
            );
        }
        let failure = close("consumer", &[&second, &bad_second])
            .expect_err("same-module deduplication cannot hide a stale revision");
        assert!(
            failure
                .message
                .contains("disagrees with an equal-origin provider interface")
        );
    }

    let wrong_position = rebind_ordered_row(row, expected, Some(expected.streams.len()));
    assert!(admits(&wrong_position, Some(expected)).is_err());
    let mut invalid_routes = (**expected).clone();
    let OrderedStream::Scalar { ports, .. } = &mut invalid_routes.streams[0] else {
        panic!("fixture certifies scalar stores");
    };
    ports[0] = PortId(u32::MAX);
    let invalid_routes = Arc::new(invalid_routes);
    let invalid_row = rebind_ordered_row(row, &invalid_routes, None);
    assert!(
        super::super::preflight_allocation_input_with_ordered(
            None,
            &invalid_row,
            Some(&invalid_routes),
            || relay.hir.call_result_contracts.get(&target),
        )
        .expect_err("authored coordinate must resolve before first-row admission")
        .message
        .contains("route")
    );

    let mut wrong_outcome = row.clone();
    let FunctionReturnAliasSummary::Known(facts) = &mut wrong_outcome.return_alias else {
        unreachable!()
    };
    facts.error = Lane::Returning(Product::default());
    assert!(admits(&wrong_outcome, Some(expected)).is_err());

    for replacement in [Lane::Bottom, Lane::Returning(Product::default())] {
        let mut substituted = row.clone();
        let FunctionReturnAliasSummary::Known(facts) = &mut substituted.return_alias else {
            unreachable!()
        };
        facts.success = replacement;
        assert!(admits(&substituted, Some(expected)).is_err());
    }
    let mut missing_permission = row.clone();
    let FunctionReturnAliasSummary::Known(facts) = &mut missing_permission.return_alias else {
        unreachable!()
    };
    facts.permissions.remove(0);
    assert!(admits(&missing_permission, Some(expected)).is_err());

    let mut foreign_descriptor = (**expected).clone();
    foreign_descriptor.provider =
        OrderedProvider::Generated(generated_identity("same_abi_foreign"));
    let foreign_descriptor = Arc::new(foreign_descriptor);
    let foreign = rebind_ordered_row(row, &foreign_descriptor, None);
    let ordered = FxHashMap::from_iter([(target, foreign_descriptor)]);
    assert!(
        install_convergence_summaries_with_ordered(
            &mut HirModule::new(),
            &[],
            &[(origin.clone(), foreign)],
            &[],
            &ordered,
            None,
        )
        .is_err(),
        "a row and descriptor moved together do not own the imported key"
    );
}

#[test]
fn resolved_generated_helper_proof_resets_the_reverse_structural_closure() {
    check_generated_helper_delivery(false);
}

#[test]
fn helper_only_scope_allocates_no_proof_but_later_writer_resolves_committed_hir() {
    check_generated_helper_delivery(true);
}

fn check_generated_helper_delivery(commit_before_demand: bool) {
    let fixture = PreparedHirFixture::new(
        r#"
Tag = (n I32)
Leaf = (n I32)
Pair = (left Leaf, right Leaf)
gate {a Tag, b Tag :
    return
}
ordinary {a Tag, b Tag :
    gate(a, b)
    return
}
writer {a Tag, b Tag, pair ~Pair  -> I32:
    gate(a, b)
    ~pair.right.n = 17
    ~pair.left.n = 23
    return 1
}
relay {a Tag, b Tag, pair ~Pair  -> I32:
    return writer(a, b, ~pair)
}
"#,
    );
    let gate = fixture_function(&fixture, "gate");
    let ordinary = fixture_function(&fixture, "ordinary");
    let writer = fixture_function(&fixture, "writer");
    let relay = fixture_function(&fixture, "relay");
    let identity = generated_identity("ordered_gate");
    let target = CallTarget::Generated(Box::new(identity.clone()));

    let mut provider = test_module();
    let executable = &mut provider.executable;
    executable.hir = fixture.hir.hir_module.clone();
    executable
        .hir
        .functions
        .retain(|function| function.id == gate);
    executable.hir.start_function = None;
    executable
        .hir
        .function_ids_by_generated
        .insert(identity.clone(), gate);
    executable.type_environment = fixture.hir.type_environment.clone();
    let returns = executable.hir.functions[0].return_contract.clone();
    provider.link_facts.functions = collect_module_function_link_facts(&executable.hir).unwrap();
    executable.borrow_analysis = cold_fixture_metadata(&fixture, &executable.hir);
    let gate_row = executable.borrow_analysis.analysis.public_call_summaries[&gate].clone();

    let mut base = fixture.hir.hir_module.clone();
    base.functions.retain(|function| function.id != gate);
    for statement in base
        .blocks
        .iter_mut()
        .flat_map(|block| &mut block.statements)
    {
        if let HirStatementKind::Call { target: call, .. } = &mut statement.kind
            && *call == CallTarget::Local(gate)
        {
            *call = target.clone();
        }
    }
    base.call_result_contracts.insert(target, returns);
    base.generated_call_summaries
        .insert(identity.clone(), gate_row.clone());
    let base_links = collect_module_function_link_facts(&base).unwrap();
    let mut report = cold_fixture_metadata(&fixture, &base);
    assert!(
        report.metadata.ordered_descriptor(writer).is_none(),
        "a favourable row is not a helper proof"
    );

    let empty = PublishedBoundary::empty();
    let known;
    let mut transaction = GeneratedFunctionTransaction::new(empty.view());
    let request = transaction.register_requests([GeneratedRequestFacts {
        identity: identity.clone(),
        display_name: "ordered_gate".to_owned(),
        call_span: None,
    }])[0];
    transaction.enter(request);
    transaction.complete(
        request,
        gate_row,
        GeneratedFunctionSidecar::new(identity.clone(), provider),
        DiagnosticBag::new(),
    );
    if commit_before_demand {
        let mut helper_only = base.clone();
        helper_only.start_function = None;
        helper_only
            .functions
            .retain(|function| function.id == ordinary);
        let links = collect_module_function_link_facts(&helper_only).unwrap();
        assert!(links.direct_call_targets().any(|target| {
            matches!(target, CallTarget::Generated(target) if target.as_ref() == &identity)
        }));
        let mut helper_only_report = cold_fixture_metadata(&fixture, &helper_only);
        let model = ConvergenceModel::from_link_facts(&links, transaction.completed_link_facts());
        let graph = AllocationGraph::new(&helper_only, &links, &transaction, &model);
        reset_final_call_metadata(
            &mut helper_only,
            &mut transaction,
            &mut helper_only_report,
            &model,
            &graph,
            &graph,
            &[
                PrivateFailureLaneReceipt::default(),
                PrivateFailureLaneReceipt::default(),
            ],
        );
        assert_eq!(helper_only.ordered_void_helpers.capacity(), 0);
        let provider = &mut transaction.sidecar_mut(&identity).module.executable.hir;
        assert_eq!(provider.ordered_void_helpers.capacity(), 0);
        provider.expressions.freeze();
        let (delta, _) = transaction.finish();
        let completed = delta.into_records().pop().unwrap();
        known = PublishedBoundary::with_sidecar(
            completed.identity,
            completed.summary,
            completed.sidecar,
        );
        transaction = GeneratedFunctionTransaction::new(known.view());
    }
    let model = ConvergenceModel::from_link_facts(&base_links, transaction.completed_link_facts());
    let old = AllocationGraph::new(&base, &base_links, &transaction, &model);
    let final_graph = AllocationGraph::new(&base, &base_links, &transaction, &model);
    let receipts = (0..model.node_count())
        .map(|_| PrivateFailureLaneReceipt::default())
        .collect::<Vec<_>>();
    reset_final_call_metadata(
        &mut base,
        &mut transaction,
        &mut report,
        &model,
        &old,
        &final_graph,
        &receipts,
    );
    let proof = base.ordered_void_helpers[&identity].clone();
    assert!(report.metadata.pending().contains(&writer));
    assert!(report.metadata.pending().contains(&relay));
    assert_eq!(
        report.analysis.public_call_summaries[&relay].return_alias,
        FunctionReturnAliasSummary::Pending
    );
    drive_fixture_final_allocations(
        &fixture,
        &mut base,
        &mut transaction,
        &mut report,
        &model,
        &final_graph,
    )
    .expect("the final proof is present before the structural index freezes");
    let descriptor = report
        .metadata
        .ordered_descriptor(writer)
        .expect("the proved helper admits the writer");
    assert!(Arc::ptr_eq(&descriptor.helpers[0], &proof));
    reset_final_call_metadata(
        &mut base,
        &mut transaction,
        &mut report,
        &model,
        &final_graph,
        &final_graph,
        &receipts,
    );
    assert!(Arc::ptr_eq(&base.ordered_void_helpers[&identity], &proof));
    assert!(!report.metadata.pending().contains(&writer));
    if commit_before_demand {
        assert!(
            transaction
                .summary_record(&identity)
                .unwrap()
                .ordered_void_helper()
                .is_none()
        );
        return;
    }

    assert!(Arc::ptr_eq(
        transaction
            .summary_record(&identity)
            .unwrap()
            .ordered_void_helper()
            .unwrap(),
        &proof,
    ));
    let provider = &mut transaction.sidecar_mut(&identity).module.executable.hir;
    let entry = provider.functions[0].entry;
    let entry_block = provider
        .blocks
        .iter_mut()
        .find(|block| block.id == entry)
        .unwrap();
    let returning = std::mem::replace(
        &mut entry_block.terminator,
        crate::compiler_frontend::hir::terminators::HirTerminator::Jump {
            target: entry,
            args: Vec::new(),
        },
    );
    reset_final_call_metadata(
        &mut base,
        &mut transaction,
        &mut report,
        &model,
        &final_graph,
        &final_graph,
        &receipts,
    );
    assert!(!base.ordered_void_helpers.contains_key(&identity));
    assert!(report.metadata.pending().contains(&writer));
    assert!(report.metadata.pending().contains(&relay));
    let provider = &mut transaction.sidecar_mut(&identity).module.executable.hir;
    provider
        .blocks
        .iter_mut()
        .find(|block| block.id == entry)
        .unwrap()
        .terminator = returning;
    reset_final_call_metadata(
        &mut base,
        &mut transaction,
        &mut report,
        &model,
        &final_graph,
        &final_graph,
        &receipts,
    );
    let revised = &base.ordered_void_helpers[&identity];
    assert!(!Arc::ptr_eq(revised, &proof));
    assert!(Arc::ptr_eq(
        transaction
            .summary_record(&identity)
            .unwrap()
            .ordered_void_helper()
            .unwrap(),
        revised,
    ));
}

#[test]
fn ordered_ingress_rejects_a_joint_diagonal_replacement() {
    let fixture = PreparedHirFixture::new(ORDERED_SOURCE);
    let writer = fixture_function(&fixture, "writer");
    let report = cold_fixture_metadata(&fixture, &fixture.hir);
    let descriptor = report
        .metadata
        .ordered_descriptor(writer)
        .expect("writer qualifies");
    let original = &report.analysis.public_call_summaries[&writer];
    let mut diagonal = original.clone();
    let mut off_diagonal = diagonal.clone();

    let Some([first, second]) = descriptor.streams[0].scalar_ports() else {
        panic!("the authored writer has two scalar stores");
    };
    let holder = |step: PortId| match descriptor.ports[step.0 as usize] {
        EntryPort::Edge(holder, _) => holder,
        _ => panic!("each scalar store targets a named edge"),
    };
    let (left, right) = (holder(*first), holder(*second));
    assert_ne!(left, right);
    let collide = Predicate::Equal(IdentityKind::Allocation, left.min(right), left.max(right));
    let writable = Predicate::Writable(*first);
    for (row, agree) in [(&mut diagonal, true), (&mut off_diagonal, false)] {
        let FunctionReturnAliasSummary::Known(facts) = &mut row.return_alias else {
            unreachable!()
        };
        let mut factors = facts.success.factors().to_vec();
        let result = factors
            .iter_mut()
            .find(|lane| matches!(lane, Lane::Returning(_)))
            .expect("a snapshot sibling owns the scalar result");
        let Lane::Returning(product) = result else {
            unreachable!()
        };
        let arm = |shared| {
            Lane::guarded(
                Guard::new([(collide, shared), (writable, shared == agree)]).unwrap(),
                product.clone(),
            )
        };
        *result = arm(false).union(&arm(true));
        facts.success = Lane::compose_supports(factors);
    }
    let preflight = |previous: Option<&PublicCallSummary>, candidate: &PublicCallSummary| {
        super::super::preflight_allocation_input_with_ordered(
            previous,
            candidate,
            Some(descriptor),
            || None,
        )
    };
    assert!(preflight(None, original).is_ok());
    for row in [&diagonal, &off_diagonal] {
        let failure = preflight(None, row).expect_err("a first row cannot narrow certified reach");
        assert!(failure.message.contains("suppresses certified success"));
    }
    // Neither diagonal contains the other, even though each marginal can return.
    let diagonal = diagonal.return_alias.facts().unwrap();
    let off_diagonal = off_diagonal.return_alias.facts().unwrap();
    assert!(!diagonal.contains_transfer(off_diagonal));
    assert!(!off_diagonal.contains_transfer(diagonal));
}
