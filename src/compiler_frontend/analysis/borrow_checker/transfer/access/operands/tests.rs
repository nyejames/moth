use crate::compiler_frontend::analysis::borrow_checker::state::BorrowState;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::WrapperId;
use crate::compiler_frontend::analysis::borrow_checker::tests::borrow_checker_transfer_tests::{
    check_rejection, check_source,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::InvalidMutableAccessView;
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::compiler_messages::{DiagnosticBag, InvalidMutableAccessReason};
use crate::compiler_frontend::hir::validate_hir_module;
use crate::compiler_frontend::tests::borrow_fixture_support::run_prepared_borrow_checker;
use crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture;

#[test]
fn authored_call_reads_conflict_at_the_later_copy() {
    use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::SharedMutableConflictView;

    let source = |arguments| {
        format!(
            r"Pair = (left I32, right I32)
observe {{target ~I32, number I32  -> I32:
    return target + number
}}
slot ~= 2
pair ~= Pair(2, 4)
value = observe({arguments})
$runtime
[:[value]]
"
        )
    };
    {
        let arguments = "~pair.left, copy pair.left";
        let copy = "copy pair.left";
        let source = source(arguments);
        let draft = check_source(&source)
            .expect_err("the later copy reads the exclusive operand")
            .into_draft_or_infrastructure()
            .expect("typed borrow diagnostic");
        let bag = compact_bag_for_test(DiagnosticBag::from(draft), None);
        let diagnostic = bag.first().unwrap();
        diagnostic
            .family_view::<SharedMutableConflictView>()
            .unwrap();
        let start = source.find(copy).unwrap();
        assert!(matches!(
            diagnostic.primary_site(),
            SiteRef::Local(span)
                if span.local().inline_range().is_some_and(|range| {
                    (start..start + copy.len()).contains(&(range.start() as usize))
                })
        ));
    }
    check_source(&source("~slot, copy slot"))
        .expect("a whole reservation permits a copy whose source read ends before activation");
    let draft = check_source(&source("~slot, slot"))
        .expect_err("the plain shared operand is needed during activation")
        .into_draft_or_infrastructure()
        .unwrap();
    let bag = compact_bag_for_test(DiagnosticBag::from(draft), None);
    bag.first()
        .unwrap()
        .family_view::<SharedMutableConflictView>()
        .unwrap();
    check_source(&source("number = copy slot, target = ~slot"))
        .expect("an earlier copy does not hold its source, even in the second ABI slot");
    check_source(&source("~pair.left, copy pair.right"))
        .expect("a late copy of a disjoint scalar field does not overlap");
}

#[test]
fn authored_call_holds_apply_before_an_abandoning_operand_returns() {
    let source = |access, first, later| {
        format!(
            r#"Pair = (left I32, right I32)
observe {{target {access}I32, number I32  -> I32:
    return target + number
}}
replace_then_fail {{target ~I32  -> I32, Error!:
    ~target = 9
    return! Error("later")
}}
slot ~= 2
pair ~= Pair(2, 4)
value = observe({first}, replace_then_fail(~{later})) catch then 0
$runtime
[:[value]]
"#
        )
    };
    for (access, first, later) in [
        ("~", "~slot", "slot"),
        ("~", "~pair.left", "pair.left"),
        ("", "pair.left", "pair.left"),
    ] {
        check_rejection(
            &source(access, first, later),
            "replace_then_fail(~",
            InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
        );
    }
    let disjoint = source("~", "~pair.left", "pair.right")
        .replace("catch then 0", "catch {\n    ~pair.left = 8\n    then 0\n}");
    check_source(&disjoint)
        .expect("the catch may write a place after the outer scope is abandoned");
}

#[test]
fn mixed_dispatch_holds_projected_and_shared_operands_only_on_the_continuing_path() {
    use crate::compiler_frontend::external_packages::CallTarget;
    use crate::compiler_frontend::hir::hir_side_table::{
        CallOperandDispatch, CallOperandStageKind,
    };
    use crate::compiler_frontend::hir::statements::{HirStatementKind, HirWriteTarget};

    for (formal, actual, expected_stage) in [
        ("~", "~pair.left", CallOperandStageKind::ProjectedPin),
        ("", "pair.left", CallOperandStageKind::SharedPin),
    ] {
        let source = format!(
            r#"Pair = (left I32, right I32)
observe {{target {formal}I32, amount I32  -> I32:
    return target + amount
}}
later {{flag Bool  -> I32, Error!:
    if flag {{
        return! Error("later")
    }}
    return 1
}}
probe {{flag Bool  -> I32:
    pair ~= Pair(2, 4)
    result = observe({actual}, later(flag)) catch {{
        ~pair.left = 8
        then 0
    }}
    return result
}}
"#
        );
        let mut fixture = PreparedHirFixture::new(&source);
        let module = &fixture.hir;
        let observe = module
            .functions
            .iter()
            .find(|function| {
                module.side_table.resolve_function_name(
                    function.id,
                    &fixture.paths,
                    &fixture.strings,
                ) == Some("observe")
            })
            .unwrap();
        let (dispatch_block, dispatch_index, dispatch) = module
            .blocks
            .iter()
            .find_map(|block| {
                block
                    .statements
                    .iter()
                    .enumerate()
                    .find_map(|(index, statement)| {
                        matches!(&statement.kind, HirStatementKind::Call { target, .. }
                            if *target == CallTarget::Local(observe.id))
                        .then_some((block.id, index, statement.id))
                    })
            })
            .expect("success arm dispatches the outer call");
        let schedule = module.side_table.call_operands();
        let site = schedule
            .at_dispatch(CallOperandDispatch::Statement(dispatch))
            .and_then(|id| schedule.site(id))
            .expect("the earlier operand is staged before the fallible operand");
        let stage = site.stages().find(|stage| stage.key.abi_slot == 0).unwrap();
        assert_eq!(stage.kind, expected_stage);
        let write_offset = source.find("pair.left = 8").unwrap();
        let (handler, write_index) = module
            .blocks
            .iter()
            .find_map(|block| {
                block
                    .statements
                    .iter()
                    .position(|statement| {
                        matches!(
                            statement.kind,
                            HirStatementKind::Write {
                                target: HirWriteTarget::AssignPlace(_),
                                ..
                            }
                        )
                    })
                    .map(|index| (block.id, index))
            })
            .expect("handler writes the captured field after abandoning the call");
        assert_ne!(handler, dispatch_block);
        let check = |fixture: &PreparedHirFixture| {
            validate_hir_module(
                &fixture.hir,
                &fixture.hir.type_environment,
                &fixture.packages,
            )
            .expect("mixed-outcome HIR validates");
            run_prepared_borrow_checker(fixture)
        };
        let accepted = check(&fixture).expect("the abandoning arm can write the captured field");
        for reach in [handler, dispatch_block] {
            assert!(accepted.analysis.block_entry_states.contains_key(&reach));
        }
        assert!(accepted.analysis.statement_facts.contains_key(&dispatch));

        // Move exactly the same write to the continuing arm, before it reloads
        // the staged operand. The error arm still exits without that dispatch.
        let write = fixture.hir.blocks[handler.0 as usize]
            .statements
            .remove(write_index);
        fixture.hir.blocks[dispatch_block.0 as usize]
            .statements
            .insert(dispatch_index, write);
        let draft = check(&fixture)
            .expect_err("the continuing arm still holds the overlapping field")
            .into_draft_or_infrastructure()
            .expect("typed borrow diagnostic");
        let bag = compact_bag_for_test(DiagnosticBag::from(draft), None);
        let diagnostic = bag.first().unwrap();
        assert_eq!(
            diagnostic
                .family_view::<InvalidMutableAccessView>()
                .unwrap()
                .reason,
            InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
        );
        assert!(matches!(diagnostic.primary_site(), SiteRef::Local(span)
        if span.local().inline_range().is_some_and(|range| {
            ((write_offset - 1)..(write_offset + "pair.left = 8".len()))
                .contains(&(range.start() as usize))
        })));
    }
}

#[test]
fn competing_staged_mutable_operands_report_the_second_start() {
    use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::MultipleMutableBorrowsView;

    let source = r"
observe {first ~I32, second ~I32, number I32  -> I32:
    return first + second
}
marker {  -> I32:
    return 0
}
slot ~= 2
value = observe(~slot, ~slot, marker())
$runtime
[:[value]]
";
    let draft = check_source(source)
        .expect_err("the same invocation cannot hold two exclusive operands for one slot")
        .into_draft_or_infrastructure()
        .unwrap();
    let bag = compact_bag_for_test(DiagnosticBag::from(draft), None);
    let diagnostic = bag.first().unwrap();
    diagnostic
        .family_view::<MultipleMutableBorrowsView>()
        .unwrap();
    let second = source.rfind("~slot").unwrap();
    assert!(matches!(
        diagnostic.primary_site(),
        SiteRef::Local(span)
            if span.local().inline_range().is_some_and(|range| {
                (second..second + "~slot".len()).contains(&(range.start() as usize))
            })
    ));
}

#[test]
fn a_staged_comparison_does_not_hold_its_source_read() {
    let source = r"
inspect {old Bool, later I32  -> Bool:
    return old
}
replace {target ~I32  -> I32:
    ~target = 9
    return 0
}
slot ~= 2
value = inspect(slot is 2, replace(~slot))
$runtime
[:[value]]
";
    check_source(source).expect("the definition carries a Bool, not a shared loan of slot");
}

#[test]
fn terminating_call_retains_earlier_operands_during_later_calls() {
    let source = r#"
stop {target ~I32, number I32  -> !:
    ~target = 8
    assert(false, "stop")
}
replace {target ~I32  -> I32:
    ~target = 9
    return 0
}
slot ~= 2
other ~= 3
stop(~slot, replace(~other))
"#;
    check_source(source).expect("terminal dispatch consumes its disjoint operand reservations");
    check_rejection(
        &source.replace("replace(~other)", "replace(~slot)"),
        "replace(~slot)",
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
}

#[test]
fn whole_activation_checks_anonymous_lookup_values_for_calls_and_invokes() {
    let source = |fallible, propagate, argument| {
        format!(
            r#"receive {{target ~[String -> I32], observed I32  -> I32{fallible}:
    ~target.clear()
    return observed
}}
probe {{  -> I32, Error!:
    scores ~[String -> I32] = ["k" -> 7]
    return receive(~scores, {argument}){propagate}
}}
$runtime
[:[probe()!]]
"#
        )
    };
    for (fallible, propagate) in [("", ""), (", Error!", "!")] {
        check_rejection(
            &source(fallible, propagate, r#"scores.get("k")!"#),
            "return receive(",
            InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
        );
        check_source(&source(fallible, propagate, r#"scores.get("k")! + 1"#))
            .expect("the arithmetic consumes its lookup before the whole actual activates");
    }
}

#[test]
fn a_whole_map_set_reserves_before_lookup_and_activates_after_arithmetic() {
    let source = r#"
probe {  -> I32, Error!:
    scores ~[String -> I32] = ["k" -> 7]
    ~scores.set("k", scores.get("k")! + 1)!
    return scores.get("k")!
}
$runtime
[:[probe()!]]
"#;
    check_source(source).expect("a whole map receiver may be read before activation");
    check_rejection(
        &source.replace("! + 1", "!"),
        "~scores.set(",
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
}

#[test]
fn abandonment_drops_a_whole_reservation_without_activating_it() {
    check_source(
        r#"
observe {target ~I32, number I32  -> I32:
    return target + number
}
fail_read {number I32  -> I32, Error!:
    return! Error("abandon")
}
slot ~= 2
value = observe(~slot, fail_read(slot)) catch then 0
~slot = 3
$runtime
[:[slot],[value]]
"#,
    )
    .expect("the nested shared operand may use slot and the abandoning handler may reuse it");
}

#[test]
fn whole_operand_start_neither_writes_nor_releases_before_a_jump_reads() {
    use crate::compiler_frontend::analysis::borrow_checker::engine::BorrowChecker;
    use crate::compiler_frontend::hir::statements::HirStatementKind;
    use crate::compiler_frontend::hir::terminators::{HirJumpArgument, HirTerminator};

    let source = r"
outer {target ~I32, number I32  -> I32:
    ~target = 8
    return number
}
marker {  -> I32:
    return 9
}
probe {slot ~I32 :
    ~slot = outer(~slot, marker())
}
slot ~= 2
probe(~slot)
$runtime
[:[slot]]
";
    check_source(source).expect("the result is received after the call releases its own operand");
    let fixture = PreparedHirFixture::new(source);
    let module = &fixture.hir;
    let probe = module
        .functions
        .iter()
        .find(|function| function.params.len() == 1)
        .unwrap();
    let projection = fixture.type_projection();
    let mut checker = BorrowChecker::new(
        module,
        &module.type_environment,
        &fixture.packages,
        &fixture.paths,
        &fixture.strings,
    )
    .with_type_projection(&projection);
    checker.build_public_call_summaries().unwrap();
    let blocks = checker.collect_reachable_blocks(probe).unwrap();
    let layout = checker.build_function_layout(probe, &blocks).unwrap();
    let context = checker.transfer_context(probe.id);
    let block = checker.block_by_id_or_error(probe.entry, probe.id).unwrap();
    let (start, key) = block
        .statements
        .iter()
        .find_map(|statement| {
            if let HirStatementKind::ReserveCallOperand { key, .. } = statement.kind {
                Some((statement, key))
            } else {
                None
            }
        })
        .expect("a whole start before the nested call");
    let local = probe.params[0];
    let index = layout.index_of(local).unwrap();
    let mut state = BorrowState::new_uninitialized(layout.local_count());
    state.initialize_parameter(index);
    let address = state.resolve_cells(index);
    let mut stats =
        crate::compiler_frontend::analysis::borrow_checker::transfer::BlockTransferStats::default();
    let mut value_facts =
        crate::compiler_frontend::analysis::borrow_checker::transfer::facts::ValueFactBuffer::new(
            layout.local_count(),
        );
    crate::compiler_frontend::analysis::borrow_checker::transfer::access::statement::transfer_statement(
        &context,
        &layout,
        &mut state,
        block.id,
        start,
        &mut stats,
        &mut value_facts,
    )
    .unwrap();
    let held = state.held_call_operand(key).unwrap();
    assert_eq!(held.presentation, Some(WrapperId::current(index)));
    assert_eq!(state.resolve_cells(index), address);
    assert!(
        stats
            .statement_facts
            .last()
            .unwrap()
            .1
            .written_roots
            .is_empty()
    );

    let jump = HirTerminator::Jump {
        target: block.id,
        args: vec![HirJumpArgument {
            source: local,
            destination: local,
        }],
    };
    crate::compiler_frontend::analysis::borrow_checker::transfer::access::terminator::transfer_terminator(
        &context,
        &layout,
        &mut state,
        block.id,
        &jump,
        &mut stats,
        &mut value_facts,
    )
    .expect("a whole reservation permits a jump source read without releasing the reservation");
    assert!(state.held_call_operand(key).is_some());
}

#[test]
fn authored_error_retains_actual_until_the_handler_finishes_reading_it() {
    let source = |argument| {
        format!(
            "\
Failure = (items [I32])\n\
fail {{items [I32]  -> I32, Failure!:\n\
    return! Failure({argument})\n\
}}\n\
probe {{  -> I32:\n\
    child ~= [1]\n\
    result = fail(child) catch |err| {{\n\
        ~child.push(2)\n\
        return err.items.length()\n\
    }}\n\
    return result\n\
}}"
        )
    };
    check_rejection(
        &source("items"),
        "child.push",
        InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess,
    );
    check_source(&source("copy items")).expect("a copied error does not retain the caller's child");
}
