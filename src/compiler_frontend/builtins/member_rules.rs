//! Language-owned collection and map member signatures.
//!
//! The same allocation-free rules operate on AST construction shapes and resolved HIR types.
//! External ABI registrations do not supply these receiver-dependent semantic signatures.

use super::CollectionBuiltinOp;
use super::maps::MapBuiltinOp;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use moth_lexical::numeric::fixed_scalar::FixedScalar;

/// Fixed positional argument slots, excluding the receiver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BuiltinArgumentSlots<T: Copy> {
    Zero,
    One(T),
    Two(T, T),
}

impl<T: Copy> BuiltinArgumentSlots<T> {
    pub(crate) fn len(self) -> usize {
        match self {
            Self::Zero => 0,
            Self::One(_) => 1,
            Self::Two(_, _) => 2,
        }
    }

    pub(crate) fn get(self, index: usize) -> Option<T> {
        match (self, index) {
            (Self::One(value) | Self::Two(value, _), 0) => Some(value),
            (Self::Two(_, value), 1) => Some(value),
            _ => None,
        }
    }
}

/// Ordered success slots and recoverable failure stay separate from value type identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BuiltinMemberRule<T: Copy> {
    pub(crate) arguments: BuiltinArgumentSlots<T>,
    pub(crate) success: Option<T>,
    pub(crate) fallible: bool,
}

impl CollectionBuiltinOp {
    pub(crate) fn rule<T: Copy>(
        self,
        element_or_selected_scalar: T,
        index: T,
    ) -> BuiltinMemberRule<T> {
        use BuiltinArgumentSlots::{One, Two, Zero};
        let (arguments, success, fallible) = match self {
            Self::Get | Self::Remove | Self::ByteGet(_) => {
                (One(index), Some(element_or_selected_scalar), true)
            }
            Self::Set | Self::ByteSet(_) => (Two(index, element_or_selected_scalar), None, true),
            Self::PushGrowable | Self::AppendProven | Self::BytePushGrowable(_) => {
                (One(element_or_selected_scalar), None, false)
            }
            Self::PushFixed | Self::BytePushFixed(_) => {
                (One(element_or_selected_scalar), None, true)
            }
            Self::Length => (Zero, Some(index), false),
        };
        BuiltinMemberRule {
            arguments,
            success,
            fallible,
        }
    }
}

/// An open numeric parameter is eligible only when its existing limit admits no other type.
pub(crate) fn is_byte_encoding_scalar(type_id: TypeId, types: &TypeEnvironment) -> bool {
    if let Some(scalar) = types.fixed_scalar(type_id) {
        return byte_encoding_width(scalar).is_some();
    }
    types
        .numeric_parameter_family(type_id)
        .is_some_and(|family| {
            family.witnesses().all(|witness| match witness {
                NumericScalar::Fixed(scalar) => byte_encoding_width(scalar).is_some(),
                NumericScalar::Number(_) => false,
            })
        })
}

pub(crate) fn byte_encoding_width(scalar: FixedScalar) -> Option<u32> {
    (scalar != FixedScalar::Byte).then(|| scalar.bit_width() / 8)
}

impl MapBuiltinOp {
    pub(crate) fn rule<T: Copy>(
        self,
        key: T,
        value: T,
        bool_type: T,
        index: T,
    ) -> BuiltinMemberRule<T> {
        use BuiltinArgumentSlots::{One, Two, Zero};
        let (arguments, success, fallible) = match self {
            Self::Get | Self::Remove => (One(key), Some(value), true),
            Self::Contains => (One(key), Some(bool_type), false),
            Self::Set => (Two(key, value), None, true),
            Self::Clear => (Zero, None, false),
            Self::Length => (Zero, Some(index), false),
        };
        BuiltinMemberRule {
            arguments,
            success,
            fallible,
        }
    }
}

#[cfg(test)]
#[path = "tests/member_rules_tests.rs"]
mod tests;
