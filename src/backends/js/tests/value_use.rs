//! Value-use lowering parity tests for the JavaScript backend.
//!
//! WHAT: verifies that HIR Load and Copy expressions lower correctly across all consumption
//! contexts after the value-use extraction.
//! WHY: the value-use helper is the single point of truth for Load/Copy ABI policy.

use super::support::*;
use crate::backends::js::JsEmitter;
use crate::compiler_frontend::analysis::borrow_checker::BorrowFacts;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::datatypes::ids::FunctionTypeKey;
use crate::compiler_frontend::hir::blocks::HirBlock;
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::functions::HirFunctionOrigin;
use crate::compiler_frontend::hir::functions::{HirFunction, HirFunctionReturnContract};
use crate::compiler_frontend::hir::ids::{
    BlockId, FieldId, FunctionId, LocalId, RegionId, StructId,
};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::regions::HirRegion;
use crate::compiler_frontend::hir::statements::{
    HirLocalDestination, HirStatementKind, HirWriteTarget,
};
use crate::compiler_frontend::hir::structs::{HirField, HirStruct};
use crate::compiler_frontend::hir::terminators::HirTerminator;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::tests::borrow_fixture_support::run_prepared_borrow_checker;
use crate::compiler_frontend::tests::hir_fixture_support::{
    PreparedHirFixture, insert_leading_comparison,
};

// Plain expression contexts [value_use]
// ---------------------------------------------------------------------------

/// Verifies that ordinary expression lowering reads loads and clones copies.
#[test]
fn plain_expression_load_and_copy_use_read_and_clone() {
    let mut expressions = HirExpressionStore::default();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, types) = build_type_environment();
    let region = RegionId(0);

    let load_statement = statement(
        1,
        HirStatementKind::Expr(expression(
            HirExpressionKind::Load(HirPlace::local(LocalId(0))),
            types.string,
            region,
            ValueKind::RValue,
            &mut expressions,
        )),
    );
    let copy_statement = statement(
        2,
        HirStatementKind::Expr(expression(
            HirExpressionKind::Copy(HirPlace::local(LocalId(1))),
            types.string,
            region,
            ValueKind::RValue,
            &mut expressions,
        )),
    );

    let block = HirBlock {
        id: BlockId(0),
        region,
        locals: vec![
            local(0, types.string, region),
            local(1, types.string, region),
        ],
        statements: vec![load_statement, copy_statement],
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
        expressions,
        &mut path_fork,
        &mut string_table,
        "main",
        vec![block],
        function,
        &[(LocalId(0), "loaded"), (LocalId(1), "copied")],
    );

    let output = lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        default_config(),
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("JS lowering should succeed");

    let loaded_name = expected_dev_local_name("loaded", 0);
    let copied_name = expected_dev_local_name("copied", 1);

    assert!(
        output
            .source
            .contains(&format!("__moth_read({loaded_name});")),
        "plain Load expressions must read the binding"
    );
    assert!(
        output
            .source
            .contains(&format!("__moth_clone_value(__moth_read({copied_name}));")),
        "plain Copy expressions must clone the value"
    );
}

// Assignment contexts [value_use]
// ---------------------------------------------------------------------------

/// Verifies that assigning Load and Copy to non-local places emits concrete values.
#[test]
fn load_and_copy_in_nonlocal_assignment_emit_concrete_values() {
    let mut expressions = HirExpressionStore::default();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, types) = build_type_environment();
    let region = RegionId(0);

    let assign_source = statement(
        1,
        HirStatementKind::Write {
            target: HirWriteTarget::DefineLocal(LocalId(0)),
            value: string_expression("hello", types.string, region, &mut expressions),
        },
    );

    let copy_to_field = statement(
        2,
        HirStatementKind::Write {
            target: HirWriteTarget::AssignPlace(
                HirPlace::local(LocalId(0))
                    .with_field(FieldId(0), &mut expressions, None)
                    .expect("test field projection should fit"),
            ),
            value: expression(
                HirExpressionKind::Copy(HirPlace::local(LocalId(1))),
                types.string,
                region,
                ValueKind::RValue,
                &mut expressions,
            ),
        },
    );

    let load_to_field = statement(
        3,
        HirStatementKind::Write {
            target: HirWriteTarget::AssignPlace(
                HirPlace::local(LocalId(0))
                    .with_field(FieldId(1), &mut expressions, None)
                    .expect("test field projection should fit"),
            ),
            value: expression(
                HirExpressionKind::Load(HirPlace::local(LocalId(2))),
                types.string,
                region,
                ValueKind::RValue,
                &mut expressions,
            ),
        },
    );

    let block = HirBlock {
        id: BlockId(0),
        region,
        locals: vec![
            local(0, types.string, region),
            local(1, types.string, region),
            local(2, types.string, region),
        ],
        statements: vec![assign_source, copy_to_field, load_to_field],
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

    let mut module = build_module(
        expressions,
        &mut path_fork,
        &mut string_table,
        "main",
        vec![block],
        function,
        &[
            (LocalId(0), "target"),
            (LocalId(1), "copy_source"),
            (LocalId(2), "load_source"),
        ],
    );

    module.structs = vec![HirStruct {
        id: StructId(0),
        frontend_type_id: types.string,
        fields: vec![
            HirField {
                id: FieldId(0),
                ty: types.string,
            },
            HirField {
                id: FieldId(1),
                ty: types.string,
            },
        ],
    }];
    module.side_table.bind_field_name(
        FieldId(0),
        path_fork
            .try_intern_portable_path("copy_field", &mut string_table)
            .expect("test path fits"),
    );
    module.side_table.bind_field_name(
        FieldId(1),
        path_fork
            .try_intern_portable_path("load_field", &mut string_table)
            .expect("test path fits"),
    );

    let output = lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        default_config(),
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("JS lowering should succeed");

    let copy_source_name = expected_dev_local_name("copy_source", 1);
    let load_source_name = expected_dev_local_name("load_source", 2);
    let copy_field_name = expected_dev_field_name("copy_field", 0);
    let load_field_name = expected_dev_field_name("load_field", 1);
    let target_name = expected_dev_local_name("target", 0);

    assert!(
        output.source.contains(&format!(
            "__moth_write(__moth_field({target_name}, \"{copy_field_name}\"), __moth_retained_text(__moth_clone_value(__moth_read({copy_source_name}))))"
        )),
        "Copy must make the retained edge independent of the source"
    );
    assert!(
        output.source.contains(&format!(
            "__moth_write(__moth_field({target_name}, \"{load_field_name}\"), __moth_retain_text_place({load_source_name}))"
        )),
        "Load must retain the source referent at the destination"
    );
}

// Moth call arguments [value_use]
// ---------------------------------------------------------------------------

/// Verifies that Moth call arguments use value-kind metadata for place and rvalue loads.
#[test]
fn load_and_copy_in_moth_call_arguments_use_reference_abi() {
    let mut expressions = HirExpressionStore::default();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, types) = build_type_environment();
    let region = RegionId(0);

    let callee_block = HirBlock {
        id: BlockId(0),
        region,
        locals: vec![
            local(0, types.i32, region),
            local(2, types.i32, region),
            local(3, types.i32, region),
        ],
        statements: vec![],
        terminator: HirTerminator::Return(append_values(
            &[i32_expression(42, types.i32, region, &mut expressions)],
            &mut expressions,
        )),
    };
    let callee = HirFunction {
        id: FunctionId(1),
        entry: BlockId(0),
        params: vec![LocalId(0), LocalId(2), LocalId(3)],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![types.i32],
            None,
        )),
    };

    let call_stmt = statement(
        1,
        HirStatementKind::Call {
            target: CallTarget::Local(FunctionId(1)),
            args: append_values(
                &[
                    expression(
                        HirExpressionKind::Copy(HirPlace::local(LocalId(0))),
                        types.i32,
                        region,
                        ValueKind::RValue,
                        &mut expressions,
                    ),
                    expression(
                        HirExpressionKind::Load(HirPlace::local(LocalId(2))),
                        types.i32,
                        region,
                        ValueKind::Place,
                        &mut expressions,
                    ),
                    expression(
                        HirExpressionKind::Load(HirPlace::local(LocalId(2))),
                        types.i32,
                        region,
                        ValueKind::RValue,
                        &mut expressions,
                    ),
                ],
                &mut expressions,
            ),
            results: vec![HirLocalDestination::Define(LocalId(1))],
        },
    );

    let caller_block = HirBlock {
        id: BlockId(1),
        region,
        locals: vec![
            local(0, types.i32, region),
            local(1, types.i32, region),
            local(2, types.i32, region),
        ],
        statements: vec![call_stmt],
        terminator: HirTerminator::Return(append_values(
            &[i32_expression(0, types.i32, region, &mut expressions)],
            &mut expressions,
        )),
    };
    let caller = HirFunction {
        id: FunctionId(0),
        entry: BlockId(1),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![types.i32],
            None,
        )),
    };

    let mut module = HirModule::new();
    expressions.freeze();
    module.expressions = expressions;
    module.blocks = vec![callee_block, caller_block];
    module.functions = vec![caller, callee];
    module.start_function = Some(FunctionId(0));
    module.regions = vec![HirRegion::lexical(RegionId(0), None)];
    module.side_table.bind_function_name(
        FunctionId(0),
        path_fork
            .try_intern_portable_path("main", &mut string_table)
            .expect("test path fits"),
    );
    module.side_table.bind_function_name(
        FunctionId(1),
        path_fork
            .try_intern_portable_path("callee", &mut string_table)
            .expect("test path fits"),
    );
    module.side_table.bind_local_name(
        LocalId(0),
        path_fork
            .try_intern_portable_path("copy_source", &mut string_table)
            .expect("test path fits"),
    );
    module.side_table.bind_local_name(
        LocalId(1),
        path_fork
            .try_intern_portable_path("result", &mut string_table)
            .expect("test path fits"),
    );
    module.side_table.bind_local_name(
        LocalId(2),
        path_fork
            .try_intern_portable_path("load_source", &mut string_table)
            .expect("test path fits"),
    );
    module.side_table.bind_local_name(
        LocalId(3),
        path_fork
            .try_intern_portable_path("rvalue_parameter", &mut string_table)
            .expect("test path fits"),
    );
    module
        .function_origins
        .insert(FunctionId(0), HirFunctionOrigin::Normal);
    module
        .function_origins
        .insert(FunctionId(1), HirFunctionOrigin::Normal);

    let output = lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        default_config(),
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("JS lowering should succeed");

    let copy_source_name = expected_dev_local_name("copy_source", 0);
    let load_source_name = expected_dev_local_name("load_source", 2);
    let callee_name = expected_dev_function_name("callee", 1);

    assert!(
        output.source.contains(&format!(
            "{callee_name}(__moth_binding(__moth_clone_value(__moth_read({copy_source_name}))), {load_source_name}, __moth_binding(__moth_read({load_source_name})))"
        )),
        "Moth calls must pass a Place load as a ref and wrap an RValue load after reading it"
    );
}

#[test]
fn closure_capture_storage_keeps_shared_text_and_leaves_copies_compact() {
    let mut expressions = HirExpressionStore::default();
    let (mut type_environment, types) = build_type_environment();
    let region = RegionId(0);
    let source = LocalId(0);
    let shared = LocalId(1);
    let independent = LocalId(2);
    let callback = FunctionId(1);
    let return_shape = CallableReturnShape::from_slots([], None);
    let callback_type = type_environment.intern_function(FunctionTypeKey {
        parameters: Box::new([]),
        return_contract: return_shape.clone().into(),
    });
    let source_place = HirPlace::local(source);
    let shared_value = expression(
        HirExpressionKind::Load(source_place),
        types.string,
        region,
        ValueKind::Place,
        &mut expressions,
    );
    let independent_value = expression(
        HirExpressionKind::Copy(source_place),
        types.string,
        region,
        ValueKind::RValue,
        &mut expressions,
    );
    let capture_loads = [source, shared, independent].map(|local| {
        expression(
            HirExpressionKind::Load(HirPlace::local(local)),
            types.string,
            region,
            ValueKind::RValue,
            &mut expressions,
        )
    });
    let captures = append_values(&capture_loads, &mut expressions);
    let closure = expression(
        HirExpressionKind::Closure {
            body: callback,
            captures,
            exclusive: 0,
            edits_text: 0,
        },
        callback_type,
        region,
        ValueKind::RValue,
        &mut expressions,
    );

    let mut module = HirModule::new();
    expressions.freeze();
    module.expressions = expressions;
    module.blocks = vec![
        HirBlock {
            id: BlockId(0),
            region,
            locals: (0..3)
                .map(|id| {
                    let mut binding = local(id, types.string, region);
                    binding.mutable = false;
                    binding
                })
                .collect(),
            statements: vec![
                statement(
                    0,
                    HirStatementKind::Write {
                        target: HirWriteTarget::DefineLocal(shared),
                        value: shared_value,
                    },
                ),
                statement(
                    1,
                    HirStatementKind::Write {
                        target: HirWriteTarget::DefineLocal(independent),
                        value: independent_value,
                    },
                ),
                statement(2, HirStatementKind::Expr(closure)),
            ],
            terminator: HirTerminator::Return(HirValueRange::empty()),
        },
        HirBlock {
            id: BlockId(1),
            region,
            locals: (3..6).map(|id| local(id, types.string, region)).collect(),
            statements: vec![],
            terminator: HirTerminator::Return(HirValueRange::empty()),
        },
    ];
    let return_contract = HirFunctionReturnContract::Returns(return_shape);
    module.functions = vec![
        HirFunction {
            id: FunctionId(0),
            entry: BlockId(0),
            params: vec![source],
            return_contract: return_contract.clone(),
        },
        HirFunction {
            id: callback,
            entry: BlockId(1),
            params: vec![LocalId(3), LocalId(4), LocalId(5)],
            return_contract,
        },
    ];
    let numeric_proofs = NumericProofs::default();
    let string_table = StringTable::new();
    let path_table = PathInternerFork::empty().snapshot_table();
    let mut emitter = JsEmitter::new(
        &module,
        &numeric_proofs,
        &string_table,
        &path_table,
        default_config(),
        &type_environment,
    );
    emitter.text_storage = emitter
        .collect_text_storage(&module.functions[0], &[BlockId(0)], &[BlockId(0)])
        .expect("closure capture storage should plan successfully");

    assert_eq!(
        emitter.text_parameter_binding(source),
        "__moth_retain_text_parameter",
        "capturing two aliases must retain their common text before making separate arguments"
    );
    assert_eq!(
        emitter.storage_binding(independent),
        "__moth_binding",
        "an independent copy captured alongside its source must stay compact"
    );
}

/// `return left, right` after a comparison that reads both returned values.
fn compared_two_slot_return() -> (PreparedHirFixture, HirFunction) {
    let (mut fixture, pair) = two_slot_return("return left, right");
    let HirTerminator::Return(slots) = fixture.hir.blocks[pair.entry.0 as usize].terminator else {
        panic!("pair returns from its entry block");
    };
    let second = fixture.hir.expressions.values(slots)[1];
    insert_leading_comparison(&mut fixture.hir, pair.entry, pair.params[0], second);
    (fixture, pair)
}

fn two_slot_return(body: &str) -> (PreparedHirFixture, HirFunction) {
    let fixture = PreparedHirFixture::new(&format!(
        "identity {{text String  -> String:\n    return text\n}}\n\
         pair {{left String, right String  -> String, String:\n    {body}\n}}\n"
    ));
    let pair = fixture
        .hir
        .functions
        .iter()
        .find(|function| function.params.len() == 2)
        .expect("pair has two parameters")
        .clone();
    (fixture, pair)
}

/// How `pair` binds its first parameter under these borrow facts.
fn first_parameter_binding(
    fixture: &PreparedHirFixture,
    pair: &HirFunction,
    facts: &BorrowFacts,
) -> Result<&'static str, InfrastructureFailure> {
    let numeric_proofs = NumericProofs::default();
    let path_table = fixture.paths.snapshot_table();
    let mut emitter = JsEmitter::new(
        &fixture.hir,
        &numeric_proofs,
        &fixture.strings,
        &path_table,
        default_config().with_borrow_facts(facts),
        &fixture.hir.type_environment,
    );
    emitter.text_storage = emitter.collect_text_storage(pair, &[pair.entry], &[pair.entry])?;
    Ok(emitter.text_parameter_binding(pair.params[0]))
}

#[test]
fn a_two_slot_return_shares_text_only_when_its_own_slots_do() {
    let (fixture, pair) = compared_two_slot_return();
    let report = run_prepared_borrow_checker(&fixture).expect("the returns are legal");
    assert_eq!(
        first_parameter_binding(&fixture, &pair, &report.analysis).unwrap(),
        "__moth_param_binding",
        "the comparison reads both slots, but the return shares nothing"
    );

    // Only the return's own facts show that `other` is still `left`.
    let (fixture, pair) = two_slot_return("other = identity(left)\n    return left, other");
    let mut report = run_prepared_borrow_checker(&fixture).expect("the returns are legal");
    assert_eq!(
        first_parameter_binding(&fixture, &pair, &report.analysis).unwrap(),
        "__moth_retain_text_parameter"
    );
    report.analysis.terminator_facts.remove(&pair.entry);
    assert_eq!(
        first_parameter_binding(&fixture, &pair, &report.analysis).unwrap(),
        "__moth_param_binding"
    );
}

#[test]
fn a_checked_return_without_slot_facts_is_an_internal_error() {
    let (fixture, pair) = compared_two_slot_return();
    let mut report = run_prepared_borrow_checker(&fixture).expect("the returns are legal");
    report
        .analysis
        .terminator_facts
        .get_mut(&pair.entry)
        .expect("the return was checked")
        .values = Default::default();
    assert!(first_parameter_binding(&fixture, &pair, &report.analysis).is_err());
}

// Host call arguments [value_use]
// ---------------------------------------------------------------------------

/// Verifies that host calls receive raw values for both Load and Copy.
#[test]
fn load_and_copy_in_host_call_arguments_emit_raw_values() {
    let mut expressions = HirExpressionStore::default();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, types) = build_type_environment();
    let region = RegionId(0);

    let io_id = crate::compiler_frontend::external_packages::ExternalFunctionId::IoLine;

    let load_call = statement(
        1,
        HirStatementKind::Call {
            target: CallTarget::External(io_id),
            args: append_values(
                &[expression(
                    HirExpressionKind::Load(HirPlace::local(LocalId(0))),
                    types.string,
                    region,
                    ValueKind::RValue,
                    &mut expressions,
                )],
                &mut expressions,
            ),
            results: vec![],
        },
    );

    let copy_call = statement(
        2,
        HirStatementKind::Call {
            target: CallTarget::External(io_id),
            args: append_values(
                &[expression(
                    HirExpressionKind::Copy(HirPlace::local(LocalId(1))),
                    types.string,
                    region,
                    ValueKind::RValue,
                    &mut expressions,
                )],
                &mut expressions,
            ),
            results: vec![],
        },
    );

    let block = HirBlock {
        id: BlockId(0),
        region,
        locals: vec![
            local(0, types.string, region),
            local(1, types.string, region),
        ],
        statements: vec![load_call, copy_call],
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
        expressions,
        &mut path_fork,
        &mut string_table,
        "main",
        vec![block],
        function,
        &[(LocalId(0), "loaded"), (LocalId(1), "copied")],
    );

    let output = lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        default_config(),
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("JS lowering should succeed");

    let loaded_name = expected_dev_local_name("loaded", 0);
    let copied_name = expected_dev_local_name("copied", 1);

    assert!(
        output
            .source
            .contains(&format!("__moth_io_line(__moth_read({loaded_name}))")),
        "Load in host call argument must read the raw JS value"
    );
    assert!(
        output.source.contains(&format!(
            "__moth_io_line(__moth_clone_value(__moth_read({copied_name})))"
        )),
        "Copy in host call argument must emit __moth_clone_value(__moth_read(...))"
    );
}

// Return value handling [value_use]
// ---------------------------------------------------------------------------

/// Verifies that returning a Load reads the raw value without cloning or returning a place ref.
#[test]
fn load_in_return_reads_value_without_cloning() {
    let mut expressions = HirExpressionStore::default();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, types) = build_type_environment();
    let region = RegionId(0);

    let block = HirBlock {
        id: BlockId(0),
        region,
        locals: vec![local(0, types.i32, region)],
        statements: vec![],
        terminator: HirTerminator::Return(append_values(
            &[expression(
                HirExpressionKind::Load(HirPlace::local(LocalId(0))),
                types.i32,
                region,
                ValueKind::RValue,
                &mut expressions,
            )],
            &mut expressions,
        )),
    };

    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![LocalId(0)],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![types.i32],
            None,
        )),
    };

    let mut module = HirModule::new();
    expressions.freeze();
    module.expressions = expressions;
    module.blocks = vec![block];
    module.functions = vec![function];
    module.start_function = Some(FunctionId(0));
    module.regions = vec![HirRegion::lexical(RegionId(0), None)];
    module.side_table.bind_function_name(
        FunctionId(0),
        path_fork
            .try_intern_portable_path("identity", &mut string_table)
            .expect("test path fits"),
    );
    module.side_table.bind_local_name(
        LocalId(0),
        path_fork
            .try_intern_portable_path("value", &mut string_table)
            .expect("test path fits"),
    );
    module
        .function_origins
        .insert(FunctionId(0), HirFunctionOrigin::Normal);

    let output = lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        default_config(),
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("JS lowering should succeed");

    let param_name = expected_dev_local_name("value", 0);

    assert!(
        output
            .source
            .contains(&format!("return __moth_read({param_name});")),
        "Load in return value must read the raw value without cloning"
    );

    assert!(
        !output.source.contains(&format!(
            "return __moth_clone_value(__moth_read({param_name}));"
        )),
        "Load in return value must not clone the read value"
    );

    assert!(
        !output.source.contains(&format!("return {param_name};")),
        "Load in return value must not return a bare binding reference"
    );
}

/// Verifies that returning a Copy clones the value even in alias-returning context.
#[test]
fn copy_in_return_value_emits_clone_value() {
    let mut expressions = HirExpressionStore::default();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, types) = build_type_environment();
    let region = RegionId(0);

    let block = HirBlock {
        id: BlockId(0),
        region,
        locals: vec![local(0, types.i32, region)],
        statements: vec![],
        terminator: HirTerminator::Return(append_values(
            &[expression(
                HirExpressionKind::Copy(HirPlace::local(LocalId(0))),
                types.i32,
                region,
                ValueKind::RValue,
                &mut expressions,
            )],
            &mut expressions,
        )),
    };

    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![LocalId(0)],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![types.i32],
            None,
        )),
    };

    let mut module = HirModule::new();
    expressions.freeze();
    module.expressions = expressions;
    module.blocks = vec![block];
    module.functions = vec![function];
    module.start_function = Some(FunctionId(0));
    module.regions = vec![HirRegion::lexical(RegionId(0), None)];
    module.side_table.bind_function_name(
        FunctionId(0),
        path_fork
            .try_intern_portable_path("clone_return", &mut string_table)
            .expect("test path fits"),
    );
    module.side_table.bind_local_name(
        LocalId(0),
        path_fork
            .try_intern_portable_path("value", &mut string_table)
            .expect("test path fits"),
    );
    module
        .function_origins
        .insert(FunctionId(0), HirFunctionOrigin::Normal);

    let output = lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        default_config(),
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("JS lowering should succeed");

    let param_name = expected_dev_local_name("value", 0);

    assert!(
        output.source.contains(&format!(
            "return __moth_clone_value(__moth_read({param_name}));"
        )),
        "Copy in return value must emit __moth_clone_value(__moth_read(...))"
    );
}

/// Verifies that each native success slot applies return-value handling at the JS ABI boundary.
#[test]
fn multiple_returns_preserve_return_value_handling_per_slot() {
    let mut expressions = HirExpressionStore::default();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, types) = build_type_environment();
    let region = RegionId(0);

    let return_values = [
        expression(
            HirExpressionKind::Load(HirPlace::local(LocalId(0))),
            types.i32,
            region,
            ValueKind::RValue,
            &mut expressions,
        ),
        expression(
            HirExpressionKind::Copy(HirPlace::local(LocalId(1))),
            types.string,
            region,
            ValueKind::RValue,
            &mut expressions,
        ),
    ];

    let block = HirBlock {
        id: BlockId(0),
        region,
        locals: vec![local(0, types.i32, region), local(1, types.string, region)],
        statements: vec![],
        terminator: HirTerminator::Return(append_values(&return_values, &mut expressions)),
    };

    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![LocalId(0), LocalId(1)],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![types.i32, types.string],
            None,
        )),
    };

    let mut module = HirModule::new();
    expressions.freeze();
    module.expressions = expressions;
    module.blocks = vec![block];
    module.functions = vec![function];
    module.start_function = Some(FunctionId(0));
    module.regions = vec![HirRegion::lexical(RegionId(0), None)];
    module.side_table.bind_function_name(
        FunctionId(0),
        path_fork
            .try_intern_portable_path("pair", &mut string_table)
            .expect("test path fits"),
    );
    module.side_table.bind_local_name(
        LocalId(0),
        path_fork
            .try_intern_portable_path("first", &mut string_table)
            .expect("test path fits"),
    );
    module.side_table.bind_local_name(
        LocalId(1),
        path_fork
            .try_intern_portable_path("second", &mut string_table)
            .expect("test path fits"),
    );
    module
        .function_origins
        .insert(FunctionId(0), HirFunctionOrigin::Normal);

    let output = lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        default_config(),
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("JS lowering should succeed");

    let first_name = expected_dev_local_name("first", 0);
    let second_name = expected_dev_local_name("second", 1);

    assert!(
        output.source.contains(&format!(
            "return [__moth_read({first_name}), __moth_clone_value(__moth_read({second_name}))];"
        )),
        "multiple returns must read Load slots and clone Copy slots at the ABI boundary"
    );
}
