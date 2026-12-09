//! Bounded D16 proof policy for checked numeric operations.
//!
//! WHAT: the single owner of per-cause discharge from exact operand literals. Phase B
//!       `may_trap`/`may_fail` analysis and statement/function verification both ask this module
//!       whether an operation's failure causes are impossible.
//! WHY: acceptance must never depend on a backend or on the later numeric-proof side table. The
//!      policy therefore reads final HIR operands directly and proves only the causes named by the
//!      user contract: a nonzero literal divisor, a signed `//` divisor that is neither zero nor
//!      `-1`, and a non-negative literal exponent.
//!
//! Operand facts are deliberately small. A direct `FixedScalar` literal is exact. A `Load` of a
//! local is exact only when the same block defines it exactly once, before the operation, from a
//! direct fixed scalar and never writes it again. The block walk resets at every block entry and
//! invalidates a local on any later write, so there is no predecessor merge, loop induction or
//! cross-block fact. `Dec` literals never discharge a cause because a `Dec` scale can fail at any
//! divisor. Exact add/subtract/multiply results, binary-float finiteness and range guards are not
//! proved here.

use rustc_hash::FxHashMap;

use crate::compiler_frontend::builtins::error_codes::BuiltinErrorCode;
use crate::compiler_frontend::datatypes::numeric_operators::{
    NumericOperator, fast_numeric_trap_codes, numeric_failure_codes,
};
use crate::compiler_frontend::hir::expression_store::HirExpressionStore;
use crate::compiler_frontend::hir::expressions::HirExpressionKind;
use crate::compiler_frontend::hir::ids::{HirValueId, LocalId};
use crate::compiler_frontend::hir::numeric::{
    HirNumericOp, HirNumericOperands, NumericFailureMode,
};
use crate::compiler_frontend::hir::statements::{HirStatement, HirStatementKind, HirWriteTarget};
use moth_lexical::numeric::fixed_scalar::FixedScalarValue;

/// One block's forward local-literal facts, as seen at the current statement.
///
/// WHAT: locals defined exactly once so far by a direct fixed-scalar write. A second write of any
///       kind replaces the fact with `None` so it can never be used again in this block.
/// WHY: the oracle accepts a `Load` only from this exact definition shape. Keeping the three
///      states in one map makes "defined once" and "never rewritten" the same lookup.
#[derive(Debug, Default)]
pub(crate) struct BlockLiteralFacts {
    locals: FxHashMap<LocalId, Option<FixedScalarValue>>,
}

impl BlockLiteralFacts {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Drop every fact while keeping the map capacity for the next block walk.
    pub(crate) fn reset(&mut self) {
        self.locals.clear();
    }

    /// Resolve one operand to an exact fixed scalar, if the policy has a local fact for it.
    pub(crate) fn fixed_operand(
        &self,
        expressions: &HirExpressionStore,
        operand: HirValueId,
    ) -> Option<FixedScalarValue> {
        match &expressions.expression(operand).kind {
            HirExpressionKind::FixedScalar(value) => Some(*value),
            HirExpressionKind::Load(place)
                if expressions.projections(place.projections).is_empty() =>
            {
                self.locals.get(&place.root).copied().flatten()
            }
            _ => None,
        }
    }

    /// Record every binding this statement writes after its operands have been observed.
    ///
    /// WHAT: a first `DefineLocal` of a direct literal records the value; every direct write
    ///       disqualifies its local. Calls, map operations and projected writes clear every fact
    ///       in the block because final HIR no longer retains argument access modes or alias
    ///       roots: a mutable argument, an escaped reference or a write through an alias may
    ///       update any earlier binding.
    /// WHY: operand evaluation happens before the statement's own writes, so callers observe
    ///      operand facts first and then update the map with this method. Clearing at a possibly
    ///      reference-mutating statement is the only sound policy without retained borrow/alias
    ///      evidence; direct literals and literals defined later still prove independently.
    pub(crate) fn observe_statement(
        &mut self,
        expressions: &HirExpressionStore,
        statement: &HirStatement,
    ) {
        match &statement.kind {
            HirStatementKind::Write { target, value } => match target {
                HirWriteTarget::DefineLocal(local) => {
                    let literal = match &expressions.expression(*value).kind {
                        HirExpressionKind::FixedScalar(literal)
                            if !self.locals.contains_key(local) =>
                        {
                            Some(*literal)
                        }
                        _ => None,
                    };
                    self.locals.insert(*local, literal);
                }
                HirWriteTarget::AssignPlace(_) => {
                    // A projected or aliased place may update any binding whose reference
                    // escaped earlier in the block.
                    self.locals.clear();
                }
            },
            HirStatementKind::Call { .. } => {
                // Mutable `~` arguments have no retained access mode in final HIR; clear every
                // fact rather than trusting a literal a callee may overwrite.
                self.locals.clear();
            }
            HirStatementKind::MapOp { .. } => {
                // Map operations can mutate the receiver and any aliased map argument.
                self.locals.clear();
            }
            HirStatementKind::NumericOp { result, .. }
            | HirStatementKind::FastStoreConversion { result, .. }
            | HirStatementKind::LoopStepFailure { result, .. }
            | HirStatementKind::FormatFloat { result, .. }
            | HirStatementKind::ValidateFloat { result, .. } => {
                self.locals.insert(result.local(), None);
            }
            HirStatementKind::RangeCandidate {
                candidate_result,
                in_range_result,
                ..
            } => {
                self.locals.insert(candidate_result.local(), None);
                self.locals.insert(in_range_result.local(), None);
            }
            HirStatementKind::Expr(_)
            | HirStatementKind::PushRuntimeFragment { .. }
            | HirStatementKind::ReserveCallOperand { .. } => {}
        }
    }
}

/// Whether any trap cause of one operation remains after the bounded policy.
///
/// WHAT: the allocation-free predicate phase B and verification use for liveness and trap sites.
/// WHY: a `NumericFailureMode::Infallible` operation is already total; otherwise only the shared
///      per-cause table decides, so no caller reimplements operator-specific proof.
pub(crate) fn operation_has_remaining_trap_causes(
    expressions: &HirExpressionStore,
    literals: &BlockLiteralFacts,
    op: HirNumericOp,
    operands: &HirNumericOperands,
) -> bool {
    operation_trap_causes(op)
        .iter()
        .copied()
        .any(|cause| !cause_is_discharged(cause, op, operands, literals, expressions))
}

/// Iterate one operation's trap causes that the bounded policy does not discharge.
///
/// WHAT: the remaining causes in the canonical table order, without allocating a set.
/// WHY: diagnostics classify overflow, division, exponent and non-finite wording from the exact
///      causes, while liveness needs only the boolean above.
pub(crate) fn remaining_trap_causes<'a>(
    expressions: &'a HirExpressionStore,
    literals: &'a BlockLiteralFacts,
    op: HirNumericOp,
    operands: &'a HirNumericOperands,
) -> impl Iterator<Item = BuiltinErrorCode> + 'a {
    operation_trap_causes(op)
        .iter()
        .copied()
        .filter(move |cause| !cause_is_discharged(*cause, op, operands, literals, expressions))
}

/// The trap-cause table for one operation's selected semantics.
pub(crate) fn operation_trap_causes(op: HirNumericOp) -> &'static [BuiltinErrorCode] {
    if op.semantics.is_fast() {
        fast_numeric_trap_codes(op.operator, op.domain)
    } else {
        numeric_failure_codes(op.operator, op.domain)
    }
}

/// Whether record delivery already proves the statement cannot fail.
pub(crate) fn failure_mode_is_total(failure_mode: NumericFailureMode) -> bool {
    failure_mode == NumericFailureMode::Infallible
}

fn cause_is_discharged(
    cause: BuiltinErrorCode,
    op: HirNumericOp,
    operands: &HirNumericOperands,
    literals: &BlockLiteralFacts,
    expressions: &HirExpressionStore,
) -> bool {
    match cause {
        BuiltinErrorCode::DivideByZero => right_operand(operands)
            .and_then(|divisor| literals.fixed_operand(expressions, divisor))
            .is_some_and(|divisor| !fixed_scalar_is_zero(divisor)),
        BuiltinErrorCode::IntOverflow => {
            if op.operator != NumericOperator::IntegerDivide {
                return false;
            }
            // The ordinary code table lists `IntOverflow` for every integer `//`; truncating
            // division on an unsigned domain can never overflow, so that cause is impossible.
            let Some((minimum, _)) = op.domain.integer_range() else {
                return true;
            };
            if minimum >= 0 {
                return true;
            }
            right_operand(operands)
                .and_then(|divisor| literals.fixed_operand(expressions, divisor))
                .and_then(|divisor| divisor.as_i64())
                .is_some_and(|divisor| divisor != 0 && divisor != -1)
        }
        BuiltinErrorCode::InvalidExponent => {
            op.operator == NumericOperator::Power
                && right_operand(operands)
                    .and_then(|exponent| literals.fixed_operand(expressions, exponent))
                    .is_some_and(fixed_scalar_is_non_negative_integer)
        }
        // Binary-float finiteness depends on the other operand and the exact result, which this
        // bounded policy never computes.
        BuiltinErrorCode::FloatNonFinite => false,
        // The operation tables only use the four numeric causes above. A future cause has no
        // local proof until this owner learns it, so it remains live.
        _ => false,
    }
}

fn right_operand(operands: &HirNumericOperands) -> Option<HirValueId> {
    match operands {
        HirNumericOperands::Unary { .. } => None,
        HirNumericOperands::Binary { right, .. } => Some(*right),
    }
}

fn fixed_scalar_is_zero(value: FixedScalarValue) -> bool {
    if let Some(integer) = value.as_i64() {
        return integer == 0;
    }
    if let Some(integer) = value.as_u64() {
        return integer == 0;
    }
    // `-0.0 == 0.0` in IEEE comparison, so both signed zeros count as a zero divisor.
    value.as_f64().is_some_and(|float| float == 0.0)
}

fn fixed_scalar_is_non_negative_integer(value: FixedScalarValue) -> bool {
    value.as_i64().is_some_and(|integer| integer >= 0) || value.as_u64().is_some()
}

#[cfg(test)]
#[path = "../tests/constraint_facts_proof_tests.rs"]
mod tests;
