//! Shared HIR builders and assertions for JavaScript backend tests.
//!
//! WHAT: keeps test fixture construction in one place while each sibling module owns a backend
//! concern. WHY: the JS backend tests build HIR directly, so duplicated constructors make behavior
//! harder to audit than a single stage-local support surface.

pub(super) use crate::backends::js::JsFunctionEmissionPolicy;
use crate::backends::js::JsModule;
pub(super) use crate::backends::js::test_symbol_helpers::{
    expected_dev_field_name, expected_dev_function_name, expected_dev_local_name,
};
pub(super) use crate::backends::js::{JsLoweringConfig, lower_hir_to_js};
pub(super) use crate::compiler_frontend::analysis::numeric_proofs::NumericProofs;
use crate::compiler_frontend::builtins::casts::targets::BuiltinCastPolicyId;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::datatypes::definitions::{
    ChoiceTypeDefinition, StructTypeDefinition,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::datatypes::ids::{
    BuiltinTypeConstructor, NominalTypeId, TypeConstructor,
};
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
pub(super) use crate::compiler_frontend::external_packages::{
    CallTarget, ExternalFunctionId, IO_INPUT_EXTERNAL_TYPE_ID,
};
use crate::compiler_frontend::hir::blocks::{HirBlock, HirLocal};
pub(super) use crate::compiler_frontend::hir::expression_store::{
    HirExpressionStore, HirValueRange,
};
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, HirMapEntry, ValueKind};
use crate::compiler_frontend::hir::functions::{
    HirFunction, HirFunctionOrigin, HirFunctionReturnContract,
};
use crate::compiler_frontend::hir::ids::{
    BlockId, ChoiceId, FunctionId, HirNodeId, HirValueId, LocalId, RegionId,
};
use crate::compiler_frontend::hir::module::{HirChoice, HirModule};
use crate::compiler_frontend::hir::numeric::{
    HirFastStoreConversion, HirNumericOp, HirNumericOperands, NumericFailureMode,
};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::regions::HirRegion;
use crate::compiler_frontend::hir::statements::{
    HirLocalDestination, HirStatement, HirStatementKind,
};
use crate::compiler_frontend::hir::terminators::HirTerminator;
pub(super) use crate::compiler_frontend::tests::hir_fixture_support::{
    bool_expression, expression, fixed_scalar_expression, string_expression,
};
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

/// Runs one JavaScript source string in Node and returns its standard output.
///
/// WHAT: one shared Node invocation for every JS runtime test; a non-zero exit or non-UTF-8
///       output is a test failure.
/// WHY: the backend tests execute emitted preludes and drivers through the same host contract, so
///      the process invocation and its failure message must not be restated per test module.
pub(super) fn run_javascript(source: &str) -> String {
    let output = std::process::Command::new("node")
        .args(["--eval", source])
        .output()
        .expect("Node.js is required for JavaScript runtime behavior tests");
    assert!(
        output.status.success(),
        "Node.js runtime failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("Node.js output is UTF-8")
}

pub(super) fn statement(id: u32, kind: HirStatementKind) -> HirStatement {
    HirStatement {
        id: HirNodeId(id),
        kind,
        span: None,
    }
}

pub(super) fn local(local_id: u32, ty: TypeId, region: RegionId) -> HirLocal {
    HirLocal {
        id: LocalId(local_id),
        ty,
        mutable: true,
        region,
        span: None,
    }
}

pub(super) use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
pub(super) use crate::compiler_frontend::symbols::string_interning::StringTable;

#[derive(Clone, Copy)]
pub(super) struct TypeIds {
    /// The canonical I32 identity.
    pub(super) i32: TypeId,
    pub(super) boolean: TypeId,
    pub(super) string: TypeId,
    /// The canonical F64 identity.
    pub(super) f64: TypeId,
    pub(super) option_i32: TypeId,
    pub(super) error: TypeId,
    pub(super) input_handle: TypeId,
    pub(super) choice_unit: TypeId,
    pub(super) collection_i32: TypeId,
    pub(super) map_string_i32: TypeId,
}

/// Returns the source text of a single top-level JS helper function.
///
/// WHAT: locates the helper by name and returns everything from its `function name(` declaration
///      through the matching closing brace of its body.
/// WHY: assertions focus on one helper at a time instead of the whole prelude. A simple
///      "next `function `" bound stops at nested function expressions such as the callback inside
///      `__moth_format_float`, so this helper balances braces to find the real end of the outer
///      function body.
pub(super) fn helper_source<'a>(source: &'a str, name: &str) -> &'a str {
    let prefix = format!("function {name}(");
    let start = source
        .find(&prefix)
        .unwrap_or_else(|| panic!("helper {name} must be present in emitted JS"));
    let rest = &source[start..];

    // Locate the opening brace of the helper body.
    let body_start = rest
        .find('{')
        .unwrap_or_else(|| panic!("helper {name} must have a body"));

    // Balance braces, treating `"` and `'` as simple string delimiters so literal braces inside
    // strings do not throw off the count. This is sufficient for the prelude helpers, which do not
    // contain nested template literals or escaped quote edge cases.
    let mut depth = 1usize;
    let mut in_string: Option<char> = None;
    let bytes = rest.as_bytes();

    for index in (body_start + 1)..bytes.len() {
        let byte = bytes[index] as char;

        if let Some(quote) = in_string {
            if byte == quote {
                in_string = None;
            }
            continue;
        }

        if byte == '"' || byte == '\'' {
            in_string = Some(byte);
            continue;
        }

        match byte {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &rest[..=index];
                }
            }
            _ => {}
        }
    }

    panic!("helper {name} body is not closed");
}

/// Returns the builtin `Error` type id, registering it on first use.
///
/// Seeds the canonical identity so failure-edge fixtures use the same builtin `Error` type
/// as validated HIR.
pub(super) fn fixture_error_type(type_environment: &mut TypeEnvironment) -> TypeId {
    let error_identity = CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Error);
    if let Some(error_type_id) = type_environment.type_id_for_canonical_identity(&error_identity) {
        return error_type_id;
    }

    let (_, error_type_id) = type_environment.register_nominal_struct(StructTypeDefinition {
        id: NominalTypeId(0),
        path: PathId::ROOT,
        fields: Box::new([]),
        generic_parameters: None,
        const_record: false,
    });
    type_environment
        .register_canonical_identity(error_identity, error_type_id)
        .expect("test builtin Error identity should register");
    error_type_id
}

/// Registers the type surface this backend's tests exercise.
///
/// Deliberately local to each backend: the JS lane registers option, choice, collection, map,
/// builtin Error and IO-input-handle types that the Wasm lane does not support, so the two
/// `TypeIds` shapes are not equivalent and must not be merged.
pub(super) fn build_type_environment() -> (TypeEnvironment, TypeIds) {
    let mut env = TypeEnvironment::new();
    let builtins = env.builtins();

    let i32 = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let boolean = builtins.bool;
    let string = builtins.string;

    let f64 = builtin_type_ids::fixed_scalar(FixedScalar::F64);

    let option_i32 = env.intern_constructed(
        TypeConstructor::Builtin(BuiltinTypeConstructor::Option),
        Box::new([i32]),
    );

    let choice_def = ChoiceTypeDefinition {
        id: NominalTypeId(0), // overwritten by register_nominal_choice
        path: PathId::ROOT,
        variants: Box::new([]),
        generic_parameters: None,
    };
    let (_, choice_unit) = env.register_nominal_choice(choice_def);

    let collection_i32 = env.intern_collection(i32, None);
    let map_string_i32 = env.intern_map(string, i32);
    let error = fixture_error_type(&mut env);
    let input_handle = env.intern_external(IO_INPUT_EXTERNAL_TYPE_ID);

    (
        env,
        TypeIds {
            i32,
            boolean,
            string,
            f64,
            option_i32,
            error,
            input_handle,
            choice_unit,
            collection_i32,
            map_string_i32,
        },
    )
}

/// Builds one I32 HIR literal.
///
/// WHY: most JS fixtures carry the I32 integer type, the common test default.
pub(super) fn i32_expression(
    value: i32,
    ty: TypeId,
    region: RegionId,
    expressions: &mut HirExpressionStore,
) -> crate::compiler_frontend::hir::ids::HirValueId {
    let value = FixedScalarValue::signed(FixedScalar::I32, i64::from(value))
        .expect("an i32 value always fits I32");
    fixed_scalar_expression(value, ty, region, expressions)
}

/// Builds one F64 HIR literal.
///
/// WHY: most JS fixtures carry the F64 binary float, the common test default.
pub(super) fn f64_expression(
    value: f64,
    ty: TypeId,
    region: RegionId,
    expressions: &mut HirExpressionStore,
) -> crate::compiler_frontend::hir::ids::HirValueId {
    let value = FixedScalarValue::binary_float(FixedScalar::F64, value)
        .expect("an f64 value always fits F64");
    fixed_scalar_expression(value, ty, region, expressions)
}

pub(super) fn append_values(
    values: &[crate::compiler_frontend::hir::ids::HirValueId],
    expressions: &mut HirExpressionStore,
) -> crate::compiler_frontend::hir::expression_store::HirValueRange {
    expressions
        .append_values(values, None)
        .expect("test HIR value range should fit")
}

pub(super) fn append_map_entries(
    entries: &[HirMapEntry],
    expressions: &mut HirExpressionStore,
) -> crate::compiler_frontend::hir::expression_store::HirMapEntryRange {
    expressions
        .append_map_entries(entries, None)
        .expect("test HIR map-entry range should fit")
}

pub(super) fn append_variant_fields(
    fields: &[crate::compiler_frontend::hir::expressions::HirVariantField],
    expressions: &mut HirExpressionStore,
) -> crate::compiler_frontend::hir::expression_store::HirVariantFieldRange {
    expressions
        .append_variant_fields(fields, None)
        .expect("test HIR variant-field range should fit")
}

pub(super) fn append_string_pieces(
    pieces: &[crate::compiler_frontend::ast::const_values::store::ConstStringPiece],
    expressions: &mut HirExpressionStore,
) -> crate::compiler_frontend::hir::expression_store::HirStringPieceRange {
    expressions
        .append_string_pieces(pieces, None)
        .expect("test HIR string-piece range should fit")
}

/// Assembles a module from this backend's fixture shape.
///
/// `function_name` is a backend-naming stand-in: production entries are nameless, so the
/// compiler-owned entry reaches this lane through `start_function` alone.
///
/// Deliberately local to each backend: the two signatures and their naming, region and choice
/// seeding differ, so this is not the same operation under one name. Only the HIR node
/// constructors are shared, from `compiler_frontend::tests::hir_fixture_support`.
pub(super) fn build_module(
    mut expressions: HirExpressionStore,
    path_fork: &mut PathInternerFork,
    string_table: &mut StringTable,
    function_name: &str,
    blocks: Vec<HirBlock>,
    function: HirFunction,
    local_names: &[(LocalId, &str)],
) -> HirModule {
    expressions.freeze();
    let mut module = HirModule::new();
    module.expressions = expressions;
    let function_id = function.id;
    module.blocks = blocks;
    module.start_function = Some(function_id);
    module.functions = vec![function];
    module
        .function_provenance
        .insert(function_id, Default::default());
    module.regions = vec![HirRegion::lexical(RegionId(0), None)];
    module.choices = vec![HirChoice {
        id: ChoiceId(0),
        frontend_type_id: TypeId(0),
        variants: vec![],
    }];

    module
        .function_origins
        .insert(function_id, HirFunctionOrigin::EntryStart);
    // The supplied name is a stand-in for JS naming tests, so the fixture keeps the callable
    // name path explicit even though production entries are nameless.
    let function_path = path_fork
        .try_intern_portable_path(function_name, string_table)
        .expect("test path fits");
    module
        .side_table
        .bind_function_name(function_id, function_path);

    for (local_id, local_name) in local_names {
        let local_path = path_fork
            .try_intern_portable_path(local_name, string_table)
            .expect("test path fits");
        module.side_table.bind_local_name(*local_id, local_path);
    }

    module
}

/// Builds and lowers a minimal single-function module with an empty body.
///
/// WHY: most prelude and identifier tests only need a module to exist so the prelude is emitted;
/// they do not care about the function body.
pub(super) fn lower_minimal_module(function_name: &str) -> String {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, _) = build_type_environment();
    let expressions = HirExpressionStore::default();

    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![],
        statements: vec![],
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
        function_name,
        vec![block],
        function,
        &[],
    );

    lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        default_config(),
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("JS lowering should succeed")
    .source
}

/// Builds and lowers a minimal module that constructs a map literal.
///
/// WHY: map runtime helpers are emitted only for map-using modules, so runtime-helper tests need
/// a focused fixture that exercises the map prelude without duplicating HIR setup everywhere.
pub(super) fn lower_minimal_map_module(function_name: &str) -> String {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, types) = build_type_environment();
    let region = RegionId(0);
    let mut expressions = HirExpressionStore::default();

    let map_key = string_expression("Priya", types.string, region, &mut expressions);
    let map_value = i32_expression(10, types.i32, region, &mut expressions);
    let map_entries = append_map_entries(
        &[HirMapEntry {
            key: map_key,
            value: map_value,
        }],
        &mut expressions,
    );
    let map_expression = expression(
        HirExpressionKind::MapLiteral(map_entries),
        types.map_string_i32,
        region,
        ValueKind::RValue,
        &mut expressions,
    );

    let block = HirBlock {
        id: BlockId(0),
        region,
        locals: vec![],
        statements: vec![statement(1, HirStatementKind::Expr(map_expression))],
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
        function_name,
        vec![block],
        function,
        &[],
    );

    lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        default_config(),
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("JS lowering should succeed")
    .source
}

pub(super) fn default_config() -> JsLoweringConfig {
    JsLoweringConfig::direct_js(false)
}

/// Lowers one single-block module whose entry function is the only emitted function.
///
/// WHAT: builds the string table, path interner and module name every single-entry fixture uses,
///       then lowers through the standard configuration.
/// WHY: fixtures differ only in their statement, locals and return shape, so one lowering tail
///      keeps the generated module scaffolding from drifting between them.
pub(super) fn lower_single_entry_module(
    type_environment: TypeEnvironment,
    expressions: HirExpressionStore,
    block: HirBlock,
    function: HirFunction,
) -> JsModule {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let module = build_module(
        expressions,
        &mut path_fork,
        &mut string_table,
        "main",
        vec![block],
        function,
        &[(LocalId(0), "result")],
    );

    lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        default_config(),
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("JS lowering should succeed")
}

/// Builds and lowers a minimal module whose single statement defines local 0 as `result_type`.
///
/// WHAT: takes the prepared expression store and the statement kind; the block, function, named
///       result local and lowering configuration are identical for every caller.
/// WHY: the numeric-operation and fast write-back fixtures differ only in their statement and
///      result type, so one scaffold keeps their module setup from drifting apart.
fn lower_minimal_module_with_single_definition(
    type_environment: TypeEnvironment,
    expressions: HirExpressionStore,
    statement_kind: HirStatementKind,
    result_type: TypeId,
) -> String {
    let region = RegionId(0);

    let block = HirBlock {
        id: BlockId(0),
        region,
        locals: vec![local(0, result_type, region)],
        statements: vec![statement(1, statement_kind)],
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

    lower_single_entry_module(type_environment, expressions, block, function).source
}

/// Builds and lowers a minimal module with one numeric operation statement.
///
/// WHY: helper-demand tests need focused numeric-op fixtures, but the
/// module/function/lowering setup is identical for every op. Callers name only
/// the op, failure mode, operands, and result type.
pub(super) fn lower_minimal_module_with_numeric_op(
    op: HirNumericOp,
    failure_mode: NumericFailureMode,
    operands: HirNumericOperands,
    result_type: TypeId,
    expressions: HirExpressionStore,
) -> String {
    let (type_environment, _) = build_type_environment();
    lower_minimal_module_with_single_definition(
        type_environment,
        expressions,
        HirStatementKind::NumericOp {
            op,
            failure_mode,
            operands,
            result: HirLocalDestination::Define(LocalId(0)),
        },
        result_type,
    )
}

/// One lowered fixture whose entry returns a single scalar local.
pub(super) struct ScalarEntry {
    pub(super) source: String,
    pub(super) function_name: String,
}

/// Builds and lowers a single-statement entry that returns its result local as a scalar.
///
/// WHAT: owns the block, scalar return value and function contract shared by every fixture that
///       observes one emitted operation value directly, then lowers through the single-entry
///       scaffold.
/// WHY: fast and total scalar fixtures differ only in their statement and operand types; one
///      scaffold keeps their return shape, naming and lowering setup from drifting apart.
pub(super) fn lower_returned_scalar_entry(
    type_environment: TypeEnvironment,
    mut expressions: HirExpressionStore,
    statement_kind: HirStatementKind,
    result_type: TypeId,
) -> ScalarEntry {
    let region = RegionId(0);
    let returned = expression(
        HirExpressionKind::Load(HirPlace::local(LocalId(0))),
        result_type,
        region,
        ValueKind::RValue,
        &mut expressions,
    );
    let block = HirBlock {
        id: BlockId(0),
        region,
        locals: vec![local(0, result_type, region)],
        statements: vec![statement(1, statement_kind)],
        terminator: HirTerminator::Return(append_values(&[returned], &mut expressions)),
    };
    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![result_type],
            None,
        )),
    };

    let lowered = lower_single_entry_module(type_environment, expressions, block, function);

    ScalarEntry {
        source: lowered.source,
        function_name: lowered
            .function_name_by_id
            .get(&FunctionId(0))
            .cloned()
            .expect("the fixture carries its entry function name"),
    }
}

/// Builds and lowers a minimal module containing one fast compound write-back conversion.
///
/// WHAT: the fixture names the HIR conversion and its source expression; the module, function and
///       lowering setup comes from the shared single-statement scaffold, and the conversion class
///       alone selects delivery.
/// WHY: the runtime helper tests must observe both the emitted conversion expression and the
///      prelude that a reachable conversion demands, without duplicating a module scaffold.
pub(super) fn lower_minimal_module_with_fast_store_conversion(
    conversion: HirFastStoreConversion,
    source_expression: impl FnOnce(&TypeIds, RegionId, &mut HirExpressionStore) -> HirValueId,
) -> String {
    let (type_environment, types) = build_type_environment();
    let region = RegionId(0);
    let mut expressions = HirExpressionStore::default();

    let source = source_expression(&types, region, &mut expressions);
    let result_type = conversion.target.type_id(&type_environment);
    lower_minimal_module_with_single_definition(
        type_environment,
        expressions,
        HirStatementKind::FastStoreConversion {
            conversion,
            source,
            result: HirLocalDestination::Define(LocalId(0)),
        },
        result_type,
    )
}

/// Emits the runtime cast helpers demanded by the given cast policies.
///
/// WHY: demand-driven cast-helper tests name only policies; the emitter setup
/// is identical every time.
pub(super) fn emit_cast_helpers(policies: &[BuiltinCastPolicyId]) -> String {
    let string_table = StringTable::new();
    let path_fork = PathInternerFork::empty();
    let path_table = path_fork.snapshot_table();
    let (type_environment, _) = build_type_environment();
    let hir = HirModule::new();
    let numeric_proofs = NumericProofs::default();
    let mut emitter = crate::backends::js::JsEmitter::new(
        &hir,
        &numeric_proofs,
        &string_table,
        &path_table,
        JsLoweringConfig::direct_js(false),
        &type_environment,
    );
    for policy in policies {
        emitter.used_cast_policies.insert(*policy);
    }
    emitter.emit_runtime_error_helpers();
    emitter.emit_runtime_cast_helpers();
    std::mem::take(&mut emitter.out)
}

/// Builds and lowers a minimal module that performs one runtime cast expression.
///
/// WHY: demand-driven cast-helper tests need focused HIR fixtures, but the
/// module/function/lowering setup is identical for every policy. Keeping that
/// setup in one helper lets each public fixture name only its source expression,
/// target type, and policy.
fn lower_minimal_module_with_cast(
    function_name: &str,
    policy: BuiltinCastPolicyId,
    source_expression: impl FnOnce(
        &TypeIds,
        RegionId,
        &mut HirExpressionStore,
    ) -> crate::compiler_frontend::hir::ids::HirValueId,
    result_type: impl FnOnce(&TypeIds) -> TypeId,
) -> String {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, types) = build_type_environment();
    let region = RegionId(0);
    let mut expressions = HirExpressionStore::default();

    let source = source_expression(&types, region, &mut expressions);
    let cast_type = result_type(&types);
    let cast_call = expression(
        HirExpressionKind::Cast { source, policy },
        cast_type,
        region,
        ValueKind::RValue,
        &mut expressions,
    );

    let block = HirBlock {
        id: BlockId(0),
        region,
        locals: vec![],
        statements: vec![statement(1, HirStatementKind::Expr(cast_call))],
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
        function_name,
        vec![block],
        function,
        &[],
    );

    lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        default_config(),
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("JS lowering should succeed")
    .source
}

/// Builds and lowers a minimal module that performs a `String -> I32` cast at runtime.
///
/// WHY: prelude-presence tests want to prove that demand-driven helper emission
/// only emits the numeric parsing helpers when a numeric cast policy is reachable.
pub(super) fn lower_minimal_module_with_string_int_cast(function_name: &str) -> String {
    lower_minimal_module_with_cast(
        function_name,
        BuiltinCastPolicyId::StringToNumeric(NumericScalar::Fixed(FixedScalar::I32)),
        |types, region, expressions| string_expression("0", types.string, region, expressions),
        |types| types.i32,
    )
}

/// Builds and lowers a minimal module that only performs an `I32 -> F64` cast at runtime.
///
/// WHY: prelude-presence tests want to prove that identity casts do not drag the
/// numeric parsing helpers into the prelude.
pub(super) fn lower_minimal_module_with_int_to_float_cast(function_name: &str) -> String {
    lower_minimal_module_with_cast(
        function_name,
        BuiltinCastPolicyId::NumericConversion {
            source: NumericScalar::Fixed(FixedScalar::I32),
            target: NumericScalar::Fixed(FixedScalar::F64),
        },
        |types, region, expressions| i32_expression(0, types.i32, region, expressions),
        |types| types.f64,
    )
}

/// Builds and lowers a minimal module that performs an `F64 -> String` expression cast.
///
/// WHY: prelude demand tests need a runtime expression cast that exercises F64-to-String
/// formatting.
pub(super) fn lower_minimal_module_with_float_string_cast(function_name: &str) -> String {
    lower_minimal_module_with_cast(
        function_name,
        BuiltinCastPolicyId::NumericToString(NumericScalar::Fixed(FixedScalar::F64)),
        |types, region, expressions| f64_expression(1.5, types.f64, region, expressions),
        |types| types.string,
    )
}

/// Builds and lowers a minimal module that calls one `@core/io` console function.
///
/// WHY: demand-driven IO helper tests need a focused fixture per console function without
/// duplicating HIR construction in every assertion.
pub(super) fn lower_minimal_module_with_io_call(
    function_name: &str,
    io_function_id: crate::compiler_frontend::external_packages::ExternalFunctionId,
) -> String {
    use crate::compiler_frontend::external_packages::CallTarget;

    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, types) = build_type_environment();
    let region = RegionId(0);
    let mut expressions = HirExpressionStore::default();

    let call_statement = statement(
        1,
        HirStatementKind::Call {
            target: CallTarget::External(io_function_id),
            args: append_values(
                &[string_expression(
                    "hello",
                    types.string,
                    region,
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
        locals: vec![],
        statements: vec![call_statement],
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
        function_name,
        vec![block],
        function,
        &[],
    );

    lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        default_config(),
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("JS lowering with IO call should succeed")
    .source
}

/// Builds and lowers a minimal module that calls one `@core/io` input function.
///
/// WHY: demand-driven input helper tests need a focused fixture per input function without
/// duplicating HIR construction in every assertion.
pub(super) fn lower_minimal_module_with_io_input_call(
    function_name: &str,
    io_function_id: ExternalFunctionId,
) -> String {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, types) = build_type_environment();
    let region = RegionId(0);
    let mut expressions = HirExpressionStore::default();

    let input_local = local(0, types.input_handle, region);
    let input_value = expression(
        HirExpressionKind::Load(HirPlace::local(LocalId(0))),
        types.input_handle,
        region,
        ValueKind::RValue,
        &mut expressions,
    );

    let args = match io_function_id {
        ExternalFunctionId::IoInputNew => vec![],
        ExternalFunctionId::IoInputUpdate | ExternalFunctionId::IoInputClose => vec![input_value],
        ExternalFunctionId::IoInputPointerX | ExternalFunctionId::IoInputPointerY => {
            vec![input_value]
        }
        ExternalFunctionId::IoInputLastKeyPressed
        | ExternalFunctionId::IoInputLastKeyReleased
        | ExternalFunctionId::IoInputLastPointerPressed
        | ExternalFunctionId::IoInputLastPointerReleased => vec![input_value],
        _ => vec![
            input_value,
            string_expression("d", types.string, region, &mut expressions),
        ],
    };

    let args = append_values(&args, &mut expressions);

    let call_statement = statement(
        1,
        HirStatementKind::Call {
            target: CallTarget::External(io_function_id),
            args,
            results: vec![],
        },
    );

    let block = HirBlock {
        id: BlockId(0),
        region,
        locals: vec![input_local],
        statements: vec![call_statement],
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
        function_name,
        vec![block],
        function,
        &[],
    );

    lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        default_config(),
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("JS lowering with input IO call should succeed")
    .source
}
