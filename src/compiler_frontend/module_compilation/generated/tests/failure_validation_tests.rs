//! Exercises query convergence with typed ordinary and concrete generic bodies.

use super::*;
use crate::builder_surface::external_import_providers::resolution_table::ExternalImportResolutionTable;
use crate::compiler_frontend::compiler_messages::diagnostics::test_support::compact_bag_for_test;
use crate::compiler_frontend::hir::functions::HirFunctionOriginLookup;
use crate::compiler_frontend::module_compilation::FrontendOptions;
use crate::compiler_frontend::module_compilation::generated::test_fixtures::{
    PublishedBoundary, module_origin,
};
use crate::compiler_frontend::module_compilation::stages::lower_hir;
use crate::compiler_frontend::public_interface::SourceProviderDependencySet;
use crate::compiler_frontend::source::SourceDatabase;
use crate::compiler_frontend::tests::ast_fixture_support::function_node_by_name;
use crate::compiler_frontend::tests::parse_support::parse_single_file_ast_build_result;
use std::sync::Arc;

const INFALLIBLE_CATCH: &str = "invalid_fallible_handling.catch_on_non_fallible";
const GENERIC_RECURSION: &str = "invalid_generic_instantiation.recursive_function_instantiation";

#[test]
fn inactive_failure_query_reopens_only_the_recursive_owner_and_its_handler_route() {
    let source = "selected #= false

probe {value I32, again Bool  -> I32:
    if selected {
        if again {
            return helper(value) catch then -7
        }
        return ALTERNATE_ORIGIN
    else:
        return SELECTED_ORIGIN
    }
}

helper {value I32  -> I32:
    matches = probe(value, false) is probe(value, false) catch {
        product = value * 3
        then product is 0
    }
    if matches {
        return value
    }
    return 0
}

result = probe(3, true)
";

    for (alternate, selected, reason) in [
        ("value", "value * 2", Some(INFALLIBLE_CATCH)),
        ("value * 2", "value", None),
    ] {
        check_source(
            &source
                .replace("ALTERNATE_ORIGIN", alternate)
                .replace("SELECTED_ORIGIN", selected),
            "probe",
            &[(Obligation::Catch(0), reason)],
            &[],
            None,
        );
    }
}

#[test]
fn inactive_failure_query_closes_through_exact_generated_trait_dispatch() {
    let source = "selected #= false

NUMERIC must:
    calculate {This, operand I32, again Bool -> I32}
;

Scale = |factor I32|

calculate {this Scale, operand I32, again Bool  -> I32:
    if selected {
        if again {
            return process(this, operand, false) catch then -7
        }
        return ALTERNATE_ORIGIN
    else:
        return SELECTED_ORIGIN
    }
}

Scale must NUMERIC

process type T is NUMERIC {value T, operand I32, again Bool  -> I32:
    return value.calculate(operand, again)
}

result = Scale(2).calculate(3, true)
";

    for (alternate, selected, reason) in [
        ("operand", "this.factor * operand", Some(INFALLIBLE_CATCH)),
        ("this.factor * operand", "operand", None),
    ] {
        check_source(
            &source
                .replace("ALTERNATE_ORIGIN", alternate)
                .replace("SELECTED_ORIGIN", selected),
            "calculate",
            &[(Obligation::Catch(0), reason)],
            &["process"],
            None,
        );
    }
}

#[test]
fn inactive_failure_query_preserves_mixed_catch_labels_and_assertion_site() {
    check_source(
        "selected #= false

DomainError :: Missing;

multiply type T {marker T, operand I32  -> I32:
    return operand * 2
}

message type T {marker T, value I32  -> String:
    doubled = value * 2
    return \"unused-message\"
}

as_domain_value {value I32  -> I32, DomainError!:
    return value
}

recover {value I32  -> I32:
    matched ~= 0
    if value {
        case 1: ~matched = 11
        case 1: ~matched = 12
        else: ~matched = 13
    }
    if selected {
        assert(true, message(true, value))
        return as_domain_value(multiply(true, matched)) catch then 0
    }
    return matched
}

result = recover(3)
",
        "recover",
        &[
            (
                Obligation::Catch(0),
                Some("invalid_fallible_handling.custom_error_mixed_with_implicit_failure"),
            ),
            (
                Obligation::Assertion(0),
                Some("invalid_fallible_handling.assertion_message_cannot_escape"),
            ),
        ],
        &["message", "multiply"],
        Some("MOTH-RULE-0022"),
    );
}

#[test]
fn inactive_failure_query_diagnoses_a_generated_request_cycle() {
    check_source(
        "selected #= false

left type T {value T  -> T:
    return right(value)
}

right type T {value T  -> T:
    return left(value)
}

recover {value I32  -> I32:
    if selected {
        return left(value) catch then 0
    }
    return value
}

result = recover(3)
",
        "recover",
        &[(Obligation::Catch(0), Some(GENERIC_RECURSION))],
        &["left", "right"],
        None,
    );
}

fn check_source(
    source: &str,
    name: &str,
    checks: &[(Obligation, Option<&str>)],
    expected_generated: &[&str],
    expected_warning: Option<&str>,
) {
    let (mut build, paths, strings) =
        parse_single_file_ast_build_result(source).expect("authored source should type-check");
    let identity = function_node_by_name(&build.ast, &paths, &strings, name)
        .function_identity()
        .expect("source fixture owns the queried callable");
    let owner = FailureOwner::Ordinary(identity);
    assert!(build.deferred_generic_requests.is_empty());
    assert!(build.assertion_validation_generic_requests.is_empty());

    let mut capture = build.materialisation_context.take().unwrap();
    let origin = module_origin();
    let resources = build.module_resources.as_ref().unwrap();
    let private_origins = capture
        .install_concrete_executable_contracts(
            &build.ast.const_values,
            &origin,
            &FxHashMap::default(),
            &FxHashMap::default(),
            &resources.borrow(),
            &paths,
        )
        .expect("private function and nominal origins should install")
        .into_iter()
        .map(|(path, origin)| PrivateFunctionOriginSeed { path, origin })
        .collect::<Vec<_>>();
    let base = build.authored_failure_validation.take().unwrap();
    let mut validation = ModuleFailureValidation::new(
        origin,
        base,
        capture.context(),
        &FxHashMap::default(),
        &private_origins,
    )
    .unwrap();
    let source_owner = capture.context().frozen_identity_handle.clone();
    let style_directives = capture.context().style_directives.clone();
    let external_packages = Arc::clone(&capture.context().external_package_registry);
    let base_requester = if validation.base_requests.is_empty() {
        None
    } else {
        Some(
            capture
                .finish_preparation(&build.ast.const_values, &resources.borrow(), &paths)
                .unwrap(),
        )
    };
    let source_files = Arc::new(SourceDatabase::empty());
    let dependency_resolution = ExternalImportResolutionTable::new();
    let source_providers = SourceProviderDependencySet::default();
    let provider_materialisations = Default::default();
    let context = ModuleCompilationContext {
        options: FrontendOptions::default(),
        project_path_resolver: None,
        source_files: &source_files,
        global_string_table: None,
        global_path_table: None,
        style_directives: &style_directives,
        external_packages,
        build_config_values: Arc::default(),
        external_dependency_resolution_table: &dependency_resolution,
        external_import_source_owner: Default::default(),
        source_provider_dependencies: &source_providers,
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
    let mut input = FailureValidationInput {
        context: &context,
        compiler: &mut compiler,
        base_requester: base_requester.as_ref(),
    };
    for (index, &(obligation, expected_reason)) in checks.iter().enumerate() {
        let result = if index == 0 {
            validation.first_diagnostic(owner.clone(), &mut input)
        } else {
            validation.check(owner.clone(), obligation, &mut input)
        };
        if expected_reason == Some(GENERIC_RECURSION) {
            let Err(PreparedFailure::Diagnosed(batch)) = result else {
                panic!("a canonical generated-only cycle should diagnose its requester");
            };
            assert_eq!(batch.diagnostic_count(), 1);
            assert!(batch.contains_code("MOTH-RULE-0057"));
            continue;
        }
        let result = result.expect("required typed equations should resolve");
        let Some(draft) = result else {
            assert_eq!(expected_reason, None);
            continue;
        };
        let equation = validation.equation(&owner).unwrap();
        match obligation {
            Obligation::Catch(index) => {
                let check = &equation.inactive_catches[index].check;
                assert_eq!(draft.primary_span(), check.catch_span);
                if !check.eligibility_only {
                    assert_eq!(draft.label_count(), 2);
                    assert_eq!(draft.label_span(0), check.typed_producer_span);
                    assert_eq!(draft.label_span(1), check.candidates[0].span);
                    assert!(
                        draft.has_label_at_with_owner(draft.label_span(0), Some(&source_owner))
                    );
                    assert!(
                        draft.has_label_at_with_owner(draft.label_span(1), Some(&source_owner))
                    );
                }
            }
            Obligation::Assertion(index) => {
                assert_eq!(
                    draft.primary_span(),
                    equation.inactive_assertions[index].contributors[0].span
                );
            }
        }
        assert_eq!(draft.primary_frozen_identity_handle(), Some(&source_owner));
        let diagnostics = compact_bag_for_test(
            DiagnosticBag::from(draft),
            Some(&build.ast.type_environment),
        );
        let diagnostic = diagnostics.first().unwrap();
        assert_eq!(diagnostic.descriptor().code, "MOTH-RULE-0051");
        assert_eq!(diagnostic.reason_key(), expected_reason);
    }
    let mut opened = validation
        .generated
        .keys()
        .map(|identity| identity.declaration().defining_name())
        .collect::<Vec<_>>();
    opened.sort_unstable();
    assert_eq!(opened, expected_generated);

    if let Some(warning_code) = expected_warning {
        let mut warnings = DiagnosticBag::from_diagnostics(std::mem::take(&mut build.ast.warnings));
        let lowered = lower_hir(
            input.compiler,
            build.ast,
            &mut warnings,
            HirFunctionOriginLookup::default(),
            build.module_resources,
            None,
            Default::default(),
        )
        .expect("the selected HIR should lower before deferred validation");
        assert!(
            warnings
                .as_slice()
                .iter()
                .any(|draft| draft.code() == warning_code)
        );
        let known = PublishedBoundary::empty();
        let mut transaction = GeneratedFunctionTransaction::new(known.view());
        let result = validation.validate(
            SelectedGeneratedFailureFacts::new(),
            &mut transaction,
            &lowered.hir_module,
            &lowered.type_environment,
            &mut warnings,
            input,
        );
        let Err(PreparedFailure::Diagnosed(batch)) = result else {
            panic!("the mixed catch should fail through the module owner");
        };
        assert!(warnings.is_empty());
        assert_eq!(batch.diagnostic_count(), 1);
        assert!(batch.contains_code("MOTH-RULE-0051"));
    }
}
