//! Required-const execution regressions for byte encoding collection operations.
//!
//! WHAT: covers all six spellings, fixed and growable capacity, scalar width and order, exact
//!       builtin error codes and access-witness preservation across successful and failed writes.
//! WHY: byte contents and write atomicity are observable only through live const storage, not AST
//!      selection alone.

use crate::compiler_frontend::ast::Ast;
use crate::compiler_frontend::ast::ast_nodes::NodeKind;
use crate::compiler_frontend::ast::const_values::ConstValuePayload;
use crate::compiler_frontend::ast::expressions::expression_store::{
    ExprId, ExpressionOperationView, ExpressionView,
};
use crate::compiler_frontend::tests::ast_fixture_support::start_function_body;
use crate::compiler_frontend::tests::parse_support::{
    assert_ast_diagnostic, parse_single_file_ast, parse_single_file_ast_diagnostic,
};
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

struct ByteCase {
    type_name: &'static str,
    literal: &'static str,
    zero: &'static str,
    width: usize,
    expected: FixedScalarValue,
    little: &'static [u8],
    big: &'static [u8],
}

fn byte_cases() -> [ByteCase; 8] {
    [
        ByteCase {
            type_name: "I8",
            literal: "-2",
            zero: "0",
            width: 1,
            expected: FixedScalarValue::signed(FixedScalar::I8, -2).expect("I8"),
            little: &[0xFE],
            big: &[0xFE],
        },
        ByteCase {
            type_name: "U16",
            literal: "258",
            zero: "0",
            width: 2,
            expected: FixedScalarValue::unsigned(FixedScalar::U16, 258).expect("U16"),
            little: &[0x02, 0x01],
            big: &[0x01, 0x02],
        },
        ByteCase {
            type_name: "F16",
            literal: "-0.0",
            zero: "0.0",
            width: 2,
            expected: FixedScalarValue::binary_float(FixedScalar::F16, -0.0).expect("F16"),
            little: &[0x00, 0x80],
            big: &[0x80, 0x00],
        },
        ByteCase {
            type_name: "U32",
            literal: "16909060",
            zero: "0",
            width: 4,
            expected: FixedScalarValue::unsigned(FixedScalar::U32, 16_909_060).expect("U32"),
            little: &[0x04, 0x03, 0x02, 0x01],
            big: &[0x01, 0x02, 0x03, 0x04],
        },
        ByteCase {
            type_name: "F32",
            literal: "1.5",
            zero: "0.0",
            width: 4,
            expected: FixedScalarValue::binary_float(FixedScalar::F32, 1.5).expect("F32"),
            little: &[0x00, 0x00, 0xC0, 0x3F],
            big: &[0x3F, 0xC0, 0x00, 0x00],
        },
        ByteCase {
            type_name: "I64",
            literal: "-2",
            zero: "0",
            width: 8,
            expected: FixedScalarValue::signed(FixedScalar::I64, -2).expect("I64"),
            little: &[0xFE, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
            big: &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFE],
        },
        ByteCase {
            type_name: "U64",
            literal: "9007199254740993",
            zero: "0",
            width: 8,
            expected: FixedScalarValue::unsigned(FixedScalar::U64, 9_007_199_254_740_993)
                .expect("U64"),
            little: &[0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x20, 0x00],
            big: &[0x00, 0x20, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01],
        },
        ByteCase {
            type_name: "F64",
            literal: "-1.5",
            zero: "0.0",
            width: 8,
            expected: FixedScalarValue::binary_float(FixedScalar::F64, -1.5).expect("F64"),
            little: &[0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xF8, 0xBF],
            big: &[0xBF, 0xF8, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        },
    ]
}

fn expression_view(ast: &Ast, expression: ExprId) -> ExpressionView<'_> {
    ast.expressions
        .view(expression)
        .expect("fixture expression")
}

fn folded_payload(ast: &Ast) -> &ConstValuePayload {
    let body = start_function_body(ast);
    let NodeKind::VariableDeclaration(declaration) = &body[0].kind else {
        panic!("expected folded result binding");
    };
    let initializer = expression_view(
        ast,
        declaration
            .value
            .initializer()
            .expect("fixture result initializer"),
    );
    let value = match initializer.operation() {
        ExpressionOperationView::Reference(path) => ast
            .const_values
            .value_for_path(&path)
            .expect("folded result path"),
        ExpressionOperationView::Constant(value) => value,
        _ => panic!("expected folded constant result"),
    };
    ast.const_values
        .payload(value)
        .expect("folded result payload")
}

fn folded_bytes(ast: &Ast) -> Vec<u8> {
    let ConstValuePayload::Collection(items) = folded_payload(ast) else {
        panic!("expected folded byte collection");
    };
    items
        .iter()
        .map(|item| {
            let mut shape = *item;
            loop {
                match ast.const_values.payload(shape) {
                    Some(ConstValuePayload::FixedScalar(value)) => {
                        assert_eq!(value.scalar(), FixedScalar::Byte);
                        return u8::try_from(value.as_u64().expect("byte scalar payload"))
                            .expect("byte scalar range");
                    }
                    Some(ConstValuePayload::Coerced(inner)) => shape = *inner,
                    _ => panic!("expected fixed scalar byte item"),
                }
            }
        })
        .collect()
}

fn folded_scalar(ast: &Ast) -> FixedScalarValue {
    let ConstValuePayload::FixedScalar(value) = folded_payload(ast) else {
        panic!("expected folded scalar result");
    };
    *value
}

fn folded_u32(ast: &Ast) -> u32 {
    let value = folded_scalar(ast);
    assert_eq!(value.scalar(), FixedScalar::U32);
    u32::try_from(value.as_u64().expect("U32 scalar payload")).expect("U32 scalar range")
}

#[test]
fn const_byte_push_and_set_use_declared_width_and_order() {
    for case in byte_cases() {
        let push_source = format!(
            "push_bytes #{{-> [Byte]:\n    data ~[Byte] = []\n    word {} = {}\n    ~data.push_le(word)\n    ~data.push_be(word)\n    return data\n}}\nanswer #[Byte] = push_bytes()\nresult = answer\n",
            case.type_name, case.literal
        );
        let (ast, _, _) = parse_single_file_ast(&push_source);
        let mut expected_push = case.little.to_vec();
        expected_push.extend_from_slice(case.big);
        assert_eq!(
            folded_bytes(&ast),
            expected_push,
            "{} push order",
            case.type_name
        );

        let count = case.width * 2;
        let zeros = vec!["0"; count].join(", ");
        let set_source = format!(
            "set_bytes #{{-> [{count} Byte]:\n    data ~[{count} Byte] = [{zeros}]\n    word {} = {}\n    ~data.set_le(0, word) catch {{ }}\n    ~data.set_be({}, word) catch {{ }}\n    return data\n}}\nanswer #[{count} Byte] = set_bytes()\nresult = answer\n",
            case.type_name, case.literal, case.width
        );
        let (ast, _, _) = parse_single_file_ast(&set_source);
        let mut expected_set = case.little.to_vec();
        expected_set.extend_from_slice(case.big);
        assert_eq!(
            folded_bytes(&ast),
            expected_set,
            "{} set order",
            case.type_name
        );
    }
}

#[test]
fn const_byte_get_uses_success_type_for_both_orders() {
    for case in byte_cases() {
        let source = format!(
            "decode_bytes #{{-> {}:\n    data ~[Byte] = []\n    word {} = {}\n    ~data.push_le(word)\n    ~data.push_be(word)\n    le_value {} = data.get_le(0) catch then {}\n    be_value {} = data.get_be({}) catch then {}\n    return if le_value is be_value then le_value else {}\n}}\nanswer #{} = decode_bytes()\nresult = answer\n",
            case.type_name,
            case.type_name,
            case.literal,
            case.type_name,
            case.zero,
            case.type_name,
            case.width,
            case.zero,
            case.zero,
            case.type_name,
        );
        let (ast, _, _) = parse_single_file_ast(&source);
        assert_eq!(
            folded_scalar(&ast),
            case.expected,
            "{} get values",
            case.type_name
        );
    }
}

#[test]
fn const_byte_fixed_push_succeeds_at_exact_width_capacity() {
    let source = "\
fixed_push #{-> [4 Byte]:
    data ~[4 Byte] = []
    word I16 = -2
    ~data.push_le(word) catch { }
    ~data.push_be(word) catch { }
    return data
}
answer #[4 Byte] = fixed_push()
result = answer
";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_eq!(folded_bytes(&ast), vec![0xFE, 0xFF, 0xFF, 0xFE]);
}

#[test]
fn const_byte_failures_report_exact_builtin_codes() {
    let cases = [
        (
            "set bounds",
            "\
set_bounds #{-> U32:
    data ~[Byte] = [1, 2, 3, 4]
    word U16 = 1024
    ~data.set_le(3, word) catch |err| {
        return err.code
    }
    return 0
}
answer #U32 = set_bounds()
result = answer
",
            101u32,
        ),
        (
            "get bounds",
            "\
get_bounds #{-> U32:
    data ~[Byte] = [1, 2]
    bad U16 = data.get_le(1) catch |err| {
        return err.code
    }
    return 0
}
answer #U32 = get_bounds()
result = answer
",
            101u32,
        ),
        (
            "fixed capacity partial width",
            "\
fixed_capacity #{-> U32:
    data ~[3 Byte] = [1, 2]
    word U16 = 1024
    ~data.push_be(word) catch |err| {
        return err.code
    }
    return 0
}
answer #U32 = fixed_capacity()
result = answer
",
            102u32,
        ),
        (
            "non-finite F16 little",
            "\
decode_inf_le #{-> U32:
    data ~[Byte] = [0, 124]
    bad F16 = data.get_le(0) catch |err| {
        return err.code
    }
    return 0
}
answer #U32 = decode_inf_le()
result = answer
",
            103u32,
        ),
        (
            "non-finite F16 big",
            "\
decode_inf_be #{-> U32:
    data ~[Byte] = [124, 0]
    bad F16 = data.get_be(0) catch |err| {
        return err.code
    }
    return 0
}
answer #U32 = decode_inf_be()
result = answer
",
            103u32,
        ),
        (
            "non-finite F32 NaN big",
            "\
decode_nan_be #{-> U32:
    data ~[Byte] = [127, 192, 0, 0]
    bad F32 = data.get_be(0) catch |err| {
        return err.code
    }
    return 0
}
answer #U32 = decode_nan_be()
result = answer
",
            103u32,
        ),
        (
            "non-finite F64 little",
            "\
decode_inf_le #{-> U32:
    data ~[Byte] = [0, 0, 0, 0, 0, 0, 240, 127]
    bad F64 = data.get_le(0) catch |err| {
        return err.code
    }
    return 0
}
answer #U32 = decode_inf_le()
result = answer
",
            103u32,
        ),
    ];
    for (label, source, expected) in cases {
        let (ast, _, _) = parse_single_file_ast(source);
        assert_eq!(folded_u32(&ast), expected, "{label}");
    }
}

#[test]
fn const_byte_failed_operations_and_non_finite_decode_keep_snapshot_valid() {
    let source = "\
unchanged #{-> U16:
    data ~[4 Byte] = [1, 0, 124, 4]
    snapshot = data
    word U16 = 1024
    ~data.set_le(3, word) catch { }
    ~data.push_le(word) catch { }
    recovered F16 = data.get_le(1) catch then 0.0
    first U16 = snapshot.get_le(0) catch then 0
    second U16 = snapshot.get_le(2) catch then 0
    return if recovered is 0.0 then first + second else 0
}
answer #U16 = unchanged()
result = answer
";
    let (ast, _, _) = parse_single_file_ast(source);
    assert_eq!(
        folded_scalar(&ast),
        FixedScalarValue::unsigned(FixedScalar::U16, 1149).expect("U16")
    );
}

#[test]
fn const_byte_set_preserves_disjoint_scalar_and_invalidates_collection_witness() {
    let valid = "\
keep_sibling #{-> U16:
    data ~[Byte] = [1, 2, 3, 4]
    sibling U16 = data.get_le(0) catch then 0
    word U16 = 1024
    ~data.set_le(2, word) catch { }
    return sibling
}
answer #U16 = keep_sibling()
result = answer
";
    let (ast, _, _) = parse_single_file_ast(valid);
    assert_eq!(
        folded_scalar(&ast),
        FixedScalarValue::unsigned(FixedScalar::U16, 513).expect("U16")
    );

    let invalidated = "\
invalidated #{-> I32:
    data ~[Byte] = [1, 2, 3, 4]
    snapshot = data
    word U16 = 1024
    ~data.set_le(2, word) catch { }
    return snapshot.length()
}
result #I32 = invalidated()
";
    let failure = parse_single_file_ast_diagnostic(invalidated);
    assert_ast_diagnostic(
        &failure,
        "MOTH-BORROW-0010",
        Some("invalid_const_access.invalidated_reference"),
    );
}

#[test]
fn const_byte_append_advances_structural_generation_for_element_capture() {
    let source = "\
invalidated_append #{-> Byte:
    data ~[Byte] = [1, 2]
    first Byte = data.get(0) catch then 0
    word U16 = 1024
    ~data.push_le(word)
    return first
}
result #Byte = invalidated_append()
";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(
        &failure,
        "MOTH-BORROW-0010",
        Some("invalid_const_access.invalidated_reference"),
    );
}

#[test]
fn const_byte_set_replaces_read_only_edge_with_valid_origin_and_untouched_get() {
    let valid = "\
Holder = (data [Byte])
overwrite #{-> [Byte]:
    source ~[Byte] = [7]
    origin Byte = source.get(0) catch then 0
    holder ~= Holder([origin, 2, 3, 4])
    sibling Byte = holder.data.get(2) catch then 0
    word U16 = 1024
    ~holder.data.set_le(0, word) catch { }
    return [origin, sibling]
}
answer #[Byte] = overwrite()
result = answer
";
    let (ast, _, _) = parse_single_file_ast(valid);
    assert_eq!(folded_bytes(&ast), vec![7, 3]);

    let stale = "\
Holder = (data [Byte])
overwrite #{-> Byte:
    source ~[Byte] = [7]
    origin Byte = source.get(0) catch then 0
    holder ~= Holder([origin, 2, 3, 4])
    first Byte = holder.data.get(0) catch then 0
    word U16 = 1024
    ~holder.data.set_le(0, word) catch { }
    return first
}
answer #Byte = overwrite()
result = answer
";
    let failure = parse_single_file_ast_diagnostic(stale);
    assert_ast_diagnostic(
        &failure,
        "MOTH-BORROW-0010",
        Some("invalid_const_access.invalidated_reference"),
    );
}

#[test]
fn const_byte_operations_reject_module_constant_initializers() {
    let source = "\
output #U16 = if true {
    data ~[Byte] = [1, 2, 3, 4]
    word U16 = 1024
    ~data.set_le(0, word) catch { }
    value U16 = data.get_le(0) catch then 0
    then value
else:
    then 0
}
result = output
";
    let failure = parse_single_file_ast_diagnostic(source);
    assert_ast_diagnostic(
        &failure,
        "MOTH-RULE-0053",
        Some("compile_time_evaluation_error.constant_initializer_not_foldable"),
    );
}
