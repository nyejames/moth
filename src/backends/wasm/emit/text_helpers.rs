//! Scalar operations on the Wasm text handle's canonical UTF-8 bytes.
//!
//! These bodies encode a validated scalar and count or select scalars from a finalised
//! `{ptr, len}` handle. HIR guards iteration loads and lowering resets their cursor on
//! a new capture, so the scan only needs to advance through one UTF-8 payload.

use super::helpers::memarg;
use wasm_encoder::{
    BlockType, Function,
    Instruction::{End, Unreachable},
    MemArg, ValType,
};

fn byte_at(offset: u64) -> MemArg {
    MemArg {
        offset,
        align: 0,
        memory_index: 0,
    }
}

/// Encode an already validated Unicode scalar into a finalised `{ptr, len}` handle.
pub(super) fn from_char(alloc: u32) -> Function {
    const SCALAR: u32 = 0;
    const HANDLE: u32 = 1;
    let mut f = Function::new(vec![(1, ValType::I32)]);
    f.instructions()
        .i32_const(12)
        .call(alloc)
        .local_tee(HANDLE)
        .local_get(HANDLE)
        .i32_const(8)
        .i32_add()
        .i32_store(memarg(0));
    // Each branch writes the leading byte and the required continuation bytes.
    for (width, limit, prefix) in [
        (1, 0x80, 0),
        (2, 0x800, 0xc0),
        (3, 0x10000, 0xe0),
        (4, 0, 0xf0),
    ] {
        if width != 4 {
            f.instructions()
                .local_get(SCALAR)
                .i32_const(limit)
                .i32_lt_u()
                .if_(BlockType::Empty);
        }
        let shift = 6 * (width - 1);
        f.instructions()
            .local_get(HANDLE)
            .local_get(SCALAR)
            .i32_const(shift)
            .i32_shr_u()
            .i32_const(prefix)
            .i32_or()
            .i32_store8(byte_at(8));
        for i in 1..width {
            f.instructions()
                .local_get(HANDLE)
                .local_get(SCALAR)
                .i32_const(6 * (width - 1 - i))
                .i32_shr_u()
                .i32_const(0x3f)
                .i32_and()
                .i32_const(0x80)
                .i32_or()
                .i32_store8(byte_at(8 + i as u64));
        }
        f.instructions()
            .local_get(HANDLE)
            .i32_const(width)
            .i32_store(memarg(4))
            .local_get(HANDLE)
            .return_();
        if width != 4 {
            f.instruction(&End);
        }
    }
    f.instruction(&Unreachable);
    f.instruction(&End);
    f
}

/// Index `-1` counts scalars from a zero cursor. Iteration indices are nonnegative,
/// nondecreasing and guarded by HIR. Return the scalar and byte offset so the next
/// selection can continue forwards from the same capture.
pub(super) fn scan() -> Function {
    const HANDLE: u32 = 0;
    const INDEX: u32 = 1;
    const COUNT: u32 = 2;
    const OFFSET: u32 = 3;
    const BASE: u32 = 4;
    const PTR: u32 = 5;
    const END: u32 = 6;
    const BYTE: u32 = 7;
    let mut f = Function::new(vec![(4, ValType::I32)]);
    f.instructions()
        .local_get(HANDLE)
        .i32_load(memarg(0))
        .local_tee(BASE)
        .local_get(OFFSET)
        .i32_add()
        .local_set(PTR)
        .local_get(BASE)
        .local_get(HANDLE)
        .i32_load(memarg(4))
        .i32_add()
        .local_set(END)
        .block(BlockType::Empty)
        .loop_(BlockType::Empty)
        .local_get(PTR)
        .local_get(END)
        .i32_eq()
        .br_if(1)
        .local_get(PTR)
        .i32_load8_u(byte_at(0))
        .local_tee(BYTE)
        .i32_const(0xc0)
        .i32_and()
        .i32_const(0x80)
        .i32_ne()
        .if_(BlockType::Empty)
        .local_get(COUNT)
        .local_get(INDEX)
        .i32_eq()
        .if_(BlockType::Empty);
    for (width, limit, mask) in [
        (1, 0x80, 0x7f),
        (2, 0xe0, 0x1f),
        (3, 0xf0, 0x0f),
        (4, 0, 0x07),
    ] {
        if width != 4 {
            f.instructions()
                .local_get(BYTE)
                .i32_const(limit)
                .i32_lt_u()
                .if_(BlockType::Empty);
        }
        f.instructions().local_get(BYTE).i32_const(mask).i32_and();
        for i in 1..width {
            f.instructions()
                .i32_const(6)
                .i32_shl()
                .local_get(PTR)
                .i32_load8_u(byte_at(i))
                .i32_const(0x3f)
                .i32_and()
                .i32_or();
        }
        f.instructions()
            .local_get(PTR)
            .local_get(BASE)
            .i32_sub()
            .return_();
        if width != 4 {
            f.instruction(&End);
        }
    }
    f.instructions()
        .end()
        .local_get(COUNT)
        .i32_const(1)
        .i32_add()
        .local_set(COUNT)
        .end()
        .local_get(PTR)
        .i32_const(1)
        .i32_add()
        .local_set(PTR)
        .br(0)
        .end()
        .end()
        .local_get(INDEX)
        .i32_const(-1)
        .i32_ne()
        .if_(BlockType::Empty)
        .unreachable()
        .end()
        .local_get(COUNT)
        .i32_const(0)
        .end();
    f
}
