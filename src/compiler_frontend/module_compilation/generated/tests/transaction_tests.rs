//! Focused tests for the per-module generated-function transaction.
//!
//! WHAT: request registration, deduplication against already published work, boundary isolation
//!       and the diagnostic facts one request record owns.
//! WHY: reaching a module's generated fixed point is compiler semantics. Publication behaviour
//!      belongs to the build-owned boundary store and is tested there.

use super::*;
use crate::compiler_frontend::module_compilation::generated::test_fixtures::{
    PublishedBoundary, assert_compiler_bug, facts, generated_identity, summary, test_sidecar,
};
use crate::compiler_frontend::public_call_summary::typed::{
    EntryPort, PortId, TypedCallAllocationFacts,
    guard::{Guard, Predicate},
    lane::{Lane, Product},
};
use crate::compiler_frontend::public_call_summary::{
    FunctionReturnAliasSummary, PublicCallMutationEffect, PublicCallParameterAccess,
    PublicCallParameterSummary,
};
use crate::compiler_frontend::source::{ExtendedSpanBuilder, LocalSpan, SourceId, SourceSpan};
use rustc_hash::FxHashSet;
use std::sync::Arc;

#[test]
fn registration_sorts_and_deduplicates_stable_identities_before_assigning_dense_ids() {
    let alpha = generated_identity("alpha");
    let beta = generated_identity("beta");
    let known = PublishedBoundary::empty();
    let mut transaction = GeneratedFunctionTransaction::new(known.view());

    let ids = transaction.register_requests([
        facts("beta"),
        facts("alpha"),
        GeneratedRequestFacts {
            identity: beta,
            display_name: "beta".to_owned(),
            call_span: None,
        },
    ]);

    assert_eq!(ids, vec![GeneratedRequestId(0), GeneratedRequestId(1)]);
    assert_eq!(transaction.identity(ids[0]), &alpha);
    assert_eq!(transaction.records.len(), 2);
}

#[test]
fn repeated_request_registration_keeps_one_identity_state_record() {
    let known = PublishedBoundary::empty();
    let mut transaction = GeneratedFunctionTransaction::new(known.view());
    let parent_id = transaction.register_requests([facts("parent"), facts("parent")])[0];

    let child_ids = transaction.register_requests([facts("child"), facts("child"), facts("child")]);
    transaction.register_requests([facts("child")]);

    assert_eq!(child_ids.len(), 1);
    assert_eq!(parent_id, GeneratedRequestId(0));
    assert_eq!(child_ids[0], GeneratedRequestId(1));
    assert_eq!(transaction.records.len(), 2);
}

#[test]
fn completed_boundary_summary_suppresses_rematerialisation() {
    let identity = generated_identity("known");
    let expected = summary();
    let known = PublishedBoundary::with(identity.clone(), expected.clone());
    let mut transaction = GeneratedFunctionTransaction::new(known.view());

    let ids = transaction.register_requests([facts("known")]);

    assert!(ids.is_empty());
    assert_eq!(transaction.summary(&identity), Some(&expected));
    let (delta, warnings) = transaction.finish();
    assert!(delta.records().is_empty());
    assert!(warnings.is_empty());
}

#[test]
fn completed_sidecars_publish_only_after_structural_freeze() {
    for frozen in [false, true] {
        let known = PublishedBoundary::empty();
        let mut transaction = GeneratedFunctionTransaction::new(known.view());
        let identity = generated_identity("ready");
        let request_id = transaction.register_requests([facts("ready")])[0];
        assert_eq!(
            transaction.enter(request_id),
            GeneratedRequestEntry::Materialise
        );
        let mut sidecar = test_sidecar(identity, summary());
        if frozen {
            sidecar.module.executable.hir.expressions.freeze();
        }
        transaction.complete(request_id, summary(), sidecar, Default::default());

        // A complete semantic record is still unpublished while its graph can grow.
        if frozen {
            let (delta, _warnings) = transaction.finish();
            assert_eq!(delta.records().len(), 1);
        } else {
            assert_compiler_bug(
                crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly,
                "Generated transaction cannot publish a growing HIR expression store",
                || transaction.finish(),
            );
        }
    }
}

#[test]
fn a_transaction_allocates_only_new_records() {
    let known_identity = generated_identity("known");
    let known = PublishedBoundary::with(known_identity, summary());
    let mut transaction = GeneratedFunctionTransaction::new(known.view());

    let known_ids = transaction.register_requests([facts("known")]);
    assert!(known_ids.is_empty());
    assert_eq!(
        transaction.records.len(),
        0,
        "an already published identity registers no request"
    );

    let new_ids = transaction.register_requests([facts("new")]);
    assert_eq!(new_ids.len(), 1);
    assert_eq!(
        transaction.records.len(),
        1,
        "a transaction owns only its new delta"
    );
}

#[test]
fn request_records_own_diagnostic_facts() {
    let known = PublishedBoundary::empty();
    let mut transaction = GeneratedFunctionTransaction::new(known.view());
    let mut span_builder = ExtendedSpanBuilder::new();
    let local_span = LocalSpan::exact(10, 7, &mut span_builder).unwrap();
    let first = FrozenIdentityHandle::new();
    let other = FrozenIdentityHandle::new();
    let span = SourceSpan::new(SourceId::from_index(3), local_span);
    let ids = transaction.register_requests([GeneratedRequestFacts {
        identity: generated_identity("make"),
        display_name: "make".to_owned(),
        call_span: Some((span, &first)),
    }]);
    transaction.register_requests([GeneratedRequestFacts {
        identity: generated_identity("make"),
        display_name: "alias".to_owned(),
        call_span: Some((span, &other)),
    }]);

    let (display_name, call_span) = transaction.request_facts(ids[0]);
    assert_eq!(display_name, "make");
    assert_eq!(call_span, Some((span, &first)));
}

#[test]
fn a_transaction_does_not_suppress_requests_known_only_in_another_boundary() {
    let identity = generated_identity("shared");
    let other_boundary = PublishedBoundary::with(identity.clone(), summary());
    let local_boundary = PublishedBoundary::empty();
    let mut local_transaction = GeneratedFunctionTransaction::new(local_boundary.view());

    let ids = local_transaction.register_requests([facts("shared")]);

    assert_eq!(
        ids.len(),
        1,
        "an identity completed in another boundary must still materialise locally"
    );
    assert!(local_transaction.summary(&identity).is_none());
    assert!(other_boundary.view().summary(&identity).is_some());
}

#[test]
fn transaction_summary_lookup_stays_inside_its_own_boundary() {
    let identity = generated_identity("shared");
    let first_summary = summary();
    let mut second_summary = summary();
    second_summary.parameters.push(
        crate::compiler_frontend::public_call_summary::PublicCallParameterSummary {
            access:
                crate::compiler_frontend::public_call_summary::PublicCallParameterAccess::Shared,
            mutation:
                crate::compiler_frontend::public_call_summary::PublicCallMutationEffect::NoWrite,
        },
    );
    let first_boundary = PublishedBoundary::with(identity.clone(), first_summary.clone());
    let second_boundary = PublishedBoundary::with(identity.clone(), second_summary.clone());

    let first_transaction = GeneratedFunctionTransaction::new(first_boundary.view());
    let second_transaction = GeneratedFunctionTransaction::new(second_boundary.view());

    assert_eq!(first_transaction.summary(&identity), Some(&first_summary));
    assert_eq!(second_transaction.summary(&identity), Some(&second_summary));
    assert_ne!(
        first_transaction.summary(&identity),
        second_transaction.summary(&identity),
        "equal identities in unrelated boundaries must not share summaries"
    );
}

#[test]
fn graph_epoch_reset_clears_only_dirty_unpublished_root_payloads() {
    let published = generated_identity("published");
    let dirty = generated_identity("dirty");
    let clean = generated_identity("clean");
    let seed = PublicCallSummary {
        parameters: vec![PublicCallParameterSummary {
            access: PublicCallParameterAccess::Mutable,
            mutation: PublicCallMutationEffect::NoWrite,
        }],
        return_alias: FunctionReturnAliasSummary::Pending,
        escapes_builtin_failure: true,
        uses_fast_semantics: true,
        may_trap: true,
        may_fail: true,
        may_suspend: false,
    };
    let mut solved = seed.clone();
    solved.parameters[0].mutation = PublicCallMutationEffect::Writes;
    solved.return_alias = FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
        ports: vec![EntryPort::Terminal(0)],
        success: Lane::guarded(
            Guard::new([(Predicate::Writable(PortId(0)), true)]).unwrap(),
            Product::default(),
        ),
        error: Lane::Returning(Product::default()),
        may_retain: vec![0],
        ..Default::default()
    }));
    let known = PublishedBoundary::with(published.clone(), solved.clone());
    let mut transaction = GeneratedFunctionTransaction::new(known.view());
    for (identity, name) in [(&dirty, "dirty"), (&clean, "clean")] {
        let request = transaction.register_requests([facts(name)])[0];
        assert_eq!(
            transaction.enter(request),
            GeneratedRequestEntry::Materialise
        );
        transaction.complete(
            request,
            solved.clone(),
            test_sidecar(identity.clone(), solved.clone()),
            Default::default(),
        );
    }

    transaction.reset_graph_payloads([&dirty]);

    assert_eq!(transaction.summary(&dirty), Some(&seed));
    assert_eq!(transaction.summary(&clean), Some(&solved));
    assert_eq!(transaction.summary(&published), Some(&solved));
}

#[test]
fn failed_completion_discards_earlier_unpublished_work_and_preserves_published_work() {
    let published_identity = generated_identity("published");
    let published_summary = summary();
    let published_sidecar = test_sidecar(published_identity.clone(), published_summary.clone());
    let published_registry = Arc::downgrade(
        &published_sidecar
            .module
            .link_facts
            .external_package_registry,
    );
    let known = PublishedBoundary::with_sidecar(
        published_identity.clone(),
        published_summary.clone(),
        published_sidecar,
    );
    let mut transaction = GeneratedFunctionTransaction::new(known.view());
    let first_identity = generated_identity("first");
    let first_request = transaction.register_requests([facts("first")])[0];
    assert_eq!(
        transaction.enter(first_request),
        GeneratedRequestEntry::Materialise,
    );
    let first_sidecar = test_sidecar(first_identity.clone(), summary());
    let unpublished_registry =
        Arc::downgrade(&first_sidecar.module.link_facts.external_package_registry);
    transaction.complete(first_request, summary(), first_sidecar, Default::default());
    assert_eq!(
        transaction.enter(first_request),
        GeneratedRequestEntry::Complete,
    );

    let later_request = transaction.register_requests([facts("later")])[0];
    assert_eq!(
        transaction.enter(later_request),
        GeneratedRequestEntry::Materialise,
    );
    let foreign_identity = generated_identity("foreign");
    assert_compiler_bug(
        crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly,
        "Generated sidecar identity disagrees with its request",
        || {
            transaction.complete(
                later_request,
                summary(),
                test_sidecar(foreign_identity, summary()),
                Default::default(),
            )
        },
    );
    let later_identity = transaction.identity(later_request).clone();
    assert_compiler_bug(
        crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly,
        &format!(
            "Generated transaction stopped before request {:?} completed",
            later_identity
        ),
        || transaction.finish(),
    );

    assert!(unpublished_registry.upgrade().is_none());
    assert!(published_registry.upgrade().is_some());
    assert_eq!(
        known.view().summary(&published_identity),
        Some(&published_summary)
    );
    assert!(!known.view().contains(&first_identity));
}

#[test]
fn pruning_sidecars_rebuilds_request_and_completion_ids() {
    let known = PublishedBoundary::empty();
    let mut transaction = GeneratedFunctionTransaction::new(known.view());
    let discarded = generated_identity("discarded");
    let retained = generated_identity("retained");
    let request_ids = transaction.register_requests([facts("discarded"), facts("retained")]);

    for request_id in request_ids {
        let identity = transaction.identity(request_id).clone();
        assert_eq!(
            transaction.enter(request_id),
            GeneratedRequestEntry::Materialise
        );
        let mut sidecar = test_sidecar(identity.clone(), summary());
        sidecar.module.executable.hir.expressions.freeze();
        transaction.complete(request_id, summary(), sidecar, Default::default());
    }

    let reachable = FxHashSet::from_iter([retained.clone()]);
    transaction.retain_reachable_sidecars(&reachable);

    assert_eq!(transaction.records.len(), 1);
    assert_eq!(transaction.completed_records.len(), 1);
    assert!(!transaction.ids_by_identity.contains_key(&discarded));
    assert!(!transaction.completed_by_identity.contains_key(&discarded));
    assert_eq!(
        transaction.ids_by_identity.get(&retained),
        Some(&GeneratedRequestId(0))
    );
    assert_eq!(
        transaction
            .completed_by_identity
            .get(&retained)
            .map(|id| id.index()),
        Some(0)
    );
    assert_eq!(
        transaction.request_facts(GeneratedRequestId(0)).0,
        "retained"
    );
    assert!(transaction.summary(&discarded).is_none());
    let retained_summary = summary();
    assert_eq!(transaction.summary(&retained), Some(&retained_summary));

    let (delta, warnings) = transaction.finish();
    assert_eq!(delta.records().len(), 1);
    assert_eq!(warnings.len(), 1);
    assert_eq!(delta.records()[0].identity, retained);
}
