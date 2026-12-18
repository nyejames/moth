//! Synthesized runtime helper function emission.

use crate::backends::wasm::emit::sections::WasmEmitPlan;
use crate::backends::wasm::runtime::strings::WasmRuntimeHelper;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::compiler_errors::InfrastructureFailure;
use wasm_encoder::{Function, Instruction, MemArg, ValType};

pub(crate) fn emit_helper_function(
    helper: WasmRuntimeHelper,
    plan: &WasmEmitPlan,
) -> Result<Function, InfrastructureFailure> {
    // Pure numeric helpers have no dependency on linear memory or the allocator.
    match helper {
        WasmRuntimeHelper::FloatPower => return Ok(super::float_power::emit_float_power()),
        WasmRuntimeHelper::FloatRemainder => {
            return Ok(super::float_remainder::emit_float_remainder());
        }
        WasmRuntimeHelper::F32ToF16Bits => {
            return Ok(super::binary16::emit_f32_to_f16_bits());
        }
        WasmRuntimeHelper::F16BitsToF32 => {
            return Ok(super::binary16::emit_f16_bits_to_f32());
        }
        WasmRuntimeHelper::FloatToDecimal => {
            return super::float_format::emit_float_to_decimal(plan);
        }
        _ => {}
    }

    // WHAT: helpers share one bump-allocation/global model.
    // WHY: runtime helpers use this common model without ownership-specific specialization.
    let heap_top_global = plan.heap_top_global_index.ok_or_else(|| {
        InfrastructureFailure::wasm_generation(
            "Wasm emission expected heap_top global while synthesizing runtime helpers",
        )
    })?;

    let alloc_index = plan
        .helper_indices
        .get(&WasmRuntimeHelper::Alloc)
        .copied()
        .ok_or_else(|| {
            InfrastructureFailure::wasm_generation("Wasm emission missing rt_alloc helper index")
        })?;
    if helper == WasmRuntimeHelper::StringFromFloat {
        return super::float_format::emit_string_from_float(plan, alloc_index);
    }
    match helper {
        WasmRuntimeHelper::StringFromChar => {
            return Ok(super::text_helpers::from_char(alloc_index));
        }
        WasmRuntimeHelper::StringScan => return Ok(super::text_helpers::scan()),
        _ => {}
    }

    // Vec-handle helpers have their own focused emitter.
    if matches!(
        helper,
        WasmRuntimeHelper::VecNew
            | WasmRuntimeHelper::VecPushHandle
            | WasmRuntimeHelper::VecLen
            | WasmRuntimeHelper::VecGet
    ) {
        return Ok(super::vec_helpers::emit_vec_helper(helper, alloc_index));
    }

    // Local declarations: each helper declares only non-parameter locals.
    // Named constants below document the local index layout per helper.
    let mut function = match helper {
        WasmRuntimeHelper::Alloc => {
            // param 0: size | locals 1..4: old_top, new_top, needed_pages, current_pages
            Function::new(vec![(4, ValType::I32)])
        }
        WasmRuntimeHelper::StringNewBuffer => {
            // no params  |  local 0: buffer_handle (scratch)
            Function::new(vec![(1, ValType::I32)])
        }
        WasmRuntimeHelper::StringPushLiteral => {
            // param 0: buffer, param 1: src_ptr, param 2: src_len
            // local 3: new_len, local 4: new_cap, local 5: new_region
            Function::new(vec![(3, ValType::I32)])
        }
        WasmRuntimeHelper::StringPushHandle => {
            // param 0: buffer, param 1: source_handle
            // local 2: src_ptr, local 3: src_len, local 4: new_len, local 5: new_cap, local 6: new_region
            Function::new(vec![(5, ValType::I32)])
        }
        WasmRuntimeHelper::StringFinish => {
            // param 0: buffer  |  local 1: result_handle (scratch)
            Function::new(vec![(1, ValType::I32)])
        }
        WasmRuntimeHelper::StringEqual => {
            // param 0: lhs handle, param 1: rhs handle
            // locals 2..7: lhs_ptr, rhs_ptr, lhs_len, rhs_len, index, result
            Function::new(vec![(6, ValType::I32)])
        }
        WasmRuntimeHelper::StringFromI64 => {
            // param 0: value_i64 | locals 1..5: buffer_handle, region, cursor, digit_count, negative
            // local 6: unsigned magnitude
            Function::new(vec![(5, ValType::I32), (1, ValType::I64)])
        }
        WasmRuntimeHelper::StringFromU64 => {
            // param 0: value_u64 | locals 1..4: buffer_handle, region, cursor, digit_count
            // local 5: unsigned magnitude
            Function::new(vec![(4, ValType::I32), (1, ValType::I64)])
        }
        WasmRuntimeHelper::StringPtr
        | WasmRuntimeHelper::StringLen
        | WasmRuntimeHelper::Release
        | WasmRuntimeHelper::DropIfOwned => Function::new(Vec::new()),
        WasmRuntimeHelper::VecNew
        | WasmRuntimeHelper::VecPushHandle
        | WasmRuntimeHelper::VecLen
        | WasmRuntimeHelper::VecGet => {
            crate::compiler_bug!(
                CompilerStage::BackendLowering,
                "vec helpers are dispatched early to vec_helpers::emit_vec_helper"
            )
        }
        WasmRuntimeHelper::FloatPower
        | WasmRuntimeHelper::FloatRemainder
        | WasmRuntimeHelper::F32ToF16Bits
        | WasmRuntimeHelper::F16BitsToF32
        | WasmRuntimeHelper::FloatToDecimal
        | WasmRuntimeHelper::StringFromChar
        | WasmRuntimeHelper::StringScan
        | WasmRuntimeHelper::StringFromFloat => {
            crate::compiler_bug!(
                CompilerStage::BackendLowering,
                "numeric/string formatters are dispatched to their focused emitters"
            )
        }
    };

    match helper {
        WasmRuntimeHelper::Alloc => {
            // WHAT: return the current heap address and advance the bump pointer.
            // WHY: runtime objects may exceed the initial memory, so grow before publishing an
            //      allocation that would otherwise make its first memory access trap.
            const SIZE: u32 = 0;
            const OLD_TOP: u32 = 1;
            const NEW_TOP: u32 = 2;
            const NEEDED_PAGES: u32 = 3;
            const CURRENT_PAGES: u32 = 4;

            function.instruction(&Instruction::GlobalGet(heap_top_global));
            function.instruction(&Instruction::LocalTee(OLD_TOP));
            function.instruction(&Instruction::LocalGet(SIZE));
            function.instruction(&Instruction::I32Add);
            function.instruction(&Instruction::LocalTee(NEW_TOP));

            // Reject address-space wraparound instead of returning a pointer below heap_top.
            function.instruction(&Instruction::LocalGet(OLD_TOP));
            function.instruction(&Instruction::I32LtU);
            function.instruction(&Instruction::If(wasm_encoder::BlockType::Empty));
            function.instruction(&Instruction::Unreachable);
            function.instruction(&Instruction::End);

            // needed_pages = ceil(new_top / 65536), without overflowing the rounding addition.
            function.instruction(&Instruction::LocalGet(NEW_TOP));
            function.instruction(&Instruction::I32Const(16));
            function.instruction(&Instruction::I32ShrU);
            function.instruction(&Instruction::LocalGet(NEW_TOP));
            function.instruction(&Instruction::I32Const(0xffff));
            function.instruction(&Instruction::I32And);
            function.instruction(&Instruction::I32Eqz);
            function.instruction(&Instruction::I32Eqz);
            function.instruction(&Instruction::I32Add);
            function.instruction(&Instruction::LocalSet(NEEDED_PAGES));

            function.instruction(&Instruction::MemorySize(0));
            function.instruction(&Instruction::LocalSet(CURRENT_PAGES));
            function.instruction(&Instruction::LocalGet(NEEDED_PAGES));
            function.instruction(&Instruction::LocalGet(CURRENT_PAGES));
            function.instruction(&Instruction::I32GtU);
            function.instruction(&Instruction::If(wasm_encoder::BlockType::Empty));
            function.instruction(&Instruction::LocalGet(NEEDED_PAGES));
            function.instruction(&Instruction::LocalGet(CURRENT_PAGES));
            function.instruction(&Instruction::I32Sub);
            function.instruction(&Instruction::MemoryGrow(0));
            function.instruction(&Instruction::I32Const(-1));
            function.instruction(&Instruction::I32Eq);
            function.instruction(&Instruction::If(wasm_encoder::BlockType::Empty));
            function.instruction(&Instruction::Unreachable);
            function.instruction(&Instruction::End);
            function.instruction(&Instruction::End);

            function.instruction(&Instruction::LocalGet(NEW_TOP));
            function.instruction(&Instruction::GlobalSet(heap_top_global));
            function.instruction(&Instruction::LocalGet(OLD_TOP));
            function.instruction(&Instruction::Return);
        }
        WasmRuntimeHelper::StringNewBuffer => {
            // WHAT: allocate and initialize a 12-byte `{content_ptr, content_len, capacity}` buffer header.
            // WHY: the 3-field layout supports true append semantics for multi-fragment concatenation.
            //
            // Buffer layout (12 bytes):
            //   offset 0: content_ptr  (i32) — pointer to accumulated bytes region
            //   offset 4: content_len  (i32) — current byte count
            //   offset 8: capacity     (i32) — allocated byte capacity of the content region
            const BUFFER_HANDLE: u32 = 0;

            function.instruction(&Instruction::I32Const(12));
            function.instruction(&Instruction::Call(alloc_index));
            function.instruction(&Instruction::LocalTee(BUFFER_HANDLE));
            // Initialize content_ptr = 0
            function.instruction(&Instruction::I32Const(0));
            function.instruction(&Instruction::I32Store(memarg(0)));
            function.instruction(&Instruction::LocalGet(BUFFER_HANDLE));
            // Initialize content_len = 0
            function.instruction(&Instruction::I32Const(0));
            function.instruction(&Instruction::I32Store(memarg(4)));
            function.instruction(&Instruction::LocalGet(BUFFER_HANDLE));
            // Initialize capacity = 0
            function.instruction(&Instruction::I32Const(0));
            function.instruction(&Instruction::I32Store(memarg(8)));
            function.instruction(&Instruction::LocalGet(BUFFER_HANDLE));
            function.instruction(&Instruction::Return);
        }
        WasmRuntimeHelper::StringPushLiteral => {
            // WHAT: append static literal bytes into the buffer's content region.
            // WHY: true append semantics — multi-fragment templates produce concatenated output.
            const BUFFER: u32 = 0;
            const SRC_PTR: u32 = 1;
            const SRC_LEN: u32 = 2;
            const NEW_LEN: u32 = 3;
            const NEW_CAP: u32 = 4;
            const NEW_REGION: u32 = 5;

            // new_len = content_len + src_len
            function.instruction(&Instruction::LocalGet(BUFFER));
            function.instruction(&Instruction::I32Load(memarg(4)));
            function.instruction(&Instruction::LocalGet(SRC_LEN));
            function.instruction(&Instruction::I32Add);
            function.instruction(&Instruction::LocalSet(NEW_LEN));

            // Trap when content_len + src_len wraps u32, before any header or buffer write.
            // The doubling bound is checked only on the growth path, where new_len * 2 is computed.
            function.instruction(&Instruction::LocalGet(NEW_LEN));
            function.instruction(&Instruction::LocalGet(BUFFER));
            function.instruction(&Instruction::I32Load(memarg(4)));
            function.instruction(&Instruction::I32LtU);
            function.instruction(&Instruction::If(wasm_encoder::BlockType::Empty));
            {
                function.instruction(&Instruction::Unreachable);
            }
            function.instruction(&Instruction::End);

            // if new_len > capacity, grow
            function.instruction(&Instruction::LocalGet(NEW_LEN));
            function.instruction(&Instruction::LocalGet(BUFFER));
            function.instruction(&Instruction::I32Load(memarg(8)));
            function.instruction(&Instruction::I32GtU);
            function.instruction(&Instruction::If(wasm_encoder::BlockType::Empty));
            {
                // Trap before the growth product new_len * 2 is computed, when it would wrap u32.
                // Growth keeps the doubling policy; this bounds only the physical capacity product.
                function.instruction(&Instruction::LocalGet(NEW_LEN));
                function.instruction(&Instruction::I32Const(0x7FFF_FFFF));
                function.instruction(&Instruction::I32GtU);
                function.instruction(&Instruction::If(wasm_encoder::BlockType::Empty));
                {
                    function.instruction(&Instruction::Unreachable);
                }
                function.instruction(&Instruction::End);

                // new_cap = new_len * 2 (simple growth policy)
                function.instruction(&Instruction::LocalGet(NEW_LEN));
                function.instruction(&Instruction::I32Const(2));
                function.instruction(&Instruction::I32Mul);
                function.instruction(&Instruction::LocalSet(NEW_CAP));

                // new_region = rt_alloc(new_cap)
                function.instruction(&Instruction::LocalGet(NEW_CAP));
                function.instruction(&Instruction::Call(alloc_index));
                function.instruction(&Instruction::LocalSet(NEW_REGION));

                // memory.copy(new_region, old content_ptr, content_len)
                function.instruction(&Instruction::LocalGet(NEW_REGION));
                function.instruction(&Instruction::LocalGet(BUFFER));
                function.instruction(&Instruction::I32Load(memarg(0)));
                function.instruction(&Instruction::LocalGet(BUFFER));
                function.instruction(&Instruction::I32Load(memarg(4)));
                function.instruction(&Instruction::MemoryCopy {
                    src_mem: 0,
                    dst_mem: 0,
                });

                // buffer.content_ptr = new_region
                function.instruction(&Instruction::LocalGet(BUFFER));
                function.instruction(&Instruction::LocalGet(NEW_REGION));
                function.instruction(&Instruction::I32Store(memarg(0)));

                // buffer.capacity = new_cap
                function.instruction(&Instruction::LocalGet(BUFFER));
                function.instruction(&Instruction::LocalGet(NEW_CAP));
                function.instruction(&Instruction::I32Store(memarg(8)));
            }
            function.instruction(&Instruction::End);

            // Trap when content_ptr + new_len wraps u32, before the append copy writes the tail.
            function.instruction(&Instruction::LocalGet(BUFFER));
            function.instruction(&Instruction::I32Load(memarg(0)));
            function.instruction(&Instruction::LocalGet(NEW_LEN));
            function.instruction(&Instruction::I32Add);
            function.instruction(&Instruction::LocalGet(BUFFER));
            function.instruction(&Instruction::I32Load(memarg(0)));
            function.instruction(&Instruction::I32LtU);
            function.instruction(&Instruction::If(wasm_encoder::BlockType::Empty));
            {
                function.instruction(&Instruction::Unreachable);
            }
            function.instruction(&Instruction::End);

            // memory.copy(content_ptr + content_len, src_ptr, src_len)
            function.instruction(&Instruction::LocalGet(BUFFER));
            function.instruction(&Instruction::I32Load(memarg(0)));
            function.instruction(&Instruction::LocalGet(BUFFER));
            function.instruction(&Instruction::I32Load(memarg(4)));
            function.instruction(&Instruction::I32Add);
            function.instruction(&Instruction::LocalGet(SRC_PTR));
            function.instruction(&Instruction::LocalGet(SRC_LEN));
            function.instruction(&Instruction::MemoryCopy {
                src_mem: 0,
                dst_mem: 0,
            });

            // buffer.content_len = new_len
            function.instruction(&Instruction::LocalGet(BUFFER));
            function.instruction(&Instruction::LocalGet(NEW_LEN));
            function.instruction(&Instruction::I32Store(memarg(4)));

            function.instruction(&Instruction::Return);
        }
        WasmRuntimeHelper::StringPushHandle => {
            // WHAT: read {ptr, len} from a finalized string handle and append those bytes.
            // WHY: handle concatenation uses the same grow+copy model as literal push.
            const BUFFER: u32 = 0;
            const SOURCE_HANDLE: u32 = 1;
            const SRC_PTR: u32 = 2;
            const SRC_LEN: u32 = 3;
            const NEW_LEN: u32 = 4;
            const NEW_CAP: u32 = 5;
            const NEW_REGION: u32 = 6;

            // src_ptr = source_handle.ptr (offset 0)
            function.instruction(&Instruction::LocalGet(SOURCE_HANDLE));
            function.instruction(&Instruction::I32Load(memarg(0)));
            function.instruction(&Instruction::LocalSet(SRC_PTR));
            // src_len = source_handle.len (offset 4)
            function.instruction(&Instruction::LocalGet(SOURCE_HANDLE));
            function.instruction(&Instruction::I32Load(memarg(4)));
            function.instruction(&Instruction::LocalSet(SRC_LEN));

            // new_len = content_len + src_len
            function.instruction(&Instruction::LocalGet(BUFFER));
            function.instruction(&Instruction::I32Load(memarg(4)));
            function.instruction(&Instruction::LocalGet(SRC_LEN));
            function.instruction(&Instruction::I32Add);
            function.instruction(&Instruction::LocalSet(NEW_LEN));

            // Trap when content_len + src_len wraps u32, before any header or buffer write.
            // The doubling bound is checked only on the growth path, where new_len * 2 is computed.
            function.instruction(&Instruction::LocalGet(NEW_LEN));
            function.instruction(&Instruction::LocalGet(BUFFER));
            function.instruction(&Instruction::I32Load(memarg(4)));
            function.instruction(&Instruction::I32LtU);
            function.instruction(&Instruction::If(wasm_encoder::BlockType::Empty));
            {
                function.instruction(&Instruction::Unreachable);
            }
            function.instruction(&Instruction::End);

            // if new_len > capacity, grow
            function.instruction(&Instruction::LocalGet(NEW_LEN));
            function.instruction(&Instruction::LocalGet(BUFFER));
            function.instruction(&Instruction::I32Load(memarg(8)));
            function.instruction(&Instruction::I32GtU);
            function.instruction(&Instruction::If(wasm_encoder::BlockType::Empty));
            {
                // Trap before the growth product new_len * 2 is computed, when it would wrap u32.
                // Growth keeps the doubling policy; this bounds only the physical capacity product.
                function.instruction(&Instruction::LocalGet(NEW_LEN));
                function.instruction(&Instruction::I32Const(0x7FFF_FFFF));
                function.instruction(&Instruction::I32GtU);
                function.instruction(&Instruction::If(wasm_encoder::BlockType::Empty));
                {
                    function.instruction(&Instruction::Unreachable);
                }
                function.instruction(&Instruction::End);

                function.instruction(&Instruction::LocalGet(NEW_LEN));
                function.instruction(&Instruction::I32Const(2));
                function.instruction(&Instruction::I32Mul);
                function.instruction(&Instruction::LocalSet(NEW_CAP));

                function.instruction(&Instruction::LocalGet(NEW_CAP));
                function.instruction(&Instruction::Call(alloc_index));
                function.instruction(&Instruction::LocalSet(NEW_REGION));

                function.instruction(&Instruction::LocalGet(NEW_REGION));
                function.instruction(&Instruction::LocalGet(BUFFER));
                function.instruction(&Instruction::I32Load(memarg(0)));
                function.instruction(&Instruction::LocalGet(BUFFER));
                function.instruction(&Instruction::I32Load(memarg(4)));
                function.instruction(&Instruction::MemoryCopy {
                    src_mem: 0,
                    dst_mem: 0,
                });

                function.instruction(&Instruction::LocalGet(BUFFER));
                function.instruction(&Instruction::LocalGet(NEW_REGION));
                function.instruction(&Instruction::I32Store(memarg(0)));

                function.instruction(&Instruction::LocalGet(BUFFER));
                function.instruction(&Instruction::LocalGet(NEW_CAP));
                function.instruction(&Instruction::I32Store(memarg(8)));
            }
            function.instruction(&Instruction::End);

            // Trap when content_ptr + new_len wraps u32, before the append copy writes the tail.
            function.instruction(&Instruction::LocalGet(BUFFER));
            function.instruction(&Instruction::I32Load(memarg(0)));
            function.instruction(&Instruction::LocalGet(NEW_LEN));
            function.instruction(&Instruction::I32Add);
            function.instruction(&Instruction::LocalGet(BUFFER));
            function.instruction(&Instruction::I32Load(memarg(0)));
            function.instruction(&Instruction::I32LtU);
            function.instruction(&Instruction::If(wasm_encoder::BlockType::Empty));
            {
                function.instruction(&Instruction::Unreachable);
            }
            function.instruction(&Instruction::End);

            // memory.copy(content_ptr + content_len, src_ptr, src_len)
            function.instruction(&Instruction::LocalGet(BUFFER));
            function.instruction(&Instruction::I32Load(memarg(0)));
            function.instruction(&Instruction::LocalGet(BUFFER));
            function.instruction(&Instruction::I32Load(memarg(4)));
            function.instruction(&Instruction::I32Add);
            function.instruction(&Instruction::LocalGet(SRC_PTR));
            function.instruction(&Instruction::LocalGet(SRC_LEN));
            function.instruction(&Instruction::MemoryCopy {
                src_mem: 0,
                dst_mem: 0,
            });

            // buffer.content_len = new_len
            function.instruction(&Instruction::LocalGet(BUFFER));
            function.instruction(&Instruction::LocalGet(NEW_LEN));
            function.instruction(&Instruction::I32Store(memarg(4)));

            function.instruction(&Instruction::Return);
        }
        WasmRuntimeHelper::StringFinish => {
            // WHAT: allocate 8-byte finalized string handle {ptr, len} from buffer state.
            // WHY: finalized strings have a simpler 2-field layout for host ABI compatibility.
            //
            // Finalized string layout (8 bytes):
            //   offset 0: ptr (i32) — pointer to UTF-8 byte content
            //   offset 4: len (i32) — byte length
            const BUFFER: u32 = 0;
            const RESULT_HANDLE: u32 = 1;

            // result_handle = rt_alloc(8)
            function.instruction(&Instruction::I32Const(8));
            function.instruction(&Instruction::Call(alloc_index));
            function.instruction(&Instruction::LocalSet(RESULT_HANDLE));

            // result_handle.ptr = buffer.content_ptr
            function.instruction(&Instruction::LocalGet(RESULT_HANDLE));
            function.instruction(&Instruction::LocalGet(BUFFER));
            function.instruction(&Instruction::I32Load(memarg(0)));
            function.instruction(&Instruction::I32Store(memarg(0)));

            // result_handle.len = buffer.content_len
            function.instruction(&Instruction::LocalGet(RESULT_HANDLE));
            function.instruction(&Instruction::LocalGet(BUFFER));
            function.instruction(&Instruction::I32Load(memarg(4)));
            function.instruction(&Instruction::I32Store(memarg(4)));

            function.instruction(&Instruction::LocalGet(RESULT_HANDLE));
            function.instruction(&Instruction::Return);
        }
        WasmRuntimeHelper::StringPtr => {
            // WHAT: read ptr field from finalized 8-byte string handle.
            const HANDLE: u32 = 0;
            function.instruction(&Instruction::LocalGet(HANDLE));
            function.instruction(&Instruction::I32Load(memarg(0)));
            function.instruction(&Instruction::Return);
        }
        WasmRuntimeHelper::StringLen => {
            // WHAT: read len field from finalized 8-byte string handle.
            const HANDLE: u32 = 0;
            function.instruction(&Instruction::LocalGet(HANDLE));
            function.instruction(&Instruction::I32Load(memarg(4)));
            function.instruction(&Instruction::Return);
        }
        WasmRuntimeHelper::StringEqual => {
            // WHAT: compare finalized strings by UTF-8 byte content.
            // WHY: handles are addresses, so identity comparison would make equal strings
            // compare unequal whenever they were materialized through different allocations.
            const LHS: u32 = 0;
            const RHS: u32 = 1;
            const LHS_PTR: u32 = 2;
            const RHS_PTR: u32 = 3;
            const LHS_LEN: u32 = 4;
            const RHS_LEN: u32 = 5;
            const INDEX: u32 = 6;
            const RESULT: u32 = 7;

            // Read the two finalized `{ptr, len}` headers.
            function.instruction(&Instruction::LocalGet(LHS));
            function.instruction(&Instruction::I32Load(memarg(0)));
            function.instruction(&Instruction::LocalSet(LHS_PTR));
            function.instruction(&Instruction::LocalGet(RHS));
            function.instruction(&Instruction::I32Load(memarg(0)));
            function.instruction(&Instruction::LocalSet(RHS_PTR));
            function.instruction(&Instruction::LocalGet(LHS));
            function.instruction(&Instruction::I32Load(memarg(4)));
            function.instruction(&Instruction::LocalSet(LHS_LEN));
            function.instruction(&Instruction::LocalGet(RHS));
            function.instruction(&Instruction::I32Load(memarg(4)));
            function.instruction(&Instruction::LocalSet(RHS_LEN));

            // RESULT is set on every path that leaves the comparison loop.
            function.instruction(&Instruction::I32Const(0));
            function.instruction(&Instruction::LocalSet(RESULT));

            // A length mismatch cannot compare equal. Otherwise compare each UTF-8 byte.
            function.instruction(&Instruction::Block(wasm_encoder::BlockType::Empty));
            function.instruction(&Instruction::LocalGet(LHS_LEN));
            function.instruction(&Instruction::LocalGet(RHS_LEN));
            function.instruction(&Instruction::I32Ne);
            function.instruction(&Instruction::If(wasm_encoder::BlockType::Empty));
            function.instruction(&Instruction::Br(1));
            function.instruction(&Instruction::End);

            function.instruction(&Instruction::I32Const(0));
            function.instruction(&Instruction::LocalSet(INDEX));
            function.instruction(&Instruction::Loop(wasm_encoder::BlockType::Empty));

            // End-of-input after equal lengths means the strings are equal.
            function.instruction(&Instruction::LocalGet(INDEX));
            function.instruction(&Instruction::LocalGet(LHS_LEN));
            function.instruction(&Instruction::I32GeU);
            function.instruction(&Instruction::If(wasm_encoder::BlockType::Empty));
            function.instruction(&Instruction::I32Const(1));
            function.instruction(&Instruction::LocalSet(RESULT));
            function.instruction(&Instruction::Br(2));
            function.instruction(&Instruction::End);

            // Compare one unsigned byte from each UTF-8 content region.
            function.instruction(&Instruction::LocalGet(LHS_PTR));
            function.instruction(&Instruction::LocalGet(INDEX));
            function.instruction(&Instruction::I32Add);
            function.instruction(&Instruction::I32Load8U(byte_memarg(0)));
            function.instruction(&Instruction::LocalGet(RHS_PTR));
            function.instruction(&Instruction::LocalGet(INDEX));
            function.instruction(&Instruction::I32Add);
            function.instruction(&Instruction::I32Load8U(byte_memarg(0)));
            function.instruction(&Instruction::I32Ne);
            function.instruction(&Instruction::If(wasm_encoder::BlockType::Empty));
            function.instruction(&Instruction::Br(2));
            function.instruction(&Instruction::End);

            function.instruction(&Instruction::LocalGet(INDEX));
            function.instruction(&Instruction::I32Const(1));
            function.instruction(&Instruction::I32Add);
            function.instruction(&Instruction::LocalSet(INDEX));
            function.instruction(&Instruction::Br(0));
            function.instruction(&Instruction::End);
            function.instruction(&Instruction::End);
            function.instruction(&Instruction::LocalGet(RESULT));
            function.instruction(&Instruction::Return);
        }
        WasmRuntimeHelper::StringFromI64 => {
            // WHAT: format a signed i64 as its canonical base-10 UTF-8 bytes.
            // WHY: numeric text conversion must preserve the full signed range, including
            //      i64::MIN, which has no positive signed i64 magnitude.
            let string_new_buffer_index = plan
                .helper_indices
                .get(&WasmRuntimeHelper::StringNewBuffer)
                .copied()
                .ok_or_else(|| {
                    InfrastructureFailure::wasm_generation(
                        "Wasm emission missing rt_string_new_buffer helper index",
                    )
                })?;
            let string_finish_index = plan
                .helper_indices
                .get(&WasmRuntimeHelper::StringFinish)
                .copied()
                .ok_or_else(|| {
                    InfrastructureFailure::wasm_generation(
                        "Wasm emission missing rt_string_finish helper index",
                    )
                })?;

            const VALUE_I64: u32 = 0;
            const BUFFER_HANDLE: u32 = 1;
            const REGION: u32 = 2;
            const CURSOR: u32 = 3;
            const DIGIT_COUNT: u32 = 4;
            const NEGATIVE: u32 = 5;
            const MAGNITUDE: u32 = 6;

            // Buffer helpers own the header/finalized string layout; allocate 20 bytes for the
            // longest signed i64 representation (minus sign plus 19 digits).
            function.instruction(&Instruction::Call(string_new_buffer_index));
            function.instruction(&Instruction::LocalSet(BUFFER_HANDLE));
            function.instruction(&Instruction::I32Const(20));
            function.instruction(&Instruction::Call(alloc_index));
            function.instruction(&Instruction::LocalSet(REGION));
            function.instruction(&Instruction::LocalGet(REGION));
            function.instruction(&Instruction::I32Const(19));
            function.instruction(&Instruction::I32Add);
            function.instruction(&Instruction::LocalSet(CURSOR));

            function.instruction(&Instruction::LocalGet(VALUE_I64));
            function.instruction(&Instruction::I64Const(0));
            function.instruction(&Instruction::I64LtS);
            function.instruction(&Instruction::LocalSet(NEGATIVE));

            // Select |value| using wrapping subtraction. For i64::MIN, this leaves the magnitude
            // as the unsigned bit pattern 0x8000... which the unsigned division below handles.
            function.instruction(&Instruction::I64Const(0));
            function.instruction(&Instruction::LocalGet(VALUE_I64));
            function.instruction(&Instruction::I64Sub);
            function.instruction(&Instruction::LocalGet(VALUE_I64));
            function.instruction(&Instruction::LocalGet(NEGATIVE));
            function.instruction(&Instruction::Select);
            function.instruction(&Instruction::LocalSet(MAGNITUDE));

            function.instruction(&Instruction::I32Const(0));
            function.instruction(&Instruction::LocalSet(DIGIT_COUNT));
            function.instruction(&Instruction::Loop(wasm_encoder::BlockType::Empty));
            function.instruction(&Instruction::LocalGet(CURSOR));
            function.instruction(&Instruction::LocalGet(MAGNITUDE));
            function.instruction(&Instruction::I64Const(10));
            function.instruction(&Instruction::I64RemU);
            function.instruction(&Instruction::I32WrapI64);
            function.instruction(&Instruction::I32Const(48));
            function.instruction(&Instruction::I32Add);
            function.instruction(&Instruction::I32Store8(byte_memarg(0)));

            function.instruction(&Instruction::LocalGet(CURSOR));
            function.instruction(&Instruction::I32Const(1));
            function.instruction(&Instruction::I32Sub);
            function.instruction(&Instruction::LocalSet(CURSOR));
            function.instruction(&Instruction::LocalGet(DIGIT_COUNT));
            function.instruction(&Instruction::I32Const(1));
            function.instruction(&Instruction::I32Add);
            function.instruction(&Instruction::LocalSet(DIGIT_COUNT));
            function.instruction(&Instruction::LocalGet(MAGNITUDE));
            function.instruction(&Instruction::I64Const(10));
            function.instruction(&Instruction::I64DivU);
            function.instruction(&Instruction::LocalSet(MAGNITUDE));

            // The do-while loop emits one digit for zero as well as for nonzero values.
            function.instruction(&Instruction::LocalGet(MAGNITUDE));
            function.instruction(&Instruction::I64Const(0));
            function.instruction(&Instruction::I64Ne);
            function.instruction(&Instruction::BrIf(0));
            function.instruction(&Instruction::End);

            function.instruction(&Instruction::LocalGet(NEGATIVE));
            function.instruction(&Instruction::If(wasm_encoder::BlockType::Empty));
            function.instruction(&Instruction::LocalGet(CURSOR));
            function.instruction(&Instruction::I32Const(45));
            function.instruction(&Instruction::I32Store8(byte_memarg(0)));
            function.instruction(&Instruction::End);

            // Store the suffix actually written; capacity is its usable byte length.
            function.instruction(&Instruction::LocalGet(BUFFER_HANDLE));
            function.instruction(&Instruction::LocalGet(CURSOR));
            function.instruction(&Instruction::I32Const(1));
            function.instruction(&Instruction::I32Add);
            function.instruction(&Instruction::LocalGet(NEGATIVE));
            function.instruction(&Instruction::I32Sub);
            function.instruction(&Instruction::I32Store(memarg(0)));
            function.instruction(&Instruction::LocalGet(BUFFER_HANDLE));
            function.instruction(&Instruction::LocalGet(DIGIT_COUNT));
            function.instruction(&Instruction::LocalGet(NEGATIVE));
            function.instruction(&Instruction::I32Add);
            function.instruction(&Instruction::I32Store(memarg(4)));
            function.instruction(&Instruction::LocalGet(BUFFER_HANDLE));
            function.instruction(&Instruction::LocalGet(DIGIT_COUNT));
            function.instruction(&Instruction::LocalGet(NEGATIVE));
            function.instruction(&Instruction::I32Add);
            function.instruction(&Instruction::I32Store(memarg(8)));

            function.instruction(&Instruction::LocalGet(BUFFER_HANDLE));
            function.instruction(&Instruction::Call(string_finish_index));
            function.instruction(&Instruction::Return);
        }
        WasmRuntimeHelper::StringFromU64 => {
            emit_string_from_u64(&mut function, plan, alloc_index)?;
        }
        WasmRuntimeHelper::Release | WasmRuntimeHelper::DropIfOwned => {
            // WHAT: release/drop helpers are conservative no-ops for both string and vec handles.
            // WHY: ownership-eliding and free semantics are not implemented; helpers do not free.
            function.instruction(&Instruction::Return);
        }
        WasmRuntimeHelper::VecNew
        | WasmRuntimeHelper::VecPushHandle
        | WasmRuntimeHelper::VecLen
        | WasmRuntimeHelper::VecGet => {
            crate::compiler_bug!(
                CompilerStage::BackendLowering,
                "vec helpers are dispatched early to vec_helpers::emit_vec_helper"
            )
        }
        WasmRuntimeHelper::FloatPower
        | WasmRuntimeHelper::FloatRemainder
        | WasmRuntimeHelper::F32ToF16Bits
        | WasmRuntimeHelper::F16BitsToF32
        | WasmRuntimeHelper::FloatToDecimal
        | WasmRuntimeHelper::StringFromChar
        | WasmRuntimeHelper::StringScan
        | WasmRuntimeHelper::StringFromFloat => {
            crate::compiler_bug!(
                CompilerStage::BackendLowering,
                "numeric/string formatters are dispatched to their focused emitters"
            )
        }
    }
    function.instruction(&Instruction::End);
    Ok(function)
}

fn emit_string_from_u64(
    function: &mut Function,
    plan: &WasmEmitPlan,
    alloc_index: u32,
) -> Result<(), InfrastructureFailure> {
    let string_new_buffer_index = plan
        .helper_indices
        .get(&WasmRuntimeHelper::StringNewBuffer)
        .copied()
        .ok_or_else(|| {
            InfrastructureFailure::wasm_generation(
                "Wasm emission missing rt_string_new_buffer helper index",
            )
        })?;
    let string_finish_index = plan
        .helper_indices
        .get(&WasmRuntimeHelper::StringFinish)
        .copied()
        .ok_or_else(|| {
            InfrastructureFailure::wasm_generation(
                "Wasm emission missing rt_string_finish helper index",
            )
        })?;

    const VALUE_I64: u32 = 0;
    const BUFFER_HANDLE: u32 = 1;
    const REGION: u32 = 2;
    const CURSOR: u32 = 3;
    const DIGIT_COUNT: u32 = 4;
    const MAGNITUDE: u32 = 5;

    // U64 needs at most 20 decimal digits; the existing string runtime owns the returned handle.
    function.instruction(&Instruction::Call(string_new_buffer_index));
    function.instruction(&Instruction::LocalSet(BUFFER_HANDLE));
    function.instruction(&Instruction::I32Const(20));
    function.instruction(&Instruction::Call(alloc_index));
    function.instruction(&Instruction::LocalSet(REGION));
    function.instruction(&Instruction::LocalGet(REGION));
    function.instruction(&Instruction::I32Const(19));
    function.instruction(&Instruction::I32Add);
    function.instruction(&Instruction::LocalSet(CURSOR));
    function.instruction(&Instruction::LocalGet(VALUE_I64));
    function.instruction(&Instruction::LocalSet(MAGNITUDE));

    function.instruction(&Instruction::I32Const(0));
    function.instruction(&Instruction::LocalSet(DIGIT_COUNT));
    function.instruction(&Instruction::Loop(wasm_encoder::BlockType::Empty));
    function.instruction(&Instruction::LocalGet(CURSOR));
    function.instruction(&Instruction::LocalGet(MAGNITUDE));
    function.instruction(&Instruction::I64Const(10));
    function.instruction(&Instruction::I64RemU);
    function.instruction(&Instruction::I32WrapI64);
    function.instruction(&Instruction::I32Const(48));
    function.instruction(&Instruction::I32Add);
    function.instruction(&Instruction::I32Store8(byte_memarg(0)));

    function.instruction(&Instruction::LocalGet(CURSOR));
    function.instruction(&Instruction::I32Const(1));
    function.instruction(&Instruction::I32Sub);
    function.instruction(&Instruction::LocalSet(CURSOR));
    function.instruction(&Instruction::LocalGet(DIGIT_COUNT));
    function.instruction(&Instruction::I32Const(1));
    function.instruction(&Instruction::I32Add);
    function.instruction(&Instruction::LocalSet(DIGIT_COUNT));
    function.instruction(&Instruction::LocalGet(MAGNITUDE));
    function.instruction(&Instruction::I64Const(10));
    function.instruction(&Instruction::I64DivU);
    function.instruction(&Instruction::LocalSet(MAGNITUDE));

    // The do-while loop emits one digit for zero as well as for nonzero values.
    function.instruction(&Instruction::LocalGet(MAGNITUDE));
    function.instruction(&Instruction::I64Const(0));
    function.instruction(&Instruction::I64Ne);
    function.instruction(&Instruction::BrIf(0));
    function.instruction(&Instruction::End);

    // Publish only the suffix written; StringFinish materializes the usual {ptr, len} handle.
    function.instruction(&Instruction::LocalGet(BUFFER_HANDLE));
    function.instruction(&Instruction::LocalGet(CURSOR));
    function.instruction(&Instruction::I32Const(1));
    function.instruction(&Instruction::I32Add);
    function.instruction(&Instruction::I32Store(memarg(0)));
    function.instruction(&Instruction::LocalGet(BUFFER_HANDLE));
    function.instruction(&Instruction::LocalGet(DIGIT_COUNT));
    function.instruction(&Instruction::I32Store(memarg(4)));
    function.instruction(&Instruction::LocalGet(BUFFER_HANDLE));
    function.instruction(&Instruction::LocalGet(DIGIT_COUNT));
    function.instruction(&Instruction::I32Store(memarg(8)));

    function.instruction(&Instruction::LocalGet(BUFFER_HANDLE));
    function.instruction(&Instruction::Call(string_finish_index));
    function.instruction(&Instruction::Return);
    Ok(())
}

pub(super) fn memarg(offset: u64) -> MemArg {
    // WHAT: all helper runtime memory accesses target memory index 0 with 4-byte alignment.
    // WHY: uses one internal 32-bit linear memory and i32 load/store fields.
    MemArg {
        offset,
        align: 2,
        memory_index: 0,
    }
}

fn byte_memarg(offset: u64) -> MemArg {
    MemArg {
        offset,
        align: 0,
        memory_index: 0,
    }
}
