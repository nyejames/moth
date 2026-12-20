//! Validation-only generated calls keep concrete semantics without constructing a sidecar.

use super::*;
use crate::builder_surface::external_import_providers::resolution_table::ExternalImportResolutionTable;
use crate::compiler_frontend::module_compilation::FrontendOptions;
use crate::compiler_frontend::module_compilation::generated::test_fixtures::{
    PublishedBoundary, generated_identity,
};
use crate::compiler_frontend::public_interface::SourceProviderDependencySet;
use crate::compiler_frontend::source::SourceDatabase;
use crate::compiler_frontend::tests::parse_support::parse_single_file_ast_build_result;

#[test]
fn inactive_generic_demand_detaches_nested_trait_dispatch_without_executable_work() {
    // This is the inactive trait-selected catch, with one generated forwarding call between
    // the catch and the resolved private method.
    let (mut build, paths, strings) = parse_single_file_ast_build_result(
        "selected #= false

NUMERIC must:
    calculate {This, operand I32 -> I32}
;

Scale = |factor I32|

calculate {this Scale, operand I32  -> I32:
    return operand
}

Scale must NUMERIC

process type T is NUMERIC {value T, operand I32  -> I32:
    return value.calculate(operand)
}

forward type T is NUMERIC {value T, operand I32  -> I32:
    return process(value, operand)
}

recover {value I32  -> I32:
    if selected {
        return forward(Scale(2), value) catch then -7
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
    let forward = canonicalize_failure_requests(rows, capture.context()).unwrap();
    assert_eq!(forward.declaration().defining_name(), "forward");
    let requester = capture
        .finish_preparation(&build.ast.const_values, &resources.borrow(), &paths)
        .expect("the base requester should detach its declaration and evidence");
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
            display_name: "forward".to_owned(),
            call_span: rows[0].call_span,
            #[cfg(feature = "timers")]
            timing_context: None,
        },
        &requester,
        &mut compiler,
    )
    .expect("the source request should resolve without generating a sidecar");
    let [
        (
            &process_path,
            GeneratedFailureCallee::Generated {
                identity: process,
                sites,
            },
        ),
    ] = forward_facts.callees.iter().collect::<Vec<_>>()[..]
    else {
        panic!("forward should need the exact generated process call");
    };
    let [Some(process_site)] = sites.as_slice() else {
        panic!("the generated edge retains its real call site");
    };
    assert_eq!(process.declaration().defining_name(), "process");
    assert_eq!(process.type_arguments(), forward.type_arguments());
    assert_eq!(process.evidence(), forward.evidence());
    let process_facts = materialise_generated_failure_validation(
        &context,
        &MaterialisingRequest {
            identity: process.clone(),
            display_name: "process".to_owned(),
            call_span: Some(*process_site),
            #[cfg(feature = "timers")]
            timing_context: None,
        },
        forward_facts.requester.as_ref().unwrap(),
        &mut compiler,
    )
    .expect("the nested pure request should reinstate the same concrete conformance");
    let [
        (
            &method_path,
            GeneratedFailureCallee::Bound {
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
    assert!(transaction.request_id(process).is_none());
    let (delta, warnings) = transaction.finish();
    assert!(delta.records().is_empty());
    assert!(warnings.is_empty());
}
