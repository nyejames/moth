//! `@core/math` package registration.

use super::{ORDINARY_FALLIBLE, ORDINARY_TOTAL, OfficialBinding, scalar_files::NumericKernel};
use crate::compiler_frontend::datatypes::generic_parameters::NumericFamily;
use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::external_packages::external_returns;
use crate::compiler_frontend::external_packages::{
    ExternalAbiType, ExternalAccessKind, ExternalReturnAlias, ExternalSignatureType,
};
use crate::compiler_frontend::external_packages::{
    ExternalConstantDef, ExternalConstantValue, ExternalFunctionLowerings, ExternalFunctionSpec,
    ExternalJsLowering, ExternalNumericContract, ExternalParameter, ExternalSuspension,
    TrustedExternalNumericContract, external_success_returns,
};
use crate::compiler_frontend::external_packages::{
    ExternalFunctionDef, ExternalReturnSlot, ScalarMappings,
};
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

struct MathFunctionSpec {
    name: &'static str,
    js_lowering: ExternalJsLowering,
    parameter_count: usize,
    numeric_contract: ExternalNumericContract,
}

impl MathFunctionSpec {
    fn inline(name: &'static str, expression: &str, parameter_count: usize) -> Self {
        Self {
            name,
            js_lowering: ExternalJsLowering::InlineExpression(expression.to_owned()),
            parameter_count,
            // JS Math returns a number even for domain errors. HIR validates that result
            // independently in the caller's failure lane.
            numeric_contract: ORDINARY_TOTAL,
        }
    }
}

pub fn register_core_math_package(registry: &mut ExternalPackageRegistry) {
    crate::first_party_js::scalars::prepared_sources();
    register_math_declarations(registry);
}

pub(super) fn register_math_declarations(registry: &mut ExternalPackageRegistry) {
    let package_id = registry
        .register_package("@core/math", crate::builder_surface::PackageOrigin::Core)
        .expect("builtin package registration should not collide");

    for (name, kernel) in [
        ("min", NumericKernel::Min),
        ("max", NumericKernel::Max),
        ("clamp", NumericKernel::Clamp),
        ("abs", NumericKernel::Abs),
    ] {
        let arity = kernel.parameter_count();
        let fallible = kernel == NumericKernel::Abs;
        let linked = ExternalSignatureType::NumericParameter(0);
        // Selection may preserve any operand. Even magnitude can retain the original
        // coefficient. The same conservative provenance applies to every exact scale.
        registry
            .register_official_scalar_function(
                OfficialBinding(()),
                package_id,
                None,
                ExternalFunctionDef {
                    name: name.to_owned(),
                    parameters: (0..arity)
                        .map(|_| ExternalParameter {
                            language_type: linked.clone(),
                            access_kind: ExternalAccessKind::Shared,
                        })
                        .collect(),
                    return_contract: external_returns(
                        vec![ExternalReturnSlot::alias_args(linked, (0..arity).collect())],
                        fallible.then_some(ExternalSignatureType::BuiltinError),
                    ),
                    const_eval: None,
                    numeric_contract: if fallible {
                        ORDINARY_FALLIBLE
                    } else {
                        ORDINARY_TOTAL
                    },
                    suspension: ExternalSuspension::Never,
                    lowerings: ExternalFunctionLowerings::default(),
                },
                vec![NumericFamily::Numeric],
                ScalarMappings::Numeric(kernel),
            )
            .expect("Core Math scalar contract must agree with its adapters");
    }

    let math_float_param = || ExternalParameter {
        language_type: ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::F64)),
        access_kind: ExternalAccessKind::Shared,
    };

    let math_functions = [
        MathFunctionSpec::inline("sin", "Math.sin(#0)", 1),
        MathFunctionSpec::inline("cos", "Math.cos(#0)", 1),
        MathFunctionSpec::inline("tan", "Math.tan(#0)", 1),
        MathFunctionSpec::inline("atan2", "Math.atan2(#0, #1)", 2), // y, x
        MathFunctionSpec::inline("log", "Math.log(#0)", 1),
        MathFunctionSpec::inline("log2", "Math.log2(#0)", 1),
        MathFunctionSpec::inline("log10", "Math.log10(#0)", 1),
        MathFunctionSpec::inline("exp", "Math.exp(#0)", 1),
        MathFunctionSpec::inline("pow", "Math.pow(#0, #1)", 2), // base, exponent
        MathFunctionSpec::inline("sqrt", "Math.sqrt(#0)", 1),
        MathFunctionSpec::inline("floor", "Math.floor(#0)", 1),
        MathFunctionSpec::inline("ceil", "Math.ceil(#0)", 1),
        MathFunctionSpec::inline("round", "Math.round(#0)", 1),
        MathFunctionSpec::inline("trunc", "Math.trunc(#0)", 1),
        MathFunctionSpec::inline("asin", "Math.asin(#0)", 1),
        MathFunctionSpec::inline("acos", "Math.acos(#0)", 1),
        MathFunctionSpec::inline("atan", "Math.atan(#0)", 1),
        MathFunctionSpec::inline("cbrt", "Math.cbrt(#0)", 1),
        MathFunctionSpec::inline("hypot", "Math.hypot(#0, #1)", 2),
        MathFunctionSpec::inline("expm1", "Math.expm1(#0)", 1),
        MathFunctionSpec::inline("log1p", "Math.log1p(#0)", 1),
        MathFunctionSpec::inline("sinh", "Math.sinh(#0)", 1),
        MathFunctionSpec::inline("cosh", "Math.cosh(#0)", 1),
        MathFunctionSpec::inline("tanh", "Math.tanh(#0)", 1),
        MathFunctionSpec::inline("asinh", "Math.asinh(#0)", 1),
        MathFunctionSpec::inline("acosh", "Math.acosh(#0)", 1),
        MathFunctionSpec::inline("atanh", "Math.atanh(#0)", 1),
        MathFunctionSpec {
            name: "fast_hypot",
            js_lowering: ExternalJsLowering::RuntimeFunction("__moth_math_fast_hypot".to_owned()),
            parameter_count: 2,
            // The runtime helper checks both squares and their sum in order. A non-finite
            // intermediate is fatal, not an Error that the caller can catch.
            numeric_contract: ExternalNumericContract::Trusted(TrustedExternalNumericContract {
                uses_fast_semantics: true,
                may_trap: true,
                may_fail: false,
            }),
        },
    ];

    for function in math_functions {
        let parameters: Vec<ExternalParameter> = (0..function.parameter_count)
            .map(|_| math_float_param())
            .collect();

        registry
            .register_official_function(
                super::OfficialBinding(()),
                package_id,
                None,
                ExternalFunctionSpec {
                    name: function.name.to_owned(),
                    parameters,
                    return_contract: external_returns(
                        external_success_returns(
                            ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::F64)),
                            ExternalReturnAlias::Fresh,
                        ),
                        None,
                    ),
                    const_eval: None,
                    numeric_contract: function.numeric_contract,
                    suspension: ExternalSuspension::Never,
                    lowerings: ExternalFunctionLowerings {
                        js: Some(function.js_lowering),
                    },
                },
            )
            .expect("builtin math function registration should not collide");
    }

    let math_constants = [
        ("pi", std::f64::consts::PI),
        ("tau", std::f64::consts::TAU),
        ("e", std::f64::consts::E),
        ("sqrt_2", std::f64::consts::SQRT_2),
        ("ln_2", std::f64::consts::LN_2),
        ("ln_10", std::f64::consts::LN_10),
    ];

    for (name, value) in math_constants {
        registry
            .register_external_constant(
                package_id,
                ExternalConstantDef {
                    name: name.to_owned(),
                    data_type: ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::F64)),
                    value: ExternalConstantValue::Fixed(
                        FixedScalarValue::binary_float(FixedScalar::F64, value)
                            .expect("standard mathematical constants are finite binary64 values"),
                    ),
                },
            )
            .expect("builtin math constant registration should not collide");
    }
}
