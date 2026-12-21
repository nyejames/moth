//! Compile-time loop cursors and template fold bindings.
//!
//! Const templates use range and collection cursors to expand their bodies. Const
//! function statements share the range cursor but can exit before advancing a stalled
//! counter. This module owns cursor arithmetic and leaves body execution to its callers.

use crate::compiler_frontend::ast::ast_nodes::{
    Declaration, LoopBindings, RangeEndKind, RangeLoopSpec,
};
use crate::compiler_frontend::ast::const_values::const_execution::TirLiveItem;
use crate::compiler_frontend::ast::const_values::store::{
    ConstValueId, ConstValuePayload, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOperationView, ExpressionView, OccurrenceFacts,
};
use crate::compiler_frontend::ast::numeric_construction::{DeferredRangeSpec, StatementExpression};
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::InvalidTemplateStructureReason;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::synthetic_interface_provenance::SyntheticInterfaceProvenance;
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarClass, FixedScalarValue};
use moth_lexical::numeric::precision::BinaryFloatPrecision;

/// One binding introduced by const template folding.
///
/// A binding is either a published expression or an executor-owned, attempt-local item.
/// Live items are observed only when the executor rewrites a selected expression.
#[derive(Clone)]
pub(crate) struct TemplateFoldBinding {
    pub(crate) path: PathId,
    pub(crate) value: TemplateBindingValue,
}

#[derive(Clone)]
pub(crate) enum TemplateBindingValue {
    Folded(ExprId),
    Live(TirLiveItem),
    /// A lexical item read retained by the projected slot loop open at `level`.
    LoopItem {
        level: u32,
    },
    /// A lexical source-index read retained by the projected slot loop open at `level`.
    LoopIndex {
        level: u32,
    },
}

impl From<ExprId> for TemplateBindingValue {
    fn from(value: ExprId) -> Self {
        Self::Folded(value)
    }
}

impl TemplateBindingValue {
    pub(crate) fn folded(&self) -> Option<ExprId> {
        match self {
            Self::Folded(value) => Some(*value),
            Self::Live(_) | Self::LoopItem { .. } | Self::LoopIndex { .. } => None,
        }
    }
}

// -------------------------
//  Const Range Streaming
// -------------------------

/// Streaming driver for const numeric range loops.
///
/// WHAT: produces one counter at a time while enforcing the iteration limit and the hardened
///       range edge cases, instead of preallocating a vector.
/// WHY: avoids O(N) upfront allocation for large or unbounded ranges, and keeps validation
///      (zero step, non-finite and non-progressing candidates) near the range shape rather than
///      spread across separate vector-building helpers.
pub(crate) struct ConstRangeCursor {
    kind: ConstRangeCursorKind,
    emitted_iterations: usize,
    finished: bool,
    limit: usize,
    span: Option<SourceSpan>,
    /// How a stalled float step is reported to the loop owner.
    stall_policy: StalledStepPolicy,
    /// A stalled candidate discovered while yielding the current counter: `None` means nothing is
    /// pending, `Some(span)` means the next advance reports it unless the body discarded the
    /// cursor with `break` or `return`.
    pending_no_progress: Option<Option<SourceSpan>>,
    /// The authored step position, or `None` when the step is the implicit `+1`.
    step_span: Option<SourceSpan>,
}

/// How a stalled float step is reported to the loop owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StalledStepPolicy {
    /// Report the stall on the advance that discovers it.
    Immediate,
    /// Yield the current counter once more and report the stall on the next advance.
    ///
    /// WHY: runtime lowering checks a stalled float step after the body, so the const executor
    ///      preserves that order and lets the authored iteration run.
    Deferred,
}

enum ConstRangeCursorKind {
    /// One shared `i128` cursor for every fixed integer counter domain.
    ///
    /// WHAT: the candidate and termination mechanics run once on `i128`; only the emitted
    ///       counter materialises at `scalar`.
    /// WHY: an integer step keeps its own signed width, independent of the counter, so exact
    ///      `i128` arithmetic covers signed minima, unsigned maxima and narrow counters on one
    ///      stepping path without magnitude normalisation or narrowing.
    Integer {
        current: i128,
        end: i128,
        end_kind: RangeEndKind,
        /// The authored signed step widened exactly, or the independent `+1` default. Never zero.
        step: i128,
        scalar: FixedScalar,
    },
    /// A fixed binary-float cursor that rounds every candidate to its own precision.
    ///
    /// WHY: the range's selected precision is kept, so an `F16` counter advances exactly as `F16`
    ///      arithmetic does rather than widening to `F32`.
    FixedFloat {
        current: f64,
        end: f64,
        end_kind: RangeEndKind,
        /// The authored step converted to the counter precision. Never zero.
        step: f64,
        scalar: FixedScalar,
        precision: BinaryFloatPrecision,
    },
}

/// The resolved const values of a range header's three operand slots.
///
/// WHAT: the start, end and optional step after transparent coercion unwrapping.
/// WHY: both counter classes read the same three slots, so one small record keeps the class
///      constructors from repeating the driver's operand plumbing.
pub(crate) struct ConstRangeOperands {
    pub(crate) start: FixedScalarValue,
    pub(crate) end: FixedScalarValue,
    /// The authored step. `None` keeps the independent `+1` default.
    pub(crate) step: Option<FixedScalarValue>,
}

impl ConstRangeCursor {
    pub(crate) fn new(
        range: &RangeLoopSpec,
        expressions: &AstExpressionBuilder,
        constants: &ConstValueStore,
        limit: usize,
        span: Option<SourceSpan>,
        step_span: Option<SourceSpan>,
    ) -> Result<Self, TemplateError> {
        let start = const_numeric_expression(expressions.view(range.start)?, constants)?;
        let end = const_numeric_expression(expressions.view(range.end)?, constants)?;
        let step = range
            .step
            .map(|id| const_numeric_expression(expressions.view(id)?, constants))
            .transpose()?;
        Self::from_operands(
            range,
            ConstRangeOperands { start, end, step },
            limit,
            span,
            step_span,
            StalledStepPolicy::Immediate,
        )
    }

    fn from_operands(
        range: &RangeLoopSpec,
        operands: ConstRangeOperands,
        limit: usize,
        span: Option<SourceSpan>,
        step_span: Option<SourceSpan>,
        stall_policy: StalledStepPolicy,
    ) -> Result<Self, TemplateError> {
        // The typed header already selected the exact counter domain from the bound types.
        let NumericScalar::Fixed(scalar) = range.domain else {
            return Err(invalid_range_bounds(span));
        };
        let kind = match scalar.class() {
            FixedScalarClass::SignedInteger | FixedScalarClass::UnsignedInteger => {
                integer_cursor_kind(scalar, operands, range.end_kind, step_span, span)?
            }
            FixedScalarClass::BinaryFloat => {
                fixed_float_cursor_kind(scalar, operands, range.end_kind, step_span, span)?
            }
            // `Byte` has no range counter domain: the shared selector rejects it and
            // `const_numeric_expression` keeps it out of range operand materialisation.
            FixedScalarClass::Octet => return Err(invalid_range_bounds(span)),
        };

        Ok(Self {
            kind,
            emitted_iterations: 0,
            finished: false,
            limit,
            span,
            step_span,
            stall_policy,
            pending_no_progress: None,
        })
    }

    pub(crate) fn for_execution(
        range: &RangeLoopSpec,
        operands: ConstRangeOperands,
        limit: usize,
        span: Option<SourceSpan>,
        step_span: Option<SourceSpan>,
    ) -> Result<Self, TemplateError> {
        Self::from_operands(
            range,
            operands,
            limit,
            span,
            step_span,
            StalledStepPolicy::Deferred,
        )
    }

    pub(crate) fn iteration_count(&self) -> usize {
        self.emitted_iterations
    }

    pub(crate) fn next_counter(&mut self) -> Result<Option<FixedScalarValue>, TemplateError> {
        if let Some(span) = self.pending_no_progress.take() {
            return Err(invalid_range_step_no_progress(span));
        }
        if self.finished {
            return Ok(None);
        }

        match &mut self.kind {
            ConstRangeCursorKind::Integer {
                current,
                end,
                end_kind,
                step,
                scalar,
            } => {
                // The step sign is the only direction fact: the bounds never infer it and the
                // step is never normalised to a magnitude.
                let ascending = *step > 0;
                if !fixed_integer_range_contains(*current, *end, *end_kind, ascending) {
                    self.finished = true;
                    return Ok(None);
                }

                if self.emitted_iterations >= self.limit {
                    return Err(templates::invalid_template_structure(
                        InvalidTemplateStructureReason::TemplateConstLoopExpansionLimitExceeded {
                            limit: self.limit,
                        },
                        self.span,
                    )
                    .into());
                }

                // Only counter materialisation returns to the source scalar: the
                // candidate/termination mechanics run once on `i128`.
                let counter = fixed_integer_scalar(*scalar, *current)
                    .ok_or_else(|| invalid_range_bounds(self.span))?;
                self.emitted_iterations += 1;

                // An inclusive endpoint is the last value, so no successor is computed past it.
                if *current == *end && *end_kind == RangeEndKind::Inclusive {
                    self.finished = true;
                    return Ok(Some(counter));
                }

                // `i128` holds the sum exactly for every fixed-width counter and signed step, so
                // a huge negative step simply overshoots the bound and the range stops.
                let next = *current + *step;
                if fixed_integer_range_contains(next, *end, *end_kind, ascending) {
                    *current = next;
                } else {
                    self.finished = true;
                }

                Ok(Some(counter))
            }

            ConstRangeCursorKind::FixedFloat {
                current,
                end,
                end_kind,
                step,
                scalar,
                precision,
            } => {
                // The signed step selects direction; a wrong-direction range is empty.
                let ascending = *step > 0.0;
                if !float_range_contains(*current, *end, *end_kind, ascending) {
                    self.finished = true;
                    return Ok(None);
                }

                if self.emitted_iterations >= self.limit {
                    return Err(templates::invalid_template_structure(
                        InvalidTemplateStructureReason::TemplateConstLoopExpansionLimitExceeded {
                            limit: self.limit,
                        },
                        self.span,
                    )
                    .into());
                }

                let counter = FixedScalarValue::binary_float(*scalar, *current)
                    .ok_or_else(|| invalid_range_bounds(self.span))?;
                self.emitted_iterations += 1;

                // An inclusive endpoint has already been emitted; do not try to
                // advance past it, since a rounded stalled update could look in-range.
                if *current == *end && *end_kind == RangeEndKind::Inclusive {
                    self.finished = true;
                    return Ok(Some(counter));
                }

                // Add the signed step and round at the range's own precision before the
                // endpoint and no-progress checks, so narrow counters stall exactly where
                // their arithmetic does.
                let previous = *current;
                let next = precision.round(previous + *step);
                if !next.is_finite() || !float_range_contains(next, *end, *end_kind, ascending) {
                    self.finished = true;
                    return Ok(Some(counter));
                }
                // An in-range candidate that rounds back to the current counter would make the
                // range stall without ever reaching its endpoint.
                if next == previous {
                    if self.stall_policy == StalledStepPolicy::Deferred {
                        self.finished = true;
                        self.pending_no_progress = Some(self.step_span);
                        return Ok(Some(counter));
                    }
                    return Err(invalid_range_step_no_progress(self.step_span));
                }
                *current = next;

                Ok(Some(counter))
            }
        }
    }
}

/// Builds the shared `i128` integer cursor kind for one exact fixed integer domain.
///
/// WHAT: widens the bounds and the authored step to `i128` without narrowing the step to the
///       counter, and rejects a const-known zero step before any bound is examined.
/// WHY: exact arithmetic preserves signed minima and unsigned maxima, and only the emitted
///      counter materialises at the counter scalar.
fn integer_cursor_kind(
    scalar: FixedScalar,
    operands: ConstRangeOperands,
    end_kind: RangeEndKind,
    step_span: Option<SourceSpan>,
    span: Option<SourceSpan>,
) -> Result<ConstRangeCursorKind, TemplateError> {
    let current = fixed_integer_value(operands.start).ok_or_else(|| invalid_range_bounds(span))?;
    let end = fixed_integer_value(operands.end).ok_or_else(|| invalid_range_bounds(span))?;
    let step_span = step_span.or(span);
    // The authored step keeps its own signed width and is never narrowed to the counter. The
    // omitted step is the independent signed `+1` default, not a counter-typed value.
    let step = match operands.step {
        Some(value) => fixed_integer_value(value).ok_or_else(|| invalid_range_bounds(step_span))?,
        None => 1,
    };
    // A const-known zero step fails even when the bounds would visit nothing.
    if step == 0 {
        return Err(invalid_range_step_is_zero(step_span));
    }

    Ok(ConstRangeCursorKind::Integer {
        current,
        end,
        end_kind,
        step,
        scalar,
    })
}

/// Builds the fixed binary-float cursor kind for one exact float counter domain.
///
/// WHAT: rounds every operand to the counter precision, rejects a missing, zero or non-finite
///       step and keeps the signed step unchanged.
/// WHY: candidates round at the counter's own precision, and the step's sign alone selects
///      direction rather than the bounds overriding it.
fn fixed_float_cursor_kind(
    scalar: FixedScalar,
    operands: ConstRangeOperands,
    end_kind: RangeEndKind,
    step_span: Option<SourceSpan>,
    span: Option<SourceSpan>,
) -> Result<ConstRangeCursorKind, TemplateError> {
    // Every candidate rounds to the range's own precision before the endpoint and no-progress
    // checks, so `F16` advances exactly as `F16` arithmetic does instead of widening through an
    // `F32` floor.
    let precision = scalar
        .binary_float_precision()
        .ok_or_else(|| invalid_range_bounds(span))?;
    let current =
        fixed_float_value(operands.start, precision).ok_or_else(|| invalid_range_bounds(span))?;
    let end =
        fixed_float_value(operands.end, precision).ok_or_else(|| invalid_range_bounds(span))?;
    if !current.is_finite() || !end.is_finite() {
        return Err(invalid_range_bounds(span));
    }
    let step_span = step_span.or(span);
    let step = match operands.step {
        // The step was converted to the counter precision before folding, so rounding here only
        // re-applies that owned conversion.
        Some(value) => {
            fixed_float_value(value, precision).ok_or_else(|| invalid_range_bounds(step_span))?
        }
        // A binary-float range always requires an explicit step.
        None => return Err(invalid_range_bounds(span)),
    };
    // `-0.0 == 0.0`, so a folded negative zero fails exactly like an authored integer zero, even
    // for equal endpoints that would otherwise visit nothing.
    if step == 0.0 {
        return Err(invalid_range_step_is_zero(step_span));
    }
    // Compile-time evaluation rejects non-finite constants, so this is a defensive bound check
    // rather than a source-reachable zero or no-progress case.
    if !step.is_finite() {
        return Err(invalid_range_bounds(step_span));
    }

    Ok(ConstRangeCursorKind::FixedFloat {
        current,
        end,
        end_kind,
        step,
        scalar,
        precision,
    })
}

/// The integer payload of a fixed integer value widened to `i128`, exact for every width
/// including `U64`.
fn fixed_integer_value(value: FixedScalarValue) -> Option<i128> {
    value
        .as_i64()
        .map(i128::from)
        .or_else(|| value.as_u64().map(i128::from))
}

/// The binary-float payload rounded once to the cursor precision.
fn fixed_float_value(value: FixedScalarValue, precision: BinaryFloatPrecision) -> Option<f64> {
    value.as_f64().map(|value| precision.round(value))
}

fn fixed_integer_scalar(scalar: FixedScalar, value: i128) -> Option<FixedScalarValue> {
    match scalar.class() {
        FixedScalarClass::SignedInteger => {
            FixedScalarValue::signed(scalar, i64::try_from(value).ok()?)
        }
        FixedScalarClass::UnsignedInteger => {
            FixedScalarValue::unsigned(scalar, u64::try_from(value).ok()?)
        }
        FixedScalarClass::BinaryFloat | FixedScalarClass::Octet => None,
    }
}

fn invalid_range_bounds(span: Option<SourceSpan>) -> TemplateError {
    templates::invalid_template_structure(
        InvalidTemplateStructureReason::TemplateLoopRangeBoundsNotConst,
        span,
    )
    .into()
}

/// The const-time zero step of a range or collection loop.
///
/// WHY: a const-known zero cannot progress, and it is a step fact rather than a non-constant
///      bound fact, so it keeps its own reason at the authored step position.
fn invalid_range_step_is_zero(span: Option<SourceSpan>) -> TemplateError {
    templates::invalid_template_structure(
        InvalidTemplateStructureReason::TemplateLoopStepIsZero,
        span,
    )
    .into()
}

/// A const float range step that rounds back to the current counter.
///
/// WHY: the range cannot reach its endpoint, and the authored step position owns the repair.
fn invalid_range_step_no_progress(span: Option<SourceSpan>) -> TemplateError {
    templates::invalid_template_structure(
        InvalidTemplateStructureReason::TemplateLoopStepNoProgress,
        span,
    )
    .into()
}

fn fixed_integer_range_contains(
    current: i128,
    end: i128,
    end_kind: RangeEndKind,
    ascending: bool,
) -> bool {
    match (ascending, end_kind) {
        (true, RangeEndKind::Exclusive) => current < end,
        (true, RangeEndKind::Inclusive) => current <= end,
        (false, RangeEndKind::Exclusive) => current > end,
        (false, RangeEndKind::Inclusive) => current >= end,
    }
}

impl DeferredRangeSpec {
    /// A pending step can select direction, but cannot include an equal
    /// exclusive endpoint. Keep the step itself for ordinary completion.
    pub(in crate::compiler_frontend::ast::templates) fn equal_exclusive_bounds(
        &self,
        expressions: &AstExpressionBuilder,
        constants: &ConstValueStore,
    ) -> Result<bool, InfrastructureFailure> {
        let (RangeEndKind::Exclusive, StatementExpression::Built(end)) = (self.end_kind, &self.end)
        else {
            return Ok(false);
        };
        let Some(end) = const_numeric_expression_value(expressions.view(*end)?, constants) else {
            return Ok(false);
        };
        let start = match &self.start {
            None => return Ok(fixed_integer_value(end) == Some(0) || end.as_f64() == Some(0.0)),
            Some(StatementExpression::Built(id)) => {
                const_numeric_expression_value(expressions.view(*id)?, constants)
            }
            Some(StatementExpression::Retained(_)) => None,
        };
        Ok(start.is_some_and(|start| {
            match (fixed_integer_value(start), fixed_integer_value(end)) {
                (Some(a), Some(b)) => a == b,
                _ => start
                    .as_f64()
                    .zip(end.as_f64())
                    .is_some_and(|(a, b)| a == b),
            }
        }))
    }
}

/// Count without advancing a cursor. For floats only the first endpoint test
/// is exact without stepping, so only an empty traversal has a known count.
pub(crate) fn constant_range_count(
    range: &RangeLoopSpec,
    expressions: &AstExpressionBuilder,
    constants: &ConstValueStore,
) -> Result<Option<u128>, InfrastructureFailure> {
    let operand = |id| {
        expressions
            .view(id)
            .map(|value| const_numeric_expression_value(value, constants))
    };
    let (Some(start), Some(end)) = (operand(range.start)?, operand(range.end)?) else {
        return Ok(None);
    };
    let step = range.step.map(operand).transpose()?.flatten();
    if let NumericScalar::Fixed(scalar) = range.domain
        && let Some(precision) = scalar.binary_float_precision()
    {
        let (Some(start), Some(end)) = (
            fixed_float_value(start, precision),
            fixed_float_value(end, precision),
        ) else {
            return Ok(None);
        };
        if start == end && matches!(range.end_kind, RangeEndKind::Exclusive) {
            return Ok(Some(0));
        }
        let Some(step) = step.and_then(|value| fixed_float_value(value, precision)) else {
            return Ok(None);
        };
        return Ok(
            (step != 0.0 && !float_range_contains(start, end, range.end_kind, step > 0.0))
                .then_some(0),
        );
    }
    let (Some(start), Some(end)) = (fixed_integer_value(start), fixed_integer_value(end)) else {
        return Ok(None);
    };
    if start == end && matches!(range.end_kind, RangeEndKind::Exclusive) {
        return Ok(Some(0));
    }
    let step = match range.step {
        Some(_) => match step.and_then(fixed_integer_value) {
            Some(step) if step != 0 => step,
            _ => return Ok(None),
        },
        None => 1,
    };
    if !fixed_integer_range_contains(start, end, range.end_kind, step > 0) {
        return Ok(Some(0));
    }
    // The complete distance of any two fixed-width integer bounds fits in i128.
    let distance = start.abs_diff(end);
    let stride = step.unsigned_abs();
    Ok(Some(match range.end_kind {
        RangeEndKind::Exclusive => distance.div_ceil(stride),
        RangeEndKind::Inclusive => distance / stride + 1,
    }))
}

/// The exact fixed value of one const range operand.
///
/// WHAT: accepts a materialised fixed scalar through transparent coercion wrappers.
/// WHY: `Byte` and `Dec` have no range counter domain, so they take the ordinary
///      "bounds are not const" diagnostic instead of selecting a counter.
fn const_numeric_expression(
    expression: ExpressionView<'_>,
    constants: &ConstValueStore,
) -> Result<FixedScalarValue, TemplateError> {
    const_numeric_expression_value(expression, constants)
        .ok_or_else(|| invalid_range_bounds(expression.span()))
}

/// The materialised fixed scalar behind one const operand, or `None` when it is not const.
///
/// WHAT: accepts a constant through transparent coercion wrappers.
/// WHY: range operands and collection steps both read one const numeric slot but own different
///      diagnostics, so value extraction stays free of the caller's reason.
fn const_numeric_expression_value(
    expression: ExpressionView<'_>,
    constants: &ConstValueStore,
) -> Option<FixedScalarValue> {
    match expression.operation() {
        ExpressionOperationView::Constant(id) => const_numeric_payload(id, constants),
        ExpressionOperationView::Reference(path) => constants
            .value_for_path(&path)
            .and_then(|id| const_numeric_payload(id, constants)),
        ExpressionOperationView::Coerce { value, .. } => {
            const_numeric_expression_value(value, constants)
        }
        _ => None,
    }
}

pub(crate) fn const_range_operand_value(
    id: ConstValueId,
    constants: &ConstValueStore,
    span: Option<SourceSpan>,
) -> Result<FixedScalarValue, TemplateError> {
    const_numeric_payload(id, constants).ok_or_else(|| invalid_range_bounds(span))
}

fn const_numeric_payload(
    id: ConstValueId,
    constants: &ConstValueStore,
) -> Option<FixedScalarValue> {
    match constants.payload(id)? {
        ConstValuePayload::FixedScalar(value) if value.scalar() != FixedScalar::Byte => {
            Some(*value)
        }
        ConstValuePayload::Coerced(value) => const_numeric_payload(*value, constants),
        _ => None,
    }
}

fn float_range_contains(current: f64, end: f64, end_kind: RangeEndKind, ascending: bool) -> bool {
    match (ascending, end_kind) {
        (true, RangeEndKind::Exclusive) => current < end,
        (true, RangeEndKind::Inclusive) => current <= end,
        (false, RangeEndKind::Exclusive) => current > end,
        (false, RangeEndKind::Inclusive) => current >= end,
    }
}

// -------------------------
//  Const Collection Stepping
// -------------------------

/// The const-known signed integer step of one collection header.
///
/// WHAT: widens the authored step exactly and keeps its own type independent of the source.
/// WHY: the traversal only needs the exact value, and a runtime-only step must keep the
///      const-required diagnostic rather than being defaulted or narrowed to the source index.
///      `i128` holds every signed fixed-width step exactly, including `I64::MIN`, so no consumer
///      needs a signed `abs`.
pub(crate) fn const_collection_step(
    step: ExprId,
    expressions: &AstExpressionBuilder,
    constants: &ConstValueStore,
    span: Option<SourceSpan>,
) -> Result<i128, TemplateError> {
    let value = const_numeric_expression_value(expressions.view(step)?, constants)
        .ok_or_else(|| invalid_collection_step(span))?;
    signed_collection_step(value).ok_or_else(|| invalid_collection_step(span))
}

/// The evaluated step of a const-executed collection loop, read from its stored value.
///
/// WHY: the const executor holds the step as a value rather than an expression, and both
///      consumers must agree on the exact signed `i128` the shared cursor steps by.
pub(crate) fn const_collection_step_value(
    id: ConstValueId,
    constants: &ConstValueStore,
    span: Option<SourceSpan>,
) -> Result<i128, TemplateError> {
    const_numeric_payload(id, constants)
        .and_then(signed_collection_step)
        .ok_or_else(|| invalid_collection_step(span))
}

fn signed_collection_step(value: FixedScalarValue) -> Option<i128> {
    match value.scalar().class() {
        // The AST admits only signed fixed-width integer steps; anything else is a broken
        // invariant that still reports as a non-const step instead of a panic.
        FixedScalarClass::SignedInteger => value.as_i64().map(i128::from),
        FixedScalarClass::UnsignedInteger
        | FixedScalarClass::BinaryFloat
        | FixedScalarClass::Octet => None,
    }
}

/// Streaming driver for const collection loops.
///
/// WHAT: visits the source's actual indices under the authored signed step and enforces the
///       visited-iteration limit.
/// WHY: enumeration would report wrong indices for a stride and would apply the limit to source
///      positions. Exact `i128` arithmetic also keeps an overshoot from ever materialising an
///      invalid index, including for `I64::MIN`.
pub(crate) struct ConstCollectionCursor {
    /// The next source index to visit, exact so an overshoot never wraps or narrows.
    next_index: i128,
    step: i128,
    /// The source length widened once; every bound test compares against it.
    source_len: i128,
    visited_iterations: usize,
    limit: usize,
    span: Option<SourceSpan>,
}

impl ConstCollectionCursor {
    pub(crate) fn new(
        source_len: usize,
        step: i128,
        limit: usize,
        step_span: Option<SourceSpan>,
        span: Option<SourceSpan>,
    ) -> Result<Self, TemplateError> {
        // A const-known zero step fails even when the source is empty or the step would visit
        // nothing. Range and collection loops share the same const-time zero-step reason.
        if step == 0 {
            return Err(invalid_range_step_is_zero(step_span.or(span)));
        }
        let source_len = i128::try_from(source_len).map_err(|_| {
            crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Const collection source length exceeded I128.",
            )
        })?;
        Ok(Self {
            // The step sign selects the start: positive steps begin at the first source index,
            // negative steps at the last. An empty source starts outside the bounds either way.
            next_index: if step > 0 { 0 } else { source_len - 1 },
            step,
            source_len,
            visited_iterations: 0,
            limit,
            span,
        })
    }

    pub(crate) fn next_index(&mut self) -> Result<Option<usize>, TemplateError> {
        if self.next_index < 0 || self.next_index >= self.source_len {
            return Ok(None);
        }
        if self.visited_iterations >= self.limit {
            return Err(templates::invalid_template_structure(
                InvalidTemplateStructureReason::TemplateConstLoopExpansionLimitExceeded {
                    limit: self.limit,
                },
                self.span,
            )
            .into());
        }

        let index = usize::try_from(self.next_index).map_err(|_| {
            crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Const collection index left the source bounds.",
            )
        })?;
        self.visited_iterations += 1;
        // Exact `i128` addition: a huge step overshoots the bound and the next call stops without
        // constructing an invalid index.
        self.next_index += self.step;
        Ok(Some(index))
    }
}

fn invalid_collection_step(span: Option<SourceSpan>) -> TemplateError {
    templates::invalid_template_structure(
        InvalidTemplateStructureReason::TemplateLoopStepNotConst,
        span,
    )
    .into()
}

// -------------------------
//  Const Collection Items
// -------------------------

pub(crate) fn const_collection_items(
    iterable: ExprId,
    expressions: &mut AstExpressionBuilder,
    constants: &ConstValueStore,
) -> Result<Vec<ExprId>, TemplateError> {
    let iterable = expressions.view(iterable)?;
    let span = iterable.span();
    let mode = iterable.value_mode();
    let values = match iterable.operation() {
        ExpressionOperationView::Collection(items) => {
            return Ok(items.iter().map(|item| item.id()).collect());
        }
        ExpressionOperationView::Coerce { value, .. } => {
            let value = value.id();
            return const_collection_items(value, expressions, constants);
        }
        ExpressionOperationView::Constant(id) => const_collection_payload(id, constants),
        ExpressionOperationView::Reference(path) => constants
            .value_for_path(&path)
            .and_then(|id| const_collection_payload(id, constants)),
        _ => None,
    };
    let Some(values) = values else {
        return Err(templates::invalid_template_structure(
            InvalidTemplateStructureReason::TemplateLoopSourceNotConst,
            span,
        )
        .into());
    };
    let mut items = Vec::with_capacity(values.len());
    for &value in values {
        let metadata = constants.metadata(value).ok_or_else(|| {
            crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Missing const collection item.",
            )
        })?;
        items.push(
            expressions
                .constant(value, metadata.type_id, span, mode)?
                .id(),
        );
    }
    Ok(items)
}

fn const_collection_payload(
    id: ConstValueId,
    constants: &ConstValueStore,
) -> Option<&[ConstValueId]> {
    match constants.payload(id)? {
        ConstValuePayload::Collection(items) => Some(items),
        ConstValuePayload::Coerced(value) => const_collection_payload(*value, constants),
        _ => None,
    }
}

// -------------------------
//  Iteration Bindings
// -------------------------

pub(crate) fn build_range_iteration_bindings(
    bindings: &LoopBindings,
    counter: FixedScalarValue,
    zero_based_index: usize,
    range_provenance: &SyntheticInterfaceProvenance,
    expressions: &mut AstExpressionBuilder,
    constants: &mut ConstValueStore,
) -> Result<Vec<TemplateFoldBinding>, TemplateError> {
    let mut fold_bindings = Vec::with_capacity(2);
    if let Some(item) = &bindings.item {
        let constant = constants.insert_resolved(
            item.type_id,
            ConstValuePayload::FixedScalar(counter),
            item.binding_span,
        )?;
        let value = iteration_constant(expressions, constant, item, range_provenance.clone())?;
        fold_bindings.push(TemplateFoldBinding {
            path: item.id,
            value: value.into(),
        });
    }
    if let Some(index) = &bindings.index {
        fold_bindings.push(iteration_index_binding(
            index,
            zero_based_index,
            range_provenance,
            expressions,
            constants,
        )?);
    }
    Ok(fold_bindings)
}

pub(crate) fn build_collection_iteration_bindings(
    bindings: &LoopBindings,
    item_value: Option<TemplateBindingValue>,
    source_index: usize,
    iterable_provenance: &SyntheticInterfaceProvenance,
    expressions: &mut AstExpressionBuilder,
    constants: &mut ConstValueStore,
) -> Result<Vec<TemplateFoldBinding>, TemplateError> {
    let mut fold_bindings = Vec::with_capacity(2);
    if let Some(item) = &bindings.item {
        let value = match item_value.ok_or_else(|| {
            crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "TIR fold: collection item binding has no selected value.",
            )
        })? {
            TemplateBindingValue::Folded(item_value) => {
                let mut input = expressions
                    .view(item_value)?
                    .to_completed_input(expressions)?;
                input.span = item.binding_span;
                let provenance = input.occurrence.as_ref().map_or_else(
                    || iterable_provenance.clone(),
                    |facts| facts.provenance.union(iterable_provenance),
                );
                input.occurrence = Some(OccurrenceFacts {
                    provenance,
                    diagnostic_spelling: None,
                });
                expressions.commit_replacement(input)?.id().into()
            }
            live @ (TemplateBindingValue::Live(_)
            | TemplateBindingValue::LoopItem { .. }
            | TemplateBindingValue::LoopIndex { .. }) => live,
        };
        fold_bindings.push(TemplateFoldBinding {
            path: item.id,
            value,
        });
    }
    if let Some(index) = &bindings.index {
        fold_bindings.push(iteration_index_binding(
            index,
            source_index,
            iterable_provenance,
            expressions,
            constants,
        )?);
    }
    Ok(fold_bindings)
}

fn iteration_constant(
    expressions: &mut AstExpressionBuilder,
    constant: crate::compiler_frontend::ast::const_values::store::ConstValueId,
    declaration: &Declaration,
    provenance: SyntheticInterfaceProvenance,
) -> Result<ExprId, TemplateError> {
    let mut input = expressions.completed_input(
        crate::compiler_frontend::ast::expressions::expression_store::ExpressionOp::Constant(
            constant,
        ),
        crate::compiler_frontend::ast::expressions::expression_store::SuccessShape::One(
            declaration.type_id,
        ),
        declaration.binding_span,
        ValueMode::ImmutableOwned,
    )?;
    input.occurrence = Some(OccurrenceFacts {
        provenance,
        diagnostic_spelling: None,
    });
    Ok(expressions.commit_replacement(input)?.id())
}

fn iteration_index_binding(
    index: &Declaration,
    position: usize,
    provenance: &SyntheticInterfaceProvenance,
    expressions: &mut AstExpressionBuilder,
    constants: &mut ConstValueStore,
) -> Result<TemplateFoldBinding, TemplateError> {
    let constant = const_iteration_index(index, position, constants)?;
    let value = iteration_constant(expressions, constant, index, provenance.clone())?;
    Ok(TemplateFoldBinding {
        path: index.id,
        value: value.into(),
    })
}

/// Materialize the common zero-based I32 loop index without publishing an expression row.
pub(crate) fn const_iteration_index(
    index: &Declaration,
    position: usize,
    constants: &mut ConstValueStore,
) -> Result<crate::compiler_frontend::ast::const_values::store::ConstValueId, TemplateError> {
    let position = i32::try_from(position).map_err(|_| {
        crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "Const loop position exceeded I32.",
        )
    })?;
    let scalar = FixedScalarValue::signed(FixedScalar::I32, i64::from(position))
        .expect("checked I32 position");
    Ok(constants.insert_resolved(
        index.type_id,
        ConstValuePayload::FixedScalar(scalar),
        index.binding_span,
    )?)
}
