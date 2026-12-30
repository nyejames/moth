//! `@core/collections` package registration.

use crate::compiler_frontend::builtins::{ByteOrder, CollectionBuiltinOp};
use crate::compiler_frontend::external_packages::{
    ExternalAbiType, ExternalAccessKind, ExternalFunctionDef, ExternalFunctionLowerings,
    ExternalJsLowering, ExternalNumericContract, ExternalPackageRegistry, ExternalParameter,
    ExternalReturnAlias, ExternalSignatureType, ExternalSuspension, ExternalSymbolPath,
    external_returns, external_success_returns,
};
use moth_lexical::numeric::fixed_scalar::FixedScalar;

/// The implicit package supplies erased access and alias metadata. The concrete
/// scalar and the `Error!` channel belong to the language rule, not a host ABI.
fn collection_definition(op: CollectionBuiltinOp) -> ExternalFunctionDef {
    let name = op.external_function_id().name();
    let rule = op.rule(
        &ExternalAbiType::Inferred,
        &ExternalAbiType::Fixed(FixedScalar::I32),
    );
    let mut parameters = Vec::with_capacity(1 + rule.arguments.len());
    parameters.push(ExternalParameter {
        language_type: ExternalSignatureType::Abi(ExternalAbiType::Inferred),
        access_kind: if op.requires_mutable_receiver() {
            ExternalAccessKind::Mutable
        } else {
            ExternalAccessKind::Shared
        },
    });
    for index in 0..rule.arguments.len() {
        let slot = rule
            .arguments
            .get(index)
            .expect("collection argument in range");
        parameters.push(ExternalParameter {
            language_type: ExternalSignatureType::Abi(slot.clone()),
            access_kind: ExternalAccessKind::Shared,
        });
    }
    // Only ordinary get lends an element. Remove keeps its existing erased
    // void ABI; its detached result is handled by collection transfer.
    let success = match (op, rule.success) {
        (CollectionBuiltinOp::Remove, _) | (_, None) => Vec::new(),
        (CollectionBuiltinOp::Get, Some(ty)) => {
            external_success_returns(ty.clone(), ExternalReturnAlias::AliasArgs(vec![0]))
        }
        (_, Some(ty)) => external_success_returns(ty.clone(), ExternalReturnAlias::Fresh),
    };
    ExternalFunctionDef {
        name: name.to_owned(),
        parameters,
        return_contract: external_returns(success, None),
        const_eval: None,
        numeric_contract: ExternalNumericContract::Unknown,
        suspension: ExternalSuspension::Never,
        lowerings: ExternalFunctionLowerings {
            // Byte-encoding helpers are compiler-owned JS runtime functions. Their exact
            // scalar, width and byte order reach the helper from typed HIR and its resolved
            // ExternalFunctionId, never from the erased host ABI.
            js: Some(ExternalJsLowering::RuntimeFunction(name.to_owned())),
        },
    }
}

pub fn register_core_collections_package(registry: &mut ExternalPackageRegistry) {
    use ByteOrder::{Big, Little};
    use CollectionBuiltinOp::{
        AppendProven, ByteGet, BytePushFixed, BytePushGrowable, ByteSet, Get, Length, PushFixed,
        PushGrowable, Remove, Set,
    };

    let package_id = registry
        .register_implicit_package(
            "@core/collections",
            crate::builder_surface::PackageOrigin::Core,
        )
        .expect("builtin package registration should not collide");
    for op in [
        Get,
        Set,
        PushGrowable,
        PushFixed,
        AppendProven,
        Remove,
        Length,
        ByteGet(Little),
        ByteGet(Big),
        ByteSet(Little),
        ByteSet(Big),
        BytePushGrowable(Little),
        BytePushGrowable(Big),
        BytePushFixed(Little),
        BytePushFixed(Big),
    ] {
        let id = op.external_function_id();
        registry
            .register_official_function(
                super::OfficialBinding(()),
                package_id,
                Some((id, ExternalSymbolPath::from_single(id.name()))),
                collection_definition(op),
            )
            .expect("builtin function registration should not collide");
    }
}
