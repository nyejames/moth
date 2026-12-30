//! Focused JavaScript backend tests for fixed-width byte collection helpers.
//!
//! WHAT: verifies exact helper selection, HIR-provided scalar and order arguments, concrete host
//!       argument lowering, and the emitted helper runtime contract.
//! WHY: byte helpers are lazy package helpers whose scalar width must never be re-inferred in the
//!      backend, and whose encode/decode bits must match the language contract exactly.

use super::support::*;
use crate::backends::js::collection_javascript_helpers;
use crate::compiler_frontend::builtins::ByteOrder;
use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::external_packages::{CallTarget, ExternalFunctionId};
use crate::compiler_frontend::hir::blocks::HirBlock;
use crate::compiler_frontend::hir::expressions::{HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::functions::{HirFunction, HirFunctionReturnContract};
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId, HirNodeId, LocalId, RegionId};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::statements::{HirStatementKind, HirWriteTarget};
use crate::compiler_frontend::hir::terminators::{HirFallibleOperation, HirTerminator};
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

fn lower_blocks(
    environment: &TypeEnvironment,
    expressions: HirExpressionStore,
    blocks: Vec<HirBlock>,
    function: HirFunction,
    local_names: &[(LocalId, &str)],
) -> String {
    let mut string_table = StringTable::new();
    let mut path_fork = PathInternerFork::empty();
    let module = build_module(
        expressions,
        &mut path_fork,
        &mut string_table,
        "main",
        blocks,
        function,
        local_names,
    );
    lower_hir_to_js(
        &module,
        &NumericProofs::default(),
        &string_table,
        default_config(),
        environment,
        &path_fork.snapshot_table(),
    )
    .expect("byte collection fixture should lower")
    .source
}

fn empty_return_function() -> HirFunction {
    HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            vec![],
            None,
        )),
    }
}

#[test]
fn byte_push_calls_pass_exact_hir_scalar_and_order_and_emit_only_used_helpers() {
    let (mut type_environment, _types) = build_type_environment();
    let byte_type = builtin_type_ids::fixed_scalar(FixedScalar::Byte);
    let growable_byte = type_environment.intern_collection(byte_type, None);
    let region = RegionId(0);

    let mut expressions = HirExpressionStore::default();
    let data = expression(
        HirExpressionKind::Collection(append_values(&[], &mut expressions)),
        growable_byte,
        region,
        ValueKind::RValue,
        &mut expressions,
    );
    let receiver = expression(
        HirExpressionKind::Load(HirPlace::local(LocalId(0))),
        growable_byte,
        region,
        ValueKind::Place,
        &mut expressions,
    );
    let value_big = fixed_scalar_expression(
        FixedScalarValue::unsigned(FixedScalar::U16, 513).expect("U16 fixture value fits"),
        builtin_type_ids::fixed_scalar(FixedScalar::U16),
        region,
        &mut expressions,
    );
    let value_little = fixed_scalar_expression(
        FixedScalarValue::binary_float(FixedScalar::F32, 0.0).expect("F32 fixture value fits"),
        builtin_type_ids::fixed_scalar(FixedScalar::F32),
        region,
        &mut expressions,
    );
    let block = HirBlock {
        id: BlockId(0),
        region,
        locals: vec![local(0, growable_byte, region)],
        statements: vec![
            statement(
                1,
                HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(LocalId(0)),
                    value: data,
                },
            ),
            statement(
                2,
                HirStatementKind::Call {
                    target: CallTarget::External(ExternalFunctionId::CollectionBytePushGrowable(
                        ByteOrder::Big,
                    )),
                    args: append_values(&[receiver, value_big], &mut expressions),
                    results: vec![],
                },
            ),
            statement(
                3,
                HirStatementKind::Call {
                    target: CallTarget::External(ExternalFunctionId::CollectionBytePushGrowable(
                        ByteOrder::Little,
                    )),
                    args: append_values(&[receiver, value_little], &mut expressions),
                    results: vec![],
                },
            ),
        ],
        terminator: HirTerminator::Return(HirValueRange::empty()),
    };

    let source = lower_blocks(
        &type_environment,
        expressions,
        vec![block],
        empty_return_function(),
        &[(LocalId(0), "data")],
    );

    let name = expected_dev_local_name("data", 0);
    assert!(
        source.contains(&format!(
            "__moth_collection_push_growable_be(__moth_read({name}), 513, \"U16\", 2)"
        )),
        "big-endian U16 push must pass the exact HIR scalar and width from the value operand: {source}"
    );
    assert!(
        source.contains(&format!(
            "__moth_collection_push_growable_le(__moth_read({name}), 0, \"F32\", 4)"
        )),
        "little-endian F32 push must pass the exact HIR scalar and width from the value operand"
    );
    assert!(source.contains("function __moth_collection_push_growable_be("));
    assert!(source.contains("function __moth_collection_push_growable_le("));
    assert!(
        source.contains("const __moth_byte_scratch = new ArrayBuffer(8);"),
        "used byte calls must emit the shared single-scalar scratch"
    );
    assert!(source.contains("function __moth_byte_write_bytes("));
    for absent_shared in [
        "function __moth_byte_read_scalar(",
        "function __moth_byte_offset_in_range(",
    ] {
        assert!(
            !source.contains(absent_shared),
            "write-only byte calls must not emit read/index codec helpers: {absent_shared}"
        );
    }
    for absent in [
        "function __moth_collection_get_le(",
        "function __moth_collection_get_be(",
        "function __moth_collection_set_le(",
        "function __moth_collection_push_fixed_le(",
    ] {
        assert!(
            !source.contains(absent),
            "unused byte helper must stay out of emitted source: {absent}"
        );
    }
}

#[test]
fn byte_decode_invoke_passes_success_destination_scalar_and_order() {
    let (mut type_environment, types) = build_type_environment();
    let byte_type = builtin_type_ids::fixed_scalar(FixedScalar::Byte);
    let fixed_byte = type_environment.intern_collection(byte_type, Some(4));
    let region = RegionId(0);

    let mut expressions = HirExpressionStore::default();
    let receiver = expression(
        HirExpressionKind::Collection(append_values(&[], &mut expressions)),
        fixed_byte,
        region,
        ValueKind::RValue,
        &mut expressions,
    );
    let offset = i32_expression(0, types.i32, region, &mut expressions);
    let blocks = vec![
        HirBlock {
            id: BlockId(0),
            region,
            locals: vec![
                local(0, builtin_type_ids::fixed_scalar(FixedScalar::U64), region),
                local(1, types.error, region),
            ],
            statements: vec![],
            terminator: HirTerminator::Invoke {
                id: HirNodeId(1),
                span: None,
                operation: HirFallibleOperation::Call {
                    target: CallTarget::External(ExternalFunctionId::CollectionByteGet(
                        ByteOrder::Big,
                    )),
                    args: append_values(&[receiver, offset], &mut expressions),
                },
                success: BlockId(1),
                success_results: vec![LocalId(0)],
                failure: BlockId(2),
                error_result: LocalId(1),
            },
        },
        HirBlock {
            id: BlockId(1),
            region,
            locals: vec![],
            statements: vec![],
            terminator: HirTerminator::Return(HirValueRange::empty()),
        },
        HirBlock {
            id: BlockId(2),
            region,
            locals: vec![],
            statements: vec![],
            terminator: HirTerminator::Return(HirValueRange::empty()),
        },
    ];

    let source = lower_blocks(
        &type_environment,
        expressions,
        blocks,
        empty_return_function(),
        &[(LocalId(0), "decoded"), (LocalId(1), "error")],
    );

    assert!(
        source.contains("__moth_collection_get_be(__moth_fixed_collection([], 4), 0, \"U64\", 8)"),
        "decode must pass byte order, scalar, and width resolved from its success local type"
    );
    assert!(source.contains("function __moth_collection_get_be("));
    assert!(!source.contains("function __moth_collection_get_le("));
    assert!(!source.contains("function __moth_collection_set_be("));
    assert!(source.contains("function __moth_byte_offset_in_range("));
    assert!(source.contains("function __moth_byte_read_scalar("));
    assert!(!source.contains("function __moth_byte_write_bytes("));
}

#[test]
fn byte_write_arguments_use_host_deref() {
    let (mut type_environment, _types) = build_type_environment();
    let byte_type = builtin_type_ids::fixed_scalar(FixedScalar::Byte);
    let growable_byte = type_environment.intern_collection(byte_type, None);
    let u16_type = builtin_type_ids::fixed_scalar(FixedScalar::U16);
    let region = RegionId(0);

    let mut expressions = HirExpressionStore::default();
    let receiver_load = expression(
        HirExpressionKind::Load(HirPlace::local(LocalId(0))),
        growable_byte,
        region,
        ValueKind::Place,
        &mut expressions,
    );
    let value_load = expression(
        HirExpressionKind::Load(HirPlace::local(LocalId(1))),
        u16_type,
        region,
        ValueKind::RValue,
        &mut expressions,
    );
    let block = HirBlock {
        id: BlockId(0),
        region,
        locals: vec![local(0, growable_byte, region), local(1, u16_type, region)],
        statements: vec![statement(
            1,
            HirStatementKind::Call {
                target: CallTarget::External(ExternalFunctionId::CollectionBytePushGrowable(
                    ByteOrder::Little,
                )),
                args: append_values(&[receiver_load, value_load], &mut expressions),
                results: vec![],
            },
        )],
        terminator: HirTerminator::Return(HirValueRange::empty()),
    };

    let source = lower_blocks(
        &type_environment,
        expressions,
        vec![block],
        empty_return_function(),
        &[(LocalId(0), "data"), (LocalId(1), "value")],
    );

    let receiver_name = expected_dev_local_name("data", 0);
    let value_name = expected_dev_local_name("value", 1);
    assert!(
        source.contains(&format!(
            "__moth_collection_push_growable_le(__moth_read({receiver_name}), __moth_read({value_name}), \"U16\", 2)"
        )),
        "byte writes must pass concrete host-dereferenced collection and scalar values"
    );
    assert!(!source.contains(&format!(
        "__moth_collection_push_growable_le(__moth_binding({value_name})"
    )));
}

#[test]
fn byte_collection_helpers_follow_exact_bit_and_failure_contracts() {
    let prelude = lower_minimal_module("main");
    let byte_helpers = collection_javascript_helpers()
        .into_iter()
        .filter(|helper| {
            helper.name.starts_with("__moth_byte_")
                || (helper.name.starts_with("__moth_collection_")
                    && (helper.name.ends_with("_le") || helper.name.ends_with("_be")))
        })
        .map(|helper| helper.source)
        .collect::<Vec<_>>()
        .join("\n");

    let driver = r#"(() => {
const assert = require("node:assert/strict");
const ok = (result) => {
    assert.equal(result.tag, "ok");
    return result.value;
};
const err = (result) => {
    assert.equal(result.tag, "err");
    return __moth_error_code(result.value);
};
const widths = {
    I8: 1,
    U8: 1,
    I16: 2,
    U16: 2,
    F16: 2,
    I32: 4,
    U32: 4,
    F32: 4,
    I64: 8,
    U64: 8,
    F64: 8,
};
const push = (value, scalar, little) => {
    const bytes = [];
    if (little) __moth_collection_push_growable_le(bytes, value, scalar, widths[scalar]);
    else __moth_collection_push_growable_be(bytes, value, scalar, widths[scalar]);
    return bytes;
};
const get = (bytes, offset, scalar, little) =>
    little
        ? __moth_collection_get_le(bytes, offset, scalar, widths[scalar])
        : __moth_collection_get_be(bytes, offset, scalar, widths[scalar]);
const set = (bytes, offset, value, scalar, little) =>
    little
        ? __moth_collection_set_le(bytes, offset, value, scalar, widths[scalar])
        : __moth_collection_set_be(bytes, offset, value, scalar, widths[scalar]);

assert.deepEqual(push(-2, "I16", true), [254, 255]);
assert.deepEqual(push(-2, "I16", false), [255, 254]);
assert.equal(ok(get([254, 255], 0, "I16", true)), -2);
assert.equal(ok(get([255, 254], 0, "I16", false)), -2);
assert.deepEqual(push(9007199254740993n, "U64", false), [0, 32, 0, 0, 0, 0, 0, 1]);
assert.deepEqual(push(9007199254740993n, "U64", true), [1, 0, 0, 0, 0, 0, 32, 0]);
assert.equal(ok(get([0, 32, 0, 0, 0, 0, 0, 1], 0, "U64", false)), 9007199254740993n);
assert.deepEqual(push(-128, "I8", true), [128]);
assert.deepEqual(push(255, "U8", true), [255]);
assert.deepEqual(push(-2147483648, "I32", true), [0, 0, 0, 128]);
assert.deepEqual(push(4294967295, "U32", false), [255, 255, 255, 255]);
assert.deepEqual(push(-9223372036854775808n, "I64", true), [0, 0, 0, 0, 0, 0, 0, 128]);
assert.deepEqual(push(18446744073709551615n, "U64", false), [255, 255, 255, 255, 255, 255, 255, 255]);

assert.deepEqual(push(-0, "F16", true), [0, 128]);
const negativeHalfZero = ok(get([0, 128], 0, "F16", true));
assert.ok(Object.is(negativeHalfZero, -0));
assert.deepEqual(push(Math.pow(2, -24), "F16", true), [1, 0]);
assert.equal(ok(get([1, 0], 0, "F16", true)), Math.pow(2, -24));
assert.deepEqual(push(1023 * Math.pow(2, -24), "F16", true), [255, 3]);
assert.deepEqual(push(Math.pow(2, -14), "F16", true), [0, 4]);
assert.deepEqual(push(65504, "F16", true), [255, 123]);
assert.equal(ok(get([255, 123], 0, "F16", true)), 65504);
assert.deepEqual(push(-0, "F32", true), [0, 0, 0, 128]);
assert.ok(Object.is(ok(get([0, 0, 0, 128], 0, "F32", true)), -0));
assert.deepEqual(push(1.5, "F32", true), [0, 0, 192, 63]);
assert.equal(ok(get([0, 0, 192, 63], 0, "F32", true)), 1.5);
assert.deepEqual(push(3.4028234663852886e38, "F32", true), [255, 255, 127, 127]);
assert.deepEqual(push(-0, "F64", true), [0, 0, 0, 0, 0, 0, 0, 128]);
assert.ok(Object.is(ok(get([0, 0, 0, 0, 0, 0, 0, 128], 0, "F64", true)), -0));
assert.deepEqual(push(1.5, "F64", true), [0, 0, 0, 0, 0, 0, 248, 63]);
assert.deepEqual(push(Number.MAX_VALUE, "F64", true), [255, 255, 255, 255, 255, 255, 239, 127]);

for (const [bytes, scalar] of [
    [[0, 124], "F16"],
    [[0, 252], "F16"],
    [[1, 124], "F16"],
    [[0, 0, 128, 127], "F32"],
    [[0, 0, 192, 127], "F32"],
    [[0, 0, 0, 0, 0, 0, 240, 127], "F64"],
    [[1, 0, 0, 0, 0, 0, 248, 127], "F64"],
]) {
    assert.equal(err(get(bytes, 0, scalar, true)), 103, `${scalar} non-finite decode`);
}

const sentinel = [170, 1, 2, 187];
assert.equal(err(get(sentinel, -1, "U16", true)), 101);
assert.equal(err(get(sentinel, 0.5, "U16", true)), 101);
assert.equal(err(get(sentinel, 3, "U16", true)), 101);
assert.equal(err(get(sentinel, 2147483647, "U16", true)), 101);
assert.equal(ok(get(sentinel, 2, "U16", true)), 47874);
assert.equal(err(set(sentinel, 3, 7, "U16", true)), 101);
assert.deepEqual(sentinel, [170, 1, 2, 187]);
assert.equal(set(sentinel, 2, 4660, "U16", true).tag, "ok");
assert.deepEqual(sentinel, [170, 1, 52, 18]);

const bigEndian = [0, 0, 0, 0];
assert.equal(set(bigEndian, 0, 513, "U16", false).tag, "ok");
assert.deepEqual(bigEndian, [2, 1, 0, 0]);
assert.equal(ok(get(bigEndian, 0, "U16", false)), 513);

const fixed = __moth_fixed_collection([], 3);
assert.equal(err(get(fixed, 0, "U8", true)), 101);
assert.equal(__moth_collection_push_fixed_le(fixed, 513, "U16", 2).tag, "ok");
assert.deepEqual(fixed.items, [1, 2]);
assert.equal(err(__moth_collection_push_fixed_le(fixed, 7, "U16", 2)), 102);
assert.deepEqual(fixed.items, [1, 2]);
assert.equal(__moth_collection_push_fixed_le(fixed, 9, "U8", 1).tag, "ok");
assert.deepEqual(fixed.items, [1, 2, 9]);
assert.equal(err(__moth_collection_push_fixed_le(fixed, 10, "U8", 1)), 102);
assert.deepEqual(fixed.items, [1, 2, 9]);
const fixedSpare = __moth_fixed_collection([1, 2], 8);
assert.equal(err(get(fixedSpare, 0, "U32", true)), 101);
assert.equal(ok(get(fixedSpare, 1, "U8", true)), 2);
assert.equal(set(fixedSpare, 0, 3, "U16", true).tag, "ok");
assert.deepEqual(fixedSpare.items, [3, 0]);
const fixedTiny = __moth_fixed_collection([], 1);
assert.equal(err(__moth_collection_push_fixed_le(fixedTiny, 1, "U16", 2)), 102);
assert.deepEqual(fixedTiny.items, []);
const fixedWide = __moth_fixed_collection([], 2147483647);
assert.equal(
    __moth_collection_push_fixed_le(fixedWide, 9007199254740993n, "U64", 8).tag,
    "ok"
);
assert.deepEqual(fixedWide.items, [1, 0, 0, 0, 0, 0, 32, 0]);

assert.throws(
    () => __moth_collection_push_growable_le({ length: 2147483647 }, 1, "U8", 1),
    RangeError
);
assert.throws(
    () => __moth_collection_push_growable_le({ length: 2147483646 }, 1, "U16", 2),
    RangeError
);
const growEdge = { length: 2147483645 };
__moth_collection_push_growable_le(growEdge, 513, "U16", 2);
assert.equal(growEdge[2147483645], 1);
assert.equal(growEdge[2147483646], 2);

const original = [7, 1, 2];
const borrowedBinding = __moth_binding(__moth_collection_get(original, 0).value);
const authored = [__moth_read(borrowedBinding)];
assert.deepEqual(original, [7, 1, 2]);
assert.equal(ok(get(authored, 0, "U8", true)), 7);

console.log("byte ok");
})();"#;

    let script = format!("{prelude}\n{byte_helpers}\n{driver}");
    assert_eq!(run_javascript(&script), "byte ok\n");
}
