//! Choice construction and match lowering tests for JavaScript output.

use super::support::*;
use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::datatypes::definitions::CustomVariantDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::hir::blocks::HirBlock;
use crate::compiler_frontend::hir::expressions::{
    HirExpressionKind, HirVariantCarrier, HirVariantField, ValueKind,
};
use crate::compiler_frontend::hir::functions::{HirFunction, HirFunctionReturnContract};
use crate::compiler_frontend::hir::ids::{
    BlockId, ChoiceId, FieldId, FunctionId, LocalId, RegionId,
};
use crate::compiler_frontend::hir::module::{
    HirChoiceCommonField, HirChoiceField, HirChoiceVariant, HirModule,
};
use crate::compiler_frontend::hir::operators::HirBinOp;
use crate::compiler_frontend::hir::patterns::{HirMatchArm, HirPattern, HirRelationalPatternOp};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{HirStatementKind, HirWriteTarget};
use crate::compiler_frontend::hir::terminators::HirTerminator;

// Choice lowering contract tests [choice]
// ---------------------------------------------------------------------------

fn configure_choice_layout(
    module: &mut HirModule,
    string_table: &mut StringTable,
    type_environment: &mut TypeEnvironment,
    choice_type: crate::compiler_frontend::datatypes::ids::TypeId,
) {
    module.choices[0].frontend_type_id = choice_type;
    module.choices[0].variants = ["zero", "one", "two"]
        .into_iter()
        .map(|name| HirChoiceVariant {
            name: string_table.intern(name),
            fields: vec![],
        })
        .collect();
    type_environment.update_nominal_members(
        choice_type,
        Box::new([]),
        module.choices[0]
            .variants
            .iter()
            .enumerate()
            .map(|(tag, variant)| CustomVariantDefinition {
                name: variant.name,
                tag,
                payload: Box::new([]),
                span: None,
            })
            .collect(),
    );
}

fn choice_construct(
    variant_index: usize,
    choice_type: crate::compiler_frontend::datatypes::ids::TypeId,
    region: RegionId,
    expressions: &mut HirExpressionStore,
) -> crate::compiler_frontend::hir::ids::HirValueId {
    expression(
        HirExpressionKind::VariantConstruct {
            carrier: HirVariantCarrier::Choice {
                choice_id: ChoiceId(0),
            },
            variant_index,
            fields: append_variant_fields(&[], expressions),
        },
        choice_type,
        region,
        ValueKind::Const,
        expressions,
    )
}

#[test]
fn mixed_choice_fields_use_safe_keys_for_places_payloads_copy_and_equality() {
    let mut expressions = HirExpressionStore::default();
    let mut paths = PathInternerFork::empty();
    let mut strings = StringTable::new();
    let (mut types_env, types) = build_type_environment();
    let region = RegionId(0);
    let names = ["tag", "value", "__proto__"].map(|name| strings.intern(name));
    let values =
        [10, 20, 30].map(|value| i32_expression(value, types.i32, region, &mut expressions));
    // HIR retains authored order even when a payload argument precedes common arguments.
    let fields = [2, 0, 1]
        .into_iter()
        .map(|index| HirVariantField {
            name: Some(names[index]),
            value: values[index],
        })
        .collect::<Vec<_>>();
    let construct = expression(
        HirExpressionKind::VariantConstruct {
            carrier: HirVariantCarrier::Choice {
                choice_id: ChoiceId(0),
            },
            variant_index: 0,
            fields: append_variant_fields(&fields, &mut expressions),
        },
        types.choice_unit,
        region,
        ValueKind::RValue,
        &mut expressions,
    );
    let common_place = HirPlace::local(LocalId(0))
        .with_field(FieldId(0), &mut expressions, None)
        .expect("field projection fits");
    let common_read = expression(
        HirExpressionKind::Load(common_place),
        types.i32,
        region,
        ValueKind::RValue,
        &mut expressions,
    );
    let choice_read = expression(
        HirExpressionKind::Load(HirPlace::local(LocalId(0))),
        types.choice_unit,
        region,
        ValueKind::RValue,
        &mut expressions,
    );
    let payload = expression(
        HirExpressionKind::VariantPayloadGet {
            carrier: HirVariantCarrier::Choice {
                choice_id: ChoiceId(0),
            },
            source: choice_read,
            variant_index: 0,
            field_index: 0,
        },
        types.i32,
        region,
        ValueKind::RValue,
        &mut expressions,
    );
    let equal = expression(
        HirExpressionKind::BinOp {
            left: choice_read,
            op: HirBinOp::Eq,
            right: choice_read,
        },
        types.boolean,
        region,
        ValueKind::RValue,
        &mut expressions,
    );
    let updated = i32_expression(42, types.i32, region, &mut expressions);
    let returns = append_values(
        &[common_read, payload, equal, choice_read],
        &mut expressions,
    );
    let block = HirBlock {
        id: BlockId(0),
        region,
        locals: vec![local(0, types.choice_unit, region)],
        statements: vec![
            statement(
                1,
                HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(LocalId(0)),
                    value: construct,
                },
            ),
            statement(
                2,
                HirStatementKind::Write {
                    target: HirWriteTarget::AssignPlace(common_place),
                    value: updated,
                },
            ),
        ],
        terminator: HirTerminator::Return(returns),
    };
    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![types.i32, types.i32, types.boolean, types.choice_unit],
            None,
        )),
    };
    let mut module = build_module(
        expressions,
        &mut paths,
        &mut strings,
        "main",
        vec![block],
        function,
        &[(LocalId(0), "choice")],
    );
    configure_choice_layout(&mut module, &mut strings, &mut types_env, types.choice_unit);
    module.choices[0].common_fields = vec![
        HirChoiceCommonField {
            id: FieldId(0),
            name: names[0],
            ty: types.i32,
        },
        HirChoiceCommonField {
            id: FieldId(1),
            name: names[1],
            ty: types.i32,
        },
    ];
    module.choices[0].variants[0].fields = vec![HirChoiceField {
        name: names[2],
        ty: types.i32,
    }];
    for (index, name) in ["tag", "value"].into_iter().enumerate() {
        let path = paths
            .try_intern_portable_path(name, &mut strings)
            .expect("path fits");
        module
            .side_table
            .bind_field_name(FieldId(index as u32), path);
    }
    for pretty in [true, false] {
        let mut config = default_config();
        config.pretty = pretty;
        let output = lower_hir_to_js(
            &module,
            &NumericProofs::default(),
            &strings,
            config,
            &types_env,
            &paths.snapshot_table(),
        )
        .expect("choice lowering succeeds");
        let function = &output.function_name_by_id[&FunctionId(0)];
        let key = crate::backends::js::symbols::build_field_symbol_raw("__proto__", !pretty);
        let key = crate::backends::js::js_expr::escape_js_string(&key);
        let script = format!(
            r#"{}
const [common, payload, equal, original] = {}();
const copy = __moth_clone_value(original);
const initiallyEqual = __moth_choice_eq(original, copy);
copy[{}] = 99;
console.log(common, payload, equal, initiallyEqual, __moth_choice_eq(original, copy), original[{}], copy[{}]);
const nested = {{ child: {{ inner: {{ tag: "some", value: {{ count: 4 }} }} }} }};
const same = __moth_clone_value(nested);
const nestedEqual = __moth_choice_eq(nested, same);
same.child.inner.value.count = 5;
console.log(nestedEqual, __moth_choice_eq(nested, same), nested.child.inner.value.count);
const special = JSON.parse('{{"__proto__": {{"value": 7}}}}');
const specialCopy = __moth_clone_value(special);
specialCopy["__proto__"].value = 8;
console.log(Object.hasOwn(specialCopy, "__proto__"), special["__proto__"].value, specialCopy["__proto__"].value);
"#,
            output.source, function, key, key, key
        );
        assert_eq!(
            run_javascript(&script).trim(),
            "42 30 true true false 30 99\ntrue false 4\ntrue 7 8"
        );
    }
}

#[test]
fn field_only_custom_values_compare_nested_contents() {
    let mut expressions = HirExpressionStore::default();
    let (type_environment, types) = build_type_environment();
    let region = RegionId(0);
    let left = expression(
        HirExpressionKind::Load(HirPlace::local(LocalId(0))),
        types.error,
        region,
        ValueKind::RValue,
        &mut expressions,
    );
    let right = expression(
        HirExpressionKind::Load(HirPlace::local(LocalId(1))),
        types.error,
        region,
        ValueKind::RValue,
        &mut expressions,
    );
    let equality = expression(
        HirExpressionKind::BinOp {
            left,
            op: HirBinOp::Eq,
            right,
        },
        types.boolean,
        region,
        ValueKind::RValue,
        &mut expressions,
    );
    let block = HirBlock {
        id: BlockId(0),
        region,
        locals: vec![local(0, types.error, region), local(1, types.error, region)],
        statements: vec![],
        terminator: HirTerminator::Return(append_values(&[equality], &mut expressions)),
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
    let output = lower_single_entry_module(type_environment, expressions, block, function);
    let function = &output.function_name_by_id[&FunctionId(0)];
    let script = format!(
        r#"{}
const a = {{ nested: {{ count: 3 }}, optional: {{ tag: "some", value: {{ x: 2 }} }} }};
const b = {{ nested: {{ count: 3 }}, optional: {{ tag: "some", value: {{ x: 2 }} }} }};
const c = {{ nested: {{ count: 3 }}, optional: {{ tag: "none" }} }};
console.log({}(a, b), {}(a, c));
let left = {{ value: 1 }}, right = {{ value: 1 }}, different = {{ value: 2 }};
for (let i = 0; i < 32; i++) {{
    left = {{ first: left, second: left }};
    right = {{ first: right, second: right }};
    different = {{ first: different, second: different }};
}}
const nan = {{ value: NaN }};
console.log(__moth_choice_eq(left, right), __moth_choice_eq(left, different), __moth_choice_eq(nan, nan), __moth_choice_eq({{ a: nan, b: nan }}, {{ a: nan, b: nan }}));
"#,
        output.source, function, function
    );
    assert_eq!(
        run_javascript(&script).trim(),
        "true false\ntrue false false false"
    );
}

fn choice_pattern(variant_index: usize) -> HirPattern {
    HirPattern::ChoiceVariant {
        choice_id: ChoiceId(0),
        variant_index,
    }
}

/// Verifies that choice variant construction emits a tagged carrier object.
#[test]
fn choice_variant_construction_emits_tagged_carrier() {
    let mut expressions = HirExpressionStore::default();
    let mut path_fork = PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let (mut type_environment, types) = build_type_environment();

    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![local(0, types.choice_unit, RegionId(0))],
        statements: vec![statement(
            1,
            HirStatementKind::Write {
                target: HirWriteTarget::DefineLocal(LocalId(0)),
                value: choice_construct(2, types.choice_unit, RegionId(0), &mut expressions),
            },
        )],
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
        &[(LocalId(0), "status")],
    );
    configure_choice_layout(
        &mut module,
        &mut string_table,
        &mut type_environment,
        types.choice_unit,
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

    assert!(
        output
            .source
            .contains("moth_status_l0 = __moth_binding({ tag: 2 });"),
        "choice variant definition must create a fresh value-backed binding"
    );
}

/// Verifies that choice match lowers to structured if with tagged choice variants.
#[test]
fn choice_match_lowers_to_structured_if_with_choice_tags() {
    let mut expressions = HirExpressionStore::default();
    let mut path_fork = PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let (mut type_environment, types) = build_type_environment();

    let blocks = vec![
        HirBlock {
            id: BlockId(0),
            region: RegionId(0),
            locals: vec![local(0, types.choice_unit, RegionId(0))],
            statements: vec![statement(
                1,
                HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(LocalId(0)),
                    value: choice_construct(0, types.choice_unit, RegionId(0), &mut expressions),
                },
            )],
            terminator: HirTerminator::Match {
                scrutinee: expression(
                    HirExpressionKind::Load(HirPlace::local(LocalId(0))),
                    types.choice_unit,
                    RegionId(0),
                    ValueKind::RValue,
                    &mut expressions,
                ),
                arms: vec![
                    HirMatchArm {
                        pattern: choice_pattern(0),
                        guard: None,
                        body: BlockId(1),
                    },
                    HirMatchArm {
                        pattern: choice_pattern(1),
                        guard: None,
                        body: BlockId(2),
                    },
                    HirMatchArm {
                        pattern: choice_pattern(2),
                        guard: None,
                        body: BlockId(3),
                    },
                ],
            },
        },
        HirBlock {
            id: BlockId(1),
            region: RegionId(0),
            locals: vec![],
            statements: vec![],
            terminator: HirTerminator::Jump {
                target: BlockId(4),
                args: vec![],
            },
        },
        HirBlock {
            id: BlockId(2),
            region: RegionId(0),
            locals: vec![],
            statements: vec![],
            terminator: HirTerminator::Jump {
                target: BlockId(4),
                args: vec![],
            },
        },
        HirBlock {
            id: BlockId(3),
            region: RegionId(0),
            locals: vec![],
            statements: vec![],
            terminator: HirTerminator::Jump {
                target: BlockId(4),
                args: vec![],
            },
        },
        HirBlock {
            id: BlockId(4),
            region: RegionId(0),
            locals: vec![],
            statements: vec![],
            terminator: HirTerminator::Return(HirValueRange::empty()),
        },
    ];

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
        blocks,
        function,
        &[(LocalId(0), "status")],
    );
    configure_choice_layout(
        &mut module,
        &mut string_table,
        &mut type_environment,
        types.choice_unit,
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

    assert!(
        output.source.contains("if ("),
        "choice match must emit structured if"
    );
    assert!(
        output.source.contains(".tag === 0")
            && output.source.contains(".tag === 1")
            && output.source.contains(".tag === 2"),
        "choice match arms must compare the tagged carrier variants"
    );
    assert!(
        !output.source.contains("while (true)"),
        "acyclic choice match must not use dispatcher"
    );
}

/// Verifies that a wildcard arm in a choice match emits a catch-all else block.
#[test]
fn choice_match_with_wildcard_arm_emits_true_condition() {
    let mut expressions = HirExpressionStore::default();
    let mut path_fork = PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let (mut type_environment, types) = build_type_environment();

    let blocks = vec![
        HirBlock {
            id: BlockId(0),
            region: RegionId(0),
            locals: vec![local(0, types.choice_unit, RegionId(0))],
            statements: vec![statement(
                1,
                HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(LocalId(0)),
                    value: choice_construct(1, types.choice_unit, RegionId(0), &mut expressions),
                },
            )],
            terminator: HirTerminator::Match {
                scrutinee: expression(
                    HirExpressionKind::Load(HirPlace::local(LocalId(0))),
                    types.choice_unit,
                    RegionId(0),
                    ValueKind::RValue,
                    &mut expressions,
                ),
                arms: vec![
                    HirMatchArm {
                        pattern: choice_pattern(0),
                        guard: None,
                        body: BlockId(1),
                    },
                    HirMatchArm {
                        pattern: HirPattern::Wildcard,
                        guard: None,
                        body: BlockId(2),
                    },
                ],
            },
        },
        HirBlock {
            id: BlockId(1),
            region: RegionId(0),
            locals: vec![],
            statements: vec![],
            terminator: HirTerminator::Jump {
                target: BlockId(3),
                args: vec![],
            },
        },
        HirBlock {
            id: BlockId(2),
            region: RegionId(0),
            locals: vec![],
            statements: vec![],
            terminator: HirTerminator::Jump {
                target: BlockId(3),
                args: vec![],
            },
        },
        HirBlock {
            id: BlockId(3),
            region: RegionId(0),
            locals: vec![],
            statements: vec![],
            terminator: HirTerminator::Return(HirValueRange::empty()),
        },
    ];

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
        blocks,
        function,
        &[(LocalId(0), "status")],
    );
    configure_choice_layout(
        &mut module,
        &mut string_table,
        &mut type_environment,
        types.choice_unit,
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

    assert!(
        output.source.contains("if ("),
        "choice match must emit structured if"
    );
    assert!(
        output.source.contains("else if (true)"),
        "wildcard arm must emit a catch-all 'else if (true)' condition"
    );
    assert!(
        !output.source.contains("while (true)"),
        "acyclic choice match must not use dispatcher"
    );
}

/// Verifies that relational match patterns emit correct JS comparison operators.
#[test]
fn relational_match_patterns_emit_correct_js_operators() {
    let mut expressions = HirExpressionStore::default();
    let mut path_fork = PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let (type_environment, types) = build_type_environment();

    let blocks = vec![
        HirBlock {
            id: BlockId(0),
            region: RegionId(0),
            locals: vec![local(0, types.i32, RegionId(0))],
            statements: vec![statement(
                1,
                HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(LocalId(0)),
                    value: i32_expression(5, types.i32, RegionId(0), &mut expressions),
                },
            )],
            terminator: HirTerminator::Match {
                scrutinee: expression(
                    HirExpressionKind::Load(HirPlace::local(LocalId(0))),
                    types.i32,
                    RegionId(0),
                    ValueKind::Place,
                    &mut expressions,
                ),
                arms: vec![
                    HirMatchArm {
                        pattern: HirPattern::Relational {
                            op: HirRelationalPatternOp::LessThan,
                            value: i32_expression(10, types.i32, RegionId(0), &mut expressions),
                        },
                        guard: None,
                        body: BlockId(1),
                    },
                    HirMatchArm {
                        pattern: HirPattern::Relational {
                            op: HirRelationalPatternOp::LessThanOrEqual,
                            value: i32_expression(20, types.i32, RegionId(0), &mut expressions),
                        },
                        guard: None,
                        body: BlockId(2),
                    },
                    HirMatchArm {
                        pattern: HirPattern::Relational {
                            op: HirRelationalPatternOp::GreaterThan,
                            value: i32_expression(30, types.i32, RegionId(0), &mut expressions),
                        },
                        guard: None,
                        body: BlockId(3),
                    },
                    HirMatchArm {
                        pattern: HirPattern::Relational {
                            op: HirRelationalPatternOp::GreaterThanOrEqual,
                            value: i32_expression(40, types.i32, RegionId(0), &mut expressions),
                        },
                        guard: None,
                        body: BlockId(4),
                    },
                ],
            },
        },
        HirBlock {
            id: BlockId(1),
            region: RegionId(0),
            locals: vec![],
            statements: vec![],
            terminator: HirTerminator::Jump {
                target: BlockId(5),
                args: vec![],
            },
        },
        HirBlock {
            id: BlockId(2),
            region: RegionId(0),
            locals: vec![],
            statements: vec![],
            terminator: HirTerminator::Jump {
                target: BlockId(5),
                args: vec![],
            },
        },
        HirBlock {
            id: BlockId(3),
            region: RegionId(0),
            locals: vec![],
            statements: vec![],
            terminator: HirTerminator::Jump {
                target: BlockId(5),
                args: vec![],
            },
        },
        HirBlock {
            id: BlockId(4),
            region: RegionId(0),
            locals: vec![],
            statements: vec![],
            terminator: HirTerminator::Jump {
                target: BlockId(5),
                args: vec![],
            },
        },
        HirBlock {
            id: BlockId(5),
            region: RegionId(0),
            locals: vec![],
            statements: vec![],
            terminator: HirTerminator::Return(HirValueRange::empty()),
        },
    ];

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
        blocks,
        function,
        &[(LocalId(0), "value")],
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

    assert!(
        output.source.contains(" < 10"),
        "LessThan should emit '<' operator, got: {}",
        output.source
    );
    assert!(
        output.source.contains(" <= 20"),
        "LessThanOrEqual should emit '<=' operator, got: {}",
        output.source
    );
    assert!(
        output.source.contains(" > 30"),
        "GreaterThan should emit '>' operator, got: {}",
        output.source
    );
    assert!(
        output.source.contains(" >= 40"),
        "GreaterThanOrEqual should emit '>=' operator, got: {}",
        output.source
    );
}

// ---------------------------------------------------------------------------
