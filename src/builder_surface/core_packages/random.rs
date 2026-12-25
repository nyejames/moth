//! `@core/random` package registration.
//!
//! WHAT: registers a minimal random-number surface for builders that opt into it.
//! WHY: this proves optional core external packages can grow without making the compiler
//! assume every builder supports them.

use crate::compiler_frontend::external_packages::ExternalPackageRegistry;
use crate::compiler_frontend::external_packages::external_returns;
use crate::compiler_frontend::external_packages::{
    ExternalAbiType, ExternalAccessKind, ExternalReturnAlias, ExternalSignatureType,
};
use crate::compiler_frontend::external_packages::{
    ExternalFunctionLowerings, ExternalFunctionSpec, ExternalJsLowering, ExternalParameter,
    ExternalSuspension, external_success_returns, trusted_numeric_contract,
};
use moth_lexical::numeric::fixed_scalar::FixedScalar;

pub fn register_core_random_package(registry: &mut ExternalPackageRegistry) {
    let package_id = registry
        .register_package("@core/random", crate::builder_surface::PackageOrigin::Core)
        .expect("builtin package registration should not collide");

    registry
        .register_external_function(
            package_id,
            ExternalFunctionSpec {
                name: "random_float".to_owned(),
                parameters: Vec::new(),
                return_contract: external_returns(
                    external_success_returns(
                        ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::F64)),
                        ExternalReturnAlias::Fresh,
                    ),
                    None,
                ),
                const_eval: None,
                // `Math.random` returns a binary64 value without selecting fast arithmetic,
                // raising a Moth trap or returning an error.
                numeric_contract: trusted_numeric_contract(false, false, false),
                suspension: ExternalSuspension::Never,
                lowerings: ExternalFunctionLowerings {
                    js: Some(ExternalJsLowering::RuntimeFunction(
                        "__moth_random_float".to_owned(),
                    )),
                },
            },
        )
        .expect("builtin random_float registration should not collide");

    let int_param = ExternalParameter {
        language_type: ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::I32)),
        access_kind: ExternalAccessKind::Shared,
    };

    registry
        .register_external_function(
            package_id,
            ExternalFunctionSpec {
                name: "random_int".to_owned(),
                parameters: vec![int_param.clone(), int_param],
                return_contract: external_returns(
                    external_success_returns(
                        ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::I32)),
                        ExternalReturnAlias::Fresh,
                    ),
                    None,
                ),
                const_eval: None,
                // The helper swaps reversed bounds, short-circuits equal bounds and maps
                // `Math.random` into the inclusive I32 range with `Math.floor`. That arithmetic
                // is total for I32 bounds and has no error channel.
                numeric_contract: trusted_numeric_contract(false, false, false),
                suspension: ExternalSuspension::Never,
                lowerings: ExternalFunctionLowerings {
                    js: Some(ExternalJsLowering::RuntimeFunction(
                        "__moth_random_int".to_owned(),
                    )),
                },
            },
        )
        .expect("builtin random_int registration should not collide");
}
