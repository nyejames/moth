use super::*;
use crate::build_system::create_project_modules::{
    ProjectFrontendCompilation, compile_project_frontend,
};
use crate::builder_surface::BuilderSurface;
use crate::compiler_frontend::analysis::borrow_checker::BorrowCheckReport;
use crate::compiler_frontend::compiler_errors::CompilationOutcome;
use crate::compiler_frontend::compiler_messages::DiagnosticSeverity;
use crate::compiler_frontend::compiler_messages::diagnostics::boundary_accumulator::BoundaryAccumulator;
use crate::compiler_frontend::compiler_messages::render::DiagnosticRenderContext;
use crate::compiler_frontend::datatypes::CallableReturnShape;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::datatypes::numeric_operators::{NumericOperator, NumericSemantics};
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::execution_constraints::{
    ConstraintOrigin, ConstraintSite, ExecutionConstraint, SelectedMethod, SelectedMethodConstraint,
};
use crate::compiler_frontend::external_packages::ExternalFunctionId;
use crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget;
use crate::compiler_frontend::hir::blocks::{HirBlock, HirLocal};
use crate::compiler_frontend::hir::constraint_verification::{
    ConstraintModuleSite, ConstraintUniverse,
};
use crate::compiler_frontend::hir::expression_store::{HirExpressionStore, HirValueRange};
use crate::compiler_frontend::hir::expressions::{HirExpression, HirExpressionKind, ValueKind};
use crate::compiler_frontend::hir::functions::{HirFunction, HirFunctionReturnContract};
use crate::compiler_frontend::hir::ids::{BlockId, HirNodeId, LocalId, RegionId};
use crate::compiler_frontend::hir::numeric::{HirNumericOp, HirNumericOperands};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::hir::reachability::collect_module_function_link_facts;
use crate::compiler_frontend::hir::regions::HirRegion;
use crate::compiler_frontend::hir::statements::{HirStatement, HirStatementKind, HirWriteTarget};
use crate::compiler_frontend::hir::terminators::{HirFallibleOperation, HirTerminator};
use crate::compiler_frontend::module_compilation::generated::convergence::{
    MethodConstraintSelections, PendingFailureLanes, infer_builtin_failure_summaries,
};
use crate::compiler_frontend::module_compilation::generated::known::KnownGeneratedFunctions;
use crate::compiler_frontend::module_compilation::generated::requests::{
    GeneratedRequestProjectionFailure, bind_selected_method_consumers,
};
use crate::compiler_frontend::module_compilation::generated::transaction::{
    GeneratedFunctionTransaction, GeneratedSpecializationWork,
};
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
use crate::compiler_frontend::source::{
    ExtendedSpanBuilder, FrozenIdentityHandle, LocalSpan, SourceId, SourceSpan,
};
use crate::compiler_frontend::style_directives::StyleDirectiveRegistry;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tests::external_package_support::default_external_package_registry;
use crate::compiler_frontend::tests::hir_fixture_support::lower_hir;
use crate::compiler_frontend::tests::parse_support::{
    parse_single_file_ast, parse_single_file_ast_build_result,
};
use crate::projects::settings::Config;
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
fn selected_method_without_an_invocation_reports_its_settled_trap() {
    let source = "\
Counter = (size I32)

read {this Counter -> I32:
    assert(this.size > 0)
    return this.size
}
";
    let (ast, mut paths, mut strings) = parse_single_file_ast(source);
    let registry = default_external_package_registry(&mut strings);
    let mut hir = lower_hir(ast, &mut strings, &mut paths, &registry).hir_module;
    let method = hir
        .functions
        .iter()
        .filter_map(|function| hir.side_table.function_name_path(function.id))
        .find(|path| {
            paths
                .component(*path)
                .is_some_and(|name| strings.resolve(name) == "read")
        })
        .expect("receiver method has a lowered body");
    let mut report = BorrowCheckReport::default();
    for function in &hir.functions {
        report
            .analysis
            .public_call_summaries
            .insert(function.id, summary_with_bits(false, false, false));
    }
    let records = Vec::new();
    let by_identity = FxHashMap::default();
    let mut transaction =
        GeneratedFunctionTransaction::new(KnownGeneratedFunctions::new(&records, &by_identity));
    converge_constraint_summaries(&mut hir, &mut report, &mut transaction, &registry)
        .expect("the uncalled method still has exact invocation hazards");

    let owner = FrozenIdentityHandle::for_domain(StablePackageIdentity::project_local("donor"));
    let mut extended = ExtendedSpanBuilder::new();
    let demand_span = SourceSpan::new(
        SourceId::from_index(0),
        LocalSpan::exact(0, 7, &mut extended).unwrap(),
    );
    let guarantee_span = SourceSpan::new(
        SourceId::from_index(0),
        LocalSpan::exact(15, 8, &mut extended).unwrap(),
    );
    let checks = [SelectedMethodConstraint {
        method: SelectedMethod::Source(SourceFunctionTarget::Local(method)),
        consumer: None,
        constraint: Some(ExecutionConstraint::NotFail),
        site: ConstraintSite {
            span: demand_span,
            origin: ConstraintOrigin::Conformance {
                trait_span: Some(guarantee_span),
            },
        },
        trait_source_owner: Some(owner.clone()),
        imported_method_site: None,
    }];
    let universe = ConstraintUniverse::build(&hir, &report, &transaction, &registry, true)
        .expect("the converged module has a complete verification snapshot")
        .expect("the method selection requires a snapshot");
    let failure = universe
        .verify(
            |site| match site {
                ConstraintModuleSite::Base => &checks,
                ConstraintModuleSite::Sidecar(_) => &[],
            },
            &transaction,
            &crate::compiler_frontend::source::SourceDatabase::empty(),
            &mut strings,
            &paths,
        )
        .expect("the selected method cannot prove NOT_FAIL");
    let [diagnostic] = failure.diagnostics.as_slice() else {
        panic!("expected only the selected guarantee violation");
    };
    assert_eq!(diagnostic.code(), "MOTH-RULE-0091");
    assert_eq!(diagnostic.primary_span(), Some(demand_span));
    assert!(diagnostic.has_label_at_with_owner(Some(guarantee_span), Some(&owner)));
    let witness = diagnostic
        .label_span(0)
        .and_then(|span| span.local().inline_range())
        .expect("the trap witness retains its authored operation");
    assert!(source[witness.start() as usize..].starts_with("assert("));
}

fn compile_handler_proof_fixture(source: &str) -> CompilationOutcome<ProjectFrontendCompilation> {
    let directory = tempfile::tempdir().expect("handler fixture directory");
    let source_path = directory.path().join("@entry.moth");
    std::fs::write(&source_path, source).expect("handler fixture source");
    compile_project_frontend(
        &mut Config::new(source_path),
        None,
        &StyleDirectiveRegistry::built_ins(),
        &mut BuilderSurface::with_mandatory_core(),
        &mut BoundaryAccumulator::with_root_string_table(StringTable::new()),
    )
    .expect("handler proof fixture should compile or diagnose")
}

#[test]
fn erased_nominal_constructors_and_dead_annotations_do_not_require_proofs() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let source = r#"
READS = { read {must NOT_FAIL, This -> I32}, }
Item = {}
Subject = READS
T = {}
Box of Item = (item Item, number I32)
Inspection of Subject = (subject Subject)
BadBox as Box of String
read {this Box of Item -> I32:
    assert(this.number > 0)
    return this.number
}
keep {value T -> Bool:
    return true
}
test_predicate {predicate {-> Bool} -> Bool:
    return predicate()
}
always_false #{-> Bool:
    return false
}
check {boxed BadBox -> Bool:
    skipped = always_false() and test_predicate({:
        inspection Inspection of BadBox = Inspection(boxed)
        return keep(inspection)
    })
    return skipped
    later Inspection of BadBox = Inspection(boxed)
}
answer = check(Box("bad", 0))
"#;
    match compile_handler_proof_fixture(source) {
        CompilationOutcome::Success { value, .. } => assert!(
            value.project.generated.sidecars().next().is_none(),
            "erased calls must not be published"
        ),
        CompilationOutcome::Diagnosed(reports) => {
            panic!("inactive nominal demanded a proof: {reports:?}")
        }
    }
    let live = source.replace("return false", "return true");
    let CompilationOutcome::Diagnosed(reports) = compile_handler_proof_fixture(&live) else {
        panic!("live constructor should demand read")
    };
    let (_, diagnostic) = reports
        .iter_severity(DiagnosticSeverity::Error)
        .next()
        .unwrap();
    assert_eq!(
        diagnostic.reason_key(),
        Some("invalid_source_constraint.trap_assertion"),
        "{reports:?}"
    );
}

#[test]
fn variant_and_assertion_constructor_proofs_follow_selected_expressions() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    const MESSAGE: &str = r"render_message({:
        inspection Inspection of BadBox = Inspection(boxed)
        return inspection.subject.item
    })";
    for (body, live) in [
        (
            "variant Maybe of BadBox = Maybe::Some(boxed)".to_owned(),
            true,
        ),
        (format!("assert(false, {MESSAGE})"), true),
        (format!("assert(flag, {MESSAGE})"), true),
        (format!("assert(true, {MESSAGE})"), false),
        (
            "live Inspection of BadBox = Inspection(boxed)".to_owned(),
            true,
        ),
    ] {
        let source = format!(
            r#"
READS = {{ read {{must NOT_FAIL, This -> I32}}, }}
Item = {{}}
Subject = READS
Box of Item = (item Item, number I32)
Inspection of Subject = (subject Subject)
Maybe of Subject = (:
    Some = (subject Subject),
    Missing,
)
BadBox as Box of String
read {{this Box of Item -> I32:
    assert(this.number > 0)
    return this.number
}}
render_message {{render {{must NOT_FAIL, -> String}} -> String:
    return render()
}}
check {{boxed BadBox, flag Bool -> Bool:
    {body}
    return flag
}}
answer = check(Box("bad", 0), false)
"#
        );
        match compile_handler_proof_fixture(&source) {
            CompilationOutcome::Success { value, .. } => {
                assert!(!live, "{body} must demand the unused read guarantee");
                assert!(value.project.generated.sidecars().next().is_none());
            }
            CompilationOutcome::Diagnosed(reports) => {
                assert!(live, "{body}: {reports:?}");
                assert_eq!(reports.counts().errors, 1, "{body}: {reports:?}");
                let (report, diagnostic) = reports
                    .iter_severity(DiagnosticSeverity::Error)
                    .next()
                    .unwrap();
                assert_eq!(
                    diagnostic.reason_key(),
                    Some("invalid_source_constraint.trap_assertion"),
                    "{body}: {reports:?}"
                );
                let expected_site = if body.starts_with("assert") {
                    "inspection Inspection of BadBox = Inspection(boxed)"
                } else {
                    &body
                };
                assert_eq!(
                    DiagnosticRenderContext::for_report(report)
                        .site_position(diagnostic.primary_site())
                        .map(|position| position.line.trim()),
                    Some(expected_site)
                );
            }
        }
    }
}

#[test]
fn nominal_proofs_follow_live_applications_in_late_handlers() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    const DIRECT: &str = r#"
        inspection Inspection of BadBox = Inspection(boxed)
        then inspection.subject.number is 1
"#;
    const CALLBACK: &str = r#"
        matched = read_match({:
            captured Inspection of BadBox = Inspection(boxed)
            return captured.subject.number is 1
        })
        then matched
"#;
    const SIGNATURE: &str = r#"
accept {value Inspection of BadBox -> I32:
    return value.subject.number
}
"#;
    for (operation, fallback, signature, expected_site) in [
        ("", DIRECT, "", None),
        ("", CALLBACK, "", None),
        (
            "if factor * 2 is 0 { return value }",
            DIRECT,
            "",
            Some("inspection Inspection of BadBox = Inspection(boxed)"),
        ),
        (
            "if factor * 2 is 0 { return value }",
            CALLBACK,
            "",
            Some("captured Inspection of BadBox = Inspection(boxed)"),
        ),
        (
            "",
            DIRECT,
            SIGNATURE,
            Some("accept {value Inspection of BadBox -> I32:"),
        ),
    ] {
        let source = format!(
            r#"
READS = {{
    read {{must NOT_FAIL, This -> I32}},
}}
Item = {{}}
Subject = READS
Value = {{}}
Marker = {{}}
Box of Item = (label Item, number I32)
BadBox as Box of String
Inspection of Subject = (subject Subject)

read {{
    this Box of Item -> I32
:
    assert(this.number > 0)
    return this.number
}}

calm {{
    value Value, factor I32 -> Value
:
    {operation}
    return value
}}

closed {{
    value Value -> Value
:
    return value
}}

read_match {{
    predicate {{-> Bool}} -> Bool
:
    return predicate()
}}

compare {{
    marker Marker, boxed BadBox, left I32, right I32 -> Bool
:
    ignored = closed(left) < closed(right) catch {{
        dead Inspection of BadBox = Inspection(boxed)
        then dead.subject.number is 1
    }}
    return calm(left, left) < calm(right, right) catch {{
{fallback}
    }}
}}

{signature}
boxed_value BadBox = Box("label", 1)
ordered = compare(true, boxed_value, 1, 2)
"#
        );
        match (expected_site, compile_handler_proof_fixture(&source)) {
            (None, CompilationOutcome::Success { value, .. }) => {
                assert!(
                    !value.project.generated.sidecars().any(|sidecar| {
                        sidecar.identity.declaration().defining_name() == "read"
                    })
                );
            }
            (Some(expected_site), CompilationOutcome::Diagnosed(reports)) => {
                assert_eq!(reports.counts().errors, 1, "{reports:?}");
                let (report, diagnostic) = reports
                    .iter_severity(DiagnosticSeverity::Error)
                    .next()
                    .expect("expected a method proof violation");
                assert_eq!(
                    diagnostic.reason_key(),
                    Some("invalid_source_constraint.trap_assertion"),
                    "{reports:?}"
                );
                let context = DiagnosticRenderContext::for_report(report);
                assert_eq!(
                    context
                        .site_position(diagnostic.primary_site())
                        .map(|site| site.line.trim()),
                    Some(expected_site),
                    "the other occurrence of the same pair is in a closed handler"
                );
            }
            (Some(site), CompilationOutcome::Success { .. }) => {
                panic!("the live application at {site} must prove the unused method")
            }
            (None, CompilationOutcome::Diagnosed(reports)) => {
                panic!("a closed handler cannot require a method proof: {reports:?}")
            }
        }
    }
}

#[test]
fn selected_method_projection_charges_only_live_late_handler_proofs() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    for (body, live) in [("return value", false), ("return value * 2", true)] {
        let source = format!(
            r#"
First = {{}}
Second = {{}}
Item = {{}}
Pair of First, Second = (first First, second Second)
LayerOne as Pair of Bool, Bool
LayerTwo as Pair of LayerOne, LayerOne
LayerThree as Pair of LayerTwo, LayerTwo

READS = {{
    read {{must NOT_FAIL, This -> I32}},
}}
Subject = READS
Box of Item = (item Item, number I32)
LargeBox as Box of LayerThree
Inspection of Subject = (subject Subject)

read {{
    this Box of Item -> I32
:
    return this.number
}}

Marker = {{}}
settle {{
    marker Marker, value I32 -> I32
:
    {body}
}}

inspect {{
    boxed LargeBox, left I32, right I32 -> Bool
:
    return settle(true, left) < settle(false, right) catch {{
        inspection Inspection of LargeBox = Inspection(boxed)
        then inspection.subject.number is 1
    }}
}}
"#
        );
        let (mut build, mut paths, mut strings) = parse_single_file_ast_build_result(&source)
            .expect("the source and its late handler should type-check");
        let mut capture = build.materialisation_context.take().expect("method owner");
        capture
            .install_concrete_executable_contracts(
                &build.ast.const_values,
                provider_origin().module_origin(),
                &FxHashMap::default(),
                &FxHashMap::default(),
                &build.module_resources.as_ref().unwrap().borrow(),
                &paths,
            )
            .expect("the selected method needs a stable declaration");
        let owner = capture.context();
        let requests = crate::compiler_frontend::module_compilation::generated::requests::install_generated_request_contracts(
            &build.deferred_generic_requests, owner, owner.generic_function_templates(),
            &owner.external_package_registry, &paths, &mut build.ast, &mut Default::default(),
        ).expect("the private generated call must install before lowering");
        assert!(!requests.is_empty());
        let requester = capture
            .finish_preparation(
                &build.ast.const_values,
                &build.module_resources.unwrap().borrow(),
                &paths,
            )
            .expect("the method requester must survive AST release");
        let mut checks = MethodConstraintSelections::Pending(
            bind_selected_method_consumers(build.selected_method_constraints, &build.ast)
                .expect("the AST must supply the selected proof consumer"),
        );
        let MethodConstraintSelections::Pending(pending) = &checks else {
            unreachable!("the proof is initially pending");
        };
        let [check] = pending.as_slice() else {
            panic!(
                "expected one selected proof from the handler: {}",
                pending.len()
            );
        };
        let demand_span = check.site.span;
        let mut hir = lower_hir(
            build.ast,
            &mut strings,
            &mut paths,
            &requester.external_package_registry,
        )
        .hir_module;
        assert!(
            !hir.catch_protected_calls.is_empty(),
            "the private calls must leave handler reachability to convergence"
        );
        // Supply the settled failure bit for the only generated callee. Its
        // actual body is checked end to end by the adjacent handler fixture.
        assert_eq!(hir.generated_call_summaries.len(), 1);
        for summary in hir.generated_call_summaries.values_mut() {
            summary.escapes_builtin_failure = live;
        }
        let links = collect_module_function_link_facts(&hir).expect("valid handler link facts");
        let mut report = BorrowCheckReport::default();
        for function in &hir.functions {
            report
                .analysis
                .public_call_summaries
                .insert(function.id, summary_with_bits(false, false, false));
        }
        infer_builtin_failure_summaries(&hir, &mut report);

        // Three shared Pair layers expand to fifteen nodes, excluding the callable itself.
        let mut work = GeneratedSpecializationWork::new(15);
        let lanes = PendingFailureLanes {
            links: &links,
            hir: &hir,
            report: &report,
        };
        checks.retain_active(lanes);
        let result = checks.project(Some(&requester), &mut work);
        if live {
            assert!(
                matches!(result, Err(GeneratedRequestProjectionFailure::Capacity(Some(span))) if span == demand_span),
                "the live proof must report capacity at its nominal demand"
            );
        } else {
            result.expect("a closed handler cannot spend specialisation work");
            assert!(checks.resolved().is_empty());
        }
    }
}

#[test]
fn fallible_builtin_proofs_follow_live_late_handler_consumers() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    const REPEATED_CALL: &str = "then inspect(items) is true";
    for fallback in [
        REPEATED_CALL,
        "checked Inspection of [I32], I32 = Inspection(items, 3)\n        then checked.subject.length() > 0",
        "checked Inspection of [I32], I32 = Inspection(items, 1 + 2)\n        then checked.copies is 3",
    ] {
        for (operation, live) in [("", false), ("if factor * 2 is 0 { return value }", true)] {
            let source = format!(
                r#"
READS = {{ get {{must NOT_FAIL, This, index I32 -> I32, Error!}}, }}
Subject = READS
Count = {{}}
Value = {{}}
Marker = {{}}
Inspection of Subject, Count = (subject Subject, copies Count)

always_false #{{-> Bool:
    return false
}}

inspect {{items Subject -> Bool:
    return true
}}

calm {{value Value, factor I32 -> Value:
    {operation}
    return value
}}

closed {{value Value -> Value:
    return value
}}

compare {{marker Marker, items [I32], left I32, right I32 -> Bool:
    ignored = closed(left) < closed(right) catch {{
        then inspect(items)
    }}
    return calm(left, left) < calm(right, right) catch {{
        skipped = always_false() and inspect(items)
        {fallback}
    }}
}}

ordered = compare(true, [1, 2], 1, 2)
"#
            );
            match (live, compile_handler_proof_fixture(&source)) {
                (false, CompilationOutcome::Success { .. }) => {}
                (true, CompilationOutcome::Diagnosed(reports)) => {
                    assert_eq!(reports.counts().errors, 1, "{reports:?}");
                    let (report, diagnostic) = reports
                        .iter_severity(DiagnosticSeverity::Error)
                        .next()
                        .expect("expected a builtin proof violation");
                    assert_eq!(
                        diagnostic.reason_key(),
                        Some("invalid_source_constraint.escaping_error"),
                        "{reports:?}"
                    );
                    let site = DiagnosticRenderContext::for_report(report)
                        .site_position(diagnostic.primary_site())
                        .expect("the proof violation retains its live consumer site");
                    assert_eq!(Some(site.line.trim()), fallback.lines().next());
                    if fallback == REPEATED_CALL {
                        assert_eq!(
                            Some(site.byte_range.start as usize),
                            source.rfind("inspect(items)"),
                            "the first call to this instance is in a closed handler"
                        );
                    }
                }
                (true, CompilationOutcome::Success { .. }) => {
                    panic!("the live consumer must reject the fallible builtin: {fallback}")
                }
                (false, CompilationOutcome::Diagnosed(reports)) => {
                    panic!("a closed handler cannot require a builtin proof: {reports:?}")
                }
            }
        }
    }
}

#[test]
fn byte_encoding_preserves_collection_evidence_through_recovery() {
    let _guard = crate::compiler_frontend::instrumentation::lock_counter_test();
    let source = r#"
decode {must NOT_SUSPEND, data [Byte] -> U16:
    return data.get_le(0) catch then 0
}
answer = decode([1, 2])
"#;
    if let CompilationOutcome::Diagnosed(reports) = compile_handler_proof_fixture(source) {
        panic!("an immediate collection read does not suspend: {reports:?}");
    }
    // Recovery handles the typed error. Like ordinary get, the erased collection
    // registration still supplies no proof about traps or fast arithmetic.
    for (constraint, reason) in [
        (
            "NOT_FAIL",
            "invalid_source_constraint.unknown_trap_evidence",
        ),
        (
            "NOT_USE_FAST_MATH",
            "invalid_source_constraint.unknown_fast_evidence",
        ),
    ] {
        let constrained = source.replace("NOT_SUSPEND", constraint);
        let CompilationOutcome::Diagnosed(reports) = compile_handler_proof_fixture(&constrained)
        else {
            panic!("the collection contract cannot establish {constraint}");
        };
        assert_eq!(reports.counts().errors, 1, "{reports:?}");
        let (_, diagnostic) = reports
            .iter_severity(DiagnosticSeverity::Error)
            .next()
            .unwrap();
        assert_eq!(diagnostic.reason_key(), Some(reason), "{reports:?}");
    }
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
