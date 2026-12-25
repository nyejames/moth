use super::super::CallTransferContext;
use super::super::call_capture::CallActuals;
use super::super::operands::CallArgumentTransfer;
use crate::compiler_frontend::analysis::borrow_checker::diagnostics::BorrowDiagnostics;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::identity::FieldKey;
use crate::compiler_frontend::analysis::borrow_checker::state::allocation_layer::publication::{
    FamilyMember, FamilyUpdate,
};
use crate::compiler_frontend::analysis::borrow_checker::state::roots::RootSet;
use crate::compiler_frontend::analysis::borrow_checker::state::store::TypedStore;
use crate::compiler_frontend::analysis::borrow_checker::state::{
    BorrowState, CapturedValue, Coverage, SmallSet,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::access::collection::{
    CallStorage, capture_typed_builtin_element_batch,
};
use crate::compiler_frontend::analysis::borrow_checker::transfer::call_semantics::ArgEffect;
use crate::compiler_frontend::analysis::borrow_checker::transfer::{
    BlockTransferStats, BorrowTransferContext, OperationView,
};
use crate::compiler_frontend::hir::expressions::HirExpressionKind;
use crate::compiler_frontend::hir::ids::{BlockId, HirValueId, LocalId};
use crate::compiler_frontend::hir::statements::HirLocalDestination;
use crate::compiler_frontend::tests::external_package_support::default_external_package_registry;
use crate::compiler_frontend::tests::parse_support::parse_single_file_ast;
use crate::compiler_frontend::tests::type_id_fixture_support::lower_ast;

#[test]
fn typed_lookup_captures_a_real_receiver_before_receiving() {
    check_typed_lookup(false);
    check_typed_lookup(true);
}

fn check_typed_lookup(copied: bool) {
    use crate::compiler_frontend::analysis::borrow_checker::state::StoredValue;
    use crate::compiler_frontend::analysis::borrow_checker::transfer::call_publication::apply_captured_call_batch;
    let source = if copied {
        "items = [1]\nobserved = (copy items).get(0) catch then 0\n"
    } else {
        "items = [1]\nobserved = items.get(0) catch then 0\n"
    };
    let (ast, mut paths, mut strings) = parse_single_file_ast(source);
    let packages = default_external_package_registry(&mut strings);
    let (module, types) = lower_ast(ast, &mut strings, &mut paths, &packages).unwrap();
    let (argument, receiver) = (0..module.expressions.expression_count())
        .find_map(|index| {
            let id = HirValueId(index as u32);
            match &module.expressions.expression(id).kind {
                HirExpressionKind::Load(place) if !copied => Some((id, place.root)),
                HirExpressionKind::Copy(place) if copied => Some((id, place.root)),
                _ => None,
            }
        })
        .expect("lookup has a receiver load");
    let receiving = LocalId(u32::MAX);
    let locals = [receiver, receiving];
    let indices = [(receiver, 0), (receiving, 1)].into_iter().collect();
    let view = OperationView {
        local_ids: &locals,
        local_indices: &indices,
        local_mutable: &[true; 2],
        local_has_in_place_mutation_surface: &[true, false],
        block_successors: &Default::default(),
        local_first_write_order: &[0, 3],
        acyclic_entry_block: None,
        entry_roots: None,
    };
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
        call_operands: None,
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
    let mut state = BorrowState::new_uninitialized(2);
    state.initialize_parameter(0);
    let mut derived = RootSet::empty(2);
    derived.insert(0);
    state.mark_slot_derivation(0, derived);
    let holder = state.local_alloc_ids(0).0[0];
    state.publish_store(&TypedStore::Family {
        receivers: SmallSet::One(holder),
        coverage: Coverage::Partial,
        update: FamilyUpdate::Extend(
            FieldKey::Elem,
            FamilyMember {
                value: CapturedValue::new(
                    vec![StoredValue {
                        id: holder,
                        writable: true,
                    }],
                    Vec::new(),
                ),
                at_most_once: false,
            },
        ),
    });
    let mut stats = BlockTransferStats::default();
    let args = [CallArgumentTransfer {
        argument,
        effect: ArgEffect::SharedBorrow,
    }];
    let batch = capture_typed_builtin_element_batch(
        &mut CallTransferContext::new(
            &context,
            view,
            &mut state,
            BlockId(0),
            3,
            None,
            &mut stats,
            None,
        ),
        &mut CallActuals::new(&args),
        Some(HirLocalDestination::Define(receiving)),
        CallStorage::Get { map: false },
        None,
    )
    .unwrap()
    .expect("populated lookup can return");
    apply_captured_call_batch(view, batch, [], 3, &mut state).unwrap();
    assert_eq!(state.effective_roots(1).contains(0), !copied);
    assert_eq!(state.derived_roots_from_source(1).contains(0), !copied);
    let result = state.resolve_captured_allocs(&state.resolve_cells(1), None);
    let mut dependencies = result.alternatives.iter().flat_map(|alt| &alt.deps);
    assert!(dependencies.clone().any(|dep| !dep.entries().is_empty()));
    assert_eq!(
        dependencies.any(|dep| dep.entries().contains(&holder)),
        !copied,
    );
}
