//! Per-function lowering for HIR -> Wasm LIR.

use crate::backends::wasm::hir_to_lir::context::{
    WasmFunctionLoweringContext, WasmLirLoweringContext, lower_type_to_abi,
};
use crate::backends::wasm::hir_to_lir::ownership::insert_advisory_drops;
use crate::backends::wasm::hir_to_lir::stmt::lower_statement;
use crate::backends::wasm::hir_to_lir::terminator::lower_terminator;
use crate::backends::wasm::lir::function::{WasmLirFunction, WasmLirFunctionOrigin};
use crate::backends::wasm::lir::instructions::{WasmLirStmt, WasmLirTerminator};
use crate::backends::wasm::lir::types::{WasmAbiType, WasmLirSignature, WasmLocalRole};
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::hir::functions::{HirFunction, HirFunctionOrigin};
use crate::compiler_frontend::hir::ids::{BlockId, FunctionId, LocalId};
use crate::compiler_frontend::hir::statements::HirStatementKind;
use rustc_hash::{FxHashMap, FxHashSet};

pub(crate) fn lower_function(
    module_context: &mut WasmLirLoweringContext<'_>,
    hir_function: &HirFunction,
    selected_blocks: Option<&[BlockId]>,
) -> Result<WasmLirFunction, InfrastructureFailure> {
    // WHAT: resolve stable function id assigned during module pre-pass.
    // WHY: preserves deterministic cross-function references.
    let Some(lir_id) = module_context.function_map.get(&hir_function.id).copied() else {
        crate::compiler_bug!(
            CompilerStage::BackendLowering,
            "Wasm lowering missing stable function id for {:?}",
            hir_function.id
        );
    };

    // WHAT: map HIR classification to LIR function origin metadata.
    // WHY: builders/backends need explicit semantic role information.
    let origin = map_function_origin(
        module_context
            .hir_module
            .function_origins
            .get(&hir_function.id)
            .copied()
            .ok_or_else(|| {
                InfrastructureFailure::lir_transformation(format!(
                    "Wasm lowering missing function origin for {:?}",
                    hir_function.id
                ))
            })?,
    );
    // Selected HTML-Wasm lowering consumes the already validated build-owned CFG assignment.
    // Standalone all-function lowering retains local discovery because it has no link plan.
    let reachable_blocks = match selected_blocks {
        Some(blocks) => blocks.to_vec(),
        None => collect_reachable_blocks(module_context, hir_function)?,
    };
    let signature = lower_function_signature(module_context, hir_function, &reachable_blocks)?;
    let mut function_context = WasmFunctionLoweringContext::new(
        module_context,
        hir_function,
        lir_id,
        build_debug_name(module_context, hir_function),
        origin,
        signature,
    );

    let local_type_map = collect_local_type_map(
        function_context.module_context,
        &reachable_blocks,
        hir_function.id,
    )?;
    let mut capture_loads = alloc_function_locals(&mut function_context, &local_type_map);
    for block_id in &reachable_blocks {
        function_context.alloc_block(*block_id);
    }

    for block_id in &reachable_blocks {
        // Clone block snapshot so we can mutably borrow function context while lowering.
        let hir_block =
            block_by_id_or_error(function_context.module_context, *block_id, hir_function.id)?
                .clone();

        let mut lowered_statements = if *block_id == hir_function.entry {
            std::mem::take(&mut capture_loads)
        } else {
            Vec::new()
        };
        let mut loop_step_trap = false;
        for statement in &hir_block.statements {
            if let HirStatementKind::LoopStepFailure { .. } = &statement.kind {
                // Recoverable loop-step failures are Invoke terminators and are target-gated.
                // This statement is the unconditional trap producer: ordinary delivery traps and
                // fast delivery is fatal.
                loop_step_trap = true;
                break;
            }
            lower_statement(&mut function_context, statement, &mut lowered_statements)?;
        }

        // WHAT: materialize borrow checker advisory drop points.
        // WHY: ownership remains optimization-only, but LIR still records possible drop sites for
        // ownership-aware runtime lowering.
        insert_advisory_drops(&function_context, *block_id, &mut lowered_statements);
        let lowered_terminator = if loop_step_trap {
            WasmLirTerminator::Trap
        } else {
            lower_terminator(
                &mut function_context,
                &hir_block.terminator,
                &mut lowered_statements,
            )?
        };

        let Some(lir_block) = function_context.block_mut(*block_id) else {
            crate::compiler_bug!(
                CompilerStage::BackendLowering,
                "Wasm lowering could not resolve lowered block mapping for {block_id:?}"
            );
        };
        lir_block.statements = lowered_statements;
        lir_block.terminator = lowered_terminator;
    }

    Ok(function_context.lir_function)
}

fn lower_function_signature(
    context: &WasmLirLoweringContext<'_>,
    function: &HirFunction,
    reachable_blocks: &[BlockId],
) -> Result<WasmLirSignature, InfrastructureFailure> {
    let local_type_map = collect_local_type_map(context, reachable_blocks, function.id)?;

    let (captures, inputs) = split_captures(context, function);
    let mut params = Vec::with_capacity(inputs.len() + 1);
    if captures.is_some() {
        params.push(WasmAbiType::Handle);
    }
    for local_id in inputs {
        let Some(type_id) = local_type_map.get(local_id).copied() else {
            return Err(InfrastructureFailure::lir_transformation(format!(
                "Wasm lowering could not resolve parameter type for local {:?} in function {:?}",
                local_id, function.id
            )));
        };
        params.push(lower_type_to_abi(context, type_id));
    }

    let results = match &function.return_contract {
        crate::compiler_frontend::hir::functions::HirFunctionReturnContract::Never => Vec::new(),
        crate::compiler_frontend::hir::functions::HirFunctionReturnContract::Returns(returns) => {
            returns
                .success()
                .iter()
                .map(|type_id| lower_type_to_abi(context, *type_id))
                .collect()
        }
    };

    Ok(WasmLirSignature { params, results })
}

/// Splits a closure body's captures from its inputs. Other functions have no captures.
///
/// WHY: a closure's body is only called through a callback, so it takes the callback in place of
///      its captures and reads them from there.
fn split_captures<'function>(
    context: &WasmLirLoweringContext<'_>,
    function: &'function HirFunction,
) -> (Option<&'function [LocalId]>, &'function [LocalId]) {
    match context.hir_module.function_origins.get(&function.id) {
        Some(HirFunctionOrigin::Closure { captures }) => {
            let (captures, inputs) = function.params.split_at(*captures as usize);
            (Some(captures), inputs)
        }
        _ => (None, &function.params),
    }
}

/// Allocates a function's locals and returns the loads that a closure's body starts with.
fn alloc_function_locals(
    context: &mut WasmFunctionLoweringContext<'_, '_>,
    local_type_map: &FxHashMap<LocalId, TypeId>,
) -> Vec<WasmLirStmt> {
    // WHAT: allocate parameter locals first.
    // WHY: stable argument ordering is required for call ABI correctness.
    let (captures, inputs) = split_captures(context.module_context, context.hir_function);
    let param_set = inputs.iter().copied().collect::<FxHashSet<_>>();
    let callback = captures.map(|captures| {
        let local = context.alloc_local(
            Some("callback".to_owned()),
            WasmAbiType::Handle,
            WasmLocalRole::Param,
        );
        (local, captures)
    });

    for param_local in inputs {
        let Some(type_id) = local_type_map.get(param_local).copied() else {
            crate::compiler_bug!(
                CompilerStage::BackendLowering,
                "Wasm lowering missing type for parameter local {param_local:?}"
            );
        };

        let abi_type = lower_type_to_abi(context.module_context, type_id);
        let lir_local = context.alloc_local(
            Some(format!("arg_{}", param_local.0)),
            abi_type,
            WasmLocalRole::Param,
        );
        context.local_map.insert(*param_local, lir_local);
    }

    // WHAT: allocate remaining user locals in sorted local-id order.
    // WHY: deterministic id assignment keeps test expectations and debug mappings reproducible.
    let mut remaining_locals = local_type_map.keys().copied().collect::<Vec<_>>();
    remaining_locals.sort_by_key(|local_id| local_id.0);

    for local_id in remaining_locals {
        if param_set.contains(&local_id) {
            continue;
        }

        let type_id = local_type_map[&local_id];
        let abi_type = lower_type_to_abi(context.module_context, type_id);
        let lir_local = context.alloc_local(
            Some(format!("local_{}", local_id.0)),
            abi_type,
            WasmLocalRole::UserLocal,
        );
        context.local_map.insert(local_id, lir_local);
    }

    let mut loads = Vec::new();
    if let Some((callback, captures)) = callback {
        for (index, capture) in captures.iter().enumerate() {
            loads.push(WasmLirStmt::LoadCapture {
                dst: context.local_map[capture],
                callback,
                index: index as u32,
            });
        }
    }
    loads
}

fn collect_local_type_map(
    context: &WasmLirLoweringContext<'_>,
    block_ids: &[BlockId],
    function_id: FunctionId,
) -> Result<FxHashMap<LocalId, TypeId>, InfrastructureFailure> {
    let mut map = FxHashMap::default();

    for block_id in block_ids {
        let block = block_by_id_or_error(context, *block_id, function_id)?;
        for local in &block.locals {
            map.entry(local.id).or_insert(local.ty);
        }
    }

    Ok(map)
}

fn collect_reachable_blocks(
    context: &WasmLirLoweringContext<'_>,
    function: &HirFunction,
) -> Result<Vec<BlockId>, InfrastructureFailure> {
    // WHAT: explicit CFG reachability walk.
    // WHY: avoids lowering dead blocks and keeps block-id mapping canonical.
    let mut block_ids = crate::compiler_frontend::hir::utils::collect_reachable_blocks(
        function.entry,
        |block_id, visit| {
            let block = block_by_id_or_error(context, block_id, function.id)?;
            crate::compiler_frontend::hir::utils::for_each_terminator_target(
                &block.terminator,
                visit,
            );
            Ok::<_, InfrastructureFailure>(())
        },
    )?;
    block_ids.sort_by_key(|id| id.0);
    Ok(block_ids)
}

fn block_by_id_or_error<'a>(
    context: &'a WasmLirLoweringContext<'_>,
    block_id: BlockId,
    function_id: FunctionId,
) -> Result<&'a crate::compiler_frontend::hir::blocks::HirBlock, InfrastructureFailure> {
    // Not `HirModule::block`: Wasm lowering also sees hand-built and variant modules whose block
    // ids are not yet compacted into index order, so resolve the exact id by scan.
    context
        .hir_module
        .blocks
        .iter()
        .find(|block| block.id == block_id)
        .ok_or_else(|| {
            InfrastructureFailure::lir_transformation(format!(
                "Wasm lowering could not resolve block {block_id:?} for function {function_id:?}",
            ))
        })
}

fn build_debug_name(
    module_context: &WasmLirLoweringContext<'_>,
    hir_function: &HirFunction,
) -> String {
    // WHAT: derive debug name from source path when available.
    // WHY: improves readability in debug output and name sections.
    if let Some(path) = module_context
        .hir_module
        .side_table
        .function_name_path(hir_function.id)
        && let Some(component) = module_context.path_table.component(path)
    {
        return format!(
            "fn_{}_{}",
            module_context.string_table.resolve(component),
            hir_function.id.0
        );
    }
    format!("fn_{}", hir_function.id.0)
}

fn map_function_origin(origin: HirFunctionOrigin) -> WasmLirFunctionOrigin {
    match origin {
        HirFunctionOrigin::Normal | HirFunctionOrigin::Closure { .. } => {
            WasmLirFunctionOrigin::Normal
        }
        HirFunctionOrigin::EntryStart => WasmLirFunctionOrigin::EntryStart,
    }
}
