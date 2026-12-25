use super::super::CallTransferContext;
use super::super::operand_index::HeldCallOperand;
use super::super::operands::CallArgumentTransfer;
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckError;
use crate::compiler_frontend::analysis::borrow_checker::diagnostics::BorrowDiagnostics;
use crate::compiler_frontend::analysis::borrow_checker::state::BorrowState;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::WrapperId;
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::call::{
    CallResultTransfer, transfer_typed_user_call,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::call_semantics::ArgEffect;
use crate::compiler_frontend::analysis::borrow_checker::transfer::{
    BlockTransferStats, BorrowTransferContext, OperationView,
};
use crate::compiler_frontend::external_packages::CallTarget;
use crate::compiler_frontend::hir::expressions::HirExpressionKind;
use crate::compiler_frontend::hir::hir_side_table::{
    CallOperandCallee, CallOperandSchedule, CallOperandStage, CallOperandStageKind,
};
use crate::compiler_frontend::hir::ids::{BlockId, HirValueId};
use crate::compiler_frontend::hir::statements::CallOperandKey;
use crate::compiler_frontend::public_call_summary::typed::lane::{Component, Lane, Product};
use crate::compiler_frontend::public_call_summary::typed::{
    Coverage as TypedCoverage, OpaqueClause, OpaqueDestination, OutputPort, Post, SupportId,
    TypedCallAllocationFacts,
};
use crate::compiler_frontend::tests::external_package_support::default_external_package_registry;
use crate::compiler_frontend::tests::parse_support::parse_single_file_ast;
use crate::compiler_frontend::tests::type_id_fixture_support::lower_ast;

#[test]
fn pending_arguments_execute_without_settling_optional_transfer_or_a_lane() {
    use crate::compiler_frontend::hir::ids::{FunctionId, HirNodeId};
    let (ast, mut paths, mut strings) =
        parse_single_file_ast("probe {x I32  -> I32:\n    return x\n}");
    let packages = default_external_package_registry(&mut strings);
    let (module, types) = lower_ast(ast, &mut strings, &mut paths, &packages).unwrap();
    let (argument, local) = (0..module.expressions.expression_count())
        .find_map(|index| {
            let id = HirValueId(index as u32);
            match &module.expressions.expression(id).kind {
                HirExpressionKind::Load(place) => Some((id, place.root)),
                _ => None,
            }
        })
        .expect("the argument reads a local");
    let mut schedule = CallOperandSchedule::default();
    let owner = FunctionId(0);
    let site = schedule
        .insert_site(
            owner,
            CallOperandCallee::Callable(CallTarget::Local(owner)),
            1,
            None,
        )
        .unwrap();
    let key = CallOperandKey { site, abi_slot: 0 };
    schedule
        .insert_stage(CallOperandStage {
            key,
            statement: HirNodeId(0),
            kind: CallOperandStageKind::SharedPin,
            presentation: argument,
        })
        .unwrap();
    let context = BorrowTransferContext {
        external_package_registry: &packages,
        public_call_summaries: &Default::default(),
        imported_call_summaries: &module.imported_call_summaries,
        callback_call_summaries: &module.callback_call_summaries,
        module_private_call_summaries: &module.module_private_call_summaries,
        generated_call_summaries: &module.generated_call_summaries,
        local_types: &Default::default(),
        structs: &module.structs,
        choices: &module.choices,
        expressions: &module.expressions,
        call_operands: Some(&schedule),
        guard_selections: &module.side_table,
        retention_ports: None,
        scoped_operand_holders: None,
        type_environment: &types,
        typed_call_cache: Default::default(),
        #[cfg(feature = "detailed_timers")]
        timing: None,
        type_projection:
            crate::compiler_frontend::ast::generic_functions::registered_type_projection(
                &types, &packages,
            ),
        diagnostics: BorrowDiagnostics::new(&module, &paths, &strings),
    };
    let indices = [(local, 0)].into_iter().collect();
    let view = OperationView {
        local_ids: &[local],
        local_indices: &indices,
        local_mutable: &[false],
        local_has_in_place_mutation_surface: &[false],
        block_successors: &Default::default(),
        local_first_write_order: &[0],
        acyclic_entry_block: None,
        entry_roots: None,
    };
    let args = [CallArgumentTransfer {
        argument,
        effect: ArgEffect::MayConsumeShared,
    }];
    let bottom = TypedCallAllocationFacts {
        may_retain: vec![0],
        ..Default::default()
    };
    let unresolved = TypedCallAllocationFacts {
        success: Lane::Returning(
            Product::new(vec![Component {
                support: SupportId(0),
                alternatives: vec![Post {
                    coverage: TypedCoverage::Unresolved(vec![OpaqueClause {
                        access: Default::default(),
                        destination: OpaqueDestination::Location(OutputPort::Result(0)),
                        sources: Default::default(),
                    }]),
                    ..Default::default()
                }],
            }])
            .unwrap(),
        ),
        ..Default::default()
    };
    let run = |state: &mut BorrowState, facts, transfer| {
        let mut stats = BlockTransferStats {
            sparse: true,
            schedule_only: true,
            ..Default::default()
        };
        transfer_typed_user_call(
            &mut CallTransferContext::new(
                &context,
                view,
                state,
                BlockId(0),
                0,
                None,
                &mut stats,
                None,
            ),
            &args,
            std::iter::empty(),
            facts,
            transfer,
            Some(site),
        )?;
        Ok::<_, BorrowCheckError>(stats)
    };
    let mut entry = BorrowState::new_uninitialized(1);
    entry.initialize_parameter(0);
    // Pending metadata does not excuse an undispatched staged operand.
    assert!(run(&mut entry, None, CallResultTransfer::Immediate).is_err());
    entry.hold_call_operand(HeldCallOperand {
        key,
        access: None,
        actor: Some(0),
        presentation: Some(WrapperId::current(0)),
        issue: None,
        start_order: 0,
    });
    for (facts, transfer, deferred, diverges, retained) in [
        (None, CallResultTransfer::Immediate, true, false, false),
        (
            Some(&bottom),
            CallResultTransfer::Immediate,
            false,
            true,
            true,
        ),
        (
            Some(&bottom),
            CallResultTransfer::Diverges,
            false,
            true,
            true,
        ),
        (
            Some(&unresolved),
            CallResultTransfer::Immediate,
            false,
            false,
            false,
        ),
    ] {
        let mut state = entry.clone();
        let stats = run(&mut state, facts, transfer).unwrap();
        assert!(state.held_call_operand(key).is_none());
        assert_eq!(stats.deferred, deferred);
        assert_eq!(stats.diverges, diverges);
        assert_eq!(stats.executed_retention.contains(&0), retained);
        assert!(stats.sparse_call.is_none() && stats.observations.is_empty());
        assert_eq!(stats.invoke.success.unreachable, deferred);
        assert_eq!(stats.invoke.error.unreachable, deferred);
    }
    let mut state = entry;
    let edge = run(
        &mut state,
        Some(&unresolved),
        CallResultTransfer::Edge(local),
    )
    .unwrap();
    assert!(!edge.invoke.success.unreachable && edge.invoke.error.unreachable);
    assert!(state.held_call_operand(key).is_none());
}
