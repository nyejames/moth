//! Validation-only generated calls keep concrete semantics without constructing a sidecar.

use super::*;
use crate::builder_surface::external_import_providers::resolution_table::ExternalImportResolutionTable;
use crate::compiler_frontend::ast::generic_functions::GenericFunctionInstantiationRequest;
use crate::compiler_frontend::canonical_type_identity::{
    CanonicalBuiltinType, CanonicalTypeIdentity,
};
use crate::compiler_frontend::compiler_errors::CompilationOutcome;
use crate::compiler_frontend::compiler_messages::CapacityResource;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::CompilerCapacityExceededView;
use crate::compiler_frontend::compiler_messages::diagnostics::foreign::SiteRef;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::finish_prepared_batch;
use crate::compiler_frontend::headers::binding_environment::SourceFunctionTarget;
use crate::compiler_frontend::module_compilation::FrontendOptions;
use crate::compiler_frontend::module_compilation::generated::requests::{
    GeneratedRequestProjectionFailure, canonicalize_failure_requests,
};
use crate::compiler_frontend::module_compilation::generated::test_fixtures::{
    PublishedBoundary, generated_identity,
};
use crate::compiler_frontend::module_compilation::generated::transaction::GeneratedSpecializationWork;
use crate::compiler_frontend::public_interface::SourceProviderDependencySet;
use crate::compiler_frontend::source::SourceDatabase;
use crate::compiler_frontend::tests::parse_support::parse_single_file_ast_build_result;

#[test]
fn generated_specialization_projection_bounds_repeated_dag_edges_at_the_call() {
    let source = "HAS_FLAG = {
    flag Bool,
}
First = {}
Second = {}
Item = HAS_FLAG
Pair of First, Second = (
    flag Bool,
:
    Both = (first First, second Second),
    Empty,
)
LayerOne as Pair of Bool, Bool
LayerTwo as Pair of LayerOne, LayerOne
LayerThree as Pair of LayerTwo, LayerTwo

ignore {
    value Item
:
}

empty LayerThree = Pair::Empty(true)
ignore(empty)
smaller LayerTwo = Pair::Empty(true)
ignore(smaller)
";
    let (mut build, paths, strings) = parse_single_file_ast_build_result(source)
        .expect("the three shared layers and their call should type-check");
    let mut capture = build.materialisation_context.take().unwrap();
    let origin = generated_identity("fixture")
        .declaration()
        .module_origin()
        .clone();
    capture
        .install_concrete_executable_contracts(
            &build.ast.const_values,
            &origin,
            &FxHashMap::default(),
            &FxHashMap::default(),
            &build.module_resources.as_ref().unwrap().borrow(),
            &paths,
        )
        .expect("the pair and callable should have stable private identities");
    let capture = capture.context();
    let requests = &build.deferred_generic_requests;
    let [first, second] = requests.as_slice() else {
        panic!("the two calls use distinct Pair arguments");
    };
    let mut install = |request: &GenericFunctionInstantiationRequest,
                       work: &mut GeneratedSpecializationWork| {
        install_generated_request_contracts(
            [request],
            capture,
            capture.generic_function_templates(),
            &capture.external_package_registry,
            &paths,
            &mut build.ast,
            work,
        )
    };
    // Seven Pair occurrences and eight leaves expand from only four local type IDs.
    // The key owns that tree twice: as an argument and as the selected evidence target.
    let Err(failure) = install(first, &mut GeneratedSpecializationWork::new(30)) else {
        panic!("the argument, evidence and callable need 31 units before installation");
    };
    let mut work = GeneratedSpecializationWork::new(31);
    let installed = install(first, &mut work).expect("the exact expanded size should fit");
    let [request] = installed.as_slice() else {
        panic!("one generated contract should be installed");
    };
    assert_eq!(request.identity.type_argument_sizes(), &[15]);
    assert!(
        install(first, &mut work)
            .expect("a duplicate needs no budget")
            .is_empty(),
        "a repeated occurrence must reuse the first contract"
    );
    assert!(
        matches!(
            install(second, &mut work),
            Err(GeneratedRequestProjectionFailure::Capacity(span)) if span == second.call_span
        ),
        "a distinct smaller key still needs the already consumed work"
    );

    let source_files = Arc::new(SourceDatabase::empty());
    let mut compiler = CompilerFrontend::new(
        FrontendOptions::default(),
        strings,
        paths,
        &capture.style_directives,
        &capture.external_package_registry,
        None,
        &source_files,
    );
    let PreparedFailure::Diagnosed(batch) =
        failure.prepare(&capture.frozen_identity_handle, &mut compiler)
    else {
        panic!("specialisation capacity is a source diagnostic, not infrastructure");
    };
    let CompilationOutcome::Diagnosed(reports) =
        finish_prepared_batch(batch, Default::default()).unwrap()
    else {
        panic!("a capacity failure must freeze as a diagnosed result");
    };
    let (_, diagnostic) = reports.iter().next().expect("one capacity diagnostic");
    assert_eq!(reports.counts().errors, 1);
    assert_eq!(diagnostic.descriptor().code, "MOTH-SYNTAX-0037");
    assert!(matches!(
        diagnostic
            .family_view::<CompilerCapacityExceededView>()
            .unwrap()
            .resource,
        CapacityResource::GeneratedSpecialization
    ));
    let (SiteRef::Local(span) | SiteRef::Foreign { span, .. }) = diagnostic.primary_site() else {
        panic!("the capacity diagnostic must retain the authored call");
    };
    let range = span
        .local()
        .inline_range()
        .expect("the short call site is inline");
    let start = range.start() as usize;
    assert_eq!(start, source.find("\nignore(empty)").unwrap() + 1);
    assert!(source[start..range.end() as usize].starts_with("ignore"));
}

#[test]
fn inactive_generic_demand_detaches_nested_trait_dispatch_without_executable_work() {
    // This is the inactive trait-selected catch, with one generated forwarding call between
    // the catch and the resolved private method.
    let (mut build, paths, strings) = parse_single_file_ast_build_result(
        "selected #= false

CALCULATES = {
    calculate {This, operand I32 -> I32}
}

Scale = (factor I32)

calculate {this Scale, operand I32 -> I32:
    return operand
}

Payload = {}
Subject = CALCULATES

process {value CALCULATES, marker Payload, operand I32 -> I32:
    return value.calculate(operand)
}

forward {value Subject, marker Payload, operand I32 -> I32:
    return process(value, marker, operand)
}

recover {value I32 -> I32:
    if selected {
        return forward(Scale(2), true, value) catch then -7
    }
    return value
}

result = recover(3)
",
    )
    .expect("authored catch and concrete arguments should type-check");
    assert!(build.deferred_generic_requests.is_empty());
    assert!(build.assertion_validation_generic_requests.is_empty());

    let mut capture = build.materialisation_context.take().unwrap();
    let module_origin = generated_identity("fixture")
        .declaration()
        .module_origin()
        .clone();
    let resources = build.module_resources.as_ref().unwrap();
    let private_seeds = capture
        .install_concrete_executable_contracts(
            &build.ast.const_values,
            &module_origin,
            &FxHashMap::default(),
            &FxHashMap::default(),
            &resources.borrow(),
            &paths,
        )
        .expect("source nominal and private method identities should install");
    let (_, calculate) = private_seeds
        .iter()
        .find(|(_, identity)| identity.defining_name() == "calculate")
        .expect("the base module should own the selected private conformance method");
    let validation = build.authored_failure_validation.take().unwrap();
    let [rows] = validation
        .callees
        .values()
        .filter_map(|callee| match callee {
            AuthoredFailureCallee::Generated(rows) => Some(rows),
            _ => None,
        })
        .collect::<Vec<_>>()[..]
    else {
        panic!("the sole validation-only concrete request is the protected forward call");
    };
    let requester = capture
        .finish_preparation(&build.ast.const_values, &resources.borrow(), &paths)
        .expect("the base requester should detach its declaration and evidence");
    assert!(matches!(
        canonicalize_failure_requests(
            rows,
            &requester,
            &mut GeneratedSpecializationWork::new(3),
        ),
        Err(GeneratedRequestProjectionFailure::Capacity(span)) if span == rows[0].call_span
    ));
    let mut work = GeneratedSpecializationWork::default();
    let forward = canonicalize_failure_requests(rows, &requester, &mut work).unwrap();
    assert_eq!(forward.declaration().defining_name(), "forward");
    let [scale, marker] = forward.type_arguments() else {
        panic!("both independent generic slots must survive detachment");
    };
    assert_eq!(
        marker,
        &CanonicalTypeIdentity::Builtin(CanonicalBuiltinType::Bool)
    );
    let [evidence] = forward.evidence() else {
        panic!("only the trait-limited slot contributes static evidence");
    };
    assert_eq!(evidence.target_type_identity(), scale);
    let source_files = Arc::new(SourceDatabase::empty());
    let external_dependency_resolution_table = ExternalImportResolutionTable::new();
    let source_provider_dependencies = SourceProviderDependencySet::default();
    let provider_materialisations = Default::default();
    let context = ModuleCompilationContext {
        options: FrontendOptions::default(),
        project_path_resolver: None,
        source_files: &source_files,
        global_string_table: None,
        global_path_table: None,
        style_directives: &requester.style_directives,
        external_packages: Arc::clone(&requester.external_package_registry),
        build_config_values: Arc::default(),
        external_dependency_resolution_table: &external_dependency_resolution_table,
        external_import_source_owner: Default::default(),
        source_provider_dependencies: &source_provider_dependencies,
        provider_materialisations: &provider_materialisations,
        builder_runtime_packages: &[],
        builder_root_slots: None,
    };
    let mut compiler = CompilerFrontend::new(
        context.options.clone(),
        strings,
        paths,
        context.style_directives,
        &context.external_packages,
        None,
        &source_files,
    );
    let base = lower_hir(
        &mut compiler,
        build.ast,
        &mut DiagnosticBag::new(),
        HirFunctionOriginLookup::default(),
        build.module_resources,
        None,
        Default::default(),
    )
    .expect("the selected base is valid before resolving the inactive call");
    let known = PublishedBoundary::empty();
    let transaction = GeneratedFunctionTransaction::new(known.view());
    let forward_facts = materialise_generated_failure_validation(
        &context,
        &MaterialisingRequest {
            identity: forward.clone(),
            call_span: rows[0].call_span,
            #[cfg(feature = "timers")]
            timing_context: None,
        },
        &requester,
        &mut compiler,
    )
    .expect("the source request should resolve without generating a sidecar");
    let [(&process_path, AuthoredFailureCallee::Generated(process_rows))] =
        forward_facts.callees.iter().collect::<Vec<_>>()[..]
    else {
        panic!("forward should need the exact generated process call");
    };
    let [
        GenericFunctionInstantiationRequest {
            call_span: Some(process_site),
            ..
        },
    ] = process_rows.as_slice()
    else {
        panic!("the generated edge retains its real call site");
    };
    let nested_requester = forward_facts.requester.as_ref().unwrap();
    let process = canonicalize_failure_requests(process_rows, nested_requester, &mut work)
        .expect("the nested failure demand should preserve the concrete key");
    assert_eq!(process.declaration().defining_name(), "process");
    assert_eq!(process.type_arguments(), forward.type_arguments());
    assert_eq!(process.evidence(), forward.evidence());
    let process_facts = materialise_generated_failure_validation(
        &context,
        &MaterialisingRequest {
            identity: process.clone(),
            call_span: Some(*process_site),
            #[cfg(feature = "timers")]
            timing_context: None,
        },
        nested_requester,
        &mut compiler,
    )
    .expect("the nested pure request should reinstate the same concrete conformance");
    let [
        (
            &method_path,
            AuthoredFailureCallee::Bound {
                target:
                    SourceFunctionTarget::ModulePrivate {
                        identity: method, ..
                    },
                imported_escape: Some(false),
            },
        ),
    ] = process_facts.callees.iter().collect::<Vec<_>>()[..]
    else {
        panic!("process should resolve the conformance's exact private method");
    };
    assert_eq!(method, calculate);
    assert!(process_facts.requester.is_none());
    assert_ne!(process_facts.instance_path, forward_facts.instance_path);
    assert_eq!(process_facts.source_owner, forward_facts.source_owner);
    for failure in [false, true] {
        let (process_escapes, _, _) = process_facts.equation.evaluate_for_test(&[], |path| {
            assert_eq!(path, method_path);
            failure
        });
        let (forward_escapes, _, _) = forward_facts.equation.evaluate_for_test(&[], |path| {
            assert_eq!(path, process_path);
            process_escapes
        });
        assert_eq!(forward_escapes, failure);
    }

    assert!(base.hir_module.function_ids_by_generated.is_empty());
    assert!(base.hir_module.generated_call_summaries.is_empty());
    let links = collect_module_function_link_facts(&base.hir_module).unwrap();
    let reachability = collect_reachability_from_function_link_facts(
        &links,
        &[base
            .hir_module
            .start_function
            .expect("fixture has an entry")],
    )
    .unwrap();
    assert!(reachability.reachable_generated_functions.is_empty());
    assert!(reachability.reachable_external_calls.is_empty());
    assert!(reachability.reachable_numeric_ops.is_empty());
    assert!(transaction.request_id(&forward).is_none());
    assert!(transaction.request_id(&process).is_none());
    let (delta, warnings) = transaction.finish();
    assert!(delta.records().is_empty());
    assert!(warnings.is_empty());
}
