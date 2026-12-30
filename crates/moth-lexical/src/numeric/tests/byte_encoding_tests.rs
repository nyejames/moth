//! Fixed scalar byte codec tests.
//!
//! WHAT: pins exact-width integer, octet and float byte order, signed zero, binary16 subnormals and
//!       rejection of decoded non-finite floats.
//! WHY: compiler const execution and shared data readers both rely on this leaf preserving every
//!      representable scalar bit without rounding or reinterpreting byte order.

use super::*;
use crate::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};

#[test]
fn fixed_scalar_byte_encoding_matches_width_and_order() {
    let cases: [(FixedScalarValue, &[u8], &[u8]); 14] = [
        (
            FixedScalarValue::signed(FixedScalar::I8, -2).unwrap(),
            &[0xFE],
            &[0xFE],
        ),
        (
            FixedScalarValue::signed(FixedScalar::I16, -2).unwrap(),
            &[0xFE, 0xFF],
            &[0xFF, 0xFE],
        ),
        (
            FixedScalarValue::signed(FixedScalar::I32, -2).unwrap(),
            &[0xFE, 0xFF, 0xFF, 0xFF],
            &[0xFF, 0xFF, 0xFF, 0xFE],
        ),
        (
            FixedScalarValue::signed(FixedScalar::I64, -2).unwrap(),
            &[0xFE, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
            &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFE],
        ),
        (
            FixedScalarValue::unsigned(FixedScalar::U8, 254).unwrap(),
            &[0xFE],
            &[0xFE],
        ),
        (
            FixedScalarValue::unsigned(FixedScalar::U16, 258).unwrap(),
            &[0x02, 0x01],
            &[0x01, 0x02],
        ),
        (
            FixedScalarValue::unsigned(FixedScalar::U32, 16_909_060).unwrap(),
            &[0x04, 0x03, 0x02, 0x01],
            &[0x01, 0x02, 0x03, 0x04],
        ),
        (
            FixedScalarValue::unsigned(FixedScalar::U64, 9_007_199_254_740_993).unwrap(),
            &[0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x20, 0x00],
            &[0x00, 0x20, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01],
        ),
        (
            FixedScalarValue::unsigned(FixedScalar::Byte, 200).unwrap(),
            &[0xC8],
            &[0xC8],
        ),
        (
            FixedScalarValue::binary_float(FixedScalar::F16, -0.0).unwrap(),
            &[0x00, 0x80],
            &[0x80, 0x00],
        ),
        (
            FixedScalarValue::binary_float(FixedScalar::F16, 2f64.powi(-24)).unwrap(),
            &[0x01, 0x00],
            &[0x00, 0x01],
        ),
        (
            FixedScalarValue::binary_float(FixedScalar::F32, 1.5).unwrap(),
            &[0x00, 0x00, 0xC0, 0x3F],
            &[0x3F, 0xC0, 0x00, 0x00],
        ),
        (
            FixedScalarValue::binary_float(FixedScalar::F32, -0.0).unwrap(),
            &[0x00, 0x00, 0x00, 0x80],
            &[0x80, 0x00, 0x00, 0x00],
        ),
        (
            FixedScalarValue::binary_float(FixedScalar::F64, -1.5).unwrap(),
            &[0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xF8, 0xBF],
            &[0xBF, 0xF8, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        ),
    ];

    for (value, little, big) in cases {
        let (little_bytes, little_width) = encode_le(value);
        assert_eq!(little_width, little.len(), "{value}");
        assert_eq!(
            &little_bytes[..little_width],
            little,
            "{value} little-endian"
        );
        let (big_bytes, big_width) = encode_be(value);
        assert_eq!(big_width, big.len(), "{value}");
        assert_eq!(&big_bytes[..big_width], big, "{value} big-endian");
        assert_eq!(
            decode_le(value.scalar(), little),
            Some(value),
            "{value} little decode"
        );
        assert_eq!(
            decode_be(value.scalar(), big),
            Some(value),
            "{value} big decode"
        );
    }
}

#[test]
fn fixed_scalar_byte_decoding_rejects_non_finite_floats_and_wrong_widths() {
    assert_eq!(decode_le(FixedScalar::F16, &[0x00, 0x7C]), None);
    assert_eq!(decode_be(FixedScalar::F16, &[0x7C, 0x00]), None);
    assert_eq!(decode_le(FixedScalar::F16, &[0x01, 0x7C]), None);
    assert_eq!(decode_le(FixedScalar::F16, &[0x00, 0xFC]), None);
    assert_eq!(
        decode_le(FixedScalar::F32, &f32::INFINITY.to_le_bytes()),
        None
    );
    assert_eq!(decode_be(FixedScalar::F64, &f64::NAN.to_be_bytes()), None);
    assert_eq!(
        decode_le(FixedScalar::F64, &f64::NEG_INFINITY.to_le_bytes()),
        None
    );
    assert_eq!(decode_le(FixedScalar::U16, &[1]), None);
    assert_eq!(decode_be(FixedScalar::F16, &[0x3C]), None);
}
