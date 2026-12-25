//! Statement and terminator instructions for Wasm LIR.
//!
//! The instruction set keeps target-local computation facts explicit for validation and binary
//! emission. Unsupported semantic families are rejected by target-contract and shape validation
//! before Wasm HIR-to-LIR lowering.

use crate::backends::wasm::lir::types::{
    WasmAbiType, WasmImportId, WasmLirBlockId, WasmLirFunctionId, WasmLirLocalId, WasmLirSignature,
    WasmStaticDataId,
};
use crate::backends::wasm::runtime::memory::WasmScalarStorageKind;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::datatypes::numeric_operators::NumericOperator;
use moth_lexical::numeric::precision::BinaryFloatPrecision;

/// Integer operation domain resolved from canonical ranges, separate from scalar storage layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WasmIntegerOperationKind {
    Signed32,
    Unsigned32,
    Signed64,
    Unsigned64,
}

impl WasmIntegerOperationKind {
    pub(crate) fn carrier(self) -> WasmAbiType {
        match self {
            WasmIntegerOperationKind::Signed32 | WasmIntegerOperationKind::Unsigned32 => {
                WasmAbiType::I32
            }
            WasmIntegerOperationKind::Signed64 | WasmIntegerOperationKind::Unsigned64 => {
                WasmAbiType::I64
            }
        }
    }
}

/// One fast compound-assignment write-back lowering.
///
/// WHAT: the exact conversion the implicit store performs between the arithmetic result carrier
///       and the target carrier. Integer wraps are total; float-to-integer truncation relies on
///       the trapping `trunc` instructions; float destinations round at the target precision and
///       check finiteness.
/// WHY: this is not an explicit cast and not an ordinary checked store conversion, so it may not
///      ride the cast-expression or checked-narrowing paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WasmFastStoreConversion {
    /// Keep the destination low bits and signedness; `source_signed` selects the extension when
    /// the destination carrier is wider than the source carrier.
    IntegerWrap {
        source_signed: bool,
        target: WasmIntegerOperationKind,
    },
    /// Truncate toward zero. `i32.trunc_*`/`i64.trunc_*` trap on NaN and out-of-range values.
    FloatToInteger { target: WasmIntegerOperationKind },
    /// Convert an integer carrier to the target float precision.
    IntegerToFloat {
        source_signed: bool,
        precision: BinaryFloatPrecision,
    },
    /// Round a binary float at the target precision and trap when the result is non-finite.
    FloatRound { precision: BinaryFloatPrecision },
}

impl WasmFastStoreConversion {
    /// The ABI carrier of the destination local.
    pub(crate) fn destination_carrier(self) -> WasmAbiType {
        match self {
            Self::IntegerWrap { target, .. } | Self::FloatToInteger { target } => target.carrier(),
            Self::IntegerToFloat { precision, .. } | Self::FloatRound { precision } => {
                float_carrier(precision)
            }
        }
    }
}

fn float_carrier(precision: BinaryFloatPrecision) -> WasmAbiType {
    match precision {
        BinaryFloatPrecision::Binary32 => WasmAbiType::F32,
        BinaryFloatPrecision::Binary64 => WasmAbiType::F64,
        BinaryFloatPrecision::Binary16 => crate::compiler_bug!(
            CompilerStage::BackendLowering,
            "Wasm fast store conversion does not support F16 carriers"
        ),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WasmNumericOperationOperands {
    Unary {
        operand: WasmLirLocalId,
    },
    Binary {
        left: WasmLirLocalId,
        right: WasmLirLocalId,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WasmIntegerPowerScratch {
    pub(crate) factor: WasmLirLocalId,
    pub(crate) exponent: WasmLirLocalId,
}

/// Non-aliasing intermediate locals allocated only when the operation needs them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WasmIntegerScratch {
    /// A full I64 product for checked 32-bit multiplication, including power's repeated products.
    pub(crate) product: Option<WasmLirLocalId>,
    /// Power preserves factor and exponent here and accumulates directly in its destination.
    pub(crate) power: Option<WasmIntegerPowerScratch>,
}

/// How a trap-mode integer operation handles its semantic failure conditions.
///
/// WHAT: separates runtime-checked lowering from proven-safe lowering that skips only redundant
///       predicates, per the analysis proof table rather than any scratch-shape inference.
/// WHY: `scratch` remains an allocation policy fact; semantic check state needs an explicit
///       field so retained checks can never be silently elided by an absent scratch local.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IntegerCheckMode {
    /// Emit every runtime predicate within the receiver's checked lowering contract.
    Runtime,
    /// Emit pure native target arithmetic; the analysis table proved every relevant failure
    /// impossible for this exact statement. Never used for Power and never inferred from
    /// scratch presence.
    ProvenSafe,
}

/// One checked integer operation's coherent target payload.
///
/// WHAT: the complete semantic record of a `WasmLirStmt::CheckedIntegerOp` so lowering constructs
///       one operation value and the emitter borrows that existing payload directly.
/// WHY: every field is `Copy`, so this is the actual data owner of the operation's operand
///       fields: no parallel field lists and no copy-assembly at dispatch. `check_mode` carries
///       the explicit runtime-checked versus proven-safe state; `scratch` remains allocation
///       policy that never implies check state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WasmCheckedIntegerOperation {
    /// Destination local for the operation result.
    pub dst: WasmLirLocalId,
    /// Backend-neutral operator within the integer domain.
    pub operator: NumericOperator,
    /// Signed/unsigned 32/64-bit semantic domain.
    pub kind: WasmIntegerOperationKind,
    /// Whether runtime predicates are required or analysis proved them redundant.
    pub check_mode: IntegerCheckMode,
    /// Operand locals in source evaluation order.
    pub operands: WasmNumericOperationOperands,
    /// Allocation policy for this operation's scratch locals.
    pub scratch: WasmIntegerScratch,
}

/// One `$fast_math` integer operation's coherent target payload.
///
/// WHAT: the complete semantic record of a `WasmLirStmt::FastIntegerOp`: native modular `+`, `-`,
///       `*` and unary `-`, truncating `//`/`%` with only their fast trap causes, and modular
///       power.
/// WHY: fast arithmetic is a third lowering family beside runtime-checked ordinary arithmetic
///      and proven-total ordinary arithmetic. It wraps by language rule, so it must never emit
///      an overflow predicate (which would trap a valid result) and must never be confused with a
///      statement the analysis proved failure-free.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WasmFastIntegerOperation {
    /// Destination local for the operation result.
    pub dst: WasmLirLocalId,
    /// Backend-neutral operator within the integer domain.
    pub operator: NumericOperator,
    /// Signed/unsigned 32/64-bit semantic domain.
    pub kind: WasmIntegerOperationKind,
    /// Operand locals in source evaluation order.
    pub operands: WasmNumericOperationOperands,
    /// Power's loop scratch; `None` for every other operator.
    pub power: Option<WasmIntegerPowerScratch>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WasmScalarComparisonType {
    SignedInteger(u8),
    UnsignedInteger(u8),
    Float(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WasmScalarComparisonOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// Widened I64 working set for one integer range candidate.
///
/// WHAT: the locals the emitter fills while widening both carriers, selecting the step
///       direction, comparing the unsigned step magnitude with the remaining distance and
///       computing the wrapping successor.
/// WHY: the counter and the independent signed step use different carriers, so the candidate
///       cannot share one scratch local and must not narrow before the distance guard accepted
///       the successor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WasmIntegerRangeCandidateScratch {
    /// `current` sign- or zero-extended to I64.
    pub(crate) current: WasmLirLocalId,
    /// The signed step sign-extended to I64.
    pub(crate) step: WasmLirLocalId,
    /// `end` sign- or zero-extended to I64.
    pub(crate) end: WasmLirLocalId,
    /// `step > 0` as an I32 Bool selecting the direction and the bounds comparison.
    pub(crate) ascending: WasmLirLocalId,
    /// Wrapping remaining distance to the bound in the step direction.
    pub(crate) distance: WasmLirLocalId,
    /// Wrapping unsigned step magnitude, computed without a signed `abs`.
    pub(crate) magnitude: WasmLirLocalId,
    /// Wrapping `current + step` before narrowing to the counter carrier.
    pub(crate) candidate: WasmLirLocalId,
}

/// One integer range candidate's carriers and widened scratch.
///
/// WHY: the counter and the independent signed step use different carriers, so the emitter needs
///      both carriers, the counter's signedness and the I64 working set as one payload rather
///      than a long parameter list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WasmIntegerRangeCandidate {
    /// Counter carrier: `I32` for narrow and 32-bit counters, `I64` for 64-bit counters.
    pub(crate) counter_carrier: WasmAbiType,
    /// Whether widening the counter carrier sign-extends rather than zero-extends.
    pub(crate) counter_signed: bool,
    /// Step carrier: `I32` for `I8`/`I16`/`I32` steps, `I64` for an `I64` step.
    pub(crate) step_carrier: WasmAbiType,
    pub(crate) scratch: WasmIntegerRangeCandidateScratch,
}

/// Which domain algorithm one `WasmLirStmt::RangeCandidate` implements.
///
/// WHY: the binary-float form rounds and compares in the counter carrier, while the integer form
///      widens to I64 and compares an unsigned magnitude. The two need different operands and
///      scratch, so the domain choice is explicit rather than inferred at emission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WasmRangeCandidateKind {
    /// Exact binary-float counter with a step at the same precision.
    BinaryFloat {
        precision: BinaryFloatPrecision,
        /// Receives the rounded `current + step` before the bound decision.
        scratch: WasmLirLocalId,
    },
    /// Integer counter with an independent signed integer step.
    Integer(WasmIntegerRangeCandidate),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum WasmLirStmt {
    /// Materialize immediate scalar constants.
    ConstI32 {
        dst: WasmLirLocalId,
        value: i32,
    },
    ConstI64 {
        dst: WasmLirLocalId,
        value: i64,
    },
    ConstF32 {
        dst: WasmLirLocalId,
        value: f32,
    },
    ConstF64 {
        dst: WasmLirLocalId,
        value: f64,
    },
    #[allow(dead_code)] // Reserved for static-data pointer materialization.
    ConstStaticPtr {
        dst: WasmLirLocalId,
        data: WasmStaticDataId,
    },
    #[allow(dead_code)] // Reserved for static-data byte-length materialization.
    ConstLength {
        dst: WasmLirLocalId,
        value: u32,
    },
    /// Transfer a value between Wasm locals.
    Copy {
        dst: WasmLirLocalId,
        src: WasmLirLocalId,
    },
    Call {
        /// Ordered success destinations, matching the callee's native Wasm results.
        results: Vec<WasmLirLocalId>,
        callee: WasmCalleeRef,
        args: Vec<WasmLirLocalId>,
    },
    /// Runtime-template/string-building primitives.
    StringNewBuffer {
        dst: WasmLirLocalId,
    },
    StringPushLiteral {
        buffer: WasmLirLocalId,
        data: WasmStaticDataId,
    },
    StringPushHandle {
        buffer: WasmLirLocalId,
        handle: WasmLirLocalId,
    },
    /// Convert an I32 Unicode scalar into a finalised UTF-8 handle.
    StringFromChar {
        dst: WasmLirLocalId,
        scalar: WasmLirLocalId,
    },
    /// Count Unicode scalars, not UTF-8 bytes.
    StringScalarLength {
        dst: WasmLirLocalId,
        handle: WasmLirLocalId,
    },
    /// Decode a scalar at an index already bounded by the compiler-owned iteration guard.
    /// A violated guard is an invariant failure, not a recoverable collection error.
    /// Updates the per-capture scalar index and byte offset to the selected scalar. The
    /// capture's length snapshot initialises both to zero before the first selection.
    StringScalarAt {
        dst: WasmLirLocalId,
        handle: WasmLirLocalId,
        index: WasmLirLocalId,
        cursor_index: WasmLirLocalId,
        cursor_offset: WasmLirLocalId,
    },
    /// Convert a signed integer carrier to a finalized decimal string handle.
    /// The emitter sign-extends I32 carriers; I64 carriers pass directly.
    StringFromI64 {
        dst: WasmLirLocalId,
        value: WasmLirLocalId,
    },
    /// Convert an unsigned integer carrier to a finalized decimal string handle.
    /// The emitter zero-extends I32 carriers; I64 carriers pass directly.
    StringFromU64 {
        dst: WasmLirLocalId,
        value: WasmLirLocalId,
    },
    /// Convert an F32/F64 carrier to a finalized decimal string using its semantic precision.
    /// F16 values use their exact F32 carrier with `Binary16` precision.
    StringFromFloat {
        dst: WasmLirLocalId,
        value: WasmLirLocalId,
        precision: BinaryFloatPrecision,
    },
    StringFinish {
        dst: WasmLirLocalId,
        buffer: WasmLirLocalId,
    },
    VecNew {
        dst: WasmLirLocalId,
    },
    VecPushHandle {
        vec: WasmLirLocalId,
        handle: WasmLirLocalId,
    },
    DropIfOwned {
        value: WasmLirLocalId,
    },
    /// Handle-retain operation; the Wasm emitter emits no instructions for it.
    #[allow(dead_code)] // Reserved for explicit handle-retain operations.
    RetainHandle {
        value: WasmLirLocalId,
    },
    // IntEq/IntNe compare non-numeric carriers; numeric and `Byte` values use `ScalarCompare`.
    IntEq {
        dst: WasmLirLocalId,
        lhs: WasmLirLocalId,
        rhs: WasmLirLocalId,
    },
    IntNe {
        dst: WasmLirLocalId,
        lhs: WasmLirLocalId,
        rhs: WasmLirLocalId,
    },
    /// Compare semantic scalar values after applying their declared widths and signedness.
    ScalarCompare {
        dst: WasmLirLocalId,
        lhs: WasmLirLocalId,
        rhs: WasmLirLocalId,
        op: WasmScalarComparisonOp,
        lhs_type: WasmScalarComparisonType,
        rhs_type: WasmScalarComparisonType,
    },
    /// Compare finalized String handles by UTF-8 content through the runtime helper.
    StringEq {
        dst: WasmLirLocalId,
        lhs: WasmLirLocalId,
        rhs: WasmLirLocalId,
    },
    /// Compare finalized String handles by UTF-8 content and negate the result.
    StringNe {
        dst: WasmLirLocalId,
        lhs: WasmLirLocalId,
        rhs: WasmLirLocalId,
    },
    /// Trap-mode integer arithmetic in its canonical semantic result domain.
    ///
    /// Runtime operations emit every overflow/bounds predicate; proven-safe operations lower to
    /// pure native target arithmetic for statements the analysis proved failure-free. The
    /// operation record owns every operand field, including the explicit check mode and the
    /// allocation-policy scratch; scratch presence never implies check state.
    CheckedIntegerOp {
        operation: WasmCheckedIntegerOperation,
    },
    /// `$fast_math` integer arithmetic in its canonical semantic result domain.
    ///
    /// WHAT: native modular `+`, `-`, `*` and unary `-`; truncating `//` that traps on a zero
    ///       divisor or signed `MIN // -1`; dividend-sign `%` that traps only on a zero divisor;
    ///       and square-and-multiply power that traps on a signed negative exponent.
    /// WHY: fast integer arithmetic wraps by language rule, so its lowering must not share the
    ///      ordinary overflow predicates or the proven-safe native path: the former would trap a
    ///      valid wrapped result and the latter already relies on an analysis fact that does not
    ///      cover fast statements.
    FastIntegerOp {
        operation: WasmFastIntegerOperation,
    },
    /// Trap on non-finite input and write the validated float to `dst` at its exact precision.
    ValidateFloat {
        dst: WasmLirLocalId,
        source: WasmLirLocalId,
        precision: BinaryFloatPrecision,
    },
    /// Trap-mode checked float arithmetic at its exact semantic precision.
    CheckedFloatOp {
        dst: WasmLirLocalId,
        operator: NumericOperator,
        precision: BinaryFloatPrecision,
        operands: WasmNumericOperationOperands,
    },
    /// Fast compound-assignment write-back conversion before the store.
    ///
    /// WHAT: converts `source` into `dst` using the exact fast write-back rules. Integer wraps are
    ///       total; float truncation traps in the native `trunc` opcode; float rounding traps on a
    ///       non-finite result.
    /// WHY: the implicit fast write-back is not an explicit cast, so it must not reuse checked
    ///      cast lowering or the cast capability gate.
    FastStoreConversion {
        dst: WasmLirLocalId,
        source: WasmLirLocalId,
        conversion: WasmFastStoreConversion,
    },
    /// Compute a range candidate in backend-local scratch and commit only if accepted.
    ///
    /// WHAT: evaluates the signed successor `current + step`, writes whether it lies within
    ///       `end` in the step's direction to `in_range_dst`, then commits a counter-carried
    ///       successor to `candidate_dst` only when in range.
    /// WHY: the HIR candidate statement has no direction operand, so the step sign selects the
    ///      bound comparison at emission. The integer form must never materialise an
    ///      out-of-domain successor, so it widens both operands to I64 and commits only after an
    ///      unsigned magnitude/distance guard accepted the value.
    RangeCandidate {
        candidate_dst: WasmLirLocalId,
        in_range_dst: WasmLirLocalId,
        current: WasmLirLocalId,
        step: WasmLirLocalId,
        end: WasmLirLocalId,
        inclusive: bool,
        kind: WasmRangeCandidateKind,
    },
    /// Convert a signed or unsigned integer carrier directly to an F32/F64 computation carrier.
    IntegerToFloat {
        dst: WasmLirLocalId,
        source: WasmLirLocalId,
        source_signed: bool,
    },
    /// Round an F32 computation carrier at an explicit semantic F16 boundary.
    RoundF16 {
        dst: WasmLirLocalId,
        source: WasmLirLocalId,
    },
    /// Widen an F32 carrier to F64 without changing its value.
    FloatExtend {
        dst: WasmLirLocalId,
        source: WasmLirLocalId,
    },
    /// Sign- or zero-extend a narrower canonical integer carrier for an infallible cast.
    IntegerExtend {
        dst: WasmLirLocalId,
        source: WasmLirLocalId,
        source_signed: bool,
    },
    BoolAnd {
        dst: WasmLirLocalId,
        lhs: WasmLirLocalId,
        rhs: WasmLirLocalId,
    },
    BoolOr {
        dst: WasmLirLocalId,
        lhs: WasmLirLocalId,
        rhs: WasmLirLocalId,
    },
    // Ordered* integer opcodes are signed (valid for `Char`); numeric and `Byte` use
    // `ScalarCompare` to preserve semantic width and signedness.
    OrderedLt {
        dst: WasmLirLocalId,
        lhs: WasmLirLocalId,
        rhs: WasmLirLocalId,
    },
    OrderedLe {
        dst: WasmLirLocalId,
        lhs: WasmLirLocalId,
        rhs: WasmLirLocalId,
    },
    OrderedGt {
        dst: WasmLirLocalId,
        lhs: WasmLirLocalId,
        rhs: WasmLirLocalId,
    },
    OrderedGe {
        dst: WasmLirLocalId,
        lhs: WasmLirLocalId,
        rhs: WasmLirLocalId,
    },
    /// Load a typed scalar from linear memory at `address + offset`.
    ///
    /// The address is an already-owned i32 local; producers supply slots with the natural
    /// alignment promised by `kind`. The Wasm memory operation retains normal bounds trapping.
    #[allow(dead_code)]
    // Executed by low-level LIR clients; HIR aggregate places remain gated.
    LoadScalar {
        dst: WasmLirLocalId,
        address: WasmLirLocalId,
        offset: u32,
        kind: WasmScalarStorageKind,
    },
    /// Allocate a callback: the table slot of `body`, then one eight-byte slot per capture.
    ///
    /// A callback only lives for the call that receives it, so a capture keeps the value or handle
    /// that its binding has when the callback forms.
    ClosureNew {
        dst: WasmLirLocalId,
        body: WasmLirFunctionId,
        captures: Vec<WasmLirLocalId>,
    },
    /// Read one capture back from the callback that a closure's body received.
    LoadCapture {
        dst: WasmLirLocalId,
        callback: WasmLirLocalId,
        index: u32,
    },
    /// Store a typed scalar to linear memory at `address + offset`.
    ///
    /// Producers must validate the source value against its semantic scalar range first. The
    /// narrow Wasm store truncation is only the physical 8-/16-bit storage operation, not a
    /// source-level narrowing conversion.
    /// The producer must preserve the natural alignment promised by `kind`.
    #[allow(dead_code)]
    // Executed by low-level LIR clients; HIR aggregate places remain gated.
    StoreScalar {
        address: WasmLirLocalId,
        offset: u32,
        value: WasmLirLocalId,
        kind: WasmScalarStorageKind,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WasmCalleeRef {
    /// Direct call to another lowered function.
    Function(WasmLirFunctionId),
    /// Call through imported host function.
    Import(WasmImportId),
    /// Call through the callback passed as the first argument.
    Callback(WasmLirSignature),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WasmLirTerminator {
    /// Unconditional branch.
    Jump(WasmLirBlockId),
    /// Two-way conditional branch.
    Branch {
        condition: WasmLirLocalId,
        then_block: WasmLirBlockId,
        else_block: WasmLirBlockId,
    },
    /// Function return.
    Return { values: Vec<WasmLirLocalId> },
    /// Fallback hard stop for unsupported/unreachable paths.
    Trap,
}
