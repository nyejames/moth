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
    guard::Guard,
    lane::{Lane, Product},
};
use crate::compiler_frontend::public_call_summary::{
    FunctionReturnAliasSummary, PublicCallSummaryTransition,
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
    let fixture = PreparedHirFixture::new(if widen {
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
    assert!(stores_parameter(facts, &facts.success, 0, 1));
    let mut previous = candidate.clone();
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
    if !widen || base_first {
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
