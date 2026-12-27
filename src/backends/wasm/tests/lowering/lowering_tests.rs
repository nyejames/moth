use crate::backends::structural_string::StructuralStringUrlMap;
use crate::backends::wasm::backend::lower_hir_to_wasm_lir;
use crate::backends::wasm::hir_to_lir::context::lower_type_to_abi;
use crate::backends::wasm::lir::function::WasmLirFunctionOrigin;
use crate::backends::wasm::lir::instructions::{
    WasmCalleeRef, WasmIntegerRangeCandidate, WasmLirStmt, WasmLirTerminator,
    WasmRangeCandidateKind, WasmScalarComparisonOp, WasmScalarComparisonType,
};
use crate::backends::wasm::lir::linkage::{WasmExportKind, WasmFunctionLinkage, WasmImportKind};
use crate::backends::wasm::lir::types::{
    WasmAbiType, WasmLirFunctionId, WasmLirLocalId, WasmLocalRole,
};
use crate::backends::wasm::request::{
    WasmBackendRequest, WasmExportPolicy, WasmFunctionEmissionPolicy,
};
use crate::backends::wasm::tests::lowering::test_support::{
    bool_expression, borrow_facts_with_drop_site, build_module, build_type_environment,
    default_borrow_facts, default_numeric_proofs, expression, fixed_scalar_expression,
    fixed_scalar_type, i32_expression, load_local, local, statement, string_expression,
};
use crate::compiler_frontend::analysis::borrow_checker::BorrowDropSiteKind;
use crate::compiler_frontend::ast::const_values::store::ConstStringPiece;
use crate::compiler_frontend::builtins::casts::targets::BuiltinCastPolicyId;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::compiler_bug::CompilerBugReport;
use crate::compiler_frontend::compiler_messages::compiler_errors::InfrastructureFailureKind;
use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::blocks::HirBlock;
use crate::compiler_frontend::hir::expression_store::{
    HirExpressionStore, HirValueRange, HirVariantFieldRange,
};
use crate::compiler_frontend::hir::expressions::{
    HirExpressionKind, HirVariantCarrier, HirVariantField, ValueKind,
};
use crate::compiler_frontend::hir::functions::{
    HirFunction, HirFunctionOrigin, HirFunctionReturnContract,
};
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};
use moth_lexical::numeric::precision::BinaryFloatPrecision;

use crate::compiler_frontend::hir::ids::{BlockId, FunctionId, LocalId, RegionId};
use crate::compiler_frontend::hir::numeric::NumericFailureMode;
use crate::compiler_frontend::hir::operators::HirBinOp;
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{
    HirLocalDestination, HirStatementKind, HirWriteTarget,
};
use crate::compiler_frontend::hir::terminators::{
    HirAssertionMessageEvaluation, HirJumpArgument, HirTerminator,
};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use rustc_hash::FxHashMap;
use std::sync::Arc;

fn assertion_failure_module(
    path_fork: &mut PathInternerFork,
    string_table: &mut StringTable,
    type_environment: &mut crate::compiler_frontend::datatypes::environment::TypeEnvironment,
    message_evaluation: HirAssertionMessageEvaluation,
) -> crate::compiler_frontend::hir::module::HirModule {
    let string_type = type_environment.builtins().string;
    let option_string = type_environment.intern_option(string_type);
    let path = path_fork
        .try_intern_portable_path("assertion_failure", string_table)
        .expect("test path fits");
    let region = RegionId(0);
    let mut expressions = HirExpressionStore::default();
    let (message, locals, statements) = match message_evaluation {
        HirAssertionMessageEvaluation::Default => {
            let message = expression(
                HirExpressionKind::VariantConstruct {
                    carrier: HirVariantCarrier::Option,
                    variant_index: 0,
                    fields: HirVariantFieldRange::empty(),
                },
                option_string,
                region,
                ValueKind::Const,
                &mut expressions,
            );
            (message, vec![], vec![])
        }
        HirAssertionMessageEvaluation::Folded => {
            let folded_message =
                string_expression("folded message", string_type, region, &mut expressions);
            let fields = expressions
                .append_variant_fields(
                    &[HirVariantField {
                        name: None,
                        value: folded_message,
                    }],
                    None,
                )
                .expect("assertion message field should fit");
            let message = expression(
                HirExpressionKind::VariantConstruct {
                    carrier: HirVariantCarrier::Option,
                    variant_index: 1,
                    fields,
                },
                option_string,
                region,
                ValueKind::RValue,
                &mut expressions,
            );
            (message, vec![], vec![])
        }
        HirAssertionMessageEvaluation::Runtime => {
            let runtime_message = load_local(&mut expressions, LocalId(0), string_type, region);
            let assigned_message =
                string_expression("runtime message", string_type, region, &mut expressions);
            let fields = expressions
                .append_variant_fields(
                    &[HirVariantField {
                        name: None,
                        value: runtime_message,
                    }],
                    None,
                )
                .expect("assertion message field should fit");
            let message = expression(
                HirExpressionKind::VariantConstruct {
                    carrier: HirVariantCarrier::Option,
                    variant_index: 1,
                    fields,
                },
                option_string,
                region,
                ValueKind::RValue,
                &mut expressions,
            );
            let statements = vec![statement(
                3,
                HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(LocalId(0)),
                    value: assigned_message,
                },
                1,
            )];
            (message, vec![local(0, string_type, region)], statements)
        }
    };
    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![],
            None,
        )),
    };
    let block = HirBlock {
        id: BlockId(0),
        region,
        locals,
        statements,
        terminator: HirTerminator::AssertFailure {
            message,
            message_evaluation,
        },
    };

    build_module(
        path_fork,
        string_table,
        expressions,
        vec![(function, path, HirFunctionOrigin::EntryStart)],
        vec![block],
        FunctionId(0),
    )
}

#[test]
fn wasm_assertion_lowering_calls_host_before_trap_and_rejects_runtime_messages() {
    for message_evaluation in [
        HirAssertionMessageEvaluation::Default,
        HirAssertionMessageEvaluation::Folded,
    ] {
        let mut string_table = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        let (mut type_environment, _types) = build_type_environment();
        let module = assertion_failure_module(
            &mut path_fork,
            &mut string_table,
            &mut type_environment,
            message_evaluation,
        );
        let result = lower_hir_to_wasm_lir(
            &module,
            &default_borrow_facts(),
            &default_numeric_proofs(),
            &WasmBackendRequest::default(),
            &string_table,
            &type_environment,
            &path_fork.snapshot_table(),
        )
        .expect("static assertion messages should lower to a host call and trap");
        let function = result
            .lir_module
            .functions
            .iter()
            .find(|function| function.id == WasmLirFunctionId(0))
            .expect("assertion function should be present");
        assert!(matches!(
            function.blocks[0].terminator,
            WasmLirTerminator::Trap
        ));
        let [import] = result.lir_module.imports.as_slice() else {
            panic!("assertions should demand exactly one host import");
        };
        assert_eq!(import.module_name, "host");
        assert_eq!(import.item_name, "assertion_failed");
        let WasmImportKind::Function(signature) = &import.kind;
        assert_eq!(signature.params, [WasmAbiType::Handle]);
        assert!(signature.results.is_empty());
        assert!(matches!(
            function.blocks[0].statements.last(),
            Some(WasmLirStmt::Call {
                results,
                callee: WasmCalleeRef::Import(id),
                args,
            }) if *id == import.id && args.len() == 1 && results.is_empty()
        ));
    }

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (mut type_environment, _types) = build_type_environment();
    let module = assertion_failure_module(
        &mut path_fork,
        &mut string_table,
        &mut type_environment,
        HirAssertionMessageEvaluation::Runtime,
    );
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        lower_hir_to_wasm_lir(
            &module,
            &default_borrow_facts(),
            &default_numeric_proofs(),
            &WasmBackendRequest::default(),
            &string_table,
            &type_environment,
            &path_fork.snapshot_table(),
        )
        .expect("runtime assertion messages must raise a compiler bug");
    }))
    .expect_err("runtime assertion messages must be rejected before Wasm lowering");
    let report = payload
        .downcast::<CompilerBugReport>()
        .unwrap_or_else(|_| panic!("runtime assertion messages must carry a CompilerBugReport"));
    assert_eq!(report.stage, CompilerStage::BackendLowering);
    assert!(
        report
            .message
            .contains("runtime assertion message after target validation"),
        "the lowerer must report the backend invariant violation instead of discarding the message"
    );
}

#[test]
fn wasm_write_definition_and_update_have_the_same_physical_lowering() {
    let lower_write = |target| {
        let is_update = matches!(&target, HirWriteTarget::AssignPlace(_));
        let mut string_table = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        let mut expressions = HirExpressionStore::default();
        let (type_environment, _) = build_type_environment();
        let int_type = fixed_scalar_type(FixedScalar::I32);
        let function_path = path_fork
            .try_intern_portable_path("write_equivalence", &mut string_table)
            .expect("test path fits");
        let write = statement(
            1,
            HirStatementKind::Write {
                target,
                value: i32_expression(7, RegionId(0), &mut expressions),
            },
            1,
        );
        let block = HirBlock {
            id: BlockId(0),
            region: RegionId(0),
            locals: vec![local(0, int_type, RegionId(0))],
            statements: vec![write],
            terminator: HirTerminator::Return(HirValueRange::empty()),
        };
        let function = HirFunction {
            id: FunctionId(0),
            entry: BlockId(0),
            params: if is_update { vec![LocalId(0)] } else { vec![] },
            return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
                vec![],
                None,
            )),
        };
        let module = build_module(
            &mut path_fork,
            &mut string_table,
            expressions,
            vec![(function, function_path, HirFunctionOrigin::Normal)],
            vec![block],
            FunctionId(0),
        );
        let lowered = lower_hir_to_wasm_lir(
            &module,
            &default_borrow_facts(),
            &default_numeric_proofs(),
            &WasmBackendRequest::default(),
            &string_table,
            &type_environment,
            &path_fork.snapshot_table(),
        )
        .expect("both valid local-write forms should lower");
        lowered
            .lir_module
            .functions
            .iter()
            .find(|function| function.id == WasmLirFunctionId(0))
            .expect("write function should be present")
            .blocks[0]
            .statements
            .clone()
    };

    let definition = lower_write(HirWriteTarget::DefineLocal(LocalId(0)));
    let update = lower_write(HirWriteTarget::AssignPlace(HirPlace::local(LocalId(0))));
    assert_eq!(definition, update);
}

#[test]
fn wasm_parallel_jump_cycle_uses_explicit_destinations() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expressions = HirExpressionStore::default();
    let (type_environment, _) = build_type_environment();
    let int_type = fixed_scalar_type(FixedScalar::I32);
    let function_path = path_fork
        .try_intern_portable_path("parallel_jump_cycle", &mut string_table)
        .expect("test path fits");
    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![],
            None,
        )),
    };
    let source_block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![
            local(0, int_type, RegionId(0)),
            local(1, int_type, RegionId(0)),
        ],
        statements: vec![
            statement(
                1,
                HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(LocalId(0)),
                    value: i32_expression(10, RegionId(0), &mut expressions),
                },
                1,
            ),
            statement(
                2,
                HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(LocalId(1)),
                    value: i32_expression(20, RegionId(0), &mut expressions),
                },
                2,
            ),
        ],
        terminator: HirTerminator::Jump {
            target: BlockId(0),
            args: vec![
                HirJumpArgument {
                    source: LocalId(0),
                    destination: LocalId(1),
                },
                HirJumpArgument {
                    source: LocalId(1),
                    destination: LocalId(0),
                },
            ],
        },
    };
    let module = build_module(
        &mut path_fork,
        &mut string_table,
        expressions,
        vec![(function, function_path, HirFunctionOrigin::Normal)],
        vec![source_block],
        FunctionId(0),
    );

    let lowered = lower_hir_to_wasm_lir(
        &module,
        &default_borrow_facts(),
        &default_numeric_proofs(),
        &WasmBackendRequest::default(),
        &string_table,
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("parallel explicit jump destinations should lower");
    let function = lowered
        .lir_module
        .functions
        .iter()
        .find(|function| function.id == WasmLirFunctionId(0))
        .expect("jump function should be present");
    let local_zero = function
        .locals
        .iter()
        .find(|local| local.name.as_deref() == Some("local_0"))
        .expect("local zero should be lowered")
        .id;
    let local_one = function
        .locals
        .iter()
        .find(|local| local.name.as_deref() == Some("local_1"))
        .expect("local one should be lowered")
        .id;
    let [
        WasmLirStmt::Copy {
            dst: snapshot,
            src: snapshot_source,
        },
        WasmLirStmt::Copy {
            dst: first_destination,
            src: first_source,
        },
        WasmLirStmt::Copy {
            dst: second_destination,
            src: second_source,
        },
    ] = function.blocks[0].statements[function.blocks[0].statements.len() - 3..]
    else {
        panic!("a parallel two-local cycle needs one snapshot and two copies");
    };

    assert_eq!(snapshot_source, local_one);
    assert_eq!(first_destination, local_one);
    assert_eq!(first_source, local_zero);
    assert_eq!(second_destination, local_zero);
    assert_eq!(second_source, snapshot);
}

#[test]
fn native_multiple_call_results_preserve_types_and_destinations_through_lowering() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expressions = HirExpressionStore::default();
    let (type_environment, _) = build_type_environment();
    let region = RegionId(0);
    let scalars = [
        FixedScalar::I32,
        FixedScalar::F32,
        FixedScalar::I64,
        FixedScalar::F64,
    ];
    let types = scalars.map(fixed_scalar_type);
    let expected_abi = [
        WasmAbiType::I32,
        WasmAbiType::F32,
        WasmAbiType::I64,
        WasmAbiType::F64,
    ];
    let callee_path = path_fork
        .try_intern_portable_path("mixed_results", &mut string_table)
        .expect("test path fits");
    let caller_path = path_fork
        .try_intern_portable_path("main", &mut string_table)
        .expect("test path fits");
    let values = [
        FixedScalarValue::signed(FixedScalar::I32, 7).expect("test integer fits"),
        FixedScalarValue::binary_float(FixedScalar::F32, 1.25).expect("test float fits"),
        FixedScalarValue::signed(FixedScalar::I64, 9_007_199_254_740_993)
            .expect("test integer fits"),
        FixedScalarValue::binary_float(FixedScalar::F64, -9.5).expect("test float fits"),
    ]
    .map(|value| fixed_scalar_expression(value, region, &mut expressions));
    let callee_block = HirBlock {
        id: BlockId(0),
        region,
        locals: vec![],
        statements: vec![],
        terminator: HirTerminator::Return(
            expressions
                .append_values(&values, None)
                .expect("test values fit"),
        ),
    };
    // Deliberately permuted source locals make slot order independent of local allocation order.
    let destinations = [LocalId(2), LocalId(0), LocalId(3), LocalId(1)];
    let returned_values = destinations
        .iter()
        .zip(types)
        .map(|(destination, ty)| load_local(&mut expressions, *destination, ty, region))
        .collect::<Vec<_>>();
    let caller_block = HirBlock {
        id: BlockId(1),
        region,
        locals: vec![
            local(0, types[1], region),
            local(1, types[3], region),
            local(2, types[0], region),
            local(3, types[2], region),
        ],
        statements: vec![statement(
            0,
            HirStatementKind::Call {
                target: CallTarget::Local(FunctionId(0)),
                args: HirValueRange::empty(),
                results: destinations.map(HirLocalDestination::Define).to_vec(),
            },
            0,
        )],
        terminator: HirTerminator::Return(
            expressions
                .append_values(&returned_values, None)
                .expect("test return values fit"),
        ),
    };
    let functions = vec![
        (
            HirFunction {
                id: FunctionId(0),
                entry: BlockId(0),
                params: vec![],
                return_contract: HirFunctionReturnContract::Returns(
                    CallableReturnShape::from_slots(types.to_vec(), None),
                ),
            },
            callee_path,
            HirFunctionOrigin::Normal,
        ),
        (
            HirFunction {
                id: FunctionId(1),
                entry: BlockId(1),
                params: vec![],
                return_contract: HirFunctionReturnContract::Returns(
                    CallableReturnShape::from_slots(types.to_vec(), None),
                ),
            },
            caller_path,
            HirFunctionOrigin::EntryStart,
        ),
    ];
    let module = build_module(
        &mut path_fork,
        &mut string_table,
        expressions,
        functions,
        vec![callee_block, caller_block],
        FunctionId(1),
    );
    let request = WasmBackendRequest::default();
    assert!(!request.target_features.enable_multi_value);
    let lowered = lower_hir_to_wasm_lir(
        &module,
        &default_borrow_facts(),
        &default_numeric_proofs(),
        &request,
        &string_table,
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("native mixed scalar results should lower with default target features");
    let callee = &lowered.lir_module.functions[0];
    let caller = &lowered.lir_module.functions[1];
    assert_eq!(callee.signature.params, []);
    assert_eq!(callee.signature.results, expected_abi);
    assert_eq!(caller.signature, callee.signature);
    let native_calls = caller
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .filter(|statement| {
            matches!(
                statement,
                WasmLirStmt::Call {
                    callee: WasmCalleeRef::Function(WasmLirFunctionId(0)),
                    ..
                }
            )
        })
        .count();
    assert_eq!(
        native_calls, 1,
        "capturing four slots must invoke the producer once"
    );
    let block = &caller.blocks[0];
    let WasmLirStmt::Call {
        results,
        callee,
        args,
    } = &block.statements[0]
    else {
        panic!("caller should lower to a native call");
    };
    assert_eq!(*callee, WasmCalleeRef::Function(WasmLirFunctionId(0)));
    assert!(args.is_empty());
    let expected_destinations = destinations.map(|destination| {
        let name = format!("local_{}", destination.0);
        caller
            .locals
            .iter()
            .find(|local| {
                local.role == WasmLocalRole::UserLocal && local.name.as_deref() == Some(&name)
            })
            .expect("each source destination should have a user local")
            .id
    });
    assert_eq!(results, &expected_destinations);
    for (destination, expected_type) in results.iter().zip(expected_abi) {
        let local = caller
            .locals
            .iter()
            .find(|local| local.id == *destination)
            .expect("call destination should exist");
        assert_eq!(local.ty, expected_type);
    }
    let WasmLirTerminator::Return { values } = &block.terminator else {
        panic!("caller should return the captured slots");
    };
    assert_eq!(values, results);
}

#[test]
fn lowers_calls_and_cfg_with_resolvable_branch_targets() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expressions = HirExpressionStore::default();
    let (type_environment, types) = build_type_environment();
    let int_type = fixed_scalar_type(FixedScalar::I32);

    let callee_path = path_fork
        .try_intern_portable_path("callee", &mut string_table)
        .expect("test path fits");
    let main_path = path_fork
        .try_intern_portable_path("main", &mut string_table)
        .expect("test path fits");

    let callee_block = HirBlock {
        id: BlockId(10),
        region: RegionId(0),
        locals: vec![],
        statements: vec![],
        terminator: HirTerminator::Return({
            let value = i32_expression(7, RegionId(0), &mut expressions);
            expressions
                .append_values(&[value], None)
                .expect("fixture return values should fit")
        }),
    };

    let main_entry = HirBlock {
        id: BlockId(30),
        region: RegionId(0),
        locals: vec![
            local(0, types.boolean, RegionId(0)),
            local(1, int_type, RegionId(0)),
        ],
        statements: vec![
            statement(
                1,
                HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(LocalId(0)),
                    value: bool_expression(true, types.boolean, RegionId(0), &mut expressions),
                },
                1,
            ),
            statement(
                2,
                HirStatementKind::Call {
                    target: CallTarget::Local(FunctionId(0)),
                    args: HirValueRange::empty(),
                    results: vec![HirLocalDestination::Define(LocalId(1))],
                },
                2,
            ),
        ],
        terminator: HirTerminator::If {
            condition: load_local(&mut expressions, LocalId(0), types.boolean, RegionId(0)),
            then_block: BlockId(40),
            else_block: BlockId(50),
        },
    };

    let then_block = HirBlock {
        id: BlockId(40),
        region: RegionId(0),
        locals: vec![],
        statements: vec![],
        terminator: HirTerminator::Return({
            let value = load_local(&mut expressions, LocalId(1), int_type, RegionId(0));
            expressions
                .append_values(&[value], None)
                .expect("fixture return values should fit")
        }),
    };

    let else_block = HirBlock {
        id: BlockId(50),
        region: RegionId(0),
        locals: vec![],
        statements: vec![],
        terminator: HirTerminator::Return({
            let value = i32_expression(0, RegionId(0), &mut expressions);
            expressions
                .append_values(&[value], None)
                .expect("fixture return values should fit")
        }),
    };

    let callee = HirFunction {
        id: FunctionId(0),
        entry: BlockId(10),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![int_type],
            None,
        )),
    };
    let main = HirFunction {
        id: FunctionId(1),
        entry: BlockId(30),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![int_type],
            None,
        )),
    };

    let module = build_module(
        &mut path_fork,
        &mut string_table,
        expressions,
        vec![
            (callee, callee_path, HirFunctionOrigin::Normal),
            (main, main_path, HirFunctionOrigin::EntryStart),
        ],
        vec![callee_block, main_entry, then_block, else_block],
        FunctionId(1),
    );

    let result = lower_hir_to_wasm_lir(
        &module,
        &default_borrow_facts(),
        &default_numeric_proofs(),
        &WasmBackendRequest::default(),
        &string_table,
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("Wasm lowering should succeed");

    let main_lir = result
        .lir_module
        .functions
        .iter()
        .find(|function| function.id == WasmLirFunctionId(1))
        .expect("lowered main function should be present");
    assert_eq!(main_lir.blocks.len(), 3);

    // WHAT: the lowering renumbers reachable blocks into a complete, unique LIR block set.
    // WHY: emission re-indexes blocks by sorted id, so the exact sequential LIR block ids are not
    // a stable contract. Assert a complete unique mapping with resolvable branch targets instead
    // of pinning the incidental sequential renumbering.
    let mut block_ids: Vec<u32> = main_lir.blocks.iter().map(|block| block.id.0).collect();
    block_ids.sort_unstable();
    block_ids.dedup();
    assert_eq!(block_ids.len(), 3, "lowered blocks should have unique ids");

    let entry_block = main_lir
        .blocks
        .iter()
        .find(|block| {
            block.statements.iter().any(|statement| {
                matches!(
                    statement,
                    WasmLirStmt::Call {
                        callee: WasmCalleeRef::Function(WasmLirFunctionId(0)),
                        ..
                    }
                )
            })
        })
        .expect("entry block should contain the lowered callee invocation");

    // The branch targets are LIR block ids produced by the internal renumbering; assert they
    // resolve to real lowered blocks rather than pinning the incidental sequential values.
    let WasmLirTerminator::Branch {
        then_block,
        else_block,
        ..
    } = &entry_block.terminator
    else {
        panic!("entry block terminator should lower to a Branch");
    };
    assert_ne!(then_block, else_block, "branch targets should be distinct");
    assert!(
        main_lir.blocks.iter().any(|block| block.id == *then_block),
        "then target should resolve to a lowered block"
    );
    assert!(
        main_lir.blocks.iter().any(|block| block.id == *else_block),
        "else target should resolve to a lowered block"
    );
}

#[test]
fn lowers_runtime_template_with_literal_and_handle_chunks_in_order() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expressions = HirExpressionStore::default();
    let (type_environment, types) = build_type_environment();
    let runtime_path = path_fork
        .try_intern_portable_path("__moth_frag_0", &mut string_table)
        .expect("test path fits");

    let prefix = string_expression("a", types.string, RegionId(0), &mut expressions);
    let handle = load_local(&mut expressions, LocalId(0), types.string, RegionId(0));
    let partial_concat = expression(
        HirExpressionKind::BinOp {
            left: prefix,
            op: HirBinOp::StringAppend,
            right: handle,
        },
        types.string,
        RegionId(0),
        ValueKind::RValue,
        &mut expressions,
    );
    let suffix = string_expression("b", types.string, RegionId(0), &mut expressions);
    let concat = expression(
        HirExpressionKind::BinOp {
            left: partial_concat,
            op: HirBinOp::StringAppend,
            right: suffix,
        },
        types.string,
        RegionId(0),
        ValueKind::RValue,
        &mut expressions,
    );

    let runtime_block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![local(0, types.string, RegionId(0))],
        statements: vec![],
        terminator: HirTerminator::Return({
            let value = concat;
            expressions
                .append_values(&[value], None)
                .expect("fixture return values should fit")
        }),
    };

    let runtime_function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![LocalId(0)],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![types.string],
            None,
        )),
    };

    let module = build_module(
        &mut path_fork,
        &mut string_table,
        expressions,
        vec![(runtime_function, runtime_path, HirFunctionOrigin::Normal)],
        vec![runtime_block],
        FunctionId(0),
    );

    let result = lower_hir_to_wasm_lir(
        &module,
        &default_borrow_facts(),
        &default_numeric_proofs(),
        &WasmBackendRequest::default(),
        &string_table,
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("Wasm lowering should succeed");

    let runtime_lir = result
        .lir_module
        .functions
        .iter()
        .find(|function| function.id == WasmLirFunctionId(0))
        .expect("lowered runtime function should be present");
    let statements = &runtime_lir.blocks[0].statements;

    assert!(matches!(statements[0], WasmLirStmt::StringNewBuffer { .. }));
    assert!(matches!(
        statements[1],
        WasmLirStmt::StringPushLiteral { .. }
    ));
    assert!(matches!(
        statements[2],
        WasmLirStmt::StringPushHandle { .. }
    ));
    assert!(matches!(
        statements[3],
        WasmLirStmt::StringPushLiteral { .. }
    ));
    assert!(matches!(statements[4], WasmLirStmt::StringFinish { .. }));
}

#[test]
fn lowers_runtime_template_with_cfg_before_final_return() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expressions = HirExpressionStore::default();
    let (type_environment, types) = build_type_environment();
    let int_type = fixed_scalar_type(FixedScalar::I32);
    let runtime_path = path_fork
        .try_intern_portable_path("__moth_frag_cfg", &mut string_table)
        .expect("test path fits");
    let initial_value = i32_expression(0, RegionId(0), &mut expressions);
    let loop_value = load_local(&mut expressions, LocalId(0), int_type, RegionId(0));
    let limit_value = i32_expression(2, RegionId(0), &mut expressions);
    let condition = expression(
        HirExpressionKind::BinOp {
            left: loop_value,
            op: HirBinOp::Lt,
            right: limit_value,
        },
        types.boolean,
        RegionId(0),
        ValueKind::RValue,
        &mut expressions,
    );
    let increment_value = load_local(&mut expressions, LocalId(0), int_type, RegionId(0));
    let return_value = string_expression(
        "runtime loop done",
        types.string,
        RegionId(0),
        &mut expressions,
    );

    let entry_block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![local(0, int_type, RegionId(0))],
        statements: vec![statement(
            300,
            HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(LocalId(0)),
                value: initial_value,
            },
            300,
        )],
        terminator: HirTerminator::Jump {
            target: BlockId(1),
            args: vec![],
        },
    };

    let header_block = HirBlock {
        id: BlockId(1),
        region: RegionId(0),
        locals: vec![],
        statements: vec![],
        terminator: HirTerminator::If {
            condition,
            then_block: BlockId(2),
            else_block: BlockId(3),
        },
    };

    let body_block = HirBlock {
        id: BlockId(2),
        region: RegionId(0),
        locals: vec![],
        statements: vec![statement(
            305,
            HirStatementKind::Write {
                target: HirWriteTarget::AssignPlace(HirPlace::local(LocalId(0))),
                value: increment_value,
            },
            305,
        )],
        terminator: HirTerminator::Jump {
            target: BlockId(1),
            args: vec![],
        },
    };

    let exit_block = HirBlock {
        id: BlockId(3),
        region: RegionId(0),
        locals: vec![],
        statements: vec![],
        terminator: HirTerminator::Return({
            let value = return_value;
            expressions
                .append_values(&[value], None)
                .expect("fixture return values should fit")
        }),
    };

    let runtime_function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![types.string],
            None,
        )),
    };

    let module = build_module(
        &mut path_fork,
        &mut string_table,
        expressions,
        vec![(runtime_function, runtime_path, HirFunctionOrigin::Normal)],
        vec![entry_block, header_block, body_block, exit_block],
        FunctionId(0),
    );

    let result = lower_hir_to_wasm_lir(
        &module,
        &default_borrow_facts(),
        &default_numeric_proofs(),
        &WasmBackendRequest::default(),
        &string_table,
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("runtime template CFG should lower successfully");

    let runtime_lir = result
        .lir_module
        .functions
        .iter()
        .find(|function| function.id == WasmLirFunctionId(0))
        .expect("runtime CFG function should be present");

    assert_eq!(runtime_lir.blocks.len(), 4);
    assert!(matches!(
        runtime_lir.blocks[0].terminator,
        WasmLirTerminator::Jump(_)
    ));
    assert!(matches!(
        runtime_lir.blocks[1].terminator,
        WasmLirTerminator::Branch { .. }
    ));
    assert!(matches!(
        &runtime_lir.blocks[3].terminator,
        WasmLirTerminator::Return { values } if values.len() == 1
    ));
}

#[test]
fn lowers_internal_string_append_as_buffer_concat() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expressions = HirExpressionStore::default();
    let (type_environment, types) = build_type_environment();
    let function_path = path_fork
        .try_intern_portable_path("render_title", &mut string_table)
        .expect("test path fits");

    let prefix = string_expression("Title: ", types.string, RegionId(0), &mut expressions);
    let handle = load_local(&mut expressions, LocalId(0), types.string, RegionId(0));
    let concat = expression(
        HirExpressionKind::BinOp {
            left: prefix,
            op: HirBinOp::StringAppend,
            right: handle,
        },
        types.string,
        RegionId(0),
        ValueKind::RValue,
        &mut expressions,
    );

    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![local(0, types.string, RegionId(0))],
        statements: vec![],
        terminator: HirTerminator::Return({
            let value = concat;
            expressions
                .append_values(&[value], None)
                .expect("fixture return values should fit")
        }),
    };
    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![LocalId(0)],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![types.string],
            None,
        )),
    };
    let module = build_module(
        &mut path_fork,
        &mut string_table,
        expressions,
        vec![(function, function_path, HirFunctionOrigin::Normal)],
        vec![block],
        FunctionId(0),
    );

    let result = lower_hir_to_wasm_lir(
        &module,
        &default_borrow_facts(),
        &default_numeric_proofs(),
        &WasmBackendRequest::default(),
        &string_table,
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("internal StringAppend should lower to buffer operations");

    let lowered = result
        .lir_module
        .functions
        .iter()
        .find(|function| function.id == WasmLirFunctionId(0))
        .expect("lowered function should be present");
    let statements = &lowered.blocks[0].statements;

    assert!(matches!(statements[0], WasmLirStmt::StringNewBuffer { .. }));
    assert!(matches!(
        statements[1],
        WasmLirStmt::StringPushLiteral { .. }
    ));
    assert!(matches!(
        statements[2],
        WasmLirStmt::StringPushHandle { .. }
    ));
    assert!(matches!(statements[3], WasmLirStmt::StringFinish { .. }));
}

#[test]
fn lowers_internal_string_append_with_i64_chunk_via_string_from_i64() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expressions = HirExpressionStore::default();
    let (type_environment, types) = build_type_environment();
    let int64_type = fixed_scalar_type(FixedScalar::I64);
    let function_path = path_fork
        .try_intern_portable_path("render_runtime_int", &mut string_table)
        .expect("test path fits");

    let prefix = string_expression("", types.string, RegionId(0), &mut expressions);
    let handle = load_local(&mut expressions, LocalId(0), int64_type, RegionId(0));
    let concat = expression(
        HirExpressionKind::BinOp {
            left: prefix,
            op: HirBinOp::StringAppend,
            right: handle,
        },
        types.string,
        RegionId(0),
        ValueKind::RValue,
        &mut expressions,
    );
    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![local(0, int64_type, RegionId(0))],
        statements: vec![],
        terminator: HirTerminator::Return({
            let value = concat;
            expressions
                .append_values(&[value], None)
                .expect("fixture return values should fit")
        }),
    };
    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![LocalId(0)],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![types.string],
            None,
        )),
    };
    let module = build_module(
        &mut path_fork,
        &mut string_table,
        expressions,
        vec![(function, function_path, HirFunctionOrigin::Normal)],
        vec![block],
        FunctionId(0),
    );

    let result = lower_hir_to_wasm_lir(
        &module,
        &default_borrow_facts(),
        &default_numeric_proofs(),
        &WasmBackendRequest::default(),
        &string_table,
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("internal StringAppend should bridge i64 chunks");
    let lowered = result
        .lir_module
        .functions
        .iter()
        .find(|function| function.id == WasmLirFunctionId(0))
        .expect("lowered function should be present");

    assert!(
        lowered.blocks[0]
            .statements
            .iter()
            .any(|statement| matches!(statement, WasmLirStmt::StringFromI64 { .. })),
        "lowered statements should include i64-to-string bridge"
    );
}

#[test]
fn lowers_string_equality_by_content_comparison_operations() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expressions = HirExpressionStore::default();
    let (type_environment, types) = build_type_environment();
    let function_path = path_fork
        .try_intern_portable_path("compare_strings", &mut string_table)
        .expect("test path fits");

    let equal_left = load_local(&mut expressions, LocalId(0), types.string, RegionId(0));
    let equal_right = load_local(&mut expressions, LocalId(1), types.string, RegionId(0));
    let equal = expression(
        HirExpressionKind::BinOp {
            left: equal_left,
            op: HirBinOp::Eq,
            right: equal_right,
        },
        types.boolean,
        RegionId(0),
        ValueKind::RValue,
        &mut expressions,
    );
    let not_equal_left = load_local(&mut expressions, LocalId(0), types.string, RegionId(0));
    let not_equal_right = load_local(&mut expressions, LocalId(1), types.string, RegionId(0));
    let not_equal = expression(
        HirExpressionKind::BinOp {
            left: not_equal_left,
            op: HirBinOp::Ne,
            right: not_equal_right,
        },
        types.boolean,
        RegionId(0),
        ValueKind::RValue,
        &mut expressions,
    );
    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![
            local(0, types.string, RegionId(0)),
            local(1, types.string, RegionId(0)),
            local(2, types.boolean, RegionId(0)),
            local(3, types.boolean, RegionId(0)),
        ],
        statements: vec![
            statement(
                1326,
                HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(LocalId(2)),
                    value: equal,
                },
                1326,
            ),
            statement(
                1327,
                HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(LocalId(3)),
                    value: not_equal,
                },
                1327,
            ),
        ],
        terminator: HirTerminator::Return({
            let value = load_local(&mut expressions, LocalId(3), types.boolean, RegionId(0));
            expressions
                .append_values(&[value], None)
                .expect("fixture return values should fit")
        }),
    };
    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![LocalId(0), LocalId(1)],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![types.boolean],
            None,
        )),
    };
    let module = build_module(
        &mut path_fork,
        &mut string_table,
        expressions,
        vec![(function, function_path, HirFunctionOrigin::Normal)],
        vec![block],
        FunctionId(0),
    );

    let result = lower_hir_to_wasm_lir(
        &module,
        &default_borrow_facts(),
        &default_numeric_proofs(),
        &WasmBackendRequest::default(),
        &string_table,
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("String equality should lower through content comparison operations");
    let lowered = result
        .lir_module
        .functions
        .iter()
        .find(|function| function.id == WasmLirFunctionId(0))
        .expect("lowered function should be present");
    let statements = &lowered.blocks[0].statements;

    assert!(
        statements
            .iter()
            .any(|statement| matches!(statement, WasmLirStmt::StringEq { .. })),
        "String equality should not compare handle addresses"
    );
    assert!(
        statements
            .iter()
            .any(|statement| matches!(statement, WasmLirStmt::StringNe { .. })),
        "String inequality should negate content equality"
    );
    assert!(
        !statements.iter().any(|statement| matches!(
            statement,
            WasmLirStmt::IntEq { .. } | WasmLirStmt::IntNe { .. }
        )),
        "String equality must not use integer handle comparison"
    );
}

#[test]
fn lowers_ordered_comparison_and_control_flow() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expressions = HirExpressionStore::default();
    let (type_environment, types) = build_type_environment();
    let int_type = fixed_scalar_type(FixedScalar::I32);
    let function_path = path_fork
        .try_intern_portable_path("loop_like_fn", &mut string_table)
        .expect("test path fits");

    let comparison_left = load_local(&mut expressions, LocalId(0), int_type, RegionId(0));
    let comparison_right = i32_expression(5, RegionId(0), &mut expressions);
    let condition = expression(
        HirExpressionKind::BinOp {
            left: comparison_left,
            op: HirBinOp::Le,
            right: comparison_right,
        },
        types.boolean,
        RegionId(0),
        ValueKind::RValue,
        &mut expressions,
    );

    let entry_block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![local(0, int_type, RegionId(0))],
        statements: vec![statement(
            1,
            HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(LocalId(0)),
                value: i32_expression(0, RegionId(0), &mut expressions),
            },
            1,
        )],
        terminator: HirTerminator::If {
            condition,
            then_block: BlockId(1),
            else_block: BlockId(2),
        },
    };
    let then_block = HirBlock {
        id: BlockId(1),
        region: RegionId(0),
        locals: vec![],
        statements: vec![],
        terminator: HirTerminator::Return({
            let value = load_local(&mut expressions, LocalId(0), int_type, RegionId(0));
            expressions
                .append_values(&[value], None)
                .expect("fixture return values should fit")
        }),
    };
    let else_block = HirBlock {
        id: BlockId(2),
        region: RegionId(0),
        locals: vec![],
        statements: vec![],
        terminator: HirTerminator::Return({
            let value = i32_expression(0, RegionId(0), &mut expressions);
            expressions
                .append_values(&[value], None)
                .expect("fixture return values should fit")
        }),
    };
    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![int_type],
            None,
        )),
    };
    let module = build_module(
        &mut path_fork,
        &mut string_table,
        expressions,
        vec![(function, function_path, HirFunctionOrigin::Normal)],
        vec![entry_block, then_block, else_block],
        FunctionId(0),
    );

    let result = lower_hir_to_wasm_lir(
        &module,
        &default_borrow_facts(),
        &default_numeric_proofs(),
        &WasmBackendRequest::default(),
        &string_table,
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("ordered comparison and control flow should lower");

    let lowered = result
        .lir_module
        .functions
        .iter()
        .find(|function| function.id == WasmLirFunctionId(0))
        .expect("lowered function should be present");

    assert!(
        lowered.blocks[0]
            .statements
            .iter()
            .any(|statement| matches!(
                statement,
                WasmLirStmt::ScalarCompare {
                    op: WasmScalarComparisonOp::Le,
                    lhs_type: WasmScalarComparisonType::SignedInteger(32),
                    rhs_type: WasmScalarComparisonType::SignedInteger(32),
                    ..
                }
            )),
        "entry block should include exact signed scalar comparison lowering"
    );
    assert!(
        matches!(
            lowered.blocks[0].terminator,
            WasmLirTerminator::Branch { .. }
        ),
        "entry block should preserve the conditional control flow"
    );
}

#[test]
fn integer_range_candidate_lowers_independent_carriers_and_widened_scratch() {
    for (counter_scalar, counter_carrier, counter_signed, step_scalar, step_carrier) in [
        (
            FixedScalar::I8,
            WasmAbiType::I32,
            true,
            FixedScalar::I64,
            WasmAbiType::I64,
        ),
        (
            FixedScalar::U32,
            WasmAbiType::I32,
            false,
            FixedScalar::I32,
            WasmAbiType::I32,
        ),
        (
            FixedScalar::U64,
            WasmAbiType::I64,
            false,
            FixedScalar::I64,
            WasmAbiType::I64,
        ),
    ] {
        let mut string_table = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        let mut expressions = HirExpressionStore::default();
        let (type_environment, types) = build_type_environment();
        let region = RegionId(0);
        let counter_type = fixed_scalar_type(counter_scalar);
        let step_type = fixed_scalar_type(step_scalar);
        let function_path = path_fork
            .try_intern_portable_path("range_candidate_fn", &mut string_table)
            .expect("test path fits");

        let current = load_local(&mut expressions, LocalId(0), counter_type, region);
        let step = load_local(&mut expressions, LocalId(1), step_type, region);
        let end = load_local(&mut expressions, LocalId(2), counter_type, region);
        let entry_block = HirBlock {
            id: BlockId(0),
            region,
            locals: vec![
                local(0, counter_type, region),
                local(1, step_type, region),
                local(2, counter_type, region),
                local(3, counter_type, region),
                local(4, types.boolean, region),
            ],
            statements: vec![statement(
                1,
                HirStatementKind::RangeCandidate {
                    current,
                    step,
                    end,
                    inclusive: true,
                    domain: NumericScalar::Fixed(counter_scalar),
                    candidate_result: HirLocalDestination::Define(LocalId(3)),
                    in_range_result: HirLocalDestination::Define(LocalId(4)),
                },
                1,
            )],
            terminator: HirTerminator::Return(HirValueRange::empty()),
        };
        let function = HirFunction {
            id: FunctionId(0),
            entry: BlockId(0),
            params: vec![],
            return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        };
        let module = build_module(
            &mut path_fork,
            &mut string_table,
            expressions,
            vec![(function, function_path, HirFunctionOrigin::Normal)],
            vec![entry_block],
            FunctionId(0),
        );

        let result = lower_hir_to_wasm_lir(
            &module,
            &default_borrow_facts(),
            &default_numeric_proofs(),
            &WasmBackendRequest::default(),
            &string_table,
            &type_environment,
            &path_fork.snapshot_table(),
        )
        .expect("an integer range candidate should lower");

        let lowered = result
            .lir_module
            .functions
            .iter()
            .find(|function| function.id == WasmLirFunctionId(0))
            .expect("lowered function should be present");
        let mut candidate_statements =
            lowered.blocks[0].statements.iter().filter_map(|statement| {
                let WasmLirStmt::RangeCandidate {
                    candidate_dst,
                    in_range_dst,
                    inclusive,
                    kind,
                    ..
                } = statement
                else {
                    return None;
                };
                Some((*candidate_dst, *in_range_dst, *inclusive, *kind))
            });
        let (candidate_dst, in_range_dst, inclusive, kind) = candidate_statements
            .next()
            .expect("the integer range candidate should lower to one LIR statement");
        assert!(
            candidate_statements.next().is_none(),
            "{counter_scalar:?} must lower exactly one candidate statement"
        );
        assert!(inclusive, "the inclusive flag must reach LIR unchanged");

        let WasmRangeCandidateKind::Integer(candidate) = kind else {
            panic!("{counter_scalar:?} must lower the integer candidate form");
        };
        let WasmIntegerRangeCandidate {
            counter_carrier: lowered_counter_carrier,
            counter_signed: lowered_counter_signed,
            step_carrier: lowered_step_carrier,
            scratch,
        } = candidate;
        assert_eq!(lowered_counter_carrier, counter_carrier);
        assert_eq!(lowered_counter_signed, counter_signed);
        assert_eq!(lowered_step_carrier, step_carrier);

        let local_type = |local_id| {
            lowered
                .locals
                .iter()
                .find(|local| local.id == local_id)
                .map(|local| local.ty)
                .expect("candidate locals should be allocated")
        };
        assert_eq!(local_type(candidate_dst), counter_carrier);
        assert_eq!(local_type(in_range_dst), WasmAbiType::I32);
        for widened in [
            scratch.current,
            scratch.step,
            scratch.end,
            scratch.distance,
            scratch.magnitude,
            scratch.candidate,
        ] {
            assert_eq!(
                local_type(widened),
                WasmAbiType::I64,
                "{counter_scalar:?} must widen its I64 scratch"
            );
        }
        assert_eq!(local_type(scratch.ascending), WasmAbiType::I32);
    }
}

#[test]
fn deduplicates_static_utf8_segments_after_structural_url_escaping() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expressions = HirExpressionStore::default();
    let (type_environment, types) = build_type_environment();
    let start_path = path_fork
        .try_intern_portable_path("main", &mut string_table)
        .expect("test path fits");
    let separator = string_table.intern("|");
    let target = string_table.intern("/docs::guide");
    let pieces = expressions
        .append_string_pieces(
            &[
                ConstStringPiece::SiteRoot(0),
                ConstStringPiece::Text(separator),
                ConstStringPiece::SiteRoot(1),
                ConstStringPiece::Text(separator),
                ConstStringPiece::GeneratedLink(target, 2),
            ],
            None,
        )
        .expect("fixture string pieces fit");
    let structural = expression(
        HirExpressionKind::StructuralString { pieces },
        types.string,
        RegionId(0),
        ValueKind::RValue,
        &mut expressions,
    );
    let expected = "/web&docs/|/web&amp;docs/|/docs/guide?a=1&amp;amp;b=2";

    let start_block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![
            local(0, types.string, RegionId(0)),
            local(1, types.string, RegionId(0)),
        ],
        statements: vec![
            statement(
                1,
                HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(LocalId(0)),
                    value: string_expression(expected, types.string, RegionId(0), &mut expressions),
                },
                1,
            ),
            statement(
                2,
                HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(LocalId(1)),
                    value: structural,
                },
                2,
            ),
        ],
        terminator: HirTerminator::Return(HirValueRange::empty()),
    };

    let start_function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![],
            None,
        )),
    };

    let module = build_module(
        &mut path_fork,
        &mut string_table,
        expressions,
        vec![(start_function, start_path, HirFunctionOrigin::EntryStart)],
        vec![start_block],
        FunctionId(0),
    );

    let request = WasmBackendRequest {
        structural_string_urls: Some(Arc::new(StructuralStringUrlMap {
            site_root_url: Some("/web&docs/".to_owned()),
            generated_urls: [(target, "/docs/guide?a=1&b=2".to_owned())].into(),
            ..Default::default()
        })),
        ..Default::default()
    };
    let result = lower_hir_to_wasm_lir(
        &module,
        &default_borrow_facts(),
        &default_numeric_proofs(),
        &request,
        &string_table,
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("Wasm lowering should succeed");
    let [segment] = result.lir_module.static_data.as_slice() else {
        panic!("the resolved structural string must share the plain text's segment");
    };
    assert_eq!(segment.bytes.as_slice(), expected.as_bytes());
}

#[test]
fn maps_advisory_drop_sites_to_drop_if_owned_statements() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let expressions = HirExpressionStore::default();
    let (type_environment, types) = build_type_environment();
    let start_path = path_fork
        .try_intern_portable_path("main", &mut string_table)
        .expect("test path fits");

    let start_block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![local(0, types.string, RegionId(0))],
        statements: vec![],
        terminator: HirTerminator::Return(HirValueRange::empty()),
    };
    let start_function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![],
            None,
        )),
    };
    let module = build_module(
        &mut path_fork,
        &mut string_table,
        expressions,
        vec![(start_function, start_path, HirFunctionOrigin::EntryStart)],
        vec![start_block],
        FunctionId(0),
    );

    let borrow_facts =
        borrow_facts_with_drop_site(BlockId(0), BorrowDropSiteKind::Return, vec![LocalId(0)]);

    let result = lower_hir_to_wasm_lir(
        &module,
        &borrow_facts,
        &default_numeric_proofs(),
        &WasmBackendRequest::default(),
        &string_table,
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("Wasm lowering should succeed");
    let lowered_start = result
        .lir_module
        .functions
        .iter()
        .find(|function| function.id == WasmLirFunctionId(0))
        .expect("lowered start function should be present");
    // WHAT: the advisory drop site must lower to a DropIfOwned on the owned string handle.
    // WHY: LIR local ids are an internal renumbering that emission re-indexes, so identify the
    // drop target by its handle ABI type rather than the incidental sequential local id.
    let handle_locals: Vec<WasmLirLocalId> = lowered_start
        .locals
        .iter()
        .filter(|local| local.ty == WasmAbiType::Handle)
        .map(|local| local.id)
        .collect();
    assert_eq!(
        handle_locals.len(),
        1,
        "fixture should declare exactly one owned handle local"
    );
    assert!(lowered_start.blocks[0].statements.iter().any(
        |statement| matches!(statement, WasmLirStmt::DropIfOwned { value } if *value == handle_locals[0])
    ));
}

#[test]
fn synthesizes_export_wrappers_with_stable_names() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expressions = HirExpressionStore::default();
    let (type_environment, _) = build_type_environment();
    let int_type = fixed_scalar_type(FixedScalar::I32);
    let start_path = path_fork
        .try_intern_portable_path("main", &mut string_table)
        .expect("test path fits");

    let start_block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![],
        statements: vec![],
        terminator: HirTerminator::Return({
            let value = i32_expression(123, RegionId(0), &mut expressions);
            expressions
                .append_values(&[value], None)
                .expect("fixture return values should fit")
        }),
    };
    let start_function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![int_type],
            None,
        )),
    };
    let module = build_module(
        &mut path_fork,
        &mut string_table,
        expressions,
        vec![(start_function, start_path, HirFunctionOrigin::EntryStart)],
        vec![start_block],
        FunctionId(0),
    );

    let mut export_names = FxHashMap::default();
    export_names.insert(FunctionId(0), "main".to_owned());

    let request = WasmBackendRequest {
        export_policy: WasmExportPolicy {
            exported_functions: vec![FunctionId(0)],
            export_names,
            helper_exports: Default::default(),
        },
        target_features: Default::default(),
        emit_options: Default::default(),
        external_package_registry: Default::default(),
        structural_string_urls: None,
        function_emission_policy: Default::default(),
    };

    let result = lower_hir_to_wasm_lir(
        &module,
        &default_borrow_facts(),
        &default_numeric_proofs(),
        &request,
        &string_table,
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("Wasm lowering should succeed");

    assert_eq!(result.lir_module.exports.len(), 1);
    let WasmExportKind::Function(wrapper_id) = result.lir_module.exports[0].kind;
    assert_eq!(result.lir_module.exports[0].export_name, "main");

    let wrapper = result
        .lir_module
        .functions
        .iter()
        .find(|function| function.id == wrapper_id)
        .expect("wrapper function should be present");
    assert!(matches!(
        wrapper.origin,
        WasmLirFunctionOrigin::ExportWrapper
    ));
    assert!(matches!(
        wrapper.linkage,
        WasmFunctionLinkage::ExportedWrapper
    ));
    assert!(
        wrapper.blocks[0]
            .statements
            .iter()
            .any(|statement| matches!(
                statement,
                WasmLirStmt::Call {
                    callee: WasmCalleeRef::Function(WasmLirFunctionId(0)),
                    ..
                }
            ))
    );
}

#[test]
fn exported_f16_parameters_are_rounded_before_the_internal_call() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expressions = HirExpressionStore::default();
    let (type_environment, _) = build_type_environment();
    let int_type = fixed_scalar_type(FixedScalar::I32);
    let f16_type = builtin_type_ids::fixed_scalar(FixedScalar::F16);
    let start_path = path_fork
        .try_intern_portable_path("main", &mut string_table)
        .expect("test path fits");
    let exported_path = path_fork
        .try_intern_portable_path("process_half", &mut string_table)
        .expect("test path fits");

    let start_function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![int_type],
            None,
        )),
    };
    let exported_function = HirFunction {
        id: FunctionId(1),
        entry: BlockId(1),
        params: vec![LocalId(10)],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![f16_type],
            None,
        )),
    };
    let start_value = i32_expression(0, RegionId(0), &mut expressions);
    let exported_value = load_local(&mut expressions, LocalId(10), f16_type, RegionId(0));
    let start_values = expressions
        .append_values(&[start_value], None)
        .expect("fixture return values should fit");
    let exported_values = expressions
        .append_values(&[exported_value], None)
        .expect("fixture return values should fit");
    let module = build_module(
        &mut path_fork,
        &mut string_table,
        expressions,
        vec![
            (start_function, start_path, HirFunctionOrigin::EntryStart),
            (exported_function, exported_path, HirFunctionOrigin::Normal),
        ],
        vec![
            HirBlock {
                id: BlockId(0),
                region: RegionId(0),
                locals: vec![],
                statements: vec![],
                terminator: HirTerminator::Return(start_values),
            },
            HirBlock {
                id: BlockId(1),
                region: RegionId(0),
                locals: vec![local(10, f16_type, RegionId(0))],
                statements: vec![],
                terminator: HirTerminator::Return(exported_values),
            },
        ],
        FunctionId(0),
    );

    let mut export_names = FxHashMap::default();
    export_names.insert(FunctionId(1), "process_half".to_owned());
    let request = WasmBackendRequest {
        export_policy: WasmExportPolicy {
            exported_functions: vec![FunctionId(1)],
            export_names,
            helper_exports: Default::default(),
        },
        ..Default::default()
    };
    let lowered = lower_hir_to_wasm_lir(
        &module,
        &default_borrow_facts(),
        &default_numeric_proofs(),
        &request,
        &string_table,
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("F16 export wrapper should lower");

    let WasmExportKind::Function(wrapper_id) = lowered.lir_module.exports[0].kind;
    let wrapper = lowered
        .lir_module
        .functions
        .iter()
        .find(|function| function.id == wrapper_id)
        .expect("export wrapper should be present");
    assert_eq!(wrapper.signature.params, vec![WasmAbiType::F32]);
    assert_eq!(wrapper.signature.results, vec![WasmAbiType::F32]);

    let statements = &wrapper.blocks[0].statements;
    let round_index = statements
        .iter()
        .position(|statement| matches!(statement, WasmLirStmt::RoundF16 { .. }))
        .expect("the wrapper should round its external F32 parameter");
    let call_index = statements
        .iter()
        .position(|statement| matches!(statement, WasmLirStmt::Call { .. }))
        .expect("the wrapper should call its internal function");
    assert!(round_index < call_index, "rounding must precede the call");

    let WasmLirStmt::RoundF16 { dst, source } = &statements[round_index] else {
        unreachable!("the round index selects a RoundF16")
    };
    assert_eq!(*source, WasmLirLocalId(0));
    let WasmLirStmt::Call {
        results: call_results,
        args,
        ..
    } = &statements[call_index]
    else {
        unreachable!("the call index selects a value-returning Call")
    };
    assert_eq!(args, &vec![*dst]);
    assert!(
        matches!(
            &wrapper.blocks[0].terminator,
            WasmLirTerminator::Return { values } if values == call_results && values.len() == 1
        ),
        "the wrapper should return the callee's canonical F32 carrier unchanged"
    );
}

#[test]
fn rejects_invalid_export_request_with_structured_diagnostic() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expressions = HirExpressionStore::default();
    let (type_environment, _) = build_type_environment();
    let int_type = fixed_scalar_type(FixedScalar::I32);
    let start_path = path_fork
        .try_intern_portable_path("main", &mut string_table)
        .expect("test path fits");

    let start_block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![],
        statements: vec![],
        terminator: HirTerminator::Return({
            let value = i32_expression(1, RegionId(0), &mut expressions);
            expressions
                .append_values(&[value], None)
                .expect("fixture return values should fit")
        }),
    };
    let start_function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![int_type],
            None,
        )),
    };
    let module = build_module(
        &mut path_fork,
        &mut string_table,
        expressions,
        vec![(start_function, start_path, HirFunctionOrigin::EntryStart)],
        vec![start_block],
        FunctionId(0),
    );

    let invalid_request = WasmBackendRequest {
        export_policy: WasmExportPolicy {
            exported_functions: vec![FunctionId(0)],
            export_names: FxHashMap::default(),
            helper_exports: Default::default(),
        },
        ..Default::default()
    };

    let error = lower_hir_to_wasm_lir(
        &module,
        &default_borrow_facts(),
        &default_numeric_proofs(),
        &invalid_request,
        &string_table,
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect_err("invalid request should produce a lowering diagnostic");
    assert!(
        error
            .message
            .contains("missing stable export name for FunctionId(0)")
    );
}

fn validate_float_test_module(
    path_fork: &mut PathInternerFork,
    string_table: &mut StringTable,
    validated_type: TypeId,
) -> crate::compiler_frontend::hir::module::HirModule {
    let mut expressions = HirExpressionStore::default();
    let int_type = fixed_scalar_type(FixedScalar::I32);
    let start_path = path_fork
        .try_intern_portable_path("main", string_table)
        .expect("test path fits");
    let validator_path = path_fork
        .try_intern_portable_path("validate_float", string_table)
        .expect("test path fits");
    let start_value = i32_expression(0, RegionId(0), &mut expressions);
    let source = load_local(&mut expressions, LocalId(10), validated_type, RegionId(0));
    let result = load_local(&mut expressions, LocalId(20), validated_type, RegionId(0));
    let start_values = expressions
        .append_values(&[start_value], None)
        .expect("fixture return values should fit");
    let result_values = expressions
        .append_values(&[result], None)
        .expect("fixture return values should fit");

    build_module(
        path_fork,
        string_table,
        expressions,
        vec![
            (
                HirFunction {
                    id: FunctionId(0),
                    entry: BlockId(0),
                    params: vec![],
                    return_contract: HirFunctionReturnContract::Returns(
                        CallableReturnShape::from_slots(vec![int_type], None),
                    ),
                },
                start_path,
                HirFunctionOrigin::EntryStart,
            ),
            (
                HirFunction {
                    id: FunctionId(1),
                    entry: BlockId(1),
                    params: vec![LocalId(10)],
                    return_contract: HirFunctionReturnContract::Returns(
                        CallableReturnShape::from_slots(vec![validated_type], None),
                    ),
                },
                validator_path,
                HirFunctionOrigin::Normal,
            ),
        ],
        vec![
            HirBlock {
                id: BlockId(0),
                region: RegionId(0),
                locals: vec![],
                statements: vec![],
                terminator: HirTerminator::Return(start_values),
            },
            HirBlock {
                id: BlockId(1),
                region: RegionId(0),
                locals: vec![
                    local(10, validated_type, RegionId(0)),
                    local(20, validated_type, RegionId(0)),
                ],
                statements: vec![statement(
                    102,
                    HirStatementKind::ValidateFloat {
                        source,
                        failure_mode: NumericFailureMode::Trap,
                        result: HirLocalDestination::Define(LocalId(20)),
                    },
                    2,
                )],
                terminator: HirTerminator::Return(result_values),
            },
        ],
        FunctionId(0),
    )
}

/// Verifies that the Wasm binary-float guard lowers the validated source's exact carrier and precision.
///
/// WHAT: an exact F32 source lowers to an F32 carrier with binary32 precision and an exact F64
///       source lowers to F64 with binary64 precision along the local value path.
/// WHY: the validated source type owns the precision, so the fixture's subject is the source
///      scalar.
#[test]
fn lowers_validate_float_with_exact_source_precision_and_local_value_path() {
    for (scalar, expected_carrier, expected_precision) in [
        (
            FixedScalar::F32,
            WasmAbiType::F32,
            BinaryFloatPrecision::Binary32,
        ),
        (
            FixedScalar::F64,
            WasmAbiType::F64,
            BinaryFloatPrecision::Binary64,
        ),
    ] {
        let mut string_table = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        let (type_environment, _) = build_type_environment();
        let module = validate_float_test_module(
            &mut path_fork,
            &mut string_table,
            fixed_scalar_type(scalar),
        );
        let request = WasmBackendRequest::default();
        let lowered = lower_hir_to_wasm_lir(
            &module,
            &default_borrow_facts(),
            &default_numeric_proofs(),
            &request,
            &string_table,
            &type_environment,
            &path_fork.snapshot_table(),
        )
        .unwrap_or_else(|error| panic!("{scalar:?} should lower: {error:?}"));
        let function = lowered
            .lir_module
            .functions
            .iter()
            .find(|function| function.id == WasmLirFunctionId(1))
            .expect("binary-float validator should be lowered");
        let source_local = function
            .locals
            .iter()
            .find(|local| local.role == WasmLocalRole::Param)
            .expect("source binary-float parameter should have a LIR local");
        let result_local = function
            .locals
            .iter()
            .find(|local| local.role == WasmLocalRole::UserLocal)
            .expect("result binary-float local should have a LIR local");

        assert_eq!(
            function.signature.params,
            vec![expected_carrier],
            "{scalar:?}"
        );
        assert_eq!(
            function.signature.results,
            vec![expected_carrier],
            "{scalar:?}"
        );
        assert_eq!(source_local.ty, expected_carrier, "{scalar:?}");
        assert_eq!(result_local.ty, expected_carrier, "{scalar:?}");
        assert_eq!(
            function
                .blocks
                .iter()
                .flat_map(|block| &block.statements)
                .filter(|statement| matches!(statement, WasmLirStmt::ValidateFloat { .. }))
                .count(),
            1,
            "{scalar:?} should lower exactly one validation"
        );

        let validation_block = function
            .blocks
            .iter()
            .find(|block| {
                block
                    .statements
                    .iter()
                    .any(|statement| matches!(statement, WasmLirStmt::ValidateFloat { .. }))
            })
            .expect("validation block should be present");
        let validation = validation_block
            .statements
            .iter()
            .find(|statement| matches!(statement, WasmLirStmt::ValidateFloat { .. }))
            .expect("ValidateFloat statement should be present");
        let WasmLirStmt::ValidateFloat {
            dst,
            source,
            precision,
        } = validation
        else {
            unreachable!("the selected statement is ValidateFloat")
        };
        assert_eq!(*source, source_local.id, "{scalar:?}");
        assert_eq!(*dst, result_local.id, "{scalar:?}");
        assert_eq!(*precision, expected_precision, "{scalar:?}");
        assert!(
            matches!(
                &validation_block.terminator,
                WasmLirTerminator::Return { values } if values.as_slice() == [*dst]
            ),
            "{scalar:?} should return the validated destination unchanged"
        );
    }
}

/// Verifies that the Wasm binary-float guard lowers the exact source type's carrier and precision.
///
/// WHAT: a fixed F64 source lowers to an F64 carrier with binary64 precision, and a fixed F32
///       source lowers to F32 with binary32 precision.
/// WHY: the validated source type owns the precision, so a fixed boundary value must never be
///      checked through the neighbouring carrier.
#[test]
fn lowers_validated_fixed_float_guard_with_the_exact_source_precision() {
    for (scalar, expected_carrier, expected_precision) in [
        (
            FixedScalar::F64,
            WasmAbiType::F64,
            BinaryFloatPrecision::Binary64,
        ),
        (
            FixedScalar::F32,
            WasmAbiType::F32,
            BinaryFloatPrecision::Binary32,
        ),
    ] {
        let mut string_table = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        let (type_environment, _) = build_type_environment();
        let source_type = builtin_type_ids::fixed_scalar(scalar);
        let module = validate_float_test_module(&mut path_fork, &mut string_table, source_type);
        let request = WasmBackendRequest::default();
        let lowered = lower_hir_to_wasm_lir(
            &module,
            &default_borrow_facts(),
            &default_numeric_proofs(),
            &request,
            &string_table,
            &type_environment,
            &path_fork.snapshot_table(),
        )
        .unwrap_or_else(|error| panic!("{scalar:?} should lower: {error:?}"));
        let function = lowered
            .lir_module
            .functions
            .iter()
            .find(|function| function.id == WasmLirFunctionId(1))
            .expect("fixed binary-float validator should be lowered");

        assert_eq!(
            function.signature.params,
            vec![expected_carrier],
            "{scalar:?}"
        );
        assert_eq!(
            function.signature.results,
            vec![expected_carrier],
            "{scalar:?}"
        );
        let validation = function
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .find_map(|statement| match statement {
                WasmLirStmt::ValidateFloat {
                    dst,
                    source,
                    precision,
                } => Some((*dst, *source, *precision)),
                _ => None,
            })
            .expect("fixed binary-float validation should lower one guard");
        assert_eq!(validation.2, expected_precision, "{scalar:?}");
    }
}

/// Verifies that the Wasm binary-float guard keeps unsupported source handling
/// classified correctly.
///
/// WHAT: an F16 source (which shares the F32 carrier but keeps binary16 precision) remains an
///       infrastructure failure, while a fixed integer source raises a compiler bug because it
///       is not a binary float. The paired F64 and F32 sources in the identical fixture shape
///       lower a guard with their own precision.
/// WHY: the guard supports exactly the F32 and F64 carriers at their exact precision, so a
///      permissive carrier check would silently validate F16 at the wrong precision. The paired
///      controls keep the rejection tied to the source type rather than to the fixture shape.
#[test]
fn rejects_validated_float_guards_with_unsupported_source_types() {
    for (unsupported, supported_control, control_precision) in [
        (
            FixedScalar::F16,
            FixedScalar::F64,
            BinaryFloatPrecision::Binary64,
        ),
        (
            FixedScalar::I32,
            FixedScalar::F32,
            BinaryFloatPrecision::Binary32,
        ),
    ] {
        let mut string_table = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        let (type_environment, _) = build_type_environment();
        let request = WasmBackendRequest::default();

        let unsupported_module = validate_float_test_module(
            &mut path_fork,
            &mut string_table,
            builtin_type_ids::fixed_scalar(unsupported),
        );
        let lowering = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            lower_hir_to_wasm_lir(
                &unsupported_module,
                &default_borrow_facts(),
                &default_numeric_proofs(),
                &request,
                &string_table,
                &type_environment,
                &path_fork.snapshot_table(),
            )
        }));
        if unsupported == FixedScalar::F16 {
            let error = lowering
                .expect("F16 validation remains an infrastructure failure")
                .expect_err("F16 validation must remain unsupported in Wasm lowering");
            assert_eq!(error.kind, InfrastructureFailureKind::LirTransformation);
            assert!(
                error
                    .message
                    .contains("Wasm binary-float validation requires an F32 or F64 source")
            );
        } else {
            let payload =
                lowering.expect_err("non-float validation sources must raise a compiler bug");
            let report = payload.downcast::<CompilerBugReport>().unwrap_or_else(|_| {
                panic!("non-float validation sources must carry a CompilerBugReport")
            });
            assert_eq!(report.stage, CompilerStage::BackendLowering);
            assert!(report.message.contains("which is not a binary float"));
        }

        let control_module = validate_float_test_module(
            &mut path_fork,
            &mut string_table,
            builtin_type_ids::fixed_scalar(supported_control),
        );
        let lowered = lower_hir_to_wasm_lir(
            &control_module,
            &default_borrow_facts(),
            &default_numeric_proofs(),
            &request,
            &string_table,
            &type_environment,
            &path_fork.snapshot_table(),
        )
        .expect("the paired supported source must lower");
        let guard_precision = lowered
            .lir_module
            .functions
            .iter()
            .flat_map(|function| &function.blocks)
            .flat_map(|block| &block.statements)
            .find_map(|statement| match statement {
                WasmLirStmt::ValidateFloat { precision, .. } => Some(*precision),
                _ => None,
            })
            .expect("the paired supported source must lower one guard");
        assert_eq!(
            guard_precision, control_precision,
            "{supported_control:?} must keep lowering at its own precision"
        );
    }
}

/// Builds one formatter module whose trap-mode binary-float source is one exact fixed scalar.
///
/// WHY: the formatted source's exact type owns the carrier and `StringFromFloat` precision, so
///      the fixture materialises one module per exact scalar.
fn format_float_test_module(
    path_fork: &mut PathInternerFork,
    string_table: &mut StringTable,
    string_type: TypeId,
    scalar: FixedScalar,
) -> crate::compiler_frontend::hir::module::HirModule {
    let mut expressions = HirExpressionStore::default();
    let int_type = fixed_scalar_type(FixedScalar::I32);
    let start_path = path_fork
        .try_intern_portable_path("main", string_table)
        .expect("test path fits");
    let formatter_path = path_fork
        .try_intern_portable_path("format_float", string_table)
        .expect("test path fits");
    let start_value = i32_expression(0, RegionId(0), &mut expressions);
    let float_source = expression(
        HirExpressionKind::FixedScalar(
            FixedScalarValue::binary_float(scalar, 1.5).expect("valid test value"),
        ),
        fixed_scalar_type(scalar),
        RegionId(0),
        ValueKind::Const,
        &mut expressions,
    );
    let formatted_value = load_local(&mut expressions, LocalId(20), string_type, RegionId(0));
    let start_values = expressions
        .append_values(&[start_value], None)
        .expect("fixture return values should fit");
    let formatted_values = expressions
        .append_values(&[formatted_value], None)
        .expect("fixture return values should fit");

    build_module(
        path_fork,
        string_table,
        expressions,
        vec![
            (
                HirFunction {
                    id: FunctionId(0),
                    entry: BlockId(0),
                    params: vec![],
                    return_contract: HirFunctionReturnContract::Returns(
                        CallableReturnShape::from_slots(vec![int_type], None),
                    ),
                },
                start_path,
                HirFunctionOrigin::EntryStart,
            ),
            (
                HirFunction {
                    id: FunctionId(1),
                    entry: BlockId(1),
                    params: vec![],
                    return_contract: HirFunctionReturnContract::Returns(
                        CallableReturnShape::from_slots(vec![string_type], None),
                    ),
                },
                formatter_path,
                HirFunctionOrigin::Normal,
            ),
        ],
        vec![
            HirBlock {
                id: BlockId(0),
                region: RegionId(0),
                locals: vec![],
                statements: vec![],
                terminator: HirTerminator::Return(start_values),
            },
            HirBlock {
                id: BlockId(1),
                region: RegionId(0),
                locals: vec![local(20, string_type, RegionId(0))],
                statements: vec![statement(
                    202,
                    HirStatementKind::FormatFloat {
                        source: float_source,
                        failure_mode: NumericFailureMode::Trap,
                        result: HirLocalDestination::Define(LocalId(20)),
                    },
                    2,
                )],
                terminator: HirTerminator::Return(formatted_values),
            },
        ],
        FunctionId(0),
    )
}

/// Verifies that trap-mode binary-float formatting lowers through the formatted source's exact precision.
///
/// WHAT: an exact F32 source formats through a ConstF32 carrier with binary32 precision and an
///       exact F64 source through ConstF64 with binary64 precision; the source expression is
///       lowered exactly once.
/// WHY: the formatted source type owns its precision, so the fixture's subject is the source
///      scalar.
#[test]
fn lowers_trap_format_float_with_exact_source_precision_and_single_source_evaluation() {
    for (scalar, expected_carrier, expected_precision) in [
        (
            FixedScalar::F32,
            WasmAbiType::F32,
            BinaryFloatPrecision::Binary32,
        ),
        (
            FixedScalar::F64,
            WasmAbiType::F64,
            BinaryFloatPrecision::Binary64,
        ),
    ] {
        let mut string_table = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        let (type_environment, types) = build_type_environment();
        let module =
            format_float_test_module(&mut path_fork, &mut string_table, types.string, scalar);
        let request = WasmBackendRequest::default();
        let lowered = lower_hir_to_wasm_lir(
            &module,
            &default_borrow_facts(),
            &default_numeric_proofs(),
            &request,
            &string_table,
            &type_environment,
            &path_fork.snapshot_table(),
        )
        .unwrap_or_else(|error| panic!("{scalar:?} FormatFloat should lower: {error:?}"));
        let function = lowered
            .lir_module
            .functions
            .iter()
            .find(|function| function.id == WasmLirFunctionId(1))
            .expect("formatter function should be lowered");
        assert_eq!(function.signature.results, vec![WasmAbiType::Handle]);

        let statements = &function.blocks[0].statements;
        let float_constants = statements
            .iter()
            .filter_map(|statement| match statement {
                WasmLirStmt::ConstF32 { dst, .. } | WasmLirStmt::ConstF64 { dst, .. } => Some(*dst),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            float_constants.len(),
            1,
            "{scalar:?} source expression should be lowered exactly once"
        );
        assert_eq!(
            statements
                .iter()
                .filter(|statement| matches!(statement, WasmLirStmt::StringFromFloat { .. }))
                .count(),
            1,
            "{scalar:?} should emit one StringFromFloat"
        );
        let formatted = statements
            .iter()
            .find_map(|statement| match statement {
                WasmLirStmt::StringFromFloat {
                    dst,
                    value,
                    precision,
                } => Some((*dst, *value, *precision)),
                _ => None,
            })
            .expect("FormatFloat should lower through StringFromFloat");
        assert_eq!(formatted.1, float_constants[0]);
        assert_eq!(formatted.2, expected_precision);
        let source_local = function
            .locals
            .iter()
            .find(|local| local.id == formatted.1)
            .expect("formatted source local should exist");
        assert_eq!(source_local.ty, expected_carrier);
        let destination = function
            .locals
            .iter()
            .find(|local| local.role == WasmLocalRole::UserLocal)
            .expect("formatted String result local should exist");
        assert_eq!(destination.ty, WasmAbiType::Handle);
        assert_eq!(formatted.0, destination.id);
    }
}

#[test]
fn lowers_fixed_float_to_string_with_source_precision_and_single_evaluation() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, types) = build_type_environment();
    let start_path = path_fork
        .try_intern_portable_path("main", &mut string_table)
        .expect("test path fits");
    let formatter_path = path_fork
        .try_intern_portable_path("format_fixed_float", &mut string_table)
        .expect("test path fits");

    for (scalar, expected_precision, expected_carrier) in [
        (
            FixedScalar::F16,
            BinaryFloatPrecision::Binary16,
            WasmAbiType::F32,
        ),
        (
            FixedScalar::F32,
            BinaryFloatPrecision::Binary32,
            WasmAbiType::F32,
        ),
        (
            FixedScalar::F64,
            BinaryFloatPrecision::Binary64,
            WasmAbiType::F64,
        ),
    ] {
        let mut expressions = HirExpressionStore::default();
        let source = expression(
            HirExpressionKind::FixedScalar(
                FixedScalarValue::binary_float(scalar, 1.5)
                    .expect("1.5 is a finite fixed-width float"),
            ),
            builtin_type_ids::fixed_scalar(scalar),
            RegionId(0),
            ValueKind::Const,
            &mut expressions,
        );
        let cast = expression(
            HirExpressionKind::Cast {
                source,
                policy: BuiltinCastPolicyId::NumericToString(NumericScalar::Fixed(scalar)),
            },
            types.string,
            RegionId(0),
            ValueKind::RValue,
            &mut expressions,
        );
        let start_value = i32_expression(0, RegionId(0), &mut expressions);
        let start_values = expressions
            .append_values(&[start_value], None)
            .expect("fixture return values should fit");
        let cast_values = expressions
            .append_values(&[cast], None)
            .expect("fixture return values should fit");
        let module = build_module(
            &mut path_fork,
            &mut string_table,
            expressions,
            vec![
                (
                    HirFunction {
                        id: FunctionId(0),
                        entry: BlockId(0),
                        params: vec![],
                        return_contract: HirFunctionReturnContract::Returns(
                            CallableReturnShape::from_slots(
                                vec![fixed_scalar_type(FixedScalar::I32)],
                                None,
                            ),
                        ),
                    },
                    start_path,
                    HirFunctionOrigin::EntryStart,
                ),
                (
                    HirFunction {
                        id: FunctionId(1),
                        entry: BlockId(1),
                        params: vec![],
                        return_contract: HirFunctionReturnContract::Returns(
                            CallableReturnShape::from_slots(vec![types.string], None),
                        ),
                    },
                    formatter_path,
                    HirFunctionOrigin::Normal,
                ),
            ],
            vec![
                HirBlock {
                    id: BlockId(0),
                    region: RegionId(0),
                    locals: vec![],
                    statements: vec![],
                    terminator: HirTerminator::Return(start_values),
                },
                HirBlock {
                    id: BlockId(1),
                    region: RegionId(0),
                    locals: vec![],
                    statements: vec![],
                    terminator: HirTerminator::Return(cast_values),
                },
            ],
            FunctionId(0),
        );
        let lowered = lower_hir_to_wasm_lir(
            &module,
            &default_borrow_facts(),
            &default_numeric_proofs(),
            &WasmBackendRequest::default(),
            &string_table,
            &type_environment,
            &path_fork.snapshot_table(),
        )
        .unwrap_or_else(|error| panic!("{scalar:?} NumericToString should lower: {error:?}"));
        let function = lowered
            .lir_module
            .functions
            .iter()
            .find(|function| function.id == WasmLirFunctionId(1))
            .expect("fixed-float formatter should be lowered");
        assert_eq!(function.signature.results, vec![WasmAbiType::Handle]);
        let statements = &function.blocks[0].statements;
        let float_constants = statements
            .iter()
            .filter_map(|statement| match statement {
                WasmLirStmt::ConstF32 { dst, .. } | WasmLirStmt::ConstF64 { dst, .. } => Some(*dst),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            float_constants.len(),
            1,
            "{scalar:?} source expression should be lowered exactly once"
        );
        assert_eq!(
            statements
                .iter()
                .filter(|statement| matches!(statement, WasmLirStmt::StringFromFloat { .. }))
                .count(),
            1,
            "{scalar:?} should emit one StringFromFloat"
        );
        let formatted = statements
            .iter()
            .find_map(|statement| match statement {
                WasmLirStmt::StringFromFloat {
                    dst,
                    value,
                    precision,
                } => Some((*dst, *value, *precision)),
                _ => None,
            })
            .expect("NumericToString should lower through StringFromFloat");
        assert_eq!(formatted.1, float_constants[0]);
        assert_eq!(formatted.2, expected_precision);
        assert_eq!(
            function
                .locals
                .iter()
                .find(|local| local.id == formatted.1)
                .expect("formatted input local should exist")
                .ty,
            expected_carrier
        );
        assert_eq!(
            function
                .locals
                .iter()
                .find(|local| local.id == formatted.0)
                .expect("String result local should exist")
                .ty,
            WasmAbiType::Handle
        );
    }
}

/// Verifies that each exact integer scalar's literal and result use its own Wasm carrier.
///
/// WHAT: an I32-typed start function returns 123 through `ConstI32` with an I32 result signature,
///       and an I64-typed start function returns 123 through `ConstI64` with an I64 signature.
/// WHY: carrier selection follows the HIR value's exact scalar, so each scalar is checked once.
#[test]
fn lowers_every_exact_integer_scalar_with_its_own_carrier() {
    for (scalar, expected) in [
        (FixedScalar::I32, WasmAbiType::I32),
        (FixedScalar::I64, WasmAbiType::I64),
    ] {
        let mut string_table = StringTable::new();
        let mut path_fork = PathInternerFork::empty();
        let mut expressions = HirExpressionStore::default();
        let (type_environment, _) = build_type_environment();
        let int_type = fixed_scalar_type(scalar);
        let start_path = path_fork
            .try_intern_portable_path("main", &mut string_table)
            .expect("test path fits");

        let start_block = HirBlock {
            id: BlockId(0),
            region: RegionId(0),
            locals: vec![],
            statements: vec![],
            terminator: HirTerminator::Return({
                let value = fixed_scalar_expression(
                    FixedScalarValue::signed(scalar, 123).expect("valid test value"),
                    RegionId(0),
                    &mut expressions,
                );
                expressions
                    .append_values(&[value], None)
                    .expect("fixture return values should fit")
            }),
        };
        let start_function = HirFunction {
            id: FunctionId(0),
            entry: BlockId(0),
            params: vec![],
            return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
                vec![int_type],
                None,
            )),
        };
        let module = build_module(
            &mut path_fork,
            &mut string_table,
            expressions,
            vec![(start_function, start_path, HirFunctionOrigin::EntryStart)],
            vec![start_block],
            FunctionId(0),
        );

        let request = WasmBackendRequest::default();
        let lowered = lower_hir_to_wasm_lir(
            &module,
            &default_borrow_facts(),
            &default_numeric_proofs(),
            &request,
            &string_table,
            &type_environment,
            &path_fork.snapshot_table(),
        )
        .unwrap_or_else(|error| panic!("{scalar:?} should lower: {error:?}"));
        let start = lowered
            .lir_module
            .functions
            .iter()
            .find(|function| function.origin == WasmLirFunctionOrigin::EntryStart)
            .expect("the start function should be lowered");
        assert_eq!(start.signature.results, vec![expected], "{scalar:?}");
        assert!(
            start.blocks[0].statements.iter().any(|statement| matches!(
                (expected, statement),
                (WasmAbiType::I32, WasmLirStmt::ConstI32 { value: 123, .. })
                    | (WasmAbiType::I64, WasmLirStmt::ConstI64 { value: 123, .. })
            )),
            "{scalar:?} literal must use its own carrier"
        );
    }
}

#[test]
fn rejects_unsupported_host_call_with_diagnostic() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let expressions = HirExpressionStore::default();
    let (type_environment, _) = build_type_environment();
    let start_path = path_fork
        .try_intern_portable_path("main", &mut string_table)
        .expect("test path fits");

    let unknown_id =
        crate::compiler_frontend::external_packages::ExternalFunctionId::Synthetic(9999);
    let start_block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![],
        statements: vec![statement(
            1,
            HirStatementKind::Call {
                target: CallTarget::External(unknown_id),
                args: HirValueRange::empty(),
                results: vec![],
            },
            1,
        )],
        terminator: HirTerminator::Return(HirValueRange::empty()),
    };

    let start_function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![],
            None,
        )),
    };
    let module = build_module(
        &mut path_fork,
        &mut string_table,
        expressions,
        vec![(start_function, start_path, HirFunctionOrigin::EntryStart)],
        vec![start_block],
        FunctionId(0),
    );

    let error = lower_hir_to_wasm_lir(
        &module,
        &default_borrow_facts(),
        &default_numeric_proofs(),
        &WasmBackendRequest::default(),
        &string_table,
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect_err("unsupported host call should produce diagnostic");
    assert!(error.message.contains("<synthetic>"));
}

#[test]
fn selected_function_policy_ignores_unselected_host_calls_and_assertions() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expressions = HirExpressionStore::default();
    let (mut type_environment, types) = build_type_environment();
    let option_string = type_environment.intern_option(types.string);
    let start_path = path_fork
        .try_intern_portable_path("main", &mut string_table)
        .expect("test path fits");
    let unused_path = path_fork
        .try_intern_portable_path("unused", &mut string_table)
        .expect("test path fits");

    let start_block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![],
        statements: vec![],
        terminator: HirTerminator::Return(HirValueRange::empty()),
    };

    let unsupported_id =
        crate::compiler_frontend::external_packages::ExternalFunctionId::Synthetic(9999);
    let unused_block = HirBlock {
        id: BlockId(10),
        region: RegionId(0),
        locals: vec![],
        statements: vec![statement(
            1,
            HirStatementKind::Call {
                target: CallTarget::External(unsupported_id),
                args: HirValueRange::empty(),
                results: vec![],
            },
            1,
        )],
        terminator: HirTerminator::AssertFailure {
            message: expression(
                HirExpressionKind::VariantConstruct {
                    carrier: HirVariantCarrier::Option,
                    variant_index: 0,
                    fields: HirVariantFieldRange::empty(),
                },
                option_string,
                RegionId(0),
                ValueKind::Const,
                &mut expressions,
            ),
            message_evaluation: HirAssertionMessageEvaluation::Default,
        },
    };

    let start_function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![],
            None,
        )),
    };
    let unused_function = HirFunction {
        id: FunctionId(1),
        entry: BlockId(10),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![],
            None,
        )),
    };
    let module = build_module(
        &mut path_fork,
        &mut string_table,
        expressions,
        vec![
            (start_function, start_path, HirFunctionOrigin::EntryStart),
            (unused_function, unused_path, HirFunctionOrigin::Normal),
        ],
        vec![start_block, unused_block],
        FunctionId(0),
    );

    let mut export_names = FxHashMap::default();
    export_names.insert(FunctionId(0), "main".to_owned());
    let request = WasmBackendRequest {
        export_policy: WasmExportPolicy {
            exported_functions: vec![FunctionId(0)],
            export_names,
            helper_exports: Default::default(),
        },
        function_emission_policy: {
            let facts =
                crate::compiler_frontend::hir::reachability::collect_module_function_link_facts(
                    &module,
                )
                .expect("test HIR should produce function link facts");
            let reachability = crate::compiler_frontend::hir::reachability::collect_reachability_from_function_link_facts(
                &facts,
                &[module.start_function.expect("normal test module should have start")],
            )
            .expect("test HIR should produce entry reachability");
            WasmFunctionEmissionPolicy::Selected(reachability.backend_selection().clone())
        },
        ..Default::default()
    };

    let result = lower_hir_to_wasm_lir(
        &module,
        &default_borrow_facts(),
        &default_numeric_proofs(),
        &request,
        &string_table,
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("unreachable host calls and assertions should not be lowered");

    assert_eq!(result.lir_module.imports.len(), 0);
    assert_eq!(
        result.lir_module.functions.len(),
        2,
        "only the exported start function and its wrapper should be lowered"
    );

    let mut invalid_export_request = request.clone();
    invalid_export_request
        .export_policy
        .exported_functions
        .push(FunctionId(1));
    invalid_export_request
        .export_policy
        .export_names
        .insert(FunctionId(1), "unused".to_owned());

    let error = lower_hir_to_wasm_lir(
        &module,
        &default_borrow_facts(),
        &default_numeric_proofs(),
        &invalid_export_request,
        &string_table,
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect_err("an unselected function must not become a Wasm export");
    assert!(
        error
            .message
            .contains("absent from the selected function plan")
    );
}

#[test]
fn lower_type_to_abi_maps_all_hir_types_correctly() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expressions = HirExpressionStore::default();
    let (type_environment, types) = build_type_environment();
    let start_path = path_fork
        .try_intern_portable_path("main", &mut string_table)
        .expect("test path fits");

    // Build a minimal module so we can construct a WasmLirLoweringContext.
    let start_block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![],
        statements: vec![],
        terminator: HirTerminator::Return({
            let value = i32_expression(0, RegionId(0), &mut expressions);
            expressions
                .append_values(&[value], None)
                .expect("fixture return values should fit")
        }),
    };
    let start_function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![fixed_scalar_type(FixedScalar::I32)],
            None,
        )),
    };
    let module = build_module(
        &mut path_fork,
        &mut string_table,
        expressions,
        vec![(start_function, start_path, HirFunctionOrigin::EntryStart)],
        vec![start_block],
        FunctionId(0),
    );

    // Additional builtin types to test all ABI mappings.
    let builtins = type_environment.builtins();
    let char_id = builtins.char;
    let range_id = builtins.range;

    let borrow_facts = default_borrow_facts();
    let path_table = path_fork.snapshot_table();
    let request = WasmBackendRequest::default();
    let proofs = default_numeric_proofs();
    let context = crate::backends::wasm::hir_to_lir::context::WasmLirLoweringContext::new(
        &module,
        &borrow_facts,
        &proofs,
        &request,
        &string_table,
        &path_table,
        &type_environment,
    );

    assert_eq!(
        lower_type_to_abi(&context, fixed_scalar_type(FixedScalar::I32)),
        WasmAbiType::I32
    );
    assert_eq!(
        lower_type_to_abi(&context, fixed_scalar_type(FixedScalar::I64)),
        WasmAbiType::I64
    );
    assert_eq!(
        lower_type_to_abi(&context, fixed_scalar_type(FixedScalar::F32)),
        WasmAbiType::F32
    );
    assert_eq!(
        lower_type_to_abi(&context, fixed_scalar_type(FixedScalar::F64)),
        WasmAbiType::F64
    );
    for scalar in FixedScalar::ALL {
        let expected = match scalar {
            FixedScalar::I64 | FixedScalar::U64 => WasmAbiType::I64,
            FixedScalar::F64 => WasmAbiType::F64,
            FixedScalar::F16 | FixedScalar::F32 => WasmAbiType::F32,
            _ => WasmAbiType::I32,
        };
        assert_eq!(
            lower_type_to_abi(&context, builtin_type_ids::fixed_scalar(scalar)),
            expected,
            "{scalar:?}"
        );
    }
    assert_eq!(lower_type_to_abi(&context, types.boolean), WasmAbiType::I32);
    assert_eq!(
        lower_type_to_abi(&context, types.string),
        WasmAbiType::Handle
    );
    assert_eq!(lower_type_to_abi(&context, types.unit), WasmAbiType::Void);
    assert_eq!(lower_type_to_abi(&context, char_id), WasmAbiType::I32);
    assert_eq!(lower_type_to_abi(&context, range_id), WasmAbiType::Handle);
}

#[test]
fn multi_fragment_template_produces_all_push_operations() {
    // Verifies that a runtime template with literal + handle + literal + handle
    // produces the correct sequence: NewBuffer, PushLiteral, PushHandle, PushLiteral, PushHandle, Finish.
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expressions = HirExpressionStore::default();
    let (type_environment, types) = build_type_environment();
    let runtime_path = path_fork
        .try_intern_portable_path("__moth_frag_0", &mut string_table)
        .expect("test path fits");

    // Build: "prefix" + param0 + "middle" + param1 + "suffix"
    let prefix = string_expression("prefix", types.string, RegionId(0), &mut expressions);
    let first_handle = load_local(&mut expressions, LocalId(0), types.string, RegionId(0));
    let inner_concat_1 = expression(
        HirExpressionKind::BinOp {
            left: prefix,
            op: HirBinOp::StringAppend,
            right: first_handle,
        },
        types.string,
        RegionId(0),
        ValueKind::RValue,
        &mut expressions,
    );
    let middle = string_expression("middle", types.string, RegionId(0), &mut expressions);
    let inner_concat_2 = expression(
        HirExpressionKind::BinOp {
            left: inner_concat_1,
            op: HirBinOp::StringAppend,
            right: middle,
        },
        types.string,
        RegionId(0),
        ValueKind::RValue,
        &mut expressions,
    );
    let second_handle = load_local(&mut expressions, LocalId(1), types.string, RegionId(0));
    let inner_concat_3 = expression(
        HirExpressionKind::BinOp {
            left: inner_concat_2,
            op: HirBinOp::StringAppend,
            right: second_handle,
        },
        types.string,
        RegionId(0),
        ValueKind::RValue,
        &mut expressions,
    );
    let suffix = string_expression("suffix", types.string, RegionId(0), &mut expressions);
    let full_concat = expression(
        HirExpressionKind::BinOp {
            left: inner_concat_3,
            op: HirBinOp::StringAppend,
            right: suffix,
        },
        types.string,
        RegionId(0),
        ValueKind::RValue,
        &mut expressions,
    );

    let runtime_block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![
            local(0, types.string, RegionId(0)),
            local(1, types.string, RegionId(0)),
        ],
        statements: vec![],
        terminator: HirTerminator::Return({
            let value = full_concat;
            expressions
                .append_values(&[value], None)
                .expect("fixture return values should fit")
        }),
    };

    let runtime_function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![LocalId(0), LocalId(1)],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![types.string],
            None,
        )),
    };

    let module = build_module(
        &mut path_fork,
        &mut string_table,
        expressions,
        vec![(runtime_function, runtime_path, HirFunctionOrigin::Normal)],
        vec![runtime_block],
        FunctionId(0),
    );

    let result = lower_hir_to_wasm_lir(
        &module,
        &default_borrow_facts(),
        &default_numeric_proofs(),
        &WasmBackendRequest::default(),
        &string_table,
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("multi-fragment template should lower successfully");

    let runtime_lir = result
        .lir_module
        .functions
        .iter()
        .find(|f| f.id == WasmLirFunctionId(0))
        .expect("runtime function should be present");
    let stmts = &runtime_lir.blocks[0].statements;

    // Expected order: NewBuffer, PushLiteral("prefix"), PushHandle(param0),
    // PushLiteral("middle"), PushHandle(param1), PushLiteral("suffix"), Finish
    assert!(matches!(stmts[0], WasmLirStmt::StringNewBuffer { .. }));
    assert!(matches!(stmts[1], WasmLirStmt::StringPushLiteral { .. }));
    assert!(matches!(stmts[2], WasmLirStmt::StringPushHandle { .. }));
    assert!(matches!(stmts[3], WasmLirStmt::StringPushLiteral { .. }));
    assert!(matches!(stmts[4], WasmLirStmt::StringPushHandle { .. }));
    assert!(matches!(stmts[5], WasmLirStmt::StringPushLiteral { .. }));
    assert!(matches!(stmts[6], WasmLirStmt::StringFinish { .. }));

    // Three distinct string literals should produce at least 3 static data entries.
    assert!(result.lir_module.static_data.len() >= 3);
}

#[test]
fn debug_name_uses_source_name_when_available() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expressions = HirExpressionStore::default();
    let (type_environment, _) = build_type_environment();
    let int_type = fixed_scalar_type(FixedScalar::I32);
    let fn_path = path_fork
        .try_intern_portable_path("my_helper", &mut string_table)
        .expect("test path fits");

    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![],
        statements: vec![],
        terminator: HirTerminator::Return({
            let value = i32_expression(0, RegionId(0), &mut expressions);
            expressions
                .append_values(&[value], None)
                .expect("fixture return values should fit")
        }),
    };
    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![int_type],
            None,
        )),
    };
    let module = build_module(
        &mut path_fork,
        &mut string_table,
        expressions,
        vec![(function, fn_path, HirFunctionOrigin::Normal)],
        vec![block],
        FunctionId(0),
    );

    let result = lower_hir_to_wasm_lir(
        &module,
        &default_borrow_facts(),
        &default_numeric_proofs(),
        &WasmBackendRequest::default(),
        &string_table,
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("lowering should succeed");

    let lir_fn = result
        .lir_module
        .functions
        .iter()
        .find(|f| f.id == WasmLirFunctionId(0))
        .expect("function should be present");
    assert!(
        lir_fn.debug_name.contains("my_helper"),
        "debug name should contain source name, got: {}",
        lir_fn.debug_name
    );
}

// ---------------------------------------------------------------------------
// Host function unsupported-in-Wasm tests
// ---------------------------------------------------------------------------

/// Verifies that V1 console functions are not silently mapped to a Wasm host import.
/// WHAT: the callable IO path does not hardcode a Wasm host import.
/// WHY: console functions have no Wasm lowering and must fail through the normal
/// unsupported-external-function validation path.
#[test]
fn io_console_functions_are_unsupported_in_wasm() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let mut expressions = HirExpressionStore::default();
    let (type_environment, types) = build_type_environment();
    let main_path = path_fork
        .try_intern_portable_path("main", &mut string_table)
        .expect("test path fits");

    let argument = string_expression("hello", types.string, RegionId(0), &mut expressions);
    let arguments = expressions
        .append_values(&[argument], None)
        .expect("IO call argument should fit");
    let io_call = statement(
        1,
        HirStatementKind::Call {
            target: CallTarget::External(
                crate::compiler_frontend::external_packages::ExternalFunctionId::IoLine,
            ),
            args: arguments,
            results: vec![],
        },
        1,
    );

    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![],
        statements: vec![io_call],
        terminator: HirTerminator::Return(HirValueRange::empty()),
    };

    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![],
            None,
        )),
    };

    let module = build_module(
        &mut path_fork,
        &mut string_table,
        expressions,
        vec![(function, main_path, HirFunctionOrigin::EntryStart)],
        vec![block],
        FunctionId(0),
    );

    let result = lower_hir_to_wasm_lir(
        &module,
        &default_borrow_facts(),
        &default_numeric_proofs(),
        &WasmBackendRequest::default(),
        &string_table,
        &type_environment,
        &path_fork.snapshot_table(),
    );

    assert!(
        result.is_err(),
        "Wasm lowering must reject unsupported V1 IO console functions"
    );
    let error_message = format!("{:?}", result.unwrap_err());
    assert!(
        error_message.contains("does not yet support host function"),
        "error should report unsupported host function, got: {error_message}"
    );
    assert!(
        !error_message.contains("host import"),
        "error must not suggest that a host import lowering exists, got: {error_message}"
    );
}

#[test]
fn nameless_entry_function_retains_a_debug_name() {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, _types) = build_type_environment();
    let mut expressions = HirExpressionStore::default();
    expressions.freeze();

    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![],
            None,
        )),
    };
    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![],
        statements: vec![],
        terminator: HirTerminator::Return(HirValueRange::empty()),
    };
    let entry_path = path_fork
        .try_intern_portable_path("main.moth", &mut string_table)
        .expect("test path fits");
    let module = build_module(
        &mut path_fork,
        &mut string_table,
        expressions,
        vec![(function, entry_path, HirFunctionOrigin::EntryStart)],
        vec![block],
        FunctionId(0),
    );

    let lowered = lower_hir_to_wasm_lir(
        &module,
        &default_borrow_facts(),
        &default_numeric_proofs(),
        &WasmBackendRequest::default(),
        &string_table,
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("a nameless entry should lower");

    let entry = &lowered.lir_module.functions[0];
    assert_eq!(entry.origin, WasmLirFunctionOrigin::EntryStart);
    assert!(
        !entry.debug_name.is_empty(),
        "the nameless entry must retain a debug-only callable name"
    );
    assert!(
        !entry.blocks.is_empty(),
        "the nameless entry must lower an executable body"
    );
}
