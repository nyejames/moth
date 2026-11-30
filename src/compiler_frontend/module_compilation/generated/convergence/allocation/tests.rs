use super::super::tests::{
    cold_fixture_metadata, fixture_function, generated_identity, link_facts_for_calls,
    publication_store_summary, stores_parameter, summary,
};
use super::super::{
    ConvergenceModel, ConvergenceNode, ConvergenceNodeId, generated_root_summary,
    infer_builtin_failure_summaries,
};
use super::{
    AllocationFunction, AllocationGraph, publish_allocation_row, reset_final_call_metadata,
    stabilize_final_call_metadata,
};
use crate::compiler_frontend::CompilerFrontend;
use crate::compiler_frontend::analysis::borrow_checker::{
    BorrowCheckReport, seed_call_summaries, stabilize_call_metadata,
};
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_messages::PreparedFailure;
use crate::compiler_frontend::compiler_messages::diagnostic_bag::DiagnosticBag;
use crate::compiler_frontend::external_packages::{CallTarget, ExternalFunctionId};
use crate::compiler_frontend::hir::ids::FunctionId;
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::private_failure_lane::{
    PrivateFailureLaneReceipt, install_private_failure_lanes,
};
use crate::compiler_frontend::hir::reachability::collect_module_function_link_facts;
use crate::compiler_frontend::hir::statements::HirStatementKind;
use crate::compiler_frontend::module_compilation::generated::test_fixtures::{
    PublishedBoundary, test_module, test_sidecar,
};
use crate::compiler_frontend::module_compilation::generated::transaction::{
    GeneratedFunctionTransaction, GeneratedRequestEntry, GeneratedRequestFacts,
};
use crate::compiler_frontend::public_call_summary::typed::{
    CellPort, CellPost, EntryPort, ObjectRef, PermissionTarget, ScalarSource, ValueSource,
    guard::Guard,
    lane::{Lane, Product},
};
use crate::compiler_frontend::public_call_summary::{
    CallField, FunctionReturnAliasSummary, PublicCallSummaryTransition,
    validate_public_call_summary_transition,
};
use crate::compiler_frontend::source::SourceDatabase;
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture;
use rustc_hash::FxHashSet;
use std::sync::Arc;

#[test]
fn generated_row_preflights_the_transaction_and_all_mirrors_before_notifying() {
    let provider = generated_identity("provider");
    let caller = generated_identity("caller");
    let target = CallTarget::Generated(Box::new(provider.clone()));
    let links = link_facts_for_calls(vec![target]);
    let old = publication_store_summary(&[1]);
    let widened = publication_store_summary(&[1, 2]);
    let stale = publication_store_summary(&[1, 3]);
    assert_eq!(
        validate_public_call_summary_transition(&old, &widened).unwrap(),
        PublicCallSummaryTransition::Widened,
    );
    assert!(validate_public_call_summary_transition(&old, &stale).is_ok());

    let (fixture, mut settled) = final_entry_fixture();
    solve_fixture_metadata(&fixture, &fixture.hir, &mut settled);
    let caller_id = fixture.hir.start_function.expect("entry caller");
    assert_eq!(caller_id, FunctionId(0));
    assert!(settled.metadata.pending().is_empty());

    for (root_prior, base_prior, mirror_prior, rejected) in [
        (&stale, &old, &old, true),
        (&old, &old, &stale, true),
        (&old, &old, &old, false),
        (&widened, &old, &widened, false),
        (&widened, &widened, &old, false),
        (&widened, &widened, &widened, false),
    ] {
        let mut base = fixture.hir.hir_module.clone();
        base.generated_call_summaries
            .insert(provider.clone(), base_prior.clone());
        let mut base_report = settled.clone();

        let published = PublishedBoundary::empty();
        let mut transaction = GeneratedFunctionTransaction::new(published.view());
        transaction.register_requests([
            GeneratedRequestFacts {
                identity: provider.clone(),
                display_name: "provider".to_owned(),
                call_span: None,
            },
            GeneratedRequestFacts {
                identity: caller.clone(),
                display_name: "caller".to_owned(),
                call_span: None,
            },
        ]);
        let provider_request = transaction.request_id(&provider).unwrap();
        let caller_request = transaction.request_id(&caller).unwrap();
        transaction.enter(provider_request);
        transaction.complete(
            provider_request,
            root_prior.clone(),
            test_sidecar(provider.clone(), widened.clone()),
            Default::default(),
        );
        let mut caller_sidecar = test_sidecar(caller.clone(), summary());
        caller_sidecar.module.link_facts.functions = links.clone();
        let caller_executable = &mut caller_sidecar.module.executable;
        caller_executable.borrow_analysis = settled.clone();
        caller_executable
            .hir
            .generated_call_summaries
            .insert(provider.clone(), mirror_prior.clone());
        transaction.enter(caller_request);
        transaction.complete(
            caller_request,
            summary(),
            caller_sidecar,
            Default::default(),
        );
        let model = ConvergenceModel::from_link_facts(&links, transaction.completed_link_facts());
        let graph = AllocationGraph::new(&base, &links, &transaction, &model);
        let owner = model
            .node_id(&ConvergenceNode::Generated(Box::new(provider.clone())))
            .unwrap();
        let source = AllocationFunction(owner, FunctionId(0));
        assert_eq!(graph.inputs(source).count(), 2);
        let result = publish_allocation_row(
            &mut base,
            &mut base_report,
            &mut transaction,
            &model,
            &graph,
            source,
        );
        if rejected {
            let error = result.expect_err("publication must reject loss of a retained store");
            assert!(error.message.contains("typed call postconditions narrowed"));
        } else {
            result.unwrap();
        }
        assert_eq!(
            transaction.summary(&provider),
            Some(if rejected { root_prior } else { &widened }),
        );
        assert_eq!(
            &base.generated_call_summaries[&provider],
            if rejected { base_prior } else { &widened },
        );
        let caller_executable = &transaction.sidecar(&caller).module.executable;
        assert_eq!(
            &caller_executable.hir.generated_call_summaries[&provider],
            if rejected { mirror_prior } else { &widened },
        );
        for (report, prior) in [
            (&base_report, base_prior),
            (&caller_executable.borrow_analysis, mirror_prior),
        ] {
            if rejected || prior == &widened {
                assert!(report.metadata.pending().is_empty());
            } else {
                assert_eq!(
                    report.metadata.pending(),
                    &FxHashSet::from_iter([caller_id])
                );
            }
        }
    }
}

#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
#[test]
fn sealed_publication_checks_one_candidate_and_every_receiver() {
    use super::installed_allocation_input;
    use crate::compiler_frontend::instrumentation::{
        FrontendCounter, capture_counters_for_test, frontend_counter_test_values,
        lock_counter_test, reset_frontend_counters,
    };
    use crate::compiler_frontend::public_call_summary::typed::{
        SupportId,
        declaration::{AllocationDeclaration, BoundaryComponent, BoundaryWitness},
    };

    let _lock = lock_counter_test();
    let _capture = capture_counters_for_test();
    let mut candidate = publication_store_summary(&[1, 2]);
    let facts = candidate.return_alias.facts().unwrap();
    let returning = Lane::Returning(Product::default());
    let Lane::Returning(product) = &facts.success else {
        panic!("the store fixture has one returning product");
    };
    let alternatives = product.components()[0]
        .alternatives
        .iter()
        .cloned()
        .map(|post| BoundaryWitness {
            condition: returning.clone(),
            post,
        })
        .collect();
    candidate.allocation_declaration = Some(Arc::new(AllocationDeclaration {
        ports: facts.ports.clone().into_boxed_slice(),
        port_supports: Arc::from([SupportId(0); 4]),
        support_count: 1,
        outcome_reach: [returning, Lane::Bottom],
        boundary: [
            vec![BoundaryComponent {
                supports: Box::new([SupportId(0)]),
                alternatives,
            }],
            Vec::new(),
        ],
        ..Default::default()
    }));
    let mut pending = candidate.clone();
    pending.return_alias = FunctionReturnAliasSummary::Pending;
    let sealed_store = |sources| {
        let mut row = publication_store_summary(sources);
        row.allocation_declaration
            .clone_from(&candidate.allocation_declaration);
        row
    };
    let narrowed = sealed_store(&[1]);
    let unauthorised = sealed_store(&[3]);
    let mut malformed = candidate.clone();
    let FunctionReturnAliasSummary::Known(facts) = &mut malformed.return_alias else {
        panic!("the store fixture has known allocation facts");
    };
    facts.may_retain.push(candidate.parameters.len());
    let provider = generated_identity("provider");
    let links = link_facts_for_calls(vec![CallTarget::Generated(Box::new(provider.clone()))]);
    let (fixture, mut settled) = final_entry_fixture();
    solve_fixture_metadata(&fixture, &fixture.hir, &mut settled);
    assert!(settled.metadata.pending().is_empty());
    let notified = FxHashSet::from_iter([fixture.hir.start_function.unwrap()]);
    for count in [2, 4, 8] {
        let mut base = fixture.hir.hir_module.clone();
        let mut base_report = settled.clone();
        let published = PublishedBoundary::empty();
        let mut transaction = GeneratedFunctionTransaction::new(published.view());
        let request = transaction.register_requests([GeneratedRequestFacts {
            identity: provider.clone(),
            display_name: "provider".to_owned(),
            call_span: None,
        }])[0];
        transaction.enter(request);
        transaction.complete(
            request,
            pending.clone(),
            test_sidecar(provider.clone(), candidate.clone()),
            Default::default(),
        );
        base.generated_call_summaries
            .insert(provider.clone(), pending.clone());
        for index in 1..count {
            let name = format!("mirror{index}");
            let identity = generated_identity(&name);
            let request = transaction.register_requests([GeneratedRequestFacts {
                identity: identity.clone(),
                display_name: name,
                call_span: None,
            }])[0];
            let mut sidecar = test_sidecar(identity, summary());
            sidecar.module.link_facts.functions = links.clone();
            sidecar.module.executable.borrow_analysis = settled.clone();
            sidecar
                .module
                .executable
                .hir
                .generated_call_summaries
                .insert(provider.clone(), pending.clone());
            transaction.enter(request);
            transaction.complete(request, summary(), sidecar, Default::default());
        }
        let model = ConvergenceModel::from_link_facts(&links, transaction.completed_link_facts());
        let graph = AllocationGraph::new(&base, &links, &transaction, &model);
        let owner = model
            .node_id(&ConvergenceNode::Generated(Box::new(provider.clone())))
            .unwrap();
        let source = AllocationFunction(owner, FunctionId(0));
        assert_eq!(graph.inputs(source).count(), count);
        let last = graph.inputs(source).last().unwrap();
        let Some(ConvergenceNode::Generated(last_identity)) = model.node(last.owner) else {
            panic!("the final receiver must be a generated mirror");
        };
        let receivers = count + 1; // Includes the transaction root.
        for (label, offered, prior_last, rejection, work) in [
            (
                "malformed",
                &malformed,
                &pending,
                Some("invalid executed retention set"),
                [1, 0, 1, 0, 0, 0],
            ),
            (
                "unauthorised",
                &unauthorised,
                &pending,
                Some("typed post lacks a compatible declared boundary witness"),
                [1, 1, 1, 2, 4, 25],
            ),
            (
                "stale last mirror",
                &narrowed,
                &candidate,
                Some("typed call postconditions narrowed"),
                [1, 1, receivers, 2, 2, 25],
            ),
            (
                "first",
                &candidate,
                &pending,
                None,
                [1, 1, receivers, 4, 15, 25],
            ),
            (
                "unchanged",
                &candidate,
                &candidate,
                None,
                [1, 1, receivers, 4, 15, 25],
            ),
        ] {
            *transaction
                .sidecar_mut(&provider)
                .module
                .executable
                .borrow_analysis
                .analysis
                .public_call_summaries
                .get_mut(&source.1)
                .unwrap() = offered.clone();
            *transaction
                .sidecar_mut(last_identity)
                .module
                .executable
                .hir
                .generated_call_summaries
                .get_mut(&provider)
                .unwrap() = prior_last.clone();

            reset_frontend_counters();
            let result = publish_allocation_row(
                &mut base,
                &mut base_report,
                &mut transaction,
                &model,
                &graph,
                source,
            );
            if let Some(message) = rejection {
                let error = result.expect_err(label);
                assert!(
                    error.message.contains(message),
                    "{label}: {}",
                    error.message
                );
            } else {
                result.unwrap();
            }
            assert_eq!(
                frontend_counter_test_values(&[
                    FrontendCounter::BorrowAllocationAdmissions,
                    FrontendCounter::BorrowAllocationSeals,
                    FrontendCounter::BorrowAllocationPreflights,
                    FrontendCounter::BorrowAllocationWitnessAttempts,
                    FrontendCounter::BorrowAllocationJointBranches,
                    FrontendCounter::BorrowAllocationFactorVisits,
                ]),
                work,
                "{count} mirrors, {label}",
            );
            let expected = if rejection.is_some() {
                &pending
            } else {
                &candidate
            };
            assert_eq!(transaction.summary(&provider), Some(expected), "{label}");
            for input in graph.inputs(source) {
                let (hir, report) = match model.node(input.owner).unwrap() {
                    ConvergenceNode::BaseModule => (&base, &base_report),
                    ConvergenceNode::Generated(identity) => {
                        let executable = &transaction.sidecar(identity).module.executable;
                        (&executable.hir, &executable.borrow_analysis)
                    }
                };
                let expected = if rejection.is_some() && input.owner == last.owner {
                    prior_last
                } else {
                    expected
                };
                assert_eq!(
                    installed_allocation_input(hir, &input.target),
                    Some(expected),
                    "{label}",
                );
                if rejection.is_some() {
                    assert!(report.metadata.pending().is_empty(), "{label}");
                } else {
                    assert_eq!(report.metadata.pending(), &notified, "{label}");
                }
            }
        }
    }
}

#[cfg(all(feature = "benchmark_counters", feature = "timers"))]
#[test]
fn sealed_guarded_bottom_publication_installs_without_notifying_mirrors() {
    use super::installed_allocation_input;
    use crate::compiler_frontend::hir::functions::HirFunctionReturnContract;
    use crate::compiler_frontend::instrumentation::{
        FrontendCounter, capture_counters_for_test, frontend_counter_test_values,
        lock_counter_test, reset_frontend_counters,
    };
    use crate::compiler_frontend::public_call_summary::typed::{
        PortId, SupportId, TypedCallAllocationFacts,
        declaration::{AllocationDeclaration, EntryObservations},
        guard::Predicate,
    };
    use crate::compiler_frontend::public_call_summary::{
        PublicCallMutationEffect, PublicCallParameterAccess, PublicCallParameterSummary,
    };

    let _lock = lock_counter_test();
    let _capture = capture_counters_for_test();
    let provider = generated_identity("provider");
    let target = CallTarget::Generated(Box::new(provider.clone()));
    let links = link_facts_for_calls(vec![target.clone()]);
    let (fixture, mut settled) = final_entry_fixture();
    solve_fixture_metadata(&fixture, &fixture.hir, &mut settled);
    assert!(settled.metadata.pending().is_empty());
    let caller = fixture.hir.start_function.unwrap();

    for width in [4, 8, 16] {
        let writable = |index| Predicate::Writable(PortId(index as u32));
        let guarded =
            |test, truth| Lane::guarded(Guard::new([(test, truth)]).unwrap(), Product::default());
        // p is ordered after every q_i. An exact joint walk would branch on
        // each q_i before finding the contradictory required p factors.
        let p = writable(width);
        let requires_p = guarded(p, true);
        let mut factors: Vec<_> = (0..width)
            .map(|index| guarded(writable(index), true).union(&requires_p))
            .collect();
        factors.extend([requires_p, guarded(p, false)]);
        let success = Lane::compose_supports(factors);
        assert_eq!(success.factors().len(), width + 2);

        let ports: Vec<_> = (0..=width).map(EntryPort::Terminal).collect();
        let seal = AllocationDeclaration {
            ports: ports.clone().into_boxed_slice(),
            port_supports: Arc::from(vec![SupportId(0); ports.len()]),
            support_count: 1,
            validation: Box::new([EntryObservations {
                identities: (0..=width).map(writable).collect(),
                ..Default::default()
            }]),
            ..Default::default()
        };
        let mut candidate = summary();
        candidate.parameters = vec![
            PublicCallParameterSummary {
                access: PublicCallParameterAccess::Mutable,
                mutation: PublicCallMutationEffect::NoWrite,
            };
            ports.len()
        ];
        candidate.allocation_declaration = Some(Arc::new(seal));
        candidate.return_alias =
            FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
                ports,
                support_count: 1,
                success,
                ..Default::default()
            }));
        let mut pending = candidate.clone();
        pending.return_alias = FunctionReturnAliasSummary::Pending;

        for count in [2, 4, 8] {
            let label = format!("{width} local factors, {count} mirrors");
            let mut base = fixture.hir.hir_module.clone();
            let mut base_report = settled.clone();
            let published = PublishedBoundary::empty();
            let mut transaction = GeneratedFunctionTransaction::new(published.view());
            let request = transaction.register_requests([GeneratedRequestFacts {
                identity: provider.clone(),
                display_name: "provider".to_owned(),
                call_span: None,
            }])[0];
            transaction.enter(request);
            transaction.complete(
                request,
                pending.clone(),
                test_sidecar(provider.clone(), candidate.clone()),
                Default::default(),
            );
            base.generated_call_summaries
                .insert(provider.clone(), pending.clone());
            for index in 1..count {
                let name = format!("mirror{index}");
                let identity = generated_identity(&name);
                let request = transaction.register_requests([GeneratedRequestFacts {
                    identity: identity.clone(),
                    display_name: name,
                    call_span: None,
                }])[0];
                let mut sidecar = test_sidecar(identity, summary());
                sidecar.module.link_facts.functions = links.clone();
                let executable = &mut sidecar.module.executable;
                executable.borrow_analysis = settled.clone();
                executable
                    .hir
                    .generated_call_summaries
                    .insert(provider.clone(), pending.clone());
                // The root and base mirror use the provider's empty ordinary
                // return. Generated mirrors share a second ABI view.
                executable
                    .hir
                    .call_result_contracts
                    .insert(target.clone(), HirFunctionReturnContract::Never);
                transaction.enter(request);
                transaction.complete(request, summary(), sidecar, Default::default());
            }
            let model =
                ConvergenceModel::from_link_facts(&links, transaction.completed_link_facts());
            let graph = AllocationGraph::new(&base, &links, &transaction, &model);
            let owner = model
                .node_id(&ConvergenceNode::Generated(Box::new(provider.clone())))
                .unwrap();
            let source = AllocationFunction(owner, FunctionId(0));
            assert_eq!(graph.inputs(source).count(), count, "{label}");

            reset_frontend_counters();
            publish_allocation_row(
                &mut base,
                &mut base_report,
                &mut transaction,
                &model,
                &graph,
                source,
            )
            .unwrap_or_else(|error| panic!("{label}: {}", error.message));

            let abi_views = 2;
            // Per view: four visits per candidate factor and three per
            // bottom seal outcome. No joint witness or exact bottom walk.
            let factor_visits = abi_views * (4 * (width + 2) + 6);
            assert_eq!(
                frontend_counter_test_values(&[
                    FrontendCounter::BorrowAllocationAdmissions,
                    FrontendCounter::BorrowAllocationSeals,
                    FrontendCounter::BorrowAllocationPreflights,
                    FrontendCounter::BorrowAllocationWitnessAttempts,
                    FrontendCounter::BorrowAllocationJointBranches,
                    FrontendCounter::BorrowAllocationExactBottomChecks,
                    FrontendCounter::BorrowAllocationFactorVisits,
                ]),
                [abi_views, abi_views, count + 1, 0, 0, 0, factor_visits],
                "{label}",
            );
            assert_eq!(transaction.summary(&provider), Some(&candidate), "{label}");
            for input in graph.inputs(source) {
                assert_eq!(input.callers.as_slice(), [caller], "{label}");
                let (hir, report) = match model.node(input.owner).unwrap() {
                    ConvergenceNode::BaseModule => (&base, &base_report),
                    ConvergenceNode::Generated(identity) => {
                        let executable = &transaction.sidecar(identity).module.executable;
                        (&executable.hir, &executable.borrow_analysis)
                    }
                };
                assert_eq!(
                    installed_allocation_input(hir, &input.target),
                    Some(&candidate),
                    "{label}",
                );
                assert!(report.metadata.pending().is_empty(), "{label}");
            }
        }
    }
}

#[test]
fn generated_publication_rejects_a_sealed_terminal_cut_without_abi_evidence() {
    use crate::compiler_frontend::public_call_summary::PublicCallParameterAccess;
    use crate::compiler_frontend::public_call_summary::typed::{
        Coverage, OpaqueClause, OpaqueDestination, OpaqueSources, OutputPort, PortId, Post,
        ReachBound, ReachKind, SupportId, TypedCallAllocationFacts,
        declaration::{AllocationDeclaration, BoundaryComponent, BoundaryWitness},
        lane::Component,
    };

    let fixture = PreparedHirFixture::new("writer |value ~Bool|:\n    ~value = false\n;\n");
    let root = fixture_function(&fixture, "writer");
    let provider = generated_identity("writer");
    let mut module = test_module();
    module.executable.hir = fixture.hir.hir_module.clone();
    module
        .executable
        .hir
        .function_ids_by_generated
        .insert(provider.clone(), root);
    let mut report =
        seed_call_summaries(&module.executable.hir, &fixture.paths, &fixture.strings).unwrap();
    let candidate = report
        .analysis
        .public_call_summaries
        .get_mut(&root)
        .unwrap();
    assert_eq!(
        candidate.parameters[0].access,
        PublicCallParameterAccess::Mutable
    );
    let post = |destination| Post {
        coverage: Coverage::Unresolved(vec![OpaqueClause {
            access: Default::default(),
            destination,
            sources: OpaqueSources::default(),
        }]),
        ..Default::default()
    };
    let cut = OpaqueDestination::WritableReach(ReachBound {
        roots: vec![PortId(0)],
        region: ReachKind::Cell,
        types: vec![CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::String)],
    });
    let returning = Lane::Returning(Product::default());
    candidate.allocation_declaration = Some(Arc::new(AllocationDeclaration {
        ports: Box::new([EntryPort::Terminal(0)]),
        port_supports: [SupportId(0)].into(),
        support_count: 1,
        outcome_reach: [returning.clone(), Lane::Bottom],
        boundary: [
            vec![BoundaryComponent {
                supports: Box::new([SupportId(0)]),
                alternatives: vec![BoundaryWitness {
                    condition: returning,
                    post: post(cut),
                }],
            }],
            vec![],
        ],
        ..Default::default()
    }));
    let pending = candidate.clone();
    candidate.return_alias =
        FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            ports: vec![EntryPort::Terminal(0)],
            support_count: 1,
            success: Lane::Returning(
                Product::new(vec![Component {
                    support: SupportId(0),
                    alternatives: vec![post(OpaqueDestination::Location(OutputPort::Cell(
                        CellPort::Terminal(PortId(0)),
                    )))],
                }])
                .unwrap(),
            ),
            ..Default::default()
        }));
    module.executable.borrow_analysis = report;

    let published = PublishedBoundary::empty();
    let mut transaction = GeneratedFunctionTransaction::new(published.view());
    let request = transaction.register_requests([GeneratedRequestFacts {
        identity: provider.clone(),
        display_name: "writer".to_owned(),
        call_span: None,
    }])[0];
    transaction.enter(request);
    transaction.complete(
        request,
        pending.clone(),
        crate::compiler_frontend::module_compilation::GeneratedFunctionSidecar::new(
            provider.clone(),
            module,
        ),
        DiagnosticBag::new(),
    );
    let mut base = HirModule::new();
    let links = collect_module_function_link_facts(&base).unwrap();
    let model = ConvergenceModel::from_link_facts(&links, transaction.completed_link_facts());
    let graph = AllocationGraph::new(&base, &links, &transaction, &model);
    let owner = model
        .node_id(&ConvergenceNode::Generated(Box::new(provider.clone())))
        .unwrap();
    let error = publish_allocation_row(
        &mut base,
        &mut BorrowCheckReport::default(),
        &mut transaction,
        &model,
        &graph,
        AllocationFunction(owner, root),
    )
    .unwrap_err();
    assert!(
        error
            .message
            .contains("sealed terminal cut requires ABI endpoint evidence"),
        "{error:?}"
    );
    assert_eq!(transaction.summary(&provider), Some(&pending));
}

fn solve_fixture_metadata(
    fixture: &PreparedHirFixture,
    hir: &HirModule,
    report: &mut BorrowCheckReport,
) {
    stabilize_call_metadata(
        hir,
        &fixture.hir.type_environment,
        &fixture.packages,
        &fixture.paths,
        &fixture.strings,
        &fixture.type_projection(),
        report,
        None,
    )
    .expect("fixture metadata must converge");
}

#[test]
fn final_epoch_removes_stale_generated_store_in_both_orders() {
    for base_first in [true, false] {
        assert_generated_writer_delivery(base_first, WriterDelivery::RemoveStore);
    }
}

#[test]
fn outcome_only_receipt_reschedules_already_solved_callers() {
    assert_generated_writer_delivery(false, WriterDelivery::RemoveError);
}

#[test]
fn final_driver_delivers_a_generated_store_to_an_already_solved_consumer() {
    for base_first in [true, false] {
        assert_generated_writer_delivery(base_first, WriterDelivery::Widen);
    }
}

#[test]
fn first_generated_completion_copies_the_exact_provider_row() {
    for base_first in [true, false] {
        assert_generated_writer_delivery(base_first, WriterDelivery::First);
    }
}

#[test]
fn final_driver_defers_same_owner_and_stable_consumers_until_handoff_accepts() {
    let fixture = PreparedHirFixture::new(
        "provider |value {I32}, extra {I32}| -> {I32}:\n    return value\n;\n\
         local_relay |value {I32}, extra {I32}| -> {I32}:\n    return provider(value, extra)\n;\n\
         stable_relay |value {I32}, extra {I32}| -> {I32}:\n    return provider(value, extra)\n;\n",
    );
    let root = fixture_function(&fixture, "provider");
    let local = fixture_function(&fixture, "local_relay");
    let stable = fixture_function(&fixture, "stable_relay");
    let cold = cold_fixture_metadata(&fixture, &fixture.hir);
    let candidate = &cold.analysis.public_call_summaries[&root];
    let mut previous = candidate.clone();
    let FunctionReturnAliasSummary::Known(previous_facts) = &mut previous.return_alias else {
        panic!("the actual provider must have a solved allocation row");
    };
    assert!(previous_facts.success.can_return());
    previous_facts.success = Lane::Bottom;
    assert_eq!(
        validate_public_call_summary_transition(&previous, candidate).unwrap(),
        PublicCallSummaryTransition::Widened,
    );

    // Keep the same schema and all of the actual result transfer. The stale mirror differs
    // only in its legal claim that the provider may retain the extra allocation parameter.
    let mut stale = candidate.clone();
    let FunctionReturnAliasSummary::Known(stale_facts) = &mut stale.return_alias else {
        unreachable!();
    };
    assert!(!stale_facts.executed_may_retain(1));
    stale_facts.may_retain.push(1);
    assert_eq!(
        validate_public_call_summary_transition(candidate, &stale).unwrap(),
        PublicCallSummaryTransition::Widened,
    );

    let identity = generated_identity("provider");
    let target = CallTarget::Generated(Box::new(identity.clone()));
    let mut sidecar_hir = fixture.hir.hir_module.clone();
    sidecar_hir
        .functions
        .retain(|function| [root, local, stable].contains(&function.id));
    sidecar_hir.start_function = None;
    let provider_contract = sidecar_hir
        .functions
        .iter()
        .find(|function| function.id == root)
        .unwrap()
        .return_contract
        .clone();
    let stable_entry = sidecar_hir
        .functions
        .iter()
        .find(|function| function.id == stable)
        .unwrap()
        .entry;
    let call = sidecar_hir
        .blocks
        .iter_mut()
        .find(|block| block.id == stable_entry)
        .unwrap()
        .statements
        .iter_mut()
        .find_map(|statement| match &mut statement.kind {
            HirStatementKind::Call { target, .. } if *target == CallTarget::Local(root) => {
                Some(target)
            }
            _ => None,
        })
        .expect("stable relay must call the provider");
    *call = target.clone();
    sidecar_hir
        .call_result_contracts
        .insert(target, provider_contract);

    let mut base_hir = sidecar_hir.clone();
    base_hir.functions.retain(|function| function.id == stable);
    base_hir
        .generated_call_summaries
        .insert(identity.clone(), previous.clone());
    let base_links = collect_module_function_link_facts(&base_hir).unwrap();
    let mut settled_base =
        seed_call_summaries(&base_hir, &fixture.paths, &fixture.strings).unwrap();
    solve_fixture_metadata(&fixture, &base_hir, &mut settled_base);
    assert!(settled_base.metadata.pending().is_empty());

    sidecar_hir
        .function_ids_by_generated
        .insert(identity.clone(), root);
    let sidecar_links = collect_module_function_link_facts(&sidecar_hir).unwrap();
    for reject in [true, false] {
        let mirror_prior = if reject { &stale } else { &previous };
        let mut base = base_hir.clone();
        let mut base_report = settled_base.clone();
        let mut sidecar = test_module();
        sidecar.link_facts.functions = sidecar_links.clone();
        sidecar.link_facts.external_package_registry = Arc::clone(&fixture.packages);
        let executable = &mut sidecar.executable;
        executable.hir = sidecar_hir.clone();
        executable.type_environment = fixture.hir.type_environment.clone();
        executable
            .hir
            .generated_call_summaries
            .insert(identity.clone(), mirror_prior.clone());
        let mut provider_report =
            seed_call_summaries(&executable.hir, &fixture.paths, &fixture.strings).unwrap();
        solve_fixture_metadata(&fixture, &executable.hir, &mut provider_report);
        assert_eq!(
            &provider_report.analysis.public_call_summaries[&root],
            candidate
        );
        assert!(provider_report.metadata.pending().is_empty());
        let root_visits = provider_report.metadata.visit_count(root);
        let local_visits = provider_report.metadata.visit_count(local);
        let stable_visits = provider_report.metadata.visit_count(stable);
        let base_visits = base_report.metadata.visit_count(stable);
        provider_report
            .analysis
            .public_call_summaries
            .insert(root, previous.clone());
        provider_report.metadata.refresh_inputs([root]);
        executable.borrow_analysis = provider_report;

        let published = PublishedBoundary::empty();
        let mut transaction = GeneratedFunctionTransaction::new(published.view());
        let request = transaction.register_requests([GeneratedRequestFacts {
            identity: identity.clone(),
            display_name: "provider".to_owned(),
            call_span: None,
        }])[0];
        assert_eq!(
            transaction.enter(request),
            GeneratedRequestEntry::Materialise
        );
        transaction.complete(
            request,
            previous.clone(),
            crate::compiler_frontend::module_compilation::GeneratedFunctionSidecar::new(
                identity.clone(),
                sidecar,
            ),
            DiagnosticBag::new(),
        );
        let model =
            ConvergenceModel::from_link_facts(&base_links, transaction.completed_link_facts());
        let graph = AllocationGraph::new(&base, &base_links, &transaction, &model);
        let owner = model
            .node_id(&ConvergenceNode::Generated(Box::new(identity.clone())))
            .unwrap();
        let source = AllocationFunction(owner, root);
        assert!(
            graph
                .callers(source)
                .any(|caller| caller == AllocationFunction(owner, local))
        );
        // This stable self-module edge forces the driver to publish the root before batching
        // either same-owner consumer into its scope.
        assert!(
            graph
                .inputs(source)
                .any(|input| input.owner == owner && input.callers == [stable])
        );
        assert!(
            graph
                .inputs(source)
                .any(|input| input.owner == ConvergenceNodeId(0))
        );

        let result = drive_fixture_final_allocations(
            &fixture,
            &mut base,
            &mut transaction,
            &mut base_report,
            &model,
            &graph,
        );
        let executable = &transaction.sidecar(&identity).module.executable;
        let metadata = &executable.borrow_analysis.metadata;
        assert!(metadata.visit_count(root) > root_visits);
        if reject {
            let Err(PreparedFailure::Infrastructure(errors)) = result else {
                panic!("the stale mirror must reject the driver's handoff");
            };
            assert!(
                errors
                    .primary
                    .message
                    .contains("typed call postconditions narrowed")
            );
            assert_eq!(transaction.summary(&identity), Some(&previous));
            assert_eq!(base.generated_call_summaries[&identity], previous);
            assert_eq!(executable.hir.generated_call_summaries[&identity], stale);
            assert_eq!(metadata.visit_count(local), local_visits);
            assert_eq!(metadata.visit_count(stable), stable_visits);
            assert_eq!(base_report.metadata.visit_count(stable), base_visits);
        } else {
            result.expect("compatible mirrors must accept the handoff");
            assert_eq!(transaction.summary(&identity), Some(candidate));
            assert_eq!(base.generated_call_summaries[&identity], *candidate);
            assert_eq!(
                executable.hir.generated_call_summaries[&identity],
                *candidate
            );
            assert!(metadata.visit_count(local) > local_visits);
            assert!(metadata.visit_count(stable) > stable_visits);
            assert!(base_report.metadata.visit_count(stable) > base_visits);
        }
        assert!(metadata.pending().is_empty());
        assert!(base_report.metadata.pending().is_empty());
    }
}

enum WriterDelivery {
    First,
    RemoveStore,
    RemoveError,
    Widen,
}

fn without_family_stores(lane: &Lane) -> Lane {
    let mut retained = Lane::Bottom;
    lane.visit_compatible(
        crate::compiler_frontend::public_call_summary::typed::guard::ProjectionCongruence::empty(),
        |_| Ok::<_, std::convert::Infallible>(None),
        |guard, product| {
            let mut components = product.components().to_vec();
            for component in &mut components {
                component
                    .alternatives
                    .retain(|post| post.families.is_empty());
                if component.alternatives.is_empty() {
                    return Ok(());
                }
            }
            retained = retained.union(&Lane::guarded(
                Guard::new(guard.iter().copied()).unwrap(),
                Product::new(components).unwrap(),
            ));
            Ok(())
        },
    )
    .unwrap();
    retained
}

fn assert_generated_writer_delivery(base_first: bool, delivery: WriterDelivery) {
    let remove_store = matches!(delivery, WriterDelivery::RemoveStore);
    let widen = matches!(delivery, WriterDelivery::Widen);
    let first = matches!(delivery, WriterDelivery::First);
    let fixture = PreparedHirFixture::new(if first {
        "Holder = |items {I32}|\n\
         relay |holder ~Holder, source {I32}, count ~I32| -> I32:\n    return writer(~holder, source, ~count)\n;\n\
         writer |holder ~Holder, source {I32}, count ~I32| -> I32:\n    ~holder.items = source\n    ~count = 6\n    return 5\n;\n"
    } else if widen {
        "relay |rows ~{{I32}}, child {I32}, write Bool| -> I32:\n\
             return writer(~rows, child, write)\n;\n\
         writer |rows ~{{I32}}, child {I32}, write Bool| -> I32:\n\
             if write:\n        ~rows.push(child)\n    ;\n    return 5\n;\n"
    } else {
        "relay |rows ~{{I32}}, child {I32}| -> I32:\n    return writer(~rows, child)\n;\n\
         writer |rows ~{{I32}}, child {I32}| -> I32:\n    ~rows.push(child)\n    return 5\n;\n"
    });
    let relay = fixture_function(&fixture, "relay");
    let root = fixture_function(&fixture, "writer");
    let identity = generated_identity("writer");
    let target = CallTarget::Generated(Box::new(identity.clone()));
    let mut base = fixture.hir.hir_module.clone();
    let mut sidecar = test_module();
    let executable = &mut sidecar.executable;
    executable.hir = base.clone();
    executable
        .hir
        .functions
        .retain(|function| function.id == root);
    executable.hir.start_function = None;
    executable
        .hir
        .function_ids_by_generated
        .insert(identity.clone(), root);
    executable.type_environment = fixture.hir.type_environment.clone();

    base.functions.retain(|function| function.id != root);
    let call = base
        .blocks
        .iter_mut()
        .flat_map(|block| &mut block.statements)
        .find_map(|statement| match &mut statement.kind {
            HirStatementKind::Call { target, .. } if *target == CallTarget::Local(root) => {
                Some(target)
            }
            _ => None,
        })
        .expect("base relay calls the writer");
    *call = target.clone();
    base.call_result_contracts
        .insert(target, executable.hir.functions[0].return_contract.clone());

    if matches!(delivery, WriterDelivery::RemoveError) {
        let error = fixture
            .hir
            .type_environment
            .type_id_for_canonical_identity(&CanonicalTypeIdentity::Builtin(
                CanonicalBuiltinType::Error,
            ))
            .expect("the fixture has the builtin Error type");
        executable.hir.functions[0]
            .return_contract
            .ordinary_mut()
            .unwrap()
            .set_error(Some(error));
    }
    let base_links = collect_module_function_link_facts(&base).unwrap();
    sidecar.link_facts.external_package_registry = Arc::clone(&fixture.packages);
    sidecar.link_facts.functions = collect_module_function_link_facts(&executable.hir).unwrap();
    executable.borrow_analysis =
        seed_call_summaries(&executable.hir, &fixture.paths, &fixture.strings).unwrap();
    solve_fixture_metadata(&fixture, &executable.hir, &mut executable.borrow_analysis);
    let candidate = executable.borrow_analysis.analysis.public_call_summaries[&root].clone();
    let facts = candidate.return_alias.facts().unwrap();
    if first {
        assert!(facts.success.can_return());
        assert!(!facts.error.can_return());
        assert_eq!(facts.may_retain, [1]);
        assert!(
            facts
                .permissions
                .iter()
                .any(|access| matches!(access.target, PermissionTarget::Cell(_)))
        );
        let mut replacements = 0;
        let mut terminal_replacements = 0;
        facts.success.visit_compatible(
            crate::compiler_frontend::public_call_summary::typed::guard::ProjectionCongruence::empty(),
            |_| Ok::<_, std::convert::Infallible>(None),
            |_, product| {
                for post in product.components().iter().flat_map(|part| &part.alternatives) {
                    for (cell, edit) in &post.cells {
                        if let CellPort::Edge(ObjectRef::Entry(holder), CallField::Field(0)) = cell
                            && facts.ports[holder.0 as usize] == (EntryPort::Value {
                                parameter: 0, path: Box::new([]),
                            })
                            && let CellPost::Replace(values) = edit
                            && let [Some(value)] = values.as_slice()
                            && let ValueSource::Allocation(ObjectRef::Entry(source)) = value.source
                        {
                            assert_eq!(facts.ports[source.0 as usize], EntryPort::Value {
                                parameter: 1, path: Box::new([]),
                            });
                            replacements += 1;
                        } else if let CellPort::Terminal(port) = cell
                            && facts.ports[port.0 as usize] == EntryPort::Terminal(2)
                            && let CellPost::Replace(values) = edit
                            && let [Some(value)] = values.as_slice()
                        {
                            assert_eq!(value.source, ValueSource::Scalar(ScalarSource::Independent));
                            terminal_replacements += 1;
                        }
                    }
                }
                Ok(())
            }
        ).unwrap();
        assert_eq!(replacements, 1);
        assert_eq!(terminal_replacements, 1);
    } else {
        assert!(stores_parameter(facts, &facts.success, 0, 1));
    }
    let mut previous = candidate.clone();
    if first {
        previous.return_alias = FunctionReturnAliasSummary::Pending;
    }
    if widen {
        let FunctionReturnAliasSummary::Known(facts) = &mut previous.return_alias else {
            panic!("the cold provider is solved");
        };
        facts.success = without_family_stores(&facts.success);
        assert!(facts.success.can_return());
        assert!(!stores_parameter(facts, &facts.success, 0, 1));
        assert_eq!(
            validate_public_call_summary_transition(&previous, &candidate).unwrap(),
            PublicCallSummaryTransition::Widened,
        );
        executable
            .borrow_analysis
            .analysis
            .public_call_summaries
            .insert(root, previous.clone());
    }
    base.generated_call_summaries
        .insert(identity.clone(), previous.clone());
    // The provider's retained self-copy is latent: there is no executable edge to clear it.
    executable
        .hir
        .generated_call_summaries
        .insert(identity.clone(), previous.clone());
    let mut base_report = seed_call_summaries(&base, &fixture.paths, &fixture.strings).unwrap();
    if !first && (!widen || base_first) {
        solve_fixture_metadata(&fixture, &base, &mut base_report);
        let facts = base_report.analysis.public_call_summaries[&relay]
            .return_alias
            .facts()
            .unwrap();
        assert!(facts.success.can_return());
        assert_eq!(stores_parameter(facts, &facts.success, 0, 1), !widen);
    }

    let published = PublishedBoundary::empty();
    let mut transaction = GeneratedFunctionTransaction::new(published.view());
    let request = transaction.register_requests([GeneratedRequestFacts {
        identity: identity.clone(),
        display_name: "writer".to_owned(),
        call_span: None,
    }])[0];
    assert_eq!(
        transaction.enter(request),
        GeneratedRequestEntry::Materialise
    );
    transaction.complete(
        request,
        previous,
        crate::compiler_frontend::module_compilation::GeneratedFunctionSidecar::new(
            identity.clone(),
            sidecar,
        ),
        DiagnosticBag::new(),
    );
    if first {
        let mirror = generated_identity("mirror");
        let request = transaction.register_requests([GeneratedRequestFacts {
            identity: mirror.clone(),
            display_name: "mirror".to_owned(),
            call_span: None,
        }])[0];
        let mirror_summary = base_report.analysis.public_call_summaries[&relay].clone();
        let mut sidecar = test_sidecar(mirror.clone(), mirror_summary.clone());
        sidecar.module.link_facts.functions = base_links.clone();
        let executable = &mut sidecar.module.executable;
        executable.hir = base.clone();
        executable
            .hir
            .function_ids_by_generated
            .insert(mirror.clone(), relay);
        executable.borrow_analysis = base_report.clone();
        transaction.enter(request);
        transaction.complete(request, mirror_summary, sidecar, DiagnosticBag::new());
        if base_first {
            // Force the later notification to requeue a caller already settled at bottom.
            solve_fixture_metadata(&fixture, &base, &mut base_report);
        }
        let model =
            ConvergenceModel::from_link_facts(&base_links, transaction.completed_link_facts());
        let graph = AllocationGraph::new(&base, &base_links, &transaction, &model);
        let owner = model
            .node_id(&ConvergenceNode::Generated(Box::new(identity.clone())))
            .unwrap();
        let source = AllocationFunction(owner, root);
        assert_eq!(graph.inputs(source).count(), 2);
        assert!(candidate.allocation_declaration.is_none());
        publish_allocation_row(
            &mut base,
            &mut base_report,
            &mut transaction,
            &model,
            &graph,
            source,
        )
        .expect("the first extracted row is admitted before publishing");
        assert_eq!(transaction.summary(&identity), Some(&candidate));
        assert_eq!(base.generated_call_summaries[&identity], candidate);
        let mirror = &transaction.sidecar(&mirror).module.executable;
        assert_eq!(mirror.hir.generated_call_summaries[&identity], candidate);
        assert!(base_report.metadata.pending().contains(&relay));
        assert!(mirror.borrow_analysis.metadata.pending().contains(&relay));
        return;
    }
    let model = ConvergenceModel::from_link_facts(&base_links, transaction.completed_link_facts());
    let old_graph = AllocationGraph::new(&base, &base_links, &transaction, &model);
    if widen {
        transaction
            .sidecar_mut(&identity)
            .module
            .executable
            .borrow_analysis
            .metadata
            .refresh_inputs([root]);
        let visits = base_report.metadata.visit_count(relay);
        drive_fixture_final_allocations(
            &fixture,
            &mut base,
            &mut transaction,
            &mut base_report,
            &model,
            &old_graph,
        )
        .expect("the final allocation graph must converge through its production scheduler");
        assert_eq!(transaction.summary(&identity), Some(&candidate));
        assert_eq!(
            base.generated_call_summaries[&identity].return_alias,
            candidate.return_alias
        );
        assert!(base_report.metadata.visit_count(relay) > visits);
        let facts = base_report.analysis.public_call_summaries[&relay]
            .return_alias
            .facts()
            .unwrap();
        assert!(stores_parameter(facts, &facts.success, 0, 1));
        let cold = cold_fixture_metadata(&fixture, &base);
        assert_eq!(
            base_report.analysis.public_call_summaries,
            cold.analysis.public_call_summaries
        );
        assert!(
            base_report
                .metadata
                .has_same_canonical_schema(&cold.metadata, relay)
        );
        return;
    }

    let sidecar = &mut transaction.sidecar_mut(&identity).module;
    let hir = &mut sidecar.executable.hir;
    let mut receipt = PrivateFailureLaneReceipt::default();
    // Hand the driver the changed owner for this edited HIR. The real installer controls
    // independently pin outcome classification and split/handler routing.
    if remove_store {
        let (block, position) = hir
            .blocks
            .iter_mut()
            .find_map(|block| {
                let position = block.statements.iter().position(|statement| {
                    matches!(
                        statement.kind,
                        HirStatementKind::Call {
                            target: CallTarget::External(
                                ExternalFunctionId::CollectionPushGrowable
                            ),
                            ..
                        }
                    )
                })?;
                Some((block, position))
            })
            .expect("the solved writer has a collection store to remove");
        receipt
            .producer_splits
            .insert((root, block.statements.remove(position).id));
    } else {
        hir.functions[0]
            .return_contract
            .ordinary_mut()
            .unwrap()
            .set_error(None);
        receipt.outcome_changes.insert(root);
    }
    receipt.block_remap = hir.compact_block_ids();
    receipt.link_facts_need_refresh = true;
    sidecar.link_facts.functions = collect_module_function_link_facts(hir).unwrap();
    let final_graph = AllocationGraph::new(&base, &base_links, &transaction, &model);
    let receipts = [
        PrivateFailureLaneReceipt {
            block_remap: base.compact_block_ids(),
            ..Default::default()
        },
        receipt,
    ];
    reset_final_call_metadata(
        &mut base,
        &mut transaction,
        &mut base_report,
        &model,
        &old_graph,
        &final_graph,
        &receipts,
    );
    for summary in [
        transaction.summary(&identity).unwrap(),
        &base.generated_call_summaries[&identity],
        &base_report.analysis.public_call_summaries[&relay],
        generated_root_summary(&identity, &transaction.sidecar(&identity).module),
        &transaction
            .sidecar(&identity)
            .module
            .executable
            .hir
            .generated_call_summaries[&identity],
    ] {
        assert_eq!(summary.return_alias, FunctionReturnAliasSummary::Pending);
    }
    assert!(base_report.metadata.pending().contains(&relay));

    if base_first {
        // Settle the caller at bottom first so only the real stable notification can requeue it.
        solve_fixture_metadata(&fixture, &base, &mut base_report);
        let facts = base_report.analysis.public_call_summaries[&relay]
            .return_alias
            .facts()
            .unwrap();
        assert!(facts.is_transfer_bottom());
    }
    drive_fixture_final_allocations(
        &fixture,
        &mut base,
        &mut transaction,
        &mut base_report,
        &model,
        &final_graph,
    )
    .expect("the final allocation graph must converge through its production scheduler");

    let sidecar = &transaction.sidecar(&identity).module.executable;
    let root_summary = &sidecar.borrow_analysis.analysis.public_call_summaries[&root];
    let facts = root_summary.return_alias.facts().unwrap();
    assert!(facts.success.can_return());
    assert_eq!(stores_parameter(facts, &facts.success, 0, 1), !remove_store);
    assert_eq!(
        sidecar.borrow_analysis.analysis.public_call_summaries,
        cold_fixture_metadata(&fixture, &sidecar.hir)
            .analysis
            .public_call_summaries
    );
    assert_eq!(transaction.summary(&identity), Some(root_summary));
    assert_eq!(
        base.generated_call_summaries[&identity].return_alias,
        root_summary.return_alias,
    );
    let cold = cold_fixture_metadata(&fixture, &base);
    assert_eq!(
        base_report.analysis.public_call_summaries,
        cold.analysis.public_call_summaries
    );
    assert!(
        base_report
            .metadata
            .has_same_canonical_schema(&cold.metadata, relay)
    );
}

fn drive_fixture_final_allocations(
    fixture: &PreparedHirFixture,
    base: &mut HirModule,
    transaction: &mut GeneratedFunctionTransaction<'_>,
    base_report: &mut BorrowCheckReport,
    model: &ConvergenceModel,
    graph: &AllocationGraph,
) -> Result<(), PreparedFailure> {
    let directives = StyleDirectiveRegistry::built_ins();
    let sources = Arc::new(SourceDatabase::empty());
    let mut compiler = CompilerFrontend::new(
        Default::default(),
        fixture.strings.clone(),
        fixture.paths.fork_source().fork_for_module(),
        &directives,
        &fixture.packages,
        None,
        &sources,
    );
    stabilize_final_call_metadata(
        &mut compiler,
        base,
        &fixture.hir.type_environment,
        transaction,
        base_report,
        &mut DiagnosticBag::new(),
        model,
        graph,
        &fixture.type_projection(),
        #[cfg(feature = "timers")]
        None,
    )
}

fn final_entry_fixture() -> (PreparedHirFixture, BorrowCheckReport) {
    let mut fixture = PreparedHirFixture::new("value = \"plain\"\n~[:[value]]\n");
    let mut report = seed_call_summaries(&fixture.hir, &fixture.paths, &fixture.strings).unwrap();
    infer_builtin_failure_summaries(&fixture.hir, &mut report);
    let receipt = install_private_failure_lanes(
        &mut fixture.hir.hir_module,
        &report,
        &mut fixture.hir.type_environment,
        &fixture.packages,
    )
    .unwrap();
    assert_eq!(
        receipt.outcome_changes,
        FxHashSet::from_iter([fixture.hir.start_function.unwrap()])
    );
    (fixture, report)
}

fn apply_clean_install(fixture: &mut PreparedHirFixture, report: &mut BorrowCheckReport) {
    let links = collect_module_function_link_facts(&fixture.hir).unwrap();
    let published = PublishedBoundary::empty();
    let mut transaction = GeneratedFunctionTransaction::new(published.view());
    let model = ConvergenceModel::from_link_facts(&links, []);
    let old_graph = AllocationGraph::new(&fixture.hir, &links, &transaction, &model);
    let receipt = install_private_failure_lanes(
        &mut fixture.hir.hir_module,
        report,
        &mut fixture.hir.type_environment,
        &fixture.packages,
    )
    .unwrap();
    assert!(receipt.outcome_changes.is_empty());
    assert!(receipt.producer_splits.is_empty());
    assert!(receipt.newly_executable_handlers.is_empty());
    assert!(receipt.implicit_failure_retargets.is_empty());
    assert!(!receipt.link_facts_need_refresh);
    let final_graph = AllocationGraph::new(&fixture.hir, &links, &transaction, &model);
    reset_final_call_metadata(
        &mut fixture.hir.hir_module,
        &mut transaction,
        report,
        &model,
        &old_graph,
        &final_graph,
        &[receipt],
    );
}

#[test]
fn clean_install_queues_no_work_for_settled_metadata() {
    let (mut fixture, mut report) = final_entry_fixture();
    solve_fixture_metadata(&fixture, &fixture.hir, &mut report);
    let start = fixture.hir.start_function.unwrap();
    let settled = report.analysis.public_call_summaries.clone();
    assert_eq!(report.metadata.visit_count(start), 1);
    apply_clean_install(&mut fixture, &mut report);
    assert!(report.metadata.pending().is_empty());
    solve_fixture_metadata(&fixture, &fixture.hir, &mut report);
    assert_eq!(report.metadata.visit_count(start), 1);
    assert_eq!(report.analysis.public_call_summaries, settled);
}

#[test]
fn clean_install_still_solves_pending_final_bodies_once() {
    let (mut fixture, mut report) = final_entry_fixture();
    let start = fixture.hir.start_function.unwrap();
    assert_eq!(report.metadata.visit_count(start), 0);
    assert_eq!(
        report.analysis.public_call_summaries[&start].return_alias,
        FunctionReturnAliasSummary::Pending
    );
    apply_clean_install(&mut fixture, &mut report);
    assert_eq!(report.metadata.pending(), &FxHashSet::from_iter([start]));
    solve_fixture_metadata(&fixture, &fixture.hir, &mut report);
    assert!(report.metadata.pending().is_empty());
    assert_eq!(report.metadata.visit_count(start), 1);
    assert_eq!(
        report.analysis.public_call_summaries,
        cold_fixture_metadata(&fixture, &fixture.hir)
            .analysis
            .public_call_summaries
    );
}
