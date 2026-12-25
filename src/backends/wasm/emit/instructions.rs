//! Instruction lowering from Wasm LIR to wasm-encoder instructions.

use crate::backends::wasm::emit::checked_float::emit_finite_float_check;
use crate::backends::wasm::emit::sections::WasmEmitPlan;
use crate::backends::wasm::lir::instructions::{
    WasmCalleeRef, WasmFastStoreConversion, WasmIntegerOperationKind, WasmIntegerRangeCandidate,
    WasmLirStmt, WasmLirTerminator, WasmRangeCandidateKind, WasmScalarComparisonOp,
    WasmScalarComparisonType,
};
use crate::backends::wasm::lir::types::{
    WasmAbiType, WasmLirBlockId, WasmLirFunctionId, WasmLirLocalId,
};
use crate::backends::wasm::runtime::memory::WasmScalarStorageKind;
use crate::backends::wasm::runtime::strings::WasmRuntimeHelper;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::compiler_errors::InfrastructureFailure;
use moth_lexical::numeric::precision::BinaryFloatPrecision;
use rustc_hash::FxHashMap;
use wasm_encoder::{BlockType, Function, Instruction, MemArg, ValType};

pub(crate) struct LirBodyEmitContext<'a> {
    pub function_id: WasmLirFunctionId,
    pub local_index_by_id: &'a FxHashMap<WasmLirLocalId, u32>,
    pub local_type_by_id: &'a FxHashMap<WasmLirLocalId, WasmAbiType>,
    pub block_index_by_id: &'a FxHashMap<WasmLirBlockId, u32>,
    pub dispatch_local_index: u32,
}

pub(crate) fn emit_statement(
    function: &mut Function,
    statement: &WasmLirStmt,
    context: &LirBodyEmitContext<'_>,
    plan: &WasmEmitPlan,
) -> Result<(), InfrastructureFailure> {
    // WHAT: lower each LIR statement into explicit Wasm stack-machine instructions.
    // WHY: statement lowering is the only place that maps semantic LIR ops to concrete opcodes.
    match statement {
        WasmLirStmt::ConstI32 { dst, value } => {
            function.instruction(&Instruction::I32Const(*value));
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::ConstI64 { dst, value } => {
            function.instruction(&Instruction::I64Const(*value));
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::ConstF32 { dst, value } => {
            function.instruction(&Instruction::F32Const((*value).into()));
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::ConstF64 { dst, value } => {
            function.instruction(&Instruction::F64Const((*value).into()));
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::ConstStaticPtr { dst, data } => {
            let offset = plan.data_offsets.get(data).copied().ok_or_else(|| {
                InfrastructureFailure::wasm_generation(format!(
                    "Wasm emission missing offset for static data {:?} in function {:?}",
                    data, context.function_id
                ))
            })?;
            function.instruction(&Instruction::I32Const(offset as i32));
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::ConstLength { dst, value } => {
            if *value > i32::MAX as u32 {
                return Err(InfrastructureFailure::wasm_generation(format!(
                    "Wasm emission cannot lower length {} > i32::MAX in function {:?}",
                    value, context.function_id
                )));
            }
            function.instruction(&Instruction::I32Const(*value as i32));
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::Copy { dst, src } => {
            function.instruction(&Instruction::LocalGet(local_index(*src, context)?));
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::Call {
            results,
            callee,
            args,
        } => {
            for arg in args {
                function.instruction(&Instruction::LocalGet(local_index(*arg, context)?));
            }

            match callee {
                WasmCalleeRef::Function(function_id) => {
                    let index =
                        plan.function_indices
                            .get(function_id)
                            .copied()
                            .ok_or_else(|| {
                                InfrastructureFailure::wasm_generation(format!(
                                    "Wasm emission missing callee function index for {:?} in {:?}",
                                    function_id, context.function_id
                                ))
                            })?;
                    function.instruction(&Instruction::Call(index));
                }
                WasmCalleeRef::Import(import_id) => {
                    let index = plan
                        .import_function_indices
                        .get(import_id)
                        .copied()
                        .ok_or_else(|| {
                            InfrastructureFailure::wasm_generation(format!(
                                "Wasm emission missing import function index for {:?} in {:?}",
                                import_id, context.function_id
                            ))
                        })?;
                    function.instruction(&Instruction::Call(index));
                }
                WasmCalleeRef::Callback(signature) => {
                    let (Some(callback), Some(&type_index)) =
                        (args.first(), plan.type_index_by_signature.get(signature))
                    else {
                        return Err(InfrastructureFailure::wasm_generation(format!(
                            "Wasm emission can't resolve a callback invocation in {:?}",
                            context.function_id
                        )));
                    };
                    function.instruction(&Instruction::LocalGet(local_index(*callback, context)?));
                    function.instruction(&scalar_load_instruction(WasmScalarStorageKind::I32, 0));
                    function.instruction(&Instruction::CallIndirect {
                        type_index,
                        table_index: 0,
                    });
                }
            }

            // Wasm pushes ordered results, so consume the stack from the final slot backwards.
            for dst in results.iter().rev() {
                function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
            }
        }
        WasmLirStmt::StringNewBuffer { dst } => {
            function.instruction(&Instruction::Call(helper_index(
                plan,
                WasmRuntimeHelper::StringNewBuffer,
            )?));
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::StringPushLiteral { buffer, data } => {
            let ptr = plan.data_offsets.get(data).copied().ok_or_else(|| {
                InfrastructureFailure::wasm_generation(format!(
                    "Wasm emission missing static pointer for {:?} in {:?}",
                    data, context.function_id
                ))
            })?;
            let len = plan.data_lengths.get(data).copied().ok_or_else(|| {
                InfrastructureFailure::wasm_generation(format!(
                    "Wasm emission missing static length for {:?} in {:?}",
                    data, context.function_id
                ))
            })?;
            function.instruction(&Instruction::LocalGet(local_index(*buffer, context)?));
            function.instruction(&Instruction::I32Const(ptr as i32));
            function.instruction(&Instruction::I32Const(len as i32));
            function.instruction(&Instruction::Call(helper_index(
                plan,
                WasmRuntimeHelper::StringPushLiteral,
            )?));
        }
        WasmLirStmt::StringPushHandle { buffer, handle } => {
            function.instruction(&Instruction::LocalGet(local_index(*buffer, context)?));
            function.instruction(&Instruction::LocalGet(local_index(*handle, context)?));
            function.instruction(&Instruction::Call(helper_index(
                plan,
                WasmRuntimeHelper::StringPushHandle,
            )?));
        }
        WasmLirStmt::StringFromChar { dst, scalar } => {
            function.instruction(&Instruction::LocalGet(local_index(*scalar, context)?));
            function.instruction(&Instruction::Call(helper_index(
                plan,
                WasmRuntimeHelper::StringFromChar,
            )?));
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::StringScalarLength { dst, handle } => {
            function.instruction(&Instruction::LocalGet(local_index(*handle, context)?));
            function.instruction(&Instruction::I32Const(-1));
            function.instruction(&Instruction::I32Const(0));
            function.instruction(&Instruction::I32Const(0));
            function.instruction(&Instruction::Call(helper_index(
                plan,
                WasmRuntimeHelper::StringScan,
            )?));
            function.instruction(&Instruction::Drop);
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::StringScalarAt {
            dst,
            handle,
            index,
            cursor_index,
            cursor_offset,
        } => {
            function.instruction(&Instruction::LocalGet(local_index(*handle, context)?));
            function.instruction(&Instruction::LocalGet(local_index(*index, context)?));
            function.instruction(&Instruction::LocalGet(local_index(*cursor_index, context)?));
            function.instruction(&Instruction::LocalGet(local_index(
                *cursor_offset,
                context,
            )?));
            function.instruction(&Instruction::Call(helper_index(
                plan,
                WasmRuntimeHelper::StringScan,
            )?));
            function.instruction(&Instruction::LocalSet(local_index(
                *cursor_offset,
                context,
            )?));
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
            function.instruction(&Instruction::LocalGet(local_index(*index, context)?));
            function.instruction(&Instruction::LocalSet(local_index(*cursor_index, context)?));
        }
        WasmLirStmt::StringFromI64 { dst, value } => {
            emit_integer_to_string(function, *dst, *value, context, plan, true)?;
        }
        WasmLirStmt::StringFromU64 { dst, value } => {
            emit_integer_to_string(function, *dst, *value, context, plan, false)?;
        }
        WasmLirStmt::StringFromFloat {
            dst,
            value,
            precision,
        } => {
            emit_float_to_string(function, *dst, *value, *precision, context, plan)?;
        }
        WasmLirStmt::StringFinish { dst, buffer } => {
            function.instruction(&Instruction::LocalGet(local_index(*buffer, context)?));
            function.instruction(&Instruction::Call(helper_index(
                plan,
                WasmRuntimeHelper::StringFinish,
            )?));
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::VecNew { dst } => {
            function.instruction(&Instruction::Call(helper_index(
                plan,
                WasmRuntimeHelper::VecNew,
            )?));
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::VecPushHandle { vec, handle } => {
            function.instruction(&Instruction::LocalGet(local_index(*vec, context)?));
            function.instruction(&Instruction::LocalGet(local_index(*handle, context)?));
            function.instruction(&Instruction::Call(helper_index(
                plan,
                WasmRuntimeHelper::VecPushHandle,
            )?));
        }
        WasmLirStmt::DropIfOwned { value } => {
            function.instruction(&Instruction::LocalGet(local_index(*value, context)?));
            function.instruction(&Instruction::Call(helper_index(
                plan,
                WasmRuntimeHelper::DropIfOwned,
            )?));
        }
        WasmLirStmt::RetainHandle { .. } => {
            // No retain helper exists, and the emitter emits no instructions for this LIR variant.
        }
        WasmLirStmt::IntEq { dst, lhs, rhs } => {
            emit_compare(function, *lhs, *rhs, context, true)?;
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::IntNe { dst, lhs, rhs } => {
            emit_compare(function, *lhs, *rhs, context, false)?;
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::ScalarCompare {
            dst,
            lhs,
            rhs,
            op,
            lhs_type,
            rhs_type,
        } => {
            emit_scalar_compare(function, *lhs, *rhs, *op, *lhs_type, *rhs_type, context)?;
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::StringEq { dst, lhs, rhs } => {
            emit_string_compare(function, *lhs, *rhs, context, plan, false)?;
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::StringNe { dst, lhs, rhs } => {
            emit_string_compare(function, *lhs, *rhs, context, plan, true)?;
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::CheckedIntegerOp { operation } => {
            super::checked_integer::emit_checked_integer_operation(function, operation, context)?;
        }
        WasmLirStmt::FastIntegerOp { operation } => {
            super::checked_integer::emit_fast_integer_operation(function, operation, context)?;
        }
        WasmLirStmt::ValidateFloat {
            dst,
            source,
            precision,
        } => {
            super::checked_float::emit_validate_float(
                function, *dst, *source, *precision, context,
            )?;
        }
        WasmLirStmt::CheckedFloatOp {
            dst,
            operator,
            precision,
            operands,
        } => {
            super::checked_float::emit_checked_float_operation(
                function, *dst, *operator, *precision, *operands, context, plan,
            )?;
        }
        WasmLirStmt::RangeCandidate {
            candidate_dst,
            in_range_dst,
            current,
            step,
            end,
            inclusive,
            kind,
        } => match kind {
            WasmRangeCandidateKind::BinaryFloat { precision, scratch } => {
                emit_float_range_candidate(
                    function,
                    [*current, *step, *end],
                    [*candidate_dst, *in_range_dst, *scratch],
                    *precision,
                    *inclusive,
                    context,
                )?
            }
            WasmRangeCandidateKind::Integer(candidate) => emit_integer_range_candidate(
                function,
                [*current, *step, *end],
                [*candidate_dst, *in_range_dst],
                *inclusive,
                candidate,
                context,
            )?,
        },
        WasmLirStmt::FastStoreConversion {
            dst,
            source,
            conversion,
        } => emit_fast_store_conversion(function, *dst, *source, *conversion, context, plan)?,
        WasmLirStmt::IntegerToFloat {
            dst,
            source,
            source_signed,
        } => {
            let source_type = local_type(*source, context, "IntegerToFloat source")?;
            let dst_type = local_type(*dst, context, "IntegerToFloat destination")?;
            let conversion = match (source_type, dst_type, source_signed) {
                (WasmAbiType::I32, WasmAbiType::F32, true) => &Instruction::F32ConvertI32S,
                (WasmAbiType::I32, WasmAbiType::F32, false) => &Instruction::F32ConvertI32U,
                (WasmAbiType::I64, WasmAbiType::F32, true) => &Instruction::F32ConvertI64S,
                (WasmAbiType::I64, WasmAbiType::F32, false) => &Instruction::F32ConvertI64U,
                (WasmAbiType::I32, WasmAbiType::F64, true) => &Instruction::F64ConvertI32S,
                (WasmAbiType::I32, WasmAbiType::F64, false) => &Instruction::F64ConvertI32U,
                (WasmAbiType::I64, WasmAbiType::F64, true) => &Instruction::F64ConvertI64S,
                (WasmAbiType::I64, WasmAbiType::F64, false) => &Instruction::F64ConvertI64U,
                (source_type, dst_type, _) => {
                    return Err(InfrastructureFailure::wasm_generation(format!(
                        "Wasm IntegerToFloat requires an integer source and F32/F64 destination, found {source_type:?} -> {dst_type:?}"
                    )));
                }
            };
            function.instruction(&Instruction::LocalGet(local_index(*source, context)?));
            function.instruction(conversion);
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::RoundF16 { dst, source } => {
            ensure_local_abi(*source, WasmAbiType::F32, context, "F16 rounding source")?;
            ensure_local_abi(*dst, WasmAbiType::F32, context, "F16 rounding destination")?;
            function.instruction(&Instruction::LocalGet(local_index(*source, context)?));
            function.instruction(&Instruction::Call(helper_index(
                plan,
                WasmRuntimeHelper::F32ToF16Bits,
            )?));
            function.instruction(&Instruction::Call(helper_index(
                plan,
                WasmRuntimeHelper::F16BitsToF32,
            )?));
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::FloatExtend { dst, source } => {
            ensure_local_abi(*source, WasmAbiType::F32, context, "float extension source")?;
            ensure_local_abi(
                *dst,
                WasmAbiType::F64,
                context,
                "float extension destination",
            )?;
            function.instruction(&Instruction::LocalGet(local_index(*source, context)?));
            function.instruction(&Instruction::F64PromoteF32);
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::IntegerExtend {
            dst,
            source,
            source_signed,
        } => {
            ensure_local_abi(
                *source,
                WasmAbiType::I32,
                context,
                "integer extension source",
            )?;
            ensure_local_abi(
                *dst,
                WasmAbiType::I64,
                context,
                "integer extension destination",
            )?;
            function.instruction(&Instruction::LocalGet(local_index(*source, context)?));
            function.instruction(if *source_signed {
                &Instruction::I64ExtendI32S
            } else {
                &Instruction::I64ExtendI32U
            });
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::ClosureNew {
            dst,
            body,
            captures,
        } => {
            let destination = local_index(*dst, context)?;
            let slot = plan
                .callback_table
                .binary_search_by_key(&body.0, |entry| entry.0)
                .map_err(|_| {
                    InfrastructureFailure::wasm_generation(format!(
                        "Wasm emission missing callback table slot for {body:?} in {:?}",
                        context.function_id
                    ))
                })?;
            // The allocator doesn't align, so the extra bytes leave room to round up.
            let size = capture_offset(captures.len() as u32) + 7;
            function.instruction(&Instruction::I32Const(size as i32));
            function.instruction(&Instruction::Call(helper_index(
                plan,
                WasmRuntimeHelper::Alloc,
            )?));
            function.instruction(&Instruction::I32Const(7));
            function.instruction(&Instruction::I32Add);
            function.instruction(&Instruction::I32Const(-8));
            function.instruction(&Instruction::I32And);
            function.instruction(&Instruction::LocalTee(destination));
            function.instruction(&Instruction::I32Const(slot as i32));
            function.instruction(&scalar_store_instruction(WasmScalarStorageKind::I32, 0));
            for (index, value) in captures.iter().enumerate() {
                function.instruction(&Instruction::LocalGet(destination));
                function.instruction(&Instruction::LocalGet(local_index(*value, context)?));
                function.instruction(&scalar_store_instruction(
                    capture_storage(*value, context)?,
                    capture_offset(index as u32),
                ));
            }
        }
        WasmLirStmt::LoadCapture {
            dst,
            callback,
            index,
        } => {
            function.instruction(&Instruction::LocalGet(local_index(*callback, context)?));
            function.instruction(&scalar_load_instruction(
                capture_storage(*dst, context)?,
                capture_offset(*index),
            ));
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::LoadScalar {
            dst,
            address,
            offset,
            kind,
        } => {
            ensure_local_abi(*address, WasmAbiType::I32, context, "scalar load address")?;
            ensure_local_abi(*dst, kind.carrier(), context, "scalar load result")?;
            function.instruction(&Instruction::LocalGet(local_index(*address, context)?));
            function.instruction(&scalar_load_instruction(*kind, *offset));
            if *kind == WasmScalarStorageKind::F16 {
                function.instruction(&Instruction::Call(helper_index(
                    plan,
                    WasmRuntimeHelper::F16BitsToF32,
                )?));
            }
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::StoreScalar {
            address,
            offset,
            value,
            kind,
        } => {
            ensure_local_abi(*address, WasmAbiType::I32, context, "scalar store address")?;
            ensure_local_abi(*value, kind.carrier(), context, "scalar store value")?;
            function.instruction(&Instruction::LocalGet(local_index(*address, context)?));
            function.instruction(&Instruction::LocalGet(local_index(*value, context)?));
            if *kind == WasmScalarStorageKind::F16 {
                function.instruction(&Instruction::Call(helper_index(
                    plan,
                    WasmRuntimeHelper::F32ToF16Bits,
                )?));
            }
            function.instruction(&scalar_store_instruction(*kind, *offset));
        }
        WasmLirStmt::BoolAnd { dst, lhs, rhs } => {
            function.instruction(&Instruction::LocalGet(local_index(*lhs, context)?));
            function.instruction(&Instruction::LocalGet(local_index(*rhs, context)?));
            function.instruction(&Instruction::I32And);
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::BoolOr { dst, lhs, rhs } => {
            function.instruction(&Instruction::LocalGet(local_index(*lhs, context)?));
            function.instruction(&Instruction::LocalGet(local_index(*rhs, context)?));
            function.instruction(&Instruction::I32Or);
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::OrderedLt { dst, lhs, rhs } => {
            emit_ordered_compare(function, *lhs, *rhs, context, OrderedCompareKind::Lt)?;
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::OrderedLe { dst, lhs, rhs } => {
            emit_ordered_compare(function, *lhs, *rhs, context, OrderedCompareKind::Le)?;
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::OrderedGt { dst, lhs, rhs } => {
            emit_ordered_compare(function, *lhs, *rhs, context, OrderedCompareKind::Gt)?;
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
        WasmLirStmt::OrderedGe { dst, lhs, rhs } => {
            emit_ordered_compare(function, *lhs, *rhs, context, OrderedCompareKind::Ge)?;
            function.instruction(&Instruction::LocalSet(local_index(*dst, context)?));
        }
    }

    Ok(())
}

/// Emits one fast compound-assignment write-back conversion.
///
/// WHAT: maps the semantic conversion onto the native conversion opcodes. Integer wraps are
///       total; float truncation uses the trapping `trunc` opcodes; narrowing a float checks the
///       demoted result is finite before the destination local is observed.
/// WHY: the fast write-back is not an explicit cast, so this path must not reuse checked cast
///      lowering and must not emit a saturating conversion.
fn emit_fast_store_conversion(
    function: &mut Function,
    dst: WasmLirLocalId,
    source: WasmLirLocalId,
    conversion: WasmFastStoreConversion,
    context: &LirBodyEmitContext<'_>,
    plan: &WasmEmitPlan,
) -> Result<(), InfrastructureFailure> {
    let source_type = local_type(source, context, "fast store conversion source")?;
    let destination_type = local_type(dst, context, "fast store conversion destination")?;
    let expected_destination = conversion.destination_carrier();
    if destination_type != expected_destination {
        return Err(InfrastructureFailure::wasm_generation(format!(
            "Wasm fast store conversion requires destination carrier {expected_destination:?}, \
             found {destination_type:?}"
        )));
    }

    match conversion {
        WasmFastStoreConversion::IntegerWrap { source_signed, .. } => {
            let extension = match (source_type, destination_type) {
                (WasmAbiType::I32, WasmAbiType::I32) | (WasmAbiType::I64, WasmAbiType::I64) => None,
                (WasmAbiType::I64, WasmAbiType::I32) => Some(Instruction::I32WrapI64),
                (WasmAbiType::I32, WasmAbiType::I64) if source_signed => {
                    Some(Instruction::I64ExtendI32S)
                }
                (WasmAbiType::I32, WasmAbiType::I64) => Some(Instruction::I64ExtendI32U),
                (source_type, destination_type) => {
                    return Err(InfrastructureFailure::wasm_generation(format!(
                        "Wasm fast integer write-back requires integer carriers, found {source_type:?} -> {destination_type:?}"
                    )));
                }
            };
            function.instruction(&Instruction::LocalGet(local_index(source, context)?));
            if let Some(extension) = extension {
                function.instruction(&extension);
            }
            function.instruction(&Instruction::LocalSet(local_index(dst, context)?));
            Ok(())
        }
        WasmFastStoreConversion::FloatToInteger { target } => {
            let opcode = match (source_type, target) {
                (WasmAbiType::F32, WasmIntegerOperationKind::Signed32) => Instruction::I32TruncF32S,
                (WasmAbiType::F32, WasmIntegerOperationKind::Unsigned32) => {
                    Instruction::I32TruncF32U
                }
                (WasmAbiType::F64, WasmIntegerOperationKind::Signed32) => Instruction::I32TruncF64S,
                (WasmAbiType::F64, WasmIntegerOperationKind::Unsigned32) => {
                    Instruction::I32TruncF64U
                }
                (WasmAbiType::F32, WasmIntegerOperationKind::Signed64) => Instruction::I64TruncF32S,
                (WasmAbiType::F32, WasmIntegerOperationKind::Unsigned64) => {
                    Instruction::I64TruncF32U
                }
                (WasmAbiType::F64, WasmIntegerOperationKind::Signed64) => Instruction::I64TruncF64S,
                (WasmAbiType::F64, WasmIntegerOperationKind::Unsigned64) => {
                    Instruction::I64TruncF64U
                }
                (source_type, target) => {
                    return Err(InfrastructureFailure::wasm_generation(format!(
                        "Wasm fast float-to-integer write-back requires an F32/F64 source, found {source_type:?} -> {target:?}"
                    )));
                }
            };
            function.instruction(&Instruction::LocalGet(local_index(source, context)?));
            function.instruction(&opcode);
            function.instruction(&Instruction::LocalSet(local_index(dst, context)?));
            Ok(())
        }
        WasmFastStoreConversion::IntegerToFloat {
            source_signed,
            precision,
        } => {
            if precision != binary_precision_for_carrier(destination_type)? {
                return Err(InfrastructureFailure::wasm_generation(
                    "Wasm fast integer-to-float write-back precision does not match its destination carrier",
                ));
            }
            emit_statement(
                function,
                &WasmLirStmt::IntegerToFloat {
                    dst,
                    source,
                    source_signed,
                },
                context,
                plan,
            )
        }
        WasmFastStoreConversion::FloatRound { precision } => {
            if precision != binary_precision_for_carrier(destination_type)? {
                return Err(InfrastructureFailure::wasm_generation(
                    "Wasm fast float write-back precision does not match its destination carrier",
                ));
            }
            match (source_type, destination_type) {
                (WasmAbiType::F32, WasmAbiType::F32) | (WasmAbiType::F64, WasmAbiType::F64) => {
                    function.instruction(&Instruction::LocalGet(local_index(source, context)?));
                    function.instruction(&Instruction::LocalSet(local_index(dst, context)?));
                    Ok(())
                }
                (WasmAbiType::F32, WasmAbiType::F64) => emit_statement(
                    function,
                    &WasmLirStmt::FloatExtend { dst, source },
                    context,
                    plan,
                ),
                (WasmAbiType::F64, WasmAbiType::F32) => {
                    function.instruction(&Instruction::LocalGet(local_index(source, context)?));
                    function.instruction(&Instruction::F32DemoteF64);
                    emit_finite_float_check(function, dst, BinaryFloatPrecision::Binary32, context)
                }
                (source_type, destination_type) => {
                    Err(InfrastructureFailure::wasm_generation(format!(
                        "Wasm fast float write-back requires binary float carriers, found {source_type:?} -> {destination_type:?}"
                    )))
                }
            }
        }
    }
}

fn binary_precision_for_carrier(
    carrier: WasmAbiType,
) -> Result<BinaryFloatPrecision, InfrastructureFailure> {
    match carrier {
        WasmAbiType::F32 => Ok(BinaryFloatPrecision::Binary32),
        WasmAbiType::F64 => Ok(BinaryFloatPrecision::Binary64),
        _ => Err(InfrastructureFailure::wasm_generation(format!(
            "Wasm fast float write-back requires an F32/F64 carrier, found {carrier:?}"
        ))),
    }
}

fn emit_float_range_candidate(
    function: &mut Function,
    inputs: [WasmLirLocalId; 3],
    output_ids: [WasmLirLocalId; 3],
    precision: BinaryFloatPrecision,
    inclusive: bool,
    context: &LirBodyEmitContext<'_>,
) -> Result<(), InfrastructureFailure> {
    let [current, step, end] = inputs;
    let [candidate_dst, in_range_dst, scratch] = output_ids;
    let carrier = match precision {
        BinaryFloatPrecision::Binary32 => WasmAbiType::F32,
        BinaryFloatPrecision::Binary64 => WasmAbiType::F64,
        // Binary16 candidates are rejected by validate_wasm_range_candidate_domains before
        // lowering (see stmt.rs lower_float_range_candidate).
        BinaryFloatPrecision::Binary16 => crate::compiler_bug!(
            CompilerStage::BackendLowering,
            "Wasm float range candidates do not support F16"
        ),
    };
    ensure_local_abi(current, carrier, context, "float range current")?;
    ensure_local_abi(step, carrier, context, "float range step")?;
    ensure_local_abi(end, carrier, context, "float range end")?;
    ensure_local_abi(scratch, carrier, context, "float range candidate scratch")?;
    ensure_local_abi(
        in_range_dst,
        WasmAbiType::I32,
        context,
        "float range Bool result",
    )?;
    ensure_local_abi(
        candidate_dst,
        carrier,
        context,
        "float range candidate destination",
    )?;

    let (add_opcode, step_positive_test, zero, ascending_compare, descending_compare) =
        match precision {
            BinaryFloatPrecision::Binary32 => (
                &Instruction::F32Add,
                &Instruction::F32Gt,
                Instruction::F32Const(0.0.into()),
                if inclusive {
                    &Instruction::F32Le
                } else {
                    &Instruction::F32Lt
                },
                if inclusive {
                    &Instruction::F32Ge
                } else {
                    &Instruction::F32Gt
                },
            ),
            BinaryFloatPrecision::Binary64 => (
                &Instruction::F64Add,
                &Instruction::F64Gt,
                Instruction::F64Const(0.0.into()),
                if inclusive {
                    &Instruction::F64Le
                } else {
                    &Instruction::F64Lt
                },
                if inclusive {
                    &Instruction::F64Ge
                } else {
                    &Instruction::F64Gt
                },
            ),
            BinaryFloatPrecision::Binary16 => crate::compiler_bug!(
                CompilerStage::BackendLowering,
                "Wasm float range candidates already rejected Binary16 before this opcode selection"
            ),
        };

    // The candidate adds the signed step; negative steps subtract through the same add.
    function.instruction(&Instruction::LocalGet(local_index(current, context)?));
    function.instruction(&Instruction::LocalGet(local_index(step, context)?));
    function.instruction(add_opcode);
    function.instruction(&Instruction::LocalSet(local_index(scratch, context)?));

    // Native F32/F64 operations already rounded into scratch. Keep the finite predicate separate
    // from ordinary checked arithmetic so an out-of-range infinity exits without trapping.
    function.instruction(&Instruction::LocalGet(local_index(scratch, context)?));
    super::checked_float::emit_finite_float_predicate(function, precision);

    // The step sign selects the bound comparison because HIR carries no direction operand.
    function.instruction(&Instruction::LocalGet(local_index(step, context)?));
    function.instruction(&zero);
    function.instruction(step_positive_test);
    function.instruction(&Instruction::If(BlockType::Result(ValType::I32)));
    function.instruction(&Instruction::LocalGet(local_index(scratch, context)?));
    function.instruction(&Instruction::LocalGet(local_index(end, context)?));
    function.instruction(ascending_compare);
    function.instruction(&Instruction::Else);
    function.instruction(&Instruction::LocalGet(local_index(scratch, context)?));
    function.instruction(&Instruction::LocalGet(local_index(end, context)?));
    function.instruction(descending_compare);
    function.instruction(&Instruction::End);
    function.instruction(&Instruction::I32And);
    function.instruction(&Instruction::LocalSet(local_index(in_range_dst, context)?));

    function.instruction(&Instruction::LocalGet(local_index(in_range_dst, context)?));
    function.instruction(&Instruction::If(BlockType::Empty));
    function.instruction(&Instruction::LocalGet(local_index(scratch, context)?));
    function.instruction(&Instruction::LocalSet(local_index(candidate_dst, context)?));
    function.instruction(&Instruction::End);

    Ok(())
}

/// Emit one integer range candidate through the widened distance algorithm.
///
/// WHAT: sign- or zero-extends `current`, `end` and the signed step to I64, derives the
///       direction from the step sign, compares the step's unsigned magnitude with the wrapping
///       distance in that direction, then commits a wrapping successor narrowed back to the
///       counter carrier only inside the guard.
/// WHY: a signed step cannot be added in the counter domain without overflow or a narrowing
///       cast, and counter-to-end distances can reach `u64::MAX`. The unsigned magnitude
///       comparison keeps `I64::MIN` steps and full-width counters exact without a signed `abs`,
///       and the narrowed commit keeps an integer candidate from materialising an
///       out-of-domain successor.
fn emit_integer_range_candidate(
    function: &mut Function,
    inputs: [WasmLirLocalId; 3],
    outputs: [WasmLirLocalId; 2],
    inclusive: bool,
    candidate: &WasmIntegerRangeCandidate,
    context: &LirBodyEmitContext<'_>,
) -> Result<(), InfrastructureFailure> {
    let [current, step, end] = inputs;
    let [candidate_dst, in_range_dst] = outputs;
    let WasmIntegerRangeCandidate {
        counter_carrier,
        counter_signed,
        step_carrier,
        scratch,
    } = *candidate;

    for (carrier, label) in [(counter_carrier, "counter"), (step_carrier, "step")] {
        if !matches!(carrier, WasmAbiType::I32 | WasmAbiType::I64) {
            return Err(InfrastructureFailure::wasm_generation(format!(
                "Wasm integer range candidate {label} carrier must be I32 or I64, found {carrier:?} in {:?}",
                context.function_id
            )));
        }
    }

    ensure_local_abi(current, counter_carrier, context, "range current")?;
    ensure_local_abi(step, step_carrier, context, "range step")?;
    ensure_local_abi(end, counter_carrier, context, "range end")?;
    ensure_local_abi(
        candidate_dst,
        counter_carrier,
        context,
        "range candidate destination",
    )?;
    ensure_local_abi(in_range_dst, WasmAbiType::I32, context, "range Bool result")?;
    for (local, label) in [
        (scratch.current, "range current widened"),
        (scratch.step, "range step widened"),
        (scratch.end, "range end widened"),
        (scratch.distance, "range distance"),
        (scratch.magnitude, "range magnitude"),
        (scratch.candidate, "range successor"),
    ] {
        ensure_local_abi(local, WasmAbiType::I64, context, label)?;
    }
    ensure_local_abi(
        scratch.ascending,
        WasmAbiType::I32,
        context,
        "range direction",
    )?;

    emit_range_operand_widening(
        function,
        current,
        counter_carrier,
        counter_signed,
        scratch.current,
        context,
    )?;
    // The step is always a signed fixed integer, so a 32-bit carrier sign-extends.
    emit_range_operand_widening(function, step, step_carrier, true, scratch.step, context)?;
    emit_range_operand_widening(
        function,
        end,
        counter_carrier,
        counter_signed,
        scratch.end,
        context,
    )?;

    // Direction comes only from the step sign; bounds never select it.
    function.instruction(&Instruction::LocalGet(local_index(scratch.step, context)?));
    function.instruction(&Instruction::I64Const(0));
    function.instruction(&Instruction::I64GtS);
    function.instruction(&Instruction::LocalSet(local_index(
        scratch.ascending,
        context,
    )?));

    // distance = ascending ? end - current : current - end, wrapping.
    function.instruction(&Instruction::LocalGet(local_index(
        scratch.ascending,
        context,
    )?));
    function.instruction(&Instruction::If(BlockType::Empty));
    function.instruction(&Instruction::LocalGet(local_index(scratch.end, context)?));
    function.instruction(&Instruction::LocalGet(local_index(
        scratch.current,
        context,
    )?));
    function.instruction(&Instruction::I64Sub);
    function.instruction(&Instruction::LocalSet(local_index(
        scratch.distance,
        context,
    )?));
    function.instruction(&Instruction::Else);
    function.instruction(&Instruction::LocalGet(local_index(
        scratch.current,
        context,
    )?));
    function.instruction(&Instruction::LocalGet(local_index(scratch.end, context)?));
    function.instruction(&Instruction::I64Sub);
    function.instruction(&Instruction::LocalSet(local_index(
        scratch.distance,
        context,
    )?));
    function.instruction(&Instruction::End);

    // magnitude = ascending ? step : 0 - step, wrapping, so `I64::MIN` becomes 2^63 unsigned.
    function.instruction(&Instruction::LocalGet(local_index(
        scratch.ascending,
        context,
    )?));
    function.instruction(&Instruction::If(BlockType::Empty));
    function.instruction(&Instruction::LocalGet(local_index(scratch.step, context)?));
    function.instruction(&Instruction::LocalSet(local_index(
        scratch.magnitude,
        context,
    )?));
    function.instruction(&Instruction::Else);
    function.instruction(&Instruction::I64Const(0));
    function.instruction(&Instruction::LocalGet(local_index(scratch.step, context)?));
    function.instruction(&Instruction::I64Sub);
    function.instruction(&Instruction::LocalSet(local_index(
        scratch.magnitude,
        context,
    )?));
    function.instruction(&Instruction::End);

    // The unsigned stride/distance comparison is the whole bounds decision: the successor is in
    // range exactly when the stride does not pass the remaining distance in the step direction.
    function.instruction(&Instruction::LocalGet(local_index(
        scratch.magnitude,
        context,
    )?));
    function.instruction(&Instruction::LocalGet(local_index(
        scratch.distance,
        context,
    )?));
    function.instruction(if inclusive {
        &Instruction::I64LeU
    } else {
        &Instruction::I64LtU
    });
    function.instruction(&Instruction::LocalSet(local_index(in_range_dst, context)?));

    // Commit only inside the guard, narrowing after the successor was proven representable.
    function.instruction(&Instruction::LocalGet(local_index(in_range_dst, context)?));
    function.instruction(&Instruction::If(BlockType::Empty));
    function.instruction(&Instruction::LocalGet(local_index(
        scratch.current,
        context,
    )?));
    function.instruction(&Instruction::LocalGet(local_index(scratch.step, context)?));
    function.instruction(&Instruction::I64Add);
    function.instruction(&Instruction::LocalSet(local_index(
        scratch.candidate,
        context,
    )?));
    function.instruction(&Instruction::LocalGet(local_index(
        scratch.candidate,
        context,
    )?));
    if counter_carrier == WasmAbiType::I32 {
        function.instruction(&Instruction::I32WrapI64);
    }
    function.instruction(&Instruction::LocalSet(local_index(candidate_dst, context)?));
    function.instruction(&Instruction::End);

    Ok(())
}

/// Widen one integer range operand into its I64 slot, preserving its signed interpretation.
///
/// WHAT: sign-extends signed and zero-extends unsigned 32-bit carriers; a 64-bit carrier is
///       already canonical and copied through.
/// WHY: the distance/magnitude comparison is unsigned at I64, so every operand must first reach
///       its exact mathematical value without a narrowing cast.
fn emit_range_operand_widening(
    function: &mut Function,
    source: WasmLirLocalId,
    source_carrier: WasmAbiType,
    source_signed: bool,
    dst: WasmLirLocalId,
    context: &LirBodyEmitContext<'_>,
) -> Result<(), InfrastructureFailure> {
    function.instruction(&Instruction::LocalGet(local_index(source, context)?));
    match source_carrier {
        WasmAbiType::I32 => {
            function.instruction(if source_signed {
                &Instruction::I64ExtendI32S
            } else {
                &Instruction::I64ExtendI32U
            });
        }
        WasmAbiType::I64 => {}
        _ => crate::compiler_bug!(
            CompilerStage::BackendLowering,
            "integer range operand widening already rejected a non-integer carrier"
        ),
    }
    function.instruction(&Instruction::LocalSet(local_index(dst, context)?));
    Ok(())
}

fn emit_integer_to_string(
    function: &mut Function,
    dst: WasmLirLocalId,
    value: WasmLirLocalId,
    context: &LirBodyEmitContext<'_>,
    plan: &WasmEmitPlan,
    signed: bool,
) -> Result<(), InfrastructureFailure> {
    let operation = if signed {
        "StringFromI64"
    } else {
        "StringFromU64"
    };
    ensure_local_abi(dst, WasmAbiType::Handle, context, operation)?;
    let value_type = local_type(value, context, operation)?;
    function.instruction(&Instruction::LocalGet(local_index(value, context)?));
    match (value_type, signed) {
        (WasmAbiType::I32, true) => {
            function.instruction(&Instruction::I64ExtendI32S);
        }
        (WasmAbiType::I32, false) => {
            function.instruction(&Instruction::I64ExtendI32U);
        }
        (WasmAbiType::I64, _) => {}
        (other, _) => {
            return Err(InfrastructureFailure::wasm_generation(format!(
                "Wasm {operation} requires an I32 or I64 integer carrier, found {other:?}"
            )));
        }
    }
    let helper = if signed {
        WasmRuntimeHelper::StringFromI64
    } else {
        WasmRuntimeHelper::StringFromU64
    };
    function.instruction(&Instruction::Call(helper_index(plan, helper)?));
    function.instruction(&Instruction::LocalSet(local_index(dst, context)?));
    Ok(())
}

fn emit_float_to_string(
    function: &mut Function,
    dst: WasmLirLocalId,
    value: WasmLirLocalId,
    precision: BinaryFloatPrecision,
    context: &LirBodyEmitContext<'_>,
    plan: &WasmEmitPlan,
) -> Result<(), InfrastructureFailure> {
    let (value_abi, selector) = match precision {
        BinaryFloatPrecision::Binary16 => (WasmAbiType::F32, 16),
        BinaryFloatPrecision::Binary32 => (WasmAbiType::F32, 32),
        BinaryFloatPrecision::Binary64 => (WasmAbiType::F64, 64),
    };
    ensure_local_abi(
        dst,
        WasmAbiType::Handle,
        context,
        "StringFromFloat destination",
    )?;
    ensure_local_abi(value, value_abi, context, "StringFromFloat source")?;

    function.instruction(&Instruction::LocalGet(local_index(value, context)?));
    if value_abi == WasmAbiType::F32 {
        function.instruction(&Instruction::F64PromoteF32);
    }
    function.instruction(&Instruction::I32Const(selector));
    function.instruction(&Instruction::Call(helper_index(
        plan,
        WasmRuntimeHelper::StringFromFloat,
    )?));
    function.instruction(&Instruction::LocalSet(local_index(dst, context)?));
    Ok(())
}

// Wasm's memarg alignment is an access hint; the storage kind separately owns layout alignment.
fn scalar_memarg(kind: WasmScalarStorageKind, offset: u32) -> MemArg {
    MemArg {
        offset: u64::from(offset),
        align: kind.alignment().trailing_zeros(),
        memory_index: 0,
    }
}

fn scalar_load_instruction(kind: WasmScalarStorageKind, offset: u32) -> Instruction<'static> {
    let memarg = scalar_memarg(kind, offset);
    match kind {
        WasmScalarStorageKind::I8 => Instruction::I32Load8S(memarg),
        WasmScalarStorageKind::U8 => Instruction::I32Load8U(memarg),
        WasmScalarStorageKind::I16 => Instruction::I32Load16S(memarg),
        WasmScalarStorageKind::U16 | WasmScalarStorageKind::F16 => Instruction::I32Load16U(memarg),
        WasmScalarStorageKind::I32 | WasmScalarStorageKind::U32 => Instruction::I32Load(memarg),
        WasmScalarStorageKind::I64 | WasmScalarStorageKind::U64 => Instruction::I64Load(memarg),
        WasmScalarStorageKind::F32 => Instruction::F32Load(memarg),
        WasmScalarStorageKind::F64 => Instruction::F64Load(memarg),
    }
}

fn scalar_store_instruction(kind: WasmScalarStorageKind, offset: u32) -> Instruction<'static> {
    let memarg = scalar_memarg(kind, offset);
    match kind {
        WasmScalarStorageKind::I8 | WasmScalarStorageKind::U8 => Instruction::I32Store8(memarg),
        WasmScalarStorageKind::I16 | WasmScalarStorageKind::U16 | WasmScalarStorageKind::F16 => {
            Instruction::I32Store16(memarg)
        }
        WasmScalarStorageKind::I32 | WasmScalarStorageKind::U32 => Instruction::I32Store(memarg),
        WasmScalarStorageKind::I64 | WasmScalarStorageKind::U64 => Instruction::I64Store(memarg),
        WasmScalarStorageKind::F32 => Instruction::F32Store(memarg),
        WasmScalarStorageKind::F64 => Instruction::F64Store(memarg),
    }
}

/// Byte offset of one capture inside a callback. The first slot holds the body's table index.
fn capture_offset(index: u32) -> u32 {
    (index + 1) * 8
}

/// Storage that keeps one local's value unchanged inside a callback.
fn capture_storage(
    local: WasmLirLocalId,
    context: &LirBodyEmitContext<'_>,
) -> Result<WasmScalarStorageKind, InfrastructureFailure> {
    match context.local_type_by_id.get(&local) {
        Some(WasmAbiType::I32 | WasmAbiType::Handle) => Ok(WasmScalarStorageKind::I32),
        Some(WasmAbiType::I64) => Ok(WasmScalarStorageKind::I64),
        Some(WasmAbiType::F32) => Ok(WasmScalarStorageKind::F32),
        Some(WasmAbiType::F64) => Ok(WasmScalarStorageKind::F64),
        Some(WasmAbiType::Void) | None => Err(InfrastructureFailure::wasm_generation(format!(
            "Wasm closure capture {local:?} has no stored value in {:?}",
            context.function_id
        ))),
    }
}

pub(crate) fn emit_terminator(
    function: &mut Function,
    terminator: &WasmLirTerminator,
    context: &LirBodyEmitContext<'_>,
) -> Result<(), InfrastructureFailure> {
    match terminator {
        WasmLirTerminator::Jump(target) => {
            set_dispatch_target(function, *target, context)?;
            // Branch depth 1 exits the current `if` and restarts the dispatcher loop.
            function.instruction(&Instruction::Br(1));
        }
        WasmLirTerminator::Branch {
            condition,
            then_block,
            else_block,
        } => {
            function.instruction(&Instruction::LocalGet(local_index(*condition, context)?));
            function.instruction(&Instruction::If(BlockType::Empty));
            set_dispatch_target(function, *then_block, context)?;
            function.instruction(&Instruction::Else);
            set_dispatch_target(function, *else_block, context)?;
            function.instruction(&Instruction::End);
            // Re-enter the loop with the newly selected target block.
            function.instruction(&Instruction::Br(1));
        }
        WasmLirTerminator::Return { values } => {
            for value in values {
                function.instruction(&Instruction::LocalGet(local_index(*value, context)?));
            }
            function.instruction(&Instruction::Return);
        }
        WasmLirTerminator::Trap => {
            function.instruction(&Instruction::Unreachable);
        }
    }

    Ok(())
}

fn set_dispatch_target(
    function: &mut Function,
    target: WasmLirBlockId,
    context: &LirBodyEmitContext<'_>,
) -> Result<(), InfrastructureFailure> {
    // WHAT: convert target block id into dispatcher-table index.
    // WHY: branch/jump terminators communicate control flow via dispatch-local updates.
    let target_index = context
        .block_index_by_id
        .get(&target)
        .copied()
        .ok_or_else(|| {
            InfrastructureFailure::wasm_generation(format!(
                "Wasm emission missing block index for target {:?} in function {:?}",
                target, context.function_id
            ))
        })?;

    function.instruction(&Instruction::I32Const(target_index as i32));
    function.instruction(&Instruction::LocalSet(context.dispatch_local_index));
    Ok(())
}

#[derive(Clone, Copy)]
enum OrderedCompareKind {
    Lt,
    Le,
    Gt,
    Ge,
}

fn emit_compare(
    function: &mut Function,
    lhs: WasmLirLocalId,
    rhs: WasmLirLocalId,
    context: &LirBodyEmitContext<'_>,
    is_eq: bool,
) -> Result<(), InfrastructureFailure> {
    function.instruction(&Instruction::LocalGet(local_index(lhs, context)?));
    function.instruction(&Instruction::LocalGet(local_index(rhs, context)?));

    let lhs_type = local_type(lhs, context, "lhs")?;
    let rhs_type = local_type(rhs, context, "rhs")?;
    if lhs_type != rhs_type {
        return Err(InfrastructureFailure::wasm_generation(format!(
            "Wasm emission type mismatch in comparison: lhs {:?} is {:?}, rhs {:?} is {:?} in {:?}",
            lhs, lhs_type, rhs, rhs_type, context.function_id
        )));
    }

    match lhs_type {
        WasmAbiType::I64 => {
            function.instruction(if is_eq {
                &Instruction::I64Eq
            } else {
                &Instruction::I64Ne
            });
        }
        WasmAbiType::F32 => {
            function.instruction(if is_eq {
                &Instruction::F32Eq
            } else {
                &Instruction::F32Ne
            });
        }
        WasmAbiType::F64 => {
            function.instruction(if is_eq {
                &Instruction::F64Eq
            } else {
                &Instruction::F64Ne
            });
        }
        WasmAbiType::Void => {
            return Err(InfrastructureFailure::wasm_generation(format!(
                "Wasm emission cannot compare Void-typed locals in function {:?}",
                context.function_id
            )));
        }
        WasmAbiType::I32 | WasmAbiType::Handle => {
            function.instruction(if is_eq {
                &Instruction::I32Eq
            } else {
                &Instruction::I32Ne
            });
        }
    }

    Ok(())
}

fn emit_string_compare(
    function: &mut Function,
    lhs: WasmLirLocalId,
    rhs: WasmLirLocalId,
    context: &LirBodyEmitContext<'_>,
    plan: &WasmEmitPlan,
    negate: bool,
) -> Result<(), InfrastructureFailure> {
    let lhs_type = local_type(lhs, context, "lhs")?;
    let rhs_type = local_type(rhs, context, "rhs")?;
    if lhs_type != WasmAbiType::Handle || rhs_type != WasmAbiType::Handle {
        return Err(InfrastructureFailure::wasm_generation(format!(
            "Wasm emission String comparison requires Handle operands, found lhs {:?}, rhs {:?} in {:?}",
            lhs_type, rhs_type, context.function_id
        )));
    }

    function.instruction(&Instruction::LocalGet(local_index(lhs, context)?));
    function.instruction(&Instruction::LocalGet(local_index(rhs, context)?));
    function.instruction(&Instruction::Call(helper_index(
        plan,
        WasmRuntimeHelper::StringEqual,
    )?));
    if negate {
        function.instruction(&Instruction::I32Eqz);
    }

    Ok(())
}

fn emit_ordered_compare(
    function: &mut Function,
    lhs: WasmLirLocalId,
    rhs: WasmLirLocalId,
    context: &LirBodyEmitContext<'_>,
    kind: OrderedCompareKind,
) -> Result<(), InfrastructureFailure> {
    function.instruction(&Instruction::LocalGet(local_index(lhs, context)?));
    function.instruction(&Instruction::LocalGet(local_index(rhs, context)?));

    let lhs_type = local_type(lhs, context, "lhs")?;
    let rhs_type = local_type(rhs, context, "rhs")?;
    if lhs_type != rhs_type {
        return Err(InfrastructureFailure::wasm_generation(format!(
            "Wasm emission type mismatch in ordered comparison: lhs {:?} is {:?}, rhs {:?} is {:?} in {:?}",
            lhs, lhs_type, rhs, rhs_type, context.function_id
        )));
    }
    match lhs_type {
        WasmAbiType::I32 | WasmAbiType::I64 => {
            emit_integer_ordered_opcode(function, lhs_type, kind, false);
        }
        WasmAbiType::F32 => {
            function.instruction(match kind {
                OrderedCompareKind::Lt => &Instruction::F32Lt,
                OrderedCompareKind::Le => &Instruction::F32Le,
                OrderedCompareKind::Gt => &Instruction::F32Gt,
                OrderedCompareKind::Ge => &Instruction::F32Ge,
            });
        }
        WasmAbiType::F64 => {
            function.instruction(match kind {
                OrderedCompareKind::Lt => &Instruction::F64Lt,
                OrderedCompareKind::Le => &Instruction::F64Le,
                OrderedCompareKind::Gt => &Instruction::F64Gt,
                OrderedCompareKind::Ge => &Instruction::F64Ge,
            });
        }
        WasmAbiType::Handle | WasmAbiType::Void => {
            return Err(InfrastructureFailure::wasm_generation(format!(
                "Wasm emission cannot lower ordered comparison for ABI type {:?} in function {:?}",
                lhs_type, context.function_id
            )));
        }
    }

    Ok(())
}

fn emit_scalar_compare(
    function: &mut Function,
    lhs: WasmLirLocalId,
    rhs: WasmLirLocalId,
    op: WasmScalarComparisonOp,
    lhs_type: WasmScalarComparisonType,
    rhs_type: WasmScalarComparisonType,
    context: &LirBodyEmitContext<'_>,
) -> Result<(), InfrastructureFailure> {
    let lhs_integer = integer_scalar_shape(lhs_type).is_some();
    let rhs_integer = integer_scalar_shape(rhs_type).is_some();
    let lhs_float = matches!(lhs_type, WasmScalarComparisonType::Float(_));
    let rhs_float = matches!(rhs_type, WasmScalarComparisonType::Float(_));

    match (lhs_integer, rhs_integer, lhs_float, rhs_float) {
        (true, true, false, false) => {
            emit_integer_compare(function, lhs, rhs, lhs_type, rhs_type, op, context)
        }
        (false, false, true, true) => {
            if lhs_type == rhs_type
                && matches!(
                    lhs_type,
                    WasmScalarComparisonType::Float(32) | WasmScalarComparisonType::Float(64)
                )
            {
                let bits = emit_float_as_native(function, lhs, lhs_type, context)?;
                emit_float_as_native(function, rhs, rhs_type, context)?;
                return emit_float_compare(function, bits, op, context);
            }

            emit_float_as_f64(function, lhs, lhs_type, context)?;
            emit_float_as_f64(function, rhs, rhs_type, context)?;
            emit_float_compare(function, 64, op, context)
        }
        _ => Err(InfrastructureFailure::wasm_generation(format!(
            "Wasm scalar comparison received incompatible operand types {lhs_type:?} and {rhs_type:?} in {:?}",
            context.function_id
        ))),
    }
}

fn emit_integer_compare(
    function: &mut Function,
    lhs: WasmLirLocalId,
    rhs: WasmLirLocalId,
    lhs_type: WasmScalarComparisonType,
    rhs_type: WasmScalarComparisonType,
    op: WasmScalarComparisonOp,
    context: &LirBodyEmitContext<'_>,
) -> Result<(), InfrastructureFailure> {
    let (lhs_bits, lhs_signed) = integer_scalar_shape(lhs_type).ok_or_else(|| {
        InfrastructureFailure::wasm_generation(format!(
            "Wasm integer comparison received non-integer lhs {lhs_type:?}"
        ))
    })?;
    let (rhs_bits, rhs_signed) = integer_scalar_shape(rhs_type).ok_or_else(|| {
        InfrastructureFailure::wasm_generation(format!(
            "Wasm integer comparison received non-integer rhs {rhs_type:?}"
        ))
    })?;
    let lhs_abi = integer_abi(lhs_bits, lhs_type, context)?;
    let rhs_abi = integer_abi(rhs_bits, rhs_type, context)?;

    // Equal signedness lets same-carrier values use the native opcode without widening.
    if lhs_signed == rhs_signed && lhs_abi == rhs_abi {
        ensure_local_abi(lhs, lhs_abi, context, "integer comparison")?;
        ensure_local_abi(rhs, rhs_abi, context, "integer comparison")?;
        function.instruction(&Instruction::LocalGet(local_index(lhs, context)?));
        function.instruction(&Instruction::LocalGet(local_index(rhs, context)?));
        emit_integer_compare_opcode(function, lhs_abi, op, !lhs_signed);
        return Ok(());
    }

    let mixed_u64 = lhs_signed != rhs_signed
        && ((!lhs_signed && lhs_bits == 64) || (!rhs_signed && rhs_bits == 64));

    if mixed_u64 && matches!(op, WasmScalarComparisonOp::Eq | WasmScalarComparisonOp::Ne) {
        let (signed_local, signed_type, unsigned_local, unsigned_type) = if lhs_signed {
            (lhs, lhs_type, rhs, rhs_type)
        } else {
            (rhs, rhs_type, lhs, lhs_type)
        };
        emit_integer_as_i64(function, signed_local, signed_type, context)?;
        function.instruction(&Instruction::I64Const(0));
        function.instruction(&Instruction::I64LtS);
        if op == WasmScalarComparisonOp::Eq {
            function.instruction(&Instruction::I32Eqz);
        }
        emit_integer_as_i64(function, signed_local, signed_type, context)?;
        emit_integer_as_i64(function, unsigned_local, unsigned_type, context)?;
        emit_integer_compare_opcode(function, WasmAbiType::I64, op, false);
        function.instruction(if op == WasmScalarComparisonOp::Eq {
            &Instruction::I32And
        } else {
            &Instruction::I32Or
        });
        return Ok(());
    }

    if mixed_u64 {
        let (signed_local, signed_type, unsigned_local, unsigned_type, signed_is_left) =
            if lhs_signed {
                (lhs, lhs_type, rhs, rhs_type, true)
            } else {
                (rhs, rhs_type, lhs, lhs_type, false)
            };
        let signed_op = if signed_is_left {
            op
        } else {
            invert_ordered_op(op)?
        };
        emit_signed_u64_ordered_compare(
            function,
            signed_local,
            signed_type,
            unsigned_local,
            unsigned_type,
            signed_op,
            context,
        )?;
        return Ok(());
    }

    emit_integer_as_i64(function, lhs, lhs_type, context)?;
    emit_integer_as_i64(function, rhs, rhs_type, context)?;
    emit_integer_compare_opcode(function, WasmAbiType::I64, op, !lhs_signed && !rhs_signed);
    Ok(())
}

fn emit_signed_u64_ordered_compare(
    function: &mut Function,
    signed_local: WasmLirLocalId,
    signed_type: WasmScalarComparisonType,
    unsigned_local: WasmLirLocalId,
    unsigned_type: WasmScalarComparisonType,
    op: WasmScalarComparisonOp,
    context: &LirBodyEmitContext<'_>,
) -> Result<(), InfrastructureFailure> {
    emit_integer_as_i64(function, signed_local, signed_type, context)?;
    function.instruction(&Instruction::I64Const(0));
    function.instruction(&Instruction::I64LtS);
    if matches!(op, WasmScalarComparisonOp::Gt | WasmScalarComparisonOp::Ge) {
        function.instruction(&Instruction::I32Eqz);
    }

    emit_integer_as_i64(function, signed_local, signed_type, context)?;
    emit_integer_as_i64(function, unsigned_local, unsigned_type, context)?;
    emit_integer_ordered_opcode(function, WasmAbiType::I64, ordered_compare_kind(op), true);
    function.instruction(
        if matches!(op, WasmScalarComparisonOp::Lt | WasmScalarComparisonOp::Le) {
            &Instruction::I32Or
        } else {
            &Instruction::I32And
        },
    );
    Ok(())
}

fn emit_integer_as_i64(
    function: &mut Function,
    local: WasmLirLocalId,
    scalar_type: WasmScalarComparisonType,
    context: &LirBodyEmitContext<'_>,
) -> Result<(), InfrastructureFailure> {
    let (bits, signed) = integer_scalar_shape(scalar_type).ok_or_else(|| {
        InfrastructureFailure::wasm_generation(format!(
            "Wasm expected an integer scalar type, found {scalar_type:?} in {:?}",
            context.function_id
        ))
    })?;
    let expected_abi = integer_abi(bits, scalar_type, context)?;
    ensure_local_abi(local, expected_abi, context, "integer comparison")?;
    function.instruction(&Instruction::LocalGet(local_index(local, context)?));
    if bits <= 32 {
        function.instruction(if signed {
            &Instruction::I64ExtendI32S
        } else {
            &Instruction::I64ExtendI32U
        });
    }
    Ok(())
}

fn emit_float_as_native(
    function: &mut Function,
    local: WasmLirLocalId,
    scalar_type: WasmScalarComparisonType,
    context: &LirBodyEmitContext<'_>,
) -> Result<u8, InfrastructureFailure> {
    let bits = float_width(scalar_type)?;
    let expected_abi = match bits {
        32 => WasmAbiType::F32,
        64 => WasmAbiType::F64,
        _ => {
            return Err(InfrastructureFailure::wasm_generation(format!(
                "Wasm scalar comparison cannot use F{bits} in {:?}",
                context.function_id
            )));
        }
    };
    ensure_local_abi(local, expected_abi, context, "float comparison")?;
    function.instruction(&Instruction::LocalGet(local_index(local, context)?));
    Ok(bits)
}

fn emit_float_as_f64(
    function: &mut Function,
    local: WasmLirLocalId,
    scalar_type: WasmScalarComparisonType,
    context: &LirBodyEmitContext<'_>,
) -> Result<(), InfrastructureFailure> {
    let bits = emit_float_as_native(function, local, scalar_type, context)?;
    if bits == 32 {
        function.instruction(&Instruction::F64PromoteF32);
    }
    Ok(())
}

fn emit_float_compare(
    function: &mut Function,
    bits: u8,
    op: WasmScalarComparisonOp,
    context: &LirBodyEmitContext<'_>,
) -> Result<(), InfrastructureFailure> {
    let instruction = match bits {
        32 => match op {
            WasmScalarComparisonOp::Eq => &Instruction::F32Eq,
            WasmScalarComparisonOp::Ne => &Instruction::F32Ne,
            WasmScalarComparisonOp::Lt => &Instruction::F32Lt,
            WasmScalarComparisonOp::Le => &Instruction::F32Le,
            WasmScalarComparisonOp::Gt => &Instruction::F32Gt,
            WasmScalarComparisonOp::Ge => &Instruction::F32Ge,
        },
        64 => match op {
            WasmScalarComparisonOp::Eq => &Instruction::F64Eq,
            WasmScalarComparisonOp::Ne => &Instruction::F64Ne,
            WasmScalarComparisonOp::Lt => &Instruction::F64Lt,
            WasmScalarComparisonOp::Le => &Instruction::F64Le,
            WasmScalarComparisonOp::Gt => &Instruction::F64Gt,
            WasmScalarComparisonOp::Ge => &Instruction::F64Ge,
        },
        _ => {
            return Err(InfrastructureFailure::wasm_generation(format!(
                "Wasm scalar comparison cannot use F{bits} in {:?}",
                context.function_id
            )));
        }
    };
    function.instruction(instruction);
    Ok(())
}

fn emit_integer_compare_opcode(
    function: &mut Function,
    abi: WasmAbiType,
    op: WasmScalarComparisonOp,
    unsigned: bool,
) {
    match op {
        WasmScalarComparisonOp::Eq => {
            function.instruction(match abi {
                WasmAbiType::I32 => &Instruction::I32Eq,
                WasmAbiType::I64 => &Instruction::I64Eq,
                _ => crate::compiler_bug!(
                    CompilerStage::BackendLowering,
                    "integer comparison requires an integer carrier"
                ),
            });
        }
        WasmScalarComparisonOp::Ne => {
            function.instruction(match abi {
                WasmAbiType::I32 => &Instruction::I32Ne,
                WasmAbiType::I64 => &Instruction::I64Ne,
                _ => crate::compiler_bug!(
                    CompilerStage::BackendLowering,
                    "integer comparison requires an integer carrier"
                ),
            });
        }
        WasmScalarComparisonOp::Lt
        | WasmScalarComparisonOp::Le
        | WasmScalarComparisonOp::Gt
        | WasmScalarComparisonOp::Ge => {
            emit_integer_ordered_opcode(function, abi, ordered_compare_kind(op), unsigned);
        }
    }
}

fn ordered_compare_kind(op: WasmScalarComparisonOp) -> OrderedCompareKind {
    match op {
        WasmScalarComparisonOp::Lt => OrderedCompareKind::Lt,
        WasmScalarComparisonOp::Le => OrderedCompareKind::Le,
        WasmScalarComparisonOp::Gt => OrderedCompareKind::Gt,
        WasmScalarComparisonOp::Ge => OrderedCompareKind::Ge,
        _ => crate::compiler_bug!(
            CompilerStage::BackendLowering,
            "only ordered comparisons have an ordered comparison kind"
        ),
    }
}

fn emit_integer_ordered_opcode(
    function: &mut Function,
    abi: WasmAbiType,
    kind: OrderedCompareKind,
    unsigned: bool,
) {
    let instruction = match abi {
        WasmAbiType::I32 => match (kind, unsigned) {
            (OrderedCompareKind::Lt, false) => &Instruction::I32LtS,
            (OrderedCompareKind::Le, false) => &Instruction::I32LeS,
            (OrderedCompareKind::Gt, false) => &Instruction::I32GtS,
            (OrderedCompareKind::Ge, false) => &Instruction::I32GeS,
            (OrderedCompareKind::Lt, true) => &Instruction::I32LtU,
            (OrderedCompareKind::Le, true) => &Instruction::I32LeU,
            (OrderedCompareKind::Gt, true) => &Instruction::I32GtU,
            (OrderedCompareKind::Ge, true) => &Instruction::I32GeU,
        },
        WasmAbiType::I64 => match (kind, unsigned) {
            (OrderedCompareKind::Lt, false) => &Instruction::I64LtS,
            (OrderedCompareKind::Le, false) => &Instruction::I64LeS,
            (OrderedCompareKind::Gt, false) => &Instruction::I64GtS,
            (OrderedCompareKind::Ge, false) => &Instruction::I64GeS,
            (OrderedCompareKind::Lt, true) => &Instruction::I64LtU,
            (OrderedCompareKind::Le, true) => &Instruction::I64LeU,
            (OrderedCompareKind::Gt, true) => &Instruction::I64GtU,
            (OrderedCompareKind::Ge, true) => &Instruction::I64GeU,
        },
        _ => crate::compiler_bug!(
            CompilerStage::BackendLowering,
            "integer comparison requires an integer carrier"
        ),
    };
    function.instruction(instruction);
}

fn integer_scalar_shape(scalar_type: WasmScalarComparisonType) -> Option<(u8, bool)> {
    match scalar_type {
        WasmScalarComparisonType::SignedInteger(bits) => Some((bits, true)),
        WasmScalarComparisonType::UnsignedInteger(bits) => Some((bits, false)),
        WasmScalarComparisonType::Float(_) => None,
    }
}

fn integer_abi(
    bits: u8,
    scalar_type: WasmScalarComparisonType,
    context: &LirBodyEmitContext<'_>,
) -> Result<WasmAbiType, InfrastructureFailure> {
    match bits {
        8 | 16 | 32 => Ok(WasmAbiType::I32),
        64 => Ok(WasmAbiType::I64),
        _ => crate::compiler_bug!(
            CompilerStage::BackendLowering,
            "Wasm scalar comparison received invalid integer type {scalar_type:?} in {:?}",
            context.function_id
        ),
    }
}

fn float_width(scalar_type: WasmScalarComparisonType) -> Result<u8, InfrastructureFailure> {
    match scalar_type {
        WasmScalarComparisonType::Float(bits) => Ok(bits),
        _ => Err(InfrastructureFailure::wasm_generation(format!(
            "Wasm expected a float scalar type, found {scalar_type:?}"
        ))),
    }
}

pub(super) fn ensure_local_abi(
    local: WasmLirLocalId,
    expected: WasmAbiType,
    context: &LirBodyEmitContext<'_>,
    operation: &str,
) -> Result<(), InfrastructureFailure> {
    let actual = local_type(local, context, operation)?;
    if actual != expected {
        return Err(InfrastructureFailure::wasm_generation(format!(
            "Wasm {operation} expected {expected:?}, found {actual:?} for {local:?} in {:?}",
            context.function_id
        )));
    }
    Ok(())
}

fn invert_ordered_op(
    op: WasmScalarComparisonOp,
) -> Result<WasmScalarComparisonOp, InfrastructureFailure> {
    match op {
        WasmScalarComparisonOp::Lt => Ok(WasmScalarComparisonOp::Gt),
        WasmScalarComparisonOp::Le => Ok(WasmScalarComparisonOp::Ge),
        WasmScalarComparisonOp::Gt => Ok(WasmScalarComparisonOp::Lt),
        WasmScalarComparisonOp::Ge => Ok(WasmScalarComparisonOp::Le),
        _ => Err(InfrastructureFailure::wasm_generation(
            "Wasm mixed signed/unsigned comparison requires an ordering operator".to_owned(),
        )),
    }
}

pub(super) fn local_type(
    local_id: WasmLirLocalId,
    context: &LirBodyEmitContext<'_>,
    label: &str,
) -> Result<WasmAbiType, InfrastructureFailure> {
    context
        .local_type_by_id
        .get(&local_id)
        .copied()
        .ok_or_else(|| {
            InfrastructureFailure::wasm_generation(format!(
                "Wasm emission missing local type for {label} {:?} in function {:?}",
                local_id, context.function_id
            ))
        })
}

pub(super) fn local_index(
    local_id: WasmLirLocalId,
    context: &LirBodyEmitContext<'_>,
) -> Result<u32, InfrastructureFailure> {
    // WHAT: resolve LIR local ids to final Wasm local indices.
    // WHY: keeping this lookup centralized guarantees consistent error diagnostics.
    context
        .local_index_by_id
        .get(&local_id)
        .copied()
        .ok_or_else(|| {
            InfrastructureFailure::wasm_generation(format!(
                "Wasm emission missing local index for {:?} in function {:?}",
                local_id, context.function_id
            ))
        })
}

pub(super) fn helper_index(
    plan: &WasmEmitPlan,
    helper: WasmRuntimeHelper,
) -> Result<u32, InfrastructureFailure> {
    // WHAT: resolve synthesized helper to its planned function index.
    // WHY: helper calls are encoded as direct calls and must match plan indices exactly.
    plan.helper_indices.get(&helper).copied().ok_or_else(|| {
        InfrastructureFailure::wasm_generation(format!(
            "Wasm emission missing helper function index for {}",
            crate::backends::wasm::emit::sections::helper_name(helper)
        ))
    })
}
