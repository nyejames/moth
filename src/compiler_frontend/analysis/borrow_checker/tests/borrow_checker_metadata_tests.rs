//! Borrow metadata traversal regression tests.
//!
//! WHAT: checks that assertion-message expressions contribute their local loads to terminator
//!       metadata.
//! WHY: the message is a runtime expression whose loads must contribute to terminal liveness.

use crate::compiler_frontend::analysis::borrow_checker::{
    BorrowCheckReport, check_borrows, check_borrows_attributed, seed_call_summaries,
    stabilize_call_metadata, summarize_call_allocations_with_projection,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailureKind;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::expression_store::HirExpressionStore;
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId, LocalId, RegionId};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::private_failure_lane::install_private_failure_lanes;
use crate::compiler_frontend::hir::statements::{HirStatementKind, HirWriteTarget};
use crate::compiler_frontend::hir::terminators::{
    HirAssertionMessageEvaluation, HirFallibleOperation, HirTerminator,
};
use crate::compiler_frontend::module_compilation::generated::infer_builtin_failure_summaries;
use crate::compiler_frontend::public_call_summary::typed::{
    CellPort, CellPost, Component, Coverage, EntryPort, Lane, Literal, ObjectRef, PathAccess,
    PortId, Post, Product, ScalarSource, SupportId, TypedCallAllocationFacts, ValueRef,
    ValueSource,
};
use crate::compiler_frontend::public_call_summary::{
    CallField, FunctionReturnAliasSummary, PublicCallMutationEffect, PublicCallSummaryTransition,
    validate_public_call_summary_transition,
};
use crate::compiler_frontend::semantic_identity::{
    GeneratedDeclarationIdentity, GeneratedFunctionIdentity, ModulePrivateExecutableCategory,
    ModulePrivateExecutableIdentity, ModuleRootRole, StableModuleOriginIdentity,
    StablePackageIdentity,
};
use crate::compiler_frontend::tests::borrow_fixture_support::assert_infrastructure_error_contains;
use crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture;
use rustc_hash::FxHashSet;

#[test]
fn assertion_failure_message_contributes_loaded_local_metadata() {
    let mut expressions = HirExpressionStore::default();
    let message = crate::compiler_frontend::tests::hir_fixture_support::expression(
        HirExpressionKind::Load(HirPlace::local(LocalId(7))),
        builtin_type_ids::STRING,
        RegionId(0),
        ValueKind::RValue,
        &mut expressions,
    );
    let terminator = HirTerminator::AssertFailure {
        message,
        message_evaluation: HirAssertionMessageEvaluation::Runtime,
    };
    let mut loaded_locals = FxHashSet::default();

    super::collect_terminator_loaded_locals(&expressions, &terminator, &mut |local| {
        loaded_locals.insert(local);
    });

    assert_eq!(loaded_locals, FxHashSet::from_iter([LocalId(7)]));
}

fn generated(name: &str) -> GeneratedFunctionIdentity {
    GeneratedFunctionIdentity::new(
        GeneratedDeclarationIdentity::ModulePrivate(ModulePrivateExecutableIdentity::new(
            StableModuleOriginIdentity::from_portable_path(
                StablePackageIdentity::project_local("borrow-metadata-tests"),
                "main".to_owned(),
                ModuleRootRole::Normal,
            ),
            "@entry.moth".to_owned(),
            ModulePrivateExecutableCategory::GenericFunction,
            name.to_owned(),
            None,
        )),
        Box::new([]),
        Box::new([]),
    )
}

fn function(fixture: &PreparedHirFixture, name: &str) -> FunctionId {
    fixture
        .hir
        .functions
        .iter()
        .find(|function| {
            fixture.hir.side_table.resolve_function_name(
                function.id,
                &fixture.paths,
                &fixture.strings,
            ) == Some(name)
        })
        .expect("fixture function")
        .id
}

fn seed(fixture: &PreparedHirFixture) -> BorrowCheckReport {
    seed_call_summaries(&fixture.hir, &fixture.paths, &fixture.strings)
        .expect("fixture declarations should seed")
}

fn stabilize(fixture: &PreparedHirFixture, report: &mut BorrowCheckReport) {
    stabilize_call_metadata(
        &fixture.hir,
        &fixture.hir.type_environment,
        &fixture.packages,
        &fixture.paths,
        &fixture.strings,
        &fixture.type_projection(),
        report,
        None,
    )
    .expect("exact metadata work should converge");
}

fn cold(fixture: &PreparedHirFixture) -> BorrowCheckReport {
    summarize_call_allocations_with_projection(
        &fixture.hir,
        &fixture.hir.type_environment,
        &fixture.packages,
        &fixture.paths,
        &fixture.strings,
        &fixture.type_projection(),
    )
    .expect("cold comparator should converge")
}

#[test]
fn exact_metadata_rebuilds_after_real_remap_and_call_edit() {
    let mut fixture = PreparedHirFixture::new(
        "leaf || -> I32:\n    return 7\n;\n\
         other_leaf || -> I32:\n    return 8\n;\n\
         caller || -> I32:\n    return leaf()\n;\n",
    );
    let leaf = function(&fixture, "leaf");
    let other = function(&fixture, "other_leaf");
    let caller = function(&fixture, "caller");
    let mut unused = fixture.hir.blocks[0].clone();
    unused.id = BlockId(fixture.hir.blocks.len() as u32);
    fixture.hir.blocks.insert(0, unused);
    fixture.hir.compact_block_ids();
    let mut report = seed(&fixture);
    assert!(report.metadata.pending().contains(&caller));
    stabilize(&fixture, &mut report);
    assert_eq!(report.metadata.visits[&caller], 1);
    let leaf_summary = report.analysis.public_call_summaries[&leaf].clone();
    let old_entry = report.metadata.bodies[&caller]
        .schema
        .as_ref()
        .unwrap()
        .entry;
    assert_eq!(report.metadata.callers[&leaf].len(), 1);

    fixture.hir.blocks.remove(0);
    let remap = fixture.hir.compact_block_ids();
    assert_ne!(remap.get(old_entry), Some(old_entry));
    report.metadata.apply_block_remap(&remap);
    assert!(report.metadata.pending().is_empty());
    stabilize(&fixture, &mut report);
    assert!(report.metadata.visits.is_empty());
    let body = &report.metadata.bodies[&caller];
    assert_eq!(
        body.schema.as_ref().unwrap().entry,
        remap.get(old_entry).unwrap()
    );
    assert_eq!(body.indexed_revision, Some(body.revision));
    assert_eq!(report.analysis.public_call_summaries[&leaf], leaf_summary);

    let target = fixture
        .hir
        .blocks
        .iter_mut()
        .flat_map(|block| &mut block.statements)
        .find_map(|statement| match &mut statement.kind {
            HirStatementKind::Call { target, .. } if *target == CallTarget::Local(leaf) => {
                Some(target)
            }
            _ => None,
        })
        .expect("caller has a local call");
    *target = CallTarget::Local(other);
    let revision = report.metadata.bodies[&caller].revision;
    report.metadata.enqueue([caller, caller]);
    assert_eq!(report.metadata.pending(), &FxHashSet::from_iter([caller]));
    assert_eq!(report.metadata.bodies[&caller].revision, revision);
    report.invalidate_call_metadata([caller]);
    assert_eq!(report.metadata.bodies[&caller].revision, revision + 1);
    assert!(!report.metadata.indices.contains_key(&caller));
    assert!(!report.metadata.callers.contains_key(&leaf));
    assert_eq!(
        report.analysis.public_call_summaries[&caller].return_alias,
        FunctionReturnAliasSummary::Pending
    );
    stabilize(&fixture, &mut report);
    assert!(report.metadata.pending().is_empty());
    assert_eq!(report.metadata.visits[&caller], 1);
    assert_eq!(report.metadata.callers[&other].len(), 1);
    assert_eq!(
        report.analysis.public_call_summaries,
        cold(&fixture).analysis.public_call_summaries
    );
}

#[test]
fn inferred_failure_and_allocation_survive_validation_of_a_generated_root() {
    let mut fixture =
        PreparedHirFixture::new("failer || -> I32:\n    value ~I32 = 2\n    return value * 2\n;\n");
    let root = function(&fixture, "failer");
    let identity = generated("failer");
    fixture
        .hir
        .function_ids_by_generated
        .insert(identity.clone(), root);
    assert!(
        fixture
            .hir
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .any(|statement| {
                matches!(
                    statement.kind,
                    HirStatementKind::NumericOp {
                        failure_mode:
                            crate::compiler_frontend::hir::numeric::NumericFailureMode::Trap,
                        ..
                    }
                )
            })
    );
    let mut report = seed(&fixture);
    assert!(report.metadata.pending().contains(&root));
    assert_eq!(
        report.analysis.public_call_summaries[&root].return_alias,
        FunctionReturnAliasSummary::Pending
    );

    infer_builtin_failure_summaries(&fixture.hir, &mut report);
    assert!(report.analysis.public_call_summaries[&root].escapes_builtin_failure);
    let receipt = install_private_failure_lanes(
        &mut fixture.hir.hir_module,
        &report,
        &mut fixture.hir.type_environment,
        &fixture.packages,
    )
    .expect("inferred private lane should install");
    assert!(receipt.outcome_changes.contains(&root));
    assert!(receipt.producer_splits.iter().any(|&(id, _)| id == root));
    report.invalidate_call_metadata([root]);
    report.metadata.apply_block_remap(&receipt.block_remap);
    stabilize(&fixture, &mut report);

    let generated_root = fixture.hir.function_ids_by_generated[&identity];
    let settled = report.analysis.public_call_summaries[&generated_root].clone();
    assert!(settled.escapes_builtin_failure);
    let facts = settled
        .return_alias
        .facts()
        .expect("generated root settled");
    assert!(facts.success.can_return());
    assert!(facts.error.can_return());
    report.metadata.enqueue([root]);
    let checked = check_borrows(
        &fixture.hir,
        &fixture.hir.type_environment,
        &fixture.packages,
        &fixture.paths,
        &fixture.strings,
        (
            std::mem::take(&mut report.analysis.public_call_summaries),
            &fixture.type_projection(),
        ),
    )
    .expect("validation should accept the live settled inputs");
    report.replace_validation(checked);
    assert_eq!(
        report.analysis.public_call_summaries[&generated_root],
        settled
    );
    assert_eq!(report.metadata.pending(), &FxHashSet::from_iter([root]));
    assert!(report.metadata.indices.contains_key(&root));
    assert!(report.analysis.function_summaries.contains_key(&root));
    assert_eq!(report.stats.functions_analyzed, fixture.hir.functions.len());
}

#[test]
fn dependency_ready_exact_work_extracts_acyclic_bodies_once_and_revisits_a_cycle() {
    let fixture = PreparedHirFixture::new(
        "top || -> I32:\n    return middle()\n;\n\
         middle || -> I32:\n    return leaf()\n;\n\
         leaf || -> I32:\n    return 7\n;\n\
         left |choose Bool| -> I32:\n    if choose:\n        return 1\n    ;\n    return right(choose)\n;\n\
         right |choose Bool| -> I32:\n    return left(choose)\n;\n",
    );
    let mut report = seed(&fixture);
    let top = function(&fixture, "top");
    let leaf = function(&fixture, "leaf");
    assert!(report.metadata.bodies[&top].position < report.metadata.bodies[&leaf].position);
    stabilize(&fixture, &mut report);
    for name in ["top", "middle", "leaf"] {
        assert_eq!(
            report.metadata.visits[&function(&fixture, name)],
            1,
            "{name}"
        );
    }
    for name in ["left", "right"] {
        assert_eq!(
            report.metadata.visits[&function(&fixture, name)],
            2,
            "{name}"
        );
    }
    assert_eq!(
        report.analysis.public_call_summaries,
        cold(&fixture).analysis.public_call_summaries
    );
}

#[test]
fn solved_caller_rebases_when_generated_result_paths_widen() {
    let mut fixture = PreparedHirFixture::new(
        "Inner = |item I32, other I32|\n\
         Outer = |inner Inner|\n\
         provider |value Outer| -> I32:\n    return value.inner.item\n;\n\
         relay |value Outer, fallback Bool| -> I32:\n\
             if fallback:\n        return 0\n    ;\n    return provider(value)\n;\n\
         caller |value Outer, fallback Bool| -> I32:\n    return relay(value, fallback)\n;\n",
    );
    let provider = function(&fixture, "provider");
    let relay = function(&fixture, "relay");
    let caller = function(&fixture, "caller");
    let identity = generated("provider");
    let mut report = seed(&fixture);
    let settled_input = cold(&fixture)
        .analysis
        .public_call_summaries
        .remove(&provider)
        .unwrap();
    let target = fixture
        .hir
        .blocks
        .iter_mut()
        .flat_map(|block| &mut block.statements)
        .find_map(|statement| match &mut statement.kind {
            HirStatementKind::Call { target, .. } if *target == CallTarget::Local(provider) => {
                Some(target)
            }
            _ => None,
        })
        .expect("relay has a local call");
    *target = CallTarget::Generated(Box::new(identity.clone()));
    let pending_input = report.analysis.public_call_summaries[&provider].clone();
    fixture
        .hir
        .generated_call_summaries
        .insert(identity.clone(), pending_input.clone());
    stabilize(&fixture, &mut report);
    let prior = report.analysis.public_call_summaries[&relay].clone();
    let prior_facts = prior.return_alias.facts().unwrap();
    assert!(
        prior_facts.success.can_return(),
        "the fallback is already solved"
    );
    let caller_ports_before = report.metadata.indices[&caller].entry_ports().to_vec();

    fixture
        .hir
        .generated_call_summaries
        .insert(identity.clone(), settled_input);
    report.metadata.refresh_inputs([relay]);
    assert_eq!(report.analysis.public_call_summaries[&relay], prior);
    stabilize(&fixture, &mut report);
    let widened = &report.analysis.public_call_summaries[&relay];
    let widened_facts = widened.return_alias.facts().unwrap();
    assert!(widened_facts.ports.len() > prior_facts.ports.len());
    assert!(
        prior_facts
            .ports
            .iter()
            .all(|port| widened_facts.ports.contains(port))
    );
    assert_ne!(
        report.metadata.indices[&caller].entry_ports(),
        caller_ports_before.as_slice()
    );
    assert_eq!(report.metadata.bodies[&relay].revision, 0);
    assert_eq!(report.metadata.bodies[&caller].revision, 0);
    assert_eq!(report.metadata.visits[&relay], 1);
    assert_eq!(report.metadata.visits[&caller], 1);
    assert_eq!(
        report.analysis.public_call_summaries,
        cold(&fixture).analysis.public_call_summaries
    );

    // Same HIR revision, but deliberately retract the nonlocal input: losing a port is
    // not the coordinate growth case and must still fail the transition.
    fixture
        .hir
        .generated_call_summaries
        .insert(identity, pending_input);
    report.metadata.refresh_inputs([relay]);
    assert_typed_transition_rejected(&fixture, &mut report);
}

#[test]
fn equal_ports_do_not_allow_support_count_to_shrink_or_return_to_bottom() {
    let fixture = PreparedHirFixture::new(
        "leaf || -> I32:\n    return 7\n;\n\
         sink || -> I32:\n    return sink()\n;\n\
         cycle || -> I32:\n    return sink()\n;\n",
    );
    let leaf = function(&fixture, "leaf");
    let cycle = function(&fixture, "cycle");
    let mut settled = seed(&fixture);
    stabilize(&fixture, &mut settled);
    let summaries = &settled.analysis.public_call_summaries;
    let returning = summaries[&leaf].return_alias.facts().unwrap();
    let bottom = summaries[&cycle].return_alias.facts().unwrap();
    assert!(returning.success.can_return());
    assert!(bottom.is_transfer_bottom());
    assert_eq!(returning.ports, bottom.ports);
    assert_eq!(returning.support_count, 1);
    assert!(bottom.support_count >= returning.support_count);

    let mut extra_support = returning.clone();
    extra_support.support_count = 2;
    let mut prior_return = returning.clone();
    prior_return.support_count = bottom.support_count;
    for (id, prior) in [(leaf, extra_support), (cycle, prior_return)] {
        let mut report = settled.clone();
        let prior = FunctionReturnAliasSummary::Known(Box::new(prior));
        report
            .analysis
            .public_call_summaries
            .get_mut(&id)
            .unwrap()
            .return_alias = prior.clone();
        report.metadata.enqueue([id]);
        assert_typed_transition_rejected(&fixture, &mut report);
        assert_eq!(
            report.analysis.public_call_summaries[&id].return_alias,
            prior
        );
    }
}

#[test]
fn port_growth_preserves_transfer_and_bottom_preserves_the_port_high_water_mark() {
    use crate::compiler_frontend::public_call_summary::PublicCallMutationEffect;
    use crate::compiler_frontend::public_call_summary::typed::{
        EntryPort, Lane, Product, TypedCallAllocationFacts,
    };

    let fixture = PreparedHirFixture::new("leaf |value ~I32|:\n    return\n;\n");
    let mut current = seed(&fixture)
        .analysis
        .public_call_summaries
        .remove(&function(&fixture, "leaf"))
        .unwrap();
    let returning_facts = TypedCallAllocationFacts {
        ports: vec![EntryPort::Wrapper(0)],
        success: Lane::Returning(Product::default()),
        may_retain: vec![0],
        ..Default::default()
    };
    let mut returning = current.clone();
    returning.parameters[0].mutation = PublicCallMutationEffect::Writes;
    returning.return_alias = FunctionReturnAliasSummary::Known(Box::new(returning_facts.clone()));
    // Exercise the conservative check used when a partition cannot be embedded.
    let split = |_: &[super::PortId], _: usize| None;
    super::commit_allocation_transition(&mut current, returning.clone(), split).unwrap();

    let mut grown = returning_facts;
    grown.ports.push(EntryPort::Value {
        parameter: 0,
        path: Box::default(),
    });
    let mut grown_returning = returning.clone();
    grown_returning.return_alias = FunctionReturnAliasSummary::Known(Box::new(grown.clone()));

    let mut grown_bottom = grown_returning.clone();
    grown_bottom.return_alias =
        FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            success: Lane::Bottom,
            ..grown.clone()
        }));
    let mut without_retention = grown_returning.clone();
    without_retention.return_alias =
        FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            may_retain: vec![],
            ..grown
        }));
    let mut without_mutation = grown_returning.clone();
    without_mutation.parameters[0].mutation = PublicCallMutationEffect::NoWrite;
    for narrower in [grown_bottom.clone(), without_retention, without_mutation] {
        assert!(super::commit_allocation_transition(&mut current, narrower, split).is_err());
        assert_eq!(current, returning);
    }

    super::commit_allocation_transition(&mut current, grown_returning.clone(), split).unwrap();
    assert_eq!(current, grown_returning);

    current.reset_graph_payload();
    let FunctionReturnAliasSummary::Known(bottom) = &mut grown_bottom.return_alias else {
        unreachable!()
    };
    bottom.may_retain.clear();
    super::commit_allocation_transition(&mut current, grown_bottom.clone(), split).unwrap();
    assert!(current.return_alias.facts().unwrap().is_transfer_bottom());
    assert!(super::commit_allocation_transition(&mut current, returning.clone(), split).is_err());
    assert_eq!(current, grown_bottom);

    current.reset_graph_payload();
    super::commit_allocation_transition(&mut current, returning.clone(), split).unwrap();
    assert_eq!(current, returning);
}

#[test]
fn port_growth_with_embedded_supports_must_contain_every_old_result_alternative() {
    use crate::compiler_frontend::public_call_summary::typed::{
        Component, EntryPort, Lane, PathAccess, PortId, Post, Product, ScalarSource, SupportId,
        TypedCallAllocationFacts, ValueRef, ValueSource,
    };

    let fixture = PreparedHirFixture::new("leaf |x I32, y I32| -> I32:\n    return x\n;\n");
    let declaration = seed(&fixture)
        .analysis
        .public_call_summaries
        .remove(&function(&fixture, "leaf"))
        .unwrap();
    let port = |parameter| EntryPort::Value {
        parameter,
        path: Box::default(),
    };
    let summary = |ports, entry: Option<PortId>, support: SupportId| {
        let result = |source| Post {
            results: vec![(
                0,
                ValueRef {
                    source: ValueSource::Scalar(source),
                    access: PathAccess {
                        restriction: None,
                        derived_from: None,
                    },
                    dependencies: vec![],
                },
            )],
            ..Default::default()
        };
        let alternatives = std::iter::once(result(ScalarSource::Independent))
            .chain(entry.map(|id| result(ScalarSource::EntryValue(id))))
            .collect();
        let mut summary = declaration.clone();
        summary.return_alias =
            FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
                ports,
                support_count: support.0 as usize + 1,
                success: Lane::Returning(
                    Product::new(vec![Component {
                        support,
                        alternatives,
                    }])
                    .unwrap(),
                ),
                ..Default::default()
            }));
        summary
    };

    let prior = summary(vec![port(0)], Some(PortId(0)), SupportId(0));
    for (ports, mapped, support) in [
        (vec![port(0), port(1)], PortId(0), SupportId(0)),
        (vec![port(1), port(0)], PortId(1), SupportId(0)),
        (vec![port(0), port(1)], PortId(0), SupportId(1)),
        (vec![port(1), port(0)], PortId(1), SupportId(1)),
    ] {
        let mut current = prior.clone();
        let embed_supports = |embedding: &[PortId], support_count| {
            assert_eq!(embedding, &[mapped]);
            assert_eq!(support_count, 1);
            Some(vec![support])
        };
        let narrowed = summary(ports.clone(), None, support);
        let error = super::commit_allocation_transition(&mut current, narrowed, embed_supports)
            .expect_err("adding a port does not permit losing an old result alternative");
        assert_eq!(
            error.message.as_ref(),
            "public call summary allocation facts: typed call postconditions narrowed",
        );
        assert_eq!(current, prior);

        let widened = summary(ports, Some(mapped), support);
        super::commit_allocation_transition(&mut current, widened.clone(), embed_supports).unwrap();
        assert_eq!(current, widened);
    }
}

#[test]
fn schema_growth_preserves_unresolved_coverage_of_the_same_result_slot() {
    use crate::compiler_frontend::public_call_summary::typed::{
        Component, Coverage, Lane, OpaqueClause, OpaqueDestination, OutputPort, PathAccess, Post,
        Product, ScalarSource, SupportId, TypedCallAllocationFacts, ValueRef, ValueSource,
    };

    let returning = |post| {
        Lane::Returning(
            Product::new(vec![Component {
                support: SupportId(0),
                alternatives: vec![post],
            }])
            .unwrap(),
        )
    };
    let unknown = TypedCallAllocationFacts {
        support_count: 1,
        success: returning(Post {
            coverage: Coverage::Unresolved(vec![OpaqueClause {
                destination: OpaqueDestination::Location(OutputPort::Result(0)),
                sources: Default::default(),
            }]),
            ..Default::default()
        }),
        ..Default::default()
    };
    let precise = TypedCallAllocationFacts {
        success: returning(Post {
            results: vec![(
                0,
                ValueRef {
                    source: ValueSource::Scalar(ScalarSource::Independent),
                    access: PathAccess {
                        restriction: None,
                        derived_from: None,
                    },
                    dependencies: vec![],
                },
            )],
            ..Default::default()
        }),
        ..unknown.clone()
    };
    assert!(
        unknown
            .validate_schema_independent_transition(&precise)
            .is_err()
    );
    assert!(
        precise
            .validate_schema_independent_transition(&unknown)
            .is_ok()
    );
}

fn assert_typed_transition_rejected(fixture: &PreparedHirFixture, report: &mut BorrowCheckReport) {
    let error = stabilize_call_metadata(
        &fixture.hir,
        &fixture.hir.type_environment,
        &fixture.packages,
        &fixture.paths,
        &fixture.strings,
        &fixture.type_projection(),
        report,
        None,
    )
    .expect_err("typed allocation narrowing within one epoch must be rejected");
    assert_eq!(
        error.infrastructure().unwrap().message.as_ref(),
        "public call summary allocation facts: typed call postconditions narrowed",
    );
}

#[test]
fn changing_result_only_supports_reindexes_callers_before_extraction() {
    let mut fixture = PreparedHirFixture::new(concat!(
        "leaf || -> I32:\n",
        "    scratch ~I32 = 0\n",
        "    ~scratch = 1\n",
        "    return 7\n;\n",
        "caller || -> I32:\n    return leaf()\n;\n",
    ));
    let leaf = function(&fixture, "leaf");
    let caller = function(&fixture, "caller");
    let mut report = seed(&fixture);
    stabilize(&fixture, &mut report);
    let old_index = report.metadata.indices[&leaf].clone();
    let entry = fixture
        .hir
        .functions
        .iter()
        .find(|f| f.id == leaf)
        .unwrap()
        .entry;
    let block = &mut fixture.hir.blocks[entry.0 as usize];
    assert!(matches!(block.terminator, HirTerminator::Return(_)));
    let before = block.statements.len();
    block.statements.retain(|statement| {
        !matches!(
            statement.kind,
            HirStatementKind::Write {
                target: HirWriteTarget::AssignPlace(_),
                ..
            }
        )
    });
    assert_eq!(block.statements.len() + 1, before);

    // The entry's independent local write used the first site support. Dropping it
    // renumbers the literal result without changing provenance or return reach.
    // Retain the old schema for the fingerprint comparison, but mark its coordinates stale.
    report.metadata.bodies.get_mut(&leaf).unwrap().revision += 1;
    report.metadata.refresh_inputs([leaf]);
    // The old typed row names the previous result support; keep the stale index only so
    // index refresh can compare its routing, not as a same-epoch summary baseline.
    report
        .analysis
        .public_call_summaries
        .get_mut(&leaf)
        .unwrap()
        .reset_graph_payload();
    assert_eq!(report.metadata.pending(), &FxHashSet::from_iter([leaf]));
    let mut checker = super::BorrowChecker::new(
        &fixture.hir,
        &fixture.hir.type_environment,
        &fixture.packages,
        &fixture.paths,
        &fixture.strings,
    )
    .with_type_projection(&fixture.type_projection());
    checker.public_call_summaries = std::mem::take(&mut report.analysis.public_call_summaries);
    report
        .metadata
        .refresh_indices(&checker, None)
        .expect("rebuild the edited index");
    report.analysis.public_call_summaries = checker.public_call_summaries;
    assert!(report.metadata.indices[&leaf].only_result_supports_changed(&old_index));
    assert!(report.metadata.pending().contains(&caller));
    stabilize(&fixture, &mut report);
    assert_eq!(
        report.analysis.public_call_summaries,
        cold(&fixture).analysis.public_call_summaries
    );
}

#[test]
fn i7_resultless_guarded_gate_weakens_structural_reach() {
    use crate::compiler_frontend::analysis::borrow_checker::{
        engine::replay_sparse_call,
        state::{BindingSpec, BorrowState, CellId, WrapperId},
        transfer::typed_call::{boundary_child, capture_boundary_value},
        transfer::{EdgeTransferView, OperationView, SparseBlockView, transfer_sparse_block},
    };
    use crate::compiler_frontend::hir::hir_side_table::CallOperandDispatch;
    use crate::compiler_frontend::public_call_summary::typed::{Guard, IdentityKind, Predicate};
    use std::rc::Rc;

    for (invoke, dispatch_kind) in [false, true]
        .into_iter()
        .flat_map(|invoke| ["omitted", "scheduled", "selected"].map(|dispatch| (invoke, dispatch)))
    {
        let scheduled = dispatch_kind != "omitted";
        let selected_call = dispatch_kind == "selected";
        let stamp = if scheduled { "marker()" } else { "5" };
        let gate_result = if invoke { " -> I32!" } else { "" };
        let gate_body = if invoke {
            "    if slot is 0:\n        return! slot\n    ;\n"
        } else {
            ""
        };
        let propagate = if invoke { "!" } else { "" };
        let probe_error = if invoke { ", I32!" } else { "" };
        let fixture = PreparedHirFixture::new(&format!(
            "Holder = |item I32|\n\
             marker || -> I32:\n    return 5\n;\n\
             gate |slot ~I32, left Holder, right Holder, stamp I32|{gate_result}:\n{gate_body}    return\n;\n\
             probe |slot ~I32, left Holder, right Holder, written ~Holder, rhs I32| -> I32{probe_error}:\n\
                 gate(~slot, left, right, {stamp}){propagate}\n\
                 ~written.item = rhs\n\
                 return written.item\n;\n",
        ));
        let gate = function(&fixture, "gate");
        let probe = function(&fixture, "probe");
        let probe = fixture
            .hir
            .functions
            .iter()
            .find(|f| f.id == probe)
            .unwrap();
        let pending = seed(&fixture).analysis.public_call_summaries[&gate].clone();
        let mut declarations = cold(&fixture).analysis.public_call_summaries;
        let guarded = declarations.get_mut(&gate).unwrap();
        let equality = Predicate::Equal(IdentityKind::Allocation, PortId(0), PortId(1));
        guarded.may_fail = invoke;
        guarded.return_alias =
            FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
                ports: (1..=2)
                    .map(|parameter| EntryPort::Value {
                        parameter,
                        path: Box::new([]),
                    })
                    .collect(),
                support_count: 1,
                success: Lane::guarded(Guard::new([(equality, true)]).unwrap(), Product::default()),
                may_retain: vec![1],
                ..Default::default()
            }));
        validate_public_call_summary_transition(&pending, guarded).unwrap();
        let mut checker = super::BorrowChecker::new(
            &fixture.hir,
            &fixture.hir.type_environment,
            &fixture.packages,
            &fixture.paths,
            &fixture.strings,
        )
        .with_type_projection(&fixture.type_projection());
        checker.public_call_summaries = declarations;
        let blocks = checker.collect_reachable_blocks(probe).unwrap();
        let layout = checker.build_function_layout(probe, &blocks).unwrap();
        let block = &fixture.hir.blocks[probe.entry.0 as usize];
        let statement = block.statements.iter().position(|statement| {
            matches!(&statement.kind, HirStatementKind::Call { target, .. }
                if *target == CallTarget::Local(gate))
        });
        assert_eq!(statement.is_none(), invoke);
        let schedule = fixture.hir.side_table.call_operands();
        let dispatch = statement.map_or(CallOperandDispatch::Terminator(block.id), |position| {
            CallOperandDispatch::Statement(block.statements[position].id)
        });
        let stage_positions: Vec<_> = schedule
            .at_dispatch(dispatch)
            .into_iter()
            .flat_map(|id| schedule.site(id).unwrap().stages())
            .map(|stage| {
                block
                    .statements
                    .iter()
                    .position(|statement| statement.id == stage.statement)
                    .unwrap()
            })
            .collect();
        assert_eq!(!stage_positions.is_empty(), scheduled);

        let [_, left, right, written, rhs] = probe
            .params
            .as_slice()
            .try_into()
            .map(|params: &[LocalId; 5]| params.map(|id| layout.index_of(id).unwrap()))
            .unwrap();
        let operations = OperationView::from_layout(&layout);
        let run = |context: &crate::compiler_frontend::analysis::borrow_checker::transfer::BorrowTransferContext<'_>,
                   block: &crate::compiler_frontend::hir::blocks::HirBlock,
                   state, selected: &[usize], scheduled: &[usize], selected_terminator,
                   scheduled_terminator, structural_calls: &[(usize, usize)], structural_terminator,
                   retained: &mut _| {
            let orders: Vec<_> = block.statements.iter()
                .map(|statement| layout.statement_order_or_unknown(statement.id))
                .collect();
            transfer_sparse_block(context, SparseBlockView {
                operations,
                statement_orders: &orders,
                statement_positions: selected,
                scheduled_positions: scheduled,
                terminator_order: layout.terminator_order_or_unknown(block.id),
                transfer_terminator: selected_terminator,
                scheduled_terminator,
                structural_calls,
                structural_terminator,
                call_components: None,
            }, block, state, retained, None).unwrap()
        };
        let context = checker.transfer_context(probe.id);
        let (field, _) = boundary_child(
            &context,
            context.local_types[&probe.params[3]],
            CallField::Field(0),
        )
        .unwrap();
        for equal in [true, false] {
            let mut state = BorrowState::new_uninitialized(layout.local_count());
            for &parameter in &probe.params {
                state.initialize_parameter(layout.index_of(parameter).unwrap());
            }
            let source = 19;
            state.initialize_entry_scalar(&state.resolve_cells(rhs), source);
            let holder = state.local_alloc_ids(written).0[0];
            let cell = CellId::Projected(holder, field);
            assert!(state.value_cell(cell).is_empty());
            if equal {
                state.initialize_entry_binding(
                    right,
                    BindingSpec::Link {
                        source: WrapperId::current(left),
                        writable: false,
                    },
                );
            }
            let selected: Vec<_> = block
                .statements
                .iter()
                .enumerate()
                .filter(|(at, _)| {
                    !stage_positions.contains(at) && (Some(*at) != statement || selected_call)
                })
                .map(|(at, _)| at)
                .collect();
            let structural: Vec<_> = statement
                .map(|position| (position, 4))
                .into_iter()
                .collect();
            let scheduled_statements: Vec<_> = if scheduled {
                let mut scheduled = stage_positions.clone();
                scheduled.extend(statement);
                scheduled.sort_unstable();
                scheduled
            } else {
                Vec::new()
            };
            let mut retained = Default::default();
            let exits = run(
                &context,
                block,
                Rc::new(state),
                &selected,
                &scheduled_statements,
                selected_call || !invoke,
                scheduled && invoke,
                &structural,
                invoke.then_some(4),
                &mut retained,
            );
            assert!(
                retained.contains(&left),
                "executed operand retention: {invoke} {dispatch_kind} {equal}"
            );
            let (returned, return_block) = if invoke {
                let [(state, edge)] = &*exits else {
                    panic!("an invoke must classify both lanes");
                };
                assert!(edge.error.unreachable, "error lane is bottom");
                assert!(
                    !state.has_held_call_operands(),
                    "releases the call's staged operands"
                );
                let batch = edge.success.sparse.clone().expect("guarded success lane");
                let mut incoming = Vec::new();
                replay_sparse_call(
                    &context,
                    block.id,
                    &[],
                    EdgeTransferView { operations },
                    batch,
                    &[],
                    layout.terminator_order_or_unknown(block.id),
                    Rc::clone(state),
                    |branch| incoming.push(branch),
                    #[cfg(feature = "detailed_timers")]
                    None,
                )
                .unwrap();
                assert_eq!(!incoming.is_empty(), equal, "{dispatch_kind}");
                let [incoming] = &incoming[..] else {
                    assert!(!equal, "an exact matching predecessor produces one replay");
                    continue;
                };
                let HirTerminator::Invoke { success, .. } = block.terminator else {
                    panic!("expected a call invoke");
                };
                let success = &fixture.hir.blocks[success.0 as usize];
                let statements: Vec<_> = (0..success.statements.len()).collect();
                (
                    run(
                        &context,
                        success,
                        Rc::clone(incoming),
                        &statements,
                        &[],
                        true,
                        false,
                        &[],
                        None,
                        &mut retained,
                    ),
                    success,
                )
            } else {
                assert_eq!(!exits.is_empty(), equal, "{dispatch_kind}");
                if !equal {
                    continue;
                }
                (exits, block)
            };
            let [(state, _)] = &*returned else {
                panic!("only one presentation can reach the downstream result and store");
            };
            assert!(
                !state.has_held_call_operands(),
                "releases the call's staged operands"
            );
            let stored = state.value_cell(cell);
            assert!(
                !stored.is_empty(),
                "downstream store: {invoke} {dispatch_kind}"
            );
            assert!(
                stored
                    .iter()
                    .flat_map(|value| &value.deps)
                    .flat_map(|dep| dep.entries.as_slice())
                    .any(|&id| state.entry_scalar_source(id) == Some(source))
            );
            let HirTerminator::Return(values) = return_block.terminator else {
                panic!("the equal arm must reach the downstream return");
            };
            let &[value] = fixture.hir.expressions.values(values) else {
                panic!("the downstream return must produce one value");
            };
            let output = capture_boundary_value(
                &context,
                operations,
                return_block.id,
                &mut state.as_ref().clone(),
                value,
            )
            .unwrap();
            assert!(
                output
                    .alternatives
                    .iter()
                    .flat_map(|value| &value.deps)
                    .flat_map(|dep| dep.entries.as_slice())
                    .any(|&id| state.entry_scalar_source(id) == Some(source)),
                "the downstream result must read the store: {output:?}"
            );
        }
    }
}

#[test]
fn i7_rvalue_terminal_does_not_remove_a_returning_presentation() {
    use crate::compiler_frontend::analysis::borrow_checker::{
        state::{BindingSpec, BorrowState, WrapperId},
        transfer::{OperationView, typed_call::capture_boundary_value},
    };
    use crate::compiler_frontend::public_call_summary::typed::{Guard, IdentityKind, Predicate};
    use std::rc::Rc;

    let fixture = PreparedHirFixture::new(
        "gate |p I32, temporary I32, input I32| -> I32:\n    return input\n;\n\
         probe |p I32, a I32, b I32, input I32| -> I32:\n    return gate(p, 8, input)\n;\n",
    );
    let gate = function(&fixture, "gate");
    let probe = function(&fixture, "probe");
    let probe = fixture
        .hir
        .functions
        .iter()
        .find(|f| f.id == probe)
        .unwrap();
    let mut checker = super::BorrowChecker::new(
        &fixture.hir,
        &fixture.hir.type_environment,
        &fixture.packages,
        &fixture.paths,
        &fixture.strings,
    )
    .with_type_projection(&fixture.type_projection());
    checker.public_call_summaries = cold(&fixture).analysis.public_call_summaries;
    let blocks = checker.collect_reachable_blocks(probe).unwrap();
    let layout = checker.build_function_layout(probe, &blocks).unwrap();
    let block = &fixture.hir.blocks[probe.entry.0 as usize];
    let args = block
        .statements
        .iter()
        .find_map(|statement| match &statement.kind {
            HirStatementKind::Call { target, args, .. } if *target == CallTarget::Local(gate) => {
                Some(*args)
            }
            _ => None,
        })
        .expect("probe declares a real call");
    let temporary = fixture.hir.expressions.values(args)[1];
    assert!(
        !matches!(
            fixture.hir.expressions.expression(temporary).kind,
            HirExpressionKind::Load(_)
        ),
        "the temporary must reach capture as an rvalue"
    );
    let [p, a, b, input] = probe
        .params
        .as_slice()
        .try_into()
        .map(|params: &[LocalId; 4]| params.map(|id| layout.index_of(id).unwrap()))
        .unwrap();
    let mut entry = BorrowState::new_uninitialized(layout.local_count());
    for local in [p, a, b, input] {
        entry.initialize_parameter(local);
    }
    entry.initialize_entry_scalar(&entry.resolve_cells(input), 37);
    let mut other = entry.clone();
    for (state, source) in [(&mut entry, a), (&mut other, b)] {
        state.initialize_entry_binding(
            p,
            BindingSpec::Link {
                source: WrapperId::current(source),
                writable: false,
            },
        );
    }
    entry.join_in_place(&other);
    assert_eq!(entry.resolve_cells(p).cells().len(), 2);
    assert_eq!(
        entry.resolve_cells(p).coverage,
        crate::compiler_frontend::analysis::borrow_checker::state::Coverage::Complete
    );
    let entry = Rc::new(entry);
    let equality = Predicate::Equal(IdentityKind::Cell, PortId(0), PortId(1));
    let source = ValueRef {
        source: ValueSource::Scalar(ScalarSource::EntryValue(PortId(2))),
        access: PathAccess {
            restriction: None,
            derived_from: None,
        },
        dependencies: Vec::new(),
    };
    let product = || {
        Product::new(vec![Component {
            support: SupportId(0),
            alternatives: vec![Post {
                results: vec![(0, source.clone())],
                ..Default::default()
            }],
        }])
        .unwrap()
    };
    let pending = seed(&fixture).analysis.public_call_summaries[&gate].clone();
    for (lane, reaches) in [
        (Lane::Returning(product()), true),
        (
            Lane::guarded(Guard::new([(equality, true)]).unwrap(), product()),
            false,
        ),
        (
            Lane::guarded(Guard::new([(equality, false)]).unwrap(), product()),
            true,
        ),
    ] {
        let provider = checker.public_call_summaries.get_mut(&gate).unwrap();
        provider.return_alias =
            FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
                ports: vec![
                    EntryPort::Terminal(0),
                    EntryPort::Terminal(1),
                    EntryPort::Value {
                        parameter: 2,
                        path: Box::new([]),
                    },
                ],
                success: lane,
                support_count: 1,
                ..Default::default()
            }));
        validate_public_call_summary_transition(&pending, provider).unwrap();
        let exits = fixed_basis_probe(&checker, &layout, probe.id, block, &entry, None);
        assert_eq!(exits.len(), usize::from(reaches));
        let Some(state) = exits.first() else {
            continue;
        };
        for local in [a, b, input] {
            let cell = entry.resolve_cells(local).definite().unwrap();
            assert_eq!(
                state.value_cell(cell),
                entry.value_cell(cell),
                "an rvalue has no caller destination"
            );
        }
        let HirTerminator::Return(values) = block.terminator else {
            panic!("probe must return");
        };
        let &[value] = fixture.hir.expressions.values(values) else {
            panic!("one result");
        };
        let result = capture_boundary_value(
            &checker.transfer_context(probe.id),
            OperationView::from_layout(&layout),
            block.id,
            &mut state.as_ref().clone(),
            value,
        )
        .unwrap();
        assert!(
            result
                .alternatives
                .iter()
                .flat_map(|v| &v.deps)
                .flat_map(|dep| dep.entries.as_slice())
                .any(|&id| state.entry_scalar_source(id) == Some(37))
        );
    }
}

#[test]
fn i7_uniform_reach_widening_preserves_exact_downstream_replacements() {
    use crate::compiler_frontend::analysis::borrow_checker::{
        state::{BorrowState, CapturedValue, StoredValue, TypedStore},
        transfer::typed_call::boundary_child,
    };
    use crate::compiler_frontend::public_call_summary::typed::{Guard, IdentityKind, Predicate};
    use std::rc::Rc;

    let fixture = PreparedHirFixture::new(
        "Holder = |tag I32|\nSlot = |item Holder|\n\
         gate |p Holder, q Holder|:\n    return\n;\n\
         probe |p Holder, a Holder, b Holder, out ~Slot| -> Holder:\n\
             gate(p, a)\n    ~out.item = p\n    return out.item\n;\n",
    );
    let gate = function(&fixture, "gate");
    let probe = function(&fixture, "probe");
    let probe = fixture
        .hir
        .functions
        .iter()
        .find(|f| f.id == probe)
        .unwrap();
    let declarations = cold(&fixture).analysis.public_call_summaries;
    let new_checker = || {
        let mut checker = super::BorrowChecker::new(
            &fixture.hir,
            &fixture.hir.type_environment,
            &fixture.packages,
            &fixture.paths,
            &fixture.strings,
        )
        .with_type_projection(&fixture.type_projection());
        checker.public_call_summaries = declarations.clone();
        checker
    };
    let mut checker = new_checker();
    let blocks = checker.collect_reachable_blocks(probe).unwrap();
    let layout = checker.build_function_layout(probe, &blocks).unwrap();
    let block = &fixture.hir.blocks[probe.entry.0 as usize];
    let dispatch = block.statements.iter().position(|statement| {
        matches!(&statement.kind, HirStatementKind::Call { target, .. } if *target == CallTarget::Local(gate))
    }).unwrap();
    let [p, a, b, out] = probe
        .params
        .as_slice()
        .try_into()
        .map(|params: &[LocalId; 4]| params.map(|id| layout.index_of(id).unwrap()))
        .unwrap();
    let mut entry = BorrowState::new_uninitialized(layout.local_count());
    for local in [p, a, b, out] {
        entry.initialize_parameter(local);
    }
    let [a, b] = [a, b].map(|local| entry.local_alloc_ids(local).0[0]);
    entry.publish_store(
        &TypedStore::replace_cells(
            entry.resolve_cells(p),
            CapturedValue::new(
                [a, b]
                    .map(|id| StoredValue {
                        id,
                        writable: false,
                    })
                    .into(),
                Vec::new(),
            ),
        ),
        layout.statement_order_or_unknown(block.statements[dispatch].id) - 1,
        None,
    );
    assert_eq!(entry.local_alloc_ids(p).0.len(), 2);
    let entry = Rc::new(entry);
    let context = checker.transfer_context(probe.id);
    let (field, _) = boundary_child(
        &context,
        context.local_types[&probe.params[3]],
        CallField::Field(0),
    )
    .unwrap();
    drop(context);
    let equality = Predicate::Equal(IdentityKind::Allocation, PortId(0), PortId(1));
    let arm = |truth| Lane::guarded(Guard::new([(equality, truth)]).unwrap(), Product::default());
    let final_lane = arm(true).union(&arm(false));
    assert_eq!(final_lane.structural_reach(), Some(true));
    let provider = |lane| {
        let mut provider = declarations[&gate].clone();
        provider.return_alias =
            FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
                ports: (0..2)
                    .map(|parameter| EntryPort::Value {
                        parameter,
                        path: Box::new([]),
                    })
                    .collect(),
                success: lane,
                ..Default::default()
            }));
        provider
    };
    let guarded = provider(arm(true));
    let wide = provider(final_lane);
    assert_eq!(
        validate_public_call_summary_transition(&guarded, &wide).unwrap(),
        PublicCallSummaryTransition::Widened
    );
    let rows = |checker: &super::BorrowChecker<'_>| {
        let mut results: Vec<_> =
            fixed_basis_probe(checker, &layout, probe.id, block, &entry, Some(dispatch))
                .iter()
                .map(|state| {
                    let stored = state
                        .resolve_alloc_path(out, &layout.local_mutable, [field])
                        .ids;
                    let [value] = stored.as_slice() else {
                        panic!("expected an exact replacement, got {stored:?}");
                    };
                    *value
                })
                .collect();
        results.sort_unstable();
        results
    };
    checker.public_call_summaries.insert(gate, guarded);
    let old = rows(&checker);
    assert_eq!(old, [a]);
    checker.public_call_summaries.insert(gate, wide.clone());
    let widened = rows(&checker);
    let mut cold = new_checker();
    cold.public_call_summaries.insert(gate, wide);
    assert_eq!(widened, rows(&cold));
    let mut batched = old;
    cold.public_call_summaries
        .insert(gate, provider(arm(false)));
    batched.extend(rows(&cold));
    batched.sort_unstable();
    assert_eq!(widened, batched);
    assert_eq!(widened, [a, b]);
}

fn fixed_basis_probe(
    checker: &super::BorrowChecker<'_>,
    layout: &super::super::state::FunctionLayout,
    function: FunctionId,
    block: &crate::compiler_frontend::hir::blocks::HirBlock,
    entry: &std::rc::Rc<super::super::state::BorrowState>,
    omitted_call: Option<usize>,
) -> Vec<std::rc::Rc<super::super::state::BorrowState>> {
    use crate::compiler_frontend::analysis::borrow_checker::transfer::{
        OperationView, SparseBlockView, transfer_sparse_block,
    };
    let orders: Vec<_> = block
        .statements
        .iter()
        .map(|s| layout.statement_order_or_unknown(s.id))
        .collect();
    let selected: Vec<_> = (0..orders.len())
        .filter(|i| Some(*i) != omitted_call)
        .collect();
    let structural: Vec<_> = omitted_call.map(|i| (i, 2)).into_iter().collect();
    transfer_sparse_block(
        &checker.transfer_context(function),
        SparseBlockView {
            operations: OperationView::from_layout(layout),
            statement_orders: &orders,
            statement_positions: &selected,
            scheduled_positions: &[],
            terminator_order: layout.terminator_order_or_unknown(block.id),
            transfer_terminator: true,
            scheduled_terminator: false,
            structural_calls: &structural,
            structural_terminator: None,
            call_components: None,
        },
        block,
        std::rc::Rc::clone(entry),
        &mut Default::default(),
        None,
    )
    .unwrap()
    .into_iter()
    .map(|(state, _)| state)
    .collect()
}

#[test]
fn i7_scalar_result_pair_and_terminal_keep_one_provenance() {
    use crate::compiler_frontend::public_call_summary::typed::{
        Predicate, ReceiverDependency, Role,
    };
    let mut fixture = PreparedHirFixture::new(
        r#"provider |dst ~Bool, a Bool, b Bool, left_loan {Bool}, right_loan {Bool}|:
    ~dst = a
;
relay |dst ~Bool, a Bool, b Bool, left_loan {Bool}, right_loan {Bool}| -> Bool, Bool:
    provider(~dst, a, b, left_loan, right_loan)
    return dst, dst
;
"#,
    );
    let provider = function(&fixture, "provider");
    let relay = function(&fixture, "relay");
    let target = generated("scalar_store_choice");
    let mut summary = seed(&fixture).analysis.public_call_summaries[&provider].clone();
    for statement in fixture
        .hir
        .blocks
        .iter_mut()
        .flat_map(|block| &mut block.statements)
    {
        if let HirStatementKind::Call { target: call, .. } = &mut statement.kind
            && *call == CallTarget::Local(provider)
        {
            *call = CallTarget::Generated(Box::new(target.clone()));
        }
    }
    let ports = std::iter::once(EntryPort::Terminal(0))
        .chain((1..5).map(|parameter| EntryPort::Value {
            parameter,
            path: Box::new([]),
        }))
        .collect();
    let sources = [1, 2].map(|port| {
        Some(ValueRef {
            source: ValueSource::Scalar(ScalarSource::EntryValue(PortId(port))),
            access: PathAccess {
                restriction: None,
                derived_from: None,
            },
            dependencies: vec![ReceiverDependency::Known(vec![ObjectRef::Entry(PortId(
                port + 2,
            ))])],
        })
    });
    let prior = summary.clone();
    summary.return_alias = FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
        ports,
        support_count: 1,
        success: Lane::Returning(
            Product::new(vec![Component {
                support: SupportId(0),
                alternatives: vec![Post {
                    cells: vec![(
                        CellPort::Terminal(PortId(0)),
                        CellPost::Replace(sources.into()),
                    )],
                    ..Default::default()
                }],
            }])
            .unwrap(),
        ),
        ..Default::default()
    }));
    validate_public_call_summary_transition(&prior, &summary).unwrap();
    fixture.hir.generated_call_summaries.insert(target, summary);
    let mut report = seed(&fixture);
    stabilize(&fixture, &mut report);
    let summary = &report.analysis.public_call_summaries[&relay];
    assert_eq!(
        summary,
        &cold(&fixture).analysis.public_call_summaries[&relay]
    );
    let facts = summary.return_alias.facts().unwrap();
    let mut rows = Vec::new();
    facts
        .success
        .visit_compatible(
            |predicate| {
                Ok::<_, ()>(match predicate {
                    Predicate::Role(_, role) => Some(role == Role::Slot),
                    _ => None,
                })
            },
            |_, product| {
                for post in product
                    .components()
                    .iter()
                    .flat_map(|component| &component.alternatives)
                {
                    let [(0, first), (1, second)] = post.results.as_slice() else {
                        panic!("expected both results in one row: {post:?}");
                    };
                    let [(CellPort::Terminal(dst), CellPost::Replace(values))] =
                        post.cells.as_slice()
                    else {
                        panic!("expected the terminal replacement with the results: {post:?}");
                    };
                    assert_eq!(dst.parameter(&facts.ports), 0);
                    let [Some(stored)] = values.as_slice() else {
                        panic!("expected one selected terminal source")
                    };
                    assert_eq!(first, second);
                    assert_eq!(first, stored);
                    let ValueSource::Scalar(ScalarSource::EntryValue(port)) = first.source else {
                        panic!("lost the selected scalar provenance: {first:?}");
                    };
                    let source = port.parameter(&facts.ports);
                    let [ReceiverDependency::Known(loans)] = first.dependencies.as_slice() else {
                        panic!("lost the selected receiver loan: {first:?}");
                    };
                    let [ObjectRef::Entry(loan)] = loans.as_slice() else {
                        panic!("one receiver input")
                    };
                    assert_eq!(loan.parameter(&facts.ports), source + 2);
                    rows.push(source);
                }
                Ok(())
            },
        )
        .unwrap();
    rows.sort_unstable();
    rows.dedup();
    assert_eq!(rows, [1, 2]);
}

#[test]
fn i7_scalar_entry_choice_follows_distinct_receiving_cells_and_terminal() {
    use crate::compiler_frontend::public_call_summary::typed::ReceiverDependency;

    for independent in [false, true] {
        let mut fixture = PreparedHirFixture::new(
            r#"seed_choice |dest ~Bool, low Bool, high Bool, low_loan {Bool}, high_loan {Bool}|:
    ~dest = low
;
transport |dest ~Bool, first Bool, second Bool, extra {Bool}| -> Bool, Bool:
    ~dest = first
    return first, second
;
relay |dest ~Bool, low Bool, high Bool, low_loan {Bool}, high_loan {Bool}, extra {Bool}| -> Bool, Bool:
    first_source ~= false
    second_source ~= false
    seed_choice(~first_source, low, high, low_loan, high_loan)
    seed_choice(~second_source, low, high, low_loan, high_loan)
    first, second = transport(~dest, first_source, second_source, extra)
    return first, second
;
"#,
        );
        let seed_id = function(&fixture, "seed_choice");
        let transport_id = function(&fixture, "transport");
        let relay = function(&fixture, "relay");
        let seed_target = generated("seed_scalar_choice");
        let transport_target = generated("transport_scalar_choice");
        let declarations = seed(&fixture);
        for statement in fixture
            .hir
            .blocks
            .iter_mut()
            .flat_map(|block| &mut block.statements)
        {
            let HirStatementKind::Call { target, .. } = &mut statement.kind else {
                continue;
            };
            if *target == CallTarget::Local(seed_id) {
                *target = CallTarget::Generated(Box::new(seed_target.clone()));
            } else if *target == CallTarget::Local(transport_id) {
                *target = CallTarget::Generated(Box::new(transport_target.clone()));
            }
        }
        let scalar = |source, loan: Option<u32>| ValueRef {
            source: ValueSource::Scalar(ScalarSource::EntryValue(PortId(source))),
            access: PathAccess {
                restriction: None,
                derived_from: None,
            },
            dependencies: loan
                .into_iter()
                .map(|loan| ReceiverDependency::Known(vec![ObjectRef::Entry(PortId(loan))]))
                .collect(),
        };
        let store = |values| (CellPort::Terminal(PortId(0)), CellPost::Replace(values));
        let seed_post = Post {
            cells: vec![store(vec![
                Some(scalar(1, Some(3))),
                Some(scalar(2, Some(4))),
            ])],
            ..Default::default()
        };
        let transport_post = Post {
            cells: vec![store(vec![Some(scalar(1, None))])],
            results: vec![
                (0, scalar(1, None)),
                (1, scalar(if independent { 2 } else { 1 }, Some(3))),
            ],
            ..Default::default()
        };
        for (id, target, port_count, post) in [
            (seed_id, seed_target, 5, seed_post),
            (transport_id, transport_target, 4, transport_post),
        ] {
            let declaration = &declarations.analysis.public_call_summaries[&id];
            let mut summary = declaration.clone();
            summary.return_alias =
                FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
                    ports: std::iter::once(EntryPort::Terminal(0))
                        .chain((1..port_count).map(|parameter| EntryPort::Value {
                            parameter,
                            path: Box::new([]),
                        }))
                        .collect(),
                    support_count: 1,
                    success: Lane::Returning(
                        Product::new(vec![Component {
                            support: SupportId(0),
                            alternatives: vec![post],
                        }])
                        .unwrap(),
                    ),
                    ..Default::default()
                }));
            validate_public_call_summary_transition(declaration, &summary).unwrap();
            fixture.hir.generated_call_summaries.insert(target, summary);
        }
        let mut report = seed(&fixture);
        stabilize(&fixture, &mut report);
        let summary = &report.analysis.public_call_summaries[&relay];
        assert_eq!(
            summary,
            &cold(&fixture).analysis.public_call_summaries[&relay]
        );
        let facts = summary.return_alias.facts().unwrap();
        let scalar_parameter = |value: &ValueRef| {
            let ValueSource::Scalar(ScalarSource::EntryValue(source)) = value.source else {
                panic!("lost finite result provenance: {value:?}");
            };
            source.parameter(&facts.ports)
        };
        let loan_parameters = |value: &ValueRef| {
            let mut loans: Vec<_> = value
                .dependencies
                .iter()
                .flat_map(|dependency| {
                    let ReceiverDependency::Known(receivers) = dependency else {
                        panic!("expected named receiver loans");
                    };
                    receivers.iter().map(|receiver| {
                        let ObjectRef::Entry(port) = receiver else {
                            panic!("expected entry receiver loans")
                        };
                        port.parameter(&facts.ports)
                    })
                })
                .collect();
            loans.sort_unstable();
            loans
        };
        let mut rows = std::collections::BTreeSet::new();
        facts
            .success
            .visit_compatible(
                |_| Ok::<_, ()>(None),
                |_, product| {
                    for post in product
                        .components()
                        .iter()
                        .flat_map(|component| &component.alternatives)
                    {
                        let [(0, first), (1, second)] = post.results.as_slice() else {
                            panic!("expected a joint result tuple: {post:?}");
                        };
                        let [(CellPort::Terminal(dst), CellPost::Replace(values))] =
                            post.cells.as_slice()
                        else {
                            panic!("expected the distinct terminal store: {post:?}");
                        };
                        assert_eq!(dst.parameter(&facts.ports), 0);
                        let [Some(stored)] = values.as_slice() else {
                            panic!("terminal did not select a source: {values:?}")
                        };
                        assert_eq!(first, stored);
                        let (first_source, second_source) =
                            (scalar_parameter(first), scalar_parameter(second));
                        assert_eq!(loan_parameters(first), [first_source + 2]);
                        assert_eq!(loan_parameters(second), [second_source + 2, 5]);
                        rows.insert((first_source, second_source));
                    }
                    Ok(())
                },
            )
            .unwrap();
        let mut expected = std::collections::BTreeSet::from([(1, 1), (2, 2)]);
        if independent {
            expected.extend([(1, 2), (2, 1)]);
        }
        assert_eq!(rows, expected, "independent sources: {independent}");
    }
}

#[test]
fn i7_opaque_result_routes_keep_their_nested_sources_through_a_relay() {
    use crate::compiler_frontend::public_call_summary::typed::{
        ExportPort, OpaqueClause, OpaqueDestination, OpaqueSource, OpaqueSources, OutputPort,
        ReceiverDependency,
    };

    for (pack, build_left, build_right, read_first, read_second) in [
        (
            "|item String|",
            "Pack(left)",
            "Pack(right)",
            "first.item",
            "second.item",
        ),
        (
            "|items {String}|",
            "Pack({left})",
            "Pack({right})",
            "first.items.get(0) catch then \"fallback\"",
            "second.items.get(0) catch then \"fallback\"",
        ),
    ] {
        let parameters =
            "left String, right String, reserved String, left_loan {Bool}, right_loan {Bool}";
        let arguments = "left, right, reserved, left_loan, right_loan";
        let mut fixture = PreparedHirFixture::new(&format!(
            r#"Pack = {pack}
provider |{parameters}| -> Pack, Pack:
    return {build_left}, {build_right}
;
relay |{parameters}| -> Pack, Pack:
    first, second = provider({arguments})
    return first, second
;
direct |{parameters}| -> String, String:
    first, second = provider({arguments})
    a = {read_first}
    b = {read_second}
    return a, b
;
forwarded |{parameters}| -> String, String:
    first, second = relay({arguments})
    a = {read_first}
    b = {read_second}
    return a, b
;
"#
        ));
        let provider = function(&fixture, "provider");
        let relay = function(&fixture, "relay");
        let direct = function(&fixture, "direct");
        let forwarded = function(&fixture, "forwarded");
        let opaque_provider = generated("opaque_provider");
        let opaque_relay = generated("opaque_relay");
        let mut provider_summary = seed(&fixture).analysis.public_call_summaries[&provider].clone();
        let relay_declaration = seed(&fixture).analysis.public_call_summaries[&relay].clone();
        for statement in fixture
            .hir
            .blocks
            .iter_mut()
            .flat_map(|block| &mut block.statements)
        {
            let HirStatementKind::Call { target, .. } = &mut statement.kind else {
                continue;
            };
            if *target == CallTarget::Local(provider) {
                *target = CallTarget::Generated(Box::new(opaque_provider.clone()));
            } else if *target == CallTarget::Local(relay) {
                *target = CallTarget::Generated(Box::new(opaque_relay.clone()));
            }
        }
        let clauses = (0..2)
            .map(|slot| OpaqueClause {
                destination: OpaqueDestination::Location(OutputPort::Result(slot)),
                sources: OpaqueSources {
                    values: vec![OpaqueSource::Value(PortId(slot as u32))],
                    loans: vec![ReceiverDependency::Known(vec![ObjectRef::Entry(PortId(
                        slot as u32 + 3,
                    ))])],
                    ..Default::default()
                },
            })
            .collect();
        let pending = provider_summary.clone();
        provider_summary.return_alias =
            FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
                ports: (0..5)
                    .map(|parameter| EntryPort::Value {
                        parameter,
                        path: Box::new([]),
                    })
                    .collect(),
                support_count: 1,
                success: Lane::Returning(
                    Product::new(vec![Component {
                        support: SupportId(0),
                        alternatives: vec![Post {
                            coverage: Coverage::Unresolved(clauses),
                            ..Default::default()
                        }],
                    }])
                    .unwrap(),
                ),
                ..Default::default()
            }));
        validate_public_call_summary_transition(&pending, &provider_summary).unwrap();
        fixture
            .hir
            .generated_call_summaries
            .insert(opaque_provider, provider_summary);
        fixture
            .hir
            .generated_call_summaries
            .insert(opaque_relay.clone(), relay_declaration.clone());
        let mut report = seed(&fixture);
        stabilize(&fixture, &mut report);
        let installed = report.analysis.public_call_summaries[&relay].clone();
        validate_public_call_summary_transition(&relay_declaration, &installed).unwrap();
        let facts = installed.return_alias.facts().unwrap();
        let mut anchors = std::collections::BTreeSet::new();
        facts
            .success
            .visit_compatible(
                |_| Ok::<_, ()>(None),
                |_, product| {
                    for (slot, value) in product
                        .components()
                        .iter()
                        .flat_map(|component| &component.alternatives)
                        .flat_map(|post| &post.results)
                    {
                        let ValueSource::Allocation(ObjectRef::RoutedFamily(
                            ExportPort::Result(path),
                            _,
                        )) = &value.source
                        else {
                            panic!("opaque aggregate lost its route: {:?}", value.source);
                        };
                        assert_eq!(path.slot, *slot);
                        assert!(path.path.is_empty());
                        anchors.insert(path.slot);
                    }
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(anchors.into_iter().collect::<Vec<_>>(), [0, 1]);
        fixture
            .hir
            .generated_call_summaries
            .insert(opaque_relay, installed);
        report.metadata.refresh_inputs([forwarded]);
        stabilize(&fixture, &mut report);
        let cold = cold(&fixture);
        for function in [direct, forwarded] {
            let summary = &report.analysis.public_call_summaries[&function];
            assert_eq!(summary, &cold.analysis.public_call_summaries[&function]);
            let facts = summary.return_alias.facts().unwrap();
            let mut matched = [false; 2];
            facts.success.visit_compatible(|_| Ok::<_, ()>(None), |_, product| {
                for (slot, value) in product.components().iter().flat_map(|component| &component.alternatives)
                    .flat_map(|post| &post.results)
                {
                    if let ValueSource::Allocation(ObjectRef::Entry(source)) = value.source {
                        assert_eq!(source.parameter(&facts.ports), *slot, "{pack} leaked a sibling or reserved value");
                        assert!(value.dependencies.iter().any(|dependency| matches!(
                            dependency,
                            ReceiverDependency::Known(receivers)
                                if receivers.iter().any(|receiver| matches!(receiver, ObjectRef::Entry(port)
                                    if port.parameter(&facts.ports) == *slot + 3))
                        )), "{pack} lost the certified receiver loan: {value:?}");
                        matched[*slot] = true;
                    }
                    for dependency in &value.dependencies {
                        if let ReceiverDependency::Known(receivers) = dependency {
                            for receiver in receivers {
                                if let ObjectRef::Entry(port) = receiver {
                                    assert_eq!(port.parameter(&facts.ports), *slot + 3, "{pack} leaked a sibling loan");
                                }
                            }
                        }
                    }
                }
                Ok(())
            }).unwrap();
            assert_eq!(
                matched,
                [true, true],
                "{pack} lost a certified route in {function:?}"
            );
        }
    }
}

#[test]
fn i7_second_varying_store_changes_replay_with_fixed_schema() {
    assert_store_replay_orders(
        r#"
Holder = |item I32|
provider |left ~Holder, right ~Holder, a I32, b I32|:
    return
;
relay |left ~Holder, right ~Holder, a I32, b I32| -> I32, I32:
    provider(~left, ~right, a, b)
    return left.item, right.item
;
"#,
        false,
    );
}

#[test]
fn i7_second_varying_store_changes_replay_with_fixed_schema_on_invoke() {
    assert_store_replay_orders(
        r#"
Holder = |item I32|
provider |left ~Holder, right ~Holder, a I32, b I32| -> I32!:
    if a is 0:
        return! a
    ;
    return
;
relay |left ~Holder, right ~Holder, a I32, b I32| -> I32, I32, I32!:
    provider(~left, ~right, a, b) catch:
        return! a
    ;
    return left.item, right.item
;
"#,
        true,
    );
}

fn assert_store_replay_orders(source: &str, invoke: bool) {
    let mut fixture = PreparedHirFixture::new(source);
    let provider = function(&fixture, "provider");
    let relay = function(&fixture, "relay");
    let identity = generated("store_product");
    let declaration = seed(&fixture)
        .analysis
        .public_call_summaries
        .remove(&provider)
        .expect("provider declaration");
    let target = if invoke {
        fixture
            .hir
            .blocks
            .iter_mut()
            .find_map(|block| match &mut block.terminator {
                HirTerminator::Invoke {
                    operation: HirFallibleOperation::Call { target, .. },
                    ..
                } if *target == CallTarget::Local(provider) => Some(target),
                _ => None,
            })
    } else {
        fixture
            .hir
            .blocks
            .iter_mut()
            .flat_map(|block| &mut block.statements)
            .find_map(|statement| match &mut statement.kind {
                HirStatementKind::Call { target, .. } if *target == CallTarget::Local(provider) => {
                    Some(target)
                }
                _ => None,
            })
    };
    *target.expect("the relay calls the provider through the expected HIR operation") =
        CallTarget::Generated(Box::new(identity.clone()));

    let counts = [[1, 1], [2, 1], [1, 2], [2, 2]];
    let expected: [&[[usize; 2]]; 4] = [
        &[[2, 3]],
        &[[2, 3], [3, 3]],
        &[[2, 2], [2, 3]],
        &[[2, 2], [2, 3], [3, 2], [3, 3]],
    ];
    let providers = counts.map(|counts| {
        let mut summary = declaration.clone();
        summary.parameters[0].mutation = PublicCallMutationEffect::Writes;
        summary.parameters[1].mutation = PublicCallMutationEffect::Writes;
        summary.may_fail = invoke;
        summary.return_alias =
            FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
                ports: (0..4)
                    .map(|parameter| EntryPort::Value {
                        parameter,
                        path: Box::new([]),
                    })
                    .collect(),
                support_count: 2,
                success: store_replay_provider_lane(counts, false),
                error: if invoke {
                    store_replay_provider_lane(counts, true)
                } else {
                    Lane::Bottom
                },
                ..Default::default()
            }));
        summary
    });

    validate_public_call_summary_transition(&declaration, &providers[0])
        .expect("the provider starts with a legal singleton in each factor");
    fixture
        .hir
        .generated_call_summaries
        .insert(identity.clone(), providers[0].clone());
    let mut baseline = seed(&fixture);
    stabilize(&fixture, &mut baseline);
    let baseline_facts = baseline.analysis.public_call_summaries[&relay]
        .return_alias
        .facts()
        .expect("the relay has a settled baseline");
    assert!(!baseline_facts.is_transfer_bottom());
    let baseline_guards = assert_store_replay_rows(baseline_facts, expected[0], invoke);

    // All schedules start from the very same non-bottom relay, including the
    // batched delivery which skips the two-alternative intermediate solve.
    let mut finals = Vec::new();
    for schedule in [&[1, 3][..], &[2, 3], &[3]] {
        let mut report = baseline.clone();
        let mut previous = 0;
        for &next in schedule {
            assert_eq!(
                validate_public_call_summary_transition(&providers[previous], &providers[next])
                    .expect("provider delivery preserves its old transfer"),
                PublicCallSummaryTransition::Widened,
            );
            fixture
                .hir
                .generated_call_summaries
                .insert(identity.clone(), providers[next].clone());
            let prior = report.analysis.public_call_summaries[&relay].clone();
            report.metadata.refresh_inputs([relay]);
            stabilize(&fixture, &mut report);
            let current = &report.analysis.public_call_summaries[&relay];
            assert_eq!(
                validate_public_call_summary_transition(&prior, current)
                    .expect("replay preserves the previous guarded caller transfer"),
                PublicCallSummaryTransition::Widened,
            );
            let facts = current
                .return_alias
                .facts()
                .expect("the relay remains settled");
            assert_eq!(facts.ports, baseline_facts.ports);
            assert_eq!(facts.support_count, baseline_facts.support_count);
            assert_eq!(
                assert_store_replay_rows(facts, expected[next], invoke),
                baseline_guards,
                "guard paths changed on delivery of {:?}",
                counts[next]
            );
            previous = next;
        }
        finals.push(report);
    }

    let cold = cold(&fixture);
    for report in &finals {
        assert_eq!(
            report.analysis.public_call_summaries,
            cold.analysis.public_call_summaries,
        );
    }
    for report in finals.into_iter().chain([cold]) {
        check_borrows(
            &fixture.hir,
            &fixture.hir.type_environment,
            &fixture.packages,
            &fixture.paths,
            &fixture.strings,
            (
                report.analysis.public_call_summaries,
                &fixture.type_projection(),
            ),
        )
        .expect("every replay schedule and the cold solve must be free of borrow diagnostics");
    }
}

fn store_replay_provider_lane(counts: [usize; 2], error: bool) -> Lane {
    let scalar = |port| ValueRef {
        source: ValueSource::Scalar(ScalarSource::EntryValue(PortId(port))),
        access: PathAccess {
            restriction: None,
            derived_from: None,
        },
        dependencies: Vec::new(),
    };
    let components = counts
        .into_iter()
        .enumerate()
        .map(|(receiver, count)| Component {
            support: SupportId(receiver as u32),
            alternatives: (0..count)
                .map(|choice| {
                    // Start the error lane with the opposite sources so a
                    // success replay on that edge cannot satisfy the oracle.
                    let source = 2 + (receiver + choice + usize::from(error)) % 2;
                    Post {
                        cells: vec![(
                            CellPort::Edge(
                                ObjectRef::Entry(PortId(receiver as u32)),
                                CallField::Field(0),
                            ),
                            CellPost::Replace(vec![Some(scalar(source as u32))]),
                        )],
                        results: if error && receiver == 0 {
                            vec![(0, scalar(2))]
                        } else {
                            Vec::new()
                        },
                        ..Default::default()
                    }
                })
                .collect(),
        })
        .collect();
    Lane::Returning(Product::new(components).expect("two independent provider factors"))
}

fn assert_store_replay_rows(
    facts: &TypedCallAllocationFacts,
    expected: &[[usize; 2]],
    invoke: bool,
) -> [Vec<Vec<Literal>>; 2] {
    let cell = |parameter| {
        let root = facts
            .ports
            .iter()
            .position(|port| {
                matches!(port, EntryPort::Value { parameter: index, path }
                if *index == parameter && path.is_empty())
            })
            .expect("observed holder root");
        CellPort::Edge(ObjectRef::Entry(PortId(root as u32)), CallField::Field(0))
    };
    let cells = [cell(0), cell(1)];
    let scalar_parameter = |value: &ValueRef| {
        let ValueSource::Scalar(ScalarSource::EntryValue(port)) = value.source else {
            panic!("expected one concrete entry scalar, got {value:?}");
        };
        let EntryPort::Value { parameter, path } = &facts.ports[port.0 as usize] else {
            panic!("expected an input value port");
        };
        assert!(path.is_empty(), "expected an unprojected scalar input");
        *parameter
    };

    [(false, &facts.success), (true, &facts.error)].map(|(error, lane)| {
        let mut guards = Vec::new();
        let mut expected = expected.to_vec();
        if error {
            for pair in &mut expected {
                *pair = pair.map(|source| 5 - source);
            }
            expected.sort_unstable();
        }
        lane.visit_compatible(
            |_| Ok::<_, std::convert::Infallible>(None),
            |guard, product| {
                // A presentation that aliases the two destinations cannot
                // expose two distinct stores. Check every arm that does.
                let has_both_stores = |post: &Post| {
                    cells
                        .iter()
                        .all(|cell| post.cells.iter().any(|(key, _)| key == cell))
                };
                if !product
                    .components()
                    .iter()
                    .any(|component| component.alternatives.iter().any(has_both_stores))
                {
                    return Ok(());
                }
                let [component] = product.components() else {
                    panic!("expected one joint caller component under guard {guard:?}");
                };
                let mut actual = Vec::new();
                for post in &component.alternatives {
                    assert_eq!(post.coverage, Coverage::Complete, "guard {guard:?}");
                    assert_eq!(post.cells.len(), 2, "guard {guard:?}: {post:?}");
                    let pair = cells.each_ref().map(|cell| {
                        let (_, edit) = post
                            .cells
                            .iter()
                            .find(|(key, _)| key == cell)
                            .expect("every tuple in this arm writes both holders");
                        let CellPost::Replace(values) = edit else {
                            panic!("expected an exact store, got {edit:?}");
                        };
                        let [Some(value)] = values.as_slice() else {
                            panic!("expected one stored value, got {values:?}");
                        };
                        scalar_parameter(value)
                    });
                    let results = &post.results;
                    if error {
                        let [(0, left)] = results.as_slice() else {
                            panic!("expected one concrete error result, got {results:?}");
                        };
                        assert!(matches!(
                            left.source,
                            ValueSource::Scalar(ScalarSource::Independent)
                        ));
                    } else {
                        let [(0, left), (1, right)] = results.as_slice() else {
                            panic!("expected both concrete success results, got {results:?}");
                        };
                        assert_eq!([scalar_parameter(left), scalar_parameter(right)], pair);
                    }
                    actual.push(pair);
                }
                actual.sort_unstable();
                assert_eq!(
                    actual, expected,
                    "joint rows under guard {guard:?}, error={error}"
                );
                guards.push(guard.to_vec());
                Ok(())
            },
        )
        .unwrap();
        if !error || invoke {
            assert!(
                !guards.is_empty(),
                "no distinct-store arm, error={error}: {lane:?}"
            );
        } else {
            assert_eq!(lane, &Lane::Bottom);
        }
        guards
    })
}

fn roles_of(report: &BorrowCheckReport, id: FunctionId) -> &[usize] {
    report.metadata.indices[&id].validation_parameters()
}

fn stabilized(source: &str) -> (PreparedHirFixture, BorrowCheckReport) {
    let fixture = PreparedHirFixture::new(source);
    let mut report = seed(&fixture);
    stabilize(&fixture, &mut report);
    (fixture, report)
}

#[test]
fn validation_role_selection_covers_direct_and_forwarded_retarget() {
    let (direct, direct_report) =
        stabilized("f |dest ~{I32}|:\n    source ~= {1}\n    ~dest = source\n;\n");
    let direct_roles = roles_of(&direct_report, function(&direct, "f"));
    assert_eq!(direct_roles, [0]);

    let (forwarded, forwarded_report) = stabilized(
        "set |dest ~{I32}, source ~{I32}|:\n    ~dest = source\n;\n\
         f |dest ~{I32}|:\n    source ~= {1}\n    set(~dest, ~source)\n;\n",
    );
    assert_eq!(
        roles_of(&forwarded_report, function(&forwarded, "f")),
        [0],
        "forwarding a mutable formal through a retarget must select that formal",
    );
    assert_eq!(
        roles_of(&forwarded_report, function(&forwarded, "set")),
        [0, 1],
        "the retarget observes both formal roles in formal order",
    );

    let (result, report) = stabilized(
        r#"pick |source ~{I32}| -> {I32}:
    return source
;
both |source {I32}| -> {I32}, I32:
    return source, 1
;
maybe |source {I32}| -> {I32}, Error!:
    return source
;
call |dest ~{I32}, source ~{I32}|:
    ~dest = pick(~source)
;
multi |dest ~{I32}|:
    source ~= {1}
    ~dest, n = both(source)
;
recover |dest ~{I32}|:
    source ~= {1}
    ~dest = maybe(source) catch then source
;
"#,
    );
    assert_eq!(roles_of(&report, function(&result, "call")), [0, 1]);
    assert_eq!(roles_of(&report, function(&result, "multi")), [0]);
    assert_eq!(roles_of(&report, function(&result, "recover")), [0]);
}

#[test]
fn field_updates_with_and_without_a_loop_have_no_role_demand() {
    for source in [
        "Leaf = |item I32|\nf |metric ~Leaf|:\n    ~metric.item = metric.item + 1\n;\n",
        "Box = |items {I32}|\nf |metric ~Box|:\n    ~metric.items = {1}\n;\n",
        "Leaf = |item I32|\nf |metric ~Leaf, limit I32|:\n\
             loop metric.item < limit:\n        ~metric.item = metric.item + 1\n    ;\n;\n",
    ] {
        let (fixture, report) = stabilized(source);
        assert!(
            roles_of(&report, function(&fixture, "f")).is_empty(),
            "a field write does not observe the outer wrapper role: {source}"
        );
    }
}

#[test]
fn validation_rejects_missing_or_stale_role_index() {
    let mut fixture =
        PreparedHirFixture::new("f |dest ~{I32}|:\n    source ~= {1}\n    ~dest = source\n;\n");
    // Keep a leading unowned block until after indexing so compaction moves the body.
    let mut unused = fixture.hir.blocks[0].clone();
    unused.id = BlockId(fixture.hir.blocks.len() as u32);
    fixture.hir.blocks.insert(0, unused);
    fixture.hir.compact_block_ids();
    let mut report = seed(&fixture);
    stabilize(&fixture, &mut report);
    let id = function(&fixture, "f");
    let entry = report.metadata.bodies[&id].schema.as_ref().unwrap().entry;
    assert!(report.metadata.validation_index(id).is_some());
    fixture.hir.blocks.remove(0);
    let remap = fixture.hir.compact_block_ids();
    assert_ne!(remap.get(entry), Some(entry));
    report.metadata.apply_block_remap(&remap);
    assert!(report.metadata.indices.contains_key(&id));

    let validate = |report: &BorrowCheckReport| {
        check_borrows_attributed(
            &fixture.hir,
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
    };
    let assert_rejected = |result: Result<BorrowCheckReport, _>| {
        let error = result.expect_err("validation must refuse an unusable role index");
        assert_infrastructure_error_contains(
            &error,
            InfrastructureFailureKind::Internal,
            &["no fresh entry-role index"],
        );
    };
    assert_rejected(validate(&report));

    stabilize(&fixture, &mut report);
    validate(&report).expect("reindexing restores validation");
    report.metadata.invalidate_body(id);
    assert!(!report.metadata.indices.contains_key(&id));
    assert_rejected(validate(&report));
}

#[test]
fn i7_partial_binding_relay_bounds_unenumerated_link_targets() {
    use crate::compiler_frontend::public_call_summary::typed::{
        BindingPost, OpaqueClause, OpaqueDestination, OpaqueSources, OutputPort, Permission,
        Predicate, RetainedRoute, Role,
    };

    let mut fixture = PreparedHirFixture::new(
        r#"
provider |dest ~I32, origin ~I32, spare ~I32, value_only I32|:
    return
;
relay |dest ~I32, origin ~I32, spare ~I32, value_only I32|:
    provider(~dest, ~origin, ~spare, value_only)
;
"#,
    );
    let provider = function(&fixture, "provider");
    let relay = function(&fixture, "relay");
    let identity = generated("partial_binding");
    let declaration = seed(&fixture).analysis.public_call_summaries[&provider].clone();
    let target = fixture
        .hir
        .blocks
        .iter_mut()
        .flat_map(|block| &mut block.statements)
        .find_map(|statement| match &mut statement.kind {
            HirStatementKind::Call { target, .. } if *target == CallTarget::Local(provider) => {
                Some(target)
            }
            _ => None,
        })
        .expect("the relay uses an ordinary call");
    *target = CallTarget::Generated(Box::new(identity.clone()));

    let mut delivered = declaration.clone();
    delivered.parameters[0].mutation = PublicCallMutationEffect::Writes;
    delivered.return_alias =
        FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            ports: vec![
                EntryPort::Wrapper(0),
                EntryPort::Immediate(1),
                EntryPort::Wrapper(1),
            ],
            support_count: 1,
            success: Lane::Returning(
                Product::new(vec![Component {
                    support: SupportId(0),
                    alternatives: vec![Post {
                        // A projected alias has no immediate wrapper to enumerate.
                        // Sparse replay retains that partial coverage alongside the
                        // opaque suffix's enumerated link to the origin wrapper.
                        bindings: vec![(
                            ObjectRef::Entry(PortId(0)),
                            BindingPost::Link(
                                ObjectRef::Entry(PortId(1)),
                                RetainedRoute {
                                    access: PathAccess {
                                        restriction: Some(Permission::ReadOnly),
                                        derived_from: None,
                                    },
                                    dependencies: Vec::new(),
                                },
                            ),
                        )],
                        coverage: Coverage::Unresolved(vec![OpaqueClause {
                            destination: OpaqueDestination::Location(OutputPort::Binding(
                                ObjectRef::Entry(PortId(0)),
                            )),
                            sources: OpaqueSources {
                                links: vec![PortId(2)],
                                ..Default::default()
                            },
                        }]),
                        ..Default::default()
                    }],
                }])
                .unwrap(),
            ),
            ..Default::default()
        }));
    validate_public_call_summary_transition(&declaration, &delivered)
        .expect("the delivered prefix and certificate are legal");
    fixture
        .hir
        .generated_call_summaries
        .insert(identity, delivered);

    let mut report = seed(&fixture);
    stabilize(&fixture, &mut report);
    let facts = report.analysis.public_call_summaries[&relay]
        .return_alias
        .facts()
        .expect("the relay has a settled summary");
    let port = |key| {
        let index = facts.ports.iter().position(|port| *port == key).unwrap();
        PortId(index as u32)
    };
    let destination = port(EntryPort::Wrapper(0));
    let origin = port(EntryPort::Wrapper(1));
    let projected = port(EntryPort::Terminal(1));
    let omitted = port(EntryPort::Wrapper(2));
    let value_only = port(EntryPort::Value {
        parameter: 3,
        path: Box::default(),
    });
    let mut saw_partial_binding = false;
    facts
        .success
        .visit_compatible(
            |predicate| {
                Ok::<_, ()>(match predicate {
                    Predicate::Role(port, role) if port == destination => Some(role == Role::Slot),
                    Predicate::Role(port, role) if port == origin => {
                        Some(role == Role::ProjectedAlias)
                    }
                    _ => None,
                })
            },
            |_, product| {
                for post in product
                    .components()
                    .iter()
                    .flat_map(|part| &part.alternatives)
                {
                    let Coverage::Unresolved(clauses) = &post.coverage else {
                        continue;
                    };
                    for clause in clauses {
                        if clause.destination
                            != OpaqueDestination::Location(OutputPort::Binding(ObjectRef::Entry(
                                destination,
                            )))
                        {
                            continue;
                        }
                        assert!(
                            clause.sources.links.contains(&origin),
                            "enumerated link lost"
                        );
                        assert!(
                            clause.sources.links.contains(&projected),
                            "projected route lost"
                        );
                        assert!(
                            clause.sources.links.contains(&omitted),
                            "incomplete link bound"
                        );
                        assert!(
                            !clause.sources.links.contains(&value_only),
                            "value is not a link"
                        );
                        saw_partial_binding = true;
                    }
                }
                Ok(())
            },
        )
        .unwrap();
    assert!(
        saw_partial_binding,
        "the projected actual must exercise partial replay"
    );
}
