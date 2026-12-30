//! Referenced export collection for HTML JS glue.
//!
//! WHAT: identifies which externally-referenced functions use `ExternalModuleExport` lowering
//!       and produces deterministic, sorted metadata for glue generation.
//! WHY: the JS backend may reference many external functions, but only module exports need
//!      generated glue wrappers.

use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::external_packages::{
    ExternalFunctionId, ExternalJsLowering, ExternalPackageId, ExternalPackageRegistry,
    ExternalSignatureType,
};
use crate::compiler_frontend::module_compilation::{Module, ModuleExternalImport};
use crate::compiler_frontend::utilities::portable_path_display::portable_path_text;
use std::collections::HashSet;

/// Return metadata about one referenced external module export.
///
/// WHAT: selects the generated wrapper shape together with the slots that shape needs.
/// WHY: `Never` and ordinary completion are mutually exclusive, so keeping the ordinary
///      return slots and fallibility beside a boolean would allow mixed states that no registry
///      can produce.
pub(super) enum ReferencedExportReturn {
    Returns {
        return_types: Vec<ExternalSignatureType>,
        is_fallible: bool,
    },
    Never,
}

/// Metadata about one referenced external module export.
pub(super) struct ReferencedExport {
    pub(super) function_id: ExternalFunctionId,
    pub(super) package_id: ExternalPackageId,
    pub(super) export_name: String,
    pub(super) raw_import_name: String,
    pub(super) parameter_types: Vec<ExternalSignatureType>,
    pub(super) return_contract: ReferencedExportReturn,
}

/// Checks selected JS inputs and collects only exports needing module wrappers.
pub(super) fn collect_referenced_exports(
    module: &Module,
    external_imports: &[ModuleExternalImport],
    referenced_external_functions: &HashSet<ExternalFunctionId>,
    registry: &ExternalPackageRegistry,
    required_packages: &mut HashSet<ExternalPackageId>,
) -> Result<Vec<ReferencedExport>, InfrastructureFailure> {
    let mut exports = Vec::new();
    // Validate in emission order so corrupt inputs also produce deterministic failures.
    let mut ordered_function_ids: Vec<_> = referenced_external_functions.iter().collect();
    ordered_function_ids
        .sort_by_cached_key(|function_id| external_function_sort_key(**function_id));

    for function_id in ordered_function_ids {
        let function_def = registry.get_function_by_id(*function_id).ok_or_else(|| {
            selected_export_error(
                module,
                registry,
                *function_id,
                "referenced external function has no definition in the supplied registry",
            )
        })?;
        let lowering = function_def.lowerings.js.as_ref().ok_or_else(|| {
            selected_export_error(
                module,
                registry,
                *function_id,
                "referenced external function has no applicable JavaScript lowering",
            )
        })?;
        let ExternalJsLowering::ExternalModuleExport { export_name } = lowering else {
            if !external_imports.is_empty()
                && let Some(id) = registry.resolve_function_package_id(*function_id)
            {
                required_packages.insert(id);
            }
            continue;
        };
        let package_id = registry
            .resolve_function_package_id(*function_id)
            .ok_or_else(|| {
                selected_export_error(
                    module,
                    registry,
                    *function_id,
                    "selected external module export has no owning package identity",
                )
            })?;
        required_packages.insert(package_id);
        registry.get_package_by_id(package_id).ok_or_else(|| {
            selected_export_error(
                module,
                registry,
                *function_id,
                "selected external module export has no package definition",
            )
        })?;

        // Canonical collection owns metadata compatibility. Module exports need their emitted
        // asset, while inline and runtime helpers remain asset-free.
        let candidate = external_imports
            .iter()
            .find(|candidate| candidate.package_id == package_id)
            .ok_or_else(|| {
                selected_export_error(
                    module,
                    registry,
                    *function_id,
                    "selected external module export has no matching entry runtime-import candidate",
                )
            })?;
        let asset = candidate.runtime_asset.as_ref().ok_or_else(|| {
            selected_export_error(
                module,
                registry,
                *function_id,
                "matching entry runtime-import candidate has no runtime asset",
            )
        })?;
        match asset.asset_kind.as_str() {
            "js" => {}
            "wasm" if asset.wasm.is_some() => {}
            "wasm" => {
                return Err(selected_export_error(
                    module,
                    registry,
                    *function_id,
                    "matching entry runtime-import candidate has no prepared Wasm asset",
                ));
            }
            kind => {
                return Err(selected_export_error(
                    module,
                    registry,
                    *function_id,
                    &format!(
                        "matching entry runtime-import candidate has asset kind '{kind}', expected 'js' or 'wasm'"
                    ),
                ));
            }
        }

        // A Never binding has no ordinary success or error channel. Collecting it here keeps the
        // external import and glue wrapper; the generated wrapper throws if the raw export
        // returns instead of exposing a foreign result.
        let return_contract = match function_def.return_contract.ordinary() {
            Some(returns) => ReferencedExportReturn::Returns {
                return_types: returns
                    .success
                    .iter()
                    .map(|slot| slot.value_type.clone())
                    .collect(),
                is_fallible: returns.error.is_some(),
            },
            None => ReferencedExportReturn::Never,
        };
        exports.push(ReferencedExport {
            function_id: *function_id,
            package_id,
            export_name: export_name.clone(),
            raw_import_name: raw_export_import_name(*function_id),
            parameter_types: function_def
                .parameters
                .iter()
                .map(|parameter| parameter.language_type.clone())
                .collect(),
            return_contract,
        });
    }

    Ok(exports)
}

/// Render bounded detail while the selected IDs are still paired with their registry.
fn selected_export_error(
    module: &Module,
    registry: &ExternalPackageRegistry,
    function_id: ExternalFunctionId,
    reason: &str,
) -> InfrastructureFailure {
    let function_name = registry
        .get_function_by_id(function_id)
        .map(|function| function.name.as_str())
        .unwrap_or("<unknown>");
    let export_name = match registry
        .get_function_by_id(function_id)
        .and_then(|function| function.lowerings.js.as_ref())
    {
        Some(ExternalJsLowering::ExternalModuleExport { export_name }) => export_name.as_str(),
        _ => "<unavailable>",
    };
    let package_path = registry
        .resolve_function_package(function_id)
        .unwrap_or("<unknown>");
    let package_id = registry.resolve_function_package_id(function_id);

    InfrastructureFailure::internal(
        CompilerStage::ProjectBuildAssembly,
        format!(
            "HTML JS glue preparation: validated runtime metadata is inconsistent for entry module '{}': \
         Moth function '{function_name}' ({function_id:?}), JS export '{export_name}', \
         package '{package_path}' ({package_id:?}): {reason}.",
            module.metadata.entry.as_ref().map_or_else(
                || "<entryless>".to_owned(),
                |entry| { portable_path_text(&entry.entry_point) }
            )
        ),
    )
}

/// Produces a stable local import alias for a raw external export.
pub(super) fn raw_export_import_name(id: ExternalFunctionId) -> String {
    match id {
        ExternalFunctionId::Synthetic(n) => format!("__moth_external_fn{n}"),
        other => format!("__moth_external_{}", other.name()),
    }
}

/// Deterministic sort key for stable glue output ordering.
pub(super) fn external_function_sort_key(id: ExternalFunctionId) -> String {
    match id {
        ExternalFunctionId::Synthetic(n) => format!("synthetic:{n:010}"),
        other => format!("builtin:{}", other.name()),
    }
}
