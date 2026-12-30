//! Ordinary-source Stage 4 tests for byte member selection and scalar evidence.
//! Byte contents, range checking and write atomicity belong to execution tests.

use crate::compiler_frontend::ast::Ast;
use crate::compiler_frontend::ast::ast_nodes::{AstNode, NodeKind};
use crate::compiler_frontend::ast::const_values::ConstValuePayload;
use crate::compiler_frontend::ast::expressions::expression_store::{
    ExpressionOperationView, ExpressionView, ResolvedCallableTarget,
};
use crate::compiler_frontend::builtins::{
    ByteOrder::{Big, Little},
    CollectionBuiltinOp,
    CollectionBuiltinOp::{ByteGet, BytePushFixed, BytePushGrowable, ByteSet, Get, PushGrowable},
};
use crate::compiler_frontend::compiler_errors::{CompilationOutcome, CompilationResult};
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    calls_data::{
        InvalidBuiltinCallView, InvalidCallShapeView, InvalidReceiverCallView,
        invalid_call_shape_reason,
    },
    choices_control_flow::{InvalidFallibleHandlingCode, InvalidFallibleHandlingView},
    generics_traits_api::{InvalidTraitConformanceShape, InvalidTraitConformanceView},
    types_borrows_targets::TypeMismatchView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::view::DiagnosticView;
use crate::compiler_frontend::compiler_messages::{
    DiagnosticSeverity, InvalidBuiltinCallReason, InvalidCallShapeReason,
    InvalidReceiverCallReason, ReceiverCallKind, TypeMismatchContext,
};
use crate::compiler_frontend::datatypes::display::{TypeDisplayShape, TypeDisplayView};
use crate::compiler_frontend::datatypes::ids::{TypeId, builtin_type_ids};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::tests::ast_fixture_support::{
    function_body_by_name, function_signature_by_name,
};
use crate::compiler_frontend::tests::parse_support::{
    LayoutSite, ast_error_count, ast_error_label_spans, ast_error_primary_span,
    first_ast_error_view, parse_single_file_ast, parse_single_file_ast_diagnostic,
};
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalar::*};

fn expressions<'a>(ast: &'a Ast, body: &[AstNode]) -> impl Iterator<Item = ExpressionView<'a>> {
    let mut roots = Vec::new();
    for statement in body {
        statement.visit_expression_ids(&mut |id| roots.push(id));
    }
    roots.reverse();
    std::iter::from_fn(move || {
        let expression = ast
            .expressions
            .view(roots.pop()?)
            .expect("fixture expression");
        let next = roots.len();
        expression.visit_children(|child| roots.push(child.id()));
        roots[next..].reverse();
        Some(expression)
    })
}

#[track_caller]
fn assert_collection_calls<'a>(
    ast: &'a Ast,
    body: &[AstNode],
    error_type: TypeId,
    expected: &[(CollectionBuiltinOp, &[FixedScalar], Option<FixedScalar>)],
) -> Vec<ExpressionView<'a>> {
    let calls: Vec<_> = expressions(ast, body)
        .filter(|expression| {
            matches!(
                expression.operation(),
                ExpressionOperationView::CollectionBuiltin { .. }
            )
        })
        .collect();
    assert_eq!(calls.len(), expected.len());
    for (&call, &(operation, argument_types, success)) in calls.iter().zip(expected) {
        let ExpressionOperationView::CollectionBuiltin {
            facts, arguments, ..
        } = call.operation()
        else {
            unreachable!("only collection calls were collected");
        };
        assert_eq!(facts.operation, operation);
        assert_eq!(
            call.success_types(),
            success.map(builtin_type_ids::fixed_scalar).as_slice(),
            "{operation:?}"
        );
        let fallible = matches!(operation, Get | ByteGet(_) | ByteSet(_) | BytePushFixed(_));
        assert_eq!(
            call.error_type(),
            fallible.then_some(error_type),
            "{operation:?}"
        );
        assert_eq!(arguments.len(), argument_types.len(), "{operation:?}");
        for (argument, &data_type) in arguments.iter().zip(argument_types) {
            assert_eq!(
                argument.value().success_types(),
                &[builtin_type_ids::fixed_scalar(data_type)],
                "{operation:?}"
            );
        }
    }
    calls
}

#[track_caller]
fn assert_source_collection_calls(
    source: &str,
    function: &str,
    expected: &[(CollectionBuiltinOp, &[FixedScalar], Option<FixedScalar>)],
) {
    let (ast, paths, strings) = parse_single_file_ast(source);
    let signature = function_signature_by_name(&ast, &paths, &strings, function);
    let error = signature
        .return_contract
        .ordinary()
        .unwrap()
        .error()
        .unwrap();
    let body = function_body_by_name(&ast, &paths, &strings, function);
    assert_collection_calls(&ast, body, error, expected);
}

#[track_caller]
fn expect_error<'a>(failure: &'a CompilationResult<()>, code: &str) -> DiagnosticView<'a> {
    let diagnostic = first_ast_error_view(failure);
    assert_eq!(diagnostic.descriptor().code, code, "{failure:?}");
    assert_eq!(ast_error_count(failure), 1, "{failure:?}");
    diagnostic
}

#[track_caller]
fn assert_builtin_error(
    source: &str,
    method: &str,
    reason: InvalidBuiltinCallReason,
) -> SourceSpan {
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = expect_error(&failure, "MOTH-RULE-0046");
    let facts = diagnostic
        .family_view::<InvalidBuiltinCallView>()
        .expect("builtin diagnostic");
    assert_eq!(facts.reason, reason, "{source}");
    let Ok(CompilationOutcome::Diagnosed(reports)) = &failure else {
        unreachable!("a source diagnostic was inspected");
    };
    let (report, _) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .expect("one error");
    let name = facts.builtin_name.expect("diagnostic names the builtin");
    assert_eq!(report.context().strings().resolve(name), method, "{source}");
    ast_error_primary_span(diagnostic).expect("diagnostic has an authored site")
}

#[test]
fn unaligned_header_selects_byte_operations_in_both_orders() {
    let (ast, paths, strings) = parse_single_file_ast(
        r#"
Header = (kind U8, count U16)

header_case {
    original Header -> U16, U16, Error!
:
    little ~[Byte] = []
    big ~[Byte] = []
    ~little.push(cast original.kind)
    ~big.push(cast original.kind)
    ~little.push_le(original.count)
    ~big.push_be(original.count)
    old_le U16 = little.get_le(1)!
    old_be U16 = big.get_be(1)!
    replacement U16 = 1024
    ~little.set_le(1, replacement)!
    ~big.set_be(1, replacement)!
    return old_le, old_be
}
"#,
    );
    let signature = function_signature_by_name(&ast, &paths, &strings, "header_case");
    let error = signature
        .return_contract
        .ordinary()
        .unwrap()
        .error()
        .unwrap();
    let body = function_body_by_name(&ast, &paths, &strings, "header_case");
    let calls = assert_collection_calls(
        &ast,
        body,
        error,
        &[
            (PushGrowable, &[Byte], None),
            (PushGrowable, &[Byte], None),
            (BytePushGrowable(Little), &[U16], None),
            (BytePushGrowable(Big), &[U16], None),
            (ByteGet(Little), &[I32], Some(U16)),
            (ByteGet(Big), &[I32], Some(U16)),
            (ByteSet(Little), &[I32, U16], None),
            (ByteSet(Big), &[I32, U16], None),
        ],
    );
    for call in calls {
        let ExpressionOperationView::CollectionBuiltin {
            facts, arguments, ..
        } = call.operation()
        else {
            unreachable!("only collection calls were collected");
        };
        if !matches!(facts.operation, ByteGet(_) | ByteSet(_)) {
            continue;
        }
        let offset = arguments.iter().next().expect("get/set offset").value();
        let ExpressionOperationView::Constant(offset) = offset.operation() else {
            panic!("expected a literal byte offset");
        };
        let Some(ConstValuePayload::FixedScalar(offset)) = ast.const_values.payload(offset) else {
            panic!("expected a fixed integer byte offset");
        };
        assert_eq!(offset.as_i64(), Some(1));
    }
}

#[test]
fn short_and_exact_fit_fixed_append_share_the_fallible_operation() {
    for capacity in [3, 4] {
        let source = format!(
            r#"
append {{
    value U16 -> Error!
:
    data ~[{capacity} Byte] = [170, 85]
    ~data.push_be(value) catch {{
    }}
}}
"#
        );
        assert_source_collection_calls(&source, "append", &[(BytePushFixed(Big), &[U16], None)]);
    }
}

#[test]
fn later_use_does_not_select_an_untyped_read() {
    let source = r#"
untyped {
    data [Byte] -> U16, Error!
:
    x = data.get_le(0)!
    return x
}
"#;
    let span = assert_builtin_error(
        source,
        "get_le",
        InvalidBuiltinCallReason::ByteReadTypeRequired,
    );
    assert_eq!(span, LayoutSite::first("get_le").span_in(source));

    assert_source_collection_calls(
        &source.replace("x =", "x U16 ="),
        "untyped",
        &[(ByteGet(Little), &[I32], Some(U16))],
    );
}

#[test]
fn all_eligible_scalars_keep_their_exact_types_in_both_orders() {
    // One ordinary source spelling per scalar from the independent byte vectors.
    for (data_type, name, literal) in [
        (I8, "I8", "-2"),
        (U8, "U8", "255"),
        (I16, "I16", "-2"),
        (U16, "U16", "513"),
        (I32, "I32", "-2"),
        (U32, "U32", "16909060"),
        (I64, "I64", "-2"),
        (U64, "U64", "9007199254740993"),
        (F16, "F16", "1.5"),
        (F32, "F32", "1.5"),
        (F64, "F64", "1.5"),
    ] {
        let source = format!(
            r#"
encode_and_decode {{
    data ~[16 Byte], offset I32 -> {name}, {name}, Error!
:
    value {name} = {literal}
    ~data.push_le(value)!
    ~data.push_be(value)!
    return data.get_le(offset)!, data.get_be(offset)!
}}
"#
        );
        assert_source_collection_calls(
            &source,
            "encode_and_decode",
            &[
                (BytePushFixed(Little), &[data_type], None),
                (BytePushFixed(Big), &[data_type], None),
                (ByteGet(Little), &[I32], Some(data_type)),
                (ByteGet(Big), &[I32], Some(data_type)),
            ],
        );
    }
}

#[test]
fn binding_return_argument_and_field_receivers_supply_byte_read_width() {
    let source = r#"
Octet as Byte
Bytes as [Octet]
Word as U16
Header = (count Word)

check_code {
    value U32 -> Bool
:
    return value is 0
}

read_contexts {
    data ~Bytes, offset I32, word Word -> I16, Error!
:
    ~data.push_le(word)
    annotated Word = data.get_le(offset) catch then 0
    propagated = check_code(data.get_be(offset)!)
    recovered = check_code(data.get_be(offset)) catch then false
    header = Header(count = data.get_le(offset)!)
    recovered_header = Header(count = data.get_be(offset)) catch then Header(0)
    return data.get_le(offset)!
}
"#;
    assert_source_collection_calls(
        source,
        "read_contexts",
        &[
            (BytePushGrowable(Little), &[U16], None),
            (ByteGet(Little), &[I32], Some(U16)),
            (ByteGet(Big), &[I32], Some(U32)),
            (ByteGet(Big), &[I32], Some(U32)),
            (ByteGet(Little), &[I32], Some(U16)),
            (ByteGet(Big), &[I32], Some(U16)),
            (ByteGet(Little), &[I32], Some(I16)),
        ],
    );
}

#[test]
fn byte_read_assignment_uses_the_target_instead_of_the_function_return_type() {
    let source = r#"
read_into {
    data [Byte] -> U32, Error!
:
    count ~U16 = 0
    ~count = data.get_be(0)!
    return cast count
}
"#;
    assert_source_collection_calls(source, "read_into", &[(ByteGet(Big), &[I32], Some(U16))]);
}

#[test]
fn a_prior_assignment_can_supply_a_pending_targets_read_width() {
    let source = r#"
read {data [Byte], seed U16 -> U32, Error!:
    count ~= 0
    ~count = seed
    ~count = data.get_be(0)!
    return 0
}
"#;
    assert_source_collection_calls(source, "read", &[(ByteGet(Big), &[I32], Some(U16))]);
    // With a literal leaf the assignment itself still needs the target type:
    // `seed + 0` could produce a wider result under a later exact receiver.
    for pending in ["", "    ~count = seed + 0\n"] {
        assert_builtin_error(
            &source.replace("    ~count = seed\n", pending),
            "get_be",
            InvalidBuiltinCallReason::ByteReadTypeRequired,
        );
    }
}

#[test]
fn byte_width_preflight_preserves_the_authored_error_boundary() {
    let source = r#"
T = {}
pick {left T, right T -> T: return left}
load {offset I32 -> U16, Error!: return 1}
pass_word {value U16 -> U16: return value}
write {data ~[Byte] -> Error!:
    index = 0
    ~data.set_le(0, pick(42, pass_word(load(index)) + 1)) catch {}
}
"#;
    assert_source_collection_calls(source, "write", &[(ByteSet(Little), &[I32, U16], None)]);
    let unhandled = source.replace(" catch {}", "!");
    let failure = parse_single_file_ast_diagnostic(&unhandled);
    let diagnostic = expect_error(&failure, "MOTH-RULE-0051");
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(LayoutSite::nth("load", 1).span_in(&unhandled))
    );
}

#[test]
fn a_typed_generic_sibling_selects_the_byte_read_width_in_either_argument_order() {
    let source = r#"
T = {}

pick {
    left T, right T -> T
:
    return left
}

read {
    data [Byte], word U16 -> Error!
:
    first = pick(data.get_le(0)!, word)
    second = pick(word, data.get_le(0)!)
    offset = 1
    third = pick(data.get_be(offset)!, word)
}
"#;
    assert_source_collection_calls(
        source,
        "read",
        &[
            (ByteGet(Little), &[I32], Some(U16)),
            (ByteGet(Little), &[I32], Some(U16)),
            (ByteGet(Big), &[I32], Some(U16)),
        ],
    );

    let invalid = source.replace("word U16", "word Bool");
    let span = assert_builtin_error(
        &invalid,
        "get_le",
        InvalidBuiltinCallReason::InvalidByteScalar,
    );
    assert_eq!(span, LayoutSite::first("get_le").span_in(&invalid));
}

#[test]
fn a_retained_fallible_sibling_supplies_the_width_but_keeps_its_error() {
    let source = r#"
T = {}
pick {left T, right T -> T: return left}
read {data [Byte], words [U16] -> Error!:
    offset = 1
    first = pick(data.get_le(0), words.get(offset)) catch then 0
    second = pick(words.get(offset), data.get_be(0)) catch then 0
}
"#;
    assert_source_collection_calls(
        source,
        "read",
        &[
            (ByteGet(Little), &[I32], Some(U16)),
            (Get, &[I32], Some(U16)),
            (Get, &[I32], Some(U16)),
            (ByteGet(Big), &[I32], Some(U16)),
        ],
    );
    let unhandled = source
        .replace("data.get_le(0)", "data.get_le(0)!")
        .replacen(" catch then 0", "", 1);
    assert_builtin_error(
        &unhandled,
        "get",
        InvalidBuiltinCallReason::UnhandledFallibleCall,
    );
}

#[test]
fn two_byte_reads_cannot_infer_each_others_width_through_a_generic_call() {
    let source = r#"
T = {}

pick {
    left T, right T -> T
:
    return left
}

read {
    data [Byte] -> U16, Error!
:
    word = pick(data.get_le(0)!, data.get_be(2)!)
    return word
}
"#;
    let span = assert_builtin_error(
        source,
        "get_le",
        InvalidBuiltinCallReason::ByteReadTypeRequired,
    );
    assert_eq!(span, LayoutSite::first("get_le").span_in(source));
}

#[test]
fn a_typed_generic_peer_fixes_the_width_without_typing_nested_operands() {
    let source = r#"
T = {}
pick {left T, right T -> T: return left}
write {data ~[Byte], word I32 -> Error!:
    n = 42
    ~data.push_le(pick(word, n + 1))
}
"#;
    assert_source_collection_calls(source, "write", &[(BytePushGrowable(Little), &[I32], None)]);
    let failure = parse_single_file_ast_diagnostic(&source.replace("word I32", "word U16"));
    let diagnostic = expect_error(&failure, "MOTH-RULE-0057");
    assert_eq!(
        diagnostic.reason_key(),
        Some("invalid_generic_instantiation.conflicting_inference")
    );
}

#[test]
fn a_forward_peer_selects_the_width_in_either_argument_order() {
    let source = r#"
T = {}
pick {left T, right T -> T: return left}
pass_word {value I32 -> I32: return value}
write {data ~[Byte] -> Error!:
    index = 0
    n = 42
    ~data.push_le(pick(pass_word(index) + 1, n + 1))
    ~data.push_le(pick(n + 1, pass_word(index) + 1))
}
"#;
    assert_source_collection_calls(
        source,
        "write",
        &[(BytePushGrowable(Little), &[I32][..], None); 2],
    );
    assert_builtin_error(
        &source.replace("pass_word(index)", "index"),
        "push_le",
        InvalidBuiltinCallReason::ByteWriteTypeRequired,
    );
}

#[test]
fn a_pending_counter_supplies_its_bound_type_to_linked_literals() {
    for (arguments, scalar) in [
        ("1, i", U16),
        ("i, 1", U16),
        ("n, i", U16),
        ("step, i", I16),
        ("i, step", I16),
    ] {
        let source = format!(
            r#"
T = {{}}
pick {{left T, right T -> T: return left}}
write {{data ~[Byte] -> Error!:
    bound {scalar:?} = 4
    n = 1
    step = 1
    loop to bound by step |i| {{ ~data.push_le(pick({arguments})) }}
}}
"#
        );
        let (ast, paths, strings) = parse_single_file_ast(&source);
        let body = function_body_by_name(&ast, &paths, &strings, "write");
        let NodeKind::RangeLoop { body, .. } = &body[3].kind else {
            panic!("expected a range");
        };
        let signature = function_signature_by_name(&ast, &paths, &strings, "write");
        let calls = assert_collection_calls(
            &ast,
            body,
            signature
                .return_contract
                .ordinary()
                .unwrap()
                .error()
                .unwrap(),
            &[(BytePushGrowable(Little), &[scalar], None)],
        );
        let ExpressionOperationView::CollectionBuiltin { arguments, .. } = calls[0].operation()
        else {
            panic!("expected a byte append");
        };
        let ExpressionOperationView::Call(call) =
            arguments.iter().next().unwrap().value().operation()
        else {
            panic!("expected a generic selection");
        };
        assert_eq!(call.arguments().len(), 2);
        for argument in call.arguments().iter() {
            assert_eq!(
                argument.value().success_types(),
                &[builtin_type_ids::fixed_scalar(scalar)]
            );
        }
    }
}

#[test]
fn retained_integer_call_division_has_an_independent_float_result() {
    let source = r#"
T = {}
pick {left T, right T -> T: return left}
pass_word {value I32 -> I32: return value}
write {data ~[Byte] -> Error!:
    index = 0
    n = 42
    ~data.push_le(pick(pass_word(index) / n, 1.0))
    ~data.push_le(pick(1.0, pass_word(index) / n))
}
"#;
    assert_source_collection_calls(
        source,
        "write",
        &[(BytePushGrowable(Little), &[F64][..], None); 2],
    );
}

#[test]
fn a_generic_call_can_forward_an_integer_domain_but_not_a_default_width() {
    let source = r#"
T = {}
identity {value T -> T: return value}
write {data ~[Byte], delta F64 -> Error!:
    n = 20
    ~data.push_le((identity(n) / 4) + delta)
}
"#;
    assert_source_collection_calls(source, "write", &[(BytePushGrowable(Little), &[F64], None)]);
    for invalid in [
        source.replace("(identity(n) / 4) + delta", "identity(n)"),
        source.replace("n = 20", "n = 20.5"),
    ] {
        assert_builtin_error(
            &invalid,
            "push_le",
            InvalidBuiltinCallReason::ByteWriteTypeRequired,
        );
    }
}

#[test]
fn a_pending_counter_takes_width_from_its_bounds_not_its_step() {
    let source = r#"
write {data ~[Byte] -> Error!:
    bound = 4
    step = 1
    loop to bound by step |i| { ~data.push_le(i) }
}
"#;
    assert_builtin_error(
        source,
        "push_le",
        InvalidBuiltinCallReason::ByteWriteTypeRequired,
    );
    let (ast, paths, strings) =
        parse_single_file_ast(&source.replace("bound = 4", "bound U16 = 4"));
    let body = function_body_by_name(&ast, &paths, &strings, "write");
    let NodeKind::RangeLoop { body, .. } = &body[2].kind else {
        panic!("expected a range");
    };
    let signature = function_signature_by_name(&ast, &paths, &strings, "write");
    assert_collection_calls(
        &ast,
        body,
        signature
            .return_contract
            .ordinary()
            .unwrap()
            .error()
            .unwrap(),
        &[(BytePushGrowable(Little), &[U16], None)],
    );
}

#[test]
fn byte_reads_receive_the_whole_slot_not_a_surrounding_operator() {
    let source = r#"
read {data [Byte] -> U32, Error!:
    words [U16] = [data.get_be(0)!]
    return ((data)).get_le(1)!
}
"#;
    assert_source_collection_calls(
        source,
        "read",
        &[
            (ByteGet(Big), &[I32], Some(U16)),
            (ByteGet(Little), &[I32], Some(U32)),
        ],
    );
    for operand in ["1 + (data).get_le(1)!", "(data.get_le(1)!) + 1"] {
        assert_builtin_error(
            &source.replace("((data)).get_le(1)!", operand),
            "get_le",
            InvalidBuiltinCallReason::ByteReadTypeRequired,
        );
    }
}

#[test]
fn byte_read_uses_the_exact_field_of_a_pending_capture() {
    let source = r#"
T = {}
Event of T = (label U16 : Open = (amount T))
open_event {label U16, amount T -> Event of T: return Event::Open(label, amount)}
run {data [Byte] -> U32, Error!:
    event ~= open_event(0, 1)
    if event is Open |~label| { ~label = data.get_be(0)! }
    return 0
}
"#;
    let (ast, paths, strings) = parse_single_file_ast(source);
    let body = function_body_by_name(&ast, &paths, &strings, "run");
    let NodeKind::Match { arms, .. } = &body[1].kind else {
        panic!("expected a captured event");
    };
    let signature = function_signature_by_name(&ast, &paths, &strings, "run");
    assert_collection_calls(
        &ast,
        &arms[0].body,
        signature
            .return_contract
            .ordinary()
            .unwrap()
            .error()
            .unwrap(),
        &[(ByteGet(Big), &[I32], Some(U16))],
    );
}

#[test]
fn byte_read_assignment_retains_the_member_for_the_setter_repair() {
    for method in ["get_le", "get_be"] {
        let source = format!("data ~[Byte] = []\ndata.{method}(0) = 1\n");
        let span = assert_builtin_error(
            &source,
            method,
            InvalidBuiltinCallReason::ByteReadNotWritable,
        );
        assert_eq!(span, LayoutSite::first(method).span_in(&source));
    }
}

#[test]
fn byte_writes_resolve_later_exact_uses_and_keep_typed_arithmetic() {
    let source = r#"
write_widths {
    data ~[Byte], extra U16 -> U64, U16, Error!
:
    later = 9007199254740993
    ~data.push_be(later)
    pending = 513
    copied = copy pending
    ~data.set_le(1, copied)!
    ~data.push_le(extra + 1)
    return later, pending
}
"#;
    assert_source_collection_calls(
        source,
        "write_widths",
        &[
            (BytePushGrowable(Big), &[U64], None),
            (ByteSet(Little), &[I32, U16], None),
            (BytePushGrowable(Little), &[U16], None),
        ],
    );
}

#[test]
fn byte_writes_do_not_use_ordinary_numeric_defaults() {
    for (setup, call, method, value) in [
        ("", "~data.push_le(42)", "push_le", LayoutSite::first("42")),
        (
            "",
            "~data.set_be(0, 0.5)!",
            "set_be",
            LayoutSite::first("0.5"),
        ),
        (
            "width = 42\n",
            "~data.push_be(width)",
            "push_be",
            LayoutSite::nth("width", 1),
        ),
        (
            "width = 0.5\ncopied = copy width\n",
            "~data.push_le(copied)",
            "push_le",
            LayoutSite::nth("copied", 1),
        ),
    ] {
        let source = format!("data ~[Byte] = []\n{setup}{call}\n");
        let span = assert_builtin_error(
            &source,
            method,
            InvalidBuiltinCallReason::ByteWriteTypeRequired,
        );
        assert_eq!(span, value.span_in(&source), "{source}");
    }
}

#[test]
fn recovered_byte_writes_require_independent_width_evidence() {
    for (body, witness, member, expected) in [
        (
            "words = [42]\n    ~data.set_le(0, words.get(0)) catch {}",
            "typed [U16] = words",
            "set_le",
            &[
                (ByteSet(Little), &[I32, U16][..], None),
                (Get, &[I32][..], Some(U16)),
            ][..],
        ),
        (
            "seed = 42\n    next = seed + 1 catch then 0\n    ~data.push_le(next)",
            "typed U16 = seed",
            "push_le",
            &[(BytePushGrowable(Little), &[U16][..], None)][..],
        ),
    ] {
        let source =
            |extra| format!("write {{data ~[Byte] -> Error!:\n    {body}\n    {extra}\n}}\n");
        assert_builtin_error(
            &source(""),
            member,
            InvalidBuiltinCallReason::ByteWriteTypeRequired,
        );
        assert_source_collection_calls(&source(witness), "write", expected);
    }
    assert_source_collection_calls(
        r#"
write {data ~[Byte] -> Error!:
    seed = 42
    ratio = seed / 1 catch then 0
    ~data.push_le(ratio)
    words = [42]
    other = words.get(0) / 1 catch then 0
    ~data.push_be(other)
}
"#,
        "write",
        &[
            (BytePushGrowable(Little), &[F64], None),
            (Get, &[I32], Some(I32)),
            (BytePushGrowable(Big), &[F64], None),
        ],
    );
}

#[test]
fn optional_payload_propagation_does_not_default_a_byte_write() {
    let source = r#"
T = {}

maybe {
    value T -> T?
:
    return value
}

write {
    data ~[Byte] -> U16?
:
    ~data.push_le(maybe(42)?)
    return 0
}
"#;
    assert_builtin_error(
        source,
        "push_le",
        InvalidBuiltinCallReason::ByteWriteTypeRequired,
    );

    let source = source.replace(
        "    ~data.push_le(maybe(42)?)",
        "    pending = 42\n    ~data.push_le(maybe(pending)?)\n    word U16 = pending",
    );
    let (ast, paths, strings) = parse_single_file_ast(&source);
    let body = function_body_by_name(&ast, &paths, &strings, "write");
    let (operation, arguments) = expressions(&ast, body)
        .find_map(|expression| match expression.operation() {
            ExpressionOperationView::CollectionBuiltin {
                facts, arguments, ..
            } => Some((facts.operation, arguments)),
            _ => None,
        })
        .expect("append of the resolved payload");
    assert_eq!(operation, BytePushGrowable(Little));
    let payload = arguments.iter().next().expect("payload argument").value();
    assert_eq!(
        payload.success_types(),
        &[builtin_type_ids::fixed_scalar(U16)]
    );
}

#[test]
fn conflicting_width_constraints_keep_both_exact_receiving_witnesses() {
    let source = r#"
take_u16 {value U16:}
take_u32 {value U32:}

write_conflict {
    data ~[Byte]
:
    word_value = 42
    ~data.push_le(word_value)
    take_u16(word_value)
    take_u32(word_value)
}
"#;
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = expect_error(&failure, "MOTH-TYPE-0001");
    let facts = diagnostic
        .family_view::<TypeMismatchView>()
        .expect("type mismatch facts");
    assert_eq!(facts.context, TypeMismatchContext::General);
    assert_eq!(
        diagnostic.types().shape(facts.expected),
        TypeDisplayShape::FixedScalar(U16)
    );
    assert_eq!(
        diagnostic.types().shape(facts.found),
        TypeDisplayShape::FixedScalar(U32)
    );
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(LayoutSite::nth("word_value", 3).span_in(source))
    );
    assert!(
        ast_error_label_spans(diagnostic)
            .contains(&Some(LayoutSite::nth("word_value", 2).span_in(source)))
    );
}

#[test]
fn numeric_limits_must_guarantee_eligible_byte_scalars() {
    let template = r#"
Scalar = LIMIT

transcode {
    data ~[Byte], value Scalar -> Scalar, Error!
:
    ~data.push_be(value)
    return data.get_le(0)!
}
"#;
    for (limit, name, scalar) in [
        ("INTEGER", "I8", I8),
        ("SIGNED_INTEGER", "I16", I16),
        ("INT_16_PLUS", "U16", U16),
        ("INT_32_PLUS", "U32", U32),
        ("FLOAT", "F16", F16),
        ("FLOAT_32_PLUS", "F32", F32),
    ] {
        let mut source = template.replace("LIMIT", limit);
        source.push_str(&format!(
            r#"
invoke {{
    data ~[Byte], value {name} -> {name}, Error!
:
    return transcode(~data, value)!
}}
"#
        ));
        let (ast, paths, strings) = parse_single_file_ast(&source);
        let body = function_body_by_name(&ast, &paths, &strings, "invoke");
        let call_expression = expressions(&ast, body)
            .find(|expression| matches!(expression.operation(), ExpressionOperationView::Call(_)))
            .expect("concrete use of the checked template");
        let ExpressionOperationView::Call(call) = call_expression.operation() else {
            unreachable!("the iterator selects source calls");
        };
        let scalar_id = builtin_type_ids::fixed_scalar(scalar);
        assert_eq!(call_expression.success_types(), &[scalar_id]);
        let encoded = call.arguments().iter().nth(1).expect("scalar argument");
        assert_eq!(encoded.value().success_types(), &[scalar_id]);
    }

    let invalid = template.replace("LIMIT", "NUMERIC");
    assert_builtin_error(
        &invalid,
        "push_be",
        InvalidBuiltinCallReason::InvalidByteScalar,
    );
    let read_only = invalid.replace("    ~data.push_be(value)\n", "");
    assert_builtin_error(
        &read_only,
        "get_le",
        InvalidBuiltinCallReason::InvalidByteScalar,
    );
}

#[test]
fn structural_byte_append_requires_the_matching_collection_shape() {
    let source = r#"
APPEND_WORD = {
    push_be {~This, value U16 -> Error!},
}

append_word {
    data ~APPEND_WORD, value U16 -> Error!
:
    ~data.push_be(value = value)!
}

invoke {
    data ~[3 Byte], value U16 -> Error!
:
    append_word(~data, value)!
}
"#;
    let (ast, paths, strings) = parse_single_file_ast(source);
    let body = function_body_by_name(&ast, &paths, &strings, "invoke");
    let call = expressions(&ast, body)
        .find_map(|expression| match expression.operation() {
            ExpressionOperationView::Call(call) => Some(call),
            _ => None,
        })
        .expect("concrete use of the structural requirement");
    let signature = function_signature_by_name(&ast, &paths, &strings, "invoke");
    assert_eq!(
        call.metadata().error_type,
        signature.return_contract.ordinary().unwrap().error()
    );

    let failure = parse_single_file_ast_diagnostic(&source.replace("[3 Byte]", "[Byte]"));
    let diagnostic = expect_error(&failure, "MOTH-RULE-0073");
    let facts = diagnostic
        .family_view::<InvalidTraitConformanceView>()
        .expect("structural mismatch");
    assert_eq!(
        facts.shape,
        InvalidTraitConformanceShape::ReturnCountMismatch {
            expected: 1,
            found: 0,
        }
    );
}

#[test]
fn wrong_receiver_element_and_ineligible_scalars_are_not_converted() {
    assert_builtin_error(
        "data [U8] = [1, 2]\nvalue U16 = data.get_be(0)!\n",
        "get_be",
        InvalidBuiltinCallReason::ByteReceiverRequired,
    );
    for data_type in ["Byte", "Dec2", "Bool", "Char", "Record", "U16?"] {
        let source = format!(
            r#"
Record = (field U16)

read {{
    data [Byte] -> {data_type}, Error!
:
    return data.get_le(0)!
}}
"#
        );
        assert_builtin_error(
            &source,
            "get_le",
            InvalidBuiltinCallReason::InvalidByteScalar,
        );
        let source = format!(
            r#"
Record = (field U16)

write {{
    data ~[Byte], value {data_type}
:
    ~data.push_be(value)
}}
"#
        );
        assert_builtin_error(
            &source,
            "push_be",
            InvalidBuiltinCallReason::InvalidByteScalar,
        );
    }

    let source = "data [Byte] = [1, 2]\nposition U16 = 0\nvalue U16 = data.get_be(position)!\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = expect_error(&failure, "MOTH-TYPE-0001");
    let facts = diagnostic
        .family_view::<TypeMismatchView>()
        .expect("exact offset type mismatch");
    assert_eq!(facts.context, TypeMismatchContext::ReceiverArgument);
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(LayoutSite::nth("position", 1).span_in(source))
    );
    assert_eq!(
        diagnostic.types().shape(facts.expected),
        TypeDisplayShape::FixedScalar(I32)
    );
    assert_eq!(
        diagnostic.types().shape(facts.found),
        TypeDisplayShape::FixedScalar(U16)
    );
}

#[test]
fn byte_members_use_ordinary_access_arity_and_positional_arguments() {
    let source = "data ~[Byte] = []\nword U16 = 513\ndata.push_le(word)\n";
    let failure = parse_single_file_ast_diagnostic(source);
    let diagnostic = expect_error(&failure, "MOTH-RULE-0047");
    let facts = diagnostic
        .family_view::<InvalidReceiverCallView>()
        .expect("receiver access facts");
    assert_eq!(
        facts.reason,
        InvalidReceiverCallReason::MutableReceiverMissingMarker
    );
    assert_eq!(
        facts.receiver_kind,
        Some(ReceiverCallKind::CollectionBuiltin)
    );
    assert_eq!(
        ast_error_primary_span(diagnostic),
        Some(LayoutSite::first("push_le").span_in(source))
    );

    for (statement, expected) in [
        (
            "~data.set_le(0)!",
            InvalidCallShapeReason::MissingArgument {
                parameter_name: None,
                parameter_index: 1,
            },
        ),
        (
            "~data.push_be(word, word)",
            InvalidCallShapeReason::ExtraPositionalArgument {
                expected_count: 1,
                provided_count: 2,
            },
        ),
    ] {
        let source = format!("data ~[Byte] = []\nword U16 = 513\n{statement}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = expect_error(&failure, "MOTH-RULE-0054");
        let facts = diagnostic
            .family_view::<InvalidCallShapeView>()
            .expect("arity facts");
        assert_eq!(
            invalid_call_shape_reason(
                facts.reason,
                facts.parameter_name,
                facts.count,
                diagnostic.string_ids(),
            ),
            expected,
        );
    }
    assert_builtin_error(
        "data ~[Byte] = []\nword U16 = 513\n~data.push_be(value = word)\n",
        "push_be",
        InvalidBuiltinCallReason::NamedArgumentsNotSupported,
    );
}

#[test]
fn byte_members_require_handling_only_for_their_declared_error_channels() {
    for (receiver, statement, method) in [
        ("[Byte]", "value U16 = data.get_le(0)", "get_le"),
        ("[Byte]", "~data.set_be(0, word)", "set_be"),
        ("[3 Byte]", "~data.push_le(word)", "push_le"),
    ] {
        let source = format!("data ~{receiver} = [1]\nword U16 = 513\n{statement}\n");
        assert_builtin_error(
            &source,
            method,
            InvalidBuiltinCallReason::UnhandledFallibleCall,
        );
    }
    for (suffix, expected) in [
        ("!", InvalidFallibleHandlingCode::BangOnNonFallible),
        (" catch {}", InvalidFallibleHandlingCode::CatchOnNonFallible),
    ] {
        let source = format!("data ~[Byte] = []\nword U16 = 513\n~data.push_le(word){suffix}\n");
        let failure = parse_single_file_ast_diagnostic(&source);
        let diagnostic = expect_error(&failure, "MOTH-RULE-0051");
        let facts = diagnostic
            .family_view::<InvalidFallibleHandlingView>()
            .expect("handling facts");
        assert_eq!(facts.reason, expected, "{source}");
    }
}

#[test]
fn same_named_user_method_keeps_its_own_signature_and_call_target() {
    let (ast, paths, strings) = parse_single_file_ast(
        r#"
Meter = (enabled Bool)

get_le {
    this Meter, flag Bool -> Bool
:
    return this.enabled and flag
}

read_meter {
    meter Meter -> Bool
:
    return meter.get_le(flag = true)
}
"#,
    );
    let body = function_body_by_name(&ast, &paths, &strings, "read_meter");
    let expression = expressions(&ast, body).next().expect("return expression");
    let ExpressionOperationView::MethodCall { call, .. } = expression.operation() else {
        panic!("a nominal receiver must keep its source method");
    };
    let ResolvedCallableTarget::Function(path) = call.metadata().target else {
        panic!("expected a source callable target");
    };
    assert_eq!(
        strings.resolve(paths.component(path).expect("method name")),
        "get_le"
    );
    assert_eq!(expression.success_types(), &[builtin_type_ids::BOOL]);
    assert_eq!(expression.error_type(), None);
    let flag = call.arguments().iter().next().expect("named Boolean flag");
    assert_eq!(flag.value().success_types(), &[builtin_type_ids::BOOL]);
}
