//! Pre-lowering validation that a HIR module only references external functions supported by the
//! target backend.
//!
//! WHAT: validates the external calls selected by build-owned reachability and checks whether
//! the referenced functions have backend-specific lowering metadata.
//! WHY: backends should fail early with a structured user-facing diagnostic rather than
//! panicking or emitting a vague lowering error deep in backend code.

use crate::compiler_frontend::builtins::CollectionBuiltinOp;
use crate::compiler_frontend::compiler_messages::diagnostics::diagnostic_string_builder::DiagnosticStringBuilder;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets;
use crate::compiler_frontend::compiler_messages::{
    DiagnosticDraft, UnsupportedBackendFeatureReason,
};
use crate::compiler_frontend::external_packages::{ExternalFunctionId, ExternalPackageRegistry};
use crate::compiler_frontend::hir::reachability::{HirReachability, ReachableExternalCall};
use crate::compiler_frontend::module_compilation::ModuleExternalImport;

/// Backend target for external-package support validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendTarget {
    Js,
    Wasm,
}

impl BackendTarget {
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            BackendTarget::Js => "JavaScript",
            BackendTarget::Wasm => "Wasm",
        }
    }
}

/// Validate selected external calls against the chosen backend.
///
/// WHAT: consumes backend-neutral HIR reachability, then checks each reachable external call
/// against backend-specific lowering support.
/// WHY: moving this check before backend lowering lets us report a clear `Rule` error at the
/// reachable call site instead of a backend-internal `LirTransformation` or `WasmGeneration`
/// error. Unused source-backed package wrappers stay type-checked HIR, but they are not executable page
/// code and must not fail backend support validation.
pub(crate) fn validate_hir_external_package_support(
    reachability: &HirReachability,
    registry: &ExternalPackageRegistry,
    imports: &[ModuleExternalImport],
    target: BackendTarget,
    string_table: &mut DiagnosticStringBuilder,
) -> Result<(), DiagnosticDraft> {
    for call in &reachability.reachable_external_calls {
        // Byte operations are not ordinary collection operations even on the same layout.
        // Their own adapter must be available on the selected target.
        if CollectionBuiltinOp::from_external_function_id(call.function_id)
            .is_some_and(CollectionBuiltinOp::is_byte_encoding)
        {
            if !has_backend_lowering(registry, call.function_id, &target) {
                return Err(types_borrows_targets::unsupported_backend_feature(
                    string_table.intern(target.as_str()),
                    UnsupportedBackendFeatureReason::ByteEncoding,
                    call.span,
                ));
            }
            continue;
        }

        // Compiler-generated collection calls are checked against Wasm's receiver layouts.
        if target == BackendTarget::Wasm
            && (call.generated_collection_call
                || super::wasm::support::classify_text_call(
                    call.function_id,
                    call.first_operand_type,
                )
                .is_some())
        {
            continue;
        }
        if !has_backend_lowering(registry, call.function_id, &target) {
            let diagnostic = unsupported_external_function_diagnostic(
                registry,
                imports,
                call,
                &target,
                string_table,
            );

            return Err(diagnostic);
        }
    }

    Ok(())
}

fn has_backend_lowering(
    registry: &ExternalPackageRegistry,
    id: ExternalFunctionId,
    target: &BackendTarget,
) -> bool {
    match target {
        BackendTarget::Js => registry
            .get_function_by_id(id)
            .and_then(|def| def.lowerings.js.as_ref())
            .is_some_and(|lowering| {
                matches!(
                    lowering,
                    crate::compiler_frontend::external_packages::ExternalJsLowering::RuntimeFunction(_)
                        | crate::compiler_frontend::external_packages::ExternalJsLowering::InlineExpression(_)
                        | crate::compiler_frontend::external_packages::ExternalJsLowering::ExternalModuleExport { .. }
                )
            }),
        BackendTarget::Wasm => registry.wasm_scalar_projection(id).is_some(),
    }
}

fn unsupported_external_function_diagnostic(
    registry: &ExternalPackageRegistry,
    imports: &[ModuleExternalImport],
    call: &ReachableExternalCall,
    target: &BackendTarget,
    string_table: &mut DiagnosticStringBuilder,
) -> DiagnosticDraft {
    let function_name = registry
        .resolve_function_symbol_path(call.function_id)
        .map(|path| path.display_text())
        .or_else(|| {
            registry
                .get_function_by_id(call.function_id)
                .map(|def| def.name.clone())
        })
        .unwrap_or_else(|| call.function_id.name().to_owned());

    let package_path = registry.resolve_function_package(call.function_id);

    // The provider's byte ranges belong to its own boundary, not the Moth call's source
    // database. Use its retained portable location rather than inventing a local SourceId.
    let wat_site = registry.resolve_function_package_id(call.function_id).and_then(|package| {
        let module = imports.iter().find(|import| import.package_id == package)?.runtime_asset.as_ref()?.wasm.as_ref()?;
        let crate::compiler_frontend::external_packages::ExternalJsLowering::ExternalModuleExport { export_name } =
            registry.get_function_by_id(call.function_id)?.lowerings.js.as_ref()? else { return None; };
        let site = module.export_site(export_name)?;
        Some(string_table.intern(&format!("{}:{}:{}",module.logical_source_path.as_str(),site.line,site.column)))
    });

    let result_contract = if let ExternalFunctionId::NumericInstance(instance) = call.function_id {
        let fallible = registry
            .get_function_by_id(call.function_id)
            .expect("registered numeric function")
            .is_fallible();
        let scalar = instance.scalar();
        Some(string_table.intern(&format!(
            "{scalar}{}",
            if fallible { ", Error!" } else { "" }
        )))
    } else {
        None
    };

    use types_borrows_targets::ExternalTarget;
    let target = match (target, wat_site) {
        (BackendTarget::Wasm, Some(_)) => ExternalTarget::HostedWat,
        (BackendTarget::Wasm, None) => ExternalTarget::Wasm,
        (BackendTarget::Js, _) => ExternalTarget::JavaScript,
    };
    types_borrows_targets::unsupported_external_function(
        string_table.intern(&function_name),
        wat_site.or_else(|| package_path.map(|path| string_table.intern(path))),
        target,
        result_contract,
        call.span,
    )
}
