//! Frontend-owned builtin language surfaces.
//!
//! WHAT: owns canonical builtin type manifests and language operation identities/signatures.
//! WHY: AST construction and HIR validation consume the same semantic rules, independently of ABI
//! registrations. `member_rules` owns allocation-free collection/map slots and error channels.

use crate::compiler_frontend::datatypes::ids::{TypeId, builtin_type_ids};
use crate::compiler_frontend::external_packages::ExternalFunctionId;
use moth_lexical::numeric::fixed_scalar::FixedScalar;

pub(crate) use member_rules::{byte_encoding_width, is_byte_encoding_scalar};

/// Compiler-owned collection builtin operation kinds.
///
/// WHAT: identifies collection operations that are language builtins, not user receiver methods.
/// WHY: parser and lowering stages need one explicit operation surface for collection semantics.
///
/// Growable and fixed push are distinct identities sharing one source member (`push`): the
/// receiver's canonical collection shape picks exactly one of them. Fixed push has a recoverable
/// `Error!` path at capacity; growable push has no recoverable `Error!` path, though allocation
/// exhaustion may still trap or abort.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectionBuiltinOp {
    Get,
    Set,
    PushGrowable,
    PushFixed,
    AppendProven,
    Remove,
    Length,
    ByteGet(ByteOrder),
    ByteSet(ByteOrder),
    BytePushGrowable(ByteOrder),
    BytePushFixed(ByteOrder),
}

/// Byte order belongs to the operation; the selected scalar supplies its width.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ByteOrder {
    Little,
    Big,
}

/// Collection access classification is independent of the declared result slots.
impl CollectionBuiltinOp {
    /// Only source-visible operations participate in direct calls and trait matching.
    pub(crate) fn from_source_name(name: &str, fixed_capacity: Option<usize>) -> Option<Self> {
        use ByteOrder::{Big, Little};

        Some(match name {
            "get" => Self::Get,
            "set" => Self::Set,
            "push" if fixed_capacity.is_some() => Self::PushFixed,
            "push" => Self::PushGrowable,
            "remove" => Self::Remove,
            "length" => Self::Length,
            "get_le" => Self::ByteGet(Little),
            "get_be" => Self::ByteGet(Big),
            "set_le" => Self::ByteSet(Little),
            "set_be" => Self::ByteSet(Big),
            "push_le" if fixed_capacity.is_some() => Self::BytePushFixed(Little),
            "push_be" if fixed_capacity.is_some() => Self::BytePushFixed(Big),
            "push_le" => Self::BytePushGrowable(Little),
            "push_be" => Self::BytePushGrowable(Big),
            _ => return None,
        })
    }

    /// Canonical member spelling for source diagnostics.
    pub(crate) fn source_name(self) -> &'static str {
        use ByteOrder::{Big, Little};

        match self {
            Self::Get => "get",
            Self::Set => "set",
            Self::PushGrowable | Self::PushFixed => "push",
            Self::AppendProven => crate::compiler_bug!(
                crate::compiler_frontend::compiler_messages::CompilerStage::AstConstruction,
                "construction append has no source member"
            ),
            Self::Remove => "remove",
            Self::Length => "length",
            Self::ByteGet(Little) => "get_le",
            Self::ByteGet(Big) => "get_be",
            Self::ByteSet(Little) => "set_le",
            Self::ByteSet(Big) => "set_be",
            Self::BytePushGrowable(Little) | Self::BytePushFixed(Little) => "push_le",
            Self::BytePushGrowable(Big) | Self::BytePushFixed(Big) => "push_be",
        }
    }

    /// The encoded value's positional argument slot, excluding the receiver.
    pub(crate) fn byte_value_slot(self) -> Option<usize> {
        match self {
            Self::ByteSet(_) => Some(1),
            Self::BytePushGrowable(_) | Self::BytePushFixed(_) => Some(0),
            _ => None,
        }
    }

    pub(crate) fn is_byte_encoding(self) -> bool {
        matches!(self, Self::ByteGet(_)) || self.byte_value_slot().is_some()
    }

    pub(crate) fn accepts_element_type(self, element_type: TypeId) -> bool {
        !self.is_byte_encoding()
            || element_type == builtin_type_ids::fixed_scalar(FixedScalar::Byte)
    }

    /// Whether the receiver must be accessed mutably.
    pub fn requires_mutable_receiver(self) -> bool {
        matches!(
            self,
            Self::Set | Self::PushGrowable | Self::PushFixed | Self::AppendProven | Self::Remove
        ) || self.byte_value_slot().is_some()
    }

    /// Whether the operation writes only whole entries and hands none of them back.
    pub(crate) fn only_replaces_entries(self) -> bool {
        matches!(self, Self::Set | Self::PushGrowable | Self::PushFixed)
            || self.byte_value_slot().is_some()
    }

    /// An implicit collection target identifies the operation, not a backend adapter.
    pub(crate) fn external_function_id(self) -> ExternalFunctionId {
        match self {
            Self::Get => ExternalFunctionId::CollectionGet,
            Self::Set => ExternalFunctionId::CollectionSet,
            Self::PushGrowable => ExternalFunctionId::CollectionPushGrowable,
            Self::PushFixed => ExternalFunctionId::CollectionPushFixed,
            Self::AppendProven => ExternalFunctionId::CollectionAppendProven,
            Self::Remove => ExternalFunctionId::CollectionRemove,
            Self::Length => ExternalFunctionId::CollectionLength,
            Self::ByteGet(order) => ExternalFunctionId::CollectionByteGet(order),
            Self::ByteSet(order) => ExternalFunctionId::CollectionByteSet(order),
            Self::BytePushGrowable(order) => ExternalFunctionId::CollectionBytePushGrowable(order),
            Self::BytePushFixed(order) => ExternalFunctionId::CollectionBytePushFixed(order),
        }
    }

    pub(crate) fn from_external_function_id(id: ExternalFunctionId) -> Option<Self> {
        match id {
            ExternalFunctionId::CollectionGet => Some(Self::Get),
            ExternalFunctionId::CollectionSet => Some(Self::Set),
            ExternalFunctionId::CollectionPushGrowable => Some(Self::PushGrowable),
            ExternalFunctionId::CollectionPushFixed => Some(Self::PushFixed),
            ExternalFunctionId::CollectionAppendProven => Some(Self::AppendProven),
            ExternalFunctionId::CollectionRemove => Some(Self::Remove),
            ExternalFunctionId::CollectionLength => Some(Self::Length),
            ExternalFunctionId::CollectionByteGet(order) => Some(Self::ByteGet(order)),
            ExternalFunctionId::CollectionByteSet(order) => Some(Self::ByteSet(order)),
            ExternalFunctionId::CollectionBytePushGrowable(order) => {
                Some(Self::BytePushGrowable(order))
            }
            ExternalFunctionId::CollectionBytePushFixed(order) => Some(Self::BytePushFixed(order)),
            _ => None,
        }
    }
}

pub(crate) mod casts;
pub(crate) mod error_codes;
pub(crate) mod error_type;
pub mod maps;
pub(crate) mod member_rules;
pub(crate) mod record_types;
