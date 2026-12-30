//! Exact fixed-width scalar byte encoding and decoding.
//!
//! WHAT: maps one `FixedScalarValue` to and from its declared-width two's-complement, unsigned,
//!       octet or IEEE-754 representation in either byte order.
//! WHY: collection byte operations need one bit-exact leaf shared by execution and tests instead
//!       of duplicating integer extension, float conversion or binary16 handling.
//! MUST NOT: choose eligible scalar spellings, widths or byte order; compiler builtin rules own
//!       eligibility and each byte operation owns its order.

use super::binary16::{f16_bits_to_f64, round_f64_to_f16_bits};
use super::fixed_scalar::{FixedScalar, FixedScalarClass, FixedScalarValue};

/// Encode one fixed scalar as little-endian bytes, returning the buffer and used width.
pub fn encode_le(value: FixedScalarValue) -> ([u8; 8], usize) {
    encode(value, false)
}

/// Encode one fixed scalar as big-endian bytes, returning the buffer and used width.
pub fn encode_be(value: FixedScalarValue) -> ([u8; 8], usize) {
    encode(value, true)
}

/// Decode one exact-width little-endian scalar, rejecting non-finite float bit patterns.
pub fn decode_le(scalar: FixedScalar, bytes: &[u8]) -> Option<FixedScalarValue> {
    decode(scalar, bytes, false)
}

/// Decode one exact-width big-endian scalar, rejecting non-finite float bit patterns.
pub fn decode_be(scalar: FixedScalar, bytes: &[u8]) -> Option<FixedScalarValue> {
    decode(scalar, bytes, true)
}

fn encode(value: FixedScalarValue, big_endian: bool) -> ([u8; 8], usize) {
    let bits = encoded_bits(value);
    let width = (value.scalar().bit_width() / 8) as usize;
    let mut bytes = [0u8; 8];
    for (index, byte) in bytes.iter_mut().take(width).enumerate() {
        *byte = ((bits >> (8 * index)) & 0xFF) as u8;
    }
    if big_endian {
        bytes[..width].reverse();
    }
    (bytes, width)
}

fn decode(scalar: FixedScalar, bytes: &[u8], big_endian: bool) -> Option<FixedScalarValue> {
    let width = (scalar.bit_width() / 8) as usize;
    if bytes.len() != width || width > 8 {
        return None;
    }
    let mut raw = 0u64;
    if big_endian {
        for &byte in bytes {
            raw = (raw << 8) | u64::from(byte);
        }
    } else {
        for (index, &byte) in bytes.iter().enumerate() {
            raw |= u64::from(byte) << (8 * index);
        }
    }
    match scalar.class() {
        FixedScalarClass::SignedInteger => {
            let shift = 64 - scalar.bit_width();
            let signed = ((raw << shift) as i64) >> shift;
            FixedScalarValue::signed(scalar, signed)
        }
        FixedScalarClass::UnsignedInteger | FixedScalarClass::Octet => {
            FixedScalarValue::unsigned(scalar, raw)
        }
        FixedScalarClass::BinaryFloat => {
            let value = match scalar {
                FixedScalar::F16 => f16_bits_to_f64(raw as u16),
                FixedScalar::F32 => f64::from(f32::from_bits(raw as u32)),
                FixedScalar::F64 => f64::from_bits(raw),
                _ => return None,
            };
            if !value.is_finite() {
                return None;
            }
            FixedScalarValue::binary_float(scalar, value)
        }
    }
}

fn encoded_bits(value: FixedScalarValue) -> u64 {
    match value.scalar().class() {
        FixedScalarClass::SignedInteger => value
            .as_i64()
            .expect("signed scalar class carries a signed payload")
            as u64,
        FixedScalarClass::UnsignedInteger | FixedScalarClass::Octet => value
            .as_u64()
            .expect("unsigned scalar class carries an unsigned payload"),
        FixedScalarClass::BinaryFloat => {
            let float = value
                .as_f64()
                .expect("binary float class carries a float payload");
            match value.scalar() {
                FixedScalar::F16 => u64::from(round_f64_to_f16_bits(float)),
                FixedScalar::F32 => u64::from((float as f32).to_bits()),
                FixedScalar::F64 => float.to_bits(),
                _ => unreachable!("binary float class has only F16, F32 and F64"),
            }
        }
    }
}

#[cfg(test)]
#[path = "tests/byte_encoding_tests.rs"]
mod tests;
