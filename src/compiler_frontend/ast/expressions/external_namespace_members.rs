//! Projects registered external constants into typed AST values at their source uses.

use super::expression_store::{AstExpressionBuilder, ExpressionConstructionFailure, OwnedExpr};
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::external_packages::{
    ExternalAbiType, ExternalConstantDef, ExternalConstantRawValue, ExternalConstantValue,
    ExternalSignatureType,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarValue};
use moth_lexical::numeric::parse::NumberLiteralErrorReason;

/// Projects an external constant using its semantic signature type.
///
/// WHAT: fixed foreign scalars keep their declared identity and exact payload. Raw host `U32`
///       and `F64` registrations are range-checked and checked for finiteness at their source use.
/// WHY: constants share the same ABI-versus-language distinction as external function slots, and
///      no default alias may stand in for the declared exact type.
pub(super) fn project_external_constant(
    constant_definition: &ExternalConstantDef,
    constant_name: StringId,
    span: Option<SourceSpan>,
    value_mode: ValueMode,
    string_table: &mut StringTable,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
) -> Result<OwnedExpr, ExpressionConstructionFailure> {
    match (&constant_definition.data_type, constant_definition.value) {
        (
            ExternalSignatureType::Abi(ExternalAbiType::Fixed(scalar)),
            ExternalConstantValue::Fixed(value),
        ) if value.scalar() == *scalar => {
            expression_builder.fixed_scalar(const_values, value, span, value_mode)
        }
        (
            ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::F64)),
            ExternalConstantValue::Registered {
                scalar: FixedScalar::F64,
                raw: ExternalConstantRawValue::BinaryFloat(value),
            },
        ) => expression_builder.float_from_external_constant(
            const_values,
            value,
            constant_name,
            span,
            value_mode,
        ),
        (
            ExternalSignatureType::Abi(ExternalAbiType::Fixed(FixedScalar::U32)),
            ExternalConstantValue::Registered {
                scalar: FixedScalar::U32,
                raw: ExternalConstantRawValue::Unsigned(value),
            },
        ) => {
            // Keep all host u64 bits at registration, but only materialise valid U32 values.
            let Some(materialised) = FixedScalarValue::unsigned(FixedScalar::U32, value) else {
                let literal_text = string_table.get_or_intern(value.to_string());
                return Err(token_lexical::invalid_number_literal(
                    literal_text,
                    NumberLiteralErrorReason::OutsideFixedScalarRange(FixedScalar::U32),
                    span,
                )
                .into());
            };
            expression_builder.fixed_scalar(const_values, materialised, span, value_mode)
        }
        (
            ExternalSignatureType::Abi(ExternalAbiType::Utf8Str),
            ExternalConstantValue::StringSlice(value),
        ) => {
            let string_id = string_table.intern(value);
            expression_builder.string_slice(const_values, string_id, span, value_mode)
        }
        (ExternalSignatureType::Abi(ExternalAbiType::Bool), ExternalConstantValue::Bool(value)) => {
            expression_builder.bool(const_values, value, span, value_mode)
        }
        _ => crate::compiler_bug!(
            CompilerStage::AstConstruction,
            "registered external constant has mismatched signature and payload"
        ),
    }
}
