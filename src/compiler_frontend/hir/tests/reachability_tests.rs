//! HIR reachability regression tests.
//!
//! WHAT: exercises backend-neutral link facts through lowered source and hand-built CFGs.
//! WHY: runtime metadata consumers need deterministic function/block/external-call facts from
//! both native call forms, independently of backend emission and entry selection.

use crate::compiler_frontend::ast::const_values::store::ConstStringPiece;
use crate::compiler_frontend::builtins::casts::targets::BuiltinCastPolicyId;
use crate::compiler_frontend::compiler_errors::InfrastructureFailureKind;
use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::datatypes::numeric_operators::NumericOperator;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::external_packages::{
    CallTarget, ExternalFunctionDef, ExternalFunctionId, ExternalFunctionLowerings,
    ExternalNumericContract, ExternalPackageRegistry, ExternalSignatureType, ExternalSuspension,
};
use crate::compiler_frontend::external_packages::{external_never, external_returns};
use crate::compiler_frontend::hir::blocks::HirBlock;
use crate::compiler_frontend::hir::expression_store::{HirExpressionStore, HirValueRange};
use crate::compiler_frontend::hir::expressions::{HirExpression, HirExpressionKind, HirMapOp};
use crate::compiler_frontend::hir::functions::{HirFunction, HirFunctionReturnContract};
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId, HirNodeId, HirValueId, RegionId};
use crate::compiler_frontend::hir::module::HirModule;
use crate::compiler_frontend::hir::numeric::{
    HirNumericOp, HirNumericOperands, NumericFailureMode,
};
use crate::compiler_frontend::hir::patterns::{HirMatchArm, HirPattern, HirRelationalPatternOp};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::reachability::{
    HirReachability, ReachableFloatStatementKind, ReachableMapUseKind, ReachableNumericDelivery,
    collect_module_function_link_facts, collect_reachability_from_function_link_facts,
};
use crate::compiler_frontend::hir::statements::{
    HirLocalDestination, HirStatement, HirStatementKind, HirWriteTarget,
};
use crate::compiler_frontend::hir::terminators::{
    HirAssertionMessageEvaluation, HirFallibleOperation, HirTerminator, RuntimeFailureKind,
};
use crate::compiler_frontend::hir::{expressions::ValueKind, ids::LocalId};
use crate::compiler_frontend::paths::module_resources::ModuleResourceTable;
use crate::compiler_frontend::paths::resource_identity::{
    PortableResourcePath, StableResourceOriginId,
};
use crate::compiler_frontend::semantic_identity::{
    GeneratedDeclarationIdentity, GeneratedFunctionIdentity, ModuleRootRole, OriginFunctionId,
    StableModuleOriginIdentity, StablePackageIdentity,
};
use crate::compiler_frontend::source::{ExtendedSpanBuilder, LocalSpan, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::synthetic_interface_provenance::{
    SyntheticInterfaceClass, SyntheticInterfaceMemberIdentity, SyntheticInterfaceProvenance,
};
use crate::compiler_frontend::tests::hir_fixture_support::lower_hir;
use crate::compiler_frontend::tests::parse_support::parse_single_file_ast_build_result_with_registry;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

use std::path::Path;

#[test]
fn direct_external_calls_retains_lowered_call_and_invoke_sites_in_order() {
    let mut registry = ExternalPackageRegistry::new();
    let notify = registry
        .register_function(ExternalFunctionDef {
            name: "notify".to_owned(),
            parameters: vec![],
            return_contract: external_returns(vec![], None),
            const_eval: None,
            numeric_contract: ExternalNumericContract::Unknown,
            suspension: ExternalSuspension::Unknown,
            lowerings: ExternalFunctionLowerings::default(),
        })
        .expect("infallible external fixture must register");
    let attempt = registry
        .register_function(ExternalFunctionDef {
            name: "attempt".to_owned(),
            parameters: vec![],
            return_contract: external_returns(vec![], Some(ExternalSignatureType::BuiltinError)),
            const_eval: None,
            numeric_contract: ExternalNumericContract::Unknown,
            suspension: ExternalSuspension::Unknown,
            lowerings: ExternalFunctionLowerings::default(),
        })
        .expect("fallible external fixture must register");
    let (build_result, mut path_fork, mut string_table) =
        parse_single_file_ast_build_result_with_registry(
            "@builder/test/default notify, attempt\n\
             probe {  -> Error!:\n\
                 notify()\n\
                 notify()\n\
                 attempt()!\n\
                 notify()\n\
             }\n",
            registry.clone(),
        )
        .expect("external call fixture must parse through the frontend");
    let module = lower_hir(
        build_result.ast,
        &mut string_table,
        &mut path_fork,
        &registry,
    );

    let statement_calls = module
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .filter_map(|statement| match &statement.kind {
            HirStatementKind::Call {
                target: CallTarget::External(function_id),
                ..
            } => Some(*function_id),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        statement_calls,
        vec![notify, notify, notify],
        "infallible source calls must lower to external Call statements"
    );
    let invoke_calls = module
        .blocks
        .iter()
        .filter_map(|block| match &block.terminator {
            HirTerminator::Invoke {
                operation:
                    HirFallibleOperation::Call {
                        target: CallTarget::External(function_id),
                        ..
                    },
                ..
            } => Some(*function_id),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        invoke_calls,
        vec![attempt],
        "fallible source calls must lower to an external Invoke terminator"
    );

    let facts = collect_module_function_link_facts(&module)
        .expect("lowered external calls must produce retained link facts");
    let calls = facts.direct_external_calls().collect::<Vec<_>>();
    assert_eq!(
        calls
            .iter()
            .map(|call| call.function_id)
            .collect::<Vec<_>>(),
        vec![notify, notify, attempt, notify],
        "the borrowed accessor must retain both call forms and repeated sites across blocks"
    );
    assert!(calls.iter().all(|call| call.span.is_some()));
    assert_ne!(calls[0].span, calls[1].span);
    assert_ne!(calls[1].span, calls[3].span);
    assert!(
        facts.direct_call_targets().next().is_none(),
        "external calls must remain outside the convergence call-target contract"
    );
}

#[test]
fn start_reachability_ignores_unreachable_function_external_calls() {
    let reachable_external_function = ExternalFunctionId::Synthetic(99);
    let unreachable_external_function = ExternalFunctionId::Synthetic(100);
    let reachable_location = Some(call_site_span(10, 4));
    let unreachable_location = Some(call_site_span(20, 8));
    let module = hir_module(
        FunctionId(0),
        vec![
            function(FunctionId(0), BlockId(0)),
            function(FunctionId(1), BlockId(1)),
        ],
        vec![
            block(
                BlockId(0),
                vec![call_statement_at(
                    0,
                    CallTarget::External(reachable_external_function),
                    reachable_location,
                )],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(1),
                vec![call_statement_at(
                    0,
                    CallTarget::External(unreachable_external_function),
                    unreachable_location,
                )],
                HirTerminator::Return(HirValueRange::empty()),
            ),
        ],
    );

    let reachability = collect_test_reachability(
        &module,
        &[module
            .start_function
            .expect("normal test module should have start")],
    )
    .expect("reachability should collect from start");

    assert_reachability(&reachability, &[0], &[0], &[reachable_external_function]);
    assert_reachable_external_calls(
        &reachability,
        &[(reachable_external_function, reachable_location)],
    );
}

#[test]
fn reachable_collection_push_call_sites_preserve_ids_and_duplicates() {
    let growable_push = ExternalFunctionId::CollectionPushGrowable;
    let fixed_push = ExternalFunctionId::CollectionPushFixed;
    let growable_location = Some(call_site_span(10, 4));
    let fixed_location = Some(call_site_span(10, 8));
    let repeated_growable_location = Some(call_site_span(10, 12));
    let module = hir_module(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![block(
            BlockId(0),
            vec![
                call_statement_at(0, CallTarget::External(growable_push), growable_location),
                call_statement_at(1, CallTarget::External(fixed_push), fixed_location),
                call_statement_at(
                    2,
                    CallTarget::External(growable_push),
                    repeated_growable_location,
                ),
            ],
            HirTerminator::Return(HirValueRange::empty()),
        )],
    );

    let reachability = collect_test_reachability(
        &module,
        &[module
            .start_function
            .expect("normal test module should have start")],
    )
    .expect("reachability should collect duplicate selected collection push calls");

    assert_reachability(&reachability, &[0], &[0], &[growable_push, fixed_push]);
    assert_reachable_external_calls(
        &reachability,
        &[
            (growable_push, growable_location),
            (fixed_push, fixed_location),
            (growable_push, repeated_growable_location),
        ],
    );
}

#[test]
fn user_function_calls_make_transitive_functions_and_external_calls_reachable() {
    let external_function = ExternalFunctionId::Synthetic(200);
    let module = hir_module(
        FunctionId(0),
        vec![
            function(FunctionId(0), BlockId(0)),
            function(FunctionId(1), BlockId(2)),
        ],
        vec![
            block(
                BlockId(0),
                vec![call_statement(0, CallTarget::Local(FunctionId(1)))],
                HirTerminator::Jump {
                    target: BlockId(1),
                    args: vec![],
                },
            ),
            block(
                BlockId(1),
                vec![],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(2),
                vec![call_statement(1, CallTarget::External(external_function))],
                HirTerminator::Return(HirValueRange::empty()),
            ),
        ],
    );

    let reachability = collect_test_reachability(
        &module,
        &[module
            .start_function
            .expect("normal test module should have start")],
    )
    .expect("reachability should follow call graph");

    assert_reachability(&reachability, &[0, 1], &[0, 1, 2], &[external_function]);
}

#[test]
fn per_function_facts_build_the_exact_reachable_union() {
    let reachable_external_function = ExternalFunctionId::Synthetic(210);
    let unreachable_external_function = ExternalFunctionId::Synthetic(211);
    let module = hir_module(
        FunctionId(0),
        vec![
            function(FunctionId(2), BlockId(2)),
            function(FunctionId(0), BlockId(0)),
            function(FunctionId(1), BlockId(1)),
        ],
        vec![
            block(
                BlockId(0),
                vec![call_statement(0, CallTarget::Local(FunctionId(1)))],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(1),
                vec![call_statement(
                    1,
                    CallTarget::External(reachable_external_function),
                )],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(2),
                vec![call_statement(
                    2,
                    CallTarget::External(unreachable_external_function),
                )],
                HirTerminator::Return(HirValueRange::empty()),
            ),
        ],
    );

    let function_facts = collect_module_function_link_facts(&module)
        .expect("per-function link facts should be collected");
    let reachability = collect_reachability_from_function_link_facts(
        &function_facts,
        &[module
            .start_function
            .expect("normal test module should have start")],
    )
    .expect("build-owned reachability should succeed");

    assert_reachability(
        &reachability,
        &[0, 1],
        &[0, 1],
        &[reachable_external_function],
    );
    assert!(
        !reachability
            .backend_selection()
            .contains_function(FunctionId(2))
    );
    assert!(
        !reachability
            .reachable_external_functions
            .contains(&unreachable_external_function)
    );
}

#[test]
fn reachable_function_provenance_unions_only_reachable_functions() {
    let mut module = hir_module(
        FunctionId(0),
        vec![
            function(FunctionId(0), BlockId(0)),
            function(FunctionId(1), BlockId(1)),
            function(FunctionId(2), BlockId(2)),
        ],
        vec![
            block(
                BlockId(0),
                vec![call_statement(0, CallTarget::Local(FunctionId(1)))],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(1),
                Vec::new(),
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(2),
                Vec::new(),
                HirTerminator::Return(HirValueRange::empty()),
            ),
        ],
    );
    let root_member = SyntheticInterfaceMemberIdentity::new(
        SyntheticInterfaceClass::ProjectContext,
        "project",
        "root",
    );
    let helper_member = SyntheticInterfaceMemberIdentity::new(
        SyntheticInterfaceClass::ProjectContext,
        "project",
        "helper",
    );
    let unreachable_member = SyntheticInterfaceMemberIdentity::new(
        SyntheticInterfaceClass::ProjectContext,
        "project",
        "unreachable",
    );
    module.function_provenance.insert(
        FunctionId(0),
        SyntheticInterfaceProvenance::single(root_member.clone()),
    );
    module.function_provenance.insert(
        FunctionId(1),
        SyntheticInterfaceProvenance::single(helper_member.clone()),
    );
    module.function_provenance.insert(
        FunctionId(2),
        SyntheticInterfaceProvenance::single(unreachable_member),
    );

    let function_facts = collect_module_function_link_facts(&module)
        .expect("per-function link facts should retain provenance");
    let reachability =
        collect_reachability_from_function_link_facts(&function_facts, &[FunctionId(0)])
            .expect("reachable function provenance should be collected");

    let expected = SyntheticInterfaceProvenance::from_members(vec![root_member, helper_member]);
    assert_eq!(
        reachability.reachable_function_provenance().members(),
        expected.members(),
        "only reachable functions should contribute provenance"
    );
}

#[test]
fn first_project_context_function_preserves_breadth_first_direct_provenance() {
    let mut module = hir_module(
        FunctionId(0),
        vec![
            function(FunctionId(0), BlockId(0)),
            function(FunctionId(1), BlockId(1)),
            function(FunctionId(2), BlockId(2)),
        ],
        vec![
            block(
                BlockId(0),
                vec![
                    call_statement(0, CallTarget::Local(FunctionId(1))),
                    call_statement(1, CallTarget::Local(FunctionId(2))),
                ],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(1),
                Vec::new(),
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(2),
                Vec::new(),
                HirTerminator::Return(HirValueRange::empty()),
            ),
        ],
    );
    let first_member = SyntheticInterfaceMemberIdentity::new(
        SyntheticInterfaceClass::ProjectContext,
        "project",
        "first-helper",
    );
    let second_member = SyntheticInterfaceMemberIdentity::new(
        SyntheticInterfaceClass::ProjectContext,
        "project",
        "second-helper",
    );
    let first_provenance = SyntheticInterfaceProvenance::single(first_member.clone());
    module
        .function_provenance
        .insert(FunctionId(1), first_provenance.clone());
    module.function_provenance.insert(
        FunctionId(2),
        SyntheticInterfaceProvenance::single(second_member),
    );

    let reachability = collect_test_reachability(&module, &[FunctionId(0)])
        .expect("reachable function provenance should be collected");
    let offending_function = reachability
        .first_project_context_function()
        .expect("first reachable ProjectContext function should be retained");

    assert_eq!(offending_function.function_id(), FunctionId(1));
    assert_eq!(
        offending_function
            .synthetic_interface_provenance()
            .members(),
        first_provenance.members(),
        "the first offender must retain only its direct member-granular provenance"
    );
    assert!(
        offending_function.declaration_span().is_none(),
        "the compatibility collector intentionally has no authored source span"
    );
}

#[test]
fn function_link_facts_reject_missing_function_provenance() {
    let module = hir_module(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![block(
            BlockId(0),
            Vec::new(),
            HirTerminator::Return(HirValueRange::empty()),
        )],
    );
    let mut module_without_provenance = module;
    module_without_provenance.function_provenance.clear();

    let error = collect_module_function_link_facts(&module_without_provenance)
        .expect_err("missing function provenance must be an invariant error");
    assert!(
        error.message.contains("provenance"),
        "error should identify missing function provenance: {}",
        error.message
    );
}

#[test]
fn retained_block_facts_preserve_cross_function_breadth_first_diagnostic_order() {
    let external_from_first_callee = ExternalFunctionId::Synthetic(220);
    let external_from_second_callee = ExternalFunctionId::Synthetic(221);
    let second_callee_location = Some(call_site_span(30, 2));
    let first_callee_successor_location = Some(call_site_span(40, 2));
    let module = hir_module(
        FunctionId(0),
        vec![
            function(FunctionId(0), BlockId(0)),
            function(FunctionId(1), BlockId(1)),
            function(FunctionId(2), BlockId(2)),
        ],
        vec![
            block(
                BlockId(0),
                vec![
                    call_statement(0, CallTarget::Local(FunctionId(1))),
                    call_statement(1, CallTarget::Local(FunctionId(2))),
                ],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(1),
                vec![],
                HirTerminator::Jump {
                    target: BlockId(3),
                    args: vec![],
                },
            ),
            block(
                BlockId(2),
                vec![
                    call_statement_at(
                        2,
                        CallTarget::External(external_from_second_callee),
                        second_callee_location,
                    ),
                    map_statement_at(4, HirMapOp::Contains, second_callee_location),
                ],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(3),
                vec![
                    call_statement_at(
                        3,
                        CallTarget::External(external_from_first_callee),
                        first_callee_successor_location,
                    ),
                    map_statement_at(5, HirMapOp::Clear, first_callee_successor_location),
                ],
                HirTerminator::Return(HirValueRange::empty()),
            ),
        ],
    );

    let reachability = collect_test_reachability(
        &module,
        &[module
            .start_function
            .expect("normal test module should have start")],
    )
    .expect("retained facts should preserve breadth-first ordering");

    assert_reachable_external_calls(
        &reachability,
        &[
            (external_from_second_callee, second_callee_location),
            (external_from_first_callee, first_callee_successor_location),
        ],
    );
    assert_eq!(
        reachability
            .reachable_map_uses
            .iter()
            .map(|map_use| map_use.span)
            .collect::<Vec<_>>(),
        vec![second_callee_location, first_callee_successor_location]
    );
}

#[test]
fn backend_selection_rejects_a_detached_cfg_with_colliding_ids() {
    let source_module = hir_module(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![block(
            BlockId(0),
            vec![],
            HirTerminator::Return(HirValueRange::empty()),
        )],
    );
    let source_reachability = collect_test_reachability(&source_module, &[FunctionId(0)])
        .expect("source selection should be valid");
    let target_module = hir_module(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![
            block(
                BlockId(0),
                vec![],
                HirTerminator::Jump {
                    target: BlockId(1),
                    args: vec![],
                },
            ),
            block(
                BlockId(1),
                vec![],
                HirTerminator::Return(HirValueRange::empty()),
            ),
        ],
    );

    let error = source_reachability
        .backend_selection()
        .validate_for_hir(&target_module)
        .expect_err("selection from another CFG must be rejected");

    assert!(error.message.contains("does not match the CFG"));
}

#[test]
fn backend_selection_rejects_a_detached_call_graph_with_colliding_ids() {
    let source_module = hir_module(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![block(
            BlockId(0),
            vec![],
            HirTerminator::Return(HirValueRange::empty()),
        )],
    );
    let source_reachability = collect_test_reachability(&source_module, &[FunctionId(0)])
        .expect("source selection should be valid");
    let target_module = hir_module(
        FunctionId(0),
        vec![
            function(FunctionId(0), BlockId(0)),
            function(FunctionId(1), BlockId(1)),
        ],
        vec![
            block(
                BlockId(0),
                vec![call_statement(0, CallTarget::Local(FunctionId(1)))],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(1),
                vec![],
                HirTerminator::Return(HirValueRange::empty()),
            ),
        ],
    );

    let error = source_reachability
        .backend_selection()
        .validate_for_hir(&target_module)
        .expect_err("selection with an omitted callee must be rejected");

    assert!(error.message.contains("omits callee"));
}

#[test]
fn backend_selection_rejects_a_detached_closure_formation_with_colliding_ids() {
    let registry = ExternalPackageRegistry::new();
    let lower = |argument| {
        let source = r#"receive {action {}:
    return
}

runner {forwarded {}:
    receive(ARGUMENT)
}

unused {:
    receive({: return})
}
"#
        .replace("ARGUMENT", argument);
        let (build_result, mut path_fork, mut string_table) =
            parse_single_file_ast_build_result_with_registry(&source, registry.clone())
                .expect("closure fixture should parse");
        let module = lower_hir(
            build_result.ast,
            &mut string_table,
            &mut path_fork,
            &registry,
        );
        let function = |name| lowered_function_id(&module, &path_fork, &string_table, name);
        let ids = (function("runner"), function("receive"), function("unused"));
        (module, ids)
    };
    let (source_module, (runner, receiver, _)) = lower("forwarded");
    let (target_module, (target_runner, target_receiver, unused)) = lower("{: return}");
    assert_eq!((runner, receiver), (target_runner, target_receiver));

    let source_reachability = collect_test_reachability(&source_module, &[runner])
        .expect("source selection should build");
    let target_reachability = collect_test_reachability(&target_module, &[runner])
        .expect("target selection should build");
    let source_selection = source_reachability.backend_selection();
    let target_selection = target_reachability.backend_selection();
    for function in [runner, receiver] {
        assert_eq!(
            source_selection.blocks_for_function(function),
            target_selection.blocks_for_function(function),
            "the closure formation should not change selected CFG membership",
        );
    }

    let closure_body_passed_by = |caller| {
        let entry = target_module
            .functions
            .iter()
            .find(|function| function.id == caller)
            .expect("caller should lower to HIR")
            .entry;
        let block = target_module
            .block(entry)
            .expect("caller entry should exist");
        let arguments = block
            .statements
            .iter()
            .find_map(|statement| match &statement.kind {
                HirStatementKind::Call {
                    target: CallTarget::Local(callee),
                    args,
                    ..
                } if *callee == receiver => Some(target_module.expressions.values(*args)),
                _ => None,
            })
            .expect("caller should pass its closure to the receiver");
        let &[argument] = arguments else {
            panic!("receiver should take just a callback");
        };
        let HirExpressionKind::Closure { body, .. } =
            target_module.expressions.expression(argument).kind
        else {
            panic!("receiver argument should form a closure");
        };
        body
    };
    let required_body = closure_body_passed_by(runner);
    assert!(!source_selection.contains_function(required_body));
    assert!(target_selection.contains_function(required_body));
    assert!(!target_selection.contains_function(closure_body_passed_by(unused)));
    target_selection
        .validate_for_hir(&target_module)
        .expect("the target's own selection should be valid");

    let error = source_selection
        .validate_for_hir(&target_module)
        .expect_err("a detached selection omitting the formed closure must be rejected");
    assert_eq!(error.kind, InfrastructureFailureKind::HirTransformation);
}

#[test]
fn cfg_successors_cover_branch_match_break_continue_and_terminal_edges() {
    let module = hir_module(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![
            block(
                BlockId(0),
                vec![],
                HirTerminator::If {
                    condition: bool_expression(0),
                    then_block: BlockId(1),
                    else_block: BlockId(2),
                },
            ),
            block(
                BlockId(1),
                vec![],
                HirTerminator::Jump {
                    target: BlockId(3),
                    args: vec![],
                },
            ),
            block(
                BlockId(2),
                vec![],
                HirTerminator::Invoke {
                    id: HirNodeId(100),
                    span: None,
                    operation: HirFallibleOperation::ValidateFloat {
                        source: float_expression(3),
                    },
                    success: BlockId(4),
                    success_results: vec![LocalId(100)],
                    failure: BlockId(5),
                    error_result: LocalId(101),
                },
            ),
            block(
                BlockId(3),
                vec![],
                HirTerminator::Match {
                    scrutinee: int_expression(2),
                    arms: vec![match_arm(BlockId(6)), match_arm(BlockId(7))],
                },
            ),
            block(
                BlockId(4),
                vec![],
                HirTerminator::Break { target: BlockId(8) },
            ),
            block(
                BlockId(5),
                vec![],
                HirTerminator::Continue { target: BlockId(9) },
            ),
            block(
                BlockId(6),
                vec![],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(7),
                vec![],
                HirTerminator::ReturnError(unit_expression(4)),
            ),
            block(
                BlockId(8),
                vec![],
                HirTerminator::AssertFailure {
                    message: unit_expression(8),
                    message_evaluation: HirAssertionMessageEvaluation::Default,
                },
            ),
            block(
                BlockId(9),
                vec![],
                HirTerminator::RuntimeFailure {
                    message: "stop".to_owned(),
                    cause: None,
                    kind: RuntimeFailureKind::NoMatchFallback,
                },
            ),
        ],
    );

    let reachability = collect_test_reachability(
        &module,
        &[module
            .start_function
            .expect("normal test module should have start")],
    )
    .expect("reachability should follow CFG edges");

    assert_reachability(&reachability, &[0], &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9], &[]);
    assert_eq!(reachability.reachable_assertion_messages.len(), 1);
    assert_eq!(
        reachability.reachable_assertion_messages[0].evaluation,
        HirAssertionMessageEvaluation::Default
    );
}

#[test]
fn custom_roots_are_supported_without_using_module_start() {
    let external_function = ExternalFunctionId::Synthetic(300);
    let call_site_location = Some(call_site_span(60, 2));
    let module = hir_module(
        FunctionId(0),
        vec![
            function(FunctionId(0), BlockId(0)),
            function(FunctionId(1), BlockId(1)),
        ],
        vec![
            block(
                BlockId(0),
                vec![],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(1),
                vec![call_statement_at(
                    0,
                    CallTarget::External(external_function),
                    call_site_location,
                )],
                HirTerminator::Return(HirValueRange::empty()),
            ),
        ],
    );

    let reachability = collect_test_reachability(&module, &[FunctionId(1)])
        .expect("reachability should collect from explicit roots");

    assert_reachability(&reachability, &[1], &[1], &[external_function]);
    assert_reachable_external_calls(&reachability, &[(external_function, call_site_location)]);
}

#[test]
fn reachability_records_reachable_map_uses_only() {
    let operation_location = Some(call_site_span(41, 4));
    let unreachable_location = Some(call_site_span(50, 6));
    let module = hir_module(
        FunctionId(0),
        vec![
            function(FunctionId(0), BlockId(0)),
            function(FunctionId(1), BlockId(1)),
        ],
        vec![
            block(
                BlockId(0),
                vec![
                    HirStatement {
                        id: HirNodeId(10),
                        kind: HirStatementKind::Expr(map_literal_expression(10)),
                        span: None,
                    },
                    map_statement_at(11, HirMapOp::Contains, operation_location),
                ],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(1),
                vec![
                    HirStatement {
                        id: HirNodeId(12),
                        kind: HirStatementKind::Expr(map_literal_expression(12)),
                        span: None,
                    },
                    map_statement_at(13, HirMapOp::Clear, unreachable_location),
                ],
                HirTerminator::Return(HirValueRange::empty()),
            ),
        ],
    );

    let reachability = collect_test_reachability(
        &module,
        &[module
            .start_function
            .expect("normal test module should have start")],
    )
    .expect("reachability should collect map uses");

    assert_eq!(
        reachable_map_use_summaries(&reachability),
        vec![
            ("literal".to_owned(), None),
            ("contains".to_owned(), operation_location),
        ],
        "only map uses in reachable blocks should be reported"
    );
}

#[test]
fn reachability_records_ordered_resource_and_site_root_uses_per_owner() {
    let mut resource_table = ModuleResourceTable::new();
    let resource_id = resource_table.intern_origin(
        StableResourceOriginId::module_owned(
            StableModuleOriginIdentity::from_portable_path(
                StablePackageIdentity::project_local("reachability-tests"),
                String::new(),
                ModuleRootRole::Normal,
            ),
            PortableResourcePath::from_relative_logical_path(Path::new("assets/logo.svg"))
                .expect("fixture resource path should be portable"),
        ),
        None,
    );
    let first_location = Some(call_site_span(40, 2));
    let second_location = Some(call_site_span(41, 4));
    let unreachable_location = Some(call_site_span(50, 6));
    let mut expressions = test_expression_store();
    let module = hir_module_with_expressions(
        FunctionId(0),
        vec![
            function(FunctionId(0), BlockId(0)),
            function(FunctionId(1), BlockId(1)),
        ],
        vec![
            block(
                BlockId(0),
                vec![
                    structural_string_statement(
                        &mut expressions,
                        10,
                        vec![
                            ConstStringPiece::Resource(resource_id, 0),
                            ConstStringPiece::SiteRoot(0),
                        ],
                        first_location,
                    ),
                    structural_string_statement(
                        &mut expressions,
                        11,
                        vec![ConstStringPiece::Resource(resource_id, 0)],
                        second_location,
                    ),
                ],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(1),
                vec![structural_string_statement(
                    &mut expressions,
                    12,
                    vec![ConstStringPiece::Resource(resource_id, 0)],
                    unreachable_location,
                )],
                HirTerminator::Return(HirValueRange::empty()),
            ),
        ],
        expressions,
    );

    let reachability = collect_test_reachability(
        &module,
        &[module
            .start_function
            .expect("normal test module should have start")],
    )
    .expect("reachability should collect structural uses");

    assert_eq!(
        reachability
            .reachable_resource_uses
            .iter()
            .map(|resource_use| (
                resource_use.resource_id,
                resource_use.owner,
                resource_use.span
            ))
            .collect::<Vec<_>>(),
        vec![
            (resource_id, FunctionId(0), first_location),
            (resource_id, FunctionId(0), second_location),
        ],
        "repeated origins retain each authored use in order"
    );
    assert_eq!(
        reachability
            .reachable_site_root_uses
            .iter()
            .map(|site_root_use| (site_root_use.owner, site_root_use.span))
            .collect::<Vec<_>>(),
        vec![(FunctionId(0), first_location)],
        "site-root use keeps its exact executable owner"
    );
}

#[test]
fn reachability_records_ordered_resource_and_site_root_uses_across_blocks() {
    let mut resource_table = ModuleResourceTable::new();
    let resource_id = resource_table.intern_origin(
        StableResourceOriginId::module_owned(
            StableModuleOriginIdentity::from_portable_path(
                StablePackageIdentity::project_local("reachability-tests"),
                String::new(),
                ModuleRootRole::Normal,
            ),
            PortableResourcePath::from_relative_logical_path(Path::new("assets/logo.svg"))
                .expect("fixture resource path should be portable"),
        ),
        None,
    );
    let outer_location = Some(call_site_span(40, 2));
    let nested_branch_location = Some(call_site_span(41, 4));
    let sibling_branch_location = Some(call_site_span(42, 6));
    let after_branch_location = Some(call_site_span(43, 8));
    let mut expressions = test_expression_store();
    let module = hir_module_with_expressions(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![
            block(
                BlockId(0),
                vec![structural_string_statement(
                    &mut expressions,
                    10,
                    vec![
                        ConstStringPiece::Resource(resource_id, 0),
                        ConstStringPiece::SiteRoot(0),
                        ConstStringPiece::Resource(resource_id, 0),
                    ],
                    outer_location,
                )],
                HirTerminator::If {
                    condition: bool_expression(0),
                    then_block: BlockId(2),
                    else_block: BlockId(1),
                },
            ),
            block(
                BlockId(1),
                vec![structural_string_statement(
                    &mut expressions,
                    11,
                    vec![
                        ConstStringPiece::Resource(resource_id, 0),
                        ConstStringPiece::SiteRoot(0),
                    ],
                    sibling_branch_location,
                )],
                HirTerminator::Jump {
                    target: BlockId(4),
                    args: vec![],
                },
            ),
            block(
                BlockId(2),
                vec![structural_string_statement(
                    &mut expressions,
                    12,
                    vec![
                        ConstStringPiece::Resource(resource_id, 0),
                        ConstStringPiece::SiteRoot(0),
                        ConstStringPiece::Resource(resource_id, 0),
                    ],
                    nested_branch_location,
                )],
                HirTerminator::Jump {
                    target: BlockId(4),
                    args: vec![],
                },
            ),
            block(
                BlockId(4),
                vec![structural_string_statement(
                    &mut expressions,
                    13,
                    vec![
                        ConstStringPiece::Resource(resource_id, 0),
                        ConstStringPiece::SiteRoot(0),
                        ConstStringPiece::Resource(resource_id, 0),
                    ],
                    after_branch_location,
                )],
                HirTerminator::Return(HirValueRange::empty()),
            ),
        ],
        expressions,
    );

    let reachability = collect_test_reachability(
        &module,
        &[module
            .start_function
            .expect("normal test module should have start")],
    )
    .expect("reachability should collect structural uses across CFG blocks");

    assert_eq!(
        reachability
            .reachable_resource_uses
            .iter()
            .map(|resource_use| (
                resource_use.resource_id,
                resource_use.owner,
                resource_use.span
            ))
            .collect::<Vec<_>>(),
        vec![
            (resource_id, FunctionId(0), outer_location),
            (resource_id, FunctionId(0), outer_location),
            (resource_id, FunctionId(0), nested_branch_location),
            (resource_id, FunctionId(0), nested_branch_location),
            (resource_id, FunctionId(0), sibling_branch_location),
            (resource_id, FunctionId(0), after_branch_location),
            (resource_id, FunctionId(0), after_branch_location),
        ],
        "resource uses must follow breadth-first block order and retain repeats",
    );
    assert_eq!(
        reachability
            .reachable_site_root_uses
            .iter()
            .map(|site_root_use| (site_root_use.owner, site_root_use.span))
            .collect::<Vec<_>>(),
        vec![
            (FunctionId(0), outer_location),
            (FunctionId(0), nested_branch_location),
            (FunctionId(0), sibling_branch_location),
            (FunctionId(0), after_branch_location),
        ],
        "site-root uses must follow breadth-first block order",
    );
}

#[test]
fn missing_function_references_are_internal_hir_errors() {
    let module = hir_module(FunctionId(0), vec![], vec![]);

    let error = collect_test_reachability(&module, &[FunctionId(99)])
        .expect_err("missing root function should fail");

    assert_eq!(error.kind, InfrastructureFailureKind::HirTransformation);
    assert!(error.message.contains("Function link facts are missing"));
}

#[test]
fn missing_block_references_are_internal_hir_errors() {
    let module = hir_module(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![block(
            BlockId(0),
            vec![],
            HirTerminator::Jump {
                target: BlockId(99),
                args: vec![],
            },
        )],
    );

    let error = collect_test_reachability(
        &module,
        &[module
            .start_function
            .expect("normal test module should have start")],
    )
    .expect_err("missing target block should fail");

    assert_eq!(error.kind, InfrastructureFailureKind::HirTransformation);
    assert!(error.message.contains("Unknown HIR block id"));
}

#[test]
fn uninitialized_terminators_are_internal_hir_errors() {
    let module = hir_module(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![block(BlockId(0), vec![], HirTerminator::Uninitialized)],
    );

    let error = collect_test_reachability(
        &module,
        &[module
            .start_function
            .expect("normal test module should have start")],
    )
    .expect_err("uninitialized terminator should fail");

    assert_eq!(error.kind, InfrastructureFailureKind::HirTransformation);
    assert!(error.message.contains("Uninitialized HIR terminator"));
}

fn hir_module(
    start_function: FunctionId,
    functions: Vec<HirFunction>,
    blocks: Vec<HirBlock>,
) -> HirModule {
    hir_module_with_expressions(start_function, functions, blocks, test_expression_store())
}

fn hir_module_with_expressions(
    start_function: FunctionId,
    functions: Vec<HirFunction>,
    blocks: Vec<HirBlock>,
    expressions: HirExpressionStore,
) -> HirModule {
    let mut module = HirModule::new();
    module.expressions = expressions;
    module.expressions.freeze();
    module.start_function = Some(start_function);
    module.functions = functions;
    module.blocks = blocks;
    module.function_provenance = module
        .functions
        .iter()
        .map(|function| (function.id, SyntheticInterfaceProvenance::empty()))
        .collect();
    module
}

fn test_expression_store() -> HirExpressionStore {
    let mut expressions = HirExpressionStore::default();
    expressions
        .append_expression(HirExpression {
            kind: HirExpressionKind::Bool(false),
            ty: builtin_type_ids::BOOL,
            value_kind: ValueKind::RValue,
            region: RegionId(0),
            span: None,
        })
        .expect("unit expression should append");
    expressions
        .append_expression(HirExpression {
            kind: HirExpressionKind::Bool(true),
            ty: builtin_type_ids::BOOL,
            value_kind: ValueKind::Const,
            region: RegionId(0),
            span: None,
        })
        .expect("bool expression should append");
    expressions
        .append_expression(HirExpression {
            kind: HirExpressionKind::FixedScalar(
                FixedScalarValue::signed(FixedScalar::I32, 1).expect("I32 literal in range"),
            ),
            ty: builtin_type_ids::fixed_scalar(FixedScalar::I32),
            value_kind: ValueKind::Const,
            region: RegionId(0),
            span: None,
        })
        .expect("int expression should append");
    expressions
        .append_expression(HirExpression {
            kind: HirExpressionKind::FixedScalar(
                FixedScalarValue::binary_float(FixedScalar::F64, 1.5)
                    .expect("1.5 is exactly representable at F64"),
            ),
            ty: builtin_type_ids::fixed_scalar(FixedScalar::F64),
            value_kind: ValueKind::Const,
            region: RegionId(0),
            span: None,
        })
        .expect("float expression should append");
    expressions
        .append_expression(HirExpression {
            kind: HirExpressionKind::Cast {
                source: HirValueId(2),
                policy: BuiltinCastPolicyId::NumericToString(NumericScalar::Fixed(
                    FixedScalar::I32,
                )),
            },
            ty: builtin_type_ids::STRING,
            value_kind: ValueKind::RValue,
            region: RegionId(0),
            span: None,
        })
        .expect("cast expression should append");
    let map_entries = expressions
        .append_map_entries(
            &[crate::compiler_frontend::hir::expressions::HirMapEntry {
                key: HirValueId(2),
                value: HirValueId(2),
            }],
            None,
        )
        .expect("map entry should append");
    expressions
        .append_expression(HirExpression {
            kind: HirExpressionKind::MapLiteral(map_entries),
            ty: builtin_type_ids::fixed_scalar(FixedScalar::I32),
            value_kind: ValueKind::RValue,
            region: RegionId(0),
            span: None,
        })
        .expect("map literal should append");
    expressions
}

fn collect_test_reachability(
    module: &HirModule,
    roots: &[FunctionId],
) -> Result<HirReachability, crate::compiler_frontend::compiler_errors::InfrastructureFailure> {
    let function_facts = collect_module_function_link_facts(module)?;
    collect_reachability_from_function_link_facts(&function_facts, roots)
}

fn lowered_function_id(
    module: &HirModule,
    path_fork: &PathInternerFork,
    string_table: &StringTable,
    name: &str,
) -> FunctionId {
    module
        .functions
        .iter()
        .find(|function| {
            module
                .side_table
                .resolve_function_name(function.id, path_fork, string_table)
                == Some(name)
        })
        .unwrap_or_else(|| panic!("function '{name}' should lower to HIR"))
        .id
}

fn never_call_target_mut(module: &mut HirModule, runner: FunctionId) -> &mut CallTarget {
    let entry = module
        .functions
        .iter()
        .find(|function| function.id == runner)
        .expect("runner should resolve")
        .entry;
    let block = module
        .blocks
        .iter_mut()
        .find(|block| block.id == entry)
        .expect("the runner entry block should resolve");
    let HirTerminator::NeverCall { target, .. } = &mut block.terminator else {
        panic!("runner should end in a terminating call")
    };
    target
}

fn function(id: FunctionId, entry: BlockId) -> HirFunction {
    HirFunction {
        id,
        entry,
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            [],
            None,
        )),
    }
}

fn block(id: BlockId, statements: Vec<HirStatement>, terminator: HirTerminator) -> HirBlock {
    HirBlock {
        id,
        region: RegionId(0),
        locals: vec![],
        statements,
        terminator,
    }
}

fn match_arm(body: BlockId) -> HirMatchArm {
    HirMatchArm {
        pattern: HirPattern::Wildcard,
        body,
    }
}

fn structural_string_statement(
    expressions: &mut HirExpressionStore,
    id: u32,
    pieces: Vec<ConstStringPiece>,
    span: Option<SourceSpan>,
) -> HirStatement {
    let piece_range = expressions
        .append_string_pieces(&pieces, span)
        .expect("structural-string pieces should append");
    let expression_id = expressions
        .append_expression(HirExpression {
            kind: HirExpressionKind::StructuralString {
                pieces: piece_range,
            },
            ty: builtin_type_ids::STRING,
            value_kind: ValueKind::RValue,
            region: RegionId(0),
            span,
        })
        .expect("structural-string expression should append");
    HirStatement {
        id: HirNodeId(id),
        kind: HirStatementKind::Expr(expression_id),
        span,
    }
}

fn call_statement(id: u32, target: CallTarget) -> HirStatement {
    call_statement_at(id, target, None)
}
fn call_statement_at(id: u32, target: CallTarget, span: Option<SourceSpan>) -> HirStatement {
    HirStatement {
        id: HirNodeId(id),
        kind: HirStatementKind::Call {
            target,
            args: HirValueRange::empty(),
            results: vec![],
        },
        span,
    }
}

fn map_statement_at(id: u32, op: HirMapOp, span: Option<SourceSpan>) -> HirStatement {
    HirStatement {
        id: HirNodeId(id),
        kind: HirStatementKind::MapOp {
            op,
            receiver: int_expression(2),
            args: HirValueRange::empty(),
            result: None::<HirLocalDestination>,
        },
        span,
    }
}

fn unit_expression(_id: u32) -> HirValueId {
    HirValueId(0)
}

fn bool_expression(_id: u32) -> HirValueId {
    HirValueId(1)
}

fn int_expression(_id: u32) -> HirValueId {
    HirValueId(2)
}

fn float_expression(_id: u32) -> HirValueId {
    HirValueId(3)
}

fn float_statement(
    id: u32,
    kind: ReachableFloatStatementKind,
    span: Option<SourceSpan>,
) -> HirStatement {
    let failure_mode = NumericFailureMode::Trap;
    let source = float_expression(id);
    let result = LocalId(9000);

    HirStatement {
        id: HirNodeId(id),
        kind: match kind {
            ReachableFloatStatementKind::FormatFloat => HirStatementKind::FormatFloat {
                source,
                failure_mode,
                result: HirLocalDestination::Define(result),
            },
            ReachableFloatStatementKind::ValidateFloat => HirStatementKind::ValidateFloat {
                source,
                failure_mode,
                result: HirLocalDestination::Define(result),
            },
        },
        span,
    }
}

fn cast_expression(_id: u32) -> HirValueId {
    HirValueId(4)
}

#[test]
fn reachability_records_reachable_runtime_casts_only() {
    let module = hir_module(
        FunctionId(0),
        vec![
            function(FunctionId(0), BlockId(0)),
            function(FunctionId(1), BlockId(1)),
        ],
        vec![
            block(
                BlockId(0),
                vec![HirStatement {
                    id: HirNodeId(10),
                    kind: HirStatementKind::Expr(cast_expression(10)),
                    span: None,
                }],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(1),
                vec![HirStatement {
                    id: HirNodeId(11),
                    kind: HirStatementKind::Expr(cast_expression(11)),
                    span: None,
                }],
                HirTerminator::Return(HirValueRange::empty()),
            ),
        ],
    );

    let reachability = collect_test_reachability(
        &module,
        &[module
            .start_function
            .expect("normal test module should have start")],
    )
    .expect("reachability should collect casts");

    assert_eq!(
        reachability.reachable_runtime_casts.len(),
        1,
        "only casts in reachable blocks should be reported"
    );
}

/// A place whose index is the runtime cast at `cast_expression(0)`.
///
/// WHY: the cast is reachable only through the place's projection, which is the edge the
/// reachability collector must follow for every place-reading or place-writing statement.
fn cast_indexed_place(expressions: &mut HirExpressionStore) -> HirPlace {
    HirPlace::local(LocalId(0))
        .with_index(cast_expression(0), expressions, None)
        .expect("index projection should append")
}

#[test]
fn reachability_collects_runtime_casts_in_place_index_reads() {
    let mut expressions = test_expression_store();
    let place = cast_indexed_place(&mut expressions);
    let load = expressions
        .append_expression(HirExpression {
            kind: HirExpressionKind::Load(place),
            ty: builtin_type_ids::STRING,
            value_kind: ValueKind::Place,
            region: RegionId(0),
            span: None,
        })
        .expect("load should append");
    let copy = expressions
        .append_expression(HirExpression {
            kind: HirExpressionKind::Copy(place),
            ty: builtin_type_ids::STRING,
            value_kind: ValueKind::RValue,
            region: RegionId(0),
            span: None,
        })
        .expect("copy should append");
    let module = hir_module_with_expressions(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![block(
            BlockId(0),
            vec![
                HirStatement {
                    id: HirNodeId(10),
                    kind: HirStatementKind::Expr(load),
                    span: None,
                },
                HirStatement {
                    id: HirNodeId(11),
                    kind: HirStatementKind::Expr(copy),
                    span: None,
                },
            ],
            HirTerminator::Return(HirValueRange::empty()),
        )],
        expressions,
    );

    let reachability = collect_test_reachability(&module, &[FunctionId(0)])
        .expect("reachability should collect place index casts");

    assert_eq!(
        reachability.reachable_runtime_casts.len(),
        2,
        "casts in Load and Copy place indexes should be reachable"
    );
}

#[test]
fn reachability_collects_runtime_casts_in_assignment_place_indexes() {
    let mut expressions = test_expression_store();
    let place = cast_indexed_place(&mut expressions);
    let module = hir_module_with_expressions(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![block(
            BlockId(0),
            vec![HirStatement {
                id: HirNodeId(10),
                kind: HirStatementKind::Write {
                    target: HirWriteTarget::AssignPlace(place),
                    value: bool_expression(10),
                },
                span: None,
            }],
            HirTerminator::Return(HirValueRange::empty()),
        )],
        expressions,
    );

    let reachability = collect_test_reachability(&module, &[FunctionId(0)])
        .expect("reachability should collect assignment index casts");

    assert_eq!(
        reachability.reachable_runtime_casts.len(),
        1,
        "casts in an assignment target's index should be reachable"
    );
}

#[test]
fn reachability_collects_runtime_casts_in_cfg_guards() {
    let module = hir_module(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![
            block(
                BlockId(0),
                vec![],
                HirTerminator::If {
                    condition: cast_expression(10),
                    then_block: BlockId(1),
                    else_block: BlockId(1),
                },
            ),
            block(
                BlockId(1),
                vec![],
                HirTerminator::Return(HirValueRange::empty()),
            ),
        ],
    );

    let reachability = collect_test_reachability(&module, &[FunctionId(0)])
        .expect("reachability should collect guard casts");

    assert_eq!(
        reachability.reachable_runtime_casts.len(),
        1,
        "casts in a match guard should be reachable"
    );
}

#[test]
fn reachability_collects_runtime_casts_in_match_pattern_values() {
    let module = hir_module(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![
            block(
                BlockId(0),
                vec![],
                HirTerminator::Match {
                    scrutinee: bool_expression(10),
                    arms: vec![
                        HirMatchArm {
                            pattern: HirPattern::Literal(cast_expression(10)),
                            body: BlockId(1),
                        },
                        HirMatchArm {
                            pattern: HirPattern::Relational {
                                op: HirRelationalPatternOp::GreaterThan,
                                value: cast_expression(10),
                            },
                            body: BlockId(1),
                        },
                    ],
                },
            ),
            block(
                BlockId(1),
                vec![],
                HirTerminator::Return(HirValueRange::empty()),
            ),
        ],
    );

    let reachability = collect_test_reachability(&module, &[FunctionId(0)])
        .expect("reachability should collect pattern value casts");

    assert_eq!(
        reachability.reachable_runtime_casts.len(),
        2,
        "casts in literal and relational pattern values should be reachable"
    );
}

#[test]
fn reachability_records_reachable_float_statements_only() {
    let reachable_location = Some(call_site_span(30, 2));
    let unreachable_location = Some(call_site_span(50, 4));
    let module = hir_module(
        FunctionId(0),
        vec![
            function(FunctionId(0), BlockId(0)),
            function(FunctionId(1), BlockId(1)),
        ],
        vec![
            block(
                BlockId(0),
                vec![float_statement(
                    10,
                    ReachableFloatStatementKind::FormatFloat,
                    reachable_location,
                )],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(1),
                vec![float_statement(
                    11,
                    ReachableFloatStatementKind::ValidateFloat,
                    unreachable_location,
                )],
                HirTerminator::Return(HirValueRange::empty()),
            ),
        ],
    );

    let reachability = collect_test_reachability(
        &module,
        &[module
            .start_function
            .expect("normal test module should have start")],
    )
    .expect("reachability should collect float statements");

    assert_eq!(
        reachability.reachable_float_statements.len(),
        1,
        "only float statements in reachable blocks should be reported"
    );
    assert_eq!(
        reachability.reachable_float_statements[0].kind,
        ReachableFloatStatementKind::FormatFloat
    );
}

#[test]
fn never_call_reachability_keeps_nested_argument_calls_and_map_facts() {
    let registry = ExternalPackageRegistry::new();
    let (build_result, mut path_fork, mut string_table) =
        parse_single_file_ast_build_result_with_registry(
            r#"callee {value I32, values [I32 -> [I32 -> I32]]  -> !:
    assert(false)
}

empty {  -> I32:
    return 1
}

runner {  -> !:
    callee(empty(), [1 -> [2 -> 3]])
}
"#,
            registry.clone(),
        )
        .expect("Never source must parse through the frontend");
    let module = lower_hir(
        build_result.ast,
        &mut string_table,
        &mut path_fork,
        &registry,
    );
    let empty = lowered_function_id(&module, &path_fork, &string_table, "empty");
    let runner = lowered_function_id(&module, &path_fork, &string_table, "runner");
    let reachability = collect_test_reachability(&module, &[runner])
        .expect("reachability from the runner should build");

    assert!(
        reachability.backend_selection().contains_function(empty),
        "an ordinary call nested inside a Never argument keeps its callee reachable"
    );
    let map_uses = reachability
        .reachable_map_uses
        .iter()
        .filter(|use_row| use_row.kind == ReachableMapUseKind::Literal)
        .count();
    assert_eq!(
        map_uses, 2,
        "nested map-literal arguments remain reachable expression facts"
    );
}

#[test]
fn never_call_reachability_keeps_a_generated_target_requirement() {
    let registry = ExternalPackageRegistry::new();
    let (build_result, mut path_fork, mut string_table) =
        parse_single_file_ast_build_result_with_registry(
            r#"callee {  -> !:
    assert(false)
}

runner {  -> !:
    callee()
}
"#,
            registry.clone(),
        )
        .expect("Never source must parse through the frontend");
    let mut module = lower_hir(
        build_result.ast,
        &mut string_table,
        &mut path_fork,
        &registry,
    );
    let runner = lowered_function_id(&module, &path_fork, &string_table, "runner");
    let origin = OriginFunctionId::new_free(
        StableModuleOriginIdentity::from_portable_path(
            StablePackageIdentity::project_local("test"),
            "provider".to_owned(),
            ModuleRootRole::Normal,
        ),
        "callee".to_owned(),
    );
    let identity = GeneratedFunctionIdentity::new(
        GeneratedDeclarationIdentity::Public(origin),
        Box::new([]),
        Box::new([]),
    );
    *never_call_target_mut(&mut module, runner) = CallTarget::Generated(Box::new(identity.clone()));

    let reachability = collect_test_reachability(&module, &[runner])
        .expect("reachability from the runner should build");
    assert!(
        reachability
            .reachable_generated_functions
            .contains(&identity),
        "a standalone Never call retains its generated target requirement"
    );
}

#[test]
fn never_call_reachability_keeps_a_binding_backed_target_import() {
    let registry = ExternalPackageRegistry::new();
    let (build_result, mut path_fork, mut string_table) =
        parse_single_file_ast_build_result_with_registry(
            r#"callee {  -> !:
    assert(false)
}

runner {  -> !:
    callee()
}
"#,
            registry.clone(),
        )
        .expect("Never source must parse through the frontend");
    let mut module = lower_hir(
        build_result.ast,
        &mut string_table,
        &mut path_fork,
        &registry,
    );
    let runner = lowered_function_id(&module, &path_fork, &string_table, "runner");
    let mut registry = ExternalPackageRegistry::new();
    let external = registry
        .register_function(ExternalFunctionDef {
            name: "exit_now".to_owned(),
            parameters: vec![],
            return_contract: external_never(),
            const_eval: None,
            numeric_contract: ExternalNumericContract::Unknown,
            suspension: ExternalSuspension::Unknown,
            lowerings: ExternalFunctionLowerings::default(),
        })
        .expect("synthetic Never binding should register");
    *never_call_target_mut(&mut module, runner) = CallTarget::External(external);

    let reachability = collect_test_reachability(&module, &[runner])
        .expect("reachability from the runner should build");
    assert!(
        reachability
            .reachable_external_functions
            .contains(&external),
        "the binding-backed terminating target stays imported"
    );
    assert_eq!(
        reachability.reachable_external_calls.len(),
        1,
        "the external call site is retained exactly once"
    );
}

fn map_literal_expression(_id: u32) -> HirValueId {
    HirValueId(5)
}

fn assert_reachability(
    reachability: &HirReachability,
    function_ids: &[u32],
    block_ids: &[u32],
    external_function_ids: &[ExternalFunctionId],
) {
    assert_eq!(
        sorted_function_ids(reachability),
        function_ids,
        "reachable functions differ"
    );
    assert_eq!(
        sorted_block_ids(reachability),
        block_ids,
        "reachable blocks differ"
    );
    assert_eq!(
        sorted_external_function_ids(reachability),
        sorted_external_ids(external_function_ids),
        "reachable external functions differ"
    );
}

fn assert_reachable_external_calls(
    reachability: &HirReachability,
    expected_calls: &[(ExternalFunctionId, Option<SourceSpan>)],
) {
    let actual_calls = reachability
        .reachable_external_calls
        .iter()
        .map(|call| (external_id_sort_key(&call.function_id), call.span))
        .collect::<Vec<_>>();

    let expected_calls = expected_calls
        .iter()
        .map(|(function_id, span)| (external_id_sort_key(function_id), *span))
        .collect::<Vec<_>>();

    assert_eq!(
        actual_calls, expected_calls,
        "reachable external call sites differ"
    );
}

fn reachable_map_use_summaries(
    reachability: &HirReachability,
) -> Vec<(String, Option<SourceSpan>)> {
    reachability
        .reachable_map_uses
        .iter()
        .map(|map_use| {
            (
                match &map_use.kind {
                    ReachableMapUseKind::Literal => "literal".to_owned(),
                    ReachableMapUseKind::Operation(op) => op.source_name().to_owned(),
                },
                map_use.span,
            )
        })
        .collect()
}

fn call_site_span(start: u32, length: u32) -> SourceSpan {
    let mut extended_spans = ExtendedSpanBuilder::default();
    let local_span = LocalSpan::exact(start, length, &mut extended_spans)
        .expect("small call-site fixture spans should fit inline");
    SourceSpan::new(SourceId::COMPILATION_ROOT, local_span)
}

fn sorted_function_ids(reachability: &HirReachability) -> Vec<u32> {
    let mut ids = reachability
        .backend_selection()
        .functions()
        .iter()
        .map(|function_id| function_id.0)
        .collect::<Vec<_>>();
    ids.sort_unstable();
    ids
}

fn sorted_block_ids(reachability: &HirReachability) -> Vec<u32> {
    let mut ids = reachability
        .backend_selection()
        .blocks()
        .iter()
        .map(|block_id| block_id.0)
        .collect::<Vec<_>>();
    ids.sort_unstable();
    ids
}

fn sorted_external_function_ids(reachability: &HirReachability) -> Vec<String> {
    let mut ids = reachability
        .reachable_external_functions
        .iter()
        .map(external_id_sort_key)
        .collect::<Vec<_>>();
    ids.sort();
    ids
}

fn sorted_external_ids(ids: &[ExternalFunctionId]) -> Vec<String> {
    let mut ids = ids.iter().map(external_id_sort_key).collect::<Vec<_>>();
    ids.sort();
    ids
}

fn external_id_sort_key(id: &ExternalFunctionId) -> String {
    match id {
        ExternalFunctionId::IoPrint => "builtin:print".to_owned(),
        ExternalFunctionId::IoLine => "builtin:line".to_owned(),
        ExternalFunctionId::IoDebug => "builtin:debug".to_owned(),
        ExternalFunctionId::IoWarn => "builtin:warn".to_owned(),
        ExternalFunctionId::IoError => "builtin:error".to_owned(),
        ExternalFunctionId::IoTaskYield => "builtin:io_task_yield".to_owned(),
        ExternalFunctionId::IoInputNew => "builtin:io_input_new".to_owned(),
        ExternalFunctionId::IoInputUpdate => "builtin:io_input_update".to_owned(),
        ExternalFunctionId::IoInputClose => "builtin:io_input_close".to_owned(),
        ExternalFunctionId::IoInputKeyDown => "builtin:io_input_key_down".to_owned(),
        ExternalFunctionId::IoInputKeyPressed => "builtin:io_input_key_pressed".to_owned(),
        ExternalFunctionId::IoInputKeyReleased => "builtin:io_input_key_released".to_owned(),
        ExternalFunctionId::IoInputPointerX => "builtin:io_input_pointer_x".to_owned(),
        ExternalFunctionId::IoInputPointerY => "builtin:io_input_pointer_y".to_owned(),
        ExternalFunctionId::IoInputPointerDown => "builtin:io_input_pointer_down".to_owned(),
        ExternalFunctionId::IoInputPointerPressed => "builtin:io_input_pointer_pressed".to_owned(),
        ExternalFunctionId::IoInputPointerReleased => {
            "builtin:io_input_pointer_released".to_owned()
        }
        ExternalFunctionId::IoInputLastKeyPressed => "builtin:io_input_last_key_pressed".to_owned(),
        ExternalFunctionId::IoInputLastKeyReleased => {
            "builtin:io_input_last_key_released".to_owned()
        }
        ExternalFunctionId::IoInputLastPointerPressed => {
            "builtin:io_input_last_pointer_pressed".to_owned()
        }
        ExternalFunctionId::IoInputLastPointerReleased => {
            "builtin:io_input_last_pointer_released".to_owned()
        }
        ExternalFunctionId::CollectionGet => "builtin:collection_get".to_owned(),
        ExternalFunctionId::CollectionSet => "builtin:collection_set".to_owned(),
        ExternalFunctionId::CollectionPushGrowable => "builtin:collection_push_growable".to_owned(),
        ExternalFunctionId::CollectionPushFixed => "builtin:collection_push_fixed".to_owned(),
        ExternalFunctionId::CollectionAppendProven => "builtin:collection_append_proven".to_owned(),
        ExternalFunctionId::CollectionRemove => "builtin:collection_remove".to_owned(),
        ExternalFunctionId::CollectionLength => "builtin:collection_length".to_owned(),
        ExternalFunctionId::CollectionByteGet(_)
        | ExternalFunctionId::CollectionByteSet(_)
        | ExternalFunctionId::CollectionBytePushGrowable(_)
        | ExternalFunctionId::CollectionBytePushFixed(_) => format!("builtin:{}", id.name()),
        ExternalFunctionId::Synthetic(id) => format!("synthetic:{id}"),
        ExternalFunctionId::UnmappedScalar(id) => format!("unmapped:{id:?}"),
        ExternalFunctionId::NumericInstance(id) => format!("numeric:{id:?}"),
    }
}

#[test]
fn invoke_calls_retain_call_facts_and_both_successors() {
    let external = ExternalFunctionId::Synthetic(900);
    let span = Some(call_site_span(30, 4));
    let module = hir_module(
        FunctionId(0),
        vec![
            function(FunctionId(0), BlockId(0)),
            function(FunctionId(1), BlockId(3)),
        ],
        vec![
            block(
                BlockId(0),
                vec![],
                HirTerminator::Invoke {
                    id: HirNodeId(0),
                    span,
                    operation: HirFallibleOperation::Call {
                        target: CallTarget::Local(FunctionId(1)),
                        args: HirValueRange::empty(),
                    },
                    success: BlockId(1),
                    success_results: vec![],
                    failure: BlockId(2),
                    error_result: LocalId(0),
                },
            ),
            block(
                BlockId(1),
                vec![],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(2),
                vec![call_statement_at(1, CallTarget::External(external), span)],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(3),
                vec![],
                HirTerminator::Return(HirValueRange::empty()),
            ),
        ],
    );
    let facts = collect_module_function_link_facts(&module).expect("Invoke facts should collect");
    assert_eq!(
        facts.direct_call_targets().collect::<Vec<_>>(),
        vec![CallTarget::Local(FunctionId(1))]
    );
    let reachable = collect_reachability_from_function_link_facts(&facts, &[FunctionId(0)])
        .expect("Invoke successors and callee should remain reachable");
    assert_reachability(&reachable, &[0, 1], &[0, 1, 2, 3], &[external]);
    assert_reachable_external_calls(&reachable, &[(external, span)]);
}

#[test]
fn invoke_numeric_facts_preserve_exact_domain_and_recoverable_delivery() {
    let op = HirNumericOp::ordinary(NumericOperator::Add, NumericScalar::Fixed(FixedScalar::I32));
    let span = Some(call_site_span(40, 2));
    let module = hir_module(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![
            block(
                BlockId(0),
                vec![],
                HirTerminator::Invoke {
                    id: HirNodeId(0),
                    span,
                    operation: HirFallibleOperation::NumericOp {
                        op,
                        operands: HirNumericOperands::Binary {
                            left: int_expression(2),
                            right: int_expression(2),
                        },
                    },
                    success: BlockId(1),
                    success_results: vec![LocalId(0)],
                    failure: BlockId(2),
                    error_result: LocalId(1),
                },
            ),
            block(
                BlockId(1),
                vec![],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(2),
                vec![],
                HirTerminator::Return(HirValueRange::empty()),
            ),
        ],
    );
    let reachable = collect_test_reachability(&module, &[FunctionId(0)])
        .expect("numeric Invoke should retain both edges");
    assert_reachability(&reachable, &[0], &[0, 1, 2], &[]);
    assert_eq!(reachable.reachable_numeric_ops.len(), 1);
    let operation = &reachable.reachable_numeric_ops[0];
    assert_eq!(operation.op, op);
    assert_eq!(operation.delivery, ReachableNumericDelivery::Invoke);
    assert_eq!(operation.span, span);
}

#[test]
fn invoke_map_operations_retain_map_facts_and_operand_uses() {
    let span = Some(call_site_span(45, 3));
    let mut expressions = test_expression_store();
    let receiver_statement = structural_string_statement(
        &mut expressions,
        0,
        vec![ConstStringPiece::SiteRoot(0)],
        span,
    );
    let HirStatementKind::Expr(receiver) = receiver_statement.kind else {
        unreachable!("structural string fixture produces an expression");
    };
    let module = hir_module_with_expressions(
        FunctionId(0),
        vec![function(FunctionId(0), BlockId(0))],
        vec![
            block(
                BlockId(0),
                vec![],
                HirTerminator::Invoke {
                    id: HirNodeId(0),
                    span,
                    operation: HirFallibleOperation::MapOp {
                        op: HirMapOp::Get,
                        receiver,
                        args: HirValueRange::empty(),
                    },
                    success: BlockId(1),
                    success_results: vec![LocalId(0)],
                    failure: BlockId(2),
                    error_result: LocalId(1),
                },
            ),
            block(
                BlockId(1),
                vec![],
                HirTerminator::Return(HirValueRange::empty()),
            ),
            block(
                BlockId(2),
                vec![],
                HirTerminator::Return(HirValueRange::empty()),
            ),
        ],
        expressions,
    );
    let reachable = collect_test_reachability(&module, &[FunctionId(0)])
        .expect("native map Invoke should retain both edges");
    assert_reachability(&reachable, &[0], &[0, 1, 2], &[]);
    assert_eq!(reachable.reachable_map_uses.len(), 1);
    assert_eq!(
        reachable.reachable_map_uses[0].kind,
        ReachableMapUseKind::Operation(HirMapOp::Get)
    );
    assert_eq!(reachable.reachable_map_uses[0].span, span);
    assert_eq!(reachable.reachable_site_root_uses.len(), 1);
    assert_eq!(reachable.reachable_site_root_uses[0].span, span);
}
