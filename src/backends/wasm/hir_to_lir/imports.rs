//! Host import planning for HIR -> LIR lowering.

use crate::backends::wasm::hir_to_lir::context::WasmLirLoweringContext;
use crate::backends::wasm::lir::linkage::{WasmImport, WasmImportKind};
use crate::backends::wasm::lir::types::{WasmAbiType, WasmImportId, WasmLirSignature};
use crate::backends::wasm::runtime::imports::WasmHostFunction;
use crate::backends::wasm::support::classify_text_call;
use crate::compiler_frontend::compiler_messages::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::external_packages::{CallTarget, ExternalFunctionId};
use crate::compiler_frontend::hir::ids::BlockId;
use crate::compiler_frontend::hir::statements::HirStatementKind;
use crate::compiler_frontend::hir::terminators::{HirAssertionMessageEvaluation, HirTerminator};
use rustc_hash::FxHashSet;

pub(crate) fn register_required_host_imports(
    context: &mut WasmLirLoweringContext<'_>,
    reachable_blocks: Option<&FxHashSet<BlockId>>,
) -> Result<(), InfrastructureFailure> {
    // WHAT: scan emitted HIR for host calls and assertion failure terminators.
    // WHY: deterministic import-id assignment for the whole module.
    for block in &context.hir_module.blocks {
        if let Some(reachable_blocks) = reachable_blocks
            && !reachable_blocks.contains(&block.id)
        {
            continue;
        }

        for statement in &block.statements {
            if let HirStatementKind::Call {
                target: CallTarget::External(id),
                args,
                ..
            } = &statement.kind
            {
                if context
                    .request
                    .external_package_registry
                    .wasm_scalar_projection(*id)
                    .is_some()
                {
                    continue;
                }
                let expressions = &context.hir_module.expressions;
                let receiver_type = expressions
                    .values(*args)
                    .first()
                    .map(|id| expressions.expression(*id).ty);
                if classify_text_call(*id, receiver_type).is_some() {
                    continue;
                }
                return Err(unsupported_external_call(context, *id));
            }
        }

        if matches!(
            block.terminator,
            HirTerminator::AssertFailure {
                message_evaluation: HirAssertionMessageEvaluation::Default
                    | HirAssertionMessageEvaluation::Folded,
                ..
            }
        ) {
            ensure_host_import(context, WasmHostFunction::AssertionFailed);
        }
    }

    Ok(())
}

/// Produces the direct-lowering failure when external target validation is bypassed.
pub(crate) fn unsupported_external_call(
    context: &WasmLirLoweringContext<'_>,
    id: ExternalFunctionId,
) -> InfrastructureFailure {
    let function_name = context
        .request
        .external_package_registry
        .get_function_by_id(id)
        .map(|function| function.name.clone())
        .unwrap_or_else(|| id.name().to_owned());
    InfrastructureFailure::lir_transformation(format!(
        "Wasm backend does not yet support host function '{function_name}'"
    ))
}

pub(crate) fn ensure_host_import(
    context: &mut WasmLirLoweringContext<'_>,
    function: WasmHostFunction,
) -> WasmImportId {
    // Idempotent insert: same host function always maps to same import id.
    if let Some(import_id) = context.host_imports.get(&function).copied() {
        return import_id;
    }

    let import_id = WasmImportId(context.lir_module.imports.len() as u32);
    context.host_imports.insert(function, import_id);

    // WHAT: import signature is determined by the host function identity.
    // WHY: each host function has a fixed ABI contract.
    let signature = host_function_signature(function);
    context.lir_module.imports.push(WasmImport {
        id: import_id,
        module_name: function.module_name().to_owned(),
        item_name: function.item_name().to_owned(),
        kind: WasmImportKind::Function(signature),
    });

    import_id
}

fn host_function_signature(function: WasmHostFunction) -> WasmLirSignature {
    // WHAT: canonical ABI signature for each supported host function.
    // WHY: keeps import registration and signature assignment in one explicit place.
    match function {
        WasmHostFunction::AssertionFailed => WasmLirSignature {
            params: vec![WasmAbiType::Handle],
            results: vec![],
        },
    }
}
