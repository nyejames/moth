//! Runtime helper source and emitted behavior tests for JavaScript output.

use super::support::*;
use crate::backends::js::{
    JS_TEXT_CELL_SET, JsEmitter, ScalarHelperDemands, builtin_error_code_js_field_name,
    builtin_error_message_js_field_name,
};
use crate::builder_surface::core_packages::register_core_math_package;
use crate::compiler_frontend::builtins::error_codes::BuiltinErrorCode;
use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::hir::blocks::HirBlock;
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, HirMapEntry, ValueKind};
use crate::compiler_frontend::hir::functions::{HirFunction, HirFunctionReturnContract};
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId, HirNodeId, LocalId, RegionId};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{HirLocalDestination, HirStatementKind};
use crate::compiler_frontend::hir::terminators::{HirFallibleOperation, HirTerminator};
use moth_lexical::numeric::decimal::NumberScale;
use moth_lexical::numeric::fixed_scalar::FixedScalar;
use std::sync::Arc;

// Runtime helper contract tests
// ---------------------------------------------------------------------------

#[test]
fn linked_scalar_helper_demands_share_projection_and_preserve_checked_carriers() {
    let entry_registry = ExternalPackageRegistry::new().with_test_packages_for_integration();
    let linked_registry = ExternalPackageRegistry::new().with_test_packages_for_integration();
    let (second, _) = entry_registry
        .resolve_package_function("@core/scalars", "second")
        .expect("entry scalar projection");
    let (linked_second, _) = linked_registry
        .resolve_package_function("@core/scalars", "second")
        .expect("linked scalar projection");
    let (try_value, _) = linked_registry
        .resolve_package_function("@builder/test/scalars", "try_value")
        .expect("linked fallible scalar binding");
    let i32_scalar = NumericScalar::Fixed(FixedScalar::I32);
    let i64_scalar = NumericScalar::Fixed(FixedScalar::I64);
    let references = [
        (
            &entry_registry,
            entry_registry
                .scalar_instance_id(second, &[i32_scalar])
                .unwrap(),
        ),
        (
            &linked_registry,
            linked_registry
                .scalar_instance_id(linked_second, &[i32_scalar])
                .unwrap(),
        ),
        (
            &linked_registry,
            linked_registry
                .scalar_instance_id(linked_second, &[i64_scalar])
                .unwrap(),
        ),
        (
            &linked_registry,
            linked_registry
                .scalar_instance_id(try_value, &[i64_scalar])
                .unwrap(),
        ),
    ];

    let mut demands = ScalarHelperDemands::default();
    for (registry, id) in references {
        demands.record_reference(registry, id);
    }
    let mut source = String::new();
    demands.emit_shared(&mut source, true);
    assert_eq!(source.matches("function __moth_scalar_second(").count(), 1);
    assert_eq!(source.matches("function __moth_scalar_ok(").count(), 1);
    assert!(!source.contains("@moth/scalar/"));
    assert!(!source.contains("function __moth_scalar_try_value("));
    let message_field = builtin_error_message_js_field_name(true);
    let code_field = builtin_error_code_js_field_name(true);
    let mut config = JsLoweringConfig::direct_js(true);
    config.shared_runtime_prelude = true;
    let isolated = emit_scalar_test_prelude(config, &[]);
    let mut ordinary_shared = String::new();
    ScalarHelperDemands::default().emit_shared(&mut ordinary_shared, true);
    let driver = format!(
        r#"
        const boundsError = (() => {{
            {JS_TEXT_CELL_SET}
            {ordinary_shared}
            return (() => {{
                {isolated}
                const result = __moth_collection_get([], 0);
                return [result.tag, __moth_error_code(result.value)];
            }})();
        }})();
        (() => {{
            {source}
            const events = [];
            const evaluate = (label, value) => {{ events.push(label); return value; }};
            const exact = 9007199254740993n;
            const selected = __moth_scalar_second(evaluate("first", 3n), evaluate("second", exact));
            const success = __moth_scalar_checked_value(true, 9, selected);
            const failure = __moth_scalar_checked_value(false, -1, selected);
            console.log(events.join(","), typeof success.value, success.tag, String(success.value),
                failure.tag, failure.value[{message_field:?}], failure.value[{code_field:?}],
                ...boundsError);
        }})();
        "#
    );
    let bounds_code = BuiltinErrorCode::CollectionIndexOutOfBounds.as_u32();
    assert_eq!(
        run_javascript(&driver),
        format!(
            "first,second bigint ok 9007199254740993 err unavailable 4294967295 err {bounds_code}\n"
        )
    );
}

fn math_scalar_instance(
    registry: &ExternalPackageRegistry,
    name: &str,
    scalar: NumericScalar,
) -> ExternalFunctionId {
    let (declaration, _) = registry
        .resolve_package_function("@core/math", name)
        .expect("registered Math declaration");
    registry
        .scalar_instance_id(declaration, &[scalar])
        .expect("registered Math instance")
}

fn emit_scalar_test_prelude(
    config: JsLoweringConfig<'_>,
    references: &[ExternalFunctionId],
) -> String {
    let string_table = StringTable::new();
    let path_table = PathInternerFork::empty().snapshot_table();
    let (type_environment, _) = build_type_environment();
    let hir = HirModule::new();
    let numeric_proofs = NumericProofs::default();
    let mut emitter = JsEmitter::new(
        &hir,
        &numeric_proofs,
        &string_table,
        &path_table,
        config,
        &type_environment,
    );
    emitter
        .referenced_external_functions
        .extend(references.iter().copied());
    emitter.emit_runtime_prelude(false, Default::default());
    emitter.emit_core_package_helpers();
    emitter.out
}

#[test]
fn scalar_math_preserves_primitive_carriers_and_argument_order() {
    let mut registry = ExternalPackageRegistry::new();
    register_core_math_package(&mut registry);
    // Dec256's scale belongs to the instance. Its JS value is only the exact coefficient.
    let decimal = NumericScalar::Number(NumberScale::new(256).unwrap());
    // Direct JS has no page loader. A fixed instance with a hosted WAT adapter
    // must still bring its selection helpers into this standalone scope.
    let references = [
        math_scalar_instance(&registry, "clamp", NumericScalar::Fixed(FixedScalar::I64)),
        math_scalar_instance(&registry, "abs", decimal),
    ];
    let mut config = JsLoweringConfig::direct_js(false);
    config.external_package_registry = Arc::new(registry);
    let source = emit_scalar_test_prelude(config, &references);
    assert!(!source.contains("function __moth_math_overflow("));

    let driver = format!(
        r#"{source}
        const assert = require("node:assert/strict");
        const events = [];
        const evaluate = (label, value) => {{ events.push(label); return value; }};
        const signedMin = -9223372036854775808n;
        const unsignedMax = 18446744073709551615n;
        const lower = -(10n ** 256n + 5n);
        const middle = lower + 1n;
        const upper = middle + 1n;
        const subnormal = Number.MIN_VALUE;

        // Each pair of adjacent BigInts would compare equal after a Number conversion.
        assert.equal(__moth_math_min(evaluate("min.left", signedMin + 1n),
            evaluate("min.right", signedMin)), signedMin);
        assert.equal(__moth_math_min(signedMin, signedMin + 1n), signedMin);
        assert.equal(__moth_math_max(evaluate("max.left", unsignedMax - 1n),
            evaluate("max.right", unsignedMax)), unsignedMax);
        assert.equal(__moth_math_max(unsignedMax, unsignedMax - 1n), unsignedMax);
        assert.equal(__moth_math_clamp(evaluate("clamp.value", lower),
            evaluate("clamp.lower", middle), evaluate("clamp.upper", upper)), middle);
        assert.equal(__moth_math_clamp(upper, lower, middle), middle);
        assert.equal(__moth_math_clamp(middle, lower, upper), middle);
        assert.equal(__moth_math_clamp(middle, upper, lower), lower);
        assert.equal(__moth_math_min(-subnormal, 0), -subnormal);
        assert.equal(__moth_math_max(0, subnormal), subnormal);
        assert(__moth_math_clamp(-0, -0, 0) === 0);

        assert.deepEqual(__moth_math_abs(evaluate("abs.value", lower)), {{ tag: "ok", value: -lower }});
        assert.deepEqual(__moth_math_abs(unsignedMax), {{ tag: "ok", value: unsignedMax }});
        assert.deepEqual(__moth_math_abs(-subnormal), {{ tag: "ok", value: subnormal }});
        console.log(events.join(","));
        "#
    );
    assert_eq!(
        run_javascript(&driver),
        "min.left,min.right,max.left,max.right,clamp.value,clamp.lower,clamp.upper,abs.value\n"
    );
}

#[test]
fn signed_scalar_abs_preserves_builtin_errors_in_standalone_and_shared_scopes() {
    let mut registry = ExternalPackageRegistry::new();
    register_core_math_package(&mut registry);
    let references = [
        FixedScalar::I8,
        FixedScalar::I16,
        FixedScalar::I32,
        FixedScalar::I64,
    ]
    .map(|scalar| math_scalar_instance(&registry, "abs", NumericScalar::Fixed(scalar)));
    let registry = Arc::new(registry);
    let mut demands = ScalarHelperDemands::default();
    for id in references {
        assert!(demands.record_reference(&registry, id));
    }

    let error = BuiltinErrorCode::IntOverflow;
    let message = error.default_message();
    let code = error.as_u32();
    for release in [false, true] {
        let mut config = JsLoweringConfig::direct_js(release);
        config.external_package_registry = Arc::clone(&registry);
        let standalone = emit_scalar_test_prelude(config.clone(), &references);

        config.shared_runtime_prelude = true;
        let entry = emit_scalar_test_prelude(config.clone(), &references[..2]);
        let linked = emit_scalar_test_prelude(config, &references[2..]);
        let mut shared = String::new();
        demands.emit_shared(&mut shared, release);
        for constructor in [
            "function __moth_make_error(",
            "function __moth_error_result(",
        ] {
            assert_eq!(standalone.matches(constructor).count(), 1);
            assert!(!entry.contains(constructor) && !linked.contains(constructor));
            assert_eq!(shared.matches(constructor).count(), 1);
        }
        let message_field = builtin_error_message_js_field_name(release);
        let code_field = builtin_error_code_js_field_name(release);
        let driver = format!(
            r#"
            const assert = require("node:assert/strict");
            const minima = [-128, -32768, -2147483648, -9223372036854775808n];
            const verify = (operations, read) => {{
                for (const [index, abs] of operations.entries()) {{
                    const minimum = minima[index];
                    const failure = abs(minimum);
                    assert.deepEqual(failure, {{ tag: "err", value: {{
                        [{message_field:?}]: {message:?}, [{code_field:?}]: {code}
                    }} }});
                    assert.deepEqual(read(failure.value), [{message:?}, {code}]);
                    const near = minimum + (typeof minimum === "bigint" ? 1n : 1);
                    assert.deepEqual(abs(near), {{ tag: "ok", value: -near }});
                }}
            }};

            (() => {{
                {standalone}
                verify([__moth_math_abs_i8, __moth_math_abs_i16, __moth_math_abs_i32, __moth_math_abs_i64],
                    error => [__moth_error_message(error), __moth_error_code(error)]);
            }})();
            {JS_TEXT_CELL_SET}
            const entry = (() => {{
                {entry}
                return {{
                    operations: [value => __moth_math_abs_i8(value), value => __moth_math_abs_i16(value)],
                    read: error => [__moth_error_message(error), __moth_error_code(error)],
                }};
            }})();
            const linked = (() => {{
                {linked}
                return [value => __moth_math_abs_i32(value), value => __moth_math_abs_i64(value)];
            }})();
            {shared}
            verify([...entry.operations, ...linked], entry.read);
            "#
        );
        run_javascript(&driver);
    }
}

/// Verifies that computed-place helpers root reads and writes in the base storage captured at
/// construction. [computed]
#[test]
fn computed_place_helpers_capture_base_storage() {
    let source = lower_minimal_module("main");
    let driver = r#"
const original = { field: 1 };
const replacement = { field: 9 };
const base = __moth_binding(original);
const field = __moth_field(base, "field");
__moth_write(base, replacement);
const beforeField = __moth_read(field);
__moth_write(field, 3);
console.log(beforeField, original.field, replacement.field);

for (const wrap of [items => items, items => __moth_fixed_collection(items, 3)]) {
    const originalItems = [2];
    const replacementItems = [8];
    const base = __moth_binding(wrap(originalItems));
    const index = __moth_index(base, 0);
    __moth_write(base, wrap(replacementItems));
    const beforeIndex = __moth_read(index);
    __moth_write(index, 4);
    console.log(beforeIndex, originalItems[0], replacementItems[0]);
}
"#;
    let output = run_javascript(&format!("{source}\n{driver}"));
    assert_eq!(output, "1 3 9\n2 4 8\n2 4 8\n");
}

/// Verifies that generic string conversion does not fall through to JS object formatting for maps.
/// [string] [map]
#[test]
fn value_to_string_uses_deterministic_map_placeholder() {
    let source = lower_minimal_map_module("main");
    let helper = helper_source(&source, "__moth_value_to_string");

    assert!(
        helper.contains("__moth_map_is_valid(value)")
            && helper.contains("return \"[map display unavailable]\";"),
        "__moth_value_to_string must avoid JS fallback object output for maps"
    );
}

/// Verifies that `__moth_collection_index_is_valid` checks integer, bounds, and item length. [collection]
#[test]
fn collection_index_is_valid_checks_integer_bounds_and_length() {
    let source = lower_minimal_module("main");
    let helper = helper_source(&source, "__moth_collection_index_is_valid");

    assert!(
        helper.contains("Number.isInteger(index)")
            && helper.contains("index >= 0")
            && helper.contains("items.length"),
        "__moth_collection_index_is_valid must validate integer, non-negative, and in-bounds via items"
    );
}

/// Verifies that `__moth_collection_get` returns an ok carrier for valid inputs. [collection]
#[test]
fn collection_get_returns_ok_for_valid_index() {
    let source = lower_minimal_module("main");
    let get = helper_source(&source, "__moth_collection_get");

    assert!(
        get.contains("{ tag: \"ok\", value: items[index] }"),
        "__moth_collection_get must return a Result-typed ok for valid indices"
    );
}

/// Verifies that `__moth_collection_set` returns an ok carrier after writing. [collection]
#[test]
fn collection_set_returns_ok_after_write() {
    let source = lower_minimal_module("main");
    let set = helper_source(&source, "__moth_collection_set");

    assert!(
        set.contains("items[index] = value;") && set.contains("{ tag: \"ok\", value: null }"),
        "__moth_collection_set must return a fallible-carrier success after writing"
    );
}

/// Verifies that `__moth_collection_push_growable` pushes directly without a fallible carrier. [collection]
#[test]
fn collection_push_growable_pushes_directly_without_carrier() {
    let source = lower_minimal_module("main");
    let push = helper_source(&source, "__moth_collection_push_growable");

    assert!(
        push.contains("collection.push(value);"),
        "__moth_collection_push_growable must push the value directly onto the growable array"
    );
    assert!(
        !push.contains("{ tag:") && !push.contains("__moth_error_result"),
        "__moth_collection_push_growable must not build fallible result carriers"
    );
    assert!(
        !push.contains("__moth_collection_is_") && !push.contains("fixedCapacity"),
        "__moth_collection_push_growable must not validate receivers or consult fixed capacity"
    );
}

/// Verifies that `__moth_collection_remove` returns an ok carrier for valid inputs. [collection]
#[test]
fn collection_remove_returns_ok_for_valid_index() {
    let source = lower_minimal_module("main");
    let remove = helper_source(&source, "__moth_collection_remove");

    assert!(
        remove.contains("const removed = items.splice(index, 1)[0];")
            && remove.contains("{ tag: \"ok\", value: removed }"),
        "__moth_collection_remove must return the removed element in its ok carrier"
    );
}

/// Verifies that `__moth_collection_length` returns a plain length value. [collection]
#[test]
fn collection_length_is_infallible_runtime_helper() {
    let source = lower_minimal_module("main");
    let length = helper_source(&source, "__moth_collection_length");

    assert!(
        length.contains("return items.length;") && !length.contains("{ tag:"),
        "__moth_collection_length must return a plain length value"
    );
}

/// Verifies that emitted `__moth_collection_remove` calls are not implicitly propagated. [collection]
#[test]
fn collection_remove_call_is_not_wrapped_with_result_propagate() {
    let mut expressions = HirExpressionStore::default();
    let mut path_fork = PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let (type_environment, types) = build_type_environment();

    let remove_id =
        crate::compiler_frontend::external_packages::ExternalFunctionId::CollectionRemove;

    let call_statement = statement(
        1,
        HirStatementKind::Call {
            target: CallTarget::External(remove_id),
            args: append_values(
                &[
                    expression(
                        HirExpressionKind::Collection(append_values(&[], &mut expressions)),
                        types.collection_i32,
                        RegionId(0),
                        ValueKind::RValue,
                        &mut expressions,
                    ),
                    i32_expression(0, types.i32, RegionId(0), &mut expressions),
                ],
                &mut expressions,
            ),
            results: vec![HirLocalDestination::Define(LocalId(0))],
        },
    );

    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![local(0, types.i32, RegionId(0))],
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
        "main",
        vec![block],
        function,
        &[(LocalId(0), "removed")],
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

    let removed_name = expected_dev_local_name("removed", 0);

    assert!(
        output.source.contains(&format!(
            "{removed_name} = __moth_binding(__moth_collection_remove("
        )),
        "external fallible call result carriers must be assigned as fresh values"
    );
    assert!(
        output.source.contains("__moth_collection_remove(")
            && !output
                .source
                .contains("__moth_result_propagate(__moth_collection_remove("),
        "__moth_collection_remove host call must not be auto-propagated by JS statement lowering"
    );
}

/// Verifies that emitted `__moth_collection_length` calls are plain value calls. [collection]
#[test]
fn collection_length_call_is_not_wrapped_with_result_propagate() {
    let mut expressions = HirExpressionStore::default();
    let mut path_fork = PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let (type_environment, types) = build_type_environment();

    let length_id =
        crate::compiler_frontend::external_packages::ExternalFunctionId::CollectionLength;

    let call_statement = statement(
        1,
        HirStatementKind::Call {
            target: CallTarget::External(length_id),
            args: append_values(
                &[expression(
                    HirExpressionKind::Collection(append_values(&[], &mut expressions)),
                    types.collection_i32,
                    RegionId(0),
                    ValueKind::RValue,
                    &mut expressions,
                )],
                &mut expressions,
            ),
            results: vec![HirLocalDestination::Define(LocalId(0))],
        },
    );

    let block = HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![local(0, types.i32, RegionId(0))],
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
        "main",
        vec![block],
        function,
        &[(LocalId(0), "len")],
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
        output.source.contains("__moth_collection_length(")
            && !output
                .source
                .contains("__moth_result_propagate(__moth_collection_length("),
        "__moth_collection_length host call must stay plain"
    );
}

/// Verifies that `__moth_cast_int` applies numeric grammar to the whole string. [cast]
#[test]
fn cast_int_does_not_trim_string_input() {
    let source = lower_minimal_module_with_string_int_cast("main");
    let cast = helper_source(&source, "__moth_cast_int");

    assert!(
        cast.contains("/^-?(?:\\d+(?:_\\d+)*)$/.test(value)")
            && !cast.contains("__moth_normalize_numeric_text(value)"),
        "__moth_cast_int must reject surrounding whitespace instead of trimming it"
    );
}

/// Verifies that `F64 -> I32` casts use the exact I32 range helper. [cast]
#[test]
fn cast_float_to_int_uses_exact_i32_range_helper() {
    let mut expressions = HirExpressionStore::default();
    let mut path_fork = PathInternerFork::empty();
    let mut string_table = StringTable::new();
    let (type_environment, types) = build_type_environment();
    let region = RegionId(0);

    let source_expr = f64_expression((i32::MAX as f64) + 1.0, types.f64, region, &mut expressions);

    let operation = HirFallibleOperation::CastOp {
        policy:
            crate::compiler_frontend::builtins::casts::targets::BuiltinCastPolicyId::NumericConversion {
                source: crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar::Fixed(FixedScalar::F64),
                target: crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar::Fixed(FixedScalar::I32),
            },
        source: source_expr,
    };
    let block = HirBlock {
        id: BlockId(0),
        region,
        locals: vec![local(0, types.i32, region), local(1, types.error, region)],
        statements: vec![],
        terminator: HirTerminator::Invoke {
            id: HirNodeId(2),
            span: None,
            operation,
            success: BlockId(1),
            success_results: vec![LocalId(0)],
            failure: BlockId(2),
            error_result: LocalId(1),
        },
    };
    let success = HirBlock {
        id: BlockId(1),
        region,
        locals: vec![],
        statements: vec![],
        terminator: HirTerminator::Return(HirValueRange::empty()),
    };
    let failure = HirBlock {
        id: BlockId(2),
        region,
        locals: vec![],
        statements: vec![],
        terminator: HirTerminator::ReturnError(expression(
            HirExpressionKind::Load(HirPlace::local(LocalId(1))),
            types.error,
            region,
            ValueKind::RValue,
            &mut expressions,
        )),
    };

    let function = HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![],
            Some(types.error),
        )),
    };

    let module = build_module(
        expressions,
        &mut path_fork,
        &mut string_table,
        "main",
        vec![block, success, failure],
        function,
        &[(LocalId(0), "result")],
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

    let cast = helper_source(&output.source, "__moth_cast_float_to_int");
    assert!(
        cast.contains("!__moth_cast_integer_in_range(truncated, min, max)"),
        "__moth_cast_float_to_int must reject truncated values outside the target range"
    );
}

// ---------------------------------------------------------------------------
// Fixed collection runtime helper tests [fixed-collection]
// ---------------------------------------------------------------------------

/// Verifies that `__moth_fixed_collection` creates a wrapper with items and capacity. [fixed-collection]
#[test]
fn fixed_collection_helper_creates_wrapper_with_items_and_capacity() {
    let source = lower_minimal_module("main");
    let helper = helper_source(&source, "__moth_fixed_collection");

    assert!(
        helper.contains("__moth_kind: \"fixed_collection\"")
            && helper.contains("items: items")
            && helper.contains("fixedCapacity: fixedCapacity"),
        "__moth_fixed_collection must create a branded wrapper with items and fixed capacity"
    );
}

/// Verifies that `__moth_collection_items` returns plain arrays as-is. [fixed-collection]
#[test]
fn collection_items_returns_array_as_is() {
    let source = lower_minimal_module("main");
    let helper = helper_source(&source, "__moth_collection_items");

    assert!(
        helper.contains("Array.isArray(collection)") && helper.contains("return collection;"),
        "__moth_collection_items must return plain arrays directly"
    );
}

/// Verifies that `__moth_collection_items` extracts items from fixed wrappers. [fixed-collection]
#[test]
fn collection_items_extracts_from_fixed_wrapper() {
    let source = lower_minimal_module("main");
    let helper = helper_source(&source, "__moth_collection_items");

    assert!(
        helper.contains("return collection.items;"),
        "__moth_collection_items must extract items from fixed wrappers"
    );
}

/// Verifies that `__moth_collection_is_valid` accepts arrays. [fixed-collection]
#[test]
fn collection_is_valid_accepts_arrays() {
    let source = lower_minimal_module("main");
    let helper = helper_source(&source, "__moth_collection_is_valid");

    assert!(
        helper.contains("Array.isArray(collection)") && helper.contains("return true;"),
        "__moth_collection_is_valid must accept plain arrays"
    );
}

/// Verifies that `__moth_collection_is_valid` accepts fixed wrappers. [fixed-collection]
#[test]
fn collection_is_valid_accepts_fixed_wrappers() {
    let source = lower_minimal_module("main");
    let helper = helper_source(&source, "__moth_collection_is_valid");

    assert!(
        helper.contains("collection.__moth_kind !== \"fixed_collection\"")
            && helper.contains("Array.isArray(collection.items)")
            && helper.contains("Number.isInteger(collection.fixedCapacity)")
            && helper.contains("collection.items.length <= collection.fixedCapacity"),
        "__moth_collection_is_valid must validate the branded fixed wrapper shape"
    );
}

/// Verifies that `__moth_collection_push_fixed` validates the branded wrapper and checks capacity before pushing. [fixed-collection]
#[test]
fn collection_push_fixed_checks_capacity_before_pushing() {
    let source = lower_minimal_module("main");
    let push = helper_source(&source, "__moth_collection_push_fixed");

    assert!(
        push.contains("Array.isArray(collection)")
            && push.contains("!__moth_collection_is_valid(collection)")
            && push.contains("items.length >= collection.fixedCapacity")
            && push.contains("items.push(value);")
            && push.contains("{ tag: \"ok\", value: null }"),
        "__moth_collection_push_fixed must validate the branded wrapper, check capacity, push, and return the ok carrier"
    );
}

/// Verifies that `__moth_collection_length` returns logical item count via items.length. [fixed-collection]
#[test]
fn collection_length_returns_logical_item_count() {
    let source = lower_minimal_module("main");
    let length = helper_source(&source, "__moth_collection_length");

    assert!(
        length.contains("__moth_collection_items(collection)")
            && length.contains("return items.length;"),
        "__moth_collection_length must return logical item count, not capacity"
    );
}

/// Verifies that `__moth_collection_get` uses items from `__moth_collection_items`. [fixed-collection]
#[test]
fn collection_get_uses_collection_items() {
    let source = lower_minimal_module("main");
    let get = helper_source(&source, "__moth_collection_get");

    assert!(
        get.contains("__moth_collection_items(collection)"),
        "__moth_collection_get must operate on the dense items array"
    );
}

/// Verifies that `__moth_collection_set` uses items from `__moth_collection_items`. [fixed-collection]
#[test]
fn collection_set_uses_collection_items() {
    let source = lower_minimal_module("main");
    let set = helper_source(&source, "__moth_collection_set");

    assert!(
        set.contains("__moth_collection_items(collection)"),
        "__moth_collection_set must operate on the dense items array"
    );
}

/// Verifies that `__moth_collection_remove` uses items from `__moth_collection_items`. [fixed-collection]
#[test]
fn collection_remove_uses_collection_items() {
    let source = lower_minimal_module("main");
    let remove = helper_source(&source, "__moth_collection_remove");

    assert!(
        remove.contains("__moth_collection_items(collection)"),
        "__moth_collection_remove must operate on the dense items array"
    );
}

// Map helper contract tests
// ---------------------------------------------------------------------------

/// Verifies that `__moth_map_new` creates a branded wrapper with `new Map()`. [map]
#[test]
fn map_new_creates_branded_wrapper_with_map() {
    let source = lower_minimal_map_module("main");
    let helper = helper_source(&source, "__moth_map_new");

    assert!(
        helper.contains("__moth_kind: \"ordered_map\"") && helper.contains("new Map()"),
        "__moth_map_new must emit a branded ordered_map wrapper using new Map()"
    );
}

/// Verifies that `__moth_map_get` returns ok for present keys. [map]
#[test]
fn map_get_returns_ok_for_present_key() {
    let source = lower_minimal_map_module("main");
    let helper = helper_source(&source, "__moth_map_get");

    assert!(
        helper.contains("{ tag: \"ok\", value: map.map.get(key) }"),
        "__moth_map_get must return an ok carrier for present keys"
    );
}

/// Verifies that `__moth_map_set` stores via `map.map.set` and returns ok. [map]
#[test]
fn map_set_stores_and_returns_ok() {
    let source = lower_minimal_map_module("main");
    let helper = helper_source(&source, "__moth_map_set");

    assert!(
        helper.contains("map.map.set(key, value)")
            && helper.contains("{ tag: \"ok\", value: null }"),
        "__moth_map_set must store via map.map.set and return ok unit carrier"
    );
}

/// Verifies that `__moth_map_remove` returns the removed value and deletes the key. [map]
#[test]
fn map_remove_returns_removed_and_deletes_key() {
    let source = lower_minimal_map_module("main");
    let helper = helper_source(&source, "__moth_map_remove");

    assert!(
        helper.contains("const removed = map.map.get(key);")
            && helper.contains("map.map.delete(key);")
            && helper.contains("{ tag: \"ok\", value: removed }"),
        "__moth_map_remove must return removed value and delete the key"
    );
}

/// Verifies insertion order through replacement, removal and reinsertion. [map]
#[test]
fn map_helpers_keep_replacement_position_and_append_reinsertion() {
    let source = lower_minimal_map_module("main");
    let script = format!(
        "{source}
        const map = __moth_map_new([[\"Priya\", 7], [\"Rob\", 3], [\"Emmy\", 5]]);
        const order = () => [...map.map.keys()].join(\",\");
        const seen = [order()];
        __moth_map_set(map, \"Rob\", 30);
        seen.push(order());
        __moth_map_remove(map, \"Priya\");
        seen.push(order());
        __moth_map_set(map, \"Priya\", 70);
        seen.push(order());
        console.log(seen.join(\"|\"));"
    );
    assert_eq!(
        run_javascript(&script).trim(),
        "Priya,Rob,Emmy|Priya,Rob,Emmy|Rob,Emmy|Rob,Emmy,Priya"
    );
}

/// Verifies that `__moth_map_contains` is an infallible plain helper. [map]
#[test]
fn map_contains_is_plain_infallible_helper() {
    let source = lower_minimal_map_module("main");
    let helper = helper_source(&source, "__moth_map_contains");

    assert!(
        helper.contains("return map.map.has(key);") && !helper.contains("__moth_error_result"),
        "__moth_map_contains must be a plain infallible helper"
    );
}

/// Verifies that `__moth_map_clear` is an infallible plain helper. [map]
#[test]
fn map_clear_is_plain_infallible_helper() {
    let source = lower_minimal_map_module("main");
    let helper = helper_source(&source, "__moth_map_clear");

    assert!(
        helper.contains("map.map.clear();") && !helper.contains("__moth_error_result"),
        "__moth_map_clear must be a plain infallible helper"
    );
}

/// Verifies that `__moth_map_length` is an infallible plain helper. [map]
#[test]
fn map_length_is_plain_infallible_helper() {
    let source = lower_minimal_map_module("main");
    let helper = helper_source(&source, "__moth_map_length");

    assert!(
        helper.contains("return map.map.size;") && !helper.contains("__moth_error_result"),
        "__moth_map_length must be a plain infallible helper"
    );
}

#[test]
fn clone_preserves_map_order_and_shared_children_without_aliasing_the_source() {
    let source = lower_minimal_map_module("main");
    let script = format!(
        r#"{source}
        const child = [1];
        const original = __moth_map_new([["Priya", child], ["Rob", child]]);
        const copy = __moth_clone_value(original);
        copy.map.get("Priya").push(2);
        console.log([...copy.map.keys()].join(","), copy.map.get("Rob").length, child.length);
    "#
    );
    assert_eq!(run_javascript(&script).trim(), "Priya,Rob 2 1");
}

// Emitted error-code behavior tests
// ---------------------------------------------------------------------------

fn lower_error_runtime_module() -> String {
    let mut expressions = HirExpressionStore::default();
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let (type_environment, types) = build_type_environment();
    let region = RegionId(0);

    let map_expression = expression(
        HirExpressionKind::MapLiteral(append_map_entries(
            &[HirMapEntry {
                key: string_expression("seed", types.string, region, &mut expressions),
                value: i32_expression(1, types.i32, region, &mut expressions),
            }],
            &mut expressions,
        )),
        types.map_string_i32,
        region,
        ValueKind::RValue,
        &mut expressions,
    );

    let block = HirBlock {
        id: BlockId(0),
        region,
        locals: vec![],
        statements: vec![
            statement(1, HirStatementKind::Expr(map_expression)),
            statement(
                4,
                HirStatementKind::Call {
                    target: CallTarget::External(ExternalFunctionId::IoInputNew),
                    args: append_values(&[], &mut expressions),
                    results: vec![],
                },
            ),
        ],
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
        &[],
    );

    lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        JsLoweringConfig::direct_js(false),
        &type_environment,
        &path_fork.snapshot_table(),
    )
    .expect("error runtime fixture should lower to JavaScript")
    .source
}

/// Verifies that emitted collection, map, and Core IO errors retain their unsigned code records
/// and exact messages. [collection] [map] [io-input-helper]
#[test]
fn emitted_error_producers_preserve_u32_codes() {
    let source = lower_error_runtime_module();
    let code_field = format!(
        "{:?}",
        crate::backends::js::builtin_error_code_js_field_name(false)
    );
    // Collection positions are exactly I32, so the driver passes Number indexes.
    let (zero_index, out_of_bounds_index) = ("0", "1");
    let message_field = format!(
        "{:?}",
        crate::backends::js::builtin_error_message_js_field_name(false)
    );
    let driver = r#"
delete globalThis.window;
delete globalThis.document;
if (typeof window !== "undefined" || typeof document !== "undefined") {
    throw new Error("Node.js runtime unexpectedly provides browser input globals");
}
const results = [
    __moth_collection_get(null, INDEX_ZERO),
    __moth_collection_remove(null, INDEX_ZERO),
    __moth_collection_get([42], INDEX_OUT_OF_BOUNDS),
    __moth_collection_set([42], INDEX_OUT_OF_BOUNDS, 7),
    __moth_collection_remove([42], INDEX_OUT_OF_BOUNDS),
    __moth_map_get(null, "missing"),
    __moth_map_get(__moth_map_new([]), "missing"),
    __moth_map_remove(null, "missing"),
    __moth_map_remove(__moth_map_new([["present", 1]]), "missing"),
    __moth_io_input_new(),
    { tag: "err", value: { [ERROR_MESSAGE_FIELD]: __moth_retained_text("authored text"), [ERROR_CODE_FIELD]: 503 } }
];
for (const result of results) {
    const error = result.value;
    const code = error[ERROR_CODE_FIELD];
    console.log(JSON.stringify([
        result.tag,
        __moth_error_message(error),
        typeof code,
        String(code),
        typeof (code + 1),
        String(code + 1),
        __moth_error_code(error)
    ]));
}
"#
    .replace("INDEX_ZERO", zero_index)
    .replace("INDEX_OUT_OF_BOUNDS", out_of_bounds_index)
    .replace("ERROR_MESSAGE_FIELD", &message_field)
    .replace("ERROR_CODE_FIELD", &code_field);

    let output = run_javascript(&format!("{source}\n{driver}"));
    assert_eq!(
        output.lines().collect::<Vec<_>>(),
        vec![
            r#"["err","Collection operation expects an ordered collection","number","100","number","101",100]"#,
            r#"["err","Collection operation expects an ordered collection","number","100","number","101",100]"#,
            r#"["err","Collection index out of bounds","number","101","number","102",101]"#,
            r#"["err","Collection index out of bounds","number","101","number","102",101]"#,
            r#"["err","Collection index out of bounds","number","101","number","102",101]"#,
            r#"["err","Map operation expects an ordered map","number","110","number","111",110]"#,
            r#"["err","Map key not found","number","111","number","112",111]"#,
            r#"["err","Map operation expects an ordered map","number","110","number","111",110]"#,
            r#"["err","Map key not found","number","111","number","112",111]"#,
            r#"["err","Unsupported operation","number","1","number","2",1]"#,
            r#"["err","authored text","number","503","number","504",503]"#,
        ],
        "generated error records must retain U32-number codes"
    );
}
