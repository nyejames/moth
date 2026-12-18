//! Choice construction and match lowering tests for JavaScript output.

use super::support::*;
use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::datatypes::definitions::CustomVariantDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::hir::blocks::HirBlock;
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, HirVariantCarrier, ValueKind};
use crate::compiler_frontend::hir::functions::{HirFunction, HirFunctionReturnContract};
use crate::compiler_frontend::hir::ids::{BlockId, ChoiceId, FunctionId, LocalId, RegionId};
use crate::compiler_frontend::hir::module::{HirChoiceVariant, HirModule};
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
