//! Byte member rule coverage for exact scalar widths, generic eligibility and argument slots.

use super::{BuiltinArgumentSlots as Slots, BuiltinMemberRule, byte_encoding_width};
use crate::compiler_frontend::builtins::{ByteOrder, CollectionBuiltinOp, is_byte_encoding_scalar};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::generic_parameters::{
    GenericLimit, NumericFamily, TypeParameterId,
};
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use moth_lexical::numeric::decimal::NumberScale;
use moth_lexical::numeric::fixed_scalar::FixedScalar;

#[test]
fn byte_encoding_width_uses_the_eligible_scalar_not_the_octet_storage() {
    use FixedScalar::*;

    let mut types = TypeEnvironment::new();
    for (scalar, width) in [
        (I8, 1),
        (U8, 1),
        (I16, 2),
        (U16, 2),
        (F16, 2),
        (I32, 4),
        (U32, 4),
        (F32, 4),
        (I64, 8),
        (U64, 8),
        (F64, 8),
    ] {
        assert_eq!(byte_encoding_width(scalar), Some(width), "{scalar:?}");
        assert!(is_byte_encoding_scalar(
            builtin_type_ids::fixed_scalar(scalar),
            &types,
        ));
    }
    assert_eq!(byte_encoding_width(Byte), None);

    let decimal = types.intern_number(NumberScale::ZERO);
    let optional_integer = types.intern_option(builtin_type_ids::fixed_scalar(U16));
    for ineligible in [
        builtin_type_ids::fixed_scalar(Byte),
        builtin_type_ids::BOOL,
        builtin_type_ids::CHAR,
        decimal,
        optional_integer,
    ] {
        assert!(
            !is_byte_encoding_scalar(ineligible, &types),
            "{ineligible:?}",
        );
    }
}

#[test]
fn open_byte_encoding_slots_require_a_family_with_only_encodable_members() {
    use NumericFamily::*;

    let mut types = TypeEnvironment::new();
    let mut strings = StringTable::new();
    let parameter = TypeParameterId(0);
    for (family, eligible) in [
        (Integer, true),
        (SignedInteger, true),
        (Int16Plus, true),
        (Int32Plus, true),
        (Float, true),
        (Float32Plus, true),
        (Numeric, false),
        (Dec, false),
    ] {
        let name = strings.intern(family.name());
        let limits = [(parameter, GenericLimit::Numeric(family))]
            .into_iter()
            .collect();
        let registered =
            types.register_generic_parameter_list([(parameter, name)].into_iter(), &limits);
        let type_id = types
            .type_id_for_generic_parameter(registered.canonical_by_local[&parameter])
            .unwrap();
        assert_eq!(
            is_byte_encoding_scalar(type_id, &types),
            eligible,
            "{family:?}",
        );
    }

    let unrestricted = types.register_synthetic_generic_parameter(strings.intern("Item"));
    assert!(!is_byte_encoding_scalar(unrestricted, &types));
}

#[test]
fn byte_encoding_rules_distinguish_read_set_and_capacity_sensitive_push() {
    use ByteOrder::{Big, Little};
    use CollectionBuiltinOp::{ByteGet, BytePushFixed, BytePushGrowable, ByteSet};

    let index = builtin_type_ids::fixed_scalar(FixedScalar::I32);
    let scalar = builtin_type_ids::fixed_scalar(FixedScalar::U16);
    for (name, capacity, expected_op, arguments, success, fallible, write_value) in [
        (
            "get_le",
            None,
            ByteGet(Little),
            Slots::One(index),
            Some(scalar),
            true,
            None,
        ),
        (
            "set_be",
            None,
            ByteSet(Big),
            Slots::Two(index, scalar),
            None,
            true,
            Some(scalar),
        ),
        (
            "push_be",
            None,
            BytePushGrowable(Big),
            Slots::One(scalar),
            None,
            false,
            Some(scalar),
        ),
        (
            "push_be",
            Some(4),
            BytePushFixed(Big),
            Slots::One(scalar),
            None,
            true,
            Some(scalar),
        ),
    ] {
        let op = CollectionBuiltinOp::from_source_name(name, capacity).unwrap();
        assert_eq!(op, expected_op);
        let rule = op.rule(scalar, index);
        assert_eq!(
            rule,
            BuiltinMemberRule {
                arguments,
                success,
                fallible,
            },
        );
        assert_eq!(
            op.byte_value_slot()
                .and_then(|slot| rule.arguments.get(slot)),
            write_value,
        );
        assert_eq!(op.requires_mutable_receiver(), write_value.is_some());
    }
}
