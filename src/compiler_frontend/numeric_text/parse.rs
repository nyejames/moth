//! Compiler adapters for token text and exact `Dec` values.
//!
//! The shared lexical crate owns numeric grammar, normalized fixed-width parsing and fixed-scalar
//! materialization. This module resolves compiler `StringTable` tokens and hands exact decimal
//! facts to the compiler-owned `NumberValue` coefficient implementation.

use crate::compiler_frontend::datatypes::generic_parameters::NumericFamily;
use crate::compiler_frontend::datatypes::number::{NumberMaterializationError, NumberValue};
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::numeric_text::token::NumericLiteralToken;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use moth_lexical::numeric::decimal::NumberScale;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};
use moth_lexical::numeric::grammar::NumericLiteralSign;
use moth_lexical::numeric::parse::{
    NumberLiteralErrorReason, literal_kind_initialises, materialize_normalized_fixed_scalar,
    parse_numeric_literal,
};

/// Parse signed numeric text into an exact compiler-owned `NumberValue` at the requested scale.
pub(crate) fn parse_numeric_text_to_number(
    source: &str,
    scale: NumberScale,
) -> Result<NumberValue, NumberLiteralErrorReason> {
    if source.is_empty() {
        return Err(NumberLiteralErrorReason::InvalidSeparatorPlacement);
    }

    let (sign, unsigned) = if let Some(rest) = source.strip_prefix('-') {
        (NumericLiteralSign::Negative, rest)
    } else if source.starts_with('+') {
        return Err(NumberLiteralErrorReason::InvalidSeparatorPlacement);
    } else {
        (NumericLiteralSign::Positive, source)
    };

    if unsigned.is_empty() {
        return Err(NumberLiteralErrorReason::InvalidSeparatorPlacement);
    }

    let parsed = parse_numeric_literal(unsigned)?;
    materialize_normalized_number(&parsed.normalized_text, sign, scale)
}

/// Resolve a token's retained normalized text and materialize its exact `NumberValue`.
pub(crate) fn materialize_number(
    token: &NumericLiteralToken,
    sign: NumericLiteralSign,
    scale: NumberScale,
    string_table: &StringTable,
) -> Result<NumberValue, NumberLiteralErrorReason> {
    materialize_normalized_number(string_table.resolve(token.normalized_text), sign, scale)
}

pub(crate) fn materialize_normalized_number(
    normalized: &str,
    sign: NumericLiteralSign,
    scale: NumberScale,
) -> Result<NumberValue, NumberLiteralErrorReason> {
    NumberValue::from_normalized(normalized, sign, scale).map_err(|error| match error {
        NumberMaterializationError::InexactScale => {
            NumberLiteralErrorReason::InexactNumberScale(scale)
        }
        NumberMaterializationError::Capacity => NumberLiteralErrorReason::ParseOverflow,
    })
}

/// Find a concrete destination which cannot receive the authored spelling.
/// Only the concrete replay constructs a decimal coefficient for a lone leaf.
pub(crate) fn invalid_family_literal(
    token: &NumericLiteralToken,
    family: NumericFamily,
    strings: &StringTable,
) -> Option<NumericScalar> {
    for witness in family.witnesses() {
        let NumericScalar::Fixed(scalar) = witness else {
            return NumberValue::invalid_literal_scale(strings.resolve(token.normalized_text))
                .map(NumericScalar::Number);
        };
        if !literal_kind_initialises(token.kind, scalar)
            || materialize_fixed_scalar(token, token.sign, scalar, strings).is_err()
        {
            return Some(witness);
        }
    }
    None
}

/// Resolve a token's normalized text and materialize at a fixed-width scalar destination.
pub(crate) fn materialize_fixed_scalar(
    token: &NumericLiteralToken,
    sign: NumericLiteralSign,
    scalar: FixedScalar,
    string_table: &StringTable,
) -> Result<FixedScalarValue, NumberLiteralErrorReason> {
    materialize_normalized_fixed_scalar(
        string_table.resolve(token.normalized_text),
        sign == NumericLiteralSign::Negative,
        scalar,
    )
}

#[cfg(test)]
#[path = "tests/parse_tests.rs"]
mod tests;
