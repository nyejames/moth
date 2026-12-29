//! Resolves transient expression syntax into phase-owned semantic operation nodes.
//!
//! Literal and operator typing precede constant substitution and folding. Completed results
//! retain canonical operation facts and occurrence metadata, never an RPN payload.
//! Construction and returned roots carry owner-bound handles while RPN buffers and the
//! operation stack retain compact raw IDs attached only at constructor boundaries.

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_eval::{
    ConstantFoldOutcome, ExplicitConstantPayload, FoldRequirement, FoldServices, constant_fold,
    constant_fold_with_dec_power_exponent_depth, explicit_constant_operand,
};
use crate::compiler_frontend::ast::const_values::const_execution::{
    ConstExecutionServices, rewrite_required_const_calls,
};
use crate::compiler_frontend::ast::const_values::required_calls::has_deferred_required_call;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::expressions::expression_kind::Operator;
use crate::compiler_frontend::ast::expressions::expression_rpn::{
    ExpressionRpnItem, ResolvedOperation,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOp, ExpressionOperationView, OwnedExpr,
};
use crate::compiler_frontend::ast::templates::template_control_flow::TemplateFoldBinding;
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::OperatorOperandPosition;
use crate::compiler_frontend::compiler_messages::TypeMismatchContext;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    generics_traits_api, token_lexical,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::generic_parameters::NumericFamily;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};
use crate::compiler_frontend::numeric_text::parse::{
    invalid_family_literal, materialize_fixed_scalar, materialize_number,
};
use crate::compiler_frontend::numeric_text::token::NumericLiteralToken;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::type_coercion::compatibility::is_type_compatible;
use crate::compiler_frontend::type_coercion::parse_context::ExpectedType;
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::decimal::NumberScale;
use moth_lexical::numeric::fixed_scalar::FixedScalar;
use moth_lexical::numeric::grammar::NumericLiteralKind;
use moth_lexical::numeric::parse::literal_kind_initialises;

use super::generic_arithmetic::ArithmeticCheck;
use super::ordering;
use super::result_type::{binary_missing_operand_position, resolve_expression_result_type};
use super::typing_error::ExpressionTypingError;

/// Resolve a parsed expression fragment into one fully typed, owner-bound expression handle.
///
/// WHAT: orders unresolved syntax, selects literal contexts and resolves operator types before
///       folding and final receiving validation.
/// WHY: Exact numeric receivers and local peers choose literal domains before arithmetic, while the
///      canonical operator policy remains the sole source of result types.
#[allow(
    clippy::too_many_arguments,
    reason = "expression evaluation keeps scope, RPN nodes, type interner, expression builder, const store, expected type, value mode, string table, and path fork as separate borrows at the shared operator-folding entry point"
)]
pub fn evaluate_expression(
    context: &ScopeContext,
    nodes: Vec<ExpressionRpnItem>,
    type_interner: &mut AstTypeInterner<'_>,
    expressions: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    expected_type: &mut ExpectedType,
    mismatch_context: TypeMismatchContext,
    value_mode: &ValueMode,
    string_table: &mut StringTable,
    path_fork: &PathInternerFork,
) -> Result<OwnedExpr, ExpressionTypingError> {
    let root = evaluate_expression_inner(
        context,
        nodes,
        type_interner,
        expressions,
        const_values,
        expected_type,
        mismatch_context,
        value_mode,
        string_table,
        path_fork,
    )?;

    // Required source const calls fold at the one expression completion boundary. A module with
    // no const callable returns before touching the executables map, so ordinary expression
    // parsing pays neither the borrow nor a graph walk.
    // A const body is not executed while it is parsed. Its required calls fold with the
    // call-site parameter bindings when the prepared executable runs.
    if context.is_const_body()
        || !context.has_const_functions()
        || context.stages_expression_calls()
    {
        return Ok(root);
    }
    if has_deferred_required_call(root.id(), expressions, context)? {
        return Ok(root);
    }
    complete_required_const_calls(
        context,
        root,
        type_interner.environment(),
        expressions,
        const_values,
        string_table,
        path_fork,
    )
}

/// Complete an expression outside an active template iteration.
pub(crate) fn complete_required_const_calls(
    context: &ScopeContext,
    root: OwnedExpr,
    types: &TypeEnvironment,
    expressions: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &PathInternerFork,
) -> Result<OwnedExpr, ExpressionTypingError> {
    complete_required_const_calls_in_scope(
        &[],
        context,
        root,
        types,
        expressions,
        const_values,
        string_table,
        path_fork,
    )
}

/// Complete a typed expression once the declaration walk has prepared its required callees.
#[allow(
    clippy::too_many_arguments,
    reason = "template arguments retain the source loop bindings of this call site, not callee locals"
)]
pub(crate) fn complete_required_const_calls_in_scope(
    bindings: &[TemplateFoldBinding],
    context: &ScopeContext,
    root: OwnedExpr,
    types: &TypeEnvironment,
    expressions: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &PathInternerFork,
) -> Result<OwnedExpr, ExpressionTypingError> {
    // The map is attached once the environment knows the module's const callables; it can still
    // be empty while bodies are being prepared, which leaves this expression unchanged.
    let Some(executables) = context.const_function_executables() else {
        return Ok(root);
    };
    if matches!(
        expressions.view_owned(root)?.operation(),
        ExpressionOperationView::Constant(_)
    ) {
        return Ok(root);
    }
    let registry = executables.borrow();
    let original = root.id();
    let rewritten = rewrite_required_const_calls(
        ConstExecutionServices {
            builder: expressions,
            constants: const_values,
            executables: &registry,
            scope: context,
            string_table,
            types,
            path_fork,
        },
        original,
        bindings,
    )
    .map_err(ExpressionTypingError::from)?;
    drop(registry);
    if rewritten == original {
        return Ok(root);
    }
    // Folding a call can expose an ordinary operator expression whose operands are now
    // constants. Re-enter the shared folder once so the completed expression has the same
    // constant shape it would have had if the call had authored a literal.
    let outcome = constant_fold(
        rewritten,
        expressions,
        const_values,
        FoldServices::new(
            string_table,
            Some(context),
            Some(context.external_package_registry.as_ref()),
        ),
        FoldRequirement::Opportunistic,
    )
    .map_err(ExpressionTypingError::from)?;
    let folded = match outcome {
        ConstantFoldOutcome::Folded(root) | ConstantFoldOutcome::NotConstant(root) => root,
        ConstantFoldOutcome::Refused { root, .. } => root,
    };
    Ok(expressions.own(folded))
}

#[allow(
    clippy::too_many_arguments,
    reason = "the inner entry keeps the public wrapper's exact inputs because the const executor calls it directly with its own borrowed resources; an input struct would change that caller, not remove the list"
)]
fn evaluate_expression_inner(
    context: &ScopeContext,
    nodes: Vec<ExpressionRpnItem>,
    type_interner: &mut AstTypeInterner<'_>,
    expressions: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    expected_type: &mut ExpectedType,
    mismatch_context: TypeMismatchContext,
    value_mode: &ValueMode,
    string_table: &mut StringTable,
    path_fork: &PathInternerFork,
) -> Result<OwnedExpr, ExpressionTypingError> {
    // Single value-position choke point: a Never call has no value, whether it is the whole
    // fragment or one operand inside an operator, cast, constructor, collection, map, template,
    // condition or assertion. Only the statement entry above may accept it.
    if let Some(never_call) = nodes.iter().find_map(|item| match item {
        ExpressionRpnItem::NeverCall(never_call) => Some(never_call.as_ref()),
        _ => None,
    }) {
        return Err(never_call.used_as_value_diagnostic().into());
    }

    let (mut ordered_nodes, span) = ordering::order_expression_nodes(nodes, expressions)?;
    let literal_destination =
        numeric_literal_destination(type_interner.environment(), expected_type);

    // Fast path: a single R-value needs no operator resolution or RPN assembly.
    if ordered_nodes.len() == 1 {
        if matches!(
            &ordered_nodes[0],
            ExpressionRpnItem::PendingNumericLiteral { .. }
        ) {
            materialize_pending_literal(
                &mut ordered_nodes,
                0,
                literal_destination,
                expressions,
                const_values,
                string_table,
            )?;
        }

        let ExpressionRpnItem::Operand(expression) = &ordered_nodes[0] else {
            return Err(lone_operator_missing_operand(
                &ordered_nodes[0],
                string_table,
            ));
        };

        let requirement = if context.kind.is_constant_context() {
            FoldRequirement::Required
        } else {
            FoldRequirement::Opportunistic
        };
        let only_expression = match constant_fold(
            *expression,
            expressions,
            const_values,
            FoldServices::new(
                string_table,
                Some(context),
                Some(context.external_package_registry.as_ref()),
            ),
            requirement,
        )? {
            ConstantFoldOutcome::Folded(root) | ConstantFoldOutcome::NotConstant(root) => root,
            ConstantFoldOutcome::Refused { root, .. }
                if requirement == FoldRequirement::Opportunistic =>
            {
                root
            }
            ConstantFoldOutcome::Refused { reason, .. } => {
                return Err(reason.into_draft().into());
            }
        };
        // A standalone producer retains its slots for multi-bind, return and handling owners.
        // Only scalar results participate in natural expected-type inference here.
        let Some(value_type_id) = expressions.view(only_expression)?.success_shape().single()
        else {
            return Ok(expressions.own(only_expression));
        };

        validate_expression_result_type(
            expected_type,
            value_type_id,
            mismatch_context,
            ordered_nodes[0].source_span(expressions)?,
            type_interner.environment_mut_for_derived_types(),
        )?;

        // References tighten the expected type so later fragments in the same statement
        // can resolve against the inferred target type.
        if matches!(
            expressions.view(only_expression)?.operation_id(),
            ExpressionOp::Reference(_)
        ) || matches!(
            expected_type,
            ExpectedType::Infer | ExpectedType::NumericLiteral(_)
        ) {
            *expected_type = ExpectedType::Known(value_type_id);
        }

        return Ok(expressions.own(only_expression));
    }

    // General path: resolve operator types across the full RPN shape, then attempt folding.
    // Fast mode belongs to the authoring scope, so a deferred fragment completes under the mode
    // its own statement captured rather than a sibling's.
    let resolved = resolve_expression_result_type(
        &mut ordered_nodes,
        span,
        literal_destination,
        expressions,
        const_values,
        string_table,
        type_interner.environment(),
        path_fork,
        &|field| context.can_access_field(type_interner.environment(), field),
        context.fast_math_active(),
    )?;
    // Fast-use evidence belongs to the authoring scope, so the evaluating context records it
    // before construction and folding can replace the operation.
    for &span in &resolved.fast_operation_spans {
        context.record_fast_operation_witness(span);
    }
    let resolved_type = resolved.type_id;
    let mut operation_failure_facts = resolved.failure_facts;
    validate_expression_result_type(
        expected_type,
        resolved_type,
        mismatch_context,
        span,
        type_interner.environment_mut_for_derived_types(),
    )?;

    if matches!(
        expected_type,
        ExpectedType::Infer | ExpectedType::NumericLiteral(_)
    ) {
        *expected_type = ExpectedType::Known(resolved_type);
    }

    // Preserve standalone place identity: only a typed multi-item consumption substitutes
    // explicit numeric constants, after every authored operand domain has been selected.
    substitute_explicit_numeric_constants(
        &mut ordered_nodes,
        context,
        path_fork,
        type_interner.environment(),
        expressions,
        const_values,
    )?;
    let root = expression_from_resolved_items(
        ordered_nodes,
        type_interner.environment(),
        expressions,
        const_values,
        string_table,
        Some(context),
        path_fork,
        value_mode.as_owned(),
    )?;
    // Logical operations have no separate resolved facts. Keep their operator
    // site rather than replacing it with an unrelated left operand.
    let resolved = expressions.view_owned(root)?;
    let root = if resolved.span() != span
        && !matches!(
            resolved.operation(),
            ExpressionOperationView::LogicalBinary { .. }
        ) {
        let mut input = expressions
            .view_owned(root)?
            .to_completed_input(expressions)?;
        input.span = span;
        expressions.commit_replacement(input)?
    } else {
        root
    };
    increment_frontend_counter(FrontendCounter::ConstantFoldAttemptCount);
    let requirement = if context.kind.is_constant_context() {
        FoldRequirement::Required
    } else {
        FoldRequirement::Opportunistic
    };
    let outcome = constant_fold(
        root.id(),
        expressions,
        const_values,
        FoldServices::new(
            string_table,
            Some(context),
            Some(context.external_package_registry.as_ref()),
        ),
        requirement,
    )?;
    let folded = match outcome {
        ConstantFoldOutcome::Folded(root) => {
            increment_frontend_counter(FrontendCounter::ConstantFoldSuccessCount);
            root
        }
        ConstantFoldOutcome::NotConstant(root) => root,
        ConstantFoldOutcome::Refused { root, .. }
            if requirement == FoldRequirement::Opportunistic =>
        {
            root
        }
        ConstantFoldOutcome::Refused { reason, .. } => {
            return Err(reason.into_draft().into());
        }
    };

    // Surviving operation rows own their contributors. The outer occurrence adds only the
    // pending authored eligibility, even when folding removed the introducing operation.
    operation_failure_facts.summary = Default::default();
    let mut failure = expressions
        .view(folded)?
        .failure_facts()
        .cloned()
        .unwrap_or_default();
    failure.merge_pending_from(&operation_failure_facts);
    if expressions.view(folded)?.failure_facts().is_none() && failure == Default::default() {
        return Ok(expressions.own(folded));
    }
    Ok(expressions.with_failure_facts(expressions.own(folded), failure)?)
}

/// Diagnose a fast-path expression that is only an operator, with no operand.
fn lone_operator_missing_operand(
    item: &ExpressionRpnItem,
    string_table: &mut StringTable,
) -> ExpressionTypingError {
    let (operator, span) = match item {
        ExpressionRpnItem::Operator { operator, span, .. } => (operator, *span),
        ExpressionRpnItem::ResolvedOperator(ResolvedOperation { operator, span, .. }) => {
            (operator, *span)
        }
        _ => {
            return InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Expression ordering produced a single non-operand without an operator spelling.",
            )
            .into();
        }
    };
    let position = if operator.required_values() == 1 {
        OperatorOperandPosition::Unary
    } else {
        binary_missing_operand_position(item)
    };
    token_lexical::missing_operator_operand(string_table.intern(operator.to_str()), position, span)
        .into()
}

fn substitute_explicit_numeric_constants(
    nodes: &mut [ExpressionRpnItem],
    context: &ScopeContext,
    path_fork: &PathInternerFork,
    type_environment: &TypeEnvironment,
    expressions: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
) -> Result<(), ExpressionTypingError> {
    for item in nodes {
        let ExpressionRpnItem::Operand(expression) = item else {
            continue;
        };
        let type_id = expressions.view(*expression)?.value_type_id()?;
        if NumericScalar::from_type_id(type_id, type_environment).is_none() {
            continue;
        }
        if let Some(replacement) = explicit_constant_operand(
            expressions.own(*expression),
            ExplicitConstantPayload::Numeric,
            context,
            path_fork,
            expressions,
            const_values,
        )? {
            *expression = replacement.id();
        }
    }
    Ok(())
}

/// Replace explicit String `#` constant operands of an equality comparison with their values.
///
/// WHAT: only `Equality` and `NotEqual` read String payloads at compile time, so every other
///       operator returns its operands unchanged.
/// WHY: `binary_payload` rejects every other operator on a String constant with a diagnostic,
///      so substituting for them would turn valid runtime String operations, such as
///      concatenation, into compile errors.
fn substitute_explicit_text_equality_operands(
    operator: &Operator,
    left: ExprId,
    right: Option<ExprId>,
    scope: Option<&ScopeContext>,
    path_fork: &PathInternerFork,
    expressions: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
) -> Result<(ExprId, Option<ExprId>), ExpressionTypingError> {
    let Some(scope) = scope else {
        return Ok((left, right));
    };
    if !matches!(operator, Operator::Equality | Operator::NotEqual) {
        return Ok((left, right));
    }
    let left = explicit_text_operand(left, scope, path_fork, expressions, const_values)?;
    let right = right
        .map(|right| explicit_text_operand(right, scope, path_fork, expressions, const_values))
        .transpose()?;
    Ok((left, right))
}

/// Replace one operand that names an explicit String `#` constant with that constant's value.
///
/// WHY: `explicit_constant_operand` is the single replacement owner; this only selects the text
/// payload family for one operand.
fn explicit_text_operand(
    operand: ExprId,
    scope: &ScopeContext,
    path_fork: &PathInternerFork,
    expressions: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
) -> Result<ExprId, ExpressionTypingError> {
    let replacement = explicit_constant_operand(
        expressions.own(operand),
        ExplicitConstantPayload::Text,
        scope,
        path_fork,
        expressions,
        const_values,
    )?;
    Ok(replacement.map_or(operand, |replacement| replacement.id()))
}

/// Materialise one pending literal at its selected destination or natural value mode.
///
/// WHAT: replaces one deferred RPN item with a typed operand and returns its semantic type.
/// WHY: retained lexical facts allow receiving and peer contexts to choose a domain without
///      first producing a bounded integer or binary-float intermediate.
pub(super) fn materialize_pending_literal(
    nodes: &mut [ExpressionRpnItem],
    index: usize,
    destination: Option<PendingLiteralDestination>,
    expressions: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
) -> Result<TypeId, ExpressionTypingError> {
    let expression = {
        let Some(item) = nodes.get(index) else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Pending literal resolution could not retrieve its RPN item.",
            )
            .into());
        };
        let ExpressionRpnItem::PendingNumericLiteral {
            token,
            span,
            value_mode,
        } = item
        else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Pending literal resolution indexed a non-literal RPN item.",
            )
            .into());
        };

        let destination = destination.filter(|destination| match destination {
            PendingLiteralDestination::FixedScalar(scalar) => {
                literal_kind_initialises(token.kind, *scalar)
            }
            PendingLiteralDestination::Number { .. }
            | PendingLiteralDestination::Parameter { .. } => true,
        });

        match destination {
            Some(PendingLiteralDestination::FixedScalar(scalar)) => {
                let value = materialize_fixed_scalar(token, token.sign, scalar, string_table)
                    .map_err(|reason| {
                        token_lexical::invalid_number_literal(token.source_text, reason, *span)
                    })?;
                expressions.fixed_scalar(const_values, value, *span, *value_mode)?
            }
            Some(PendingLiteralDestination::Number { scale, type_id }) => {
                let value = materialize_number(token, token.sign, scale, string_table).map_err(
                    |reason| {
                        token_lexical::invalid_number_literal(token.source_text, reason, *span)
                    },
                )?;
                expressions.number(const_values, value, type_id, *span, *value_mode)?
            }
            Some(PendingLiteralDestination::Parameter { family, type_id }) => {
                if let Some(witness) = invalid_family_literal(token, family, string_table) {
                    return Err(generics_traits_api::generic_numeric_literal(
                        token.source_text,
                        family,
                        witness,
                        *span,
                    )
                    .into());
                }
                expressions.append_expression(
                    ExpressionOp::GenericNumericLiteral {
                        normalized: token.normalized_text,
                        sign: token.sign,
                    },
                    *span,
                    type_id,
                    *value_mode,
                )?
            }
            None => default_materialised_literal(
                token,
                *span,
                *value_mode,
                expressions,
                const_values,
                string_table,
            )?,
        }
    };
    let type_id = expressions.view_owned(expression)?.value_type_id()?;
    let Some(item) = nodes.get_mut(index) else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "Pending literal resolution could not retrieve its RPN item.",
        )
        .into());
    };
    *item = ExpressionRpnItem::Operand(expression.id());

    Ok(type_id)
}

/// Select a receiving literal destination after groups have been ordered.
///
/// Every eligible exact numeric destination reaches raw literal leaves, including leaves
/// beside named operands, before peer context and defaults. Already typed operands always
/// retain their identities, and a destination never retags a completed result.
fn numeric_literal_destination(
    type_environment: &TypeEnvironment,
    expected_type: &ExpectedType,
) -> Option<PendingLiteralDestination> {
    let expected_type_id = expected_type.literal_destination_type_id()?;
    let destination_type_id = type_environment
        .option_inner_type(expected_type_id)
        .unwrap_or(expected_type_id);
    pending_literal_destination_for_type_id(destination_type_id, type_environment)
}

/// A semantic numeric or `Byte` destination eligible for pending-literal materialisation.
#[derive(Clone, Copy)]
pub(crate) enum PendingLiteralDestination {
    /// One exact fixed-width destination, including the non-arithmetic `Byte` octet.
    FixedScalar(FixedScalar),
    /// One exact-decimal destination carrying its already-resolved local identity.
    Number { scale: NumberScale, type_id: TypeId },
    Parameter {
        family: NumericFamily,
        type_id: TypeId,
    },
}

impl PendingLiteralDestination {
    pub(super) fn is_decimal(self) -> bool {
        matches!(
            self,
            Self::Number { .. }
                | Self::Parameter {
                    family: NumericFamily::Dec,
                    ..
                }
        )
    }
}

/// Classify one direct semantic type as an eligible pending-literal destination.
pub(super) fn pending_literal_destination_for_type_id(
    type_id: TypeId,
    type_environment: &TypeEnvironment,
) -> Option<PendingLiteralDestination> {
    if let Some(scale) = type_environment.number_scale(type_id) {
        return Some(PendingLiteralDestination::Number { scale, type_id });
    }
    if let Some(scalar) = type_environment.fixed_scalar(type_id) {
        return Some(PendingLiteralDestination::FixedScalar(scalar));
    }
    type_environment
        .numeric_parameter_family(type_id)
        .map(|family| PendingLiteralDestination::Parameter { family, type_id })
}

/// Default literal materialisation for an unconstrained numeric literal.
///
/// WHAT: whole literals materialise as I32 and decimal/exponent literals as F64, each with the
///       retained token's effective sign applied by the shared destination materialiser.
/// WHY: the language default is an exact width, never a size-selected width.
///      Defaults apply only after every permitted use has contributed.
fn default_materialised_literal(
    token: &NumericLiteralToken,
    span: Option<SourceSpan>,
    value_mode: ValueMode,
    expressions: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
) -> Result<OwnedExpr, ExpressionTypingError> {
    if token.kind == NumericLiteralKind::WholeNumber {
        let value = materialize_fixed_scalar(token, token.sign, FixedScalar::I32, string_table)
            .map_err(|reason| {
                token_lexical::invalid_number_literal(token.source_text, reason, span)
            })?;

        return Ok(expressions.fixed_scalar(const_values, value, span, value_mode)?);
    }

    // The retained token carries one effective sign, so the shared binary-float materialiser
    // rounds and negates in one destination-precision step: no positive intermediate exists and
    // signed zero is preserved exactly.
    let value = materialize_fixed_scalar(token, token.sign, FixedScalar::F64, string_table)
        .map_err(|reason| token_lexical::invalid_number_literal(token.source_text, reason, span))?;

    Ok(expressions.fixed_scalar(const_values, value, span, value_mode)?)
}

/// Compiler-bug error for pending expression syntax that escaped evaluation.
///
/// Group markers disappear during ordering and pending literals during typing. Every later
/// consumer handles their presence as a broken compiler invariant, not a source diagnostic.
pub(crate) fn pending_expression_item_bug(function: &'static str) -> InfrastructureFailure {
    InfrastructureFailure::internal(
        CompilerStage::AstConstruction,
        format!(
            "Pending expression item reached {function}; evaluate_expression must resolve it first."
        ),
    )
}

/// Complete resolved transient postfix syntax as fixed-edge semantic operations.
///
/// WHAT: folds each operand and operator as soon as it is complete, so every constant
/// sub-expression is committed as a `Constant` child of its runtime parents.
/// WHY: folding only the completed root would leave constant operands under a runtime operator.
/// Operands are folded when pushed, so an operator only folds when all of its direct children are
/// already constant; runtime children are never walked again.
#[allow(
    clippy::too_many_arguments,
    reason = "the type environment supplies symbolic domains without borrowing the mutable expression or constant stores"
)]
pub(crate) fn expression_from_resolved_items(
    items: Vec<ExpressionRpnItem>,
    types: &TypeEnvironment,
    expressions: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    scope: Option<&ScopeContext>,
    path_fork: &PathInternerFork,
    value_mode: ValueMode,
) -> Result<OwnedExpr, ExpressionTypingError> {
    let mut stack: Vec<ExprId> = Vec::with_capacity(items.len());
    // Eager folding must still know which operators contribute to a Dec power's I32 exponent,
    // because the enclosing Dec power has not been constructed when the exponent folds. The
    // analysis returns no entries, and allocates no buffer, when the expression holds no power.
    let dec_exponent_depths = dec_power_exponent_depths(&items);
    let mut arithmetic = ArithmeticCheck::prepare(
        &items,
        expressions,
        types,
        scope.is_some_and(ScopeContext::fast_math_active),
    )?;
    for (item_index, item) in items.iter().enumerate() {
        let dec_exponent_depth = dec_exponent_depth_at(&dec_exponent_depths, item_index);
        let known = arithmetic.advance(
            item_index,
            dec_exponent_depth,
            expressions,
            const_values,
            string_table,
        )?;
        match *item {
            ExpressionRpnItem::Operand(id) => {
                expressions.view(id)?;
                let folded = fold_completed_node(
                    id,
                    expressions,
                    const_values,
                    string_table,
                    scope,
                    dec_exponent_depth,
                )?;
                stack.push(folded);
            }
            ExpressionRpnItem::ResolvedOperator(mut facts) => {
                if known {
                    facts.failure = None;
                }
                let right = if facts.operator.required_values() == 2 {
                    Some(stack.pop().ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "Resolved operation lost its right operand.",
                        )
                    })?)
                } else {
                    None
                };
                let left = stack.pop().ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "Resolved operation lost its left operand.",
                    )
                })?;
                let (left, right) = substitute_explicit_text_equality_operands(
                    &facts.operator,
                    left,
                    right,
                    scope,
                    path_fork,
                    expressions,
                    const_values,
                )?;
                let right_constant = match right {
                    Some(right) => is_constant_node(expressions, right)?,
                    None => true,
                };
                let operands_constant = is_constant_node(expressions, left)? && right_constant;
                let node = expressions.resolved_operation(
                    expressions.own(left),
                    right.map(|id| expressions.own(id)),
                    facts,
                    value_mode,
                )?;
                let node = if operands_constant {
                    fold_completed_node(
                        node.id(),
                        expressions,
                        const_values,
                        string_table,
                        scope,
                        dec_exponent_depth,
                    )?
                } else {
                    node.id()
                };
                stack.push(node);
            }
            _ => return Err(pending_expression_item_bug("resolved operation construction").into()),
        }
    }
    let [root] = stack.as_slice() else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "Resolved expression construction did not produce one root.",
        )
        .into());
    };
    Ok(expressions.own(*root))
}

/// Structural Dec-exponent depth for every postfix item.
///
/// WHAT: returns one entry per item, or none when the expression holds no `Dec` power. A nonzero
///       entry means the item's evaluation lies inside the right operand of a `Dec` power, whose
///       exponent is `I32` arithmetic.
/// WHY: construction folds an operator as soon as its operands are constant, so the enclosing
///      `Dec` power does not exist yet when an exponent overflow is raised. One read of the
///      authored postfix shape supplies the missing context. Subtree item counts come from a
///      stack and ranges are marked through a difference array, so the pass is linear. An
///      expression without a `Dec` power returns no entries. A shape that cannot be read also
///      returns no entries, and the construction loop reports the malformed sequence itself.
pub(super) fn dec_power_exponent_depths(items: &[ExpressionRpnItem]) -> Vec<u32> {
    // Most expressions hold no `Dec` power, so the ordinary path must not pay for the structural
    // pass or its three vectors.
    if !items.iter().any(is_dec_power_item) {
        return Vec::new();
    }

    let mut subtree_item_counts: Vec<usize> = Vec::with_capacity(items.len());
    // Each `Dec` power closes its exponent range at its own index, so one delta entry per item
    // covers every marked range.
    let mut depth_deltas: Vec<i32> = vec![0; items.len()];

    for (item_index, item) in items.iter().enumerate() {
        let facts = match item {
            ExpressionRpnItem::Operand(_) => {
                subtree_item_counts.push(1);
                continue;
            }
            ExpressionRpnItem::ResolvedOperator(facts) => facts,
            _ => return Vec::new(),
        };

        let right_item_count = if facts.operator.required_values() == 2 {
            let Some(right_item_count) = subtree_item_counts.pop() else {
                return Vec::new();
            };
            right_item_count
        } else {
            0
        };
        let Some(left_item_count) = subtree_item_counts.pop() else {
            return Vec::new();
        };
        if facts.is_dec_power() {
            let Some(exponent_start) = item_index.checked_sub(right_item_count) else {
                return Vec::new();
            };
            depth_deltas[exponent_start] += 1;
            depth_deltas[item_index] -= 1;
        }
        subtree_item_counts.push(left_item_count + right_item_count + 1);
    }

    let mut depth = 0i32;
    let mut depths = Vec::with_capacity(items.len());
    for delta in &depth_deltas {
        depth += delta;
        depths.push(u32::try_from(depth).unwrap_or(0));
    }
    depths
}

/// Whether one postfix item is a resolved `Dec` power.
fn is_dec_power_item(item: &ExpressionRpnItem) -> bool {
    matches!(item, ExpressionRpnItem::ResolvedOperator(facts) if facts.is_dec_power())
}

/// The Dec exponent depth recorded for one postfix item.
///
/// WHY: an expression without a `Dec` power records no depths, so no item carries exponent
///      context and the construction loop reads zero for each of them.
pub(super) fn dec_exponent_depth_at(depths: &[u32], item_index: usize) -> u32 {
    depths.get(item_index).copied().unwrap_or(0)
}

/// Fold one completed node in place; an opportunistic refusal keeps the node.
///
/// WHAT: `constant_fold` is the single folding owner. A refusal preserves the runtime expression
/// here; a required receiver reports the refusal's owned diagnostic.
/// WHY: `dec_power_exponent_depth` carries the structural Dec exponent context that eager
///      construction cannot observe from the operator alone.
fn fold_completed_node(
    node: ExprId,
    expressions: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    scope: Option<&ScopeContext>,
    dec_power_exponent_depth: u32,
) -> Result<ExprId, ExpressionTypingError> {
    let registry = scope.map(|scope| scope.external_package_registry.as_ref());
    let requirement = if scope.is_some_and(|scope| scope.kind.is_constant_context()) {
        FoldRequirement::Required
    } else {
        FoldRequirement::Opportunistic
    };
    let outcome = constant_fold_with_dec_power_exponent_depth(
        node,
        expressions,
        const_values,
        FoldServices::new(string_table, scope, registry),
        requirement,
        dec_power_exponent_depth,
    )?;
    match outcome {
        ConstantFoldOutcome::Folded(folded) | ConstantFoldOutcome::NotConstant(folded) => {
            Ok(folded)
        }
        ConstantFoldOutcome::Refused { root, .. }
            if requirement == FoldRequirement::Opportunistic =>
        {
            Ok(root)
        }
        ConstantFoldOutcome::Refused { reason, .. } => Err(reason.into_draft().into()),
    }
}

/// Whether a completed node is already a folded `Constant`.
fn is_constant_node(
    expressions: &mut AstExpressionBuilder,
    id: ExprId,
) -> Result<bool, ExpressionTypingError> {
    Ok(matches!(
        expressions.view(id)?.operation_id(),
        ExpressionOp::Constant(_)
    ))
}

/// Validate that an expression's resolved semantic type is compatible with the
/// contextual expectation.
///
/// WHAT: compares canonical `TypeId`s through the `TypeEnvironment`.
/// WHY: compatibility is defined over canonical `TypeId` pairs and queried through the
///      `TypeEnvironment`.
fn validate_expression_result_type(
    expected_type: &mut ExpectedType,
    actual_type_id: TypeId,
    mismatch_context: TypeMismatchContext,
    span: Option<SourceSpan>,
    type_environment: &mut TypeEnvironment,
) -> Result<(), ExpressionTypingError> {
    let Some(expected_type_id) = expected_type.known_type_id() else {
        return Ok(());
    };
    if expected_type_id == type_environment.builtins().string {
        // Text now has a collection identity, so the contextual type is visible while parsing
        // brackets. The enclosing assignment, argument or directive still checks its type
        // boundary and owns dedicated syntax diagnostics such as direct option fallback.
        return Ok(());
    }

    if is_type_compatible(expected_type_id, actual_type_id, type_environment) {
        return Ok(());
    }

    Err(types_borrows_targets::type_mismatch(
        expected_type_id,
        actual_type_id,
        mismatch_context,
        span,
    )
    .into())
}
