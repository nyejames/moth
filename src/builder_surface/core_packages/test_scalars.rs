//! Compiler-owned scalar binding registrations for the existing integration builder mode.
//!
//! These fixtures exercise the trusted Core and Builder lanes without changing public Math.

use super::{ORDINARY_FALLIBLE, ORDINARY_TOTAL, OfficialBinding};
use crate::builder_surface::PackageOrigin;
use crate::compiler_frontend::datatypes::generic_parameters::NumericFamily;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::external_packages::{
    ExternalAbiType, ExternalAccessKind, ExternalFunctionDef, ExternalFunctionLowerings,
    ExternalNumericContract, ExternalPackageRegistry, ExternalParameter, ExternalReturnSlot,
    ExternalSignatureType, ExternalSuspension, ScalarBindingMapping, ScalarJsAdapter,
    ScalarJsImplementation, ScalarWasmProjection, external_returns,
};
use moth_lexical::numeric::decimal::NumberScale;
use moth_lexical::numeric::fixed_scalar::FixedScalar;

use crate::compiler_frontend::external_packages::SCALAR_ADAPTER_VERSION as ADAPTER_VERSION;
const I32: NumericScalar = NumericScalar::Fixed(FixedScalar::I32);
const I64: NumericScalar = NumericScalar::Fixed(FixedScalar::I64);
const DEC2: NumericScalar = NumericScalar::Number(NumberScale::new(2).unwrap());
const DEC4: NumericScalar = NumericScalar::Number(NumberScale::new(4).unwrap());

pub(crate) fn register_test_scalar_packages(registry: &mut ExternalPackageRegistry) {
    crate::first_party_js::scalars::prepared_sources();
    for (path, origin) in [
        ("@core/scalars", PackageOrigin::Core),
        ("@builder/test/scalars", PackageOrigin::Builder),
    ] {
        let package = registry
            .register_package(path, origin)
            .expect("compiler-owned test scalar package paths are distinct");
        registry
            .register_official_scalar_function(
                OfficialBinding(()),
                package,
                None,
                scalar_definition(
                    "second",
                    vec![numeric_parameter(), numeric_parameter()],
                    None,
                    ORDINARY_TOTAL,
                ),
                vec![NumericFamily::Numeric],
                [
                    I32,
                    I64,
                    NumericScalar::Fixed(FixedScalar::U64),
                    NumericScalar::Fixed(FixedScalar::F64),
                    DEC2,
                    DEC4,
                ]
                .into_iter()
                .map(|scalar| ScalarBindingMapping {
                    arguments: vec![scalar],
                    js: Some(js_adapter(ScalarJsAdapter::Second)),
                    wasm: (scalar == I32).then_some(ScalarWasmProjection {
                        argument: 1,
                        version: ADAPTER_VERSION,
                    }),
                })
                .collect::<Vec<_>>(),
            )
            .expect("compiler-owned second mappings match the test declaration");
        if origin == PackageOrigin::Builder {
            registry
                .register_official_scalar_function(
                    OfficialBinding(()),
                    package,
                    None,
                    scalar_definition(
                        "wasm_second",
                        vec![numeric_parameter(), numeric_parameter()],
                        None,
                        ORDINARY_TOTAL,
                    ),
                    vec![NumericFamily::Integer],
                    vec![ScalarBindingMapping {
                        arguments: vec![I32],
                        js: None,
                        wasm: Some(ScalarWasmProjection {
                            argument: 1,
                            version: ADAPTER_VERSION,
                        }),
                    }],
                )
                .expect("the Wasm-only projection has no JS dependency");
        }
        registry
            .register_official_scalar_function(
                OfficialBinding(()),
                package,
                None,
                scalar_definition(
                    "try_value",
                    vec![
                        ExternalAbiType::Bool.into(),
                        ExternalAbiType::Fixed(FixedScalar::I32).into(),
                        numeric_parameter(),
                    ],
                    Some(ExternalSignatureType::BuiltinError),
                    ORDINARY_FALLIBLE,
                ),
                vec![NumericFamily::Integer],
                vec![
                    ScalarBindingMapping {
                        arguments: vec![I32],
                        js: Some(js_adapter(ScalarJsAdapter::TryValue)),
                        wasm: None,
                    },
                    ScalarBindingMapping {
                        arguments: vec![I64],
                        js: Some(js_adapter(ScalarJsAdapter::CheckedValue)),
                        wasm: None,
                    },
                ],
            )
            .expect("compiler-owned try_value mappings match the test declaration");
    }
}

fn numeric_parameter() -> ExternalSignatureType {
    ExternalSignatureType::NumericParameter(0)
}

fn js_adapter(adapter: ScalarJsAdapter) -> ScalarJsImplementation {
    ScalarJsImplementation {
        adapter,
        version: ADAPTER_VERSION,
    }
}

fn scalar_definition(
    name: &str,
    inputs: Vec<ExternalSignatureType>,
    error: Option<ExternalSignatureType>,
    numeric_contract: ExternalNumericContract,
) -> ExternalFunctionDef {
    let selected_input = inputs.len() - 1;
    ExternalFunctionDef {
        name: name.to_owned(),
        parameters: inputs
            .into_iter()
            .map(|language_type| ExternalParameter {
                language_type,
                access_kind: ExternalAccessKind::Shared,
            })
            .collect(),
        return_contract: external_returns(
            vec![ExternalReturnSlot::alias_args(
                numeric_parameter(),
                vec![selected_input],
            )],
            error,
        ),
        const_eval: None,
        numeric_contract,
        suspension: ExternalSuspension::Never,
        lowerings: ExternalFunctionLowerings::default(),
    }
}
