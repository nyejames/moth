//! HIR expressions.
//!
//! WHAT: typed dense expression rows used by statements, terminators, and pattern matching.
//! WHY: one module-owned row store holds fixed child IDs and typed ranges for variable edges while
//!      control flow stays explicit in blocks and terminators.
//!
//! ## Cast contract
//!
//! AST resolves all cast targets, evidence, fallibility, and optional wrapping flags before HIR.
//! HIR only carries compiler-owned builtin runtime casts as `HirExpressionKind::Cast` or
//! `HirFallibleOperation::CastOp`. User-defined cast evidence lowers to a direct user-function call
//! during HIR lowering, and `ResolvedCastEvidence::GenericBound` is validation-only and must not
//! reach HIR.

use crate::compiler_frontend::builtins::casts::targets::BuiltinCastPolicyId;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::number::NumberValue;
use crate::compiler_frontend::hir::expression_store::{
    HirMapEntryRange, HirStringPieceRange, HirStructFieldRange, HirValueRange, HirVariantFieldRange,
};
use crate::compiler_frontend::hir::ids::{ChoiceId, FunctionId, HirValueId, RegionId, StructId};
use crate::compiler_frontend::hir::operators::{HirBinOp, HirUnaryOp};
use crate::compiler_frontend::hir::places::HirPlace;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::StringId;
use moth_lexical::numeric::fixed_scalar::FixedScalarValue;

/// Shared carrier tag for variant construction in HIR.
///
/// WHY: Choices and Options construct variant-shaped values. A shared carrier
/// keeps backend lowering uniform while preserving distinct semantic type identity.
#[derive(Debug, Clone)]
pub enum HirVariantCarrier {
    Choice { choice_id: ChoiceId },
    Option,
}

/// Variant and payload field indices used for `some` inside `HirVariantCarrier::Option`.
pub const OPTION_SOME_VARIANT_INDEX: usize = 1;
pub const OPTION_SOME_FIELD_INDEX: usize = 0;

/// One field inside a `VariantConstruct`.
///
/// WHY: payload field names are part of the runtime carrier shape.
#[derive(Debug, Clone, Copy)]
pub struct HirVariantField {
    pub name: Option<StringId>,
    pub value: HirValueId,
}

/// One key/value pair inside a `MapLiteral`.
///
/// WHAT: holds the lowered HIR key and value expressions for a single map entry.
/// WHY: map literals need an explicit entry shape so lowering, validation, and backend
///      emission can traverse children consistently.
#[derive(Debug, Clone, Copy)]
pub struct HirMapEntry {
    pub key: HirValueId,
    pub value: HirValueId,
}

/// Compiler-owned map operation kinds used in HIR.
///
/// WHAT: identifies the specific map builtin being requested at the HIR level.
/// WHY: separates frontend `MapBuiltinOp` from the HIR statement representation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HirMapOp {
    /// Retrieve a value by key.
    Get,
    /// Check whether a key exists.
    Contains,
    /// Insert or update a key/value pair.
    Set,
    /// Remove a key and its value.
    Remove,
    /// Remove all entries.
    Clear,
    /// Count the number of entries.
    Length,
}

impl HirMapOp {
    #[cfg(any(test, feature = "show_hir"))]
    pub(crate) fn source_name(self) -> &'static str {
        match self {
            HirMapOp::Get => "get",
            HirMapOp::Contains => "contains",
            HirMapOp::Set => "set",
            HirMapOp::Remove => "remove",
            HirMapOp::Clear => "clear",
            HirMapOp::Length => "length",
        }
    }

    /// Whether the operation writes only whole entries and hands none of them back.
    pub(crate) fn only_replaces_entries(self) -> bool {
        matches!(self, HirMapOp::Set | HirMapOp::Clear)
    }

    /// Whether the operation mutates the receiver map.
    pub(crate) fn requires_mutable_receiver(self) -> bool {
        matches!(self, HirMapOp::Set | HirMapOp::Remove | HirMapOp::Clear)
    }
}

#[derive(Debug, Clone)]
pub struct HirExpression {
    pub kind: HirExpressionKind,
    pub ty: TypeId,
    pub value_kind: ValueKind,
    pub region: RegionId,
    /// Exact authored syntax span; compiler-generated HIR expressions are span-free.
    pub span: Option<SourceSpan>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    /// Refers to a memory location.
    Place,

    /// Produces a value.
    RValue,

    /// Compile-time constant.
    Const,
}

#[derive(Debug, Clone)]
pub enum HirExpressionKind {
    // -------------------------
    //  Literals
    // -------------------------
    /// One materialised fixed-width scalar or `Byte` value with exact-bit identity.
    ///
    /// WHY: HTML-JS lowers the value through `JsNumericCarrier::fixed_literal`.
    FixedScalar(FixedScalarValue),
    /// One exact arbitrary-precision decimal literal with its canonical scale.
    Number(NumberValue),
    Bool(bool),
    Char(char),
    StringLiteral(String),
    StructuralString {
        pieces: HirStringPieceRange,
    },

    // -------------------------
    //  Memory & Data Flow
    // -------------------------
    Load(HirPlace),
    Copy(HirPlace),

    // -------------------------
    //  Operations
    // -------------------------
    BinOp {
        left: HirValueId,
        op: HirBinOp,
        right: HirValueId,
    },

    UnaryOp {
        op: HirUnaryOp,
        operand: HirValueId,
    },

    // -------------------------
    //  Object Construction
    // -------------------------
    StructConstruct {
        struct_id: StructId,
        fields: HirStructFieldRange,
    },

    Collection(HirValueRange),

    Range {
        start: HirValueId,
        end: HirValueId,
    },

    // -------------------------
    //  Type Conversion
    // -------------------------
    /// Builtin cast applied to an already-evaluated source value.
    ///
    /// WHAT: carries the stable builtin cast policy so the backend can dispatch to
    ///      the correct runtime helper without re-deriving source/target pairs.
    /// WHY: AST already resolved the target, evidence, fallibility, and optional wrap flag;
    ///      HIR only materializes the resulting builtin runtime cast. Infallible casts stay as
    ///      pure expressions, while fallible casts lower through `HirTerminator::Invoke` so
    ///      success/error control flow remains explicit.
    Cast {
        source: HirValueId,
        policy: BuiltinCastPolicyId,
    },

    // -------------------------
    //  Variant Operations
    // -------------------------
    /// Construct a variant value through a shared carrier.
    ///
    /// WHY: unifies choice/option construction in HIR while keeping type kinds distinct.
    VariantConstruct {
        carrier: HirVariantCarrier,
        variant_index: usize,
        fields: HirVariantFieldRange,
    },
    /// Extract the present value during option propagation. Choice captures use places.
    OptionPayloadGet {
        source: HirValueId,
    },

    // -------------------------
    //  Map Operations
    // -------------------------
    /// Construct an insertion-ordered hashmap value from explicit key/value entries.
    ///
    /// WHAT: each entry is lowered independently so prelude order and side effects are
    ///       preserved before the literal value is produced.
    /// WHY: map literals are first-class compiler-owned values, not external calls.
    MapLiteral(HirMapEntryRange),

    // -------------------------
    //  Callbacks
    // -------------------------
    /// Form a callback from a private body function and its captured bindings.
    ///
    /// WHAT: every capture loads one whole binding. `body` takes the captures as leading
    ///       parameters, then the invocation arguments. The first `exclusive` captures are
    ///       bindings the body may write.
    /// WHY: the captures stay ordinary operands, so formation checks their access like any
    ///      other read and holds it for the call.
    Closure {
        body: FunctionId,
        captures: HirValueRange,
        exclusive: u32,
        /// How many of the exclusive captures, from the first, may have text changed in place.
        edits_text: u32,
    },
}

impl HirExpressionKind {
    /// Whether this expression builds a new aggregate from its child values.
    ///
    /// WHY: construction stores existing heap values by reference, so borrow analysis records
    ///      the stored values as held by the result instead of treating it as unrelated.
    pub(crate) fn is_aggregate_construction(&self) -> bool {
        matches!(
            self,
            Self::StructConstruct { .. }
                | Self::VariantConstruct { .. }
                | Self::Collection(_)
                | Self::MapLiteral(_)
        )
    }
}

// Option none/some are represented through VariantConstruct with HirVariantCarrier::Option.
