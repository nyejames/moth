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
use crate::compiler_frontend::hir::hir_side_table::{CallOperandDispatch, CallOperandStageKind};
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId, LocalId, RegionId};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::private_failure_lane::install_private_failure_lanes;
use crate::compiler_frontend::hir::statements::{HirStatementKind, HirWriteTarget};
use crate::compiler_frontend::hir::terminators::{
    HirAssertionMessageEvaluation, HirFallibleOperation, HirTerminator,
};
use crate::compiler_frontend::module_compilation::generated::infer_builtin_failure_summaries;
use crate::compiler_frontend::public_call_summary::typed::{
    CellPort, CellPost, Coverage, EntryPort, ObjectRef, PathAccess, PortId, Post,
    ReceiverDependency, ScalarSource, SupportId, TypedCallAllocationFacts, ValueRef, ValueSource,
    guard::{Guard, Literal, Predicate},
    lane::{Component, Lane, Product},
};
use crate::compiler_frontend::public_call_summary::{
    CallField, FunctionReturnAliasSummary, PublicCallMutationEffect, PublicCallSummary,
    PublicCallSummaryTransition, validate_call_allocation_transition,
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
    let old_entry = fixture.hir.functions[report.metadata.bodies[&caller].position].entry;
    let old_index = report.metadata.indices[&caller].clone();
    assert_eq!(report.metadata.callers[&leaf].len(), 1);

    fixture.hir.blocks.remove(0);
    let remap = fixture.hir.compact_block_ids();
    assert_ne!(remap.get(old_entry), Some(old_entry));
    report.metadata.apply_block_remap(&remap);
    assert!(report.metadata.pending().is_empty());
    assert!(report.metadata.validation_index(caller).is_none());
    let mut remap_only = report.clone();
    stabilize(&fixture, &mut report);
    assert!(report.metadata.visits.is_empty());
    assert!(old_index.same_canonical_schema(report.metadata.validation_index(caller).unwrap()));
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
    let retained = remap_only.analysis.public_call_summaries[&caller].clone();
    let error = stabilize_call_metadata(
        &fixture.hir,
        &fixture.hir.type_environment,
        &fixture.packages,
        &fixture.paths,
        &fixture.strings,
        &fixture.type_projection(),
        &mut remap_only,
        None,
    )
    .expect_err("a block remap cannot authorise a structural rewrite");
    assert_infrastructure_error_contains(
        &error,
        InfrastructureFailureKind::Internal,
        &["Block remap changed the borrow metadata schema"],
    );
    assert_eq!(remap_only.analysis.public_call_summaries[&caller], retained);
    assert!(remap_only.metadata.validation_index(caller).is_none());

    report.metadata.refresh_inputs([caller, caller]);
    assert_eq!(report.metadata.pending(), &FxHashSet::from_iter([caller]));
    assert!(old_index.same_canonical_schema(report.metadata.validation_index(caller).unwrap()));
    report.invalidate_call_metadata(&fixture.hir, [caller]);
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
fn i7_partial_block_remap_preserves_relay_schema_with_indexed_recursive_helper() {
    use crate::compiler_frontend::public_call_summary::typed::guard::IdentityKind;

    let mut fixture = PreparedHirFixture::new(
        r#"Holder = |tag I32|
helper |choose Bool| -> I32:
    if choose:
        return 7
    ;
    return helper(choose)
;
gate |left Holder, right Holder|:
    return
;
relay |left Holder, right Holder, choose Bool| -> I32:
    gate(left, right)
    return helper(choose)
;
padding || -> I32:
    return 8
;
"#,
    );
    let helper = function(&fixture, "helper");
    let gate = function(&fixture, "gate");
    let relay = function(&fixture, "relay");
    let padding = function(&fixture, "padding");
    let identity = generated("partial_remap_gate");
    assert_eq!(
        retarget_generated_calls(&mut fixture, gate, &identity, 0).len(),
        1
    );

    let mut unremapped = seed(&fixture);
    let declaration = &unremapped.analysis.public_call_summaries[&gate];
    let mut provider = declaration.clone();
    provider.return_alias = FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
        ports: (0..2)
            .map(|parameter| EntryPort::Value {
                parameter,
                path: Box::new([]),
            })
            .collect(),
        success: Lane::guarded(
            Guard::new([(
                Predicate::Equal(IdentityKind::Allocation, PortId(0), PortId(1)),
                true,
            )])
            .unwrap(),
            Product::default(),
        ),
        ..Default::default()
    }));
    validate_public_call_summary_transition(declaration, &provider).unwrap();
    let entry = |id| fixture.hir.functions[unremapped.metadata.bodies[&id].position].entry;
    let (helper_entry, relay_entry, padding_entry) = (entry(helper), entry(relay), entry(padding));
    let block = fixture.hir.block(relay_entry).unwrap();
    assert!(matches!(block.terminator, HirTerminator::Return(_)));
    let mut targets = block.statements.iter().filter_map(|statement| {
        if let HirStatementKind::Call { target, .. } = &statement.kind {
            Some(target)
        } else {
            None
        }
    });
    assert!(matches!(targets.next(), Some(CallTarget::Generated(target)) if **target == identity));
    assert_eq!(targets.next(), Some(&CallTarget::Local(helper)));
    assert_eq!(targets.next(), None);
    fixture
        .hir
        .generated_call_summaries
        .insert(identity, provider);

    stabilize(&fixture, &mut unremapped);
    assert!(
        unremapped.metadata.callers[&helper]
            .contains(&unremapped.metadata.bodies[&helper].position)
    );
    assert!(
        unremapped.analysis.public_call_summaries[&relay]
            .return_alias
            .facts()
            .unwrap()
            .success
            .can_return()
    );

    // Move the relay without pulling its recursive dependency into the index rebuild.
    fixture
        .hir
        .blocks
        .swap(relay_entry.0 as usize, padding_entry.0 as usize);
    let remap = fixture.hir.compact_block_ids();
    assert_eq!(remap.get(relay_entry), Some(padding_entry));
    assert_eq!(remap.get(helper_entry), Some(helper_entry));

    let fresh = cold(&fixture);
    let scope = FxHashSet::from_iter([relay]);
    for dirty in [false, true] {
        let mut scoped = unremapped.clone();
        scoped.metadata.apply_block_remap(&remap);
        assert!(scoped.metadata.pending().is_empty());
        assert_eq!(
            scoped
                .metadata
                .work_functions(&fixture.hir)
                .collect::<FxHashSet<_>>(),
            FxHashSet::from_iter([relay, padding])
        );
        assert!(scoped.metadata.validation_index(helper).is_some());
        if dirty {
            scoped.invalidate_call_metadata(&fixture.hir, [relay]);
            assert_eq!(scoped.metadata.pending(), &scope);
        }
        stabilize_call_metadata(
            &fixture.hir,
            &fixture.hir.type_environment,
            &fixture.packages,
            &fixture.paths,
            &fixture.strings,
            &fixture.type_projection(),
            &mut scoped,
            Some(&scope),
        )
        .expect("scoped relay rebuild must agree with the unchanged recursive dependency");
        assert_eq!(
            scoped.metadata.visits.get(&relay).copied(),
            dirty.then_some(1)
        );
        assert!(scoped.metadata.visits.keys().all(|&id| id == relay));
        for id in [relay, helper, padding] {
            assert!(
                scoped
                    .metadata
                    .has_same_canonical_schema(&unremapped.metadata, id)
            );
            assert!(
                scoped
                    .metadata
                    .has_same_canonical_schema(&fresh.metadata, id)
            );
        }
        assert_eq!(
            scoped.analysis.public_call_summaries,
            unremapped.analysis.public_call_summaries
        );
        assert_eq!(
            scoped.analysis.public_call_summaries,
            fresh.analysis.public_call_summaries
        );
    }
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
    report.invalidate_call_metadata(&fixture.hir, [root]);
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
    report.metadata.refresh_inputs([root]);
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
fn generated_result_delivery_keeps_the_solved_caller_schema() {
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
    let relay_schema = report.metadata.indices[&relay].clone();
    let caller_schema = report.metadata.indices[&caller].clone();

    fixture
        .hir
        .generated_call_summaries
        .insert(identity.clone(), settled_input);
    report.metadata.refresh_inputs([relay]);
    assert_eq!(report.analysis.public_call_summaries[&relay], prior);
    assert_eq!(report.metadata.pending(), &FxHashSet::from_iter([relay]));
    assert!(report.metadata.unindexed.is_empty());
    stabilize(&fixture, &mut report);
    let widened = &report.analysis.public_call_summaries[&relay];
    let widened_facts = widened.return_alias.facts().unwrap();
    assert_eq!(widened_facts.ports, prior_facts.ports);
    assert_eq!(widened_facts.support_count, prior_facts.support_count);
    assert_eq!(
        validate_public_call_summary_transition(&prior, widened).unwrap(),
        PublicCallSummaryTransition::Widened
    );
    assert!(relay_schema.same_canonical_schema(report.metadata.validation_index(relay).unwrap()));
    assert!(caller_schema.same_canonical_schema(report.metadata.validation_index(caller).unwrap()));
    assert_eq!(report.metadata.visits[&relay], 1);
    assert_eq!(report.metadata.visits[&caller], 1);
    assert_eq!(
        report.analysis.public_call_summaries,
        cold(&fixture).analysis.public_call_summaries
    );

    // Deliberately retract the delivered row without opening a new graph epoch.
    let retained = report.analysis.public_call_summaries[&relay].clone();
    fixture
        .hir
        .generated_call_summaries
        .insert(identity, pending_input);
    report.metadata.refresh_inputs([relay]);
    assert_typed_transition_rejected(&fixture, &mut report);
    assert_eq!(report.analysis.public_call_summaries[&relay], retained);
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
        report.metadata.refresh_inputs([id]);
        assert_typed_transition_rejected(&fixture, &mut report);
        assert_eq!(
            report.analysis.public_call_summaries[&id].return_alias,
            prior
        );
    }
}

#[test]
fn entry_port_growth_requires_a_graph_reset_even_from_known_bottom() {
    let fixture = PreparedHirFixture::new("leaf |value ~I32|:\n    return\n;\n");
    let declaration = seed(&fixture)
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
    let mut returning = declaration;
    returning.parameters[0].mutation = PublicCallMutationEffect::Writes;
    returning.return_alias = FunctionReturnAliasSummary::Known(Box::new(returning_facts.clone()));

    let mut grown = returning_facts.clone();
    grown.ports.push(EntryPort::Value {
        parameter: 0,
        path: Box::default(),
    });
    let mut grown_bottom = returning.clone();
    grown_bottom.return_alias =
        FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            success: Lane::Bottom,
            may_retain: vec![],
            ..grown.clone()
        }));
    let mut grown_returning = returning.clone();
    grown_returning.return_alias = FunctionReturnAliasSummary::Known(Box::new(grown));
    let mut without_retention = returning.clone();
    without_retention.return_alias =
        FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            may_retain: vec![],
            ..returning_facts.clone()
        }));
    let mut without_mutation = returning.clone();
    without_mutation.parameters[0].mutation = PublicCallMutationEffect::NoWrite;
    let mut without_return = returning.clone();
    without_return.return_alias =
        FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            success: Lane::Bottom,
            ..returning_facts
        }));
    for invalid in [
        &grown_returning,
        &grown_bottom,
        &without_return,
        &without_retention,
        &without_mutation,
    ] {
        assert!(validate_public_call_summary_transition(&returning, invalid).is_err());
    }

    assert!(
        grown_bottom
            .return_alias
            .facts()
            .unwrap()
            .is_transfer_bottom()
    );
    assert!(validate_public_call_summary_transition(&grown_bottom, &returning).is_err());
    for previous in [&returning, &grown_bottom] {
        let mut reset = previous.clone();
        reset.reset_graph_payload();
        for next in [&grown_bottom, &returning] {
            assert_eq!(
                validate_public_call_summary_transition(&reset, next).unwrap(),
                PublicCallSummaryTransition::Widened
            );
        }
    }
}

#[test]
fn a_fixed_support_must_contain_every_old_result_alternative() {
    let fixture = PreparedHirFixture::new("leaf |x I32, y I32| -> I32:\n    return x\n;\n");
    let declaration = seed(&fixture)
        .analysis
        .public_call_summaries
        .remove(&function(&fixture, "leaf"))
        .unwrap();
    let ports = vec![
        EntryPort::Value {
            parameter: 0,
            path: Box::default(),
        },
        EntryPort::Value {
            parameter: 1,
            path: Box::default(),
        },
    ];
    let summary = |entries: &[PortId]| {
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
            .chain(
                entries
                    .iter()
                    .map(|&id| result(ScalarSource::EntryValue(id))),
            )
            .collect();
        let mut summary = declaration.clone();
        summary.return_alias =
            FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
                ports: ports.clone(),
                support_count: 1,
                success: Lane::Returning(
                    Product::new(vec![Component {
                        support: SupportId(0),
                        alternatives,
                    }])
                    .unwrap(),
                ),
                ..Default::default()
            }));
        summary
    };

    let prior = summary(&[PortId(0)]);
    let narrowed = summary(&[PortId(1)]);
    let error = validate_public_call_summary_transition(&prior, &narrowed)
        .expect_err("an added result alternative does not replace a prior alternative");
    assert_eq!(
        error.message.as_ref(),
        "public call summary allocation facts: typed call postconditions narrowed"
    );
    let widened = summary(&[PortId(0), PortId(1)]);
    assert_eq!(
        validate_public_call_summary_transition(&prior, &widened).unwrap(),
        PublicCallSummaryTransition::Widened
    );
}

#[test]
fn fixed_schema_preserves_unresolved_coverage_as_a_whole_row() {
    use crate::compiler_frontend::public_call_summary::typed::{
        Coverage, OpaqueClause, OpaqueDestination, OutputPort, PathAccess, Post, ScalarSource,
        SupportId, TypedCallAllocationFacts, ValueRef, ValueSource,
        lane::{Component, Lane, Product},
    };

    let returning = |alternatives| {
        Lane::Returning(
            Product::new(vec![Component {
                support: SupportId(0),
                alternatives,
            }])
            .unwrap(),
        )
    };
    let unresolved = Post {
        coverage: Coverage::Unresolved(vec![OpaqueClause {
            access: Default::default(),
            destination: OpaqueDestination::Location(OutputPort::Result(0)),
            sources: Default::default(),
        }]),
        ..Default::default()
    };
    let concrete = Post {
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
    };
    let unknown = TypedCallAllocationFacts {
        support_count: 1,
        success: returning(vec![unresolved.clone()]),
        ..Default::default()
    };
    let precise = TypedCallAllocationFacts {
        success: returning(vec![concrete.clone()]),
        ..unknown.clone()
    };
    let widened = TypedCallAllocationFacts {
        success: returning(vec![unresolved, concrete]),
        ..unknown.clone()
    };
    let declaration = PublicCallSummary {
        parameters: vec![],
        return_alias: FunctionReturnAliasSummary::Pending,
        escapes_builtin_failure: false,
        uses_fast_semantics: false,
        may_trap: false,
        may_fail: false,
    };
    let unknown = PublicCallSummary {
        return_alias: FunctionReturnAliasSummary::Known(Box::new(unknown)),
        ..declaration.clone()
    };
    let precise = PublicCallSummary {
        return_alias: FunctionReturnAliasSummary::Known(Box::new(precise)),
        ..declaration.clone()
    };
    let widened = PublicCallSummary {
        return_alias: FunctionReturnAliasSummary::Known(Box::new(widened)),
        ..declaration
    };
    let outcomes = Some((Some(1), false));
    assert!(validate_call_allocation_transition(Some(&unknown), &precise, outcomes).is_err());
    assert!(validate_call_allocation_transition(Some(&precise), &unknown, outcomes).is_err());
    for before in [&unknown, &precise] {
        assert_eq!(
            validate_call_allocation_transition(Some(before), &widened, outcomes).unwrap(),
            PublicCallSummaryTransition::Widened
        );
    }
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
fn editing_a_body_resets_all_reverse_dependants_before_extraction() {
    let mut fixture = PreparedHirFixture::new(concat!(
        "leaf || -> I32:\n",
        "    scratch ~I32 = 0\n",
        "    ~scratch = 1\n",
        "    return 7\n;\n",
        "caller || -> I32:\n    return leaf()\n;\n",
        "top || -> I32:\n    return caller()\n;\n",
    ));
    let leaf = function(&fixture, "leaf");
    let caller = function(&fixture, "caller");
    let mut report = seed(&fixture);
    stabilize(&fixture, &mut report);
    let top = function(&fixture, "top");
    let rewrite_closure = FxHashSet::from_iter([leaf, caller, top]);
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

    report.invalidate_call_metadata(&fixture.hir, [leaf, leaf]);
    assert_eq!(report.metadata.pending(), &rewrite_closure);
    for id in rewrite_closure {
        assert!(!report.metadata.indices.contains_key(&id));
        assert_eq!(
            report.analysis.public_call_summaries[&id].return_alias,
            FunctionReturnAliasSummary::Pending
        );
    }
    stabilize(&fixture, &mut report);
    assert_eq!(
        report.analysis.public_call_summaries,
        cold(&fixture).analysis.public_call_summaries
    );
}

#[test]
fn i7_resultless_guarded_gate_weakens_structural_reach() {
    use crate::compiler_frontend::analysis::borrow_checker::state::BorrowState;
    use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::bindings::BindingSpec;
    use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::{
        CellId, WrapperId,
    };
    use crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_capture::boundary_child;
    use crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_sparse::replay_sparse_call;
    use crate::compiler_frontend::analysis::borrow_checker::transfer::access::layer::capture_boundary_value;
    use crate::compiler_frontend::analysis::borrow_checker::transfer::{
        OperationView, SparseBlockView, transfer_sparse_block,
    };
    use crate::compiler_frontend::hir::hir_side_table::CallOperandDispatch;
    use crate::compiler_frontend::public_call_summary::typed::guard::{
        Guard, IdentityKind, Predicate,
    };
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
                   scheduled_terminator, structural_calls: &[usize], structural_terminator,
                   retained: &mut _| {
            let orders: Vec<_> = block.statements.iter()
                .map(|statement| layout.statement_order_or_unknown(statement.id))
                .collect();
            transfer_sparse_block::<()>(context, SparseBlockView {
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
                replay: None,
            }, block, state, retained, (), None, &mut Default::default()).unwrap()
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
                Rc::new(state).into(),
                &selected,
                &scheduled_statements,
                selected_call || !invoke,
                scheduled && invoke,
                statement.as_slice(),
                invoke,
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
                    !state.state.has_held_call_operands(),
                    "releases the call's staged operands"
                );
                let batch = edge.success.sparse.clone().expect("guarded success lane");
                let mut incoming = Vec::new();
                replay_sparse_call::<()>(
                    &context,
                    block.id,
                    &[],
                    operations,
                    batch,
                    &[],
                    layout.terminator_order_or_unknown(block.id),
                    Rc::clone(&state.state),
                    (),
                    |branch, _| incoming.push(branch),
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
                        Rc::clone(incoming).into(),
                        &statements,
                        &[],
                        true,
                        false,
                        &[],
                        false,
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
            let state = &state.state;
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
    use crate::compiler_frontend::analysis::borrow_checker::state::BorrowState;
    use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::bindings::BindingSpec;
    use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::WrapperId;
    use crate::compiler_frontend::analysis::borrow_checker::transfer::OperationView;
    use crate::compiler_frontend::analysis::borrow_checker::transfer::access::layer::capture_boundary_value;
    use crate::compiler_frontend::public_call_summary::typed::guard::{
        Guard, IdentityKind, Predicate,
    };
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
    use crate::compiler_frontend::analysis::borrow_checker::state::store::TypedStore;
    use crate::compiler_frontend::analysis::borrow_checker::state::{
        BorrowState, CapturedValue, StoredValue,
    };
    use crate::compiler_frontend::analysis::borrow_checker::transfer::access::call_capture::boundary_child;
    use crate::compiler_frontend::public_call_summary::typed::guard::{
        Guard, IdentityKind, Predicate,
    };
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
    entry.publish_store(&TypedStore::replace_cells(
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
    ));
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
    layout: &super::super::state::layout::FunctionLayout,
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
    transfer_sparse_block::<()>(
        &checker.transfer_context(function),
        SparseBlockView {
            operations: OperationView::from_layout(layout),
            statement_orders: &orders,
            statement_positions: &selected,
            scheduled_positions: &[],
            terminator_order: layout.terminator_order_or_unknown(block.id),
            transfer_terminator: true,
            scheduled_terminator: false,
            structural_calls: omitted_call.as_slice(),
            structural_terminator: false,
            call_components: None,
            replay: None,
        },
        block,
        std::rc::Rc::clone(entry).into(),
        &mut Default::default(),
        (),
        None,
        &mut Default::default(),
    )
    .unwrap()
    .into_iter()
    .map(|(branch, _)| branch.state)
    .collect()
}

#[test]
fn i7_scalar_result_pair_and_terminal_keep_one_provenance() {
    use crate::compiler_frontend::public_call_summary::typed::{
        ReceiverDependency,
        guard::{Predicate, Role},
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
            &crate::compiler_frontend::public_call_summary::typed::guard::ProjectionCongruence::new(
                &facts.ports,
            ),
            |predicate| {
                Ok::<_, ()>(match predicate {
                    Predicate::Role(_, role) => Some(role == Role::Slot),
                    _ => None,
                })
            },
            |guard, product| {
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
                    let expected = boundary_value_port(facts, source + 2, &[]).unwrap();
                    assert_eq!(*loan, allocation_representative(facts, guard, expected));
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
        let loans = |value: &ValueRef| {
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
                        *port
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
                &crate::compiler_frontend::public_call_summary::typed::guard::ProjectionCongruence::new(&facts.ports),
                |_| Ok::<_, ()>(None),
                |guard, product| {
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
                        let receiver = |parameter| {
                            let port = boundary_value_port(facts, parameter, &[]).unwrap();
                            allocation_representative(facts, guard, port)
                        };
                        assert_eq!(loans(first), [receiver(first_source + 2)]);
                        let mut second_loans = vec![receiver(second_source + 2), receiver(5)];
                        second_loans.sort_unstable();
                        second_loans.dedup();
                        assert_eq!(loans(second), second_loans);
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
                access: Default::default(),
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
                &crate::compiler_frontend::public_call_summary::typed::guard::ProjectionCongruence::new(&facts.ports),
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
            let congruence = crate::compiler_frontend::public_call_summary::typed::guard::ProjectionCongruence::new(&facts.ports);
            facts.success.visit_compatible(&congruence, |_| Ok::<_, ()>(None), |guard, product| {
                for (slot, value) in product.components().iter().flat_map(|component| &component.alternatives)
                    .flat_map(|post| &post.results)
                {
                    let receiver = allocation_representative(
                        facts, guard, boundary_value_port(facts, *slot + 3, &[]).unwrap(),
                    );
                    if let ValueSource::Allocation(ObjectRef::Entry(source)) = value.source {
                        let expected = boundary_value_port(facts, *slot, &[]).unwrap();
                        assert_eq!(
                            allocation_representative(facts, guard, source),
                            allocation_representative(facts, guard, expected),
                            "{pack} leaked a sibling or reserved value",
                        );
                        assert!(value.dependencies.iter().any(|dependency| matches!(
                            dependency,
                            ReceiverDependency::Known(receivers)
                                if receivers.iter().any(|object| matches!(object, ObjectRef::Entry(port)
                                    if *port == receiver))
                        )), "{pack} lost the certified receiver loan: {value:?}");
                        matched[*slot] = true;
                    }
                    for dependency in &value.dependencies {
                        if let ReceiverDependency::Known(receivers) = dependency {
                            for borrowed in receivers {
                                if let ObjectRef::Entry(port) = borrowed {
                                    assert_eq!(*port, receiver, "{pack} leaked a sibling loan");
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
    if !invoke {
        let joint =
            |rows: &[[usize; 2]], omit_right: bool, dependency: Option<ReceiverDependency>| {
                let Lane::Returning(product) = store_replay_provider_lane([2, 2], false) else {
                    unreachable!("the provider always returns");
                };
                let [left, right] = product.components() else {
                    unreachable!("two independently generated stores");
                };
                let alternatives = rows
                    .iter()
                    .map(|&[a, b]| {
                        let mut post = left.alternatives[a].clone();
                        if !omit_right {
                            post.cells.extend_from_slice(&right.alternatives[b].cells);
                            if let Some(dependency) = &dependency {
                                let CellPost::Replace(values) = &mut post.cells[1].1 else {
                                    unreachable!("the right store replaces its field");
                                };
                                values[0]
                                    .as_mut()
                                    .unwrap()
                                    .dependencies
                                    .push(dependency.clone());
                            }
                        }
                        post
                    })
                    .collect();
                let mut delivered = providers[3].clone();
                let FunctionReturnAliasSummary::Known(facts) = &mut delivered.return_alias else {
                    unreachable!("settled provider");
                };
                facts.success = Lane::Returning(
                    Product::new(vec![Component {
                        support: SupportId(0),
                        alternatives,
                    }])
                    .unwrap(),
                );
                delivered
            };
        let split_prior = joint(&[[0, 0]], false, None);
        let all = joint(&[[0, 0], [0, 1], [1, 0], [1, 1]], false, None);
        assert_eq!(
            validate_public_call_summary_transition(&split_prior, &all).unwrap(),
            PublicCallSummaryTransition::Widened
        );
        fixture
            .hir
            .generated_call_summaries
            .insert(identity.clone(), split_prior.clone());
        let mut joint_report = seed(&fixture);
        stabilize(&fixture, &mut joint_report);
        let prior = joint_report.analysis.public_call_summaries[&relay].clone();
        let prior_index = joint_report.metadata.indices[&relay].clone();
        let missing_store = joint(&[[0, 0]], true, None);
        assert!(validate_public_call_summary_transition(&split_prior, &missing_store).is_err());
        fixture
            .hir
            .generated_call_summaries
            .insert(identity.clone(), missing_store);
        joint_report.metadata.refresh_inputs([relay]);
        assert_typed_transition_rejected(&fixture, &mut joint_report);
        assert_eq!(joint_report.analysis.public_call_summaries[&relay], prior);

        let loaned = joint(
            &[[0, 0]],
            false,
            Some(ReceiverDependency::Known(vec![ObjectRef::Entry(PortId(0))])),
        );
        let checker = super::BorrowChecker::new(
            &fixture.hir,
            &fixture.hir.type_environment,
            &fixture.packages,
            &fixture.paths,
            &fixture.strings,
        );
        let provider_body = fixture
            .hir
            .functions
            .iter()
            .find(|f| f.id == provider)
            .unwrap();
        let returns = provider_body.return_contract.ordinary().unwrap();
        for summary in [&loaned, &split_prior] {
            validate_call_allocation_transition(
                None,
                summary,
                Some((Some(returns.success().len()), returns.is_fallible())),
            )
            .unwrap();
            summary
                .return_alias
                .facts()
                .unwrap()
                .validate_layout_after_shape(&checker.local_allocation_layout(provider_body))
                .unwrap();
        }
        assert!(validate_public_call_summary_transition(&loaned, &split_prior).is_err());
        fixture
            .hir
            .generated_call_summaries
            .insert(identity.clone(), loaned);
        let mut loan_report = seed(&fixture);
        stabilize(&fixture, &mut loan_report);
        let loan_prior = loan_report.analysis.public_call_summaries[&relay].clone();
        let mut stripped = loan_prior.clone();
        let FunctionReturnAliasSummary::Known(facts) = &mut stripped.return_alias else {
            unreachable!("the relay settled with the receiver dependency");
        };
        let mut success = Lane::Bottom;
        let mut guarded_loan = false;
        facts
            .success
            .visit_compatible(
                &crate::compiler_frontend::public_call_summary::typed::guard::ProjectionCongruence::new(&facts.ports),
                |_| Ok::<_, std::convert::Infallible>(None),
                |guard, product| {
                    let mut components = product.components().to_vec();
                    for post in components
                        .iter_mut()
                        .flat_map(|part| &mut part.alternatives)
                    {
                        for value in post
                            .cells
                            .iter_mut()
                            .flat_map(|(_, edit)| match edit {
                                CellPost::Replace(values) | CellPost::WeakJoin(values) => values,
                            })
                            .flatten()
                            .chain(post.results.iter_mut().map(|(_, value)| value))
                        {
                            guarded_loan |= !guard.is_empty() && !value.dependencies.is_empty();
                            value.dependencies.clear();
                        }
                    }
                    success = success.union(&Lane::guarded(
                        Guard::new(guard.iter().copied()).unwrap(),
                        Product::new(components).unwrap(),
                    ));
                    Ok(())
                },
            )
            .unwrap();
        assert!(
            guarded_loan,
            "the relay must export a dependency-bearing guarded row"
        );
        facts.success = success;
        assert_eq!(stripped, prior, "only receiver dependencies may differ");

        fixture
            .hir
            .generated_call_summaries
            .insert(identity.clone(), split_prior);
        let visits = loan_report.metadata.visit_count(relay);
        loan_report.metadata.refresh_inputs([relay]);
        assert_typed_transition_rejected(&fixture, &mut loan_report);
        assert_eq!(loan_report.metadata.visit_count(relay), visits + 1);
        assert_eq!(
            loan_report.analysis.public_call_summaries[&relay],
            loan_prior
        );

        fixture
            .hir
            .generated_call_summaries
            .insert(identity.clone(), all.clone());
        joint_report.metadata.refresh_inputs([relay]);
        stabilize(&fixture, &mut joint_report);
        let prior = joint_report.analysis.public_call_summaries[&relay].clone();
        assert!(prior_index.same_canonical_schema(&joint_report.metadata.indices[&relay]));
        assert_store_replay_rows(prior.return_alias.facts().unwrap(), expected[3], false);
        assert_eq!(prior, finals[0].analysis.public_call_summaries[&relay]);

        let diagonal = joint(&[[0, 0], [1, 1]], false, None);
        assert!(validate_public_call_summary_transition(&all, &diagonal).is_err());
        fixture
            .hir
            .generated_call_summaries
            .insert(identity.clone(), diagonal);
        joint_report.metadata.refresh_inputs([relay]);
        assert_typed_transition_rejected(&fixture, &mut joint_report);
        assert_eq!(joint_report.analysis.public_call_summaries[&relay], prior);
        fixture
            .hir
            .generated_call_summaries
            .insert(identity, providers[3].clone());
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

#[test]
fn i7_recursive_requeue_cannot_drop_a_nonbottom_alternative() {
    let fixture = PreparedHirFixture::new(
        r#"left |first I32, second I32, choose Bool| -> I32:
    if choose:
        return first
    ;
    return right(first, second, choose)
;
right |first I32, second I32, choose Bool| -> I32:
    if choose:
        return second
    ;
    return left(first, second, choose)
;
"#,
    );
    let left = function(&fixture, "left");
    let right = function(&fixture, "right");
    let mut report = seed(&fixture);
    stabilize(&fixture, &mut report);
    let cold = cold(&fixture);
    for id in [left, right] {
        let summary = &report.analysis.public_call_summaries[&id];
        assert_eq!(summary, &cold.analysis.public_call_summaries[&id]);
        let facts = summary.return_alias.facts().unwrap();
        let Lane::Returning(product) = &facts.success else {
            panic!("both recursive fallback paths return");
        };
        let [component] = product.components() else {
            panic!("the two fallback sites occupy one result support");
        };
        let mut parameters = component
            .alternatives
            .iter()
            .map(|post| {
                let [(_, value)] = post.results.as_slice() else {
                    panic!("expected one result per guarded tuple");
                };
                let ValueSource::Scalar(ScalarSource::EntryValue(port)) = value.source else {
                    panic!("fallback has exact input provenance");
                };
                port.parameter(&facts.ports)
            })
            .collect::<Vec<_>>();
        parameters.sort_unstable();
        assert_eq!(parameters, [0, 1]);
        assert!(report.metadata.visit_count(id) > 1, "non-bottom revisit");
    }

    let settled = &report.analysis.public_call_summaries[&left];
    let facts = settled.return_alias.facts().unwrap();
    let Lane::Returning(product) = &facts.success else {
        unreachable!("recursive success lane");
    };
    let first = boundary_value_port(facts, 0, &[]).expect("the first fallback source");
    let mut components = product.components().to_vec();
    let component = &mut components[0];
    let mut impossible = component.alternatives[0].clone();
    impossible.results[0].1.source = ValueSource::Scalar(ScalarSource::Independent);
    component.alternatives.push(impossible);
    let extra = Product::new(components).unwrap();
    let guarded = facts.success.union(&Lane::guarded(
        Guard::new([(Predicate::Writable(first), false)]).unwrap(),
        extra.clone(),
    ));
    assert!(matches!(guarded, Lane::Decision(_)));
    for success in [Lane::Returning(extra), guarded] {
        let mut prior = settled.clone();
        prior.return_alias =
            FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
                success,
                ..facts.clone()
            }));
        assert_eq!(
            validate_public_call_summary_transition(settled, &prior).unwrap(),
            PublicCallSummaryTransition::Widened,
        );
        let mut replay = report.clone();
        replay
            .analysis
            .public_call_summaries
            .insert(left, prior.clone());
        replay.metadata.refresh_inputs([left]);
        assert_typed_transition_rejected(&fixture, &mut replay);
        assert_eq!(replay.analysis.public_call_summaries[&left], prior);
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
            &crate::compiler_frontend::public_call_summary::typed::guard::ProjectionCongruence::new(
                &facts.ports,
            ),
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

    // The mixed result update and Invoke both transfer existing operand loads
    // into validation liveness without treating result definitions as loads.
    let checker = super::BorrowChecker::new(
        &result.hir,
        &result.hir.type_environment,
        &result.packages,
        &result.paths,
        &result.strings,
    );
    for name in ["multi", "recover"] {
        let id = function(&result, name);
        let function = result
            .hir
            .functions
            .iter()
            .find(|body| body.id == id)
            .unwrap();
        let blocks = checker.collect_reachable_blocks(function).unwrap();
        let unindexed = checker.build_function_layout(function, &blocks).unwrap();
        let indexed = checker
            .build_function_layout_with_index(
                function,
                &blocks,
                Some(report.metadata.validation_index(id).unwrap()),
            )
            .unwrap();
        assert_eq!(
            indexed.local_first_write_order,
            unindexed.local_first_write_order
        );
        assert_eq!(indexed.local_last_use_order, unindexed.local_last_use_order);
        assert_eq!(
            indexed.block_local_max_use_order,
            unindexed.block_local_max_use_order
        );
        assert_eq!(indexed.may_use_from_block, unindexed.may_use_from_block);
        assert_eq!(indexed.must_use_from_block, unindexed.must_use_from_block);
        assert_eq!(
            indexed.may_assign_from_block,
            unindexed.may_assign_from_block
        );
    }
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
    let entry = fixture.hir.functions[report.metadata.bodies[&id].position].entry;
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
            &["no fresh entry plan"],
        );
    };
    assert_rejected(validate(&report));

    stabilize(&fixture, &mut report);
    validate(&report).expect("reindexing restores validation");
    report.invalidate_call_metadata(&fixture.hir, [id]);
    assert!(!report.metadata.indices.contains_key(&id));
    assert_rejected(validate(&report));
}

#[test]
fn i7_partial_binding_relay_bounds_unenumerated_link_targets() {
    use crate::compiler_frontend::public_call_summary::typed::{
        BindingPost, OpaqueClause, OpaqueDestination, OpaqueSources, OutputPort, Permission,
        RetainedRoute,
        guard::{Predicate, Role},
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
                            access: Default::default(),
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
            &crate::compiler_frontend::public_call_summary::typed::guard::ProjectionCongruence::new(
                &facts.ports,
            ),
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

#[test]
fn i7_nested_resultless_store_routes_survive_a_relay_and_caller() {
    use crate::compiler_frontend::public_call_summary::CallResultPath;
    use crate::compiler_frontend::public_call_summary::typed::{
        ExportPort, Permission,
        guard::{IdentityKind, Predicate},
    };

    // Exercise the same generated-instance boundary for scalar and heap values.
    // Extract the instance's contract from its body rather than seeding a store row.
    for (item, allocation) in [("I32", false), ("Leaf", true)] {
        let mut fixture = PreparedHirFixture::new(&format!(
            r#"Leaf = |seed I32|
Inner = |tag Bool, item {item}|
Source = |inner Inner|
Saved = |item {item}|
Outer = |link Saved|
put |dst ~Saved, src Source|:
    ~dst.item = src.inner.item
;
relay |dst ~Saved, src Source| -> Saved:
    put(~dst, src)
    return dst
;
top |dst ~Saved, src Source| -> {item}:
    forwarded = relay(~dst, src)
    return forwarded.item
;
local_write |src Source, initial {item}| -> Saved:
    holder ~= Saved(initial)
    scratch ~= Outer(holder)
    ~scratch.link.item = src.inner.item
    return holder
;
"#
        ));
        let put = function(&fixture, "put");
        let instance = cold(&fixture).analysis.public_call_summaries[&put].clone();
        let identity = generated("put");
        let mut calls = 0;
        for statement in fixture
            .hir
            .blocks
            .iter_mut()
            .flat_map(|block| &mut block.statements)
        {
            if let HirStatementKind::Call {
                target, results, ..
            } = &mut statement.kind
                && *target == CallTarget::Local(put)
            {
                assert!(results.is_empty());
                *target = CallTarget::Generated(Box::new(identity.clone()));
                calls += 1;
            }
        }
        assert_eq!(calls, 1);
        fixture
            .hir
            .generated_call_summaries
            .insert(identity, instance);

        let mut report = seed(&fixture);
        stabilize(&fixture, &mut report);
        assert_eq!(
            report.analysis.public_call_summaries,
            cold(&fixture).analysis.public_call_summaries,
        );
        let field = CallField::Field(0);
        let source_path = [field, CallField::Field(1)];
        for name in ["put", "relay", "top", "local_write"] {
            let facts = report.analysis.public_call_summaries[&function(&fixture, name)]
                .return_alias
                .facts()
                .expect("settled route facts");
            let local = name == "local_write";
            let nested = boundary_value_port(facts, usize::from(!local), &source_path)
                .expect("canonical src.inner.item entry");
            let source = if allocation {
                ValueSource::Allocation(ObjectRef::Entry(nested))
            } else {
                ValueSource::Scalar(ScalarSource::EntryValue(nested))
            };
            let destination = if local {
                ObjectRef::Exact(ExportPort::Result(CallResultPath {
                    slot: 0,
                    path: Vec::new(),
                }))
            } else {
                ObjectRef::Entry(
                    boundary_value_port(facts, 0, &[]).expect("canonical destination root"),
                )
            };
            let equal = if allocation && !local {
                boundary_value_port(facts, 0, &[field]).map(|previous| {
                    assert!(
                        previous < nested,
                        "fixture requires a different physical representative",
                    );
                    Predicate::Equal(
                        IdentityKind::Allocation,
                        previous.min(nested),
                        previous.max(nested),
                    )
                })
            } else {
                None
            };
            let stored = ValueRef {
                source: source.clone(),
                access: PathAccess {
                    restriction: allocation.then_some(Permission::ReadOnly),
                    derived_from: None,
                },
                dependencies: Vec::new(),
            };
            let result = match name {
                "put" => None,
                "top" => Some(source),
                _ => Some(ValueSource::Allocation(destination.clone())),
            };
            let cell = CellPort::Edge(destination, field);
            for holds in [false, true] {
                if holds && equal.is_none() {
                    break;
                }
                assert_boundary_store(
                    facts,
                    cell.clone(),
                    &stored,
                    result.clone(),
                    equal.map(|predicate| (predicate, holds)),
                );
            }
        }
    }
}

#[test]
fn imported_writable_reach_updates_both_descendants() {
    use crate::compiler_frontend::canonical_type_identity::{
        CanonicalBuiltinType, CanonicalTypeIdentity,
    };
    use crate::compiler_frontend::public_call_summary::typed::{
        OpaqueClause, OpaqueDestination, OpaqueSources, PermissionRequirement, PermissionTarget,
        ReachBound, ReachKind,
    };
    use crate::compiler_frontend::tests::hir_fixture_support::ImportedCallFixture;
    use std::collections::BTreeSet;
    use std::convert::Infallible;

    let fixture = ImportedCallFixture::new(
        "$export\nPair = |left Bool, right Bool|\n$export\neffect |pair ~Pair|:\n    return\n;\n",
    );
    let effect = function(&fixture.donor, "effect");
    let mut summary = seed(&fixture.donor).analysis.public_call_summaries[&effect].clone();
    summary.parameters[0].mutation = PublicCallMutationEffect::Writes;
    let bound = ReachBound {
        roots: vec![PortId(0)],
        region: ReachKind::EntryStructure,
        types: vec![CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Bool)],
    };
    summary.return_alias = FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
        ports: vec![EntryPort::Value {
            parameter: 0,
            path: Box::default(),
        }],
        support_count: 1,
        success: Lane::Returning(
            Product::new(vec![Component {
                support: SupportId(0),
                alternatives: vec![Post {
                    coverage: Coverage::Unresolved(vec![OpaqueClause {
                        destination: OpaqueDestination::WritableReach(bound.clone()),
                        access: PathAccess::default(),
                        sources: OpaqueSources::default(),
                    }]),
                    ..Default::default()
                }],
            }])
            .unwrap(),
        ),
        permissions: vec![PermissionRequirement {
            target: PermissionTarget::Reach(bound),
            guard: Guard::default(),
            prefix: None,
        }],
        ..Default::default()
    }));
    let relay = fixture.lower_relay(
        effect,
        summary,
        "@donor Pair, effect\nrelay |pair ~Pair| -> Bool, Bool:\n    effect(~pair)\n    return pair.left, pair.right\n;\n",
    );
    let report = cold(&relay);
    let replay = report.analysis.public_call_summaries[&function(&relay, "relay")]
        .return_alias
        .facts()
        .expect("known relay transfer");
    let mut touched = BTreeSet::new();
    replay
        .success
        .visit_products(|_, product| {
            for post in product
                .components()
                .iter()
                .flat_map(|row| &row.alternatives)
            {
                for (slot, value) in &post.results {
                    if value.source == ValueSource::Scalar(ScalarSource::Independent) {
                        touched.insert(*slot);
                    }
                }
            }
            Ok::<_, Infallible>(())
        })
        .unwrap();
    assert_eq!(touched, BTreeSet::from([0, 1]), "{replay:#?}");
}

#[test]
fn imported_call_keeps_permission_on_the_written_equal_sibling() {
    use crate::compiler_frontend::public_call_summary::CallAllocationAdmission;
    use crate::compiler_frontend::public_call_summary::typed::{
        PermissionTarget,
        guard::{IdentityKind, ProjectionCongruence},
    };
    use crate::compiler_frontend::tests::hir_fixture_support::ImportedCallFixture;
    use std::convert::Infallible;

    let fixture = ImportedCallFixture::new(
        "$export\nItem = |text String|\n$export\nHolder = |item Item, other Item|\n\
         $export\neffect |holder ~Holder, incoming Item|:\n    ~holder.item = incoming\n;\n",
    );
    let effect = function(&fixture.donor, "effect");
    let donor = cold(&fixture.donor);
    let relay = fixture.lower_relay(
        effect,
        donor.analysis.public_call_summaries[&effect].clone(),
        r#"
@donor Item, Holder, effect
Outer = |inner Holder|
write_below |holder ~Holder, incoming Item, left Item, outer ~Outer, marker String, watch ~Item|:
    ~holder.item.text = marker
    effect(~holder, incoming)
;
"#,
    );
    let report = cold(&relay);
    let summary = &report.analysis.public_call_summaries[&function(&relay, "write_below")];
    let facts = summary.return_alias.facts().expect("known relay transfer");
    let port =
        |coordinate| PortId(facts.ports.iter().position(|p| *p == coordinate).unwrap() as u32);
    let [first, second] = [CallField::Field(0), CallField::Field(1)];
    let [left, right] = [first, second].map(|field| {
        port(EntryPort::Value {
            parameter: 0,
            path: Box::new([field]),
        })
    });
    let written = PermissionTarget::Cell(port(EntryPort::Edge(left, first)));
    let sibling = PermissionTarget::Cell(port(EntryPort::Edge(right, first)));
    let congruence = ProjectionCongruence::new(&facts.ports);
    let equal = Predicate::Equal(IdentityKind::Allocation, left, right);
    let basis = facts
        .permissions
        .iter()
        .filter(|requirement| requirement.target == written)
        .filter_map(|requirement| congruence.close(requirement.guard.literals()))
        .find(|basis| basis.meaning(equal) == Some(true))
        .expect("the written edge is an exact permission target even when the siblings are equal");

    let mut checked = false;
    facts
        .success
        .visit_compatible(
            &congruence,
            |test| Ok::<_, Infallible>(basis.meaning(test)),
            |path, product| {
                let mut presented = facts.clone();
                presented.success =
                    Lane::guarded(Guard::new(path.iter().copied()).unwrap(), product.clone());
                presented.permissions.retain(|requirement| {
                    requirement
                        .guard
                        .literals()
                        .iter()
                        .all(|&(test, truth)| basis.meaning(test) == Some(truth))
                });
                assert!(
                    presented
                        .permissions
                        .iter()
                        .any(|req| req.target == written)
                );
                assert!(
                    presented
                        .permissions
                        .iter()
                        .all(|req| req.target != sibling)
                );
                assert!(
                    CallAllocationAdmission::new(
                        &summary.parameters,
                        Some(&presented),
                        Some((Some(0), false)),
                    )
                    .unwrap()
                    .has_transfer()
                );
                checked = true;
                Ok(())
            },
        )
        .unwrap();
    assert!(checked, "the equal sibling presentation can return");
}

fn retarget_generated_calls(
    fixture: &mut PreparedHirFixture,
    local: FunctionId,
    identity: &GeneratedFunctionIdentity,
    success_slots: usize,
) -> Vec<CallOperandDispatch> {
    let mut dispatches = Vec::new();
    for block in &mut fixture.hir.blocks {
        for statement in &mut block.statements {
            if let HirStatementKind::Call {
                target, results, ..
            } = &mut statement.kind
                && *target == CallTarget::Local(local)
            {
                assert_eq!(results.len(), success_slots);
                *target = CallTarget::Generated(Box::new(identity.clone()));
                dispatches.push(CallOperandDispatch::Statement(statement.id));
            }
        }
        if let HirTerminator::Invoke {
            operation: HirFallibleOperation::Call { target, .. },
            success_results,
            ..
        } = &mut block.terminator
            && *target == CallTarget::Local(local)
        {
            assert_eq!(success_results.len(), success_slots);
            *target = CallTarget::Generated(Box::new(identity.clone()));
            dispatches.push(CallOperandDispatch::Terminator(block.id));
        }
    }
    dispatches
}

#[test]
fn i7_indexed_guard_only_call_gates_the_downstream_store_and_result() {
    use crate::compiler_frontend::public_call_summary::typed::guard::{
        Guard, IdentityKind, Predicate,
    };

    for (invoke, scheduled) in [(false, false), (false, true), (true, true)] {
        let stamp = if scheduled { "marker()" } else { "5" };
        let gate_result = if invoke { " -> I32!" } else { "" };
        let gate_body = if invoke {
            "    if stamp is 0:\n        return! stamp\n    ;\n"
        } else {
            ""
        };
        let propagate = if invoke { "!" } else { "" };
        let caller_error = if invoke { ", I32!" } else { "" };
        let mut fixture = PreparedHirFixture::new(&format!(
            r#"Holder = |tag I32|
Saved = |item I32|
marker || -> I32:
    return 5
;
gate |left Holder, right Holder, stamp I32|{gate_result}:
{gate_body}    return
;
same |left Holder, dst ~Saved, rhs I32| -> I32{caller_error}:
    gate(left, left, {stamp}){propagate}
    ~dst.item = rhs
    return dst.item
;
disjoint |left Holder, dst ~Saved, rhs I32| -> I32{caller_error}:
    other = Holder(2)
    gate(left, other, {stamp}){propagate}
    ~dst.item = rhs
    return dst.item
;
symbolic |left Holder, right Holder, dst ~Saved, rhs I32| -> I32{caller_error}:
    gate(left, right, {stamp}){propagate}
    ~dst.item = rhs
    return dst.item
;
"#
        ));
        let gate = function(&fixture, "gate");
        let identity = generated("guard_only_gate");
        let dispatches = retarget_generated_calls(&mut fixture, gate, &identity, 0);
        assert_eq!(dispatches.len(), 3);
        let operands = fixture.hir.side_table.call_operands();
        for dispatch in dispatches {
            assert_eq!(
                matches!(dispatch, CallOperandDispatch::Terminator(_)),
                invoke
            );
            let has_stages = operands
                .at_dispatch(dispatch)
                .is_some_and(|id| operands.site(id).unwrap().stages().next().is_some());
            assert_eq!(has_stages, scheduled);
        }

        let declaration = seed(&fixture).analysis.public_call_summaries[&gate].clone();
        let mut provider = declaration.clone();
        provider.may_fail = invoke;
        let equal = |left, right| Predicate::Equal(IdentityKind::Allocation, left, right);
        provider.return_alias =
            FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
                ports: (0..2)
                    .map(|parameter| EntryPort::Value {
                        parameter,
                        path: Box::new([]),
                    })
                    .collect(),
                success: Lane::guarded(
                    Guard::new([(equal(PortId(0), PortId(1)), true)]).unwrap(),
                    Product::default(),
                ),
                may_retain: vec![0],
                ..Default::default()
            }));
        validate_public_call_summary_transition(&declaration, &provider).unwrap();
        fixture
            .hir
            .generated_call_summaries
            .insert(identity, provider);

        let mut report = seed(&fixture);
        stabilize(&fixture, &mut report);
        assert_eq!(
            report.analysis.public_call_summaries,
            cold(&fixture).analysis.public_call_summaries,
        );
        for (name, dst, rhs) in [("same", 1, 2), ("disjoint", 1, 2), ("symbolic", 2, 3)] {
            let summary = &report.analysis.public_call_summaries[&function(&fixture, name)];
            let facts = summary
                .return_alias
                .facts()
                .expect("indexed guard-only facts");
            assert!(
                facts.may_retain.contains(&0),
                "the left operand executes: {name}"
            );
            assert_eq!(facts.error, Lane::Bottom, "no error arm returns: {name}");
            if name == "disjoint" {
                assert_eq!(facts.success, Lane::Bottom);
                continue;
            }
            assert!(
                facts.success.can_return(),
                "{name}, scheduled={scheduled}, invoke={invoke}: {facts:?}, {:#?}",
                report.metadata.indices[&function(&fixture, name)]
            );
            let holder = boundary_value_port(facts, dst, &[]).expect("destination root");
            let input = boundary_value_port(facts, rhs, &[]).expect("scalar source");
            let source = ValueSource::Scalar(ScalarSource::EntryValue(input));
            let stored = ValueRef {
                source: source.clone(),
                access: PathAccess {
                    restriction: None,
                    derived_from: None,
                },
                dependencies: Vec::new(),
            };
            assert_boundary_store(
                facts,
                CellPort::Edge(ObjectRef::Entry(holder), CallField::Field(0)),
                &stored,
                Some(source),
                None,
            );
            if name == "symbolic" {
                let left = boundary_value_port(facts, 0, &[]).expect("guard's left input");
                let right = boundary_value_port(facts, 1, &[]).expect("guard's right input");
                facts
                    .success
                    .visit_compatible(
                        &crate::compiler_frontend::public_call_summary::typed::guard::ProjectionCongruence::new(&facts.ports),
                        |_| Ok::<_, std::convert::Infallible>(None),
                        |guard, _| {
                            assert!(guard.contains(&(equal(left, right), true)), "{guard:?}");
                            Ok(())
                        },
                    )
                    .unwrap();
            }
        }
    }
}

#[test]
fn i7_projected_guard_reads_the_preceding_write_through_an_aliased_holder() {
    use crate::compiler_frontend::public_call_summary::CallResultPath;
    use crate::compiler_frontend::public_call_summary::typed::{
        ExportPort, Permission, guard::IdentityKind,
    };

    let equal = |left: PortId, right: PortId| {
        Predicate::Equal(IdentityKind::Allocation, left.min(right), left.max(right))
    };
    let value_port = |parameter| EntryPort::Value {
        parameter,
        path: Box::new([]),
    };

    for (stamp, staged) in [("5", false), ("marker()", true)] {
        let mut fixture = PreparedHirFixture::new(&format!(
            r#"Leaf = |tag I32|
Holder = |item Leaf|
Root = |left Holder, right Holder|
Loan = |flag Bool|
View = |item Loan|
marker || -> I32:
    return 5
;
gate |actual Leaf, expected Leaf, stamp I32|:
    return
;
borrow_view |value Loan, receiver {{Bool}}| -> Loan:
    return value
;
relay |root ~Root, replacement Leaf, value Loan, receiver {{Bool}}| -> View:
    ~root.left.item = replacement
    gate(root.right.item, replacement, {stamp})
    selected = borrow_view(value, receiver)
    return View(selected)
;
"#
        ));
        let gate = function(&fixture, "gate");
        let borrower = function(&fixture, "borrow_view");
        let relay = function(&fixture, "relay");
        let gate_identity = generated("projected_gate");
        let borrow_identity = generated("dependent_view");
        let dispatches = retarget_generated_calls(&mut fixture, gate, &gate_identity, 0);
        let &[dispatch @ CallOperandDispatch::Statement(_)] = dispatches.as_slice() else {
            panic!("expected one statement call to the gate");
        };
        let operands = fixture.hir.side_table.call_operands();
        let first_stage = operands
            .at_dispatch(dispatch)
            .and_then(|site| operands.site(site))
            .and_then(|site| site.stages().find(|stage| stage.key.abi_slot == 0));
        assert_eq!(
            first_stage.map(|stage| stage.kind),
            staged.then_some(CallOperandStageKind::SharedPin),
        );
        assert_eq!(
            retarget_generated_calls(&mut fixture, borrower, &borrow_identity, 1).len(),
            1,
        );

        let mut report = seed(&fixture);
        let mut gate_summary = report.analysis.public_call_summaries[&gate].clone();
        gate_summary.return_alias =
            FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
                ports: vec![value_port(0), value_port(1)],
                success: Lane::guarded(
                    Guard::new([(equal(PortId(0), PortId(1)), true)]).unwrap(),
                    Product::default(),
                ),
                ..Default::default()
            }));
        let read_only = |source| PathAccess {
            restriction: Some(Permission::ReadOnly),
            derived_from: source,
        };
        let view = ValueRef {
            source: ValueSource::Allocation(ObjectRef::Entry(PortId(0))),
            access: read_only(None),
            dependencies: vec![ReceiverDependency::Known(vec![ObjectRef::Entry(PortId(1))])],
        };
        let mut borrow_summary = report.analysis.public_call_summaries[&borrower].clone();
        borrow_summary.return_alias =
            FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
                ports: vec![value_port(0), value_port(1)],
                support_count: 1,
                success: Lane::Returning(
                    Product::new(vec![Component {
                        support: SupportId(0),
                        alternatives: vec![Post {
                            results: vec![(0, view)],
                            ..Default::default()
                        }],
                    }])
                    .unwrap(),
                ),
                ..Default::default()
            }));
        for (function, identity, summary) in [
            (gate, gate_identity, gate_summary),
            (borrower, borrow_identity, borrow_summary),
        ] {
            validate_public_call_summary_transition(
                &report.analysis.public_call_summaries[&function],
                &summary,
            )
            .unwrap();
            fixture
                .hir
                .generated_call_summaries
                .insert(identity, summary);
        }
        stabilize(&fixture, &mut report);
        let summary = &report.analysis.public_call_summaries[&relay];
        assert_eq!(
            summary,
            &cold(&fixture).analysis.public_call_summaries[&relay]
        );
        let facts = summary.return_alias.facts().unwrap();
        assert_eq!(facts.error, Lane::Bottom);
        let port =
            |parameter, path: &[CallField]| boundary_value_port(facts, parameter, path).unwrap();
        let first = CallField::Field(0);
        let second = CallField::Field(1);
        let left = port(0, &[first]);
        let right = port(0, &[second]);
        let old_right = port(0, &[second, first]);
        let replacement = port(1, &[]);
        let view_root = ObjectRef::Exact(ExportPort::Result(CallResultPath {
            slot: 0,
            path: Vec::new(),
        }));
        let view_cell = CellPort::Edge(view_root, first);
        let expected_view = CellPost::Replace(vec![Some(ValueRef {
            source: ValueSource::Allocation(ObjectRef::Entry(port(2, &[]))),
            access: read_only(None),
            dependencies: vec![ReceiverDependency::Known(vec![ObjectRef::Entry(port(
                3,
                &[],
            ))])],
        })]);

        // Only the gate observes right.item. A continuation that also loads it
        // would seed the missing equality and mask the regression.
        for (shared_holder, old_matches, returns) in [
            (true, false, true),
            (false, false, false),
            (false, true, true),
        ] {
            let presentation = [
                (equal(left, right), shared_holder),
                (equal(old_right, replacement), old_matches),
            ];
            let mut returned = false;
            let congruence = crate::compiler_frontend::public_call_summary::typed::guard::ProjectionCongruence::new(&facts.ports);
            facts
                .success
                .visit_compatible(
                    &congruence,
                    |predicate| {
                        Ok::<_, ()>(
                            congruence
                                .close(&presentation)
                                .and_then(|facts| facts.meaning(predicate)),
                        )
                    },
                    |guard, product| {
                        let stored_at = allocation_representative(facts, guard, left);
                        let store_cell = CellPort::Edge(ObjectRef::Entry(stored_at), first);
                        let expected_store = CellPost::Replace(vec![Some(ValueRef {
                            source: ValueSource::Allocation(ObjectRef::Entry(replacement)),
                            access: read_only(None),
                            dependencies: Vec::new(),
                        })]);
                        let mut saw_store = false;
                        let mut saw_view = false;
                        for component in product.components() {
                            for post in &component.alternatives {
                                assert_eq!(
                                    post.coverage,
                                    Coverage::Complete,
                                    "{guard:?}: {post:?}"
                                );
                                for (cell, edit) in &post.cells {
                                    if cell == &store_cell {
                                        assert_eq!(edit, &expected_store, "{guard:?}");
                                        saw_store = true;
                                    }
                                    if cell == &view_cell {
                                        assert_eq!(edit, &expected_view, "{guard:?}");
                                        saw_view = true;
                                    }
                                }
                            }
                        }
                        assert!(saw_store && saw_view, "{guard:?}: {product:?}");
                        returned = true;
                        Ok(())
                    },
                )
                .unwrap();
            assert_eq!(returned, returns, "staged={staged}: {presentation:?}");
        }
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
        .expect("the nested write and both shared calls are borrow-legal");
    }
}

fn boundary_value_port(
    facts: &TypedCallAllocationFacts,
    parameter: usize,
    path: &[CallField],
) -> Option<PortId> {
    facts
        .ports
        .iter()
        .position(|port| {
            matches!(port, EntryPort::Value { parameter: index, path: entry }
                if *index == parameter && entry.as_ref() == path)
        })
        .map(|index| PortId(index as u32))
}

// Loan receivers and edited locations still name physical identity.
// A fixed presentation can identify them by the least equal entry port.
fn allocation_representative(
    facts: &TypedCallAllocationFacts,
    guard: &[Literal],
    port: PortId,
) -> PortId {
    use crate::compiler_frontend::public_call_summary::typed::guard::{
        IdentityKind, ProjectionCongruence,
    };
    ProjectionCongruence::new(&facts.ports)
        .close(guard)
        .expect("reachable guard")
        .representative(IdentityKind::Allocation, port)
}

fn assert_boundary_store(
    facts: &TypedCallAllocationFacts,
    cell: CellPort,
    stored: &ValueRef,
    result: Option<ValueSource>,
    assume: Option<Literal>,
) {
    assert_eq!(facts.error, Lane::Bottom);
    let result = result.map(|source| {
        (
            0,
            ValueRef {
                source,
                access: PathAccess {
                    restriction: None,
                    derived_from: None,
                },
                dependencies: Vec::new(),
            },
        )
    });
    let expected = CellPost::Replace(vec![Some(stored.clone())]);
    let mut arms = 0;
    let congruence =
        crate::compiler_frontend::public_call_summary::typed::guard::ProjectionCongruence::new(
            &facts.ports,
        );
    facts
        .success
        .visit_compatible(
            &congruence,
            |predicate| {
                Ok::<_, std::convert::Infallible>(
                    assume
                        .filter(|&(test, _)| test == predicate)
                        .map(|(_, holds)| holds),
                )
            },
            |guard, product| {
                if let Some(assume) = assume
                    && congruence
                        .close(&guard.iter().copied().chain([assume]).collect::<Vec<_>>())
                        .is_none()
                {
                    return Ok(());
                }
                let mut found = false;
                for component in product.components() {
                    let stores = component
                        .alternatives
                        .iter()
                        .any(|post| post.cells.iter().any(|(key, _)| key == &cell));
                    for post in &component.alternatives {
                        assert_eq!(post.coverage, Coverage::Complete, "{guard:?}: {post:?}");
                        if stores {
                            let (_, edit) =
                                post.cells.iter().find(|(key, _)| key == &cell).expect(
                                    "every row of the store component writes the destination",
                                );
                            assert_eq!(edit, &expected, "{guard:?}");
                            assert_eq!(post.results.as_slice(), result.as_slice(), "{guard:?}");
                        } else {
                            assert!(
                                post.results.is_empty(),
                                "result separated from its store: {post:?}"
                            );
                        }
                    }
                    found |= stores;
                }
                assert!(found, "missing {cell:?} under {guard:?}: {product:?}");
                arms += 1;
                Ok(())
            },
        )
        .unwrap();
    assert_ne!(arms, 0, "no returning presentation for {cell:?}");
}
