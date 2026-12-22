//! HIR local declaration lowering regression tests.
//!
//! WHAT: checks how variable declarations become HIR locals, including mutability, type lowering,
//!       and source-location mapping.
//! WHY: local metadata is the input to borrow analysis; drift here affects every ownership
//!      and lifetime check downstream.

use crate::compiler_frontend::ast::ast_nodes::{
    AstNode, Declaration, DeclarationValue, MultiBindTargetKind, NodeKind,
};
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::expressions::call_argument::{CallAccessMode, CallArgument};
use crate::compiler_frontend::ast::expressions::expression_store::{AstExpressionBuilder, ExprId};
use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
use crate::compiler_frontend::compiler_messages::PreparedFailure;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::datatypes::{CallableReturnShape, FunctionReturnContract};
use crate::compiler_frontend::hir::expression_store::{
    HirExpressionStore, HirProjection, HirProjectionRange,
};
use crate::compiler_frontend::hir::expressions::{HirExpression, HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::ids::{FieldId, LocalId, RegionId};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{
    HirLocalDestination, HirStatementKind, HirWriteTarget,
};
use crate::compiler_frontend::hir::terminators::HirTerminator;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tests::ast_fixture_support::{
    assignment_target, fresh_success_returns, function_node, make_test_variable, node,
    param_with_type_id, reference_expr_with_type_id,
};

use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

use crate::compiler_frontend::external_packages::test_support::{
    TestExternalAccessKind, TestExternalReturnAlias, TestExternalReturnType,
    register_test_external_function,
};
use crate::compiler_frontend::external_packages::{
    ExternalAbiType, ExternalPackageRegistry, ExternalSignatureType,
};
use crate::compiler_frontend::hir::hir_builder::setup_builder;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::tests::type_id_fixture_support::{
    build_ast_with_registered_types, lower_ast, multi_bind_target,
};

/// One exact `I32` literal expression.
///
/// WHY: these fixtures pin the exact `I32` width explicitly at the scalar carrier.
fn i32_literal(
    builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    value: i64,
    span: Option<SourceSpan>,
    value_mode: ValueMode,
) -> ExprId {
    builder
        .fixed_scalar(
            const_values,
            FixedScalarValue::signed(FixedScalar::I32, value).expect("test literal fits I32"),
            span,
            value_mode,
        )
        .expect("fixture literal fits store")
        .id()
}

#[test]
fn direct_self_update_predicate_requires_the_same_unprojected_place_load() {
    let local = LocalId(1);
    let target = HirWriteTarget::AssignPlace(HirPlace::local(local));
    let direct_place_read = HirExpression {
        kind: HirExpressionKind::Load(HirPlace::local(local)),
        ty: builtin_type_ids::fixed_scalar(FixedScalar::I32),
        value_kind: ValueKind::Place,
        region: RegionId(0),
        span: None,
    };

    assert!(target.is_direct_self_update_of(&direct_place_read));
    assert!(!HirWriteTarget::DefineLocal(local).is_direct_self_update_of(&direct_place_read));

    let different_local_read = HirExpression {
        kind: HirExpressionKind::Load(HirPlace::local(LocalId(2))),
        ..direct_place_read.clone()
    };
    assert!(!target.is_direct_self_update_of(&different_local_read));

    let rvalue_load = HirExpression {
        value_kind: ValueKind::RValue,
        ..direct_place_read.clone()
    };
    assert!(!target.is_direct_self_update_of(&rvalue_load));

    let mut expressions = HirExpressionStore::default();
    let projection_range = expressions
        .extend_projections(
            HirProjectionRange::empty(),
            HirProjection::Field(FieldId(0)),
            None,
        )
        .expect("test projection should fit the HIR side store");
    let projected_place = HirPlace {
        root: local,
        projections: projection_range,
    };

    assert!(
        !HirWriteTarget::AssignPlace(projected_place).is_direct_self_update_of(&direct_place_read),
        "a projected destination is not a direct self-update"
    );
    let projected_source_read = HirExpression {
        kind: HirExpressionKind::Load(projected_place),
        ..direct_place_read
    };
    assert!(
        !target.is_direct_self_update_of(&projected_source_read),
        "a projected source is not a direct self-update"
    );
}

/// The authored (non-generated) local names a block owns, in declaration order.
///
/// WHAT: filters out lowering temporaries, which are an implementation detail of HIR
///       construction rather than part of a declaration's contract.
/// WHY: `!locals.is_empty()` passes for a lowering that emitted only a temporary and dropped
///      the authored binding entirely.
fn authored_local_names(
    module: &crate::compiler_frontend::hir::module::HirModule,
    block: &crate::compiler_frontend::hir::blocks::HirBlock,
    path_fork: &PathInternerFork,
    string_table: &StringTable,
) -> Vec<String> {
    block
        .locals
        .iter()
        .filter_map(|local| {
            module
                .side_table
                .resolve_local_name(local.id, path_fork, string_table)
        })
        .filter(|name| !name.starts_with("__hir_tmp_"))
        .map(str::to_string)
        .collect()
}

#[test]
fn allocates_parameter_locals_and_binds_names() {
    let mut path_fork = super::PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let x = super::symbol("x", &mut path_fork, &mut string_table);
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();

    let body = vec![node(
        NodeKind::Return(vec![reference_expr_with_type_id(
            &mut expressions,
            x,
            builtin_type_ids::fixed_scalar(FixedScalar::I32),
            None,
            ValueMode::ImmutableReference,
        )]),
        None,
    )];

    let start_function = super::entry_start_node(
        FunctionSignature {
            parameters: vec![param_with_type_id(
                x,
                builtin_type_ids::fixed_scalar(FixedScalar::I32),
                false,
                None,
            )],
            return_contract: FunctionReturnContract::Returns(fresh_success_returns(vec![
                builtin_type_ids::fixed_scalar(FixedScalar::I32),
            ])),
        },
        body,
    );

    let ast = build_ast_with_registered_types(
        vec![start_function],
        expressions,
        const_values,
        TypeEnvironment::new(),
    );
    let (module, _type_environment) = lower_ast(
        ast,
        &mut string_table,
        &mut path_fork,
        &ExternalPackageRegistry::new(),
    )
    .expect("HIR lowering should succeed");

    let start_fn = &module.functions[module
        .start_function
        .expect("normal test module should have start")
        .0 as usize];
    assert_eq!(start_fn.params.len(), 1);

    // The function declares exactly one parameter and no other bindings, so the entry block
    // owns exactly one local. A non-empty check would also pass if lowering invented extras.
    let entry_block = &module.blocks[start_fn.entry.0 as usize];
    assert_eq!(
        authored_local_names(&module, entry_block, &path_fork, &string_table),
        vec!["x".to_string()],
        "the entry block should own exactly the declared parameter besides lowering temporaries"
    );
    assert_eq!(
        entry_block
            .locals
            .iter()
            .filter(|local| local.id == start_fn.params[0])
            .count(),
        1,
        "the parameter should be declared once in the entry block"
    );
    assert_eq!(
        module
            .side_table
            .resolve_local_name(start_fn.params[0], &path_fork, &string_table),
        Some("x")
    );
}

#[test]
fn variable_declaration_emits_local_and_definition_write() {
    let mut path_fork = super::PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let x = super::symbol("x", &mut path_fork, &mut string_table);
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let init = i32_literal(
        &mut expressions,
        &mut const_values,
        42,
        None,
        ValueMode::ImmutableOwned,
    );

    let start_function = super::entry_start_node(
        FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        },
        vec![node(
            NodeKind::VariableDeclaration(make_test_variable(x, init, &expressions)),
            None,
        )],
    );

    let ast = build_ast_with_registered_types(
        vec![start_function],
        expressions,
        const_values,
        TypeEnvironment::new(),
    );
    let (module, _type_environment) = lower_ast(
        ast,
        &mut string_table,
        &mut path_fork,
        &ExternalPackageRegistry::new(),
    )
    .expect("HIR lowering should succeed");

    let start_fn = &module.functions[module
        .start_function
        .expect("normal test module should have start")
        .0 as usize];
    let entry_block = &module.blocks[start_fn.entry.0 as usize];

    // One declaration lowers to exactly one local and exactly one definition write. `any` would
    // also pass for a lowering that emitted the write twice.
    assert_eq!(
        authored_local_names(&module, entry_block, &path_fork, &string_table),
        vec!["x".to_string()],
        "one declaration should lower to exactly one authored local"
    );
    // Lowering also writes through a temporary, so the contract is exactly one definition
    // whose target is the authored local — not "some write exists".
    let declared_local = entry_block
        .locals
        .iter()
        .find(|local| {
            module
                .side_table
                .resolve_local_name(local.id, &path_fork, &string_table)
                == Some("x")
        })
        .expect("the authored local should be declared");
    let definitions_of_x = entry_block
        .statements
        .iter()
        .filter(|statement| {
            matches!(
                &statement.kind,
                HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(local),
                    ..
                } if *local == declared_local.id
            )
        })
        .count();
    assert_eq!(
        definitions_of_x, 1,
        "one initialised declaration should lower to one definition of that local"
    );
}

#[test]
fn absent_local_declaration_allocates_metadata_without_initializer_work() {
    let mut path_fork = PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let name = super::symbol("captured", &mut path_fork, &mut string_table);
    let type_id = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let mut builder = setup_builder(&mut string_table, &mut path_fork);
    let expressions = AstExpressionBuilder::new()
        .unwrap()
        .freeze(&mut Vec::<AstNode>::new())
        .expect("empty expression store should freeze");
    let expressions_before = builder.module.expressions.expression_count();
    let statements_before = builder.test_current_block_statements().len();
    let declaration = Declaration {
        id: name,
        type_id,
        type_syntax: None,
        value_mode: ValueMode::MutableOwned,
        value: DeclarationValue::Absent,
        binding_span: None,
        config_contract: None,
    };

    builder
        .lower_statement_node(
            &expressions,
            &node(NodeKind::VariableDeclaration(declaration), None),
        )
        .expect("an absent declaration should allocate its binding without lowering a value");

    let entry_block = builder
        .module
        .blocks
        .first()
        .expect("the builder fixture owns an entry block");
    let [local] = entry_block.locals.as_slice() else {
        panic!("the absent declaration must allocate exactly one local");
    };
    assert_eq!(local.ty, type_id);
    assert!(local.mutable);
    assert_eq!(
        builder.test_current_block_statements().len(),
        statements_before,
        "absence must not emit an initializer write",
    );
    assert_eq!(
        builder.module.expressions.expression_count(),
        expressions_before,
        "absence must not manufacture an initializer expression",
    );
}

#[test]
fn pruning_an_empty_block_preserves_live_local_types() {
    let mut path_fork = PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let mut builder = setup_builder(&mut string_table, &mut path_fork);
    let entry = builder.current_block_id_or_error().unwrap();
    let region = builder.current_region_or_error().unwrap();
    let unused = builder.create_block(region, &None, "unused");
    let first = builder.create_block(region, &None, "first live block");
    let second = builder.create_block(region, &None, "second live block");
    builder.emit_jump_to(entry, first, &None, "enter").unwrap();
    builder.emit_jump_to(first, second, &None, "next").unwrap();

    let integer_type = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    builder.set_current_block(first).unwrap();
    let integer = builder.allocate_temp_local(integer_type, None).unwrap();
    builder.set_current_block(second).unwrap();
    let flag = builder
        .allocate_temp_local(builtin_type_ids::BOOL, None)
        .unwrap();

    assert!(builder.discard_unreachable_empty_block(unused).unwrap());
    assert_eq!(
        builder.local_type_id_or_error(integer).unwrap(),
        integer_type
    );
    assert_eq!(
        builder.local_type_id_or_error(flag).unwrap(),
        builtin_type_ids::BOOL
    );
}

#[test]
fn immutable_and_mutable_place_initializers_keep_place_classification() {
    let mut path_fork = super::PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let immutable_source = super::symbol("immutable_source", &mut path_fork, &mut string_table);
    let mutable_source = super::symbol("mutable_source", &mut path_fork, &mut string_table);
    let immutable_copy = super::symbol("immutable_copy", &mut path_fork, &mut string_table);
    let mutable_copy = super::symbol("mutable_copy", &mut path_fork, &mut string_table);
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let const_values = ConstValueStore::default();
    let immutable_init = reference_expr_with_type_id(
        &mut expressions,
        immutable_source,
        builtin_type_ids::fixed_scalar(FixedScalar::I32),
        None,
        ValueMode::ImmutableReference,
    );
    let mutable_init = reference_expr_with_type_id(
        &mut expressions,
        mutable_source,
        builtin_type_ids::fixed_scalar(FixedScalar::I32),
        None,
        ValueMode::MutableReference,
    );

    let start_function = super::entry_start_node(
        FunctionSignature {
            parameters: vec![
                param_with_type_id(
                    immutable_source,
                    builtin_type_ids::fixed_scalar(FixedScalar::I32),
                    false,
                    None,
                ),
                param_with_type_id(
                    mutable_source,
                    builtin_type_ids::fixed_scalar(FixedScalar::I32),
                    true,
                    None,
                ),
            ],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        },
        vec![
            node(
                NodeKind::VariableDeclaration(make_test_variable(
                    immutable_copy,
                    immutable_init,
                    &expressions,
                )),
                None,
            ),
            node(
                NodeKind::VariableDeclaration(make_test_variable(
                    mutable_copy,
                    mutable_init,
                    &expressions,
                )),
                None,
            ),
        ],
    );

    let ast = build_ast_with_registered_types(
        vec![start_function],
        expressions,
        const_values,
        TypeEnvironment::new(),
    );
    let (module, _type_environment) = lower_ast(
        ast,
        &mut string_table,
        &mut path_fork,
        &ExternalPackageRegistry::new(),
    )
    .expect("HIR lowering should succeed");
    let start = &module.functions[module.start_function.expect("start function").0 as usize];
    let entry = &module.blocks[start.entry.0 as usize];

    for (name, source, expected_mutability) in [
        ("immutable_copy", start.params[0], false),
        ("mutable_copy", start.params[1], true),
    ] {
        let local = entry
            .locals
            .iter()
            .find(|local| {
                module
                    .side_table
                    .resolve_local_name(local.id, &path_fork, &string_table)
                    == Some(name)
            })
            .expect("initializer declaration should own an authored local");
        assert_eq!(local.mutable, expected_mutability);
        let value = entry
            .statements
            .iter()
            .find_map(|statement| match &statement.kind {
                HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(target),
                    value,
                } if *target == local.id => Some(*value),
                _ => None,
            })
            .expect("initializer should define its authored local");
        let row = module.expressions.expression(value);
        assert_eq!(row.value_kind, ValueKind::Place);
        assert!(matches!(
            &row.kind,
            HirExpressionKind::Load(place)
                if place.root == source && super::is_local_place(place)
        ));
    }
}

#[test]
fn duplicate_local_declarations_in_same_scope_fail() {
    let mut path_fork = super::PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let var_name = super::symbol("my_var", &mut path_fork, &mut string_table);
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let first = i32_literal(
        &mut expressions,
        &mut const_values,
        1,
        None,
        ValueMode::ImmutableOwned,
    );
    let second = i32_literal(
        &mut expressions,
        &mut const_values,
        2,
        None,
        ValueMode::ImmutableOwned,
    );

    let start_function = super::entry_start_node(
        FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        },
        vec![
            node(
                NodeKind::VariableDeclaration(make_test_variable(var_name, first, &expressions)),
                None,
            ),
            node(
                NodeKind::VariableDeclaration(make_test_variable(var_name, second, &expressions)),
                None,
            ),
        ],
    );

    let ast = build_ast_with_registered_types(
        vec![start_function],
        expressions,
        const_values,
        TypeEnvironment::new(),
    );
    let error = lower_ast(
        ast,
        &mut string_table,
        &mut path_fork,
        &ExternalPackageRegistry::new(),
    )
    .expect_err("duplicate symbol should fail");
    let error = match error {
        PreparedFailure::Infrastructure(errors) => errors.primary,
        PreparedFailure::Diagnosed(_) => {
            panic!("HIR lowering failure should be infrastructure")
        }
    };
    assert!(
        error
            .message
            .contains("Local 'my_var' is already declared in this function scope")
    );
}

#[test]
fn assignment_lowers_value_prelude_before_assign() {
    let mut path_fork = super::PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let x = super::symbol("x", &mut path_fork, &mut string_table);
    let helper = super::symbol("helper", &mut path_fork, &mut string_table);
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let helper_return = i32_literal(
        &mut expressions,
        &mut const_values,
        1,
        None,
        ValueMode::ImmutableOwned,
    );

    let helper_fn = function_node(
        helper,
        FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(fresh_success_returns(vec![
                builtin_type_ids::fixed_scalar(FixedScalar::I32),
            ])),
        },
        vec![node(NodeKind::Return(vec![helper_return]), None)],
        None,
    );

    let target = assignment_target(
        &mut expressions,
        x,
        builtin_type_ids::fixed_scalar(FixedScalar::I32),
        None,
    );
    let call = expressions
        .function_call_with_typed_arguments(
            helper,
            vec![],
            vec![builtin_type_ids::fixed_scalar(FixedScalar::I32)],
            None,
        )
        .expect("fixture call fits store")
        .id();
    let assignment = node(
        NodeKind::Assignment {
            target,
            value: call,
        },
        None,
    );

    let start_fn = super::entry_start_node(
        FunctionSignature {
            parameters: vec![param_with_type_id(
                x,
                builtin_type_ids::fixed_scalar(FixedScalar::I32),
                true,
                None,
            )],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        },
        vec![assignment],
    );

    let ast = build_ast_with_registered_types(
        vec![helper_fn, start_fn],
        expressions,
        const_values,
        TypeEnvironment::new(),
    );
    let (module, _type_environment) = lower_ast(
        ast,
        &mut string_table,
        &mut path_fork,
        &ExternalPackageRegistry::new(),
    )
    .expect("HIR lowering should succeed");

    let start = &module.functions[module
        .start_function
        .expect("normal test module should have start")
        .0 as usize];
    let block = &module.blocks[start.entry.0 as usize];

    let call_pos = block
        .statements
        .iter()
        .position(|statement| {
            matches!(
                &statement.kind,
                HirStatementKind::Call { results, .. } if results.len() == 1
            )
        })
        .expect("entry block should contain a Call statement with a result");
    let HirStatementKind::Call { results, .. } = &block.statements[call_pos].kind else {
        unreachable!("the call position was selected from Call statements");
    };
    let [HirLocalDestination::Define(call_result)] = results.as_slice() else {
        panic!("caller call results should define a fresh local binding");
    };
    let call_result = *call_result;
    let assign_pos = block
        .statements
        .iter()
        .rposition(|statement| matches!(&statement.kind, HirStatementKind::Write { .. }))
        .expect("entry block should contain a Write statement");
    assert!(
        call_pos < assign_pos,
        "Call prelude must precede the final Write"
    );
    assert!(matches!(
        &block.statements[assign_pos].kind,
        HirStatementKind::Write {
            target: HirWriteTarget::AssignPlace(place),
            ..
        } if place.root == start.params[0] && super::is_local_place(place)
    ));
    let HirStatementKind::Write { value, .. } = &block.statements[assign_pos].kind else {
        unreachable!("the assignment position was selected from Write statements");
    };
    let value = module.expressions.expression(*value);
    assert_eq!(value.value_kind, ValueKind::RValue);
    assert!(matches!(
        &value.kind,
        HirExpressionKind::Load(place)
            if place.root == call_result && super::is_local_place(place)
    ));
}

#[test]
fn call_expression_statements_materialize_result_values() {
    let mut path_fork = super::PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let callee = super::symbol("callee", &mut path_fork, &mut string_table);
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let mut registry = ExternalPackageRegistry::new();
    let alloc_id = register_test_external_function(
        &mut registry,
        "alloc",
        vec![(
            ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::I32)),
            TestExternalAccessKind::Shared,
        )],
        TestExternalReturnAlias::Fresh,
        TestExternalReturnType::Fixed(FixedScalar::I32),
    )
    .expect("synthetic external function should register");
    let callee_return = i32_literal(
        &mut expressions,
        &mut const_values,
        9,
        None,
        ValueMode::ImmutableOwned,
    );

    let callee_fn = function_node(
        callee,
        FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(fresh_success_returns(vec![
                builtin_type_ids::fixed_scalar(FixedScalar::I32),
            ])),
        },
        vec![node(NodeKind::Return(vec![callee_return]), None)],
        None,
    );

    let callee_call = expressions
        .function_call_with_typed_arguments(
            callee,
            vec![],
            vec![builtin_type_ids::fixed_scalar(FixedScalar::I32)],
            None,
        )
        .expect("fixture call fits store")
        .id();
    let alloc_arg = i32_literal(
        &mut expressions,
        &mut const_values,
        1,
        None,
        ValueMode::ImmutableOwned,
    );
    let alloc_call = expressions
        .host_function_call_with_typed_arguments(
            alloc_id,
            vec![CallArgument::positional(
                expressions.own(alloc_arg),
                CallAccessMode::Shared,
                None,
            )],
            vec![builtin_type_ids::fixed_scalar(FixedScalar::I32)],
            false,
            None,
        )
        .expect("fixture call fits store")
        .id();
    let start_fn = super::entry_start_node(
        FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        },
        vec![
            node(NodeKind::ExpressionStatement(callee_call), None),
            node(NodeKind::ExpressionStatement(alloc_call), None),
        ],
    );

    let ast = build_ast_with_registered_types(
        vec![callee_fn, start_fn],
        expressions,
        const_values,
        TypeEnvironment::new(),
    );
    let (module, _type_environment) = lower_ast(ast, &mut string_table, &mut path_fork, &registry)
        .expect("HIR lowering should succeed");

    let start = &module.functions[module
        .start_function
        .expect("normal test module should have start")
        .0 as usize];
    let block = &module.blocks[start.entry.0 as usize];

    let call_results = block
        .statements
        .iter()
        .filter_map(|statement| match &statement.kind {
            HirStatementKind::Call { results, .. } => Some(results),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(call_results.len(), 2);
    assert!(
        call_results
            .iter()
            .all(|results| matches!(results.as_slice(), [HirLocalDestination::Define(_)])),
        "non-unit call expression statements should define their result before it is discarded"
    );
}

#[test]
fn multi_bind_assignment_reads_every_rhs_slot_before_updating_targets() {
    let mut path_fork = super::PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let pair_name = super::symbol("pair", &mut path_fork, &mut string_table);
    let left = super::symbol("left", &mut path_fork, &mut string_table);
    let right = super::symbol("right", &mut path_fork, &mut string_table);
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let first = i32_literal(
        &mut expressions,
        &mut const_values,
        1,
        None,
        ValueMode::ImmutableOwned,
    );
    let second = i32_literal(
        &mut expressions,
        &mut const_values,
        2,
        None,
        ValueMode::ImmutableOwned,
    );

    let pair_function = function_node(
        pair_name,
        FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(fresh_success_returns(vec![
                builtin_type_ids::fixed_scalar(FixedScalar::I32),
                builtin_type_ids::fixed_scalar(FixedScalar::I32),
            ])),
        },
        vec![node(NodeKind::Return(vec![first, second]), None)],
        None,
    );
    let pair_call = expressions
        .function_call_with_typed_arguments(
            pair_name,
            vec![],
            vec![
                builtin_type_ids::fixed_scalar(FixedScalar::I32),
                builtin_type_ids::fixed_scalar(FixedScalar::I32),
            ],
            None,
        )
        .expect("fixture call fits store")
        .id();
    let start_function = super::entry_start_node(
        FunctionSignature {
            parameters: vec![
                param_with_type_id(
                    left,
                    builtin_type_ids::fixed_scalar(FixedScalar::I32),
                    true,
                    None,
                ),
                param_with_type_id(
                    right,
                    builtin_type_ids::fixed_scalar(FixedScalar::I32),
                    true,
                    None,
                ),
            ],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        },
        vec![node(
            NodeKind::MultiBind {
                targets: vec![
                    multi_bind_target(
                        left,
                        builtin_type_ids::fixed_scalar(FixedScalar::I32),
                        ValueMode::MutableOwned,
                        MultiBindTargetKind::Assignment,
                        None,
                    ),
                    multi_bind_target(
                        right,
                        builtin_type_ids::fixed_scalar(FixedScalar::I32),
                        ValueMode::MutableOwned,
                        MultiBindTargetKind::Assignment,
                        None,
                    ),
                ],
                value: pair_call,
            },
            None,
        )],
    );
    let (module, _type_environment) = lower_ast(
        build_ast_with_registered_types(
            vec![pair_function, start_function],
            expressions,
            const_values,
            TypeEnvironment::new(),
        ),
        &mut string_table,
        &mut path_fork,
        &ExternalPackageRegistry::new(),
    )
    .expect("multi-bind assignment lowering should succeed");

    let start = &module.functions[module.start_function.expect("start function").0 as usize];
    let block = &module.blocks[start.entry.0 as usize];
    let (call_position, call_results) = block
        .statements
        .iter()
        .enumerate()
        .find_map(|(index, statement)| match &statement.kind {
            HirStatementKind::Call { results, .. } => Some((index, results)),
            _ => None,
        })
        .expect("multi-bind should execute its RHS call");
    assert_eq!(call_results.len(), 2);
    assert!(
        call_results
            .iter()
            .all(|result| matches!(result, HirLocalDestination::Define(_))),
        "each RHS slot should define a fresh result binding"
    );
    let result_locals = call_results
        .iter()
        .map(|result| match result {
            HirLocalDestination::Define(local) => *local,
            _ => unreachable!("result destinations were checked above"),
        })
        .collect::<Vec<_>>();
    assert_ne!(result_locals[0], result_locals[1]);
    let first_update = block
        .statements
        .iter()
        .position(|statement| {
            matches!(
                &statement.kind,
                HirStatementKind::Write {
                    target: HirWriteTarget::AssignPlace(_),
                    ..
                }
            )
        })
        .expect("assignment-only multi-bind should update existing targets");
    assert!(
        call_position < first_update,
        "all RHS slots must be produced before the first existing local is updated"
    );
    let updated_roots = block
        .statements
        .iter()
        .filter_map(|statement| match &statement.kind {
            HirStatementKind::Write {
                target: HirWriteTarget::AssignPlace(place),
                ..
            } => Some(place.root),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(updated_roots, start.params);
    let staged_results = result_locals
        .iter()
        .map(|result| {
            let staged = block
                .statements
                .iter()
                .enumerate()
                .filter_map(|(index, statement)| {
                    let HirStatementKind::Write {
                        target: HirWriteTarget::DefineLocal(local),
                        value,
                    } = &statement.kind
                    else {
                        return None;
                    };
                    matches!(&module.expressions.expression(*value).kind,
                HirExpressionKind::Load(place)
                    if place.root == *result && super::is_local_place(place))
                    .then_some((index, *local))
                })
                .collect::<Vec<_>>();
            assert_eq!(staged.len(), 1, "each RHS slot should be snapshotted once");
            assert!(
                call_position < staged[0].0 && staged[0].0 < first_update,
                "snapshot every RHS slot before updating any target"
            );
            staged[0].1
        })
        .collect::<Vec<_>>();
    let updated_values = block
        .statements
        .iter()
        .filter_map(|statement| {
            let HirStatementKind::Write {
                target: HirWriteTarget::AssignPlace(_),
                value,
            } = &statement.kind
            else {
                return None;
            };
            let HirExpressionKind::Load(place) = &module.expressions.expression(*value).kind else {
                panic!("multi-bind updates should consume native result slots");
            };
            Some(place.root)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        updated_values, staged_results,
        "target writes preserve RHS slot order"
    );
}

#[test]
fn mixed_multi_bind_preserves_definition_and_update_destination_tags() {
    let mut path_fork = super::PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let entry_path = super::symbol("main.moth", &mut path_fork, &mut string_table);
    let pair_name = super::symbol("pair", &mut path_fork, &mut string_table);
    let existing = super::symbol("existing", &mut path_fork, &mut string_table);
    let declared = path_fork
        .try_intern_child(entry_path, string_table.intern("declared"))
        .expect("test path fits");
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let first = i32_literal(
        &mut expressions,
        &mut const_values,
        1,
        None,
        ValueMode::ImmutableOwned,
    );
    let second = expressions
        .bool(&mut const_values, true, None, ValueMode::ImmutableOwned)
        .expect("fixture literal fits store")
        .id();

    let pair_function = function_node(
        pair_name,
        FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(fresh_success_returns(vec![
                builtin_type_ids::fixed_scalar(FixedScalar::I32),
                builtin_type_ids::BOOL,
            ])),
        },
        vec![node(NodeKind::Return(vec![first, second]), None)],
        None,
    );
    let pair_call = expressions
        .function_call_with_typed_arguments(
            pair_name,
            vec![],
            vec![
                builtin_type_ids::fixed_scalar(FixedScalar::I32),
                builtin_type_ids::BOOL,
            ],
            None,
        )
        .expect("fixture call fits store")
        .id();
    let start_function = super::entry_start_node(
        FunctionSignature {
            parameters: vec![param_with_type_id(
                existing,
                builtin_type_ids::BOOL,
                true,
                None,
            )],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        },
        vec![node(
            NodeKind::MultiBind {
                targets: vec![
                    multi_bind_target(
                        declared,
                        builtin_type_ids::fixed_scalar(FixedScalar::I32),
                        ValueMode::ImmutableOwned,
                        MultiBindTargetKind::Declaration,
                        None,
                    ),
                    multi_bind_target(
                        existing,
                        builtin_type_ids::BOOL,
                        ValueMode::MutableOwned,
                        MultiBindTargetKind::Assignment,
                        None,
                    ),
                ],
                value: pair_call,
            },
            None,
        )],
    );
    let (module, _type_environment) = lower_ast(
        build_ast_with_registered_types(
            vec![pair_function, start_function],
            expressions,
            const_values,
            TypeEnvironment::new(),
        ),
        &mut string_table,
        &mut path_fork,
        &ExternalPackageRegistry::new(),
    )
    .expect("mixed multi-bind lowering should succeed");

    let start = &module.functions[module.start_function.expect("start function").0 as usize];
    let block = &module.blocks[start.entry.0 as usize];
    let declared_local = block
        .locals
        .iter()
        .find(|local| {
            module
                .side_table
                .resolve_local_name(local.id, &path_fork, &string_table)
                == Some("declared")
        })
        .expect("mixed multi-bind should create the declaration target")
        .id;

    let (call_position, call_results) = block
        .statements
        .iter()
        .enumerate()
        .find_map(|(index, statement)| match &statement.kind {
            HirStatementKind::Call { results, .. } => Some((index, results)),
            _ => None,
        })
        .expect("mixed multi-bind should execute its RHS call");
    assert_eq!(call_results.len(), 2);
    assert!(
        call_results
            .iter()
            .all(|result| matches!(result, HirLocalDestination::Define(_)))
    );

    let writes = block
        .statements
        .iter()
        .enumerate()
        .filter_map(|(index, statement)| match &statement.kind {
            HirStatementKind::Write { target, .. }
                if matches!(target, HirWriteTarget::DefineLocal(local) if *local == declared_local)
                    || matches!(target, HirWriteTarget::AssignPlace(place) if place.root == start.params[0]) =>
            {
                Some((index, *target))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(writes.len(), 2);
    assert!(matches!(
        writes[0].1,
        HirWriteTarget::DefineLocal(local) if local == declared_local
    ));
    assert!(matches!(
        writes[1].1,
        HirWriteTarget::AssignPlace(place) if place.root == start.params[0]
    ));
    assert!(call_position < writes[0].0 && call_position < writes[1].0);
    for (result, (write_position, _)) in call_results.iter().zip(&writes) {
        let HirLocalDestination::Define(result) = result else {
            unreachable!("call destinations were checked above");
        };
        let snapshots = block
            .statements
            .iter()
            .enumerate()
            .filter_map(|(index, statement)| {
                let HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(local),
                    value,
                } = &statement.kind
                else {
                    return None;
                };
                matches!(&module.expressions.expression(*value).kind,
                HirExpressionKind::Load(place)
                    if place.root == *result && super::is_local_place(place))
                .then_some((index, *local))
            })
            .collect::<Vec<_>>();
        assert_eq!(snapshots.len(), 1);
        assert!(
            snapshots[0].0 < writes[0].0 && snapshots[0].0 < writes[1].0,
            "all RHS slots must be snapshotted before any target write"
        );
        let HirStatementKind::Write { value, .. } = &block.statements[*write_position].kind else {
            unreachable!("target positions were selected from Write statements");
        };
        assert!(matches!(&module.expressions.expression(*value).kind,
            HirExpressionKind::Load(place)
                if place.root == snapshots[0].1 && super::is_local_place(place)));
    }
}

#[test]
fn return_lowering_handles_zero_one_and_many_values() {
    let mut path_fork = super::PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let one_name = super::symbol("one", &mut path_fork, &mut string_table);
    let many_name = super::symbol("many", &mut path_fork, &mut string_table);
    let mut expressions = AstExpressionBuilder::new().unwrap();
    let mut const_values = ConstValueStore::default();
    let one_return = i32_literal(
        &mut expressions,
        &mut const_values,
        8,
        None,
        ValueMode::ImmutableOwned,
    );
    let many_first = i32_literal(
        &mut expressions,
        &mut const_values,
        1,
        None,
        ValueMode::ImmutableOwned,
    );
    let many_second = expressions
        .bool(&mut const_values, true, None, ValueMode::ImmutableOwned)
        .expect("fixture literal fits store")
        .id();

    let start_fn = super::entry_start_node(
        FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(CallableReturnShape::from_slots(
                [],
                None,
            )),
        },
        vec![node(NodeKind::Return(vec![]), None)],
    );

    let one_fn = function_node(
        one_name,
        FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(fresh_success_returns(vec![
                builtin_type_ids::fixed_scalar(FixedScalar::I32),
            ])),
        },
        vec![node(NodeKind::Return(vec![one_return]), None)],
        None,
    );

    let many_fn = function_node(
        many_name,
        FunctionSignature {
            parameters: vec![],
            return_contract: FunctionReturnContract::Returns(fresh_success_returns(vec![
                builtin_type_ids::fixed_scalar(FixedScalar::I32),
                builtin_type_ids::BOOL,
            ])),
        },
        vec![node(NodeKind::Return(vec![many_first, many_second]), None)],
        None,
    );

    let ast = build_ast_with_registered_types(
        vec![start_fn, one_fn, many_fn],
        expressions,
        const_values,
        TypeEnvironment::new(),
    );
    let (module, _type_environment) = lower_ast(
        ast,
        &mut string_table,
        &mut path_fork,
        &ExternalPackageRegistry::new(),
    )
    .expect("HIR lowering should succeed");

    let start_block = &module.blocks[module.functions[module
        .start_function
        .expect("normal test module should have start")
        .0 as usize]
        .entry
        .0 as usize];
    assert!(matches!(&start_block.terminator,
        HirTerminator::Return(values) if module.expressions.values(*values).is_empty()));

    let one_block = &module.blocks[module.functions[1].entry.0 as usize];
    assert!(matches!(
        &one_block.terminator,
        HirTerminator::Return(values)
            if values.len() == 1 && matches!(
                &module.expressions.expression(module.expressions.values(*values)[0]).kind,
                HirExpressionKind::FixedScalar(literal)
                    if *literal
                        == FixedScalarValue::signed(FixedScalar::I32, 8)
                            .expect("I32 literal in range")
            )
    ));

    let many_block = &module.blocks[module.functions[2].entry.0 as usize];
    let HirTerminator::Return(values) = &many_block.terminator else {
        panic!("multi-result return should use ordered native values");
    };
    let values = module.expressions.values(*values);
    assert_eq!(values.len(), 2);
    assert!(matches!(
        &module.expressions.expression(values[0]).kind,
        HirExpressionKind::FixedScalar(literal)
            if *literal == FixedScalarValue::signed(FixedScalar::I32, 1)
                .expect("I32 literal in range")
    ));
    assert!(matches!(
        &module.expressions.expression(values[1]).kind,
        HirExpressionKind::Bool(true)
    ));
}
