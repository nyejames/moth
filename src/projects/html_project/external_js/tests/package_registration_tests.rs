//! Registration invariants for parsed JavaScript scalar signatures and literal constants.

use super::*;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::projects::html_project::external_js::parser::parse_js_module;
use crate::projects::html_project::external_js::runtime_module_registry::RuntimeModuleRegistry;
use moth_lexical::numeric::fixed_scalar::FixedScalar;

#[test]
fn parsed_fixed_scalar_functions_register_canonical_parameter_and_result_types() {
    for scalar in [
        FixedScalar::I32,
        FixedScalar::I64,
        FixedScalar::U32,
        FixedScalar::U64,
        FixedScalar::F32,
        FixedScalar::F64,
    ] {
        for error_slot in ["", ", Error!"] {
            let source = format!(
                "/** @moth.sig identity {{value {} -> {}{error_slot}}} */\nexport function identity(value) {{ return value; }}",
                scalar.name(),
                scalar.name()
            );
            let parsed = parse_js_module(&source, &RuntimeModuleRegistry::v1());
            assert!(parsed.diagnostics.is_empty());
            let mut registry = ExternalPackageRegistry::new();
            let package_id = registry
                .register_package(
                    "@test/fixed",
                    crate::builder_surface::PackageOrigin::ProjectLocal,
                )
                .expect("test package registers");
            let registered = register_parsed_js_module(package_id, &parsed, &mut registry)
                .expect("fixed scalar module registers");
            let function = registry
                .get_function_by_id(registered.exported_free_functions[0])
                .expect("registered function resolves");
            let fixed = ExternalSignatureType::Abi(ExternalAbiType::Fixed(scalar));
            let returns = function
                .return_contract
                .ordinary()
                .expect("fixed scalar function has an ordinary return contract");
            assert_eq!(function.parameters[0].language_type, fixed);
            assert_eq!(returns.success[0].value_type, fixed);
            assert_eq!(returns.error.is_some(), !error_slot.is_empty());
            let mut environment = TypeEnvironment::new();
            assert_eq!(
                fixed.to_parameter_type_id(&mut environment),
                Some(builtin_type_ids::fixed_scalar(scalar))
            );
        }
    }
}

#[test]
fn character_collection_slots_register_as_string() {
    let source = "/** @moth.sig identity {value [Char] -> [Char]} */\n\
                  export function identity(value) { return value; }";
    let parsed = parse_js_module(source, &RuntimeModuleRegistry::v1());
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let mut registry = ExternalPackageRegistry::new();
    let package = registry
        .register_package(
            "@test/text",
            crate::builder_surface::PackageOrigin::ProjectLocal,
        )
        .expect("test package registers");
    let registered =
        register_parsed_js_module(package, &parsed, &mut registry).expect("text module registers");
    let function = registry
        .get_function_by_id(registered.exported_free_functions[0])
        .expect("registered text function resolves");
    let returns = function
        .return_contract
        .ordinary()
        .expect("ordinary return");
    let mut environment = TypeEnvironment::new();
    for slot in [
        &function.parameters[0].language_type,
        &returns.success[0].value_type,
    ] {
        assert_eq!(*slot, ExternalSignatureType::Abi(ExternalAbiType::Utf8Str));
        assert_eq!(
            slot.to_parameter_type_id(&mut environment),
            Some(builtin_type_ids::STRING)
        );
    }
}

#[test]
fn parsed_never_contract_registers() {
    let source =
        "/** @moth.sig stop {code I32 -> !} */\nexport function stop(code) { throw code; }";
    let parsed = parse_js_module(source, &RuntimeModuleRegistry::v1());
    assert!(parsed.diagnostics.is_empty());
    let mut registry = ExternalPackageRegistry::new();
    let package = registry
        .register_package(
            "@test/never",
            crate::builder_surface::PackageOrigin::ProjectLocal,
        )
        .expect("test package registers");
    let registered = register_parsed_js_module(package, &parsed, &mut registry)
        .expect("Never external registers");
    let function = registry
        .get_function_by_id(registered.exported_free_functions[0])
        .expect("registered external resolves");
    assert!(function.return_contract.is_never());
}

#[test]
fn parsed_literal_constants_register_exact_fixed_u32_values_without_provider_channels() {
    let source = "/** @moth.const zero U32 */ export const ZERO = 0;\n\
                  /** @moth.const maximum U32 */ export const MAXIMUM = 4294967295;";
    let parsed = parse_js_module(source, &RuntimeModuleRegistry::v1());
    assert!(parsed.diagnostics.is_empty());
    let mut registry = ExternalPackageRegistry::new();
    let package_id = registry
        .register_package(
            "@test/constants",
            crate::builder_surface::PackageOrigin::ProjectLocal,
        )
        .expect("test package registers");
    let registered = register_parsed_js_module(package_id, &parsed, &mut registry)
        .expect("literal constant module registers");
    assert!(registered.exported_free_functions.is_empty());
    assert!(registered.exported_types.is_empty());

    let package = registry
        .get_package_by_id(package_id)
        .expect("package resolves");
    assert_eq!(package.constant_ids.len(), 2);
    let mut environment = TypeEnvironment::new();
    for (name, expected) in [("zero", 0_u64), ("maximum", u64::from(u32::MAX))] {
        let path =
            crate::compiler_frontend::external_packages::ExternalSymbolPath::try_from_single(name)
                .expect("flat name is a valid symbol path");
        let constant_id = package
            .constant_ids
            .get(&path)
            .expect("constant is in the package surface");
        let constant = registry
            .get_constant_by_id(*constant_id)
            .expect("constant resolves");
        assert_eq!(constant.name, name);
        assert_eq!(
            constant.data_type,
            ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::U32))
        );
        let ExternalConstantValue::Fixed(value) = constant.value else {
            panic!("literal constant must use the exact fixed carrier");
        };
        assert_eq!(value.scalar(), FixedScalar::U32);
        assert_eq!(value.as_u64(), Some(expected));
        assert_eq!(
            constant.data_type.to_parameter_type_id(&mut environment),
            Some(builtin_type_ids::fixed_scalar(FixedScalar::U32)),
        );
    }
}
