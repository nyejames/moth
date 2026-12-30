//! Loans carried by a callback environment across opaque invocation.
//!
//! WHAT: rewrites ordinary lowered calls into closure formation and callback invocation.
//! WHY: a hand-written callback contract isolates the borrow rules from the contract that closure
//!      lowering would publish.

use super::borrow_checker_transfer_tests::{check_rejection_at, check_source};
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckError;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::SharedMutableConflictView;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::compiler_messages::{DiagnosticBag, InvalidMutableAccessReason};
use crate::compiler_frontend::datatypes::ids::{FunctionTypeKey, TypeId};
use crate::compiler_frontend::datatypes::{CallableReturnShape, FunctionReturnContract};
use crate::compiler_frontend::external_packages::{CallTarget, CallbackContractId};
use crate::compiler_frontend::hir::expression_store::{HirExpressionStore, HirValueRange};
use crate::compiler_frontend::hir::expressions::{HirExpression, HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::functions::HirFunctionReturnContract;
use crate::compiler_frontend::hir::hir_side_table::HirSideTable;
use crate::compiler_frontend::hir::ids::{FunctionId, HirValueId};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::statements::HirStatementKind;
use crate::compiler_frontend::hir::validate_hir_module;
use crate::compiler_frontend::public_call_summary::typed::lane::{Component, Lane, Product};
use crate::compiler_frontend::public_call_summary::typed::{
    Coverage, EntryPort, OpaqueClause, OpaqueDestination, OpaqueSource, OpaqueSources, OutputPort,
    PathAccess, Permission, PortId, Post, SupportId, TypedCallAllocationFacts,
};
use crate::compiler_frontend::public_call_summary::{
    FunctionReturnAliasSummary, PublicCallMutationEffect, PublicCallParameterAccess,
    PublicCallParameterSummary, PublicCallSummary,
};
use crate::compiler_frontend::tests::borrow_fixture_support::run_prepared_borrow_checker;
use crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture;

const CONTRACT: CallbackContractId = CallbackContractId(0);

/// `body` becomes the closure body. `run` and an optional `forward` receive the callback, and
/// any other caller of either forms the closure from its argument.
fn check_callback(source: &str) -> Result<(), BorrowCheckError> {
    let mut fixture = PreparedHirFixture::new(source);
    let body = function(&fixture, "body");
    let run = function(&fixture, "run");
    let receivers: Vec<_> = [Some(run), find_function(&fixture, "forward")]
        .into_iter()
        .flatten()
        .collect();
    let hir = &mut fixture.hir;
    let result = success_type(&hir.hir_module, run);
    let callback = hir.type_environment.intern_function(FunctionTypeKey {
        parameters: Box::new([]),
        return_contract: FunctionReturnContract::from_slots(vec![result], None),
    });
    let module = &mut hir.hir_module;
    module.expressions.thaw_for_test();
    module
        .callback_call_summaries
        .insert(CONTRACT, opaque_shared_summary());
    module.call_result_contracts.insert(
        CallTarget::Callback(CONTRACT),
        HirFunctionReturnContract::returns(CallableReturnShape::from_slots([result], None)),
    );

    let parameters: Vec<_> = receivers
        .iter()
        .map(|function| module.functions[function.0 as usize].params[0])
        .collect();
    // The source spells every capture as a formal. Only the first becomes the callback.
    let captured = module.functions[body.0 as usize].params.len();
    for function in &receivers {
        module.functions[function.0 as usize]
            .params
            .drain(1..captured);
    }
    for block in &mut module.blocks {
        for local in &mut block.locals {
            if parameters.contains(&local.id) {
                local.ty = callback;
            }
        }
    }
    for block in &mut module.blocks {
        for statement in &mut block.statements {
            let HirStatementKind::Call { target, args, .. } = &mut statement.kind else {
                continue;
            };
            let actuals = module.expressions.values(*args).to_vec();
            let forwards = matches!(
                &module.expressions.expression(actuals[0]).kind,
                HirExpressionKind::Load(place) if parameters.contains(&place.root)
            );
            if forwards {
                let mut callback_value = module.expressions.expression(actuals[0]).clone();
                callback_value.ty = callback;
                let siblings = if *target == CallTarget::Local(body) {
                    *target = CallTarget::Callback(CONTRACT);
                    &[][..]
                } else {
                    &actuals[captured..]
                };
                *args = append(
                    &mut module.expressions,
                    &mut module.side_table,
                    callback_value,
                    siblings,
                );
            } else if matches!(target, CallTarget::Local(id) if receivers.contains(id)) {
                let mut closure = module.expressions.expression(actuals[0]).clone();
                closure.ty = callback;
                closure.value_kind = ValueKind::RValue;
                closure.kind = HirExpressionKind::Closure {
                    body,
                    captures: module
                        .expressions
                        .append_values(&actuals[..captured], None)
                        .expect("capture list"),
                    exclusive: 0,
                    edits_text: 0,
                };
                *args = append(
                    &mut module.expressions,
                    &mut module.side_table,
                    closure,
                    &actuals[captured..],
                );
            }
        }
    }
    validate_hir_module(
        &fixture.hir,
        &fixture.hir.type_environment,
        &fixture.packages,
    )
    .expect("rewritten HIR should validate");
    run_prepared_borrow_checker(&fixture).map(|_| ())
}

fn function(fixture: &PreparedHirFixture, name: &str) -> FunctionId {
    find_function(fixture, name).expect("fixture function")
}

fn find_function(fixture: &PreparedHirFixture, name: &str) -> Option<FunctionId> {
    fixture
        .hir
        .functions
        .iter()
        .find(|function| {
            fixture.hir.side_table.resolve_function_name(
                function.id,
                &fixture.paths,
                &fixture.strings,
            ) == Some(name)
        })
        .map(|function| function.id)
}

fn success_type(module: &HirModule, function: FunctionId) -> TypeId {
    module.functions[function.0 as usize]
        .return_contract
        .ordinary()
        .expect("ordinary return")
        .success()[0]
}

fn append(
    store: &mut HirExpressionStore,
    side_table: &mut HirSideTable,
    row: HirExpression,
    siblings: &[HirValueId],
) -> HirValueRange {
    let span = row.span;
    let value = store.append_expression(row).expect("test expression");
    side_table.map_value(span, value);
    let operands: Vec<_> = std::iter::once(value)
        .chain(siblings.iter().copied())
        .collect();
    store.append_values(&operands, None).expect("test operands")
}

/// A callback taking no invocation argument whose result may refer to its environment.
fn opaque_shared_summary() -> PublicCallSummary {
    let post = Post {
        coverage: Coverage::Unresolved(vec![OpaqueClause {
            destination: OpaqueDestination::Location(OutputPort::Result(0)),
            access: PathAccess {
                restriction: Some(Permission::ReadOnly),
                derived_from: None,
            },
            sources: OpaqueSources {
                dependencies: vec![OpaqueSource::Value(PortId(0))],
                ..Default::default()
            },
        }]),
        ..Default::default()
    };
    PublicCallSummary {
        parameters: vec![PublicCallParameterSummary {
            access: PublicCallParameterAccess::Shared,
            mutation: PublicCallMutationEffect::NoWrite,
        }],
        return_alias: FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            ports: vec![EntryPort::Value {
                parameter: 0,
                path: Box::default(),
            }],
            support_count: 1,
            success: Lane::Returning(
                Product::new(vec![Component {
                    support: SupportId(0),
                    alternatives: vec![post],
                }])
                .expect("one support"),
            ),
            ..Default::default()
        })),
        escapes_builtin_failure: false,
        uses_fast_semantics: false,
        may_trap: false,
        may_fail: false,
        may_suspend: false,
    }
}

const SOURCE: &str = r#"
Child = (
    title String,
)
Owner = (
    child Child,
)
body {owner Owner -> Child:
    return owner.child
}
run {callback Owner -> Child:
    return body(callback)
}
probe {-> String:
    owner ~= Owner(Child("Priya"))
    other ~= Owner(Child("Rob"))
    seen = run(owner)
    EDIT
    return copy seen.title
}
"#;

fn with_edit(edit: &str) -> String {
    SOURCE.replace("EDIT", edit)
}

#[test]
fn a_result_keeps_the_captured_owner_borrowed_through_the_receiver() {
    let source = with_edit("~owner.child.title = \"changed\"");
    check_rejection_at(
        check_callback(&source),
        &source,
        "~owner.child.title",
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
}

#[test]
fn replacing_the_captured_binding_leaves_the_earlier_result_alone() {
    let source = with_edit("~owner = Owner(Child(\"changed\"))");
    check_source(&source).expect("an ordinary call allows the replacement");
    check_callback(&source).expect("the result refers to the replaced owner's child");
}

#[test]
fn an_unrelated_owner_stays_mutable_while_the_result_is_live() {
    check_callback(&with_edit("~other.child.title = \"changed\""))
        .expect("the callback captured a different owner");
}

#[test]
fn the_captured_owner_is_mutable_again_after_the_last_use() {
    let source = SOURCE.replace(
        "    EDIT\n    return copy seen.title",
        "    title = copy seen.title\n    ~owner.child.title = \"changed\"\n    return title",
    );
    check_callback(&source).expect("the environment borrow ends at the last use");
}

/// Route `probe` through `wrapper` and check both the conflicting and the unrelated edit.
fn assert_wrapper_keeps_the_borrow(name: &str, wrapper: &str) {
    let wrapped = |edit: &str| {
        with_edit(edit)
            .replace("seen = run(owner)", &format!("seen = {name}(owner)"))
            .replace("probe {", &format!("{wrapper}\nprobe {{"))
    };
    let conflicting = wrapped("~owner.child.title = \"changed\"");
    check_rejection_at(
        check_callback(&conflicting),
        &conflicting,
        "~owner.child.title",
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
    check_callback(&wrapped("~other.child.title = \"changed\""))
        .expect("the callback captured a different owner");
}

#[test]
fn a_forwarded_callback_still_carries_its_environment() {
    assert_wrapper_keeps_the_borrow(
        "forward",
        "forward {callback Owner -> Child:\n    return run(callback)\n}",
    );
}

#[test]
fn a_wrapper_that_captures_its_parameter_publishes_the_borrow() {
    assert_wrapper_keeps_the_borrow(
        "form",
        "form {input Owner -> Child:\n    return run(input)\n}",
    );
}

#[test]
fn a_result_keeps_every_captured_owner_borrowed() {
    let source = |edit: &str| {
        with_edit(edit)
            .replace("body {owner Owner", "body {first Owner, owner Owner")
            .replace("run {callback Owner", "run {callback Owner, extra Owner")
            .replace("body(callback)", "body(callback, extra)")
            .replace("run(owner)", "run(other, owner)")
    };
    for (edit, place) in [
        ("~owner.child.title = \"changed\"", "~owner.child.title"),
        ("~other.child.title = \"changed\"", "~other.child.title"),
    ] {
        let source = source(edit);
        check_rejection_at(
            check_callback(&source),
            &source,
            place,
            InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
        );
    }
}

#[test]
fn a_copied_result_leaves_the_captured_owner_mutable() {
    let source = with_edit("~owner.child.title = \"changed\"").replace(
        "seen = run(owner)",
        "result = run(owner)\n    seen = copy result",
    );
    check_callback(&source).expect("the copy does not refer to the environment");
}

/// Assert that the ordinary call and its callback form report the same argument conflict.
fn assert_rejected_like_an_ordinary_call(source: &str) {
    for decision in [check_source(source), check_callback(source)] {
        let draft = decision
            .expect_err("the sibling edits a shared argument")
            .into_draft_or_infrastructure()
            .expect("typed borrow diagnostic");
        let bag = compact_bag_for_test(DiagnosticBag::from(draft), None);
        bag.first()
            .expect("borrow diagnostic")
            .family_view::<SharedMutableConflictView>()
            .expect("shared and mutable access conflict");
    }
}

#[test]
fn a_sibling_argument_cannot_edit_a_captured_owner() {
    let source = |call: &str| {
        with_edit("")
            .replace("run {callback Owner", "run {callback Owner, edited ~Owner")
            .replace("run(owner)", call)
    };
    for call in [
        "run(owner, ~owner)",
        "run(edited = ~owner, callback = owner)",
    ] {
        assert_rejected_like_an_ordinary_call(&source(call));
    }
    check_callback(&source("run(owner, ~other)")).expect("the sibling edits another owner");
}

/// A scalar capture beside a sibling that may edit it.
const COUNTS: &str = r#"
Child = (
    title String,
)
body {count I32 -> Child:
    return Child("Priya")
}
run {callback I32, edited ~I32 -> Child:
    return body(callback)
}
probe {-> String:
    count ~I32 = 1
    other ~I32 = 2
    writer ~= count
    seen = run(CALL)
    return copy seen.title
}
"#;

#[test]
fn a_sibling_argument_cannot_edit_a_captured_scalar() {
    let source = |call| {
        COUNTS
            .replace("    writer ~= count\n", "")
            .replace("CALL", call)
    };
    for conflicting in ["count, ~count", "edited = ~count, callback = count"] {
        assert_rejected_like_an_ordinary_call(&source(conflicting));
    }
    check_callback(&source("count, ~other")).expect("the sibling edits another count");
}

#[test]
fn a_live_mutable_alias_can_be_captured() {
    let source = COUNTS.replace("CALL", "writer, ~other");
    check_source(&source).expect("an ordinary call reads the alias");
    check_callback(&source).expect("a capture reads the alias the same way");
}

#[test]
fn one_capture_keeps_both_owners_inside_it_borrowed() {
    let source = |edit: &str| {
        with_edit(edit)
            .replace(
                "body {owner Owner",
                "Pair = (\n    first Owner,\n    second Owner,\n)\nbody {owner Pair",
            )
            .replace("return owner.child", "return owner.second.child")
            .replace("run {callback Owner", "run {callback Pair")
            .replace(
                "seen = run(owner)",
                "pair = Pair(owner, other)\n    seen = run(pair)",
            )
    };
    for (edit, place) in [
        ("~owner.child.title = \"changed\"", "~owner.child.title"),
        ("~other.child.title = \"changed\"", "~other.child.title"),
    ] {
        let source = source(edit);
        check_rejection_at(
            check_callback(&source),
            &source,
            place,
            InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
        );
    }
}

#[test]
fn a_capture_passes_on_the_loans_stored_inside_it() {
    let source = |edit: &str| {
        with_edit(edit).replace(
            "seen = run(owner)",
            "first = run(owner)\n    outer = Owner(first)\n    seen = run(outer)",
        )
    };
    let conflicting = source("~owner.child.title = \"changed\"");
    check_rejection_at(
        check_callback(&conflicting),
        &conflicting,
        "~owner.child.title",
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
    check_callback(&source("~other.child.title = \"changed\""))
        .expect("neither callback captured the other owner");
}

const BYTE_CAPTURE: &str = r#"
Packet = (
    count U16,
    data [Byte],
)
Holder = (
    data [Byte],
)

run {action {}:
    action()
}

probe {:
    packet ~= Packet(0, [0, 0])
    run({:
        ~packet.count = 1
        word U16 = 3
        BODY
    })
}
"#;

#[test]
fn byte_access_indirect_capture_edit_requires_a_published_write() {
    let source = BYTE_CAPTURE.replace(
        "BODY",
        "holder ~= Holder(packet.data)\n        ~holder.data.push_le(word)",
    );
    check_rejection_at(
        check_source(&source),
        &source,
        "run({:",
        InvalidMutableAccessReason::EditedIndirectlyByClosure,
    );
}

#[test]
fn byte_access_direct_capture_edit_publishes_the_write() {
    let source = BYTE_CAPTURE.replace("BODY", "~packet.data.push_le(word)");
    check_source(&source).expect("a direct byte edit publishes its capture");
}

#[test]
fn byte_access_unrelated_edit_needs_no_capture_write() {
    let source = BYTE_CAPTURE.replace(
        "BODY",
        "scratch ~[Byte] = [0, 0]\n        ~scratch.push_le(word)\n        holder ~= Holder(copy packet.data)\n        ~holder.data.push_le(word)",
    );
    check_source(&source).expect("unrelated and copied byte edits leave the capture alone");
}
