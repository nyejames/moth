//! Operator typing policy for AST expression evaluation.
//!
//! WHAT: resolves unary/binary operator result types for natural expressions.
//! WHY: AST is the policy owner for operator typing; contextual coercion happens at explicit
//! declaration/return boundaries after parsing.

mod arithmetic;
mod comparison;
mod diagnostics;
mod logical;
mod unary;

use crate::compiler_frontend::ast::expressions::eval_expression::typing_error::ExpressionTypingError;
use crate::compiler_frontend::ast::expressions::expression_kind::Operator;
use crate::compiler_frontend::ast::expressions::expression_rpn::{
    ResolvedOperation, ResolvedOperationKind,
};
use crate::compiler_frontend::ast::expressions::failure_facts::{
    ImplicitFailureContributor, ImplicitFailureSource,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::numeric_operators::{
    GenericNumericResult, GenericOperand, generic_operation,
};
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};

/// Resolve only open numeric operands. An ordinary trait or unrestricted slot
/// supplies no numeric guarantee; those pairs retain the ordinary diagnostic.
pub(super) fn symbolic_operation(
    operator: Operator,
    span: Option<SourceSpan>,
    left_type: TypeId,
    right_type: Option<TypeId>,
    types: &TypeEnvironment,
    fast_math_active: bool,
) -> Result<Option<ResolvedOperation>, ExpressionTypingError> {
    let Some(family) = types
        .numeric_parameter_family(left_type)
        .or_else(|| right_type.and_then(|id| types.numeric_parameter_family(id)))
    else {
        return Ok(None);
    };
    let numeric = operator.numeric_operator();
    if numeric.is_none() && !comparison::is_comparison_operator(&operator) {
        return Ok(None);
    }
    let operand = |id| {
        types
            .numeric_parameter_family(id)
            .map(|limit| GenericOperand::Parameter(id, limit))
            .or_else(|| NumericScalar::from_type_id(id, types).map(GenericOperand::Concrete))
    };
    let Some(left) = operand(left_type) else {
        return Ok(None);
    };
    let right = right_type.and_then(operand);
    if right_type.is_some() && right.is_none() {
        return Ok(None);
    }
    let (result, failure) =
        generic_operation(numeric, left, right, fast_math_active).map_err(|error| {
            generics_traits_api::generic_numeric_operator(
                diagnostics::diagnostic_operator_from_ast(&operator),
                left_type,
                right_type,
                family,
                error,
                span,
            )
        })?;
    let result_type = match result {
        GenericNumericResult::Parameter(id) => id,
        GenericNumericResult::Concrete(scalar) => scalar.type_id(types),
        GenericNumericResult::Bool => types.builtins().bool,
    };
    Ok(Some(ResolvedOperation {
        operator,
        span,
        result_type,
        left_type,
        right_type,
        kind: if numeric.is_some() {
            ResolvedOperationKind::GenericNumeric {
                dec_power: operator == Operator::Exponent && types.is_decimal_domain(left_type),
            }
        } else {
            ResolvedOperationKind::NonNumeric
        },
        failure: failure.map(|codes| ImplicitFailureContributor {
            span,
            codes,
            source: ImplicitFailureSource::NumericOperation,
        }),
    }))
}

pub(super) fn resolve_unary_operator_type(
    op: &Operator,
    operand: TypeId,
    span: Option<SourceSpan>,
    type_environment: &TypeEnvironment,
) -> Result<TypeId, ExpressionTypingError> {
    unary::resolve_unary_operator_type(op, operand, span, type_environment)
}

pub(super) fn resolve_binary_operator_type(
    lhs: TypeId,
    rhs: TypeId,
    op: &Operator,
    span: Option<SourceSpan>,
    type_environment: &TypeEnvironment,
    path_fork: &PathInternerFork,
    can_access_field: &dyn Fn(PathId) -> bool,
) -> Result<TypeId, ExpressionTypingError> {
    if logical::is_logical_operator(op) {
        return logical::resolve_logical_operator_type(lhs, rhs, op, span, type_environment);
    }

    if comparison::is_comparison_operator(op) {
        return comparison::resolve_comparison_operator_type(
            lhs,
            rhs,
            op,
            span,
            type_environment,
            path_fork,
            can_access_field,
        );
    }

    arithmetic::resolve_arithmetic_operator_type(lhs, rhs, op, span, type_environment)
}
