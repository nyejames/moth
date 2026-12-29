//! Backend-neutral numeric operator vocabulary and promotion policy.
//!
//! WHAT: the numeric operator set shared by AST typing, constant folding and HIR checked
//!       operations, plus the one rule table that selects each operation's computation domain.
//! WHY: operator typing, folding and lowering must agree on every operand pair. Deriving all three
//!      from this table keeps one promotion matrix instead of a per-stage classifier that every
//!      new width would have to re-teach.
//!
//! The computation domain is also the result type: both operands convert to it before the
//! operation runs, except `Dec ^ I32` keeps its exact `I32` exponent contract.
//! `Byte` is outside `NumericScalar` and never reaches this policy.

use crate::compiler_frontend::builtins::error_codes::BuiltinErrorCode;
use crate::compiler_frontend::datatypes::generic_parameters::NumericFamily;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use moth_lexical::numeric::decimal::NumberScale;
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarClass};

/// One backend-neutral numeric operator.
///
/// WHAT: the arithmetic shape without its scalar domain. `Divide` is real `/` and
///       `IntegerDivide` is truncating `//`.
/// WHY: the operator vocabulary stays fixed while numeric domains grow; typing, folding, HIR
///      validation and backends combine it with `NumericScalar` to recover the full operation.
///
/// Declared `pub` inside the crate-private `datatypes::numeric_operators` module so public HIR
/// types such as `HirNumericOp` can carry it; the effective visibility stays crate-internal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumericOperator {
    Add,
    Subtract,
    Multiply,
    Divide,
    IntegerDivide,
    Remainder,
    Power,
    Negate,
}

impl NumericOperator {
    /// The canonical operator name used in HIR display (`I8.add`, `F32.divide`, ...).
    pub(crate) fn name(self) -> &'static str {
        match self {
            NumericOperator::Add => "add",
            NumericOperator::Subtract => "subtract",
            NumericOperator::Multiply => "multiply",
            NumericOperator::Divide => "divide",
            NumericOperator::IntegerDivide => "integer_divide",
            NumericOperator::Remainder => "remainder",
            NumericOperator::Power => "power",
            NumericOperator::Negate => "negate",
        }
    }

    /// Whether a zero right operand is a division failure.
    pub(crate) fn has_divisor(self) -> bool {
        matches!(self, Self::Divide | Self::IntegerDivide | Self::Remainder)
    }

    /// Whether the operator takes one operand.
    pub(crate) fn is_unary(self) -> bool {
        matches!(self, NumericOperator::Negate)
    }
}

/// The arithmetic semantics selected for one resolved numeric operation.
///
/// WHAT: distinguishes ordinary checked arithmetic from `$fast_math` arithmetic on the operation
///       itself. Delivery stays separate: `NumericFailureMode` records statement trap/discharge
///       and `Invoke` records recoverable edges.
/// WHY: fast integer arithmetic wraps where checked arithmetic reports overflow, so a backend
///      cannot recover the selected semantics from the operator, domain or failure mode. Dec
///      never selects fast semantics, and the mode never means "catchable" or "infallible".
///
/// Declared `pub` inside the crate-private `datatypes::numeric_operators` module so public HIR
/// types such as `HirNumericOp` can carry it; the effective visibility stays crate-internal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NumericSemantics {
    /// Checked arithmetic: every possible failure is a typed builtin `Error` edge.
    #[default]
    Ordinary,
    /// `$fast_math` arithmetic: fixed integers wrap, and every remaining fault is a fatal trap.
    Fast,
}

impl NumericSemantics {
    /// Whether this mode wraps fixed integers and traps instead of reporting `Error`.
    pub(crate) fn is_fast(self) -> bool {
        matches!(self, NumericSemantics::Fast)
    }
}

/// Selects one resolved operation's semantics from the active lexical mode.
///
/// WHAT: `Fast` only when the authoring scope selected `$fast_math` and the resolved computation
///       domain is a fixed integer or binary float. Integer `/` computes in `F64`, so it is fast;
///       `Dec` domains never are.
/// WHY: every resolution site reads one selector, so deferred completion, folded-away operations
///      and HIR construction agree on which operations entered fast mode. Dec has no fast mode at
///      all, and ordinary checked arithmetic stays the default.
pub(crate) fn numeric_semantics(domain: NumericScalar, fast_math_active: bool) -> NumericSemantics {
    if fast_math_active && (domain.is_integer() || domain.is_binary_float()) {
        NumericSemantics::Fast
    } else {
        NumericSemantics::Ordinary
    }
}

/// The computation (and result) domain of a binary arithmetic operation, or `None` when the
/// operand pair does not support the operator.
///
/// - Two fixed integers use their common integer type; eligible `/` computes in `F64`.
/// - Two fixed binary floats use the wider precision, with `F16` keeping its own precision;
///   `//` is invalid between binary floats.
/// - Fixed integers and binary floats never mix: those pairs need an explicit conversion.
/// - `Dec` operations retain the Dec operand's scale and mix with fixed integers, except
///   `Dec ^ I32`, whose exponent stays the exact `I32` contract. No other exponent is an
///   implicit `Dec` exponent.
/// - Different Dec scales, `Byte` and non-integer `Dec` mixes reject.
pub(crate) fn binary_operation_domain(
    operator: NumericOperator,
    left: NumericScalar,
    right: NumericScalar,
) -> Option<NumericScalar> {
    if operator.is_unary() {
        return None;
    }

    match (left, right) {
        (NumericScalar::Fixed(left), NumericScalar::Fixed(right)) => {
            fixed_binary_operation_domain(operator, left, right)
        }

        (NumericScalar::Number(scale), NumericScalar::Fixed(FixedScalar::I32))
            if operator == NumericOperator::Power =>
        {
            Some(NumericScalar::Number(scale))
        }
        (NumericScalar::Number(scale), NumericScalar::Number(right_scale))
            if scale == right_scale =>
        {
            number_binary_operation_domain(operator, scale)
        }
        (NumericScalar::Number(scale), right) if right.is_integer() => {
            number_binary_operation_domain(operator, scale)
        }
        (left, NumericScalar::Number(scale)) if left.is_integer() => {
            number_binary_operation_domain(operator, scale)
        }
        _ => None,
    }
}

/// The selected counter domain for a range header, or `None` when its bounds have no shared
/// range domain.
///
/// WHAT: the start and end bounds combine through the pairwise `Add` table, so mixed widths
///       promote through their common integer/float type (e.g. `I8`/`U16`) while integer/float
///       mixtures stay rejected. `Dec` bounds reject outright: a range counter is not an
///       ordinary Dec-mixing expression.
/// WHY: the counter domain is a function of the bounds alone. A step keeps its own type and
///      never changes the counter, so this selector must not see it. AST parsing selects the
///      header's counter domain through this selector; HIR lowering and const folding then
///      consume that selected domain.
pub(crate) fn range_iteration_domain(
    start: NumericScalar,
    end: NumericScalar,
) -> Option<NumericScalar> {
    if [start, end]
        .into_iter()
        .any(|operand| matches!(operand, NumericScalar::Number(_)))
    {
        return None;
    }

    // Fixed-width bounds keep the pairwise table: mixed widths promote through their common
    // integer/float type, while integer/float mixtures stay rejected.
    binary_operation_domain(NumericOperator::Add, start, end)
}
fn number_binary_operation_domain(
    operator: NumericOperator,
    scale: NumberScale,
) -> Option<NumericScalar> {
    let supported = match operator {
        NumericOperator::Add
        | NumericOperator::Subtract
        | NumericOperator::Multiply
        | NumericOperator::Remainder => true,
        NumericOperator::Divide => scale != NumberScale::ZERO,
        NumericOperator::IntegerDivide => scale == NumberScale::ZERO,
        NumericOperator::Power | NumericOperator::Negate => false,
    };
    supported.then_some(NumericScalar::Number(scale))
}

fn fixed_binary_operation_domain(
    operator: NumericOperator,
    left: FixedScalar,
    right: FixedScalar,
) -> Option<NumericScalar> {
    if is_fixed_integer(left) && is_fixed_integer(right) {
        let common = common_fixed_integer(left, right)?;
        let domain = match operator {
            NumericOperator::Divide => FixedScalar::F64,
            _ => common,
        };
        return Some(NumericScalar::Fixed(domain));
    }

    if is_fixed_float(left) && is_fixed_float(right) {
        if operator == NumericOperator::IntegerDivide {
            return None;
        }
        // Different precisions keep the wider one and equal precisions keep their own
        // type, so `F16` has no minimum-`F32` semantic domain.
        let wider = if left.bit_width() >= right.bit_width() {
            left
        } else {
            right
        };
        return Some(NumericScalar::Fixed(wider));
    }

    None
}

/// `Dec` keeps its scale, and a fixed signed integer or binary float keeps its own type:
/// `-I8` is `I8`, `-I64` is `I64` and `-F16` is `F16`. Every unsigned integer and `Byte` is
/// rejected, including a known zero: there is no automatic signed promotion for unary minus.
pub(crate) fn negation_domain(operand: NumericScalar) -> Option<NumericScalar> {
    match operand {
        NumericScalar::Number(_) => Some(operand),
        NumericScalar::Fixed(scalar) => match scalar.class() {
            FixedScalarClass::SignedInteger | FixedScalarClass::BinaryFloat => Some(operand),
            FixedScalarClass::UnsignedInteger | FixedScalarClass::Octet => None,
        },
    }
}

/// Whether two numeric domains support equality and ordering with each other.
///
/// Fixed integer pairs compare exactly, including `I64` with `U64`, and fixed binary floats
/// compare by numeric value. Fixed integers and binary floats never compare: those pairs need an
/// explicit conversion. `Dec` compares exactly at equal scales and with any fixed integer;
/// different scales, non-integer `Dec` mixes and `Byte` reject.
pub(crate) fn comparison_supported(left: NumericScalar, right: NumericScalar) -> bool {
    match (left, right) {
        (NumericScalar::Fixed(left), NumericScalar::Fixed(right)) => {
            (is_fixed_integer(left) && is_fixed_integer(right))
                || (is_fixed_float(left) && is_fixed_float(right))
        }
        (NumericScalar::Number(_), NumericScalar::Fixed(fixed))
        | (NumericScalar::Fixed(fixed), NumericScalar::Number(_)) => is_fixed_integer(fixed),
        (NumericScalar::Number(left_scale), NumericScalar::Number(right_scale)) => {
            left_scale == right_scale
        }
    }
}

/// Exact comparison semantics, distinct from the arithmetic common-domain policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumericComparisonDomain {
    ExactInteger,
    BinaryFloat,
    Number(NumberScale),
}

pub(crate) fn comparison_domain(
    left: NumericScalar,
    right: NumericScalar,
) -> Option<NumericComparisonDomain> {
    if !comparison_supported(left, right) {
        return None;
    }
    match (left, right) {
        (NumericScalar::Number(scale), _) | (_, NumericScalar::Number(scale)) => {
            Some(NumericComparisonDomain::Number(scale))
        }
        _ if left.is_integer() && right.is_integer() => Some(NumericComparisonDomain::ExactInteger),
        _ => Some(NumericComparisonDomain::BinaryFloat),
    }
}

/// The common arithmetic type of two fixed integers, or `None` when no fixed integer type
/// represents every value of both.
///
/// WHAT: the narrowest supported fixed integer type whose complete range contains both complete
///       operand ranges. Equal types keep their own type (`I8 + I8 -> I8`, `U8 + U8 -> U8`),
///       same-signedness operands take the wider width, and mixed signedness takes the smallest
///       signed type, so `I32 + U32 -> I64` and any `U64` pairing with a signed type has no
///       common type. No 32-bit minimum applies.
/// WHY: the choice depends only on the operand types, never on known values or the receiving
///      context, so every stage reaches the same answer. Non-integer inputs return `None`.
pub(crate) fn common_fixed_integer(left: FixedScalar, right: FixedScalar) -> Option<FixedScalar> {
    if !is_fixed_integer(left) || !is_fixed_integer(right) {
        return None;
    }

    let left_signed = left.class() == FixedScalarClass::SignedInteger;
    let right_signed = right.class() == FixedScalarClass::SignedInteger;

    // A signed type needs one more bit than an unsigned type of the same width, so the required
    // width is the larger operand width, plus one when a signed type must cover an unsigned one.
    let required_bits = match (left_signed, right_signed) {
        (true, true) | (false, false) => left.bit_width().max(right.bit_width()),
        (true, false) => left.bit_width().max(right.bit_width() + 1),
        (false, true) => right.bit_width().max(left.bit_width() + 1),
    };

    // The smallest supported width that contains both complete operand ranges. A `U64`
    // paired with a signed type needs 65 bits and therefore has no common type.
    match (required_bits, left_signed || right_signed) {
        (0..=8, true) => Some(FixedScalar::I8),
        (9..=16, true) => Some(FixedScalar::I16),
        (17..=32, true) => Some(FixedScalar::I32),
        (33..=64, true) => Some(FixedScalar::I64),
        (0..=8, false) => Some(FixedScalar::U8),
        (9..=16, false) => Some(FixedScalar::U16),
        (17..=32, false) => Some(FixedScalar::U32),
        (33..=64, false) => Some(FixedScalar::U64),
        _ => None,
    }
}

/// Whether a checked numeric operation provably cannot fail from its operand types alone.
/// WHAT: the single backend-independent semantic discharge predicate. True only when every
///       operand and the result domain are fixed-width integer scalars and the complete
///       canonical result range of `Add` / `Subtract` / `Multiply` / `Negate` lies inside the
///       result domain's range, computed with `i128` endpoint arithmetic. `Divide`,
///       `IntegerDivide`, `Remainder` and `Power` always return false, as does any operation
///       involving a binary float, `Dec`/`Number` or `Byte`.
/// WHY: AST failure facts and HIR emission share one proof of infallibility so debug and
///      release accept the same source. Optional backend check elision stays in
///      `analysis/numeric_proofs` and never feeds this predicate.
pub(crate) fn numeric_operation_cannot_fail(
    operator: NumericOperator,
    left: NumericScalar,
    right: Option<NumericScalar>,
    domain: NumericScalar,
) -> bool {
    let result_range = match domain.integer_range() {
        Some(range) => range,
        None => return false,
    };
    match operator {
        NumericOperator::Add | NumericOperator::Subtract | NumericOperator::Multiply => {
            let Some(right) = right else {
                return false;
            };
            let (Some(left_range), Some(right_range)) =
                (left.integer_range(), right.integer_range())
            else {
                return false;
            };
            let Some(result) = checked_result_range(operator, left_range, Some(right_range)) else {
                return false;
            };
            result.0 >= result_range.0 && result.1 <= result_range.1
        }
        NumericOperator::Negate => {
            if right.is_some() {
                return false;
            }
            let Some(operand_range) = left.integer_range() else {
                return false;
            };
            let Some(result) = checked_result_range(operator, operand_range, None) else {
                return false;
            };
            // Negation consumes its promoted domain: the operand already carries the result
            // type, so the mathematical range must fit the same domain.
            result.0 >= result_range.0 && result.1 <= result_range.1
        }
        NumericOperator::Divide
        | NumericOperator::IntegerDivide
        | NumericOperator::Remainder
        | NumericOperator::Power => false,
    }
}

/// Mathematical result range for add, subtract, multiply or negate over closed `i128` intervals.
///
/// `None` means an unsupported operator, mismatched arity or unrepresentable intermediate.
/// Callers treat it as unproved, never wrapping.
pub(crate) fn checked_result_range(
    operator: NumericOperator,
    left: (i128, i128),
    right: Option<(i128, i128)>,
) -> Option<(i128, i128)> {
    match operator {
        NumericOperator::Add => {
            let right = right?;
            Some((left.0.checked_add(right.0)?, left.1.checked_add(right.1)?))
        }
        NumericOperator::Subtract => {
            let right = right?;
            Some((left.0.checked_sub(right.1)?, left.1.checked_sub(right.0)?))
        }
        NumericOperator::Multiply => {
            let right = right?;
            let mut low = i128::MAX;
            let mut high = i128::MIN;
            for left_endpoint in [left.0, left.1] {
                for right_endpoint in [right.0, right.1] {
                    let product = left_endpoint.checked_mul(right_endpoint)?;
                    low = low.min(product);
                    high = high.max(product);
                }
            }
            Some((low, high))
        }
        NumericOperator::Negate if right.is_none() => {
            Some((left.1.checked_neg()?, left.0.checked_neg()?))
        }
        _ => None,
    }
}

fn is_fixed_integer(scalar: FixedScalar) -> bool {
    matches!(
        scalar.class(),
        FixedScalarClass::SignedInteger | FixedScalarClass::UnsignedInteger
    )
}

fn is_fixed_float(scalar: FixedScalar) -> bool {
    scalar.class() == FixedScalarClass::BinaryFloat
}

/// The recoverable builtin failure codes of one checked numeric operation.
///
/// WHAT: the single owner of the operator/domain code set. Empty means the operation has no
///       runtime failure edge: binary-float negation is exact, and non-dividing, non-power
///       `Dec` arithmetic is exact at its scale.
/// WHY: AST failure facts, the AST active-contributor verdict, HIR lane installation and
///      convergence must agree on which operations can fail. A second table would let one
///      stage split or reject what another stage calls infallible.
pub(crate) fn numeric_failure_codes(
    operator: NumericOperator,
    domain: NumericScalar,
) -> &'static [BuiltinErrorCode] {
    let divides = operator.has_divisor();
    if domain.is_binary_float() {
        if divides {
            return &[
                BuiltinErrorCode::DivideByZero,
                BuiltinErrorCode::FloatNonFinite,
            ];
        }
        return if operator == NumericOperator::Negate {
            &[]
        } else {
            &[BuiltinErrorCode::FloatNonFinite]
        };
    }
    if domain.is_integer() {
        return match operator {
            NumericOperator::Divide | NumericOperator::Remainder => {
                &[BuiltinErrorCode::DivideByZero]
            }
            NumericOperator::IntegerDivide => &[
                BuiltinErrorCode::DivideByZero,
                BuiltinErrorCode::IntOverflow,
            ],
            NumericOperator::Power => &[
                BuiltinErrorCode::IntOverflow,
                BuiltinErrorCode::InvalidExponent,
            ],
            _ => &[BuiltinErrorCode::IntOverflow],
        };
    }
    if divides {
        &[BuiltinErrorCode::DivideByZero]
    } else if operator == NumericOperator::Power {
        &[BuiltinErrorCode::InvalidExponent]
    } else {
        &[]
    }
}

/// The fatal trap causes of one fast numeric operation.
///
/// WHAT: the single owner of the operator/domain trap-cause set for `NumericSemantics::Fast`.
///       Empty means the fast operation is total. Fast `+ - *` and unary `-` wrap a fixed integer
///       and never trap; signed `//` traps on a zero divisor or `MIN // -1`; `%` traps on a zero
///       divisor only; signed `^` traps on a negative exponent while unsigned `^` cannot fail.
///       Binary floats trap on a non-finite result, and `/`/`%` additionally on a signed-zero
///       divisor. `Dec` never enters fast mode, so it has no causes.
/// WHY: fast failures are fatal traps, not recoverable `Error` edges, so they cannot share the
///      ordinary code set. Reusing `BuiltinErrorCode` as the cause identity keeps one failure
///      vocabulary and gives each trap its canonical message without a second taxonomy. HIR
///      delivery reads this table alone to choose `Infallible` or `Fatal`.
pub(crate) fn fast_numeric_trap_codes(
    operator: NumericOperator,
    domain: NumericScalar,
) -> &'static [BuiltinErrorCode] {
    if domain.is_binary_float() {
        return match operator {
            NumericOperator::Negate => &[],
            NumericOperator::Divide | NumericOperator::Remainder => &[
                BuiltinErrorCode::DivideByZero,
                BuiltinErrorCode::FloatNonFinite,
            ],
            NumericOperator::Add
            | NumericOperator::Subtract
            | NumericOperator::Multiply
            | NumericOperator::Power => &[BuiltinErrorCode::FloatNonFinite],
            // Truncating division has no binary-float domain; it is only reachable as a
            // compiler bug, and claiming a cause would misreport it as a fast trap.
            NumericOperator::IntegerDivide => &[],
        };
    }
    if !domain.is_integer() {
        return &[];
    }
    let signed = domain
        .integer_range()
        .is_some_and(|(minimum, _)| minimum < 0);
    match operator {
        NumericOperator::Add
        | NumericOperator::Subtract
        | NumericOperator::Multiply
        | NumericOperator::Negate => &[],
        // Integer `/` always resolves to the real-division `F64` domain, so this arm mirrors the
        // ordinary zero-divisor rule for a defensive classification only.
        NumericOperator::Divide | NumericOperator::Remainder => &[BuiltinErrorCode::DivideByZero],
        NumericOperator::IntegerDivide if signed => &[
            BuiltinErrorCode::DivideByZero,
            BuiltinErrorCode::IntOverflow,
        ],
        NumericOperator::IntegerDivide => &[BuiltinErrorCode::DivideByZero],
        NumericOperator::Power if signed => &[BuiltinErrorCode::InvalidExponent],
        NumericOperator::Power => &[],
    }
}

// -----------------------------------------------------------
//  Universal generic numeric operations
// -----------------------------------------------------------

/// One operand of an operation checked against a generic declaration's family promise.
///
/// `Parameter` carries the canonical parameter `TypeId` and its declared closed family;
/// `Concrete` is an already typed operand (never a raw literal recipe).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GenericOperand {
    Parameter(TypeId, NumericFamily),
    Concrete(NumericScalar),
}

/// Universal result relationship of a generic numeric operation, or ordinary `Bool` comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GenericNumericResult {
    Parameter(TypeId),
    Concrete(NumericScalar),
    Bool,
}

/// Template-time failure of a generic numeric operation.
///
/// `Unsupported` names concrete operand scalar witnesses for a substitution on which the
/// operator itself is invalid. `VaryingResult` carries two `[lhs, rhs, domain]` substitutions
/// when no parameter or concrete result relationship holds uniformly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GenericNumericError {
    Unsupported {
        left: NumericScalar,
        right: Option<NumericScalar>,
    },
    VaryingResult {
        left: [NumericScalar; 3],
        right: [NumericScalar; 3],
        alternate: Option<NumericScalar>,
    },
}

/// Checks one numeric operation for every substitution admitted by its operand families.
///
/// `operator` is `None` for numeric comparisons (`right` required). Arithmetic reuses the
/// concrete domain tables (`binary_operation_domain`, `negation_domain`) and failure
/// discharge (`numeric_operation_cannot_fail`, `numeric_failure_codes`, `numeric_semantics`),
/// so concrete replay reaches the identical rules. Two uses of the same parameter `TypeId`
/// share one substituted type (diagonal witness pairs only); distinct parameters or concrete
/// operands range over all cross pairs. `Dec0` and `Dec1` represent all canonical `Dec` scales
/// without enumerating scales or instantiating templates.
pub(crate) fn generic_operation(
    operator: Option<NumericOperator>,
    left: GenericOperand,
    right: Option<GenericOperand>,
    fast_math_active: bool,
) -> Result<(GenericNumericResult, Option<&'static [BuiltinErrorCode]>), GenericNumericError> {
    let mut first = None;
    let mut differing = None;
    let mut misses_left = None;
    let mut misses_right = None;
    let mut failures: Option<&'static [BuiltinErrorCode]> = None;
    let mut mixed = false;
    let mut check = |lhs, rhs| {
        let invalid = GenericNumericError::Unsupported {
            left: lhs,
            right: rhs,
        };
        let domain = match (operator, rhs) {
            (None, Some(rhs)) if comparison_supported(lhs, rhs) => return Ok(()),
            (Some(NumericOperator::Negate), None) => negation_domain(lhs),
            (Some(op), Some(rhs)) => binary_operation_domain(op, lhs, rhs),
            _ => None,
        }
        .ok_or(invalid)?;
        // A later unsupported pair takes precedence over a varying result.
        // Keep substitutions which disprove each operand relationship. Prefer
        // different result domains so the same pair also rules out a fixed result.
        let example = [lhs, rhs.unwrap_or(lhs), domain];
        if domain != lhs && misses_left.is_none() {
            misses_left = Some(example);
        }
        if Some(domain) != rhs
            && (misses_right.is_none() || misses_left.is_some_and(|other| other[2] != domain))
        {
            misses_right = Some(example);
        }
        if first.get_or_insert(example)[2] != domain {
            differing.get_or_insert(example);
        }
        if let Some(op) = operator
            && !numeric_semantics(domain, fast_math_active).is_fast()
            && !numeric_operation_cannot_fail(op, lhs, rhs, domain)
        {
            let codes = numeric_failure_codes(op, domain);
            if !codes.is_empty() {
                match failures {
                    Some(previous) if codes.iter().all(|code| previous.contains(code)) => {}
                    Some(previous) if !previous.iter().all(|code| codes.contains(code)) => {
                        mixed = true
                    }
                    _ => failures = Some(codes),
                }
            }
        }
        Ok(())
    };
    for lhs in left.witnesses() {
        match right {
            None => check(lhs, None)?,
            Some(other) if other == left => check(lhs, Some(lhs))?,
            Some(other) => {
                for rhs in other.witnesses() {
                    check(lhs, Some(rhs))?;
                }
            }
        }
    }
    let result = match (left, right) {
        _ if operator.is_none() => GenericNumericResult::Bool,
        (GenericOperand::Parameter(id, _), _) if misses_left.is_none() => {
            GenericNumericResult::Parameter(id)
        }
        (_, Some(GenericOperand::Parameter(id, _))) if misses_right.is_none() => {
            GenericNumericResult::Parameter(id)
        }
        _ => {
            let first = first.expect("arithmetic families have at least one witness");
            if let Some(second) = differing {
                let left = misses_left.expect("non-uniform result cannot follow the left operand");
                let right =
                    misses_right.expect("non-uniform result cannot follow the right operand");
                // With only two widths, both counterexamples can produce the
                // wider type. Retain a different domain to refute a fixed result.
                let alternate = (left[2] == right[2]).then_some(if first[2] != left[2] {
                    first[2]
                } else {
                    second[2]
                });
                return Err(GenericNumericError::VaryingResult {
                    left,
                    right,
                    alternate,
                });
            }
            GenericNumericResult::Concrete(first[2])
        }
    };
    // Only valid mixed-domain +, - and * have incomparable sets. For % the
    // floating checks already include the integer and decimal zero check.
    if mixed {
        debug_assert!(matches!(
            operator,
            Some(NumericOperator::Add | NumericOperator::Subtract | NumericOperator::Multiply)
        ));
        failures = Some(&[
            BuiltinErrorCode::IntOverflow,
            BuiltinErrorCode::FloatNonFinite,
        ]);
    }
    Ok((result, failures))
}

impl GenericOperand {
    fn witnesses(self) -> impl Iterator<Item = NumericScalar> {
        let (concrete, family) = match self {
            Self::Concrete(value) => (Some(value), None),
            Self::Parameter(_, family) => (None, Some(family)),
        };
        concrete
            .into_iter()
            .chain(family.into_iter().flat_map(NumericFamily::witnesses))
    }
}
