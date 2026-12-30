//! Tests for trusted scalar admission, tuple materialisation and cross-registry identity.

use super::super::{
    ExternalAbiType, ExternalAccessKind, ExternalConstantDef, ExternalConstantValue,
    ExternalFunctionDef, ExternalFunctionId, ExternalFunctionLowerings, ExternalJsLowering,
    ExternalNumericContract, ExternalPackageId, ExternalPackageRegistry, ExternalParameter,
    ExternalRegistrationError, ExternalReturnSlot, ExternalSignatureType, ExternalSuspension,
    ExternalSymbolId, ExternalSymbolPath, ScalarBindingMapping, ScalarBindingTarget,
    ScalarJsAdapter, ScalarJsImplementation, ScalarWasmProjection, external_returns,
    trusted_numeric_contract,
};
use crate::builder_surface::{PackageOrigin, core_packages::TEST_BINDING};
use crate::compiler_frontend::datatypes::generic_parameters::NumericFamily;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use moth_lexical::numeric::decimal::NumberScale;
use moth_lexical::numeric::fixed_scalar::FixedScalar;

const CORE: &str = "@core/scalars";
const BUILDER: &str = "@builder/test/scalars";
const I32: NumericScalar = NumericScalar::Fixed(FixedScalar::I32);
const I64: NumericScalar = NumericScalar::Fixed(FixedScalar::I64);
const U64: NumericScalar = NumericScalar::Fixed(FixedScalar::U64);
const F64: NumericScalar = NumericScalar::Fixed(FixedScalar::F64);

fn declaration(
    registry: &ExternalPackageRegistry,
    package: &str,
    name: &str,
) -> ExternalFunctionId {
    registry.resolve_package_function(package, name).unwrap().0
}

fn signature(scalar: NumericScalar) -> ExternalSignatureType {
    match scalar {
        NumericScalar::Fixed(fixed) => ExternalAbiType::Fixed(fixed).into(),
        NumericScalar::Number(scale) => ExternalSignatureType::Decimal(scale),
    }
}

fn second_definition() -> ExternalFunctionDef {
    let parameter = ExternalSignatureType::NumericParameter(0);
    ExternalFunctionDef {
        name: "second".into(),
        parameters: vec![
            ExternalParameter {
                language_type: parameter.clone(),
                access_kind: ExternalAccessKind::Shared,
            },
            ExternalParameter {
                language_type: parameter.clone(),
                access_kind: ExternalAccessKind::Shared,
            },
        ],
        return_contract: external_returns(
            vec![ExternalReturnSlot::alias_args(parameter, vec![1])],
            None,
        ),
        const_eval: None,
        numeric_contract: trusted_numeric_contract(false, false, false),
        suspension: ExternalSuspension::Never,
        lowerings: ExternalFunctionLowerings::default(),
    }
}

fn second_mapping(scalar: NumericScalar, version: u32) -> ScalarBindingMapping {
    ScalarBindingMapping {
        arguments: vec![scalar],
        js: Some(ScalarJsImplementation {
            adapter: ScalarJsAdapter::Second,
            version,
        }),
        wasm: None,
    }
}

fn register_second(
    registry: &mut ExternalPackageRegistry,
    package: ExternalPackageId,
    function: ExternalFunctionDef,
    limit: NumericFamily,
    mappings: Vec<ScalarBindingMapping>,
) -> Result<ExternalFunctionId, ExternalRegistrationError> {
    registry.register_official_scalar_function(
        TEST_BINDING,
        package,
        None,
        function,
        vec![limit],
        mappings,
    )
}

#[test]
fn core_math_numeric_instances_preserve_scale_aliases_and_declared_failure() {
    let mut registry = ExternalPackageRegistry::new();
    crate::builder_surface::core_packages::register_core_math_package(&mut registry);
    let package = registry.get_package("@core/math").unwrap();
    assert_eq!(package.function_ids.len(), 32);
    assert_eq!(package.constant_ids.len(), 6);
    for (name, arity, fallible) in [
        ("min", 2, false),
        ("max", 2, false),
        ("clamp", 3, false),
        ("abs", 1, true),
    ] {
        let (declaration, function) = registry
            .resolve_package_function("@core/math", name)
            .unwrap();
        assert_eq!(
            registry.scalar_limits(declaration),
            Some(&[NumericFamily::Numeric][..])
        );
        assert_eq!(function.parameters.len(), arity);
        assert_eq!(
            function.numeric_contract,
            trusted_numeric_contract(false, false, fallible)
        );
        assert_eq!(function.suspension, ExternalSuspension::Never);
        let mut identities = std::collections::HashSet::new();
        for scalar in FixedScalar::ALL
            .into_iter()
            .filter(|s| *s != FixedScalar::Byte)
            .map(NumericScalar::Fixed)
            .chain([0, 2, 256].map(|scale| NumericScalar::Number(NumberScale::new(scale).unwrap())))
        {
            let id = registry.scalar_instance_id(declaration, &[scalar]).unwrap();
            assert!(identities.insert(id));
            let concrete = registry.get_function_by_id(id).unwrap();
            assert!(
                concrete
                    .parameters
                    .iter()
                    .all(|p| p.access_kind == ExternalAccessKind::Shared
                        && p.language_type == signature(scalar))
            );
            let returns = concrete.return_contract.ordinary().unwrap();
            assert_eq!(
                returns.error,
                fallible
                    .then_some(ExternalSignatureType::BuiltinError)
                    .as_ref()
            );
            assert_eq!(
                returns.success,
                &[ExternalReturnSlot::alias_args(
                    signature(scalar),
                    (0..arity).collect()
                )]
            );
            assert_eq!(
                registry
                    .canonical_scalar_instance_identity(id)
                    .unwrap()
                    .arguments
                    .as_ref(),
                &[scalar]
            );
            assert!(registry.scalar_js_adapter(id).is_some());
            assert!(registry.wasm_scalar_projection(id).is_none());
            let clone = registry.clone();
            assert_eq!(clone.scalar_instance_id(declaration, &[scalar]), Some(id));
            assert!(std::ptr::eq(
                clone.get_function_by_id(id).unwrap(),
                concrete
            ));
        }
        assert!(
            registry
                .scalar_instance_id(declaration, &[NumericScalar::Fixed(FixedScalar::Byte)])
                .is_none()
        );
        assert!(
            registry
                .scalar_instance_id(declaration, &[I32, I64])
                .is_none()
        );
    }
}

#[test]
fn test_packages_expose_one_linked_declaration_and_private_exact_scalar_instances() {
    let ordinary = ExternalPackageRegistry::new();
    let registry = ordinary.clone().with_test_packages_for_integration();
    for (package, origin) in [
        (CORE, PackageOrigin::Core),
        (BUILDER, PackageOrigin::Builder),
    ] {
        assert!(ordinary.get_package(package).is_none());
        let registration = registry.get_package(package).unwrap();
        assert_eq!(registration.metadata.origin, origin);
        assert_eq!(
            registration.function_ids.len(),
            if package == BUILDER { 3 } else { 2 }
        );

        let second = declaration(&registry, package, "second");
        assert_eq!(
            registry.scalar_limits(second),
            Some(&[NumericFamily::Numeric][..])
        );
        let symbolic = registry.get_function_by_id(second).unwrap();
        assert_eq!(
            symbolic.parameters[0].language_type,
            ExternalSignatureType::NumericParameter(0)
        );
        assert_eq!(
            symbolic.parameters[1].language_type,
            symbolic.parameters[0].language_type
        );
        assert_eq!(
            symbolic.hir_return_sources()[0].value_type,
            symbolic.parameters[0].language_type
        );
        assert!(symbolic.lowerings.js.is_none());

        let dec2 = NumericScalar::Number(NumberScale::new(2).unwrap());
        let dec4 = NumericScalar::Number(NumberScale::new(4).unwrap());
        let mut instances = Vec::new();
        for scalar in [I32, I64, U64, F64, dec2, dec4] {
            let id = registry.scalar_instance_id(second, &[scalar]).unwrap();
            let concrete = registry.get_function_by_id(id).unwrap();
            instances.push(id);
            assert_ne!(id, second);
            assert_eq!(registry.scalar_limits(id), None);
            assert_eq!(registry.resolve_function_package(id), Some(package));
            assert_eq!(
                registry.resolve_function_symbol_path(id).unwrap().leaf(),
                "second"
            );
            assert!(
                registry
                    .canonical_symbol_identity(ExternalSymbolId::Function(id))
                    .is_none()
            );
            assert!(concrete.parameters.iter().all(|parameter| {
                parameter.language_type == signature(scalar)
                    && parameter.access_kind == ExternalAccessKind::Shared
            }));
            assert_eq!(
                concrete.hir_return_sources(),
                &[ExternalReturnSlot::alias_args(signature(scalar), vec![1])]
            );
            assert_eq!(
                concrete.numeric_contract,
                trusted_numeric_contract(false, false, false)
            );
            assert_eq!(concrete.suspension, ExternalSuspension::Never);
            assert!(concrete.const_eval.is_none());
            assert!(
                matches!(&concrete.lowerings.js, Some(ExternalJsLowering::RuntimeFunction(name)) if name == "__moth_scalar_second")
            );
            assert_eq!(
                registry.wasm_scalar_projection(id),
                (scalar == I32).then_some(1)
            );
        }
        for (index, id) in instances.iter().enumerate() {
            assert!(
                !instances[..index].contains(id),
                "unique semantic tuple {id:?}"
            );
        }
        let dec2_id = registry.scalar_instance_id(second, &[dec2]).unwrap();
        let dec4_id = registry.scalar_instance_id(second, &[dec4]).unwrap();
        assert_ne!(
            registry.canonical_scalar_instance_identity(dec2_id),
            registry.canonical_scalar_instance_identity(dec4_id)
        );
        let adapter = |id| {
            registry
                .scalar_physical_identity(id, ScalarBindingTarget::Js)
                .map(|(_, adapter)| adapter)
        };
        assert_eq!(
            adapter(dec2_id),
            adapter(dec4_id),
            "distinct scales can use the same implementation"
        );
        assert_ne!(
            registry.scalar_physical_identity(dec2_id, ScalarBindingTarget::Js),
            registry.scalar_physical_identity(dec4_id, ScalarBindingTarget::Js)
        );

        for unsupported in [
            NumericScalar::Fixed(FixedScalar::I8),
            NumericScalar::Number(NumberScale::ZERO),
        ] {
            assert!(
                registry
                    .scalar_instance_id(second, &[unsupported])
                    .is_none()
            );
        }
        assert!(registry.scalar_instance_id(second, &[I32, I32]).is_none());
        assert_eq!(registry.wasm_scalar_projection(second), None);
    }
}

#[test]
fn fallible_binding_preserves_supporting_slots_and_error_channel_for_every_instance() {
    let registry = ExternalPackageRegistry::new().with_test_packages_for_integration();
    let binding = declaration(&registry, BUILDER, "try_value");
    assert_eq!(
        registry.scalar_limits(binding),
        Some(&[NumericFamily::Integer][..])
    );
    for (scalar, helper) in [
        (I32, "__moth_scalar_try_value"),
        (I64, "__moth_scalar_checked_value"),
    ] {
        let instance = registry.scalar_instance_id(binding, &[scalar]).unwrap();
        let function = registry.get_function_by_id(instance).unwrap();
        let input_types: Vec<_> = function
            .parameters
            .iter()
            .map(|parameter| &parameter.language_type)
            .collect();
        assert_eq!(
            input_types,
            [
                &ExternalAbiType::Bool.into(),
                &signature(I32),
                &signature(scalar)
            ]
        );
        let returns = function.return_contract.ordinary().unwrap();
        assert_eq!(
            returns.success,
            &[ExternalReturnSlot::alias_args(signature(scalar), vec![2])]
        );
        assert_eq!(returns.error, Some(&ExternalSignatureType::BuiltinError));
        assert_eq!(
            function.numeric_contract,
            trusted_numeric_contract(false, false, true)
        );
        assert_eq!(function.suspension, ExternalSuspension::Never);
        assert!(
            matches!(&function.lowerings.js, Some(ExternalJsLowering::RuntimeFunction(name)) if name == helper)
        );
        assert!(registry.wasm_scalar_projection(instance).is_none());
    }
    assert!(registry.scalar_instance_id(binding, &[U64]).is_none());
}

#[test]
fn malformed_or_overlapping_last_row_leaves_the_registry_unchanged() {
    let mut baseline = ExternalPackageRegistry::new();
    let package = baseline
        .register_package(CORE, PackageOrigin::Core)
        .unwrap();
    let mut clean_registration = baseline.clone();
    let expected = register_second(
        &mut clean_registration,
        package,
        second_definition(),
        NumericFamily::Numeric,
        vec![second_mapping(I32, 1)],
    )
    .unwrap();
    let expected_instance = clean_registration
        .scalar_instance_id(expected, &[I32])
        .unwrap();

    let invalid_rows = [
        // Even separate targets belong in one row for the tuple, not successive overrides.
        (
            "more than once",
            ScalarBindingMapping {
                arguments: vec![I32],
                js: None,
                wasm: Some(ScalarWasmProjection {
                    argument: 1,
                    version: 1,
                }),
            },
        ),
        ("more than once", second_mapping(I32, 2)),
        (
            "arity",
            ScalarBindingMapping {
                arguments: vec![],
                ..second_mapping(I64, 1)
            },
        ),
        (
            "outside",
            second_mapping(NumericScalar::Fixed(FixedScalar::Byte), 1),
        ),
        (
            "no target",
            ScalarBindingMapping {
                arguments: vec![I64],
                js: None,
                wasm: None,
            },
        ),
        ("version", second_mapping(I64, 0)),
        ("version", second_mapping(I64, 2)),
        (
            "adapter",
            ScalarBindingMapping {
                js: Some(ScalarJsImplementation {
                    adapter: ScalarJsAdapter::TryValue,
                    version: 1,
                }),
                ..second_mapping(I64, 1)
            },
        ),
        (
            "projection",
            ScalarBindingMapping {
                wasm: Some(ScalarWasmProjection {
                    argument: 1,
                    version: 1,
                }),
                ..second_mapping(I64, 1)
            },
        ),
    ];
    for (reason, last) in invalid_rows {
        let mut registry = baseline.clone();
        let old_count = registry.functions().count();
        let result = register_second(
            &mut registry,
            package,
            second_definition(),
            NumericFamily::Numeric,
            vec![second_mapping(I32, 1), last],
        );
        let Err(ExternalRegistrationError::InvalidDefinition(message)) = result else {
            panic!("expected invalid scalar row ({reason}), got {result:?}");
        };
        assert!(message.contains(reason), "{message}");
        assert!(registry.resolve_package_function(CORE, "second").is_none());
        assert!(registry.get_function_by_id(expected).is_none());
        assert!(registry.get_function_by_id(expected_instance).is_none());
        assert_eq!(registry.functions().count(), old_count);
        let id = register_second(
            &mut registry,
            package,
            second_definition(),
            NumericFamily::Numeric,
            vec![second_mapping(I32, 1)],
        )
        .unwrap();
        assert_eq!(id, expected, "failed registration cannot consume local IDs");
        assert_eq!(
            registry.scalar_instance_id(id, &[I32]).unwrap(),
            expected_instance
        );
    }
}

#[test]
fn scalar_admission_rejects_container_slots_mutation_and_unbacked_projection_claims() {
    let mut registry = ExternalPackageRegistry::new();
    let package = registry
        .register_package(CORE, PackageOrigin::Core)
        .unwrap();
    let mut container = second_definition();
    container.parameters[0].language_type =
        ExternalSignatureType::Optional(Box::new(ExternalSignatureType::NumericParameter(0)));
    let mut mutable = second_definition();
    mutable.parameters[0].access_kind = ExternalAccessKind::Mutable;
    let mut fresh = second_definition();
    fresh.return_contract = external_returns(
        vec![ExternalReturnSlot::fresh(
            ExternalSignatureType::NumericParameter(0),
        )],
        None,
    );
    let mut undeclared = second_definition();
    undeclared.parameters[0].language_type = ExternalSignatureType::NumericParameter(1);
    let mut wrong_error = second_definition();
    wrong_error.return_contract = external_returns(
        wrong_error.hir_return_sources().to_vec(),
        Some(ExternalSignatureType::NumericParameter(0)),
    );
    for (definition, reason) in [
        (container, "scalar"),
        (mutable, "shared"),
        (fresh, "adapter"),
        (undeclared, "undeclared"),
        (wrong_error, "Error"),
    ] {
        let result = register_second(
            &mut registry,
            package,
            definition,
            NumericFamily::Numeric,
            vec![second_mapping(I32, 1)],
        );
        let Err(ExternalRegistrationError::InvalidDefinition(message)) = result else {
            panic!("expected rejected signature ({reason}), got {result:?}");
        };
        assert!(message.contains(reason), "{message}");
    }
    assert!(registry.resolve_package_function(CORE, "second").is_none());
}

#[test]
fn ordinary_registration_cannot_copy_privileged_types_or_runtime_adapter_names() {
    let all = ExternalPackageRegistry::new().with_test_packages_for_integration();
    let declaration_id = declaration(&all, CORE, "second");
    let mut registry = ExternalPackageRegistry::new();
    let package = registry
        .register_package(CORE, PackageOrigin::Core)
        .unwrap();
    let descriptor = |id| {
        let mut function = all.get_function_by_id(id).unwrap().clone();
        // Removing evidence must not open either the semantic-type or adapter gate.
        function.numeric_contract = ExternalNumericContract::Unknown;
        function.suspension = ExternalSuspension::Unknown;
        function
    };
    let mut nested = descriptor(declaration_id);
    nested.parameters[0].language_type = ExternalSignatureType::Optional(Box::new(
        ExternalSignatureType::Optional(Box::new(ExternalSignatureType::NumericParameter(0))),
    ));
    nested.parameters[1].language_type = signature(I32);
    nested.return_contract =
        external_returns(vec![ExternalReturnSlot::fresh(signature(I32))], None);
    let mut error = descriptor(declaration_id);
    error
        .parameters
        .iter_mut()
        .for_each(|parameter| parameter.language_type = signature(I32));
    error.return_contract =
        external_returns(vec![], Some(ExternalSignatureType::NumericParameter(0)));
    let mut decimal = descriptor(
        all.scalar_instance_id(
            declaration_id,
            &[NumericScalar::Number(NumberScale::new(2).unwrap())],
        )
        .unwrap(),
    );
    decimal.lowerings = ExternalFunctionLowerings::default();
    let helper = descriptor(all.scalar_instance_id(declaration_id, &[I32]).unwrap());
    use crate::builder_surface::core_packages::scalar_files::{NumericKernel, ScalarWatAdapter};
    let mut wrong_carrier = helper.clone();
    let unsigned = ScalarWatAdapter::new(NumericKernel::Max, FixedScalar::U32).unwrap();
    wrong_carrier.lowerings.js = Some(ExternalJsLowering::RuntimeFunction(unsigned.wrapper_name()));
    let disguised = [
        ExternalJsLowering::RuntimeFunction(" __moth_math_abs_i32".to_owned()),
        ExternalJsLowering::RuntimeFunction("(__moth_scalar_second)".to_owned()),
        ExternalJsLowering::InlineExpression("__moth_math_min(#0, #1)".to_owned()),
        ExternalJsLowering::InlineExpression(r"__moth_math_m\u0069n(#0, #1)".to_owned()),
    ]
    .map(|lowering| {
        let mut copy = helper.clone();
        copy.lowerings.js = Some(lowering);
        copy
    });
    for function in [
        descriptor(declaration_id),
        nested,
        error,
        decimal,
        helper,
        wrong_carrier,
    ]
    .into_iter()
    .chain(disguised)
    {
        let result = registry.register_function_in_package(
            package,
            ExternalFunctionId::Synthetic(77),
            function,
        );
        assert!(
            matches!(result, Err(ExternalRegistrationError::InvalidDefinition(_))),
            "{result:?}"
        );
    }
    for data_type in [
        ExternalSignatureType::NumericParameter(0),
        ExternalSignatureType::Optional(Box::new(ExternalSignatureType::Decimal(
            NumberScale::ZERO,
        ))),
    ] {
        let result = registry.register_external_constant(
            package,
            ExternalConstantDef {
                name: "number".into(),
                data_type,
                value: ExternalConstantValue::Bool(true),
            },
        );
        assert!(
            matches!(result, Err(ExternalRegistrationError::InvalidDefinition(_))),
            "{result:?}"
        );
    }
    assert!(registry.get_package(CORE).unwrap().function_ids.is_empty());
    assert!(
        registry
            .get_function_by_id(ExternalFunctionId::Synthetic(77))
            .is_none()
    );
}

#[test]
fn duplicate_symbol_and_declaration_or_private_tuple_id_cannot_replace_the_original() {
    let mut registry = ExternalPackageRegistry::new();
    let package = registry
        .register_package(CORE, PackageOrigin::Core)
        .unwrap();
    let binding = register_second(
        &mut registry,
        package,
        second_definition(),
        NumericFamily::Numeric,
        vec![second_mapping(I32, 1)],
    )
    .unwrap();
    let instance = registry.scalar_instance_id(binding, &[I32]).unwrap();
    let original = registry
        .canonical_scalar_instance_identity(instance)
        .cloned();
    assert!(
        registry
            .register_prelude_symbol("forged", ExternalSymbolId::Function(instance))
            .is_err()
    );
    assert!(!registry.is_prelude_function("forged"));
    let result = register_second(
        &mut registry,
        package,
        second_definition(),
        NumericFamily::Numeric,
        vec![second_mapping(I64, 1)],
    );
    assert!(
        matches!(result, Err(ExternalRegistrationError::Infrastructure(_))),
        "{result:?}"
    );
    for id in [binding, instance] {
        let result = registry.register_official_scalar_function(
            TEST_BINDING,
            package,
            Some((id, ExternalSymbolPath::try_from_single("other").unwrap())),
            second_definition(),
            vec![NumericFamily::Numeric],
            vec![second_mapping(I64, 1)],
        );
        assert!(
            matches!(result, Err(ExternalRegistrationError::Infrastructure(_))),
            "{result:?}"
        );
    }
    let mut ordinary = registry.get_function_by_id(instance).unwrap().clone();
    ordinary.name = "occupy_tuple_id".into();
    ordinary.numeric_contract = ExternalNumericContract::Unknown;
    ordinary.suspension = ExternalSuspension::Unknown;
    ordinary.lowerings = ExternalFunctionLowerings::default();
    let result = registry.register_function_in_package(package, instance, ordinary);
    assert!(
        matches!(result, Err(ExternalRegistrationError::Infrastructure(_))),
        "{result:?}"
    );
    assert_eq!(registry.get_package(CORE).unwrap().function_ids.len(), 1);
    assert!(registry.scalar_instance_id(binding, &[I64]).is_none());
    assert_eq!(
        registry.canonical_scalar_instance_identity(instance),
        original.as_ref()
    );
}

#[test]
fn wasm_only_tuple_does_not_supply_a_js_adapter_or_expand_independent_limits() {
    let mut registry = ExternalPackageRegistry::new();
    let package = registry
        .register_package(CORE, PackageOrigin::Core)
        .unwrap();
    let mut function = second_definition();
    function.parameters[0].language_type = ExternalSignatureType::NumericParameter(1);
    let id = registry
        .register_official_scalar_function(
            TEST_BINDING,
            package,
            None,
            function,
            vec![NumericFamily::Numeric, NumericFamily::Integer],
            vec![
                ScalarBindingMapping {
                    arguments: vec![I32, I32],
                    js: None,
                    wasm: Some(ScalarWasmProjection {
                        argument: 1,
                        version: 1,
                    }),
                },
                ScalarBindingMapping {
                    arguments: vec![F64, I64],
                    js: Some(ScalarJsImplementation {
                        adapter: ScalarJsAdapter::Second,
                        version: 1,
                    }),
                    wasm: None,
                },
            ],
        )
        .unwrap();

    let wasm_id = registry.scalar_instance_id(id, &[I32, I32]).unwrap();
    assert_eq!(registry.wasm_scalar_projection(wasm_id), Some(1));
    assert!(registry.scalar_js_adapter(wasm_id).is_none());
    assert!(
        registry
            .get_function_by_id(wasm_id)
            .unwrap()
            .lowerings
            .js
            .is_none()
    );

    let js_id = registry.scalar_instance_id(id, &[F64, I64]).unwrap();
    let function = registry.get_function_by_id(js_id).unwrap();
    assert_eq!(function.parameters[0].language_type, signature(I64));
    assert_eq!(function.parameters[1].language_type, signature(F64));
    assert_eq!(function.hir_return_sources()[0].value_type, signature(F64));
    assert_eq!(
        registry.scalar_js_adapter(js_id),
        Some(ScalarJsAdapter::Second)
    );
    assert!(registry.wasm_scalar_projection(js_id).is_none());

    assert!(registry.scalar_instance_id(id, &[F64, I32]).is_none());
    assert!(registry.scalar_instance_id(id, &[I32, I64]).is_none());
    assert!(registry.scalar_instance_id(id, &[I64, F64]).is_none());
}

#[test]
fn numeric_kernel_rebases_across_different_registry_orders() {
    let mut donor = ExternalPackageRegistry::new();
    let mut recipient = ExternalPackageRegistry::new().with_test_packages_for_integration();
    for registry in [&mut donor, &mut recipient] {
        crate::builder_surface::core_packages::register_core_math_package(registry);
    }
    let source = declaration(&donor, "@core/math", "min");
    let symbol = donor
        .canonical_symbol_identity(ExternalSymbolId::Function(source))
        .unwrap();
    let Some(ExternalSymbolId::Function(target)) = recipient.resolve_canonical_symbol(&symbol)
    else {
        panic!("missing equivalent kernel declaration")
    };
    for scalar in [U64, NumericScalar::Number(NumberScale::new(256).unwrap())] {
        let left = donor.scalar_instance_id(source, &[scalar]).unwrap();
        let right = recipient.scalar_instance_id(target, &[scalar]).unwrap();
        assert_ne!(left, right);
        assert_eq!(
            donor
                .scalar_physical_identity(left, ScalarBindingTarget::Js)
                .unwrap(),
            recipient
                .scalar_physical_identity(right, ScalarBindingTarget::Js)
                .unwrap()
        );
        let concrete = recipient.get_function_by_id(right).unwrap();
        assert_eq!(
            concrete.return_contract.ordinary().unwrap().success[0].value_type,
            signature(scalar)
        );
    }
}

#[test]
fn numeric_kernel_admission_rejects_missing_provenance_and_error_channels() {
    use super::super::ScalarMappings;
    use crate::builder_surface::core_packages::scalar_files::NumericKernel;

    let mut registry = ExternalPackageRegistry::new();
    let package = registry
        .register_package(CORE, PackageOrigin::Core)
        .unwrap();
    for kernel in [NumericKernel::Min, NumericKernel::Abs] {
        let mut function = second_definition();
        if kernel == NumericKernel::Abs {
            function.parameters.pop();
            function.return_contract = external_returns(
                vec![ExternalReturnSlot::alias_args(
                    ExternalSignatureType::NumericParameter(0),
                    vec![0],
                )],
                None,
            );
        }
        let result = registry.register_official_scalar_function(
            TEST_BINDING,
            package,
            None,
            function,
            vec![NumericFamily::Numeric],
            ScalarMappings::Numeric(kernel),
        );
        assert!(matches!(
            result,
            Err(ExternalRegistrationError::InvalidDefinition(_))
        ));
        assert!(registry.resolve_package_function(CORE, "second").is_none());
    }
}

#[test]
fn canonical_contract_ignores_local_ids_and_target_availability_but_not_signature_or_family() {
    let make = |reorder: bool, limit, wasm: bool, concrete_first: bool| {
        let mut registry = ExternalPackageRegistry::new();
        if reorder {
            let before = registry
                .register_package("@builder/test/other", PackageOrigin::Builder)
                .unwrap();
            register_second(
                &mut registry,
                before,
                second_definition(),
                NumericFamily::Numeric,
                vec![second_mapping(I32, 1)],
            )
            .unwrap();
        }
        let package = registry
            .register_package(CORE, PackageOrigin::Core)
            .unwrap();
        let mut function = second_definition();
        if concrete_first {
            function.parameters[0].language_type = signature(I32);
        }
        let mut mappings = vec![second_mapping(I32, 1), second_mapping(I64, 1)];
        if wasm {
            mappings[0].wasm = Some(ScalarWasmProjection {
                argument: 1,
                version: 1,
            });
        }
        if reorder {
            mappings.reverse();
        }
        let id = register_second(&mut registry, package, function, limit, mappings).unwrap();
        (registry, id)
    };
    let (donor, donor_id) = make(false, NumericFamily::Numeric, false, false);
    let (recipient, recipient_id) = make(true, NumericFamily::Numeric, false, false);
    let recipient = recipient.clone();
    let declaration_identity = donor
        .canonical_symbol_identity(ExternalSymbolId::Function(donor_id))
        .unwrap();
    assert_ne!(donor_id, recipient_id);
    assert_eq!(
        recipient.resolve_canonical_symbol(&declaration_identity),
        Some(ExternalSymbolId::Function(recipient_id))
    );
    let donor_id = donor.scalar_instance_id(donor_id, &[I32]).unwrap();
    let recipient_id = recipient.scalar_instance_id(recipient_id, &[I32]).unwrap();
    assert_ne!(donor_id, recipient_id);
    assert_eq!(
        donor.canonical_scalar_instance_identity(donor_id),
        recipient.canonical_scalar_instance_identity(recipient_id)
    );
    assert_eq!(
        donor.scalar_physical_identity(donor_id, ScalarBindingTarget::Js),
        recipient.scalar_physical_identity(recipient_id, ScalarBindingTarget::Js)
    );
    let (both, both_id) = make(false, NumericFamily::Numeric, true, false);
    let both_id = both.scalar_instance_id(both_id, &[I32]).unwrap();
    assert_eq!(
        both.canonical_scalar_instance_identity(both_id),
        donor.canonical_scalar_instance_identity(donor_id)
    );
    assert_eq!(
        both.scalar_physical_identity(both_id, ScalarBindingTarget::Js),
        donor.scalar_physical_identity(donor_id, ScalarBindingTarget::Js)
    );
    assert_eq!(both.wasm_scalar_projection(both_id), Some(1));
    assert_eq!(donor.wasm_scalar_projection(donor_id), None);
    for (limit, concrete_first) in [
        (NumericFamily::Integer, false),
        (NumericFamily::Numeric, true),
    ] {
        let (changed, id) = make(false, limit, false, concrete_first);
        assert!(
            changed
                .resolve_canonical_symbol(&declaration_identity)
                .is_none()
        );
        assert_ne!(
            changed.canonical_scalar_instance_identity(
                changed.scalar_instance_id(id, &[I32]).unwrap()
            ),
            donor.canonical_scalar_instance_identity(donor_id)
        );
    }
}

#[test]
fn registration_rejects_conflicting_target_projections_even_with_conservative_aliases() {
    let mut registry = ExternalPackageRegistry::new();
    let package = registry
        .register_package(CORE, PackageOrigin::Core)
        .unwrap();
    let mut function = second_definition();
    function.return_contract = external_returns(
        vec![ExternalReturnSlot::alias_args(
            ExternalSignatureType::NumericParameter(0),
            vec![0, 1],
        )],
        None,
    );
    let mut mapping = second_mapping(I32, 1);
    mapping.wasm = Some(ScalarWasmProjection {
        argument: 0,
        version: 1,
    });
    let error = register_second(
        &mut registry,
        package,
        function,
        NumericFamily::Integer,
        vec![mapping],
    )
    .unwrap_err();
    assert!(
        matches!(error, ExternalRegistrationError::InvalidDefinition(reason) if reason.contains("disagree"))
    );
    assert!(registry.resolve_package_function(CORE, "second").is_none());
}

#[test]
fn automatic_constant_ids_skip_an_explicit_reservation_at_the_cursor() {
    let mut registry = ExternalPackageRegistry::default();
    let package = registry
        .register_package(CORE, PackageOrigin::Core)
        .unwrap();
    let flag = |name: &str, value| ExternalConstantDef {
        name: name.into(),
        data_type: ExternalAbiType::Bool.into(),
        value: ExternalConstantValue::Bool(value),
    };
    registry
        .register_constant_in_package(
            package,
            super::super::ExternalConstantId(0),
            flag("first", false),
        )
        .unwrap();
    let next = registry
        .register_external_constant(package, flag("second", true))
        .unwrap();
    assert_eq!(next, super::super::ExternalConstantId(1));
    assert!(matches!(
        registry.get_constant_by_id(next).unwrap().value,
        ExternalConstantValue::Bool(true)
    ));
}

#[test]
fn unmapped_calls_keep_exact_identity_without_installing_adapters() {
    let registry = ExternalPackageRegistry::new().with_test_packages_for_integration();
    let mut types = crate::compiler_frontend::datatypes::environment::TypeEnvironment::new();
    let binding = declaration(&registry, CORE, "second");
    let byte = NumericScalar::Fixed(FixedScalar::I8);
    let float = NumericScalar::Fixed(FixedScalar::F32);
    let a = registry.resolve_scalar_call(binding, &[byte], &mut types);
    let b = registry.resolve_scalar_call(binding, &[float], &mut types);
    assert_ne!(a, b);
    assert_eq!(
        a,
        registry.resolve_scalar_call(binding, &[byte], &mut types)
    );
    for (id, argument) in [(a, byte), (b, float)] {
        let concrete = registry.resolved_function(id, &types).unwrap();
        assert_eq!(
            concrete.hir_return_sources()[0].value_type,
            signature(argument)
        );
        assert!(
            concrete
                .parameters
                .iter()
                .all(|slot| slot.language_type == signature(argument))
        );
        assert_eq!(registry.resolve_function_package(id), Some(CORE));
        assert_eq!(registry.scalar_instance_id(binding, &[argument]), None);
        assert!(registry.wasm_scalar_projection(id).is_none() && concrete.lowerings.js.is_none());
    }
}
