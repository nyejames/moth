//! Comparison operator typing policy.
//!
//! WHAT: decides the result type of comparisons and rejects invalid operand combinations.
//! WHY: scalar compatibility and structural equality rules must be enforced before backend
//!      lowering.

use super::diagnostics::invalid_comparison_types;
use crate::compiler_frontend::ast::expressions::eval_expression::typing_error::ExpressionTypingError;
use crate::compiler_frontend::ast::expressions::expression_kind::Operator;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::IncompatibleChoiceComparisonReason;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets;
use crate::compiler_frontend::datatypes::definitions::CustomTypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::ids::builtin_type_ids;
use crate::compiler_frontend::datatypes::numeric_operators::comparison_supported;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::type_coercion::compatibility::is_type_compatible;
use moth_lexical::numeric::fixed_scalar::FixedScalar;

pub(super) fn is_comparison_operator(op: &Operator) -> bool {
    matches!(
        op,
        Operator::Equality
            | Operator::NotEqual
            | Operator::GreaterThan
            | Operator::GreaterThanOrEqual
            | Operator::LessThan
            | Operator::LessThanOrEqual
    )
}

pub(super) fn resolve_comparison_operator_type(
    lhs: TypeId,
    rhs: TypeId,
    op: &Operator,
    span: Option<SourceSpan>,
    type_environment: &TypeEnvironment,
    path_fork: &PathInternerFork,
) -> Result<TypeId, ExpressionTypingError> {
    let builtins = type_environment.builtins();

    // ------------------------
    //  Option equality short-circuit
    // ------------------------
    if matches!(op, Operator::Equality | Operator::NotEqual)
        && expression_pair_has_option_context(lhs, rhs, type_environment)
    {
        return resolve_option_equality_type(lhs, rhs, op, span, type_environment);
    }
    // Byte's comparison surface is deliberately exact: it orders only against another Byte.
    let byte_type = builtin_type_ids::fixed_scalar(FixedScalar::Byte);
    if lhs == byte_type || rhs == byte_type {
        return if lhs == byte_type && rhs == byte_type {
            Ok(builtins.bool)
        } else {
            invalid_comparison_types(lhs, rhs, op, span)
        };
    }

    // Numeric compatibility belongs to the same policy as operator promotion, while comparisons
    // deliberately need no common arithmetic result domain.
    if let (Some(left), Some(right)) = (
        NumericScalar::from_type_id(lhs, type_environment),
        NumericScalar::from_type_id(rhs, type_environment),
    ) {
        return if comparison_supported(left, right) {
            Ok(builtins.bool)
        } else {
            invalid_comparison_types(lhs, rhs, op, span)
        };
    }

    // ------------------------
    //  Same-type comparisons
    // ------------------------
    if lhs == rhs {
        // Booleans only support equality checks.
        if lhs == builtins.bool {
            return match op {
                Operator::Equality | Operator::NotEqual => Ok(builtins.bool),
                _ => invalid_comparison_types(lhs, rhs, op, span),
            };
        }

        // Strings support equality only.
        if lhs == builtins.string {
            return match op {
                Operator::Equality | Operator::NotEqual => Ok(builtins.bool),
                _ => invalid_comparison_types(lhs, rhs, op, span),
            };
        }

        // Characters support full ordering.
        if lhs == builtins.char {
            return match op {
                Operator::Equality
                | Operator::NotEqual
                | Operator::LessThan
                | Operator::LessThanOrEqual
                | Operator::GreaterThan
                | Operator::GreaterThanOrEqual => Ok(builtins.bool),
                _ => invalid_comparison_types(lhs, rhs, op, span),
            };
        }
        // Variant-bearing custom types support structural equality when every payload field
        // supports it.
        if type_environment
            .custom_type_for(lhs)
            .is_some_and(CustomTypeDefinition::has_variants)
        {
            return match op {
                Operator::Equality | Operator::NotEqual => {
                    validate_choice_equality_support(lhs, rhs, span, type_environment, path_fork)?;
                    Ok(builtins.bool)
                }
                _ => invalid_comparison_types(lhs, rhs, op, span),
            };
        }
        // Same type but not a comparable category.
        return invalid_comparison_types(lhs, rhs, op, span);
    }

    // ------------------------
    //  Mixed-type comparisons
    // ------------------------

    // Two variant-bearing values of different nominal types are never comparable.
    let lhs_is_choice = type_environment
        .custom_type_for(lhs)
        .is_some_and(CustomTypeDefinition::has_variants);
    let rhs_is_choice = type_environment
        .custom_type_for(rhs)
        .is_some_and(CustomTypeDefinition::has_variants);

    if lhs_is_choice && rhs_is_choice {
        return Err(types_borrows_targets::incompatible_choice_comparison(
            IncompatibleChoiceComparisonReason::DifferentChoiceTypes,
            lhs,
            rhs,
            span,
        )
        .into());
    }

    // A choice value can only be compared with another value of the same choice type.
    let exactly_one_is_choice = lhs_is_choice != rhs_is_choice;
    if exactly_one_is_choice {
        return Err(types_borrows_targets::incompatible_choice_comparison(
            IncompatibleChoiceComparisonReason::ChoiceWithNonChoice,
            lhs,
            rhs,
            span,
        )
        .into());
    }

    invalid_comparison_types(lhs, rhs, op, span)
}

/// Validates that every payload field in a choice type supports runtime equality.
///
/// Returns `Ok(())` when the choice can participate in equality comparisons,
/// or an error pointing to the first unsupported field.
fn validate_choice_equality_support(
    lhs_type_id: TypeId,
    rhs_type_id: TypeId,
    span: Option<SourceSpan>,
    type_environment: &TypeEnvironment,
    path_fork: &PathInternerFork,
) -> Result<(), ExpressionTypingError> {
    let Some(variants) = type_environment.variants_for(lhs_type_id) else {
        return Ok(());
    };

    for variant in variants {
        for field in variant.payload.iter() {
            if !type_environment.supports_runtime_equality(field.type_id) {
                let Some(field_name_id) = path_fork.component(field.name) else {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Field definition has empty path in choice payload equality check",
                    )
                    .into());
                };

                return Err(types_borrows_targets::incompatible_choice_comparison(
                    IncompatibleChoiceComparisonReason::PayloadEqualityNotSupported {
                        field_name: field_name_id,
                        field_type: field.type_id,
                    },
                    lhs_type_id,
                    rhs_type_id,
                    span,
                )
                .into());
            }
        }
    }

    Ok(())
}

#[derive(Clone, Copy)]
enum OptionComparisonOperand {
    Option { inner: TypeId },
    NoneLiteral,
    Other,
}

fn classify_option_comparison_operand(
    type_id: TypeId,
    type_environment: &TypeEnvironment,
) -> OptionComparisonOperand {
    let Some(inner) = type_environment.option_inner_type(type_id) else {
        return OptionComparisonOperand::Other;
    };

    if inner == type_environment.builtins().none {
        return OptionComparisonOperand::NoneLiteral;
    }

    OptionComparisonOperand::Option { inner }
}

fn expression_pair_has_option_context(
    lhs: TypeId,
    rhs: TypeId,
    type_environment: &TypeEnvironment,
) -> bool {
    matches!(
        classify_option_comparison_operand(lhs, type_environment),
        OptionComparisonOperand::Option { .. }
    ) || matches!(
        classify_option_comparison_operand(rhs, type_environment),
        OptionComparisonOperand::Option { .. }
    )
}

fn resolve_option_equality_type(
    lhs: TypeId,
    rhs: TypeId,
    op: &Operator,
    span: Option<SourceSpan>,
    type_environment: &TypeEnvironment,
) -> Result<TypeId, ExpressionTypingError> {
    let lhs_kind = classify_option_comparison_operand(lhs, type_environment);
    let rhs_kind = classify_option_comparison_operand(rhs, type_environment);

    let comparison_supported = match (lhs_kind, rhs_kind) {
        // Option vs NoneLiteral is always supported.
        (OptionComparisonOperand::Option { .. }, OptionComparisonOperand::NoneLiteral)
        | (OptionComparisonOperand::NoneLiteral, OptionComparisonOperand::Option { .. }) => true,

        // Two Options are comparable only when their inner types are identical and support equality.
        (
            OptionComparisonOperand::Option { inner: left_inner },
            OptionComparisonOperand::Option { inner: right_inner },
        ) => left_inner == right_inner && type_environment.supports_runtime_equality(left_inner),

        // Option vs a compatible non-option type is supported when the option inner type supports equality.
        (OptionComparisonOperand::Option { inner }, OptionComparisonOperand::Other) => {
            is_type_compatible(lhs, rhs, type_environment)
                && type_environment.supports_runtime_equality(inner)
        }

        (OptionComparisonOperand::Other, OptionComparisonOperand::Option { inner }) => {
            is_type_compatible(rhs, lhs, type_environment)
                && type_environment.supports_runtime_equality(inner)
        }

        _ => false,
    };

    if comparison_supported {
        return Ok(type_environment.builtins().bool);
    }

    invalid_comparison_types(lhs, rhs, op, span)
}
