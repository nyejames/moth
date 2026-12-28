//! Local binding, alias, and computed-place JavaScript emission tests.

use super::support::*;
use crate::compiler_frontend::builtins::casts::targets::BuiltinCastPolicyId;
use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::hir::blocks::HirBlock;
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::functions::{HirFunction, HirFunctionReturnContract};
use crate::compiler_frontend::hir::ids::{
    BlockId, FieldId, FunctionId, LocalId, RegionId, StructId,
};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{HirStatementKind, HirWriteTarget};
use crate::compiler_frontend::hir::structs::{HirField, HirStruct};
use crate::compiler_frontend::hir::terminators::HirTerminator;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_tests::integration_test_runner::assertions::{
    run_node_script_within, with_harness_workspace,
};
use std::time::Duration;

// Local binding and assignment tests [binding] [alias]
// ---------------------------------------------------------------------------

/// Verifies that defining a local with an integer creates a fresh value binding. [binding]
#[test]
fn value_definition_emits_fresh_binding() {
    let mut expressions = HirExpressionStore::default();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, types) = build_type_environment();

    let assign = statement(
        1,
        HirStatementKind::Write {
            target: HirWriteTarget::DefineLocal(LocalId(0)),
            value: i32_expression(42, types.i32, RegionId(0), &mut expressions),
        },
    );

    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![local(0, types.i32, RegionId(0))],
        statements: vec![assign],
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
        &[(LocalId(0), "count")],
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
    let count_name = expected_dev_local_name("count", 0);

    assert!(
        output.source.contains(&format!("let {count_name};")),
        "function setup must reserve the name before its dynamic definition"
    );
    assert!(
        !output
            .source
            .contains(&format!("let {count_name} = __moth_binding(undefined);")),
        "function setup must not allocate a placeholder binding before the definition"
    );
    assert!(
        output
            .source
            .contains(&format!("{count_name} = __moth_binding(42);")),
        "a local definition must wrap the produced value in a fresh binding"
    );
}

// Parameter normalization tests [binding]
// ---------------------------------------------------------------------------

/// Verifies that function parameters emit __moth_param_binding to normalize call arguments. [binding]
#[test]
fn function_parameters_emit_param_binding() {
    let expressions = HirExpressionStore::default();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, types) = build_type_environment();

    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![local(0, types.i32, RegionId(0))],
        statements: vec![],
        terminator: HirTerminator::Return(HirValueRange::empty()),
    };

    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![LocalId(0)],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![],
            None,
        )),
    };

    let module = build_module(
        expressions,
        &mut path_fork,
        &mut string_table,
        "takes_arg",
        vec![block],
        function,
        &[(LocalId(0), "arg")],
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
    let arg_name = expected_dev_local_name("arg", 0);

    assert!(
        output
            .source
            .contains(&format!("{arg_name} = __moth_param_binding({arg_name});")),
        "function parameters must be normalised through __moth_param_binding"
    );
}

// ---------------------------------------------------------------------------
// Borrow-assignment and alias behavior tests [alias]
// ---------------------------------------------------------------------------

/// Verifies that defining a local from a place creates a new alias binding. [alias]
#[test]
fn place_definition_emits_fresh_alias_binding() {
    let mut expressions = HirExpressionStore::default();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, types) = build_type_environment();

    let assign_source = statement(
        1,
        HirStatementKind::Write {
            target: HirWriteTarget::DefineLocal(LocalId(0)),
            value: i32_expression(42, types.i32, RegionId(0), &mut expressions),
        },
    );

    let assign_alias = statement(
        2,
        HirStatementKind::Write {
            target: HirWriteTarget::DefineLocal(LocalId(1)),
            value: expression(
                HirExpressionKind::Load(HirPlace::local(LocalId(0))),
                types.i32,
                RegionId(0),
                ValueKind::Place,
                &mut expressions,
            ),
        },
    );

    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![
            local(0, types.i32, RegionId(0)),
            local(1, types.i32, RegionId(0)),
        ],
        statements: vec![assign_source, assign_alias],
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
        &[(LocalId(0), "source"), (LocalId(1), "alias")],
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
    let alias_name = expected_dev_local_name("alias", 1);
    let source_name = expected_dev_local_name("source", 0);

    assert!(
        output.source.contains(&format!(
            "{alias_name} = __moth_alias_binding({source_name});"
        )),
        "a place-valued definition must create a fresh alias wrapper"
    );
}

/// Verifies that updating an existing local from a place uses borrow-assignment semantics. [alias]
#[test]
fn place_update_emits_assign_borrow() {
    let mut expressions = HirExpressionStore::default();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, types) = build_type_environment();

    let update = statement(
        1,
        HirStatementKind::Write {
            target: HirWriteTarget::AssignPlace(HirPlace::local(LocalId(1))),
            value: expression(
                HirExpressionKind::Load(HirPlace::local(LocalId(0))),
                types.i32,
                RegionId(0),
                ValueKind::Place,
                &mut expressions,
            ),
        },
    );
    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![
            local(0, types.i32, RegionId(0)),
            local(1, types.i32, RegionId(0)),
        ],
        statements: vec![update],
        terminator: HirTerminator::Return(HirValueRange::empty()),
    };
    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![LocalId(0), LocalId(1)],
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
        &[(LocalId(0), "source"), (LocalId(1), "target")],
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
    let target_name = expected_dev_local_name("target", 1);
    let source_name = expected_dev_local_name("source", 0);

    assert!(
        output.source.contains(&format!(
            "__moth_assign_borrow({target_name}, {source_name});"
        )),
        "a place-valued update must use the runtime's borrow assignment helper"
    );
}

/// Verifies that borrow-updating a slot from an alias resolving back to that slot is a no-op.
#[test]
fn place_update_from_alias_of_destination_does_not_create_cycle() {
    let mut expressions = HirExpressionStore::default();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, types) = build_type_environment();
    let define_alias = statement(
        1,
        HirStatementKind::Write {
            target: HirWriteTarget::DefineLocal(LocalId(1)),
            value: expression(
                HirExpressionKind::Load(HirPlace::local(LocalId(0))),
                types.i32,
                RegionId(0),
                ValueKind::Place,
                &mut expressions,
            ),
        },
    );
    let update_from_alias = statement(
        2,
        HirStatementKind::Write {
            target: HirWriteTarget::AssignPlace(HirPlace::local(LocalId(0))),
            value: expression(
                HirExpressionKind::Load(HirPlace::local(LocalId(1))),
                types.i32,
                RegionId(0),
                ValueKind::Place,
                &mut expressions,
            ),
        },
    );
    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![
            local(0, types.i32, RegionId(0)),
            local(1, types.i32, RegionId(0)),
        ],
        statements: vec![define_alias, update_from_alias],
        terminator: HirTerminator::Return(append_values(
            &[expression(
                HirExpressionKind::Load(HirPlace::local(LocalId(0))),
                types.i32,
                RegionId(0),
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
    let module = build_module(
        expressions,
        &mut path_fork,
        &mut string_table,
        "main",
        vec![block],
        function,
        &[(LocalId(0), "value"), (LocalId(1), "alias")],
    );
    let output = lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        default_config(),
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("same-binding place update should lower");
    let function_name = expected_dev_function_name("main", 0);
    let script = format!(
        "{}\nconst value = __moth_binding(42);\nconsole.log({function_name}(value));",
        output.source
    );
    let stdout = with_harness_workspace(|workspace| {
        let script_path = workspace.write("program.js", &script)?;
        let run = run_node_script_within(&script_path, workspace.path(), Duration::from_secs(2))?;
        Ok(run.stdout)
    })
    .expect("a self-resolving alias update must finish under the bounded Node harness");
    assert_eq!(stdout.trim(), "42");
}

/// Verifies that an alias local is read through __moth_read in a host io call. [binding]
#[test]
fn alias_local_read_emits_bs_read() {
    let mut expressions = HirExpressionStore::default();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, types) = build_type_environment();

    let io_id = crate::compiler_frontend::external_packages::ExternalFunctionId::IoLine;

    let assign_source = statement(
        1,
        HirStatementKind::Write {
            target: HirWriteTarget::DefineLocal(LocalId(0)),
            value: i32_expression(99, types.i32, RegionId(0), &mut expressions),
        },
    );

    let assign_alias = statement(
        2,
        HirStatementKind::Write {
            target: HirWriteTarget::DefineLocal(LocalId(1)),
            value: expression(
                HirExpressionKind::Load(HirPlace::local(LocalId(0))),
                types.i32,
                RegionId(0),
                ValueKind::Place,
                &mut expressions,
            ),
        },
    );

    let log_alias = statement(
        3,
        HirStatementKind::Call {
            target: CallTarget::External(io_id),
            args: append_values(
                &[expression(
                    HirExpressionKind::Load(HirPlace::local(LocalId(1))),
                    types.i32,
                    RegionId(0),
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
        region: RegionId(0),
        locals: vec![
            local(0, types.i32, RegionId(0)),
            local(1, types.i32, RegionId(0)),
        ],
        statements: vec![assign_source, assign_alias, log_alias],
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
        &[(LocalId(0), "source"), (LocalId(1), "alias")],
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
    let alias_name = expected_dev_local_name("alias", 1);

    assert!(
        output
            .source
            .contains(&format!("__moth_io_line(__moth_read({alias_name}))")),
        "reading an alias local in a host call must go through __moth_read"
    );
}

/// Verifies that updating an existing local with a value uses value-assignment semantics. [binding]
#[test]
fn value_update_emits_assign_value() {
    let mut expressions = HirExpressionStore::default();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, types) = build_type_environment();

    let assign = statement(
        1,
        HirStatementKind::Write {
            target: HirWriteTarget::AssignPlace(HirPlace::local(LocalId(0))),
            value: i32_expression(42, types.i32, RegionId(0), &mut expressions),
        },
    );

    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![local(0, types.i32, RegionId(0))],
        statements: vec![assign],
        terminator: HirTerminator::Return(HirValueRange::empty()),
    };

    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![LocalId(0)],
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
        &[(LocalId(0), "target")],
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
    let target_name = expected_dev_local_name("target", 0);

    assert!(
        output
            .source
            .contains(&format!("__moth_assign_value({target_name}, 42);")),
        "an explicit local update with an rvalue must use value-assignment semantics"
    );
}

// ---------------------------------------------------------------------------
// Computed-place tests [computed]
// ---------------------------------------------------------------------------

/// Verifies that assigning to a struct field emits __moth_write(__moth_field(...)). [computed]
#[test]
fn field_place_emits_bs_field() {
    let mut expressions = HirExpressionStore::default();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, types) = build_type_environment();

    let assign_to_field = statement(
        1,
        HirStatementKind::Write {
            target: HirWriteTarget::AssignPlace(
                HirPlace::local(LocalId(0))
                    .with_field(FieldId(0), &mut expressions, None)
                    .expect("test field projection should fit"),
            ),
            value: i32_expression(42, types.i32, RegionId(0), &mut expressions),
        },
    );

    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![local(0, types.i32, RegionId(0))],
        statements: vec![assign_to_field],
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
        &[(LocalId(0), "my_struct")],
    );

    // Register the struct and field so the field symbol map is populated.
    module.structs = vec![HirStruct {
        id: StructId(0),
        frontend_type_id: types.i32,
        fields: vec![HirField {
            id: FieldId(0),
            ty: types.i32,
        }],
    }];
    module.side_table.bind_field_name(
        FieldId(0),
        path_fork
            .try_intern_portable_path("x", &mut string_table)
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
    let struct_name = expected_dev_local_name("my_struct", 0);
    let field_name = expected_dev_field_name("x", 0);

    assert!(
        output.source.contains(&format!(
            "__moth_write(__moth_field({struct_name}, \"{field_name}\"), 42)"
        )),
        "field assignment must route through __moth_field and __moth_write"
    );
}

/// Verifies that assigning to a collection index emits __moth_write(__moth_index(...)). [computed]
#[test]
fn index_place_emits_bs_index() {
    let mut expressions = HirExpressionStore::default();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, types) = build_type_environment();

    let assign_to_index = statement(
        1,
        HirStatementKind::Write {
            target: HirWriteTarget::AssignPlace({
                // The only cast in this function is inside the assignment target.
                let character = expression(
                    HirExpressionKind::Char('\0'),
                    type_environment.builtins().char,
                    RegionId(0),
                    ValueKind::RValue,
                    &mut expressions,
                );
                let index = expression(
                    HirExpressionKind::Cast {
                        source: character,
                        policy: BuiltinCastPolicyId::CharToInt,
                    },
                    types.i32,
                    RegionId(0),
                    ValueKind::RValue,
                    &mut expressions,
                );
                HirPlace::local(LocalId(0))
                    .with_index(index, &mut expressions, None)
                    .expect("test index projection should fit")
            }),
            value: i32_expression(42, types.i32, RegionId(0), &mut expressions),
        },
    );

    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![local(0, types.i32, RegionId(0))],
        statements: vec![assign_to_index],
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
        &[(LocalId(0), "arr")],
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
    let array_name = expected_dev_local_name("arr", 0);

    assert!(output.source.contains("function __moth_cast_char_to_int("));
    assert!(
        output.source.contains(&format!(
            r#"__moth_write(__moth_index({array_name}, __moth_cast_char_to_int("\0")), 42)"#
        )),
        "index assignment must route through __moth_index and __moth_write"
    );
}

/// Verifies that reading a field place composes __moth_read with __moth_field. [computed]
#[test]
fn computed_place_read_composes_with_bs_read() {
    let mut expressions = HirExpressionStore::default();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, types) = build_type_environment();

    let io_id = crate::compiler_frontend::external_packages::ExternalFunctionId::IoLine;

    let log_field = statement(
        1,
        HirStatementKind::Call {
            target: CallTarget::External(io_id),
            args: {
                let field_place = HirPlace::local(LocalId(0))
                    .with_field(FieldId(0), &mut expressions, None)
                    .expect("test field projection should fit");
                let field_value = expression(
                    HirExpressionKind::Load(field_place),
                    types.i32,
                    RegionId(0),
                    ValueKind::RValue,
                    &mut expressions,
                );
                append_values(&[field_value], &mut expressions)
            },
            results: vec![],
        },
    );

    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![local(0, types.i32, RegionId(0))],
        statements: vec![log_field],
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
        &[(LocalId(0), "my_struct")],
    );

    module.structs = vec![HirStruct {
        id: StructId(0),
        frontend_type_id: types.i32,
        fields: vec![HirField {
            id: FieldId(0),
            ty: types.i32,
        }],
    }];
    module.side_table.bind_field_name(
        FieldId(0),
        path_fork
            .try_intern_portable_path("x", &mut string_table)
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
    let struct_name = expected_dev_local_name("my_struct", 0);
    let field_name = expected_dev_field_name("x", 0);

    assert!(
        output.source.contains(&format!(
            "__moth_read(__moth_field({struct_name}, \"{field_name}\"))"
        )),
        "field Load must compose __moth_read around __moth_field"
    );
}

// ---------------------------------------------------------------------------
// Projected place definition tests [computed] [alias]
// ---------------------------------------------------------------------------

/// One lowered definition of a local from a projected place.
struct ProjectedDefinitionLowering {
    source: String,
    alias_name: String,
    holder_name: String,
    field_names: Vec<String>,
}

/// Lowers a definition whose value is a projected place over one holder.
///
/// WHAT: `projected_fields` names the field chain; `None` lowers an index projection instead.
/// WHY: field, nested-field and index definitions share the module, symbol and field setup, and
///      one rooting rule must cover every projection shape.
fn lower_projected_definition(
    destination_type: impl FnOnce(&TypeIds) -> TypeId,
    projected_fields: Option<&[FieldId]>,
) -> ProjectedDefinitionLowering {
    let mut expressions = HirExpressionStore::default();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, types) = build_type_environment();

    let destination_type = destination_type(&types);
    let mut place = HirPlace::local(LocalId(0));
    match projected_fields {
        Some(fields) => {
            for field in fields {
                place = place
                    .with_field(*field, &mut expressions, None)
                    .expect("test field projection should fit");
            }
        }
        None => {
            let index = i32_expression(0, types.i32, RegionId(0), &mut expressions);
            place = place
                .with_index(index, &mut expressions, None)
                .expect("test index projection should fit");
        }
    }

    let assignment = statement(
        1,
        HirStatementKind::Write {
            target: HirWriteTarget::DefineLocal(LocalId(1)),
            value: expression(
                HirExpressionKind::Load(place),
                destination_type,
                RegionId(0),
                ValueKind::Place,
                &mut expressions,
            ),
        },
    );

    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![
            local(0, types.i32, RegionId(0)),
            local(1, destination_type, RegionId(0)),
        ],
        statements: vec![assignment],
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
        &[(LocalId(0), "holder"), (LocalId(1), "alias")],
    );

    if let Some(fields) = projected_fields {
        module.structs = vec![HirStruct {
            id: StructId(0),
            frontend_type_id: types.i32,
            fields: fields
                .iter()
                .map(|field| HirField {
                    id: *field,
                    ty: destination_type,
                })
                .collect(),
        }];
    }

    let mut field_names = Vec::new();
    for (index, field) in projected_fields.unwrap_or(&[]).iter().enumerate() {
        let leaf_name = format!("field{index}");
        module.side_table.bind_field_name(
            *field,
            path_fork
                .try_intern_portable_path(&leaf_name, &mut string_table)
                .expect("test path fits"),
        );
        field_names.push(expected_dev_field_name(&leaf_name, field.0));
    }

    let output = lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        default_config(),
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("JS lowering should succeed");

    ProjectedDefinitionLowering {
        source: output.source,
        alias_name: expected_dev_local_name("alias", 1),
        holder_name: expected_dev_local_name("holder", 0),
        field_names,
    }
}

/// Verifies that a projected field definition keeps a rooted computed alias. [computed]
#[test]
fn projected_field_definition_keeps_rooted_computed_alias() {
    let lowered = lower_projected_definition(|types| types.collection_i32, Some(&[FieldId(0)]));
    let field_name = &lowered.field_names[0];

    assert!(
        lowered.source.contains(&format!(
            "{} = __moth_alias_binding(__moth_field({}, \"{field_name}\"));",
            lowered.alias_name, lowered.holder_name
        )),
        "a projected definition must alias the computed place that captured its base storage"
    );
}

/// Verifies that a nested projection aliases the innermost captured field storage. [computed]
#[test]
fn nested_projected_definition_keeps_rooted_computed_alias() {
    let lowered = lower_projected_definition(
        |types| types.collection_i32,
        Some(&[FieldId(0), FieldId(1)]),
    );
    let outer_field = &lowered.field_names[0];
    let inner_field = &lowered.field_names[1];

    assert!(
        lowered.source.contains(&format!(
            "{} = __moth_alias_binding(__moth_field(__moth_field({}, \"{outer_field}\"), \"{inner_field}\"));",
            lowered.alias_name, lowered.holder_name
        )),
        "a nested projection must compose rooted field references to the innermost storage"
    );
}

/// Verifies that an index-projected definition keeps a rooted computed alias. [computed]
#[test]
fn index_projected_definition_keeps_rooted_computed_alias() {
    let lowered = lower_projected_definition(|types| types.collection_i32, None);

    assert!(
        lowered.source.contains(&format!(
            "{} = __moth_alias_binding(__moth_index({}, 0));",
            lowered.alias_name, lowered.holder_name
        )),
        "an index-projected definition must alias the computed element that captured its base"
    );
}
