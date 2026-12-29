//! Validate constant generic arithmetic at its authored postfix completion point.
//!
//! Keep only live arithmetic operands. No representative constant, expression
//! or decimal type identity is published, even for an unused generic declaration.

use super::result_type::arithmetic_facts;
use super::typing_error::ExpressionTypingError;
use crate::compiler_frontend::ast::const_eval::{
    check_template_decimal_guard, fold_template_arithmetic,
};
use crate::compiler_frontend::ast::const_values::store::{
    ConstValuePayload as Payload, ConstValueStore,
};
use crate::compiler_frontend::ast::expressions::expression_rpn::{
    ExpressionRpnItem as Item, ResolvedNumericOperation, ResolvedOperationKind as Kind,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOp,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::number::NumberValue;
use crate::compiler_frontend::datatypes::numeric_operators::NumericOperator;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::numeric_text::parse::materialize_normalized_number;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use moth_lexical::numeric::decimal::NormalizedDecimalFacts;
use moth_lexical::numeric::grammar::NumericLiteralSign;
use moth_lexical::numeric::parse::materialize_normalized_fixed_scalar;

/// Each range covers one maximal constant subtree with a contextual literal.
/// Values are consumed as the ordinary evaluator completes each postfix step,
/// so a later constant cannot mask an earlier diagnostic.
pub(super) struct ArithmeticCheck<'a> {
    items: &'a [Item],
    types: &'a TypeEnvironment,
    fast: bool,
    ranges: std::vec::IntoIter<(usize, usize)>,
    witnesses: Vec<Witness>,
    decimal_values: Vec<Demand>,
}

struct Witness {
    parameter: TypeId,
    scalar: NumericScalar,
    stack: Vec<Step>,
    pending: Vec<Pending>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Demand {
    Discard,
    Zero,
    Full,
}

enum Step {
    Value(Payload),
    Zero(bool),
    Deferred(usize),
    Elided,
    RuntimeTrap,
}

impl Step {
    fn payload(&self) -> Option<&Payload> {
        if let Self::Value(value) = self {
            Some(value)
        } else {
            None
        }
    }
}

/// Only a computed decimal divisor can force a coefficient. Keep the postfix
/// steps until its guard, so a zero power can drop even a computed base.
enum Pending {
    Literal(ExprId),
    // The postfix item retains the span and failure metadata. Only the numeric facts vary.
    Operation(
        usize,
        ResolvedNumericOperation,
        Option<Payload>,
        Option<Payload>,
    ),
}

impl Witness {
    fn force_divisor(
        &mut self,
        start: usize,
        items: &[Item],
        expressions: &AstExpressionBuilder,
        strings: &mut StringTable,
    ) -> Result<Step, ExpressionTypingError> {
        let NumericScalar::Number(scale) = self.scalar else {
            unreachable!("decimal recipe")
        };
        let mut stack = Vec::new();
        for pending in self.pending.drain(start..) {
            let value = match pending {
                Pending::Literal(id) => {
                    let view = expressions.view(id)?;
                    let ExpressionOp::GenericNumericLiteral { normalized, sign } =
                        view.operation_id()
                    else {
                        unreachable!("decimal literal")
                    };
                    Payload::Number(
                        materialize_normalized_number(strings.resolve(normalized), sign, scale)
                            .map_err(|reason| {
                                token_lexical::invalid_number_literal(
                                    normalized,
                                    reason,
                                    view.span(),
                                )
                            })?,
                    )
                }
                Pending::Operation(index, facts, left, right) => {
                    let Item::ResolvedOperator(mut op) = items[index] else {
                        unreachable!("pending decimal operation")
                    };
                    op.kind = Kind::Numeric(facts);
                    let rhs = op
                        .right_type
                        .map(|_| right.or_else(|| stack.pop()).expect("decimal right"));
                    let lhs = left.or_else(|| stack.pop()).expect("decimal left");
                    fold_template_arithmetic(&lhs, rhs.as_ref(), &op, strings, false)?
                        .expect("decimal guards already checked")
                }
            };
            stack.push(value);
        }
        Ok(Step::Value(stack.pop().expect("decimal result")))
    }
}

impl<'a> ArithmeticCheck<'a> {
    pub(super) fn prepare(
        items: &'a [Item],
        expressions: &AstExpressionBuilder,
        types: &'a TypeEnvironment,
        fast: bool,
    ) -> Result<Self, ExpressionTypingError> {
        let mut ranges = Vec::new();
        if items.iter().any(|item| matches!(item, Item::ResolvedOperator(op) if matches!(op.kind, Kind::GenericNumeric { .. }))) {
            let mut starts = Vec::new();
            for (index,item) in items.iter().enumerate() {
                match item {
                    Item::Operand(id) => {
                        let known = matches!(expressions.view(*id)?.operation_id(), ExpressionOp::Constant(_) | ExpressionOp::GenericNumericLiteral {..});
                        starts.push(known.then_some(index));
                    }
                    Item::ResolvedOperator(op) => {
                        let args = starts.len() - op.operator.required_values();
                        let start = starts[args].filter(|_| op.operator.numeric_operator().is_some() && starts[args..].iter().all(Option::is_some));
                        starts.truncate(args);
                        // A generic step can return a concrete domain. Its enclosing
                        // constant arithmetic still depends on the symbolic operands.
                        if let Some(first) = start && (matches!(op.kind, Kind::GenericNumeric { .. })
                            || ranges.last().is_some_and(|&(earlier, _)| earlier >= first)) {
                            while ranges.last().is_some_and(|&(earlier, _)| earlier >= first) { ranges.pop(); }
                            ranges.push((first, index));
                        }
                        starts.push(start);
                    }
                    _ => unreachable!("arithmetic validation follows postfix resolution"),
                }
            }
        }
        Ok(Self {
            items,
            types,
            fast,
            ranges: ranges.into_iter(),
            witnesses: Vec::new(),
            decimal_values: Vec::new(),
        })
    }

    pub(super) fn advance(
        &mut self,
        index: usize,
        exponent_depth: u32,
        expressions: &AstExpressionBuilder,
        values: &ConstValueStore,
        strings: &mut StringTable,
    ) -> Result<bool, ExpressionTypingError> {
        let Some(&(start, end)) = self.ranges.as_slice().first() else {
            return Ok(false);
        };
        if index < start {
            return Ok(false);
        }
        if index == start {
            let range = &self.items[start..=end];
            let parameter = range
                .iter()
                .find_map(|item| match item {
                    Item::Operand(id) => {
                        let view = expressions.view(*id).expect("validated operand");
                        matches!(
                            view.operation_id(),
                            ExpressionOp::GenericNumericLiteral { .. }
                        )
                        .then(|| view.value_type_id().expect("typed numeric literal"))
                    }
                    _ => None,
                })
                .expect("constant symbolic arithmetic has a contextual literal");
            let family = self
                .types
                .numeric_parameter_family(parameter)
                .expect("numeric literal limit");
            self.witnesses.clear();
            self.witnesses
                .extend(family.witnesses().map(|scalar| Witness {
                    parameter,
                    scalar,
                    stack: Vec::new(),
                    pending: Vec::new(),
                }));
            self.decimal_values.clear();
            // A fixed integer combined with a concrete Dec also produces a
            // decimal. Follow divisor edges, not the parameter's family.
            if range.iter().any(|item| {
                matches!(item, Item::ResolvedOperator(op)
                if op.operator.numeric_operator().is_some_and(NumericOperator::has_divisor))
            }) {
                mark_decimal_values(range, &mut self.decimal_values);
            }
        }
        let need_value = self
            .decimal_values
            .get(index - start)
            .copied()
            .unwrap_or(Demand::Discard);
        for witness in &mut self.witnesses {
            let value = match self.items[index] {
                Item::Operand(id) => {
                    let view = expressions.view(id)?;
                    match view.operation_id() {
                        ExpressionOp::GenericNumericLiteral { normalized, sign } => {
                            let text = strings.resolve(normalized);
                            let invalid = |reason| {
                                token_lexical::invalid_number_literal(
                                    normalized,
                                    reason,
                                    view.span(),
                                )
                            };
                            match witness.scalar {
                                NumericScalar::Fixed(fixed) => Step::Value(Payload::FixedScalar(
                                    materialize_normalized_fixed_scalar(
                                        text,
                                        sign == NumericLiteralSign::Negative,
                                        fixed,
                                    )
                                    .map_err(invalid)?,
                                )),
                                NumericScalar::Number(_) if need_value == Demand::Full => {
                                    let start = witness.pending.len();
                                    witness.pending.push(Pending::Literal(id));
                                    Step::Deferred(start)
                                }
                                NumericScalar::Number(_) if need_value == Demand::Zero => {
                                    Step::Zero(
                                        NormalizedDecimalFacts::analyze(text).coefficient_is_zero(),
                                    )
                                }
                                NumericScalar::Number(_) => Step::Elided,
                            }
                        }
                        ExpressionOp::Constant(value) => Step::Value(
                            values
                                .payload(value)
                                .expect("constant arithmetic operand")
                                .clone(),
                        ),
                        _ => unreachable!("known arithmetic operand"),
                    }
                }
                Item::ResolvedOperator(op) => {
                    let right = op
                        .right_type
                        .map(|_| witness.stack.pop().expect("right operand"));
                    let left = witness.stack.pop().expect("left operand");
                    let mut concrete = op;
                    if matches!(op.kind, Kind::GenericNumeric { .. }) {
                        let domain = |id: TypeId| {
                            if id == witness.parameter {
                                witness.scalar
                            } else {
                                NumericScalar::from_type_id(id, self.types)
                                    .expect("concrete arithmetic operand")
                            }
                        };
                        let arithmetic = op.operator.numeric_operator().expect("numeric operator");
                        concrete.kind = Kind::Numeric(arithmetic_facts(
                            arithmetic,
                            domain(op.left_type),
                            op.right_type.map(domain),
                            domain(op.result_type),
                            self.fast,
                        ));
                    }
                    if matches!(left, Step::RuntimeTrap) || matches!(right, Some(Step::RuntimeTrap))
                    {
                        Step::RuntimeTrap
                    } else if let Kind::Numeric(facts) = concrete.kind
                        && matches!(facts.domain, NumericScalar::Number(_))
                        // Deferred coefficients only exist for symbolic Dec literals.
                        // Fold required mixed-domain values through ordinary arithmetic.
                        && (need_value != Demand::Full || matches!(witness.scalar, NumericScalar::Number(_)))
                    {
                        // A raw divisor needs only the lexical zero bit even if an
                        // enclosing operation might later need its actual value.
                        let mut literal_zero = None;
                        let right = match right {
                            Some(Step::Zero(zero)) => {
                                literal_zero = Some(zero);
                                right
                            }
                            Some(Step::Deferred(start)) if facts.operator.has_divisor() => {
                                if let [Pending::Literal(id)] = &witness.pending[start..] {
                                    let ExpressionOp::GenericNumericLiteral { normalized, .. } =
                                        expressions.view(*id)?.operation_id()
                                    else {
                                        unreachable!("decimal recipe")
                                    };
                                    literal_zero = Some(
                                        NormalizedDecimalFacts::analyze(
                                            strings.resolve(normalized),
                                        )
                                        .coefficient_is_zero(),
                                    );
                                    right
                                } else {
                                    Some(witness.force_divisor(
                                        start,
                                        self.items,
                                        expressions,
                                        strings,
                                    )?)
                                }
                            }
                            _ => right,
                        };
                        let rhs = right.as_ref().and_then(Step::payload);
                        check_template_decimal_guard(&concrete, rhs, literal_zero, strings)?;
                        if need_value == Demand::Discard {
                            Step::Elided
                        } else if facts.operator == NumericOperator::Power
                            && matches!(rhs, Some(Payload::FixedScalar(exp)) if exp.as_i64() == Some(0))
                        {
                            if let Step::Deferred(start) = left {
                                witness.pending.truncate(start);
                            }
                            let NumericScalar::Number(scale) = facts.domain else {
                                unreachable!("decimal power")
                            };
                            if need_value == Demand::Zero {
                                Step::Zero(false)
                            } else {
                                Step::Value(Payload::Number(NumberValue::from_integer(1, scale)))
                            }
                        } else if need_value == Demand::Zero {
                            // Negation and positive powers preserve zero. All family
                            // recipes fit scale zero, so no fractional underflow is possible.
                            left
                        } else {
                            let start = match (&left, &right) {
                                (Step::Deferred(start), _) | (_, Some(Step::Deferred(start))) => {
                                    *start
                                }
                                _ => witness.pending.len(),
                            };
                            let operand = |step| match step {
                                Step::Value(value) => Some(value),
                                Step::Deferred(_) => None,
                                _ => unreachable!("required decimal operand"),
                            };
                            witness.pending.push(Pending::Operation(
                                index,
                                facts,
                                operand(left),
                                right.and_then(operand),
                            ));
                            Step::Deferred(start)
                        }
                    } else {
                        let lhs = left.payload().expect("required arithmetic operand");
                        let rhs = right.as_ref().and_then(Step::payload);
                        fold_template_arithmetic(lhs, rhs, &concrete, strings, exponent_depth > 0)?
                            .map_or(Step::RuntimeTrap, Step::Value)
                    }
                }
                _ => unreachable!("typed arithmetic range"),
            };
            witness.stack.push(value);
        }
        if index == end {
            self.ranges.next();
        }
        Ok(true)
    }
}

/// Decimal guards need a divisor's zero bit or an exponent, not the dividend
/// or base coefficient. Propagate that demand to the leaves before expansion.
fn mark_decimal_values(items: &[Item], values: &mut Vec<Demand>) {
    use Demand::{Discard, Full, Zero};
    let mut demands = vec![Discard];
    for item in items.iter().rev() {
        let mut needed = demands.pop().expect("typed subtree");
        if let Item::ResolvedOperator(op) = item {
            let operator = op.operator.numeric_operator().expect("constant arithmetic");
            // A concrete Dec power may round a fractional base to zero. Only a
            // symbolic DEC base is known to fit scale zero across the family.
            if needed == Zero
                && operator != NumericOperator::Negate
                && !(operator == NumericOperator::Power
                    && matches!(op.kind, Kind::GenericNumeric { .. }))
            {
                needed = Full;
            }
            demands.push(needed);
            if op.right_type.is_some() {
                demands.push(match operator {
                    NumericOperator::Power => Full,
                    op if op.has_divisor() && needed == Discard => Zero,
                    _ => needed,
                });
            }
        }
        values.push(needed);
    }
    values.reverse();
}
