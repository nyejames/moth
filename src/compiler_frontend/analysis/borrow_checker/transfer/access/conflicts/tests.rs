use super::super::operand_index::tests::graph_access;
use super::super::overlap::PlaceUse;
use crate::compiler_frontend::analysis::borrow_checker::state::BorrowState;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::InvalidMutableAccessView;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::compiler_messages::{DiagnosticBag, InvalidMutableAccessReason};
use crate::compiler_frontend::tests::hir_fixture_support::PreparedHirFixture;

#[test]
fn an_observer_only_candidate_survives_a_disjoint_plain_origin_candidate() {
    use super::super::AccessCheckContext;
    use super::super::operand_index::StatementAccessTracker;
    use super::validate_call_access;
    use crate::compiler_frontend::analysis::borrow_checker::engine::BorrowChecker;
    use crate::compiler_frontend::analysis::borrow_checker::transfer::BlockTransferStats;

    let fixture = PreparedHirFixture::new(
        "probe |writer ~[I32], dual [I32], observer [I32]| -> I32:\n\
             ~writer.push(4)\n\
             return dual.length() + observer.length()\n;",
    );
    let module = &fixture.hir;
    let function = module
        .functions
        .iter()
        .find(|function| function.params.len() == 3)
        .unwrap();
    let checker = BorrowChecker::new(
        module,
        &module.type_environment,
        &fixture.packages,
        &fixture.paths,
        &fixture.strings,
    );
    let blocks = checker.collect_reachable_blocks(function).unwrap();
    let layout = checker.build_function_layout(function, &blocks).unwrap();
    let [writer, dual, observer] =
        std::array::from_fn(|slot| layout.index_of(function.params[slot]).unwrap());
    assert!(dual < observer);
    let context = checker.transfer_context(function.id);
    let count = layout.local_count();
    let mut state = BorrowState::new_uninitialized(count);
    for local in [writer, dual, observer] {
        state.initialize_parameter(local);
    }
    let unrelated = state.local_alloc_ids(writer).0[0];
    let target = state.local_alloc_ids(dual).0[0];
    assert_eq!(state.alloc_origin_local(target), Some(dual));
    let access = graph_access(target, Vec::new(), PlaceUse::WriteEntries);
    for dual_conflicts in [false, true] {
        state.bind_alloc_ids(
            dual,
            &[if dual_conflicts { target } else { unrelated }],
            false,
        );
        state.bind_alloc_ids(observer, &[target], false);
        for local in [dual, observer] {
            assert!(
                state
                    .allocation_observer_locals()
                    .any(|observer| observer == local)
            );
            assert!(!state.has_wrapped_binding(local));
            assert!(state.binding(local).value_roots().is_empty());
        }
        let check = AccessCheckContext {
            context: &context,
            layout: &layout,
            state: &state,
            block_id: function.entry,
            tracker: &mut StatementAccessTracker::new(count),
            location: None,
            span: None,
            stats: &mut BlockTransferStats::default(),
            actor_index_hint: Some(writer),
            current_order: 0,
        };
        let draft = validate_call_access(&check, &access, None)
            .expect_err("an overlapping live observer must be rejected")
            .into_draft_or_infrastructure()
            .expect("typed borrow diagnostic");
        let bag = compact_bag_for_test(DiagnosticBag::from(draft), None);
        let report = bag
            .first()
            .unwrap()
            .family_view::<InvalidMutableAccessView>()
            .unwrap();
        assert_eq!(
            report.reason,
            InvalidMutableAccessReason::AliasedValueRequiresExclusiveAccess
        );
        let conflicting = if dual_conflicts { dual } else { observer };
        assert_eq!(
            report.related_place.map(|place| place.diagnostic_place()),
            Some(
                context
                    .diagnostics
                    .local_place(layout.local_ids[conflicting])
            ),
        );
    }
}
