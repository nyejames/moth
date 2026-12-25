use super::*;
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckReport;
use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::datatypes::numeric_operators::{NumericOperator, NumericSemantics};
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::external_packages::ExternalFunctionId;
use crate::compiler_frontend::hir::blocks::{HirBlock, HirLocal};
use crate::compiler_frontend::hir::expression_store::{HirExpressionStore, HirValueRange};
use crate::compiler_frontend::hir::expressions::{HirExpression, HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::functions::{HirFunction, HirFunctionReturnContract};
use crate::compiler_frontend::hir::ids::{BlockId, HirNodeId, LocalId, RegionId};
use crate::compiler_frontend::hir::numeric::{HirNumericOp, HirNumericOperands};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::regions::HirRegion;
use crate::compiler_frontend::hir::statements::{HirStatement, HirStatementKind, HirWriteTarget};
use crate::compiler_frontend::hir::terminators::{HirFallibleOperation, HirTerminator};
use crate::compiler_frontend::module_compilation::generated::known::KnownGeneratedFunctions;
use crate::compiler_frontend::module_compilation::generated::transaction::GeneratedFunctionTransaction;
use crate::compiler_frontend::public_call_summary::typed::{
    TypedCallAllocationFacts,
    lane::{Lane, Product},
};
use crate::compiler_frontend::public_call_summary::{
    FunctionReturnAliasSummary, PublicCallSummary,
};
use crate::compiler_frontend::semantic_identity::{
    ModuleRootRole, StableModuleOriginIdentity, StablePackageIdentity,
};
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};
use rustc_hash::FxHashMap;

fn provider_origin() -> OriginFunctionId {
    let module_origin = StableModuleOriginIdentity::from_portable_path(
        StablePackageIdentity::project_local("constraint-convergence-tests"),
        "main".to_owned(),
        ModuleRootRole::Normal,
    );
    OriginFunctionId::new_free(module_origin, "provided".to_owned())
}

fn literal_expression(
    store: &mut HirExpressionStore,
    scalar: FixedScalar,
    value: i64,
) -> crate::compiler_frontend::hir::ids::HirValueId {
    let literal = FixedScalarValue::signed(scalar, value).expect("test literal fits");
    store
        .append_expression(HirExpression {
            kind: HirExpressionKind::FixedScalar(literal),
            ty: builtin_type_ids::fixed_scalar(scalar),
            value_kind: ValueKind::Const,
            region: RegionId(0),
            span: None,
        })
        .expect("test expression store accepts a literal")
}

fn summary_with_bits(
    uses_fast_semantics: bool,
    may_trap: bool,
    may_fail: bool,
) -> PublicCallSummary {
    PublicCallSummary {
        parameters: Vec::new(),
        return_alias: FunctionReturnAliasSummary::Known(Box::new(TypedCallAllocationFacts {
            success: Lane::Returning(Product::default()),
            ..Default::default()
        })),
        escapes_builtin_failure: false,
        uses_fast_semantics,
        may_trap,
        may_fail,
        may_suspend: false,
    }
}

/// Build one function whose only dead handler calls an immutable provider leaf.
///
/// Block 0 proves `10 // divisor` total from a same-block single-definition literal, so the
/// `Invoke` failure edge to block 2 is dead for liveness. Block 2 still holds a selected call
/// to a fast/trapping provider: fast use must widen, trap must not.
fn dead_handler_module() -> (HirModule, OriginFunctionId) {
    let provider = provider_origin();
    let mut module = HirModule::new();
    module.regions = vec![HirRegion::lexical(RegionId(0), None)];
    module.expressions = HirExpressionStore::default();

    let left = literal_expression(&mut module.expressions, FixedScalar::I32, 10);
    let divisor_literal = literal_expression(&mut module.expressions, FixedScalar::I32, 2);
    let divisor_local = LocalId(0);
    let divisor_load = module
        .expressions
        .append_expression(HirExpression {
            kind: HirExpressionKind::Load(HirPlace::local(divisor_local)),
            ty: builtin_type_ids::fixed_scalar(FixedScalar::I32),
            value_kind: ValueKind::Place,
            region: RegionId(0),
            span: None,
        })
        .expect("test expression store accepts a load");

    module.blocks = vec![
        HirBlock {
            id: BlockId(0),
            region: RegionId(0),
            locals: vec![HirLocal {
                id: divisor_local,
                ty: builtin_type_ids::fixed_scalar(FixedScalar::I32),
                mutable: false,
                region: RegionId(0),
                span: None,
            }],
            statements: vec![HirStatement {
                id: HirNodeId(0),
                kind: HirStatementKind::Write {
                    target: HirWriteTarget::DefineLocal(divisor_local),
                    value: divisor_literal,
                },
                span: None,
            }],
            terminator: HirTerminator::Invoke {
                id: HirNodeId(1),
                span: None,
                operation: HirFallibleOperation::NumericOp {
                    op: HirNumericOp {
                        operator: NumericOperator::IntegerDivide,
                        domain: NumericScalar::Fixed(FixedScalar::I32),
                        semantics: NumericSemantics::Ordinary,
                    },
                    operands: HirNumericOperands::Binary {
                        left,
                        right: divisor_load,
                    },
                },
                success: BlockId(1),
                success_results: vec![],
                failure: BlockId(2),
                error_result: LocalId(1),
            },
        },
        HirBlock {
            id: BlockId(1),
            region: RegionId(0),
            locals: vec![],
            statements: vec![],
            terminator: HirTerminator::Return(HirValueRange::empty()),
        },
        HirBlock {
            id: BlockId(2),
            region: RegionId(0),
            locals: vec![],
            statements: vec![HirStatement {
                id: HirNodeId(2),
                kind: HirStatementKind::Call {
                    target: CallTarget::CrossModule(provider.clone()),
                    args: HirValueRange::empty(),
                    results: vec![],
                },
                span: None,
            }],
            terminator: HirTerminator::Return(HirValueRange::empty()),
        },
    ];
    module.functions = vec![HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            [],
            None,
        )),
    }];
    module.start_function = Some(FunctionId(0));
    module.imported_call_summaries.insert(
        provider.clone(),
        PublicCallSummary {
            may_suspend: true,
            ..summary_with_bits(true, true, false)
        },
    );
    (module, provider)
}

#[test]
fn dead_handler_calls_propagate_selected_fast_but_not_trap() {
    let (mut hir, provider) = dead_handler_module();
    let mut report = BorrowCheckReport::default();
    report
        .analysis
        .public_call_summaries
        .insert(FunctionId(0), summary_with_bits(false, false, false));

    let records = Vec::new();
    let by_identity = FxHashMap::default();
    let mut transaction =
        GeneratedFunctionTransaction::new(KnownGeneratedFunctions::new(&records, &by_identity));
    let registry = ExternalPackageRegistry::new();

    converge_constraint_summaries(&mut hir, &mut report, &mut transaction, &registry)
        .expect("phase B should converge a synthetic module");

    let caller = &report.analysis.public_call_summaries[&FunctionId(0)];
    assert!(
        caller.uses_fast_semantics,
        "a call in a liveness-dead handler is still selected fast evidence"
    );
    assert!(
        !caller.may_trap,
        "the dead handler must not contribute a trap"
    );
    assert!(
        !caller.may_suspend,
        "a call that never runs cannot suspend its caller"
    );
    assert!(!caller.may_fail);

    let leaf = &hir.imported_call_summaries[&provider];
    assert!(
        leaf.uses_fast_semantics && leaf.may_trap,
        "the provider leaf keeps its published bits"
    );
    assert!(!leaf.may_fail, "phase B must never rewrite a provider leaf");
}

#[test]
fn plain_unknown_external_call_is_fast_and_trapping_but_not_failing() {
    let mut module = HirModule::new();
    module.regions = vec![HirRegion::lexical(RegionId(0), None)];
    module.blocks = vec![HirBlock {
        id: BlockId(0),
        region: RegionId(0),
        locals: vec![],
        statements: vec![HirStatement {
            id: HirNodeId(0),
            kind: HirStatementKind::Call {
                // A synthetic ID has no registry entry: it is the unknown-external case now
                // that Core IO and Core Math publish trusted contracts.
                target: CallTarget::External(ExternalFunctionId::Synthetic(9_999)),
                args: HirValueRange::empty(),
                results: vec![],
            },
            span: None,
        }],
        terminator: HirTerminator::Return(HirValueRange::empty()),
    }];
    module.functions = vec![HirFunction {
        id: FunctionId(0),
        entry: BlockId(0),
        params: vec![],
        return_contract: HirFunctionReturnContract::Returns(CallableReturnShape::from_slots(
            [],
            None,
        )),
    }];
    module.start_function = Some(FunctionId(0));

    let mut report = BorrowCheckReport::default();
    report
        .analysis
        .public_call_summaries
        .insert(FunctionId(0), summary_with_bits(false, false, false));
    let records = Vec::new();
    let by_identity = FxHashMap::default();
    let mut transaction =
        GeneratedFunctionTransaction::new(KnownGeneratedFunctions::new(&records, &by_identity));
    converge_constraint_summaries(
        &mut module,
        &mut report,
        &mut transaction,
        &ExternalPackageRegistry::new(),
    )
    .expect("phase B should classify an unknown external");

    let summary = &report.analysis.public_call_summaries[&FunctionId(0)];
    assert!(
        summary.uses_fast_semantics,
        "an unregistered external is unknown for fast semantics"
    );
    assert!(
        summary.may_trap,
        "an unregistered external is unknown for trap freedom"
    );
    assert!(
        !summary.may_fail,
        "a plain external call has no error channel to propagate"
    );
}
