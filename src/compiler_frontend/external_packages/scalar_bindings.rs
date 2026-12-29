//! Admission and stable facts for compiler-authored scalar binding declarations and adapters.
//!
//! Mapping rows are checked against the substituted signature before the registry publishes
//! any local IDs. Numeric families and semantic scale identities remain frontend facts.

use super::{
    ExternalAbiType, ExternalAccessKind, ExternalFunctionDef, ExternalFunctionReturnContract,
    ExternalJsLowering, ExternalNumericContract, ExternalReturnAlias, ExternalReturnSlot,
    ExternalSignatureType, ExternalSuspension, TrustedExternalNumericContract,
};
use crate::compiler_frontend::datatypes::generic_parameters::NumericFamily;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use moth_lexical::numeric::fixed_scalar::FixedScalar;

/// Version implemented by the closed JS and Wasm adapter set in this compiler.
pub(crate) const SCALAR_ADAPTER_VERSION: u32 = 1;

/// Declaration semantics shared by every instance, including unsupported tuples. Target
/// mappings and versions are absent from source interface equality. As for ordinary functions,
/// the enclosing symbol category records numeric and suspension evidence.
#[derive(Debug, PartialEq, Eq, Hash)]
pub(crate) struct ScalarBindingContract {
    pub(super) limits: Box<[NumericFamily]>,
    parameters: Box<[(ExternalSignatureType, ExternalAccessKind)]>,
    success: Box<[ExternalReturnSlot]>,
    error: Option<ExternalSignatureType>,
}

/// One exact tuple, with independent availability for each target.
#[derive(Debug)]
pub(crate) struct ScalarBindingMapping {
    pub(crate) arguments: Vec<NumericScalar>,
    pub(crate) js: Option<ScalarJsImplementation>,
    pub(crate) wasm: Option<ScalarWasmProjection>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ScalarBindingTarget {
    Js,
    Wasm,
}

/// Adapter half of physical compatibility. Pair with the canonical semantic instance identity
/// when matching compiled work across registries; neither half uses local IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ScalarPhysicalIdentity {
    Js(ScalarJsImplementation),
    Wasm(ScalarWasmProjection),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ScalarJsImplementation {
    pub(crate) adapter: ScalarJsAdapter,
    pub(crate) version: u32,
}

impl ScalarJsImplementation {
    fn lowering(self) -> ExternalJsLowering {
        ExternalJsLowering::RuntimeFunction(self.adapter.runtime_helper().to_owned())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ScalarJsAdapter {
    Second,
    TryValue,
    CheckedValue,
}

impl ScalarJsAdapter {
    pub(crate) const fn runtime_helper(self) -> &'static str {
        match self {
            Self::Second => "__moth_scalar_second",
            Self::TryValue => "__moth_scalar_try_value",
            Self::CheckedValue => "__moth_scalar_checked_value",
        }
    }

    pub(super) fn owns_runtime_helper(name: &str) -> bool {
        [Self::Second, Self::TryValue, Self::CheckedValue]
            .iter()
            .any(|adapter| adapter.runtime_helper() == name)
    }

    fn supports(self, function: &ExternalFunctionDef) -> bool {
        match self {
            Self::Second => {
                function.parameters.len() == 2
                    && !function.is_fallible()
                    && projects_argument(function, 1)
            }
            Self::TryValue => supports_fallible_projection(function, FixedScalar::I32),
            Self::CheckedValue => {
                supports_fallible_projection(function, FixedScalar::I64)
                    && !matches!(function.numeric_contract, ExternalNumericContract::Trusted(contract) if !contract.may_fail)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ScalarWasmProjection {
    pub(crate) argument: usize,
    pub(crate) version: u32,
}

impl ScalarBindingContract {
    pub(super) fn admit(
        function: &mut ExternalFunctionDef,
        limits: Vec<NumericFamily>,
    ) -> Result<Self, &'static str> {
        if function.const_eval.is_some() || function.lowerings.js.is_some() {
            return Err("must specify implementations only through its scalar mapping rows");
        }
        if limits.is_empty() {
            return Err("has no linked numeric parameter limits");
        }
        let ExternalFunctionReturnContract::Returns { success, error } =
            &mut function.return_contract
        else {
            return Err("must declare ordinary scalar success and error channels");
        };
        if error
            .as_ref()
            .is_some_and(|error| *error != ExternalSignatureType::BuiltinError)
        {
            return Err("must use built-in Error for its error channel");
        }
        if matches!(function.numeric_contract, ExternalNumericContract::Trusted(contract) if contract.may_fail)
            && error.is_none()
        {
            return Err("must declare an Error channel to certify may_fail");
        }

        let mut used = vec![false; limits.len()];
        for parameter in &function.parameters {
            if parameter.access_kind != ExternalAccessKind::Shared {
                return Err("must use shared scalar input slots");
            }
            validate_slot(&parameter.language_type, &mut used)?;
        }
        for slot in success.iter_mut() {
            validate_slot(&slot.value_type, &mut used)?;
            if let ExternalReturnAlias::AliasArgs(arguments) = &mut slot.alias {
                if arguments.is_empty()
                    || arguments.iter().any(|&argument| {
                        !function
                            .parameters
                            .get(argument)
                            .is_some_and(|parameter| parameter.language_type == slot.value_type)
                    })
                {
                    return Err("must alias declared inputs with the same scalar relationship");
                }
                // Provenance is a set, so authored argument ordering is not an identity change.
                arguments.sort_unstable();
                arguments.dedup();
            }
        }
        if used.contains(&false) {
            return Err("declares an unused numeric parameter limit");
        }

        Ok(Self {
            limits: limits.into_boxed_slice(),
            parameters: function
                .parameters
                .iter()
                .map(|parameter| (parameter.language_type.clone(), parameter.access_kind))
                .collect(),
            success: success.clone().into_boxed_slice(),
            error: error.clone(),
        })
    }

    /// Produce a fully concrete semantic signature even when no adapter is available.
    pub(super) fn substitute(
        function: &ExternalFunctionDef,
        arguments: &[NumericScalar],
    ) -> ExternalFunctionDef {
        let mut concrete = function.clone();
        for input in &mut concrete.parameters {
            substitute(&mut input.language_type, arguments);
        }
        let ExternalFunctionReturnContract::Returns { success, .. } = &mut concrete.return_contract
        else {
            unreachable!("admitted scalar declaration has ordinary return channels")
        };
        for slot in success {
            substitute(&mut slot.value_type, arguments);
        }
        concrete
    }

    pub(super) fn instantiate(
        &self,
        function: &ExternalFunctionDef,
        row: &ScalarBindingMapping,
    ) -> Result<ExternalFunctionDef, &'static str> {
        if row.arguments.len() != self.limits.len() {
            return Err("has the wrong numeric tuple arity");
        }
        if self
            .limits
            .iter()
            .zip(&row.arguments)
            .any(|(family, scalar)| !family.contains(*scalar))
        {
            return Err("has a numeric tuple member outside its declared limit");
        }
        if row.js.is_none() && row.wasm.is_none() {
            return Err("has no target implementation");
        }

        let mut concrete = Self::substitute(function, &row.arguments);

        if let Some(js) = row.js {
            if js.version != SCALAR_ADAPTER_VERSION {
                return Err("has an invalid JavaScript adapter version");
            }
            if !js.adapter.supports(&concrete) {
                return Err(
                    "has a JavaScript adapter incompatible with the substituted signature and return facts",
                );
            }
            concrete.lowerings.js = Some(js.lowering());
        }
        if let Some(wasm) = row.wasm {
            if wasm.version != SCALAR_ADAPTER_VERSION {
                return Err("has an invalid Wasm adapter version");
            }
            // A conservative alias set can admit either argument. It cannot make
            // physically different projections of the same tuple equivalent.
            if row
                .js
                .is_some_and(|js| js.adapter == ScalarJsAdapter::Second)
                && wasm.argument != 1
            {
                return Err("has target adapters that disagree about the projected argument");
            }
            if !supports_wasm_projection(&concrete, wasm.argument) {
                return Err("has a Wasm projection that is not a shared infallible I32 projection");
            }
        }
        Ok(concrete)
    }
}

/// The ordinary host profile must not admit these types even when nested or copied from
/// official definitions. Check membership without consulting a lowering or the package path.
pub(super) fn is_privileged_scalar_type(mut slot: &ExternalSignatureType) -> bool {
    while let ExternalSignatureType::Optional(inner) = slot {
        slot = inner;
    }
    matches!(
        slot,
        ExternalSignatureType::NumericParameter(_) | ExternalSignatureType::Decimal(_)
    )
}

fn validate_slot(slot: &ExternalSignatureType, used: &mut [bool]) -> Result<(), &'static str> {
    match slot {
        ExternalSignatureType::NumericParameter(index) => {
            let Some(used) = used.get_mut(*index as usize) else {
                return Err("references an undeclared numeric parameter slot");
            };
            *used = true;
        }
        ExternalSignatureType::Abi(ExternalAbiType::Fixed(scalar))
            if NumericFamily::Numeric.contains(NumericScalar::Fixed(*scalar)) => {}
        ExternalSignatureType::Abi(ExternalAbiType::Bool) | ExternalSignatureType::Decimal(_) => {}
        _ => return Err("must use only fixed numeric, Bool or linked numeric scalar slots"),
    }
    Ok(())
}

fn substitute(slot: &mut ExternalSignatureType, arguments: &[NumericScalar]) {
    if let ExternalSignatureType::NumericParameter(index) = slot {
        // Admission bounds every slot index and mapping validation checks the tuple arity.
        *slot = match arguments[*index as usize] {
            NumericScalar::Fixed(scalar) => ExternalAbiType::Fixed(scalar).into(),
            NumericScalar::Number(scale) => ExternalSignatureType::Decimal(scale),
        };
    }
}

fn projects_argument(function: &ExternalFunctionDef, argument: usize) -> bool {
    let Some(parameter) = function.parameters.get(argument) else {
        return false;
    };
    let [success] = function.hir_return_sources() else {
        return false;
    };
    success.value_type == parameter.language_type
        && matches!(&success.alias, ExternalReturnAlias::AliasArgs(indices) if indices.contains(&argument))
}

fn supports_fallible_projection(function: &ExternalFunctionDef, scalar: FixedScalar) -> bool {
    let [flag, code, value] = function.parameters.as_slice() else {
        return false;
    };
    function.is_fallible()
        && flag.language_type == ExternalAbiType::Bool.into()
        && code.language_type == ExternalAbiType::Fixed(FixedScalar::I32).into()
        && value.language_type == ExternalAbiType::Fixed(scalar).into()
        && projects_argument(function, 2)
}

fn supports_wasm_projection(function: &ExternalFunctionDef, argument: usize) -> bool {
    !function.is_fallible()
        && function.numeric_contract
            == ExternalNumericContract::Trusted(TrustedExternalNumericContract {
                uses_fast_semantics: false,
                may_trap: false,
                may_fail: false,
            })
        && function.suspension == ExternalSuspension::Never
        && function.parameters.iter().all(|parameter| {
            parameter.language_type == ExternalAbiType::Fixed(FixedScalar::I32).into()
        })
        && projects_argument(function, argument)
}
