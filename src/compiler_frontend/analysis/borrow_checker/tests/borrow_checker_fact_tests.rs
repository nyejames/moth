//! Borrow-checker fact-generation regression tests.
//!
//! WHAT: checks the low-level facts emitted for borrows, optional transfers, assignments, and returns.
//! WHY: these facts are the borrow checker's source of truth, so targeted tests catch drift
//! before it reaches higher-level diagnostics.

use crate::compiler_frontend::analysis::borrow_checker::types::{
    SiteValueFacts, ValueAccessClassification, ValueBorrowFact,
};
use crate::compiler_frontend::analysis::borrow_checker::{
    BorrowCheckError, BorrowCheckReport, LocalMode, OptionalTransferStatus,
};
use crate::compiler_frontend::ast::ast_nodes::{MultiBindTargetKind, NodeKind};
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::expressions::call_argument::{CallAccessMode, CallArgument};
use crate::compiler_frontend::ast::expressions::expression::{
    FallibleExpressionHandling, HandledFallibleHostFunctionCallInput,
};
use crate::compiler_frontend::ast::expressions::expression_store::{AstExpressionBuilder, ExprId};
use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::{
    InvalidMutableAccessView, MultipleMutableBorrowsView, SharedMutableConflictView,
    UseOfUninitializedLocalView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::compiler_messages::{DiagnosticBag, InvalidMutableAccessReason};
use crate::compiler_frontend::datatypes::builtin_type_ids;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::{CallableReturnShape, FunctionReturnContract};
use crate::compiler_frontend::external_packages::external_returns;
use crate::compiler_frontend::external_packages::{
    CallTarget, ExternalAbiType, ExternalFunctionDef, ExternalFunctionLowerings,
    ExternalNumericContract, ExternalParameter, ExternalReturnSlot, ExternalSignatureType,
    ExternalSuspension,
};
use crate::compiler_frontend::hir::blocks::HirBlock;
use crate::compiler_frontend::hir::expression_store::{HirExpressionStore, HirValueRange};
use crate::compiler_frontend::hir::expressions::{
    HirExpression, HirExpressionKind, HirMapOp, ValueKind,
};
use crate::compiler_frontend::hir::hir_side_table::HirLocalOriginKind;
use crate::compiler_frontend::hir::ids::{BlockId, HirNodeId, HirValueId, LocalId, RegionId};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{
    HirLocalDestination, HirStatement, HirStatementKind, HirWriteTarget,
};
use crate::compiler_frontend::hir::terminators::{
    HirAssertionMessageEvaluation, HirFallibleOperation, HirTerminator,
};
use crate::compiler_frontend::public_call_summary::FunctionReturnAliasSummary;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tests::ast_fixture_support::entry_start_node;
use crate::compiler_frontend::tests::ast_fixture_support::{
    assignment_target, function_node, immutable_reference_expr, make_test_variable, node,
    param_with_type_id, symbol, test_if_branch_metadata, test_source_location,
};
use crate::compiler_frontend::tests::borrow_fixture_support::{
    assert_borrow_error_view, assert_invalid_mutable_access_reason, run_borrow_checker,
    run_borrow_checker_with_types, run_prepared_borrow_checker,
};
use crate::compiler_frontend::tests::external_package_support::default_external_package_registry;
use crate::compiler_frontend::tests::hir_fixture_support::{
    PreparedHirFixture, fixed_scalar_expression, insert_leading_comparison, lower_hir,
};
use crate::compiler_frontend::tests::parse_support::parse_single_file_ast;
use crate::compiler_frontend::tests::type_id_fixture_support::{
    build_ast_with_registered_types, lower_ast, multi_bind_target,
};
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};
use rustc_hash::FxHashSet;
use std::collections::VecDeque;
use std::sync::Arc;

fn i32_expression(
    builder: &mut AstExpressionBuilder,
    constants: &mut ConstValueStore,
    value: i64,
    span: Option<SourceSpan>,
    mode: ValueMode,
) -> ExprId {
    builder
        .fixed_scalar(
            constants,
            FixedScalarValue::signed(FixedScalar::I32, value).expect("I32 literal in range"),
            span,
            mode,
        )
        .expect("valid I32 fixture")
        .id()
}

#[test]
fn entry_alternatives_of_one_use_merge_conservatively() {
    let value = HirValueId(1);
    let one_row = |fact| SiteValueFacts::from_unsorted(vec![(value, fact)]);
    let mut facts = one_row(ValueBorrowFact {
        classification: ValueAccessClassification::SharedRead,
        roots: vec![LocalId(5), LocalId(2)],
        optional_transfer: OptionalTransferStatus::Transfer,
    });
    facts.merge_alternative(one_row(ValueBorrowFact {
        classification: ValueAccessClassification::MutableArgument,
        roots: vec![LocalId(5), LocalId(3)],
        optional_transfer: OptionalTransferStatus::Borrow,
    }));
    let fact = facts.get(value).expect("both alternatives use the value");

    assert_eq!(fact.classification, ValueAccessClassification::Mixed);
    assert_eq!(fact.roots, vec![LocalId(2), LocalId(3), LocalId(5)]);
    assert_eq!(fact.optional_transfer, OptionalTransferStatus::Borrow);
}

#[test]
fn shared_expression_row_merges_branch_roots_in_either_successor_order() {
    let source = r#"wrapper {left String, right String, flag Bool :
    chosen = if flag {
        then left
    else:
        then right
    }
}"#;

    for reverse_successor_visit in [false, true] {
        let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
        let entry_path = path_fork
            .try_intern_portable_path("@entry.moth", &mut string_table)
            .expect("test entry path fits");
        let wrapper_name = path_fork
            .try_intern_child(entry_path, string_table.intern("wrapper"))
            .expect("test path fits");
        let external_package_registry = default_external_package_registry(&mut string_table);
        let (mut hir, type_environment) = lower_ast(
            ast,
            &mut string_table,
            &mut path_fork,
            &external_package_registry,
        )
        .expect("the valid branch source should lower");
        let wrapper = hir
            .functions
            .iter()
            .find(|function| {
                hir.side_table
                    .function_name_path(function.id)
                    .is_some_and(|path| path == wrapper_name)
            })
            .expect("wrapper should lower to HIR");
        let left_local = wrapper.params[0];
        let right_local = wrapper.params[1];

        let (then_block_id, else_block_id) = {
            let branch = hir
                .blocks
                .iter_mut()
                .find(|block| matches!(&block.terminator, HirTerminator::If { .. }))
                .expect("wrapper value-if should lower to one branch");
            let HirTerminator::If {
                then_block,
                else_block,
                ..
            } = &mut branch.terminator
            else {
                unreachable!("the selected block terminates with an if")
            };
            if reverse_successor_visit {
                std::mem::swap(then_block, else_block);
            }
            (*then_block, *else_block)
        };

        let (then_definition, else_definition) = {
            let branch_definition = |block_id| {
                let block = hir
                    .blocks
                    .iter()
                    .find(|block| block.id == block_id)
                    .expect("branch target should identify a HIR block");
                let (index, statement) = block
                    .statements
                    .iter()
                    .enumerate()
                    .find(|(_, statement)| {
                        matches!(
                            &statement.kind,
                            HirStatementKind::Write {
                                target: HirWriteTarget::DefineLocal(_),
                                ..
                            }
                        )
                    })
                    .expect("each value-if branch should initialize its result local");
                let HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(target),
                    value,
                } = &statement.kind
                else {
                    unreachable!("selected branch statement is a definition")
                };
                let expression = hir.expressions.expression(*value);
                let place = match &expression.kind {
                    HirExpressionKind::Copy(place) | HirExpressionKind::Load(place) => *place,
                    _ => panic!("branch result should read its parameter place"),
                };
                assert!(place.projections.is_empty());
                assert!([left_local, right_local].contains(&place.root));
                (index, *target, *value, place.root)
            };
            (
                branch_definition(then_block_id),
                branch_definition(else_block_id),
            )
        };
        let branch_join = |block_id: BlockId| {
            let block = &hir.blocks[block_id.0 as usize];
            let HirTerminator::Jump { target, args } = &block.terminator else {
                panic!("each producing branch must transfer its slot to the join");
            };
            let [argument] = args.as_slice() else {
                panic!("the value-if must transfer exactly one success slot");
            };
            (*target, argument.destination)
        };
        let (join_block, receiving_local_id) = branch_join(then_block_id);
        assert_eq!(
            branch_join(else_block_id),
            (join_block, receiving_local_id),
            "both branches must define the same join slot through their edges"
        );
        assert_ne!(then_definition.3, else_definition.3);

        // The lowered branch value is an RValue Load. This fixture replaces it with a direct
        // Place Load so the scratch local carries a branch-specific alias into the join; it tests
        // fixed-point provenance propagation, not the source-level RValue materialization policy.
        for (block_id, definition) in [
            (then_block_id, then_definition),
            (else_block_id, else_definition),
        ] {
            let original = hir.expressions.expression(definition.2);
            let load = HirExpression {
                kind: HirExpressionKind::Load(HirPlace::local(definition.3)),
                ty: original.ty,
                value_kind: ValueKind::Place,
                region: original.region,
                span: None,
            };
            let load_id = hir
                .expressions
                .append_expression(load)
                .expect("the synthetic alias initializer should fit the test store");
            let block = hir
                .blocks
                .iter_mut()
                .find(|block| block.id == block_id)
                .expect("the branch initialization block should exist");
            let HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(target),
                value,
            } = &mut block.statements[definition.0].kind
            else {
                unreachable!("the selected branch statement initializes the scratch slot")
            };
            assert_eq!(*target, definition.1);
            *value = load_id;
        }

        let (receiving_local_id, receiving_region, receiving_type) = hir
            .blocks
            .iter()
            .flat_map(|block| &block.locals)
            .find(|local| local.id == receiving_local_id)
            .map(|local| (local.id, local.region, local.ty))
            .expect("the value-if result local should be defined");
        assert_eq!(
            hir.side_table.local_origin_kind(receiving_local_id),
            Some(HirLocalOriginKind::CompilerTemp),
            "the alias carrier is compiler-owned scratch"
        );

        // The shared row observes the union after the ordinary Jump edge definitions.
        // Each of its two reads must report that union at its own site.
        let shared_read = hir
            .expressions
            .append_expression(HirExpression {
                kind: HirExpressionKind::Load(HirPlace::local(receiving_local_id)),
                ty: receiving_type,
                value_kind: ValueKind::Place,
                region: receiving_region,
                span: None,
            })
            .expect("one shared scratch-local Load should fit the building store");
        let mut next_statement_id = hir
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .map(|statement| statement.id.0)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .expect("HIR statement IDs should have room for the two join reads");
        let mut reads = Vec::new();
        for index in [0, hir.blocks[join_block.0 as usize].statements.len() + 1] {
            let block = hir
                .blocks
                .iter_mut()
                .find(|block| block.id == join_block)
                .expect("the join block should remain present");
            let read_statement = HirStatement {
                id: HirNodeId(next_statement_id),
                kind: HirStatementKind::Expr(shared_read),
                span: None,
            };
            next_statement_id = next_statement_id
                .checked_add(1)
                .expect("HIR statement IDs should have room for the two join reads");
            hir.side_table.map_statement(None, &read_statement);
            reads.push(read_statement.id);
            block.statements.insert(index, read_statement);
        }

        let merge_read = hir
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .find_map(|statement| {
                let HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(target),
                    value,
                } = &statement.kind
                else {
                    return None;
                };
                let expression = hir.expressions.expression(*value);
                (*target != receiving_local_id
                    && matches!(
                        &expression.kind,
                        HirExpressionKind::Load(place) if place.root == receiving_local_id
                    ))
                .then_some(*value)
            })
            .expect("the source result should have its separate merge-local Load");
        assert_ne!(shared_read, merge_read);

        crate::compiler_frontend::hir::validate_hir_module(
            &hir,
            &type_environment,
            &external_package_registry,
        )
        .expect("shared alias reads should preserve the module's HIR invariants");

        let report = run_borrow_checker_with_types(
            &hir,
            &type_environment,
            &external_package_registry,
            &path_fork,
            &string_table,
        )
        .expect("the shared scratch alias should be borrow-safe");
        let mut expected_roots = [left_local, right_local];
        expected_roots.sort_unstable_by_key(|local| local.0);
        for read in reads {
            let fact = fact_at(&report, read, shared_read);
            assert_eq!(fact.roots, expected_roots);
            assert_eq!(fact.classification, ValueAccessClassification::SharedRead);
            assert_eq!(fact.optional_transfer, OptionalTransferStatus::NotAttempted);
        }
    }
}

#[test]
fn each_statement_and_terminator_has_a_fact_for_every_value_it_uses() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let types = TypeEnvironment::new();
    let mut path_fork = crate::compiler_frontend::symbols::path_interner::PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let external_package_registry = default_external_package_registry(&mut string_table);

    let x = symbol("x", &mut path_fork, &mut string_table);
    let y = symbol("y", &mut path_fork, &mut string_table);
    let flag = symbol("flag", &mut path_fork, &mut string_table);

    let start_fn = entry_start_node(
        FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        },
        vec![
            node(
                NodeKind::VariableDeclaration(make_test_variable(
                    x,
                    i32_expression(
                        &mut expression_builder,
                        &mut const_values,
                        1,
                        test_source_location(1),
                        ValueMode::MutableOwned,
                    ),
                    &expression_builder,
                )),
                test_source_location(1),
            ),
            node(
                NodeKind::VariableDeclaration(make_test_variable(
                    flag,
                    expression_builder
                        .bool(
                            &mut const_values,
                            true,
                            test_source_location(1),
                            ValueMode::ImmutableOwned,
                        )
                        .expect("valid expression fixture")
                        .id(),
                    &expression_builder,
                )),
                test_source_location(1),
            ),
            node(
                NodeKind::VariableDeclaration(make_test_variable(
                    y,
                    i32_expression(
                        &mut expression_builder,
                        &mut const_values,
                        0,
                        test_source_location(2),
                        ValueMode::ImmutableOwned,
                    ),
                    &expression_builder,
                )),
                test_source_location(2),
            ),
            node(
                NodeKind::If(
                    immutable_reference_expr(
                        &mut expression_builder,
                        flag,
                        builtin_type_ids::BOOL,
                        test_source_location(3),
                    ),
                    vec![node(
                        NodeKind::Assignment {
                            target: assignment_target(
                                &mut expression_builder,
                                x,
                                builtin_type_ids::fixed_scalar(FixedScalar::I32),
                                test_source_location(4),
                            ),
                            value: i32_expression(
                                &mut expression_builder,
                                &mut const_values,
                                2,
                                test_source_location(4),
                                ValueMode::ImmutableOwned,
                            ),
                        },
                        test_source_location(4),
                    )],
                    Some(vec![node(
                        NodeKind::Assignment {
                            target: assignment_target(
                                &mut expression_builder,
                                x,
                                builtin_type_ids::fixed_scalar(FixedScalar::I32),
                                test_source_location(5),
                            ),
                            value: i32_expression(
                                &mut expression_builder,
                                &mut const_values,
                                3,
                                test_source_location(5),
                                ValueMode::ImmutableOwned,
                            ),
                        },
                        test_source_location(5),
                    )]),
                    test_if_branch_metadata(true),
                ),
                test_source_location(3),
            ),
        ],
    );

    let hir = lower_hir(
        build_ast_with_registered_types(vec![start_fn], expression_builder, const_values, types),
        &mut string_table,
        &mut path_fork,
        &external_package_registry,
    );
    let report = run_borrow_checker(&hir, &external_package_registry, &path_fork, &string_table)
        .expect("borrow checking should succeed");

    let start = &hir.functions[hir
        .start_function
        .expect("normal test module should have start")
        .0 as usize];
    let reachable = collect_reachable_blocks(&hir, start.entry);

    for block_id in &reachable {
        let block = &hir.blocks[block_id.0 as usize];
        for statement in &block.statements {
            let mut used = FxHashSet::default();
            collect_statement_values(&hir.expressions, &statement.kind, &mut used);
            let fact = report
                .analysis
                .statement_fact(statement.id)
                .unwrap_or_else(|| panic!("missing fact for statement {:?}", statement.id));
            for value in used {
                assert!(
                    fact.values.get(value).is_some(),
                    "statement {:?} is missing a fact for {value:?}",
                    statement.id
                );
            }
        }

        let mut used = FxHashSet::default();
        collect_terminator_values(&hir.expressions, &block.terminator, &mut used);
        let fact = report
            .analysis
            .terminator_fact(*block_id)
            .unwrap_or_else(|| panic!("missing terminator fact for block {block_id:?}"));
        for value in used {
            assert!(
                fact.values.get(value).is_some(),
                "terminator of {block_id:?} is missing a fact for {value:?}"
            );
        }
    }
}

#[test]
fn assertion_failure_message_is_collected_as_a_borrow_value_root() {
    let _path_fork = crate::compiler_frontend::symbols::path_interner::PathInternerFork::empty();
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
    let mut value_ids = FxHashSet::default();

    collect_terminator_values(&expressions, &terminator, &mut value_ids);

    assert!(
        value_ids.contains(&message),
        "assertion message values must remain visible to borrow fact collection"
    );
}

#[test]
fn statement_entry_state_reflects_last_use_reborrow_window() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let types = TypeEnvironment::new();
    let mut path_fork = crate::compiler_frontend::symbols::path_interner::PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let external_package_registry = default_external_package_registry(&mut string_table);

    let data = symbol("data", &mut path_fork, &mut string_table);
    let first_ref = symbol("first_ref", &mut path_fork, &mut string_table);
    let sink = symbol("sink", &mut path_fork, &mut string_table);
    let second_ref = symbol("second_ref", &mut path_fork, &mut string_table);

    let start_fn = entry_start_node(
        FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        },
        vec![
            node(
                NodeKind::VariableDeclaration(make_test_variable(
                    data,
                    i32_expression(
                        &mut expression_builder,
                        &mut const_values,
                        7,
                        test_source_location(1),
                        ValueMode::MutableOwned,
                    ),
                    &expression_builder,
                )),
                test_source_location(1),
            ),
            node(
                NodeKind::VariableDeclaration(make_test_variable(
                    first_ref,
                    expression_builder
                        .reference_with_type_id(
                            data,
                            builtin_type_ids::fixed_scalar(FixedScalar::I32),
                            test_source_location(2),
                            ValueMode::MutableReference,
                        )
                        .expect("valid expression fixture")
                        .id(),
                    &expression_builder,
                )),
                test_source_location(2),
            ),
            node(
                NodeKind::VariableDeclaration(make_test_variable(
                    sink,
                    immutable_reference_expr(
                        &mut expression_builder,
                        first_ref,
                        builtin_type_ids::fixed_scalar(FixedScalar::I32),
                        test_source_location(3),
                    ),
                    &expression_builder,
                )),
                test_source_location(3),
            ),
            node(
                NodeKind::VariableDeclaration(make_test_variable(
                    second_ref,
                    expression_builder
                        .reference_with_type_id(
                            data,
                            builtin_type_ids::fixed_scalar(FixedScalar::I32),
                            test_source_location(4),
                            ValueMode::MutableReference,
                        )
                        .expect("valid expression fixture")
                        .id(),
                    &expression_builder,
                )),
                test_source_location(4),
            ),
        ],
    );

    let hir = lower_hir(
        build_ast_with_registered_types(vec![start_fn], expression_builder, const_values, types),
        &mut string_table,
        &mut path_fork,
        &external_package_registry,
    );
    let report = run_borrow_checker(&hir, &external_package_registry, &path_fork, &string_table)
        .expect("reborrow after last-use should pass");

    let second_statement_id =
        find_local_definition_statement_id_for_name(&hir, &path_fork, &string_table, "second_ref")
            .expect("should locate the reborrow statement");
    let data_local = find_local_by_name(&hir, &path_fork, &string_table, "data")
        .expect("should locate the source local");
    let entry_state = report
        .analysis
        .statement_entry_states
        .get(&second_statement_id)
        .expect("reborrow statement should have an entry snapshot");
    let data_snapshot = entry_state
        .locals
        .iter()
        .find(|snapshot| snapshot.local == data_local)
        .expect("entry snapshot should include the data local");

    assert!(
        data_snapshot.alias_roots.is_empty(),
        "data local should not retain live alias roots at the reborrow point"
    );
}

#[test]
fn optional_assignment_transfer_keeps_source_state_and_records_advisory_fact() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let types = TypeEnvironment::new();
    let mut path_fork = crate::compiler_frontend::symbols::path_interner::PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let external_package_registry = default_external_package_registry(&mut string_table);

    let source = symbol("source", &mut path_fork, &mut string_table);
    let target = symbol("target", &mut path_fork, &mut string_table);
    let sentinel = symbol("sentinel", &mut path_fork, &mut string_table);

    let start_fn = entry_start_node(
        FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        },
        vec![
            node(
                NodeKind::VariableDeclaration(make_test_variable(
                    source,
                    i32_expression(
                        &mut expression_builder,
                        &mut const_values,
                        7,
                        test_source_location(10),
                        ValueMode::MutableOwned,
                    ),
                    &expression_builder,
                )),
                test_source_location(10),
            ),
            node(
                NodeKind::VariableDeclaration(make_test_variable(
                    target,
                    expression_builder
                        .reference_with_type_id(
                            source,
                            builtin_type_ids::fixed_scalar(FixedScalar::I32),
                            test_source_location(11),
                            ValueMode::MutableOwned,
                        )
                        .expect("valid expression fixture")
                        .id(),
                    &expression_builder,
                )),
                test_source_location(11),
            ),
            node(
                NodeKind::VariableDeclaration(make_test_variable(
                    sentinel,
                    i32_expression(
                        &mut expression_builder,
                        &mut const_values,
                        0,
                        test_source_location(12),
                        ValueMode::ImmutableOwned,
                    ),
                    &expression_builder,
                )),
                test_source_location(12),
            ),
        ],
    );

    let hir = lower_hir(
        build_ast_with_registered_types(vec![start_fn], expression_builder, const_values, types),
        &mut string_table,
        &mut path_fork,
        &external_package_registry,
    );
    let report = run_borrow_checker(&hir, &external_package_registry, &path_fork, &string_table)
        .expect("inferred assignment transfer should pass");

    let source_local = find_local_by_name(&hir, &path_fork, &string_table, "source")
        .expect("should locate the source local");
    let target_local = find_local_by_name(&hir, &path_fork, &string_table, "target")
        .expect("should locate the target local");
    let sentinel_statement_id =
        find_local_definition_statement_id_for_name(&hir, &path_fork, &string_table, "sentinel")
            .expect("should locate the sentinel statement");
    let entry_state = report
        .analysis
        .statement_entry_states
        .get(&sentinel_statement_id)
        .expect("sentinel statement should have an entry snapshot");
    let source_snapshot = entry_state
        .locals
        .iter()
        .find(|snapshot| snapshot.local == source_local)
        .expect("entry snapshot should include the source local");
    let target_snapshot = entry_state
        .locals
        .iter()
        .find(|snapshot| snapshot.local == target_local)
        .expect("entry snapshot should include the target local");

    assert!(
        source_snapshot.mode.contains(LocalMode::SLOT),
        "optional transfer must keep the source initialized in mandatory state, got source mode {:?} with aliases {:?}; target mode {:?} with aliases {:?}",
        source_snapshot.mode,
        source_snapshot.alias_roots,
        target_snapshot.mode,
        target_snapshot.alias_roots
    );
    assert!(
        target_snapshot.mode.contains(LocalMode::ALIAS),
        "borrow fallback should keep the target rooted in the source, got mode {:?} with aliases {:?}",
        target_snapshot.mode,
        target_snapshot.alias_roots
    );
    assert!(
        target_snapshot.alias_roots.contains(&source_local),
        "borrow fallback should retain the source root on the target"
    );

    let (definition, target_initializer) = hir
        .blocks
        .iter()
        .flat_map(|block| block.statements.iter())
        .find_map(|statement| {
            if let HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(local),
                value,
            } = &statement.kind
                && *local == target_local
            {
                Some((statement.id, *value))
            } else {
                None
            }
        })
        .expect("should locate the optional target initializer");
    assert_eq!(
        fact_at(&report, definition, target_initializer).optional_transfer,
        OptionalTransferStatus::Transfer
    );
}

pub(super) fn check_place_access_source(source: &str) -> Result<(), BorrowCheckError> {
    run_prepared_borrow_checker(&PreparedHirFixture::new(source)).map(|_| ())
}

pub(super) fn assert_lookup_conflict(source: &str, operation: &str) {
    let draft = check_place_access_source(source)
        .expect_err("the receiver edit must be rejected")
        .into_draft_or_infrastructure()
        .expect("typed borrow diagnostic");
    let bag = compact_bag_for_test(DiagnosticBag::from(draft), None);
    let diagnostic = bag.first().expect("borrow diagnostic");
    let view = diagnostic
        .family_view::<InvalidMutableAccessView>()
        .expect("invalid mutable access");
    assert_eq!(
        view.reason,
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess
    );
    let start = source.find(operation).expect("authored operation");
    let end = source[start..]
        .find('\n')
        .map_or(source.len(), |offset| start + offset);
    assert!(
        matches!(
            diagnostic.primary_site(),
            SiteRef::Local(span) if span.local().inline_range()
                .is_some_and(|range| (start..end).contains(&(range.start() as usize)))
        ),
        "expected rejection at {operation}, got {:?}",
        diagnostic.primary_site()
    );
}

#[test]
fn scalar_map_lookup_protects_its_receiver_but_not_an_independent_map() {
    let fixture = |receiver, capture| {
        format!(
            r#"
scores ~[String -> I32] = ["k" -> 7]
other ~[String -> I32] = ["k" -> 9]
score = scores.get("k")!
observed = {capture}
~{receiver}.set("different", 11) catch {{
}}
$runtime
[:[observed]]
"#
        )
    };
    assert_lookup_conflict(&fixture("scores", "score"), "~scores.set");
    check_place_access_source(&fixture("other", "score")).expect("independent receiver");
    check_place_access_source(&fixture("scores", "copy score")).expect("independent copy");
}

#[test]
fn collection_lookup_value_keeps_receiver_live_until_its_last_use() {
    let lookup = "items ~= [1, 2]\nitem = items.get(0)!\n";
    let write = "~items.push(3)\n";
    let read = "seen = item + 0\n";
    let render = "$runtime\n[:[seen]]\n";
    assert_lookup_conflict(&format!("{lookup}{write}{read}{render}"), "~items.push");
    check_place_access_source(&format!("{lookup}{read}{write}{render}"))
        .expect("the last lookup use precedes the edit");
}

#[test]
fn byte_access_decoded_values_survive_entry_edits_but_ordinary_get_borrows() {
    for edit in [
        "~data.set_le(0, replacement)!",
        "~data.push_be(replacement)",
    ] {
        let fixture = |read, scalar| {
            format!(
                r#"
read_then_edit {{
    replacement U16 -> {scalar}, Error!
:
    data ~[Byte] = [1, 2]
    observed {scalar} = data.{read}(0)!
    {edit}
    return observed
}}
"#
            )
        };
        check_place_access_source(&fixture("get_le", "U16"))
            .expect("a decoded value does not borrow the receiver");
        assert_lookup_conflict(&fixture("get", "Byte"), edit);
    }
}

#[test]
fn byte_access_replacement_preserves_an_unrelated_stored_lookup() {
    let source = r#"
read_after_edit {
    replacement U16 -> U8, Error!
:
    original ~[Byte] = [7]
    borrowed = original.get(0)!
    data ~[Byte] = [0, 0, borrowed]
    ~data.set_le(0, replacement)!
    ~original.push(8)
    observed U8 = data.get_be(2)!
    return observed
}
"#;
    assert_lookup_conflict(source, "~original.push(8)");
    let read_first = source.replace(
        "    ~original.push(8)\n    observed U8 = data.get_be(2)!\n",
        "    observed U8 = data.get_be(2)!\n    ~original.push(8)\n",
    );
    check_place_access_source(&read_first)
        .expect("the stored byte's last observation precedes the source edit");
}

#[test]
fn byte_access_encoding_does_not_retain_the_scalar_lookup() {
    let source = r#"
encode_then_edit {
    -> U16, Error!
:
    words ~[U16] = [513]
    word = words.get(0)!
    data ~[Byte] = []
    ~data.push_be(word)
    ~words.push(1024)
    return data.get_be(0)!
}
"#;
    check_place_access_source(source).expect("the scalar loan ends after encoding its bytes");

    let storing = source
        .replace("data ~[Byte]", "data ~[U16]")
        .replace("data.push_be(word)", "data.push(word)")
        .replace("data.get_be(0)", "data.get(0)");
    assert_lookup_conflict(&storing, "~words.push(1024)");
}

#[test]
fn byte_access_failed_operand_evaluation_does_not_commit_the_entry_write() {
    let source = r#"
write_or_read {
    data ~[Byte], offset I32, word U16 -> Byte, Error!
:
    observed = data.get(0)!
    ~data.set_le(offset + 1, word) catch {
        return observed
    }
    return 0
}
"#;
    check_place_access_source(source)
        .expect("the existing lookup is used only when the call did not commit");
    let after_commit = source.replace("    return 0\n", "    return observed\n");
    assert_lookup_conflict(&after_commit, "~data.set_le");
}

#[test]
fn map_get_and_collection_get_failure_do_not_acquire_lookup_dependencies() {
    for (declaration, get, change) in [
        (
            r#"receiver ~[String -> I32] = ["k" -> 7]"#,
            r#"get("missing")"#,
            "~receiver.clear()",
        ),
        ("receiver ~= [1, 2]", "get(99)", "~receiver.push(3)"),
    ] {
        let source = format!(
            "{declaration}\n\
             value = receiver.{get} catch {{\n\
                 {change}\n\
                 then 0\n\
             }}\n\
             $runtime\n[:[value]]\n"
        );
        check_place_access_source(&source).expect("only the success edge acquires a dependency");
    }
}

#[test]
fn clear_refill_kills_only_definitely_erased_lookup_members() {
    let fixture = |clear: &str, refill: &str| {
        format!(
            r#"
probe {{flag Bool  -> I32, Error!:
    src ~[String -> I32] = ["k" -> 7]
    score = src.get("k")!
    dst ~[String -> I32] = ["k" -> score]
    {clear}
    ~src.clear()
    {refill}
    return dst.get("k")!
}}
$runtime
[:[probe(true)!],[probe(false)!]]
"#
        )
    };
    check_place_access_source(&fixture("~dst.clear()", "~dst.set(\"k\", 11) catch {\n}"))
        .expect("definite erase kills the old member before refill");
    assert_lookup_conflict(&fixture("if flag {\n~dst.clear()\n}", ""), "~src.clear()");
}

#[test]
fn member_forward_remove_live() {
    for member in [r#"~dst.remove("k")!"#, r#"dst.get("k")!"#] {
        let fixture = |before, after| {
            format!(
                r#"
src ~[String -> I32] = ["k" -> 7]
score = src.get("k")!
dst ~[String -> I32] = ["k" -> score]
{before}
forwarded = {member}
seen = forwarded + 0
{after}
$runtime
[:[seen]]
"#
            )
        };
        assert_lookup_conflict(&fixture("~src.clear()", ""), "~src.clear()");
        check_place_access_source(&fixture("", "~src.clear()"))
            .expect("the member was last observed before the source edit");
    }
}

#[test]
fn remove_transports_existing_dependencies_without_acquiring_its_own() {
    let fixture = |receiver| {
        format!(
            r#"
src ~[String -> I32] = ["k" -> 7]
score = src.get("k")!
dst ~[String -> I32] = ["k" -> score]
removed = ~dst.remove("k")!
~{receiver}.clear()
$runtime
[:[removed]]
"#
        )
    };
    assert_lookup_conflict(&fixture("src"), "~src.clear()");
    check_place_access_source(&fixture("dst"))
        .expect("a removed value does not depend on the receiver it left");
}

#[test]
fn invoke_remove_checks_live_lookup_dependencies_only_on_success() {
    for source in [
        include_str!(
            "../../../../../tests/cases/map_remove_blocks_live_lookup_on_success/input/@entry.moth"
        ),
        include_str!(
            "../../../../../tests/cases/collection_remove_blocks_live_lookup_on_success/input/@entry.moth"
        ),
    ] {
        assert_lookup_conflict(source, "~receiver.remove");
    }

    check_place_access_source(include_str!(
        "../../../../../tests/cases/remove_allows_lookup_last_use_before_mutation/input/@entry.moth"
    ))
    .expect("the last lookup use precedes removal");
    check_place_access_source(include_str!(
        "../../../../../tests/cases/remove_allows_lookup_use_only_on_failure/input/@entry.moth"
    ))
    .expect("the lookup is read only on the edge where removal did not happen");
}

#[test]
fn same_call_projected_arguments_reserve_cells_not_holder_names() {
    let fixture = |parameter, first, second| {
        format!(
            "Pair = (left I32, right I32)\n\
             combine {{first {parameter}, second ~I32  -> I32:\n\
                 ~second = 7\n\
                 return first + second\n\
             }}\n\
             pair ~= Pair(1, 2)\n\
             result = combine({first}, {second})\n\
             $runtime\n[:[result]]\n"
        )
    };

    for (parameter, first) in [("I32", "pair.left"), ("~I32", "~pair.left")] {
        check_place_access_source(&fixture(parameter, first, "~pair.right"))
            .expect("sibling cells can be reserved together");
    }
    let shared = check_place_access_source(&fixture("I32", "pair.left", "~pair.left"))
        .expect_err("a mutable argument cannot reserve the shared argument's cell");
    assert_borrow_error_view::<SharedMutableConflictView>(shared);
    let exclusive = check_place_access_source(&fixture("~I32", "~pair.left", "~pair.left"))
        .expect_err("two mutable arguments cannot reserve the same cell");
    assert_borrow_error_view::<MultipleMutableBorrowsView>(exclusive);
}

#[test]
fn same_call_lazy_sibling_overlap_matches_staged_and_immediate_reservations() {
    use super::borrow_checker_call_summary_tests::assert_borrow_code_at;

    for tag in ["marker()", "0"] {
        for (parameter, setup, entry, rejects) in [
            (
                "pair ~Pair",
                "",
                "leaf ~= Leaf(1)\npair ~= Pair(leaf, leaf)\nprobe(~pair)",
                true,
            ),
            ("", "    pair ~= Pair(Leaf(1), Leaf(2))\n", "probe()", true),
            (
                "",
                "    left ~= Leaf(1)\n    right ~= Leaf(2)\n    pair ~= Pair(left, right)\n",
                "probe()",
                false,
            ),
        ] {
            let source = format!(
                r#"Leaf = (value I32)
Pair = (left Leaf, right Leaf)

marker {{  -> I32:
    return 0
}}

set_both {{left ~I32, right ~I32, tag I32 :
    ~left = 7
    ~right = 9
}}

probe {{{parameter}:
{setup}    set_both(~pair.left.value, ~pair.right.value, {tag})
}}

{entry}
"#
            );
            let result = check_place_access_source(&source);
            if rejects {
                let error = result.expect_err("both operands may reserve the same scalar cell");
                assert_borrow_code_at(error, &source, "~pair.right.value", "MOTH-BORROW-0002");
            } else {
                result.expect("distinct leaf allocations can be reserved together");
            }
        }
    }
}

#[test]
fn only_a_must_derived_child_can_use_a_live_parent_loan() {
    let source = |body| {
        format!(
            "probe {{  -> I32:\n\
                 data ~= 1\n\
                 parent ~= data\n\
                 child ~= parent\n\
                 {body}\n\
             }}\n\
             $runtime\n[:[probe()]]\n"
        )
    };
    check_place_access_source(&source("~child = 2\nreturn parent"))
        .expect("the child can exercise its live parent loan");
    let parent = check_place_access_source(&source("~parent = 2\nreturn child"))
        .expect_err("the parent cannot ignore its live child");
    assert_invalid_mutable_access_reason(
        parent,
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );

    let joined = check_place_access_source(
        "probe {flag Bool  -> I32:\n\
             first ~= 1\n\
             second ~= 2\n\
             parent ~= first\n\
             child ~= 0\n\
             if flag {\n\
                 ~child = parent\n\
             else:\n\
                 ~child = second\n\
             }\n\
             ~child = 4\n\
             return parent\n\
         }\n\
         $runtime\n[:[probe(true)]]\n",
    )
    .expect_err("derivation on only one incoming path does not authorise the joined child");
    assert_invalid_mutable_access_reason(
        joined,
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
}

#[test]
fn mutable_alias_final_read_in_same_statement_blocks_source_read() {
    for comparison in ["data is writer", "writer is data"] {
        let source = format!("data ~= 1\nwriter ~= data\nsame = {comparison}\n");
        let (ast, mut path_fork, mut string_table) = parse_single_file_ast(&source);
        let external_package_registry = default_external_package_registry(&mut string_table);
        let hir = lower_hir(
            ast,
            &mut string_table,
            &mut path_fork,
            &external_package_registry,
        );
        let error = run_borrow_checker(&hir, &external_package_registry, &path_fork, &string_table)
            .expect_err("exclusive holder is still active during its final-read statement");
        assert_borrow_error_view::<SharedMutableConflictView>(error);
    }
}

#[test]
fn mutable_alias_reachable_write_keeps_loan_active() {
    for body in [
        "snapshot = copy data\nif flag {\n~writer = 2\n}\n",
        "observed = writer\nsnapshot = copy data\nif flag {\n~writer = 2\n}\n",
        "loop flag {\n~writer = 2\nsnapshot = copy data\n}\n",
    ] {
        let source = format!("probe {{flag Bool :\ndata ~= 1\nwriter ~= data\n{body}}}\n");
        let (ast, mut path_fork, mut string_table) = parse_single_file_ast(&source);
        let external_package_registry = default_external_package_registry(&mut string_table);
        let hir = lower_hir(
            ast,
            &mut string_table,
            &mut path_fork,
            &external_package_registry,
        );
        let error = run_borrow_checker(&hir, &external_package_registry, &path_fork, &string_table)
            .expect_err("a reachable write through the holder keeps its exclusive loan active");
        assert_borrow_error_view::<SharedMutableConflictView>(error);
    }
}

#[test]
fn slot_self_update_preserves_value_backed_role_and_provenance() {
    let source = r#"identity {input String  -> String:
return input
}
source ~= "source"
target ~= identity(source)
~target = target
sentinel = 0
observed = copy target
"#;
    let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
    let external_package_registry = default_external_package_registry(&mut string_table);
    let hir = lower_hir(
        ast,
        &mut string_table,
        &mut path_fork,
        &external_package_registry,
    );
    let report = run_borrow_checker(&hir, &external_package_registry, &path_fork, &string_table)
        .expect("self-updating a slot must preserve its call-result value role");
    let target = find_local_by_name(&hir, &path_fork, &string_table, "target")
        .expect("the fixture declares a mutable target slot");
    let source_local = find_local_by_name(&hir, &path_fork, &string_table, "source")
        .expect("the identity call aliases the source allocation");
    let update = hir
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .find(|statement| {
            matches!(
                &statement.kind,
                HirStatementKind::Write {
                    target: HirWriteTarget::AssignPlace(destination),
                    value,
                } if destination.root == target
                    && hir.expressions.projections(destination.projections).is_empty()
                    && matches!(
                        &hir.expressions.expression(*value).kind,
                        HirExpressionKind::Load(source_place)
                            if source_place.root == target
                                && hir.expressions.projections(source_place.projections).is_empty()
                    )
            )
        })
        .expect("the direct self-assignment should lower to a local Update");
    let sentinel =
        find_local_definition_statement_id_for_name(&hir, &path_fork, &string_table, "sentinel")
            .expect("the sentinel follows the self-update");

    for (statement_id, context) in [
        (update.id, "before self-update"),
        (sentinel, "after self-update"),
    ] {
        let snapshot = report.analysis.statement_entry_states[&statement_id]
            .locals
            .iter()
            .find(|local| local.local == target)
            .expect("the statement snapshot should contain the target");
        assert_eq!(
            snapshot.mode,
            LocalMode::SLOT,
            "target should remain a value-backed slot {context}"
        );
        assert!(
            snapshot.alias_roots.contains(&source_local),
            "target should retain the call-result allocation root {context}"
        );
        assert!(
            !snapshot.alias_roots.contains(&target),
            "target must not become an alias of its own binding cell {context}"
        );
    }
}

#[test]
fn fresh_update_preserves_possible_alias_write_through_after_join() {
    let source = "probe {flag Bool :\n\
source ~= \"source\"\n\
target ~= \"old\"\n\
if flag {\n\
    ~target = source\n\
else:\n\
    ~target = \"branch\"\n\
}\n\
~target = \"replacement\"\n\
sentinel = 0\n\
}";
    let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
    let external_package_registry = default_external_package_registry(&mut string_table);
    let hir = lower_hir(
        ast,
        &mut string_table,
        &mut path_fork,
        &external_package_registry,
    );
    let report = run_borrow_checker(&hir, &external_package_registry, &path_fork, &string_table)
        .expect("the joined update has no competing holder");
    let target = find_local_by_name(&hir, &path_fork, &string_table, "target")
        .expect("the fixture declares its update destination");
    let source_local = find_local_by_name(&hir, &path_fork, &string_table, "source")
        .expect("the alias branch has a source root");
    let sentinel =
        find_local_definition_statement_id_for_name(&hir, &path_fork, &string_table, "sentinel")
            .expect("the sentinel follows the update");
    let update = hir
        .blocks
        .iter()
        .find_map(|block| {
            let sentinel_index = block
                .statements
                .iter()
                .position(|statement| statement.id == sentinel)?;
            block.statements[..sentinel_index]
                .iter()
                .rfind(|statement| {
                    matches!(
                        &statement.kind,
                        HirStatementKind::Write {
                            target: HirWriteTarget::AssignPlace(place),
                            ..
                        } if place.root == target
                            && hir.expressions.projections(place.projections).is_empty()
                    )
                })
        })
        .expect("the source assignment should lower to an update");
    let update_entry = &report.analysis.statement_entry_states[&update.id];
    let target_before = update_entry
        .locals
        .iter()
        .find(|local| local.local == target)
        .expect("the update entry should contain its destination");
    assert!(target_before.mode.contains(LocalMode::SLOT));
    assert!(target_before.mode.contains(LocalMode::ALIAS));
    assert!(target_before.alias_roots.contains(&source_local));

    let target_after = report.analysis.statement_entry_states[&sentinel]
        .locals
        .iter()
        .find(|local| local.local == target)
        .expect("the sentinel entry should contain the updated destination");
    assert!(target_after.mode.contains(LocalMode::SLOT));
    assert!(target_after.mode.contains(LocalMode::ALIAS));
    // The alias path still writes through the source cell even though this write stored a fresh
    // value, so the write-through identity must survive the update.
    assert!(target_after.write_targets.contains(&source_local));
}

#[test]
fn dedicated_alias_call_update_preserves_mixed_destination_roots() {
    let source = "identity {input String  -> String:\n\
return input\n\
}\n\
probe {flag Bool :\n\
argument ~= \"argument\"\n\
source ~= \"source\"\n\
target ~= \"old\"\n\
if flag {\n\
    ~target = source\n\
else:\n\
    ~target = \"branch\"\n\
}\n\
unused = identity(argument)\n\
sentinel = 0\n\
}";
    let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
    let external_package_registry = default_external_package_registry(&mut string_table);
    let (mut hir, type_environment) = lower_ast(
        ast,
        &mut string_table,
        &mut path_fork,
        &external_package_registry,
    )
    .expect("the fixture should lower");
    let target = find_local_by_name(&hir, &path_fork, &string_table, "target")
        .expect("the fixture declares its update destination");

    let (call_result, call_region) = hir
        .blocks
        .iter()
        .find_map(|block| {
            block
                .statements
                .iter()
                .find_map(|statement| match &statement.kind {
                    HirStatementKind::Call { args, results, .. } if args.len() == 1 => {
                        match results.as_slice() {
                            [HirLocalDestination::Define(local)] => Some((*local, block.region)),
                            _ => None,
                        }
                    }
                    _ => None,
                })
        })
        .expect("the identity call should define a result local");
    let target_type = hir
        .blocks
        .iter()
        .flat_map(|block| &block.locals)
        .find(|local| local.id == target)
        .map(|local| local.ty)
        .expect("the update destination should have a declared type");
    let replacement_value = crate::compiler_frontend::tests::hir_fixture_support::expression(
        HirExpressionKind::Load(HirPlace::local(target)),
        target_type,
        call_region,
        ValueKind::Place,
        &mut hir.expressions,
    );

    let mut updated_call_id = None;
    let mut retargeted_consumer = false;
    for block in &mut hir.blocks {
        for statement in &mut block.statements {
            match &mut statement.kind {
                HirStatementKind::Call { args, results, .. }
                    if args.len() == 1
                        && matches!(
                            results.as_slice(),
                            [HirLocalDestination::Define(local)] if *local == call_result
                        ) =>
                {
                    results[0] = HirLocalDestination::Update(target);
                    updated_call_id = Some(statement.id);
                }
                HirStatementKind::Write { value, .. }
                    if matches!(
                        &hir.expressions.expression(*value).kind,
                        HirExpressionKind::Load(place) if place.root == call_result
                    ) =>
                {
                    *value = replacement_value;
                    retargeted_consumer = true;
                }
                _ => {}
            }
        }
    }
    assert!(
        updated_call_id.is_some(),
        "the call result should now update the mixed local"
    );
    assert!(
        retargeted_consumer,
        "the following value use should load the updated destination"
    );

    crate::compiler_frontend::hir::validate_hir_module(
        &hir,
        &type_environment,
        &external_package_registry,
    )
    .expect("the dedicated result update must remain structurally valid HIR");
    let report = run_borrow_checker_with_types(
        &hir,
        &type_environment,
        &external_package_registry,
        &path_fork,
        &string_table,
    )
    .expect("the alias return should preserve the mixed update roots");
    let sentinel =
        find_local_definition_statement_id_for_name(&hir, &path_fork, &string_table, "sentinel")
            .expect("the sentinel follows the operation update");
    let entry = &report.analysis.statement_entry_states[&sentinel];
    let state = entry
        .locals
        .iter()
        .find(|local| local.local == target)
        .expect("the sentinel should retain the result destination");
    let source = find_local_by_name(&hir, &path_fork, &string_table, "source")
        .expect("the mixed alias branch has a source root");
    let argument = find_local_by_name(&hir, &path_fork, &string_table, "argument")
        .expect("the returned value has an independent source root");
    assert!(state.mode.contains(LocalMode::SLOT));
    assert!(state.mode.contains(LocalMode::ALIAS));
    // The call result provides the new observed value; the earlier alias path still writes
    // through its source cell.
    assert!(state.write_targets.contains(&source));
    assert!(state.alias_roots.contains(&argument));
}

#[test]
fn loop_local_alias_next_declaration_does_not_prolong_previous_loan() {
    let source = "probe {flag Bool :\n\
                  data ~= 1\nloop flag {\nwriter ~= data\n\
                  observed = copy writer\nsnapshot = copy data\n}\n}\n";
    let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
    let external_package_registry = default_external_package_registry(&mut string_table);
    let hir = lower_hir(
        ast,
        &mut string_table,
        &mut path_fork,
        &external_package_registry,
    );
    run_borrow_checker(&hir, &external_package_registry, &path_fork, &string_table)
        .expect("the observed loop-local loan ends before the source read each iteration");
}

#[test]
fn unequal_path_diamond_expires_alias_after_merge_final_read() {
    for reverse_numbering in [false, true] {
        for mutable_alias in [false, true] {
            check_unequal_path_alias_activity(reverse_numbering, mutable_alias, false);
        }
    }
}

#[test]
fn unequal_path_diamond_keeps_alias_used_on_one_future_branch_active() {
    for reverse_numbering in [false, true] {
        for mutable_alias in [false, true] {
            check_unequal_path_alias_activity(reverse_numbering, mutable_alias, true);
        }
    }
}

fn check_unequal_path_alias_activity(
    reverse_numbering: bool,
    mutable_alias: bool,
    later_branch_use: bool,
) {
    use crate::compiler_frontend::compiler_messages::InvalidMutableAccessReason;
    use crate::compiler_frontend::tests::hir_fixture_support::{
        bool_expression, expression, statement,
    };

    let source = "scores ~[String -> I32] = [\"Priya\" -> 10]\nresult = scores\n";
    let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
    let external_package_registry = default_external_package_registry(&mut string_table);
    let mut hir = lower_hir(
        ast,
        &mut string_table,
        &mut path_fork,
        &external_package_registry,
    );
    let root = find_local_by_name(&hir, &path_fork, &string_table, "scores")
        .expect("fixture declares the map root");
    let result = find_local_by_name(&hir, &path_fork, &string_table, "result")
        .expect("fixture declares the result alias");
    let start = hir.start_function.expect("fixture has a start function");
    let entry_id = hir.functions[start.0 as usize].entry;
    let (region, result_type, success_definition) = {
        let entry = &mut hir.blocks[entry_id.0 as usize];
        let region = entry.region;
        let result_local = entry
            .locals
            .iter_mut()
            .find(|local| local.id == result)
            .expect("result is declared in the entry region");
        result_local.mutable = true;
        let result_type = result_local.ty;
        let definition_index = entry
            .statements
            .iter()
            .position(|statement| {
                matches!(
                    &statement.kind,
                    HirStatementKind::Write {
                        target: HirWriteTarget::DefineLocal(local),
                        ..
                    } if *local == result
                )
            })
            .expect("fixture binds the result alias");
        (
            region,
            result_type,
            entry.statements.remove(definition_index),
        )
    };
    let mut handler_definition = success_definition.clone();
    handler_definition.id = HirNodeId(80_000);
    if !mutable_alias {
        hir.side_table
            .bind_local_origin(result, HirLocalOriginKind::CompilerTemp, None, None);
    }

    // Both paths write the same result, but the error path has an adapter before its handler.
    // BFS therefore visits the merge before the handler, independently of block numbering.
    let base = hir.blocks.len() as u32;
    let block_id = |offset| {
        BlockId(
            base + if reverse_numbering {
                5 - offset
            } else {
                offset
            },
        )
    };
    let success = block_id(0);
    let transfer = block_id(1);
    let handler = block_id(2);
    let merge = block_id(3);
    let later_use = block_id(4);
    let exit = block_id(5);
    let load = |expressions: &mut HirExpressionStore, local| {
        expression(
            HirExpressionKind::Load(HirPlace::local(local)),
            result_type,
            region,
            ValueKind::Place,
            expressions,
        )
    };
    let jump = |target| HirTerminator::Jump {
        target,
        args: vec![],
    };
    let exit_terminator = hir.blocks[entry_id.0 as usize].terminator.clone();
    let condition = bool_expression(true, builtin_type_ids::BOOL, region, &mut hir.expressions);
    hir.blocks[entry_id.0 as usize].terminator = HirTerminator::If {
        condition,
        then_block: success,
        else_block: transfer,
    };
    let access = if mutable_alias {
        // This exercises the companion active-mutable-loan check for a shared root read.
        HirStatementKind::Expr(load(&mut hir.expressions, root))
    } else {
        HirStatementKind::MapOp {
            op: HirMapOp::Clear,
            receiver: load(&mut hir.expressions, root),
            args: HirValueRange::empty(),
            result: None,
        }
    };
    let result_read = load(&mut hir.expressions, result);
    let later_condition =
        bool_expression(true, builtin_type_ids::BOOL, region, &mut hir.expressions);
    let later_read = load(&mut hir.expressions, result);
    let mut blocks = vec![
        HirBlock {
            id: success,
            region,
            locals: vec![],
            statements: vec![success_definition],
            terminator: jump(merge),
        },
        HirBlock {
            id: transfer,
            region,
            locals: vec![],
            statements: vec![],
            terminator: jump(handler),
        },
        HirBlock {
            id: handler,
            region,
            locals: vec![],
            statements: vec![handler_definition],
            terminator: jump(merge),
        },
        HirBlock {
            id: merge,
            region,
            locals: vec![],
            statements: vec![
                statement(80_003, HirStatementKind::Expr(result_read), 3),
                statement(80_004, access, 4),
            ],
            terminator: if later_branch_use {
                HirTerminator::If {
                    condition: later_condition,
                    then_block: later_use,
                    else_block: exit,
                }
            } else {
                jump(exit)
            },
        },
        HirBlock {
            id: later_use,
            region,
            locals: vec![],
            statements: vec![statement(80_006, HirStatementKind::Expr(later_read), 6)],
            terminator: jump(exit),
        },
        HirBlock {
            id: exit,
            region,
            locals: vec![],
            statements: vec![],
            terminator: exit_terminator,
        },
    ];
    blocks.sort_by_key(|block| block.id.0);
    hir.blocks.extend(blocks);

    let report = run_borrow_checker(&hir, &external_package_registry, &path_fork, &string_table);
    if later_branch_use {
        let error = report.expect_err("one later-use branch must keep the alias active");
        if mutable_alias {
            assert_borrow_error_view::<SharedMutableConflictView>(error);
        } else {
            assert_invalid_mutable_access_reason(
                error,
                InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
            );
        }
    } else {
        report.expect("the result's last read precedes access and must expire on this CFG");
    }
}

// WHAT: hidden map-operation transfer facts that integration output cannot inspect.
// WHY: integration tests own user-visible map borrow behavior; these narrow state
//      assertions protect the receiver-alias shape, MayConsume last-use classification,
//      and nested aggregate-literal advisory transfer facts.

#[test]
fn map_get_operation_result_alias_retains_receiver_root() {
    // WHAT: the first-class HIR map-operation result aliases the receiver root before catch
    //      handling transfers the success value.
    // WHY: later conflict analysis reads this alias state; integration only sees the
    //      resulting conflict, not which root the get binding aliases.
    let source = r#"scores ~[String -> I32] = ["Priya" -> 10]
score = scores.get("Priya") catch {
then 0
}
"#;
    let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
    let external_package_registry = default_external_package_registry(&mut string_table);
    let hir = lower_hir(
        ast,
        &mut string_table,
        &mut path_fork,
        &external_package_registry,
    );
    let report = run_borrow_checker(&hir, &external_package_registry, &path_fork, &string_table)
        .expect("a get with no later mutation should pass");

    let scores_local = find_local_by_name(&hir, &path_fork, &string_table, "scores")
        .expect("should locate the receiver local by name");
    let (result_local, following_statement) =
        find_map_op_result_and_following_statement(&hir, HirMapOp::Get)
            .expect("should locate the get operation result and its consumer");
    let entry_state = report
        .analysis
        .statement_entry_states
        .get(&following_statement)
        .expect("the operation-result consumer should have an entry snapshot");
    let result_snapshot = entry_state
        .locals
        .iter()
        .find(|snapshot| snapshot.local == result_local)
        .expect("entry snapshot should include the map-operation result");

    assert!(
        result_snapshot.mode.contains(LocalMode::SLOT),
        "get result should be stored in a caller slot, got mode {:?}",
        result_snapshot.mode
    );
    assert!(
        !result_snapshot.mode.contains(LocalMode::ALIAS),
        "get result should not be a write-through alias binding, got mode {:?}",
        result_snapshot.mode
    );
    assert!(
        result_snapshot.alias_roots.contains(&scores_local),
        "get result alias root should be the receiver, got {:?}",
        result_snapshot.alias_roots
    );
}

#[test]
fn map_remove_result_is_fresh_owned() {
    // WHAT: the binding produced by fallible map `remove` is a fresh owned slot with no
    //      receiver alias root, unlike `get`.
    // WHY: the Fresh result-alias decision is a hidden transfer fact; if remove aliased
    //      the receiver, a later mutation would falsely conflict with the removed value.
    let source = r#"scores ~[String -> String] = ["Priya" -> "ten"]
removed = ~scores.remove("Priya") catch {
then ""
}
sentinel = 0"#;
    let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
    let external_package_registry = default_external_package_registry(&mut string_table);
    let hir = lower_hir(
        ast,
        &mut string_table,
        &mut path_fork,
        &external_package_registry,
    );
    let receiver_local = find_local_by_name(&hir, &path_fork, &string_table, "scores")
        .expect("should locate the map receiver by name");
    let report = run_borrow_checker(&hir, &external_package_registry, &path_fork, &string_table)
        .expect("a remove with no later mutation should pass");

    let removed_local = find_local_by_name(&hir, &path_fork, &string_table, "removed")
        .expect("should locate the remove binding by name");
    let sentinel_statement =
        find_local_definition_statement_id_for_name(&hir, &path_fork, &string_table, "sentinel")
            .expect("should locate the sentinel statement by its assigned local");
    let entry_state = report
        .analysis
        .statement_entry_states
        .get(&sentinel_statement)
        .expect("sentinel statement should have an entry snapshot");
    let result_snapshot = entry_state
        .locals
        .iter()
        .find(|snapshot| snapshot.local == removed_local)
        .expect("entry snapshot should include the remove binding");

    assert!(
        result_snapshot.mode.contains(LocalMode::SLOT),
        "remove result should own a fresh slot, got mode {:?}",
        result_snapshot.mode
    );
    assert!(
        !result_snapshot.mode.contains(LocalMode::ALIAS),
        "remove result should not alias the receiver, got mode {:?} with aliases {:?}",
        result_snapshot.mode,
        result_snapshot.alias_roots
    );
    assert!(
        !result_snapshot.alias_roots.contains(&receiver_local),
        "remove result should not carry the map receiver root, got {:?}",
        result_snapshot.alias_roots
    );
    assert!(
        !result_snapshot.alias_roots.is_empty(),
        "remove result should retain its independent allocation provenance"
    );
}

#[test]
fn map_set_final_use_records_advisory_transfer_without_invalidating_roots() {
    // WHAT: `set` MayConsumeShared on final-use non-copy key and value inputs records transfer advice.
    // WHY: optional destruction responsibility must not rewrite mandatory source state.
    let source = r#"scores ~[String -> String] = [->]
key ~= "key"
value ~= "hello"
~scores.set(key, value) catch {
}
sentinel = 0"#;
    let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
    let external_package_registry = default_external_package_registry(&mut string_table);
    let hir = lower_hir(
        ast,
        &mut string_table,
        &mut path_fork,
        &external_package_registry,
    );
    let report = run_borrow_checker(&hir, &external_package_registry, &path_fork, &string_table)
        .expect("a final-use set with no later value use should pass");

    let set_block = hir
        .blocks
        .iter()
        .find(|block| {
            matches!(
                &block.terminator,
                HirTerminator::Invoke {
                    operation: HirFallibleOperation::MapOp {
                        op: HirMapOp::Set,
                        ..
                    },
                    ..
                }
            )
        })
        .expect("should locate the final-use set operation");
    let set_fact = report
        .analysis
        .terminator_fact(set_block.id)
        .expect("set operation should have a terminator fact");
    assert_eq!(
        set_fact.conflicts_checked, 3,
        "the isolated transfer probe must not increment the caller conflict count"
    );
    assert_eq!(
        set_fact.mutable_roots.len(),
        3,
        "the isolated transfer probe must not duplicate caller access roots"
    );
    assert_eq!(
        report.analysis.statement_facts.len(),
        hir.blocks
            .iter()
            .map(|block| block.statements.len())
            .sum::<usize>(),
        "the isolated transfer probe must not duplicate statement facts"
    );

    let sentinel_statement =
        find_local_definition_statement_id_for_name(&hir, &path_fork, &string_table, "sentinel")
            .expect("should locate the sentinel statement by its assigned local");
    let entry_state = report
        .analysis
        .statement_entry_states
        .get(&sentinel_statement)
        .expect("sentinel statement should have an entry snapshot");
    for name in ["key", "value"] {
        let local = find_local_by_name(&hir, &path_fork, &string_table, name)
            .unwrap_or_else(|| panic!("should locate the inserted {name} local by name"));
        let snapshot = entry_state
            .locals
            .iter()
            .find(|snapshot| snapshot.local == local)
            .unwrap_or_else(|| panic!("entry snapshot should include the inserted {name} local"));

        assert!(
            snapshot.mode.contains(LocalMode::SLOT),
            "final-use set should keep the inserted {name} root initialized, got mode {:?} with aliases {:?}",
            snapshot.mode,
            snapshot.alias_roots
        );

        assert!(
            report.analysis.value_facts().any(|(_, fact)| {
                fact.optional_transfer == OptionalTransferStatus::Transfer
                    && fact.roots.contains(&local)
            }),
            "final-use set should record advisory transfer for {name}"
        );
    }
}

#[test]
fn earlier_read_of_a_shared_row_keeps_the_later_transfer() {
    let source = r#"scores ~[String -> String] = [->]
key ~= "key"
value ~= "hello"
~scores.set(key, value) catch {
}
sentinel = 0"#;
    let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
    let registry = default_external_package_registry(&mut string_table);
    let mut hir = lower_hir(ast, &mut string_table, &mut path_fork, &registry);
    let (block_id, shared_argument) = hir
        .blocks
        .iter()
        .find_map(|block| match &block.terminator {
            HirTerminator::Invoke {
                operation:
                    HirFallibleOperation::MapOp {
                        op: HirMapOp::Set,
                        args,
                        ..
                    },
                ..
            } => Some((
                block.id,
                *hir.expressions
                    .values(*args)
                    .get(1)
                    .expect("set should have a value argument"),
            )),
            _ => None,
        })
        .expect("the fixture should contain a map set");
    let next_statement_id = hir
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .map(|statement| statement.id.0)
        .max()
        .unwrap_or(0)
        .checked_add(1)
        .expect("HIR statement IDs should have room for the injected read");
    let shared_read = HirStatement {
        id: HirNodeId(next_statement_id),
        kind: HirStatementKind::Expr(shared_argument),
        span: None,
    };
    let read = shared_read.id;
    hir.side_table.map_statement(None, &shared_read);
    hir.blocks
        .iter_mut()
        .find(|block| block.id == block_id)
        .expect("the set block should remain present")
        .statements
        .push(shared_read);

    let report = run_borrow_checker(&hir, &registry, &path_fork, &string_table)
        .expect("the earlier shared read should not invalidate the later set");
    assert_eq!(
        fact_at(&report, read, shared_argument).optional_transfer,
        OptionalTransferStatus::NotAttempted
    );
    let set = report
        .analysis
        .terminator_fact(block_id)
        .expect("the map set is checked");
    assert_eq!(
        set.values
            .get(shared_argument)
            .expect("the set uses the shared row")
            .optional_transfer,
        OptionalTransferStatus::Transfer
    );
}

#[test]
fn map_set_later_use_keeps_mutable_inputs_borrowed() {
    // WHAT: `set` MayConsumeShared on later-use key and value inputs borrows rather than moving.
    // WHY: last-use classification must not unconditionally move; the root stays live so
    //      the binding remains usable, which a regression to always-move would break.
    let source = r#"scores ~[String -> String] = [->]
key ~= "key"
value ~= "hello"
~scores.set(key, value) catch {
}
key_label = key
label = value
"#;
    let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
    let external_package_registry = default_external_package_registry(&mut string_table);
    let hir = lower_hir(
        ast,
        &mut string_table,
        &mut path_fork,
        &external_package_registry,
    );
    let report = run_borrow_checker(&hir, &external_package_registry, &path_fork, &string_table)
        .expect("a later-use mutable set should borrow and keep the value usable");

    let first_use_statement =
        find_local_definition_statement_id_for_name(&hir, &path_fork, &string_table, "key_label")
            .expect("should locate the first later-use statement by its assigned local");
    let entry_state = report
        .analysis
        .statement_entry_states
        .get(&first_use_statement)
        .expect("first later-use statement should have an entry snapshot");

    for name in ["key", "value"] {
        let local = find_local_by_name(&hir, &path_fork, &string_table, name)
            .unwrap_or_else(|| panic!("should locate the inserted {name} local by name"));
        let snapshot = entry_state
            .locals
            .iter()
            .find(|snapshot| snapshot.local == local)
            .unwrap_or_else(|| panic!("entry snapshot should include the inserted {name} local"));

        assert!(
            snapshot.mode.contains(LocalMode::SLOT),
            "later-use set should keep the {name} as a live slot, got mode {:?}",
            snapshot.mode
        );
        assert!(
            !snapshot.mode.is_definitely_uninit(),
            "later-use set should not move the {name} root, got mode {:?} with aliases {:?}",
            snapshot.mode,
            snapshot.alias_roots
        );
        assert!(
            report.analysis.value_facts().any(|(_, fact)| {
                fact.optional_transfer == OptionalTransferStatus::Borrow
                    && fact.roots.contains(&local)
            }),
            "later-use set should record advisory borrow fallback for {name}"
        );
    }
}

#[test]
fn later_use_nested_map_literal_records_borrow_without_invalidating_root() {
    let source = r#"value ~= "hello"
scores ~[String -> [String -> String]] = ["outer" -> ["inner" -> value]]
label = value
"#;
    let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
    let external_package_registry = default_external_package_registry(&mut string_table);
    let hir = lower_hir(
        ast,
        &mut string_table,
        &mut path_fork,
        &external_package_registry,
    );
    let report = run_borrow_checker(&hir, &external_package_registry, &path_fork, &string_table)
        .expect("a later-use nested literal should retain shared storage");

    let value_local = find_local_by_name(&hir, &path_fork, &string_table, "value")
        .expect("should locate the inner inserted value local by name");
    assert!(
        report.analysis.value_facts().any(|(_, fact)| {
            fact.optional_transfer == OptionalTransferStatus::Borrow
                && fact.roots.contains(&value_local)
        }),
        "later-use nested literal should record advisory borrow fallback"
    );

    let label_statement =
        find_local_definition_statement_id_for_name(&hir, &path_fork, &string_table, "label")
            .expect("should locate the later value use");
    let entry_state = report
        .analysis
        .statement_entry_states
        .get(&label_statement)
        .expect("later value use should have an entry snapshot");
    let value_snapshot = entry_state
        .locals
        .iter()
        .find(|snapshot| snapshot.local == value_local)
        .expect("entry snapshot should include the inserted value local");
    assert!(
        value_snapshot.mode.contains(LocalMode::SLOT),
        "later-use nested literal should keep the source initialized, got mode {:?}",
        value_snapshot.mode
    );
}

#[test]
fn nested_map_literal_records_inner_transfer_without_invalidating_root() {
    // WHAT: a nested map literal records transfer advice for its inner value.
    // WHY: the work-stack traversal must leave mandatory source state intact.
    let source = r#"value ~= "hello"
scores ~[String -> [String -> String]] = ["outer" -> ["inner" -> value]]
sentinel = 0"#;
    let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
    let external_package_registry = default_external_package_registry(&mut string_table);
    let hir = lower_hir(
        ast,
        &mut string_table,
        &mut path_fork,
        &external_package_registry,
    );
    let report = run_borrow_checker(&hir, &external_package_registry, &path_fork, &string_table)
        .expect("a final-use nested literal with no later value use should pass");

    let value_local = find_local_by_name(&hir, &path_fork, &string_table, "value")
        .expect("should locate the inner inserted value local by name");
    let sentinel_statement =
        find_local_definition_statement_id_for_name(&hir, &path_fork, &string_table, "sentinel")
            .expect("should locate the sentinel statement by its assigned local");
    let entry_state = report
        .analysis
        .statement_entry_states
        .get(&sentinel_statement)
        .expect("sentinel statement should have an entry snapshot");
    let value_snapshot = entry_state
        .locals
        .iter()
        .find(|snapshot| snapshot.local == value_local)
        .expect("entry snapshot should include the inner inserted value local");

    assert!(
        value_snapshot.mode.contains(LocalMode::SLOT),
        "nested literal should keep the inner inserted value initialized, got mode {:?} with aliases {:?}",
        value_snapshot.mode,
        value_snapshot.alias_roots
    );
    assert!(
        report.analysis.value_facts().any(|(_, fact)| {
            fact.optional_transfer == OptionalTransferStatus::Transfer
                && fact.roots.contains(&value_local)
        }),
        "nested literal should record advisory transfer for the inner value"
    );
}

#[test]
fn struct_direct_load_keeps_optional_transfer_not_attempted() {
    // WHAT: direct struct field loads record no optional transfer, even at their final use.
    // WHY: traversing struct fields must not apply map and collection ownership semantics.
    for later_use in ["sentinel = 0", "label = value"] {
        let source = format!(
            "Point = (\nf String,\n)\nvalue ~= \"hello\"\npoint = Point(value)\n{later_use}\n"
        );
        let (ast, mut path_fork, mut string_table) = parse_single_file_ast(&source);
        let external_package_registry = default_external_package_registry(&mut string_table);
        let hir = lower_hir(
            ast,
            &mut string_table,
            &mut path_fork,
            &external_package_registry,
        );
        let report =
            run_borrow_checker(&hir, &external_package_registry, &path_fork, &string_table)
                .expect("a direct struct field load should preserve the source");
        let value_local = find_local_by_name(&hir, &path_fork, &string_table, "value")
            .expect("should locate the struct field source");
        let mut loads = 0;
        for (row, fact) in report.analysis.value_facts() {
            if loaded_local(&hir, row) == Some(value_local) {
                loads += 1;
                assert_eq!(
                    fact.optional_transfer,
                    OptionalTransferStatus::NotAttempted,
                    "direct struct field load must not attempt transfer with {later_use}"
                );
            }
        }
        assert!(loads > 0, "the struct field source must have a load fact");
    }
}

#[test]
fn variant_direct_load_keeps_optional_transfer_not_attempted() {
    // WHAT: direct variant payload loads record no optional transfer at final or later use.
    // WHY: traversing variants must preserve the same no-transfer behaviour as struct fields.
    for later_use in ["sentinel = 0", "label = value"] {
        let source = format!(
            "Opt = (:\nEmpty,\nSome = ( item String ),\n)\nvalue ~= \"hello\"\nopt = Opt::Some(value)\n{later_use}\n"
        );
        let (ast, mut path_fork, mut string_table) = parse_single_file_ast(&source);
        let external_package_registry = default_external_package_registry(&mut string_table);
        let hir = lower_hir(
            ast,
            &mut string_table,
            &mut path_fork,
            &external_package_registry,
        );
        let report =
            run_borrow_checker(&hir, &external_package_registry, &path_fork, &string_table)
                .expect("a direct variant payload load should preserve the source");
        let value_local = find_local_by_name(&hir, &path_fork, &string_table, "value")
            .expect("should locate the variant payload source");
        let mut loads = 0;
        for (row, fact) in report.analysis.value_facts() {
            if loaded_local(&hir, row) == Some(value_local) {
                loads += 1;
                assert_eq!(
                    fact.optional_transfer,
                    OptionalTransferStatus::NotAttempted,
                    "direct variant payload load must not attempt transfer with {later_use}"
                );
            }
        }
        assert!(
            loads > 0,
            "the variant payload source must have a load fact"
        );
    }
}

#[test]
fn retained_alias_result_borrows_named_final_use_argument() {
    let source = r#"alias {input String  -> String:
return input
}
value ~= "hello"
result = alias(value)
sentinel = 0
"#;
    let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
    let external_package_registry = default_external_package_registry(&mut string_table);
    let hir = lower_hir(
        ast,
        &mut string_table,
        &mut path_fork,
        &external_package_registry,
    );
    let report = run_borrow_checker(&hir, &external_package_registry, &path_fork, &string_table)
        .expect("a retained aliased result should borrow its final-use argument");

    let (call, argument) = hir
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .find_map(|statement| match &statement.kind {
            HirStatementKind::Call { args, results, .. }
                if !results.is_empty() && args.len() == 1 =>
            {
                Some((statement.id, hir.expressions.values(*args)[0]))
            }
            _ => None,
        })
        .expect("the alias call should have one actual argument row");
    assert_eq!(
        fact_at(&report, call, argument).optional_transfer,
        OptionalTransferStatus::Borrow,
        "retained-result protection must record the downgraded row as a borrow"
    );

    let value_local = find_local_by_name(&hir, &path_fork, &string_table, "value")
        .expect("should locate the aliased argument local");
    let result_local = find_local_by_name(&hir, &path_fork, &string_table, "result")
        .expect("should locate the retained result local");
    let sentinel_statement =
        find_local_definition_statement_id_for_name(&hir, &path_fork, &string_table, "sentinel")
            .expect("should locate the sentinel statement");
    let entry_state = report
        .analysis
        .statement_entry_states
        .get(&sentinel_statement)
        .expect("sentinel statement should have an entry snapshot");
    let value_snapshot = entry_state
        .locals
        .iter()
        .find(|snapshot| snapshot.local == value_local)
        .expect("entry snapshot should include the aliased argument");
    let result_snapshot = entry_state
        .locals
        .iter()
        .find(|snapshot| snapshot.local == result_local)
        .expect("entry snapshot should include the retained result");

    assert!(
        !value_snapshot.mode.is_definitely_uninit(),
        "a retained alias result must not move its source root, got mode {:?}",
        value_snapshot.mode
    );
    assert!(
        result_snapshot.mode.contains(LocalMode::SLOT),
        "retained alias result should be stored in a caller slot, got mode {:?}",
        result_snapshot.mode
    );
    assert!(
        !result_snapshot.mode.contains(LocalMode::ALIAS),
        "retained alias result should not be a write-through alias binding, got mode {:?}",
        result_snapshot.mode
    );
    assert!(
        result_snapshot.alias_roots.contains(&value_local),
        "retained alias result should retain the named argument root, got {:?}",
        result_snapshot.alias_roots
    );
}

#[test]
fn sharing_a_row_with_a_retaining_call_changes_neither_call() {
    for (calls, inspected) in [
        (
            "inspect(value)\nretained = retain(value)\n",
            Some(OptionalTransferStatus::Borrow),
        ),
        (
            "retained = retain(value)\ninspect(value)\nlabel = retained\n",
            Some(OptionalTransferStatus::Borrow),
        ),
        // Nothing reads the alias again. The checker may still be cautious, so only the
        // comparison with separate rows applies.
        ("retained = retain(value)\ninspect(value)\n", None),
    ] {
        let source = format!(
            "retain {{input String  -> String:\nreturn input\n}}\n\
             inspect {{input String :\n}}\n\
             value ~= \"hello\"\n{calls}sentinel = 0\n"
        );
        let (ast, mut path_fork, mut string_table) = parse_single_file_ast(&source);
        let registry = default_external_package_registry(&mut string_table);
        let mut hir = lower_hir(ast, &mut string_table, &mut path_fork, &registry);
        let retained_call = calls_with_result_presence(&hir, true)
            .into_iter()
            .next()
            .expect("the retaining call should produce a result");
        let transfer_call = calls_with_result_presence(&hir, false)
            .into_iter()
            .next()
            .expect("inspect should be the transfer candidate");
        assert_eq!(
            retained_call.0, transfer_call.0,
            "both use statements should lower into one HIR block"
        );
        let shared_row = *transfer_call.2.first().expect("inspect has one argument");
        let retained_row = *retained_call.2.first().expect("retain has one argument");
        assert_ne!(shared_row, retained_row);
        let separate = run_borrow_checker(&hir, &registry, &path_fork, &string_table)
            .expect("the authored calls are legal");
        replace_call_arguments(&mut hir, retained_call.1, &[shared_row]);

        let shared = run_borrow_checker(&hir, &registry, &path_fork, &string_table)
            .expect("the shared row should remain borrow-safe with a retained result");
        for (call, row) in [
            (retained_call.1, retained_row),
            (transfer_call.1, shared_row),
        ] {
            assert_eq!(
                fact_at(&shared, call, shared_row),
                fact_at(&separate, call, row)
            );
        }
        assert_eq!(
            fact_at(&shared, retained_call.1, shared_row).optional_transfer,
            OptionalTransferStatus::Borrow,
            "a call that returns an alias of its argument keeps the owner"
        );
        if let Some(inspected) = inspected {
            assert_eq!(
                fact_at(&shared, transfer_call.1, shared_row).optional_transfer,
                inspected,
                "a later read still uses the value: {calls}"
            );
        }
    }
}

#[test]
fn sharing_a_row_with_sibling_arguments_keeps_each_call_outcome() {
    for sibling_call_first in [false, true] {
        for argument_layout in 0..3 {
            let calls = if sibling_call_first {
                "pair(value, value)\ninspect(value)\n"
            } else {
                "inspect(value)\npair(value, value)\n"
            };
            let source = format!(
                "pair {{first String, second String :\n}}\n\
                 inspect {{input String :\n}}\n\
                 value ~= \"hello\"\n{calls}sentinel = 0\n"
            );
            let (ast, mut path_fork, mut string_table) = parse_single_file_ast(&source);
            let registry = default_external_package_registry(&mut string_table);
            let mut hir = lower_hir(ast, &mut string_table, &mut path_fork, &registry);
            let inspect_call = calls_with_argument_count(&hir, 1)
                .into_iter()
                .next()
                .expect("inspect should have one actual argument row");
            let pair_call = calls_with_argument_count(&hir, 2)
                .into_iter()
                .next()
                .expect("pair should have two sibling argument rows");
            assert_eq!(inspect_call.0, pair_call.0);
            let shared_row = inspect_call.2[0];
            assert!(!pair_call.2.contains(&shared_row));
            assert_ne!(pair_call.2[0], pair_call.2[1]);
            let pair_roots = pair_call
                .2
                .iter()
                .map(|row| match &hir.expressions.expression(*row).kind {
                    HirExpressionKind::Load(place) | HirExpressionKind::Copy(place) => place.root,
                    _ => panic!("pair arguments should be loads from the shared local"),
                })
                .collect::<Vec<_>>();
            assert_eq!(pair_roots[0], pair_roots[1]);
            let other_sibling_row = pair_call.2[0];
            let ordered_rows = match argument_layout {
                0 => [shared_row, other_sibling_row],
                1 => [other_sibling_row, shared_row],
                _ => [shared_row, shared_row],
            };
            replace_call_arguments(&mut hir, pair_call.1, &ordered_rows);
            assert_eq!(
                calls_with_argument_count(&hir, 2)[0].2,
                ordered_rows,
                "the call must retain the intended actual shared HIR rows"
            );

            let report = run_borrow_checker(&hir, &registry, &path_fork, &string_table)
                .expect("a sibling-root call should borrow without rejecting the source");
            assert_eq!(
                fact_at(&report, pair_call.1, shared_row).optional_transfer,
                OptionalTransferStatus::Borrow,
                "a sibling argument uses the same root"
            );
            let expected = if sibling_call_first {
                OptionalTransferStatus::Transfer
            } else {
                OptionalTransferStatus::Borrow
            };
            assert_eq!(
                fact_at(&report, inspect_call.1, shared_row).optional_transfer,
                expected,
                "only the last use can give its value up"
            );
        }
    }
}

#[test]
fn branches_that_share_a_row_keep_their_own_transfer_outcomes() {
    let source = r#"retain {input String  -> String:
return input
}
inspect {input String :
}
caller {flag Bool :
value ~= "hello"
if flag {
    retained = retain(value)
else:
    inspect(value)
}
sentinel = 0
}"#;

    for reverse_successor_visit in [false, true] {
        let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
        let registry = default_external_package_registry(&mut string_table);
        let mut hir = lower_hir(ast, &mut string_table, &mut path_fork, &registry);
        let retained_call = calls_with_result_presence(&hir, true)
            .into_iter()
            .next()
            .expect("the retained-result branch should contain the alias call");
        let transfer_call = calls_with_result_presence(&hir, false)
            .into_iter()
            .next()
            .expect("the other branch should contain the inspect call");
        assert_ne!(retained_call.0, transfer_call.0);
        let shared_row = *transfer_call.2.first().expect("inspect has one argument");
        replace_call_arguments(&mut hir, retained_call.1, &[shared_row]);
        assert_eq!(
            calls_with_result_presence(&hir, true)[0].2,
            vec![shared_row],
            "the retained call must use the exact HIR value row consumed by inspect"
        );
        if reverse_successor_visit {
            reverse_if_successors_for_blocks(&mut hir, retained_call.0, transfer_call.0);
        }

        let report = run_borrow_checker(&hir, &registry, &path_fork, &string_table)
            .expect("mutually exclusive final call contexts should remain legal");
        for (call, expected) in [
            (retained_call.1, OptionalTransferStatus::Borrow),
            (transfer_call.1, OptionalTransferStatus::Transfer),
        ] {
            assert_eq!(
                fact_at(&report, call, shared_row).optional_transfer,
                expected
            );
        }
    }
}

#[test]
fn a_branch_transfer_does_not_depend_on_the_other_branch() {
    let both_branches_transfer = r#"inspect {input String :
}
caller {flag Bool :
value ~= "hello"
if flag {
    inspect(value)
else:
    inspect(value)
}
sentinel = 0
}"#;
    for reverse_successor_visit in [false, true] {
        let (ast, mut path_fork, mut string_table) = parse_single_file_ast(both_branches_transfer);
        let registry = default_external_package_registry(&mut string_table);
        let mut hir = lower_hir(ast, &mut string_table, &mut path_fork, &registry);
        let calls = calls_with_result_presence(&hir, false);
        assert_eq!(
            calls.len(),
            2,
            "both branches should have an actual call row"
        );
        assert_ne!(calls[0].0, calls[1].0);
        let shared_row = *calls[0].2.first().expect("inspect has one argument");
        replace_call_arguments(&mut hir, calls[1].1, &[shared_row]);
        if reverse_successor_visit {
            reverse_if_successors_for_blocks(&mut hir, calls[0].0, calls[1].0);
        }

        let report = run_borrow_checker(&hir, &registry, &path_fork, &string_table)
            .expect("both transfer branches should remain legal");
        for (_, call, _) in &calls {
            assert_eq!(
                fact_at(&report, *call, shared_row).optional_transfer,
                OptionalTransferStatus::Transfer
            );
        }
    }

    let one_branch_transfer = r#"inspect {input String :
}
caller {flag Bool :
value ~= "hello"
if flag {
    inspect(value)
else:
    unused ~= "unused"
}
sentinel = 0
}"#;
    for reverse_successor_visit in [false, true] {
        let (ast, mut path_fork, mut string_table) = parse_single_file_ast(one_branch_transfer);
        let registry = default_external_package_registry(&mut string_table);
        let mut hir = lower_hir(ast, &mut string_table, &mut path_fork, &registry);
        let transfer_call = calls_with_result_presence(&hir, false)
            .into_iter()
            .next()
            .expect("one branch should contain an actual transfer call");
        if reverse_successor_visit {
            let absent_branch = opposite_if_successor(&hir, transfer_call.0);
            reverse_if_successors_for_blocks(&mut hir, transfer_call.0, absent_branch);
        }

        let shared_row = *transfer_call.2.first().expect("inspect has one argument");
        let report = run_borrow_checker(&hir, &registry, &path_fork, &string_table)
            .expect("an absent value row in the other branch is legal");
        assert_eq!(
            fact_at(&report, transfer_call.1, shared_row).optional_transfer,
            OptionalTransferStatus::Transfer,
            "a CFG context with no row is absent and must not downgrade the observed transfer"
        );
    }
}

#[test]
fn a_definition_that_shares_a_row_keeps_the_other_branch_transfer() {
    let source = r#"inspect {input String :
}
caller {flag Bool :
value ~= "hello"
if flag {
    inspect(value)
else:
    ordinary = value
}
sentinel = 0
}"#;

    for reverse_successor_visit in [false, true] {
        let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
        let registry = default_external_package_registry(&mut string_table);
        let mut hir = lower_hir(ast, &mut string_table, &mut path_fork, &registry);
        let transfer_call = calls_with_result_presence(&hir, false)
            .into_iter()
            .next()
            .expect("the transfer branch should contain one inspect call");
        let ordinary_local = find_local_by_name(&hir, &path_fork, &string_table, "ordinary")
            .expect("the other branch should define an ordinary local");
        let (ordinary_block, ordinary_statement_id, ordinary_row) = hir
            .blocks
            .iter()
            .find_map(|block| {
                block.statements.iter().find_map(|statement| {
                    let HirStatementKind::Write {
                        target: HirWriteTarget::DefineLocal(local),
                        value,
                    } = &statement.kind
                    else {
                        return None;
                    };
                    (*local == ordinary_local).then_some((block.id, statement.id, *value))
                })
            })
            .expect("the fixture should contain the ordinary local definition");
        assert_ne!(transfer_call.0, ordinary_block);
        let shared_row = *transfer_call
            .2
            .first()
            .expect("inspect should have one actual argument row");
        assert_ne!(shared_row, ordinary_row);

        let definition = hir
            .blocks
            .iter_mut()
            .find(|block| block.id == ordinary_block)
            .and_then(|block| {
                block
                    .statements
                    .iter_mut()
                    .find(|statement| statement.id == ordinary_statement_id)
            })
            .expect("the ordinary definition should remain present");
        let HirStatementKind::Write { value, .. } = &mut definition.kind else {
            unreachable!("the selected statement is a definition")
        };
        *value = shared_row;

        if reverse_successor_visit {
            reverse_if_successors_for_blocks(&mut hir, transfer_call.0, ordinary_block);
        }

        let report = run_borrow_checker(&hir, &registry, &path_fork, &string_table)
            .expect("both mutually exclusive final contexts should remain legal");
        for (site, expected) in [
            (transfer_call.1, OptionalTransferStatus::Transfer),
            (ordinary_statement_id, OptionalTransferStatus::NotAttempted),
        ] {
            assert_eq!(
                fact_at(&report, site, shared_row).optional_transfer,
                expected
            );
        }
    }
}

#[test]
fn functions_that_share_a_row_report_only_their_own_roots() {
    let mut fixture = PreparedHirFixture::new("first {a I32 :\n}\nsecond {b I32 :\n}\n");
    let functions: Vec<_> = fixture
        .hir
        .functions
        .iter()
        .filter(|function| function.params.len() == 1)
        .map(|function| (function.entry, function.params[0]))
        .collect();
    assert_eq!(functions.len(), 2);
    let region = fixture.hir.blocks[functions[0].0.0 as usize].region;
    let literal = fixed_scalar_expression(
        FixedScalarValue::signed(FixedScalar::I32, 1).expect("I32 literal in range"),
        builtin_type_ids::fixed_scalar(FixedScalar::I32),
        region,
        &mut fixture.hir.expressions,
    );
    let sites: Vec<_> = functions
        .iter()
        .map(|&(entry, parameter)| {
            let site = insert_leading_comparison(&mut fixture.hir, entry, parameter, literal);
            (site, parameter)
        })
        .collect();

    let report = run_prepared_borrow_checker(&fixture).expect("both comparisons are legal");
    for (site, parameter) in sites {
        assert_eq!(fact_at(&report, site, literal).roots, [parameter]);
    }
}

// WHAT: each written operand that lowering can reserve early is reported at the call itself.
// WHY: parameter writes are published from the call's facts. An operand reported only where it
//      was reserved would make a valid program an internal error.
#[test]
fn reserved_written_operands_have_facts_at_their_call() {
    use crate::compiler_frontend::hir::hir_side_table::{
        CallOperandDispatch, CallOperandStageKind,
    };
    use crate::compiler_frontend::public_call_summary::PublicCallMutationEffect::{
        NoWrite, Writes,
    };

    for (actual, stage_kind, mutations) in [
        (
            "~slot",
            CallOperandStageKind::Whole,
            [NoWrite, Writes, NoWrite],
        ),
        (
            "~pair.left",
            CallOperandStageKind::ProjectedPin,
            [NoWrite, NoWrite, Writes],
        ),
        (
            "7",
            CallOperandStageKind::FreshMutableValue,
            [NoWrite, NoWrite, NoWrite],
        ),
    ] {
        let fixture = PreparedHirFixture::new(&format!(
            r#"Pair = (left I32, right I32)
observe {{target ~I32, amount I32  -> I32:
    ~target = 1
    return target
}}
later {{flag Bool  -> I32, Error!:
    if flag {{
        return! Error("later")
    }}
    return 1
}}
probe {{flag Bool, slot ~I32, pair ~Pair  -> I32:
    result = observe({actual}, later(flag)) catch then 0
    return result
}}
"#
        ));
        let (_, call, arguments) = calls_with_argument_count(&fixture.hir, 2)
            .into_iter()
            .next()
            .expect("probe calls observe");
        let schedule = fixture.hir.side_table.call_operands();
        let stage = schedule
            .at_dispatch(CallOperandDispatch::Statement(call))
            .and_then(|site| schedule.site(site))
            .and_then(|site| site.stages().find(|stage| stage.key.abi_slot == 0))
            .expect("the written operand is reserved before the fallible one");
        assert_eq!(stage.kind, stage_kind, "{actual}");

        let report = run_prepared_borrow_checker(&fixture)
            .unwrap_or_else(|error| panic!("{actual} is a legal operand: {error:?}"));
        assert!(
            report
                .analysis
                .statement_fact(call)
                .is_some_and(|fact| fact.values.get(arguments[0]).is_some()),
            "{actual}"
        );
        let probe = fixture
            .hir
            .functions
            .iter()
            .find(|function| function.params.len() == 3)
            .expect("probe has three parameters");
        let published: Vec<_> = report.analysis.public_call_summaries[&probe.id]
            .parameters
            .iter()
            .map(|parameter| parameter.mutation)
            .collect();
        assert_eq!(published, mutations, "{actual}");
    }
}

/// What one checked statement recorded for a value it uses.
pub(super) fn fact_at(
    report: &BorrowCheckReport,
    site: HirNodeId,
    value: HirValueId,
) -> &ValueBorrowFact {
    report
        .analysis
        .statement_fact(site)
        .and_then(|fact| fact.values.get(value))
        .unwrap_or_else(|| panic!("{site:?} should have a fact for {value:?}"))
}

fn calls_with_result_presence(
    hir: &HirModule,
    has_result: bool,
) -> Vec<(BlockId, HirNodeId, Vec<HirValueId>)> {
    hir.blocks
        .iter()
        .flat_map(|block| {
            block.statements.iter().filter_map(move |statement| {
                let HirStatementKind::Call { args, results, .. } = &statement.kind else {
                    return None;
                };
                (!results.is_empty() == has_result).then(|| {
                    (
                        block.id,
                        statement.id,
                        hir.expressions.values(*args).to_vec(),
                    )
                })
            })
        })
        .collect()
}

fn calls_with_argument_count(
    hir: &HirModule,
    argument_count: usize,
) -> Vec<(BlockId, HirNodeId, Vec<HirValueId>)> {
    hir.blocks
        .iter()
        .flat_map(|block| {
            block.statements.iter().filter_map(move |statement| {
                let HirStatementKind::Call { args, .. } = &statement.kind else {
                    return None;
                };
                (args.len() == argument_count).then(|| {
                    (
                        block.id,
                        statement.id,
                        hir.expressions.values(*args).to_vec(),
                    )
                })
            })
        })
        .collect()
}

fn replace_call_arguments(hir: &mut HirModule, statement_id: HirNodeId, rows: &[HirValueId]) {
    let args = hir
        .expressions
        .append_values(rows, None)
        .expect("the replacement call argument range should fit the HIR store");
    let call = hir
        .blocks
        .iter_mut()
        .flat_map(|block| &mut block.statements)
        .find(|statement| statement.id == statement_id)
        .expect("the selected call statement should remain in HIR");
    let HirStatementKind::Call {
        args: call_args, ..
    } = &mut call.kind
    else {
        unreachable!("the selected statement is a call");
    };
    *call_args = args;
}

fn reverse_if_successors_for_blocks(hir: &mut HirModule, first: BlockId, second: BlockId) {
    let branch = hir
        .blocks
        .iter_mut()
        .find(|block| {
            matches!(
                &block.terminator,
                HirTerminator::If {
                    then_block,
                    else_block,
                    ..
                } if [*then_block, *else_block].contains(&first)
                    && [*then_block, *else_block].contains(&second)
            )
        })
        .expect("the fixture should have an if whose successors are the selected call blocks");
    let HirTerminator::If {
        then_block,
        else_block,
        ..
    } = &mut branch.terminator
    else {
        unreachable!("the selected block terminates with an if");
    };
    std::mem::swap(then_block, else_block);
}

fn opposite_if_successor(hir: &HirModule, selected: BlockId) -> BlockId {
    hir.blocks
        .iter()
        .find_map(|block| match &block.terminator {
            HirTerminator::If {
                then_block,
                else_block,
                ..
            } if *then_block == selected => Some(*else_block),
            HirTerminator::If {
                then_block,
                else_block,
                ..
            } if *else_block == selected => Some(*then_block),
            _ => None,
        })
        .expect("the transfer call should be on one side of the fixture if")
}

#[test]
fn transparent_fallible_success_projection_preserves_retained_alias_root() {
    // WHAT: a fallible success projection passed to an alias-retaining call is one direct
    //      place access, and the returned alias must retain that place's root.
    // WHY: optional transfer first records argument roots before deciding whether the call
    //      borrows or receives optional transfer responsibility; treating the unwrap as an aggregate
    //      creates a self-conflict and
    //      can lose the root needed by the retained-result state.
    let source = r#"User = (
score I32,
)

identity {value User  -> User:
return value
}

load_user {available Bool  -> User, Error!:
if available {
return User(1)
}
return! Error("missing user")
}

compute {available Bool  -> User, Error!:
return identity(load_user(available)!)
}
"#;
    let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
    let entry_path = path_fork
        .try_intern_portable_path("@entry.moth", &mut string_table)
        .expect("test entry path fits");
    let external_package_registry = default_external_package_registry(&mut string_table);
    let hir = lower_hir(
        ast,
        &mut string_table,
        &mut path_fork,
        &external_package_registry,
    );
    let report = run_borrow_checker(&hir, &external_package_registry, &path_fork, &string_table)
        .expect("transparent fallible success projection should not self-conflict");
    let identity_name = path_fork
        .try_intern_child(entry_path, string_table.intern("identity"))
        .expect("test path fits");

    let identity_id = hir
        .functions
        .iter()
        .find(|function| {
            hir.side_table
                .function_name_path(function.id)
                .is_some_and(|path| path == identity_name)
        })
        .expect("should locate the alias-retaining function")
        .id;
    let (compute_block, call_statement_id, argument_root, result_local) = hir
        .blocks
        .iter()
        .find_map(|block| {
            block.statements.iter().find_map(|statement| {
                let HirStatementKind::Call {
                    target: CallTarget::Local(target),
                    args,
                    results,
                } = &statement.kind
                else {
                    return None;
                };
                let [HirLocalDestination::Define(result)] = results.as_slice() else {
                    return None;
                };
                if *target != identity_id {
                    return None;
                }
                let argument_ids = hir.expressions.values(*args);
                let [argument_id] = argument_ids else {
                    return None;
                };
                let argument = hir.expressions.expression(*argument_id);
                let HirExpressionKind::Load(place) = &argument.kind else {
                    return None;
                };
                if !hir.expressions.projections(place.projections).is_empty() {
                    return None;
                }
                Some((block.id, statement.id, place.root, *result))
            })
        })
        .expect("should locate the identity call with a native success result");

    let fact = report
        .analysis
        .statement_fact(call_statement_id)
        .expect("identity call should have a statement fact");
    assert!(
        fact.shared_roots.contains(&argument_root),
        "alias-retaining optional transfer should record the direct root as shared, got {:?}",
        fact.shared_roots
    );
    assert!(
        !fact.mutable_roots.contains(&argument_root),
        "alias-retaining optional transfer must not move the direct root, got {:?}",
        fact.mutable_roots
    );

    let exit_state = report
        .analysis
        .block_exit_states
        .get(&compute_block)
        .expect("compute block should have an exit snapshot");
    let result_snapshot = exit_state
        .locals
        .iter()
        .find(|snapshot| snapshot.local == result_local)
        .expect("exit snapshot should include the retained identity result");
    assert!(
        result_snapshot.mode.contains(LocalMode::SLOT),
        "identity result should retain slot-backed value provenance, got {:?}",
        result_snapshot.mode
    );
    assert!(
        !result_snapshot.mode.contains(LocalMode::ALIAS),
        "identity result should not be a write-through alias binding, got {:?}",
        result_snapshot.mode
    );
    assert!(
        result_snapshot.alias_roots.contains(&argument_root),
        "identity result should retain the projected root, got {:?}",
        result_snapshot.alias_roots
    );
}

#[test]
fn a_retained_native_slot_borrows_the_argument_without_aliasing_the_fresh_slot() {
    let mut expression_builder = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let types = TypeEnvironment::new();
    let mut path_fork = crate::compiler_frontend::symbols::path_interner::PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let mut external_package_registry = default_external_package_registry(&mut string_table);
    let external_id = Arc::make_mut(&mut external_package_registry)
        .register_function(ExternalFunctionDef {
            name: "unknown_external".to_owned(),
            parameters: vec![ExternalParameter {
                language_type: ExternalSignatureType::Abi(ExternalAbiType::Utf8Str),
                access_kind:
                    crate::compiler_frontend::external_packages::ExternalAccessKind::Shared,
            }],
            return_contract: external_returns(
                vec![
                    ExternalReturnSlot::alias_args(ExternalAbiType::Utf8Str, vec![0]),
                    ExternalReturnSlot::fresh(ExternalAbiType::Utf8Str),
                ],
                Some(ExternalSignatureType::Abi(ExternalAbiType::Utf8Str)),
            ),
            const_eval: None,
            numeric_contract: ExternalNumericContract::Unknown,
            suspension: ExternalSuspension::Unknown,
            lowerings: ExternalFunctionLowerings::default(),
        })
        .expect("unknown external fixture registration should succeed");

    let unknown_name = symbol("unknown", &mut path_fork, &mut string_table);
    let input_name = symbol("input", &mut path_fork, &mut string_table);
    let argument_name = symbol("argument", &mut path_fork, &mut string_table);
    let result_name = symbol("result", &mut path_fork, &mut string_table);
    let result_tail_name = symbol("result_tail", &mut path_fork, &mut string_table);
    let caller_name = symbol("caller", &mut path_fork, &mut string_table);
    let sentinel_name = symbol("sentinel", &mut path_fork, &mut string_table);
    let external_call = {
        let arguments = HandledFallibleHostFunctionCallInput {
            id: external_id,
            args: vec![CallArgument::positional(
                {
                    let value = immutable_reference_expr(
                        &mut expression_builder,
                        input_name,
                        builtin_type_ids::STRING,
                        test_source_location(2),
                    );
                    expression_builder.own(value)
                },
                CallAccessMode::Shared,
                test_source_location(2),
            )],
            result_type_ids: vec![builtin_type_ids::STRING, builtin_type_ids::STRING],
            requires_external_float_validation: false,
            error_type_id: builtin_type_ids::STRING,
            handling: FallibleExpressionHandling::Propagate,
            span: None,
        };
        expression_builder.handled_fallible_host_function_call_with_typed_arguments(arguments)
    }
    .expect("valid handled host call fixture")
    .id();
    let unknown = function_node(
        unknown_name,
        FunctionSignature {
            parameters: vec![param_with_type_id(
                input_name,
                builtin_type_ids::STRING,
                false,
                test_source_location(1),
            )],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [builtin_type_ids::STRING, builtin_type_ids::STRING],
                Some(builtin_type_ids::STRING),
            )),
        },
        vec![node(
            NodeKind::Return(vec![external_call]),
            test_source_location(2),
        )],
        None,
    );
    let caller = function_node(
        caller_name,
        FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [builtin_type_ids::STRING, builtin_type_ids::STRING],
                Some(builtin_type_ids::STRING),
            )),
        },
        vec![
            node(
                NodeKind::VariableDeclaration(make_test_variable(
                    argument_name,
                    expression_builder
                        .string_slice(
                            &mut const_values,
                            string_table.intern("hello"),
                            test_source_location(5),
                            ValueMode::MutableOwned,
                        )
                        .expect("valid expression fixture")
                        .id(),
                    &expression_builder,
                )),
                test_source_location(5),
            ),
            node(
                NodeKind::MultiBind {
                    targets: vec![
                        multi_bind_target(
                            result_name,
                            builtin_type_ids::STRING,
                            ValueMode::ImmutableOwned,
                            MultiBindTargetKind::Declaration,
                            test_source_location(6),
                        ),
                        multi_bind_target(
                            result_tail_name,
                            builtin_type_ids::STRING,
                            ValueMode::ImmutableOwned,
                            MultiBindTargetKind::Declaration,
                            test_source_location(6),
                        ),
                    ],
                    value: {
                        let arguments = vec![CallArgument::positional(
                            {
                                let value = immutable_reference_expr(
                                    &mut expression_builder,
                                    argument_name,
                                    builtin_type_ids::STRING,
                                    test_source_location(6),
                                );
                                expression_builder.own(value)
                            },
                            CallAccessMode::Shared,
                            test_source_location(6),
                        )];
                        expression_builder.handled_fallible_function_call_with_typed_arguments(
                            unknown_name,
                            arguments,
                            vec![builtin_type_ids::STRING, builtin_type_ids::STRING],
                            builtin_type_ids::STRING,
                            FallibleExpressionHandling::Propagate,
                            test_source_location(6),
                        )
                    }
                    .expect("valid call fixture")
                    .id(),
                },
                test_source_location(6),
            ),
            node(
                NodeKind::VariableDeclaration(make_test_variable(
                    sentinel_name,
                    i32_expression(
                        &mut expression_builder,
                        &mut const_values,
                        0,
                        test_source_location(7),
                        ValueMode::ImmutableOwned,
                    ),
                    &expression_builder,
                )),
                test_source_location(7),
            ),
            node(
                NodeKind::Return(vec![
                    expression_builder
                        .string_slice(
                            &mut const_values,
                            string_table.intern("done"),
                            test_source_location(8),
                            ValueMode::ImmutableOwned,
                        )
                        .expect("valid expression fixture")
                        .id(),
                    expression_builder
                        .string_slice(
                            &mut const_values,
                            string_table.intern("done"),
                            test_source_location(8),
                            ValueMode::ImmutableOwned,
                        )
                        .expect("valid expression fixture")
                        .id(),
                ]),
                test_source_location(8),
            ),
        ],
        None,
    );
    let start = entry_start_node(
        FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        },
        vec![],
    );
    let hir = lower_hir(
        build_ast_with_registered_types(
            vec![unknown, caller, start],
            expression_builder,
            const_values,
            types,
        ),
        &mut string_table,
        &mut path_fork,
        &external_package_registry,
    );
    let report = run_borrow_checker(&hir, &external_package_registry, &path_fork, &string_table)
        .expect("a retained unknown result should borrow a possible aliased argument");

    let unknown_function_id = hir
        .functions
        .iter()
        .find(|function| {
            hir.side_table
                .function_name_path(function.id)
                .is_some_and(|path| path == unknown_name)
        })
        .expect("should locate the unknown-return function")
        .id;
    let FunctionReturnAliasSummary::Known(facts) =
        &report.analysis.public_call_summaries[&unknown_function_id].return_alias
    else {
        panic!("the native forwarder should publish the ordered success slots");
    };
    use crate::compiler_frontend::public_call_summary::typed::{EntryPort, ObjectRef, ValueSource};
    assert!(
        super::borrow_checker_call_summary_tests::result_sources(&facts.success, 0)
            .iter()
            .any(|source| {
                let ValueSource::Allocation(ObjectRef::Entry(port)) = source else { return false };
                matches!(&facts.ports[port.0 as usize], EntryPort::Value { parameter: 0, path } if path.is_empty())
            })
    );

    let argument_local = find_local_by_name(&hir, &path_fork, &string_table, "argument")
        .expect("should locate the possible aliased argument local");
    let result_definition =
        find_local_definition_statement_id_for_name(&hir, &path_fork, &string_table, "result")
            .expect("should locate the retained result definition");
    let caller_function = hir
        .functions
        .iter()
        .find(|function| {
            hir.side_table
                .function_name_path(function.id)
                .is_some_and(|path| path == caller_name)
        })
        .expect("should locate the caller function");
    let caller_block = &hir.blocks[caller_function.entry.0 as usize];
    let HirTerminator::Invoke {
        success_results, ..
    } = &caller_block.terminator
    else {
        panic!("caller must invoke the fallible unknown-return function");
    };
    assert_eq!(
        success_results.len(),
        2,
        "the call has two ordered success slots"
    );
    let entry_state = report
        .analysis
        .statement_entry_states
        .get(&result_definition)
        .expect("result definition should have an entry snapshot");
    let argument_snapshot = entry_state
        .locals
        .iter()
        .find(|snapshot| snapshot.local == argument_local)
        .expect("result definition entry should include the possible aliased argument");
    assert!(
        !argument_snapshot.mode.is_definitely_uninit(),
        "a retained unknown result must not move a possible source root, got mode {:?}",
        argument_snapshot.mode
    );
    for (slot, call_result_local) in success_results.iter().enumerate() {
        let result_snapshot = entry_state
            .locals
            .iter()
            .find(|snapshot| snapshot.local == *call_result_local)
            .expect("result definition entry should include every retained call result");

        assert!(
            result_snapshot.mode.contains(LocalMode::SLOT),
            "retained unknown result should use a caller slot for possible alias roots, got mode {:?}",
            result_snapshot.mode
        );
        assert!(
            !result_snapshot.mode.contains(LocalMode::ALIAS),
            "retained unknown result should not be a write-through alias binding, got mode {:?}",
            result_snapshot.mode
        );
        assert_eq!(
            result_snapshot.alias_roots.contains(&argument_local),
            slot == 0,
            "only the first native slot retains the argument, got {:?}",
            result_snapshot.alias_roots
        );
    }
}

pub(super) fn find_local_by_name(
    hir: &crate::compiler_frontend::hir::module::HirModule,
    path_fork: &crate::compiler_frontend::symbols::path_interner::PathInternerFork,
    string_table: &StringTable,
    name: &str,
) -> Option<LocalId> {
    hir.blocks
        .iter()
        .flat_map(|block| block.locals.iter())
        .find(|local| {
            hir.side_table
                .resolve_local_name(local.id, path_fork, string_table)
                == Some(name)
        })
        .map(|local| local.id)
}

fn is_local_place(hir: &HirModule, place: HirPlace, local: LocalId) -> bool {
    place.root == local && hir.expressions.projections(place.projections).is_empty()
}

fn loaded_local(hir: &HirModule, expression_id: HirValueId) -> Option<LocalId> {
    let HirExpressionKind::Load(place) = &hir.expressions.expression(expression_id).kind else {
        return None;
    };
    hir.expressions
        .projections(place.projections)
        .is_empty()
        .then_some(place.root)
}

fn find_local_definition_statement_id_for_name(
    hir: &crate::compiler_frontend::hir::module::HirModule,
    path_fork: &crate::compiler_frontend::symbols::path_interner::PathInternerFork,
    string_table: &StringTable,
    name: &str,
) -> Option<HirNodeId> {
    for block in &hir.blocks {
        for statement in &block.statements {
            if let HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(local),
                ..
            } = &statement.kind
                && hir
                    .side_table
                    .resolve_local_name(*local, path_fork, string_table)
                    == Some(name)
            {
                return Some(statement.id);
            }
        }
    }
    None
}

/// Finds the semantic result state immediately after a first-class HIR map operation.
fn find_map_op_result_and_following_statement(
    hir: &crate::compiler_frontend::hir::module::HirModule,
    wanted_op: HirMapOp,
) -> Option<(LocalId, HirNodeId)> {
    for block in &hir.blocks {
        if let HirTerminator::Invoke {
            operation: HirFallibleOperation::MapOp { op, .. },
            success,
            success_results,
            ..
        } = &block.terminator
            && *op == wanted_op
            && let [result_local] = success_results.as_slice()
            && let Some(following_statement) = hir.blocks[success.0 as usize].statements.first()
        {
            return Some((*result_local, following_statement.id));
        }
    }
    None
}

fn collect_reachable_blocks(
    hir: &crate::compiler_frontend::hir::module::HirModule,
    entry: BlockId,
) -> Vec<BlockId> {
    let mut visited = FxHashSet::default();
    let mut queue = VecDeque::new();
    let mut blocks = Vec::new();
    queue.push_back(entry);

    while let Some(block_id) = queue.pop_front() {
        if !visited.insert(block_id) {
            continue;
        }

        blocks.push(block_id);
        match &hir.blocks[block_id.0 as usize].terminator {
            HirTerminator::Jump { target, .. } => queue.push_back(*target),
            HirTerminator::If {
                then_block,
                else_block,
                ..
            } => {
                queue.push_back(*then_block);
                queue.push_back(*else_block);
            }
            HirTerminator::Invoke {
                success, failure, ..
            } => {
                queue.push_back(*success);
                queue.push_back(*failure);
            }
            HirTerminator::Match { arms, .. } => {
                for arm in arms {
                    queue.push_back(arm.body);
                }
            }
            HirTerminator::Break { target } | HirTerminator::Continue { target } => {
                queue.push_back(*target);
            }
            HirTerminator::Return(_)
            | HirTerminator::ReturnError(_)
            | HirTerminator::NeverCall { .. }
            | HirTerminator::RuntimeFailure { .. }
            | HirTerminator::Uninitialized
            | HirTerminator::AssertFailure { .. } => {}
        }
    }

    blocks
}

fn collect_statement_values(
    expressions: &HirExpressionStore,
    kind: &HirStatementKind,
    out: &mut FxHashSet<HirValueId>,
) {
    match kind {
        HirStatementKind::Write { target, value } => {
            if let HirWriteTarget::AssignPlace(place) = target {
                for index in expressions.place_index_values(*place) {
                    collect_expression_values(expressions, index, out);
                }
            }
            collect_expression_values(expressions, *value, out);
        }
        HirStatementKind::ReserveCallOperand { .. } => {}
        HirStatementKind::Call { args, .. } => {
            for argument in expressions.values(*args) {
                collect_expression_values(expressions, *argument, out);
            }
        }
        HirStatementKind::MapOp { receiver, args, .. } => {
            collect_expression_values(expressions, *receiver, out);
            for argument in expressions.values(*args) {
                collect_expression_values(expressions, *argument, out);
            }
        }
        HirStatementKind::Expr(expression_id) => {
            collect_expression_values(expressions, *expression_id, out);
        }
        HirStatementKind::NumericOp { operands, .. } => match operands {
            crate::compiler_frontend::hir::numeric::HirNumericOperands::Unary { operand } => {
                collect_expression_values(expressions, *operand, out);
            }
            crate::compiler_frontend::hir::numeric::HirNumericOperands::Binary { left, right } => {
                collect_expression_values(expressions, *left, out);
                collect_expression_values(expressions, *right, out);
            }
        },
        HirStatementKind::FormatFloat { source, .. }
        | HirStatementKind::ValidateFloat { source, .. }
        | HirStatementKind::FastStoreConversion { source, .. } => {
            collect_expression_values(expressions, *source, out);
        }
        HirStatementKind::RangeCandidate {
            current, step, end, ..
        } => {
            collect_expression_values(expressions, *current, out);
            collect_expression_values(expressions, *step, out);
            collect_expression_values(expressions, *end, out);
        }
        HirStatementKind::LoopStepFailure { .. } => {}
        HirStatementKind::PushRuntimeFragment { value, .. } => {
            collect_expression_values(expressions, *value, out);
        }
    }
}

fn collect_terminator_values(
    expressions: &HirExpressionStore,
    terminator: &HirTerminator,
    out: &mut FxHashSet<HirValueId>,
) {
    match terminator {
        HirTerminator::If { condition, .. } => {
            collect_expression_values(expressions, *condition, out);
        }
        HirTerminator::Invoke { operation, .. } => {
            for operand in operation.operands(expressions) {
                collect_expression_values(expressions, operand, out);
            }
        }
        HirTerminator::Match { scrutinee, arms } => {
            collect_expression_values(expressions, *scrutinee, out);
            for arm in arms {
                if let Some(value) = arm.pattern.value() {
                    collect_expression_values(expressions, value, out);
                }
            }
        }
        HirTerminator::Return(values) => {
            for value in expressions.values(*values) {
                collect_expression_values(expressions, *value, out);
            }
        }
        HirTerminator::ReturnError(value) => {
            collect_expression_values(expressions, *value, out);
        }
        HirTerminator::NeverCall { args, .. } => {
            for value in expressions.values(*args) {
                collect_expression_values(expressions, *value, out);
            }
        }
        HirTerminator::AssertFailure { message, .. } => {
            collect_expression_values(expressions, *message, out);
        }
        HirTerminator::RuntimeFailure { .. }
        | HirTerminator::Uninitialized
        | HirTerminator::Jump { .. }
        | HirTerminator::Break { .. }
        | HirTerminator::Continue { .. } => {}
    }
}

fn collect_expression_values(
    expressions: &HirExpressionStore,
    expression_id: HirValueId,
    out: &mut FxHashSet<HirValueId>,
) {
    if !out.insert(expression_id) {
        return;
    }

    for child in expressions.child_values(expression_id) {
        collect_expression_values(expressions, child, out);
    }
}

#[test]
fn catch_failed_argument_releases_earlier_shared_and_mutable_call_borrows() {
    // The first argument retains an alias in a call-result scratch slot. Only the success
    // continuation uses it; the handler must be able to rebind its source.
    for parameter in ["String", "~String"] {
        let access = if parameter == "~String" { "~" } else { "" };
        let source = format!(
            "identity {{input {parameter}  -> String:\nreturn input\n}}\n\
             combine {{text String, count I32  -> String:\nreturn text\n}}\n\
             probe {{trigger I32  -> String:\n\
             data ~= \"before\"\n\
             return combine(identity({access}data), trigger + 2147483647) catch {{\n\
                 ~data = \"handler\"\n\
                 then data\n\
             }}\n}}\n"
        );
        let (ast, mut path_fork, mut string_table) = parse_single_file_ast(&source);
        let registry = default_external_package_registry(&mut string_table);
        let hir = lower_hir(ast, &mut string_table, &mut path_fork, &registry);
        let report = run_borrow_checker(&hir, &registry, &path_fork, &string_table)
            .expect("an abandoned argument alias must not conflict with its handler");
        let data = find_local_by_name(&hir, &path_fork, &string_table, "data")
            .expect("the source binding must exist");
        let handler_write = hir
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .rfind(|statement| {
                matches!(
                    &statement.kind,
                    HirStatementKind::Write {
                        target: HirWriteTarget::AssignPlace(place),
                        ..
                    } if is_local_place(&hir, *place, data)
                )
            })
            .expect("the handler must rebind the source");
        let state = &report.analysis.statement_entry_states[&handler_write.id];
        let snapshot = state
            .locals
            .iter()
            .find(|local| local.local == data)
            .expect("the source must be visible in the handler");
        assert!(snapshot.mode.contains(LocalMode::SLOT));
        assert!(!snapshot.mode.is_definitely_uninit());
        let first_call = hir
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .find(|statement| {
                let HirStatementKind::Call { args, .. } = &statement.kind else {
                    return false;
                };
                let [argument] = hir.expressions.values(*args) else {
                    return false;
                };
                loaded_local(&hir, *argument) == Some(data)
            })
            .expect("the first argument must access the source before the failing argument");
        let fact = report
            .analysis
            .statement_fact(first_call.id)
            .expect("the earlier call must have a borrow fact");
        if parameter == "~String" {
            assert!(fact.mutable_roots.contains(&data));
        } else {
            assert!(fact.shared_roots.contains(&data));
        }
    }
}

#[test]
fn catch_failed_argument_keeps_optional_transfer_consistent_with_handler_use() {
    for (handler_value, expected_transfer) in [
        ("data", OptionalTransferStatus::Borrow),
        ("\"fallback\"", OptionalTransferStatus::Transfer),
    ] {
        let source = format!(
            "produce {{input String  -> String:\nreturn \"fresh\"\n}}\n\
             combine {{text String, count I32  -> String:\nreturn text\n}}\n\
             probe {{data ~String, trigger I32  -> String:\n\
             return combine(produce(data), trigger + 2147483647) catch then {handler_value}\n}}\n"
        );
        let (ast, mut path_fork, mut string_table) = parse_single_file_ast(&source);
        let registry = default_external_package_registry(&mut string_table);
        let hir = lower_hir(ast, &mut string_table, &mut path_fork, &registry);
        let report = run_borrow_checker(&hir, &registry, &path_fork, &string_table)
            .expect("optional transfers must respect the error continuation's future reads");
        let data = find_local_by_name(&hir, &path_fork, &string_table, "data")
            .expect("the source parameter must exist");
        let (call, argument) = hir
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .find_map(|statement| match &statement.kind {
                HirStatementKind::Call { args, .. }
                    if hir
                        .expressions
                        .values(*args)
                        .first()
                        .is_some_and(|argument| {
                            hir.expressions.values(*args).len() == 1
                                && loaded_local(&hir, *argument) == Some(data)
                        }) =>
                {
                    Some((statement.id, hir.expressions.values(*args)[0]))
                }
                _ => None,
            })
            .expect("the earlier produce call must receive the source parameter");
        let fact = fact_at(&report, call, argument);
        assert!(fact.roots.contains(&data));
        assert_eq!(fact.optional_transfer, expected_transfer);
        let branch = hir
            .blocks
            .iter()
            .find(|block| block.locals.iter().any(|local| local.id == data))
            .expect("the protected region must hold the parameter");
        let HirTerminator::Invoke {
            failure: error_block,
            ..
        } = branch.terminator
        else {
            panic!("the later argument must have a real error edge");
        };
        let state = &report.analysis.block_entry_states[&error_block];
        let snapshot = state
            .locals
            .iter()
            .find(|local| local.local == data)
            .expect("the error edge must track the original source");
        assert!(
            snapshot.mode.contains(LocalMode::SLOT),
            "advisory transfer cannot invalidate mandatory source state"
        );
    }
}

#[test]
fn catch_handler_numeric_failure_returns_outward_without_success_local() {
    let source = "identity {input String  -> String:\nreturn input\n}\n\
                  combine {text String, count I32  -> String:\nreturn text\n}\n\
                  probe {input String, trigger I32  -> String, Error!:\n\
                  return combine(identity(input), trigger + 2147483647) catch {\n\
                      handler_local = \"handler\"\n\
                      count = trigger + 2147483647\n\
                      then handler_local\n\
                  }\n}\n";
    let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
    let registry = default_external_package_registry(&mut string_table);
    let hir = lower_hir(ast, &mut string_table, &mut path_fork, &registry);
    let report = run_borrow_checker(&hir, &registry, &path_fork, &string_table)
        .expect("a failing handler must use the enclosing function error lane");
    let handler_local = find_local_by_name(&hir, &path_fork, &string_table, "handler_local")
        .expect("the handler must declare its local");
    let handler_block = hir
        .blocks
        .iter()
        .find(|block| block.locals.iter().any(|local| local.id == handler_local))
        .expect("the handler's block must exist");
    let HirTerminator::Invoke {
        failure: error_block,
        ..
    } = handler_block.terminator
    else {
        panic!("the handler's checked addition must branch");
    };
    let outward = &hir.blocks[error_block.0 as usize];
    assert!(matches!(outward.terminator, HirTerminator::ReturnError(_)));
    assert!(
        outward.statements.is_empty(),
        "a failing handler cannot commit its then value"
    );
    let result_local = hir
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .find_map(|statement| match &statement.kind {
            HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(local),
                value,
            } if *local != handler_local
                && matches!(
                    &hir.expressions.expression(*value).kind,
                    HirExpressionKind::Load(_)
                ) =>
            {
                Some(*local)
            }
            _ => None,
        })
        .expect("the success path must have a result slot");
    let outward_state = &report.analysis.block_entry_states[&outward.id];
    let success_slot = outward_state
        .locals
        .iter()
        .find(|local| local.local == result_local)
        .expect("the result slot must be tracked on the outward edge");
    assert!(success_slot.mode.is_definitely_uninit());
}

#[test]
fn catch_handler_cannot_load_never_initialised_success_call_result() {
    let source = "identity {input String  -> String:\nreturn input\n}\n\
                  combine {text String, count I32  -> String:\nreturn text\n}\n\
                  probe {input String, trigger I32  -> String:\n\
                  return combine(identity(input), trigger + 2147483647) catch then \"fallback\"\n}\n";
    let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
    let registry = default_external_package_registry(&mut string_table);
    let mut hir = lower_hir(ast, &mut string_table, &mut path_fork, &registry);
    let record = hir
        .catch_protected_calls
        .iter()
        .find(|record| {
            hir.blocks
                .iter()
                .flat_map(|block| &block.statements)
                .any(|statement| {
                    statement.id == record.statement
                        && matches!(&statement.kind, HirStatementKind::Call { args, .. }
                    if hir.expressions.values(*args).len() == 2)
                })
        })
        .copied()
        .expect("the complete protected call must record its handler");
    let success_result = hir
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .find_map(|statement| match &statement.kind {
            HirStatementKind::Call { results, .. } if statement.id == record.statement => {
                match results.as_slice() {
                    [HirLocalDestination::Define(local)] => Some(*local),
                    _ => None,
                }
            }
            _ => None,
        })
        .expect("the protected call must have a success local");
    let success_type = hir
        .blocks
        .iter()
        .flat_map(|block| &block.locals)
        .find(|local| local.id == success_result)
        .expect("the result local must be declared")
        .ty;
    let handler_block_index = record.handler.block.0 as usize;
    let handler_region = hir.blocks[handler_block_index].region;
    let injected_value = crate::compiler_frontend::tests::hir_fixture_support::expression(
        HirExpressionKind::Load(HirPlace::local(success_result)),
        success_type,
        handler_region,
        ValueKind::Place,
        &mut hir.expressions,
    );
    let handler = &mut hir.blocks[handler_block_index];
    // Source scoping prevents naming this scratch slot. Inject its read, as the scope suite
    // does for dead locals, to protect the borrow consumer's mandatory initialisation rule.
    handler.statements.insert(
        0,
        HirStatement {
            id: HirNodeId(90_000),
            kind: HirStatementKind::Expr(injected_value),
            span: None,
        },
    );
    let error = run_borrow_checker(&hir, &registry, &path_fork, &string_table)
        .expect_err("the handler must not read the skipped outer call's result");
    assert_borrow_error_view::<UseOfUninitializedLocalView>(error);
}

#[test]
fn unequal_depth_diamond_merges_both_roots_in_one_merge_visit() {
    use crate::compiler_frontend::tests::hir_fixture_support::{
        bool_expression, expression, statement,
    };

    let source = "left ~[String -> I32] = [\"Priya\" -> 10]\n\
                  right ~[String -> I32] = [\"Rob\" -> 20]\n\
                  view = left\n";
    let (ast, mut path_fork, mut string_table) = parse_single_file_ast(source);
    let external_package_registry = default_external_package_registry(&mut string_table);
    let mut hir = lower_hir(
        ast,
        &mut string_table,
        &mut path_fork,
        &external_package_registry,
    );
    let left = find_local_by_name(&hir, &path_fork, &string_table, "left")
        .expect("fixture declares the left root");
    let right = find_local_by_name(&hir, &path_fork, &string_table, "right")
        .expect("fixture declares the right root");
    let view = find_local_by_name(&hir, &path_fork, &string_table, "view")
        .expect("fixture declares the view alias");
    let start = hir.start_function.expect("fixture has a start function");
    let entry_id = hir.functions[start.0 as usize].entry;
    let (region, view_type, left_definition) = {
        let entry = &mut hir.blocks[entry_id.0 as usize];
        let region = entry.region;
        let view_type = entry
            .locals
            .iter()
            .find(|local| local.id == view)
            .expect("view is declared in the entry region")
            .ty;
        let definition_index = entry
            .statements
            .iter()
            .position(|statement| {
                matches!(
                    &statement.kind,
                    HirStatementKind::Write {
                        target: HirWriteTarget::DefineLocal(local),
                        ..
                    } if *local == view
                )
            })
            .expect("fixture binds the view alias");
        (region, view_type, entry.statements.remove(definition_index))
    };
    let mut right_definition = left_definition.clone();
    right_definition.id = HirNodeId(90_000);
    let right_value = expression(
        HirExpressionKind::Load(HirPlace::local(right)),
        view_type,
        region,
        ValueKind::Place,
        &mut hir.expressions,
    );
    let HirStatementKind::Write {
        target: HirWriteTarget::DefineLocal(target),
        value,
    } = &mut right_definition.kind
    else {
        unreachable!("the selected statement is a definition");
    };
    assert_eq!(*target, view);
    *value = right_value;

    // Add an extra hop on the right so a FIFO worklist visits the merge before that arm arrives.
    let base = hir.blocks.len() as u32;
    let left_arm = BlockId(base);
    let right_arm = BlockId(base + 1);
    let right_relay = BlockId(base + 2);
    let merge = BlockId(base + 3);
    let exit_terminator = hir.blocks[entry_id.0 as usize].terminator.clone();
    let condition = bool_expression(true, builtin_type_ids::BOOL, region, &mut hir.expressions);
    hir.blocks[entry_id.0 as usize].terminator = HirTerminator::If {
        condition,
        then_block: left_arm,
        else_block: right_arm,
    };
    let jump_to_merge = HirTerminator::Jump {
        target: merge,
        args: vec![],
    };
    let read_view = expression(
        HirExpressionKind::Load(HirPlace::local(view)),
        view_type,
        region,
        ValueKind::Place,
        &mut hir.expressions,
    );
    hir.blocks.extend([
        HirBlock {
            id: left_arm,
            region,
            locals: vec![],
            statements: vec![left_definition],
            terminator: jump_to_merge.clone(),
        },
        HirBlock {
            id: right_arm,
            region,
            locals: vec![],
            statements: vec![right_definition],
            terminator: HirTerminator::Jump {
                target: right_relay,
                args: vec![],
            },
        },
        HirBlock {
            id: right_relay,
            region,
            locals: vec![],
            statements: vec![],
            terminator: jump_to_merge,
        },
        HirBlock {
            id: merge,
            region,
            locals: vec![],
            statements: vec![statement(90_004, HirStatementKind::Expr(read_view), 4)],
            terminator: exit_terminator,
        },
    ]);

    let report = run_borrow_checker(&hir, &external_package_registry, &path_fork, &string_table)
        .expect("reading a view of either root is legal");

    let merge_view = report.analysis.block_entry_states[&merge]
        .locals
        .iter()
        .find(|snapshot| snapshot.local == view)
        .expect("merge entry snapshot should include the view");
    assert!(merge_view.alias_roots.contains(&left));
    assert!(merge_view.alias_roots.contains(&right));

    // The merge runs once even though the two arms need different numbers of visits.
    let summary = &report.analysis.function_summaries[&start];
    assert_eq!(summary.reachable_blocks, 5);
    assert_eq!(summary.worklist_iterations, 5);
}

#[test]
fn cold_and_stabilized_facts_match_with_an_abandoning_exit() {
    use crate::compiler_frontend::analysis::borrow_checker::{
        check_borrows, seed_call_summaries, stabilize_call_metadata,
    };
    use crate::compiler_frontend::hir::hir_side_table::{CallOperandEdge, CallOperandSuccessor};

    let fixture = PreparedHirFixture::new(
        r#"
observe {target ~I32, number I32  -> I32:
    return target + number
}
later {number I32  -> I32, Error!:
    if number is 0 {
        return! Error("later")
    }
    return number
}
probe {slot ~I32, number I32  -> I32:
    result = observe(~slot, later(number)) catch then 0
    return result
}
"#,
    );
    let module = &fixture.hir;
    let schedule = module.side_table.call_operands();
    let (error_adapter, site) = module
        .blocks
        .iter()
        .filter_map(|block| match &block.terminator {
            HirTerminator::Invoke { failure, .. } => Some(*failure),
            _ => None,
        })
        .find_map(|error_adapter| {
            // The Invoke feeds an edge-local error slot. The adapter leaves the outer call
            // scope when it forwards that slot to the catch handler.
            let exits = schedule.exits(CallOperandEdge {
                source: error_adapter,
                successor: CallOperandSuccessor::Jump,
            });
            exits.first().map(|&site| (error_adapter, site))
        })
        .expect("the nested invoke's error adapter abandons the outer operands");
    let reservation = schedule
        .site(site)
        .unwrap()
        .stages()
        .next()
        .expect("the abandoning edge closes a staged operand")
        .statement;

    let cold = run_prepared_borrow_checker(&fixture).expect("cold validation");
    assert!(cold.analysis.statement_facts.contains_key(&reservation));
    assert!(cold.analysis.terminator_facts.contains_key(&error_adapter));

    let projection = fixture.type_projection();
    let mut stabilized = seed_call_summaries(module, &fixture.paths, &fixture.strings)
        .expect("declaration contracts");
    stabilize_call_metadata(
        module,
        &module.type_environment,
        &fixture.packages,
        &fixture.paths,
        &fixture.strings,
        &projection,
        &mut stabilized,
        None,
    )
    .expect("call metadata stabilizes");
    let refreshed = check_borrows(
        module,
        &module.type_environment,
        &fixture.packages,
        &fixture.paths,
        &fixture.strings,
        (stabilized.analysis.public_call_summaries, &projection),
    )
    .expect("validation against stabilized contracts");
    assert_eq!(
        cold.analysis.statement_facts,
        refreshed.analysis.statement_facts
    );
    assert_eq!(
        cold.analysis.terminator_facts,
        refreshed.analysis.terminator_facts
    );
}

#[test]
fn recovering_handler_preserves_an_enclosing_call_reservation() {
    use crate::compiler_frontend::analysis::borrow_checker::{
        check_borrows, seed_call_summaries, stabilize_call_metadata,
    };
    use crate::compiler_frontend::hir::hir_side_table::{
        CallOperandCallee, CallOperandDispatch, CallOperandEdge, CallOperandStage,
        CallOperandStageKind, CallOperandSuccessor,
    };
    use crate::compiler_frontend::hir::statements::CallOperandKey;
    use crate::compiler_frontend::hir::validate_hir_module;

    for (writes, abandons) in [(true, false), (false, false), (true, true)] {
        // Lower a legal standalone catch for the typed error adapter, result join and handler
        // regions. Move the outer operand start ahead of it to model recovery inside an operand.
        let mut fixture = PreparedHirFixture::new(
            r#"
observe {target ~I32, number I32  -> I32:
    return target + number
}
later {number I32  -> I32, Error!:
    if number is 0 {
        return! Error("later")
    }
    return number
}
probe {slot ~I32, number I32  -> I32:
    value = later(number) catch {
        ~slot = 3
        then 0
    }
    return observe(~slot, value)
}
"#,
        );
        let module = &mut fixture.hir;
        let function = |name| {
            module
                .functions
                .iter()
                .find(|function| {
                    module.side_table.resolve_function_name(
                        function.id,
                        &fixture.paths,
                        &fixture.strings,
                    ) == Some(name)
                })
                .expect("fixture function")
        };
        let observe = CallTarget::Local(function("observe").id);
        let later = CallTarget::Local(function("later").id);
        let probe = function("probe");
        let (owner, slot) = (probe.id, probe.params[0]);
        let (producer, failure, success) = module
            .blocks
            .iter()
            .find_map(|block| match &block.terminator {
                HirTerminator::Invoke {
                    operation: HirFallibleOperation::Call { target, .. },
                    failure,
                    success,
                    ..
                } if *target == later => Some((block.id, *failure, *success)),
                _ => None,
            })
            .expect("fallible later operand");
        let (dispatch, operand) = module
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .find_map(|statement| match &statement.kind {
                HirStatementKind::Call { target, args, .. } if *target == observe => {
                    Some((statement.id, module.expressions.values(*args)[0]))
                }
                _ => None,
            })
            .expect("outer dispatch");
        let (handler, write, return_value, write_span) = collect_reachable_blocks(module, failure)
            .into_iter()
            .find_map(|block| {
                module.blocks[block.0 as usize]
                    .statements
                    .iter()
                    .find_map(|statement| match &statement.kind {
                        HirStatementKind::Write {
                            target: HirWriteTarget::AssignPlace(place),
                            value,
                        } if place.root == slot => {
                            Some((block, statement.id, *value, statement.span))
                        }
                        _ => None,
                    })
            })
            .expect("failure path reaches the handler write");
        let reaches_dispatch = |entry| {
            collect_reachable_blocks(module, entry)
                .into_iter()
                .any(|block| {
                    module.blocks[block.0 as usize]
                        .statements
                        .iter()
                        .any(|stmt| stmt.id == dispatch)
                })
        };
        assert!(reaches_dispatch(handler) && reaches_dispatch(success));

        let reserve = HirNodeId(u32::MAX - 1);
        let operand_span = module
            .expressions
            .expression(operand)
            .span
            .or_else(|| module.side_table.value_ast_span(operand));
        let schedule = module.side_table.call_operands_mut();
        let site = schedule
            .insert_site(owner, CallOperandCallee::Callable(observe), 2, None)
            .expect("outer operand site");
        let key = CallOperandKey { site, abi_slot: 0 };
        schedule
            .insert_stage(CallOperandStage {
                key,
                statement: reserve,
                kind: CallOperandStageKind::Whole,
                presentation: operand,
            })
            .expect("whole reservation");
        schedule
            .set_dispatch(site, CallOperandDispatch::Statement(dispatch))
            .expect("dispatch");
        if abandons {
            schedule
                .set_exits(
                    CallOperandEdge {
                        source: producer,
                        successor: CallOperandSuccessor::InvokeFailure,
                    },
                    &[site],
                )
                .expect("abandon on failure before the write");
        }
        let reservation = HirStatement {
            id: reserve,
            span: operand_span,
            kind: HirStatementKind::ReserveCallOperand { key, operand },
        };
        module.side_table.map_statement(operand_span, &reservation);
        module.blocks[producer.0 as usize]
            .statements
            .push(reservation);
        if !writes {
            module.blocks[handler.0 as usize]
                .statements
                .retain(|statement| statement.id != write);
        }
        if abandons {
            // The abandoning arm returns without joining the path that owns the dispatch.
            let returned = module
                .expressions
                .append_values(&[return_value], write_span)
                .expect("handler result");
            module.blocks[handler.0 as usize].terminator = HirTerminator::Return(returned);
        }
        validate_hir_module(module, &module.type_environment, &fixture.packages)
            .expect("synthetic inner recovery HIR validates");

        let cold = run_prepared_borrow_checker(&fixture);
        let module = &fixture.hir;
        let projection = fixture.type_projection();
        let mut stabilized =
            seed_call_summaries(module, &fixture.paths, &fixture.strings).expect("seed contracts");
        stabilize_call_metadata(
            module,
            &module.type_environment,
            &fixture.packages,
            &fixture.paths,
            &fixture.strings,
            &projection,
            &mut stabilized,
            None,
        )
        .expect("stabilize allocation summaries without diagnosing access");
        let refreshed = check_borrows(
            module,
            &module.type_environment,
            &fixture.packages,
            &fixture.paths,
            &fixture.strings,
            (stabilized.analysis.public_call_summaries, &projection),
        );
        for result in [cold, refreshed] {
            if writes && !abandons {
                let error = result.expect_err("a recovering handler still has the outer hold");
                let draft = error
                    .into_draft_or_infrastructure()
                    .expect("a borrow diagnostic");
                let bag = compact_bag_for_test(DiagnosticBag::from(draft), None);
                let diagnostic = bag.first().expect("the handler write conflicts");
                let view = diagnostic
                    .family_view::<InvalidMutableAccessView>()
                    .expect("invalid mutable access");
                assert_eq!(
                    view.reason,
                    InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess
                );
                assert!(view.read_only_access.is_none());
                assert!(view.related_place.is_some(), "the held slot is named");
                assert!(
                    matches!(diagnostic.primary_site(), SiteRef::Local(span) if Some(span) == write_span)
                );
                assert!(
                    diagnostic.durable_labels().any(|label| {
                        matches!(label.site, SiteRef::Local(span) if Some(span) == operand_span)
                    }),
                    "the original reservation is labelled"
                );
            } else {
                let report = result.expect("a non-writing recovery or a true abandonment is legal");
                assert!(report.analysis.statement_facts.contains_key(&reserve));
                assert!(report.analysis.statement_facts.contains_key(&dispatch));
                assert!(report.analysis.terminator_facts.contains_key(&handler));
                assert_eq!(report.analysis.statement_facts.contains_key(&write), writes);
            }
        }
    }
}

fn assert_alias_read_conflict(source: &str, operation: &str) {
    let draft = check_place_access_source(source)
        .expect_err("an admitted alias entry must reject the later read")
        .into_draft_or_infrastructure()
        .expect("typed borrow diagnostic");
    let bag = compact_bag_for_test(DiagnosticBag::from(draft), None);
    let diagnostic = bag.first().expect("borrow diagnostic");
    let view = diagnostic
        .family_view::<SharedMutableConflictView>()
        .expect("shared mutable conflict");
    assert_eq!(
        view.existing_access,
        crate::compiler_frontend::compiler_messages::BorrowAccessKind::Mutable
    );
    assert_eq!(
        view.requested_access,
        crate::compiler_frontend::compiler_messages::BorrowAccessKind::Shared
    );
    let start = source.find(operation).expect("authored operation");
    assert!(
        matches!(
            diagnostic.primary_site(),
            SiteRef::Local(span) if span.local().inline_range()
                .is_some_and(|range| range.start() as usize == start)
        ),
        "expected rejection at {operation}, got {:?}",
        diagnostic.primary_site()
    );
}

#[test]
fn root_and_projected_alias_entries_reject_the_read_after_retarget() {
    for source in [
        include_str!(
            "../../../../../tests/cases/borrow_root_alias_entry_retarget_rejected/input/@entry.moth"
        ),
        include_str!(
            "../../../../../tests/cases/borrow_projected_alias_entry_retarget_rejected/input/@entry.moth"
        ),
    ] {
        assert_alias_read_conflict(source, "dest.length()");
    }
}

#[test]
fn forwarded_alias_entry_rejects_the_caller_read() {
    assert_alias_read_conflict(
        "set {dest ~[I32], source ~[I32] :\n    \
         ~dest = source\n}\n\
         f {dest ~[I32] :\n    \
         root ~= [1]\n    \
         source ~= root\n    \
         set(~dest, ~source)\n    \
         first = dest.length()\n    \
         second = source.length()\n}\n\
         f([0])\n",
        "dest.length()",
    );
}

#[test]
fn field_update_accepts_slot_and_alias_entries() {
    let source = include_str!(
        "../../../../../tests/cases/borrow_field_update_alias_entry_accepted/input/@entry.moth"
    );
    check_place_access_source(&format!("{source}\nf(Leaf(0))\n"))
        .expect("a field update does not depend on the outer entry role");
}
