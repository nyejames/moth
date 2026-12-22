//! Arm selection for prepared const-function matches.
//!
//! WHAT: tests the AST's resolved match patterns against one evaluated scrutinee and selects the
//!       arm body the frame machine runs next.
//! WHY: a const match must follow the runtime order exactly. The scrutinee is evaluated once,
//!      patterns are tested in authored order and a guard runs only after its own pattern
//!      matches. Pattern facts, captures and exhaustiveness all come from the typed AST, so this
//!      module owns no pattern grammar and no second exhaustiveness check.
//! MUST NOT: push frames, re-check exhaustiveness or evaluate an unselected arm body.

use super::{
    ConstValueId,
    budget::ScratchVec,
    instructions::{ConstInstruction, ConstMatchArm},
    labels,
    state::{ConstInterpreter, FrameBindings},
    storage::{LivePlace, LiveValue, Permission, SelectionWitness},
    values::unsupported_error,
};
use crate::compiler_frontend::ast::const_eval::{ConstantFoldError, fold_pattern_comparison};
use crate::compiler_frontend::ast::const_values::store::{ConstValuePayload, ConstValueStore};
use crate::compiler_frontend::ast::expressions::expression_kind::Operator;
use crate::compiler_frontend::ast::expressions::expression_store::ExprId;
use crate::compiler_frontend::ast::statements::match_patterns::{
    CaptureSelector, MatchPattern, PatternValue, PatternValueKind, RelationalPatternOp,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use std::rc::Rc;

#[cfg(test)]
#[path = "tests/matching.rs"]
mod tests;

pub(super) struct SelectedCapture {
    pub(super) path: crate::compiler_frontend::symbols::path_interner::PathId,
    pub(super) place: LivePlace,
    pub(super) value: LiveValue,
    pub(super) mutable: bool,
}

impl ConstInterpreter<'_> {
    /// Return the body of the first arm whose pattern and guard accept the scrutinee, or the
    /// default body when none does.
    ///
    /// WHAT: `Ok(None)` means a handler transferred control, so no arm body runs.
    /// WHY: a matching pattern binds its captures before its guard runs, as the runtime does.
    ///      A capture left behind by a rejecting guard needs no removal: an arm's guard and body
    ///      can name only its own captures, which its pattern rebinds before either runs, and no
    ///      code outside the match can name a capture path.
    pub(super) fn select_match_arm(
        &mut self,
        scrutinee: ExprId,
        arms: &[ConstMatchArm],
        default: Option<&Rc<[ConstInstruction]>>,
        bindings: &mut FrameBindings,
    ) -> Result<Option<Rc<[ConstInstruction]>>, ConstantFoldError> {
        let Some((scrutinee, outer, inner)) = self.select_subject(scrutinee, bindings)? else {
            return Ok(None);
        };
        for arm in arms {
            let mut captures = ScratchVec::new();
            if !self.pattern_matches(&arm.pattern, scrutinee, bindings, &mut captures)? {
                continue;
            }
            if let Some(guard) = arm.guard {
                let accepted = self.evaluate_bool(guard, bindings)?;
                let accepted = self.finish_match_guard(accepted, outer, inner, &captures)?;
                let Some(accepted) = accepted else {
                    return Ok(None);
                };
                if !accepted {
                    continue;
                }
            }
            self.activate_captures(bindings, &captures)?;
            return Ok(Some(Rc::clone(&arm.body)));
        }
        match default {
            Some(body) => Ok(Some(Rc::clone(body))),
            None => Err(InfrastructureFailure::internal(
                CompilerStage::ConstantEvaluation,
                "a match the AST proved exhaustive selected no arm",
            )
            .into()),
        }
    }

    /// Evaluate the subject once and retain its original identity across all arms.
    pub(super) fn select_subject(
        &mut self,
        expression: ExprId,
        bindings: &mut FrameBindings,
    ) -> Result<Option<(LiveValue, SelectionWitness, SelectionWitness)>, ConstantFoldError> {
        let span = self.builder.view(expression)?.span();
        let place = match self.resolve_live_place(expression, bindings)? {
            Some((root, place)) => {
                let root = bindings.get(&root).ok_or_else(missing_capture)?.place();
                Some(
                    self.state
                        .storage
                        .anchor_selected_place(place, root, self.budget)?,
                )
            }
            None => None,
        };
        let value = if let Some(place) = place {
            Some(self.read_place(place, span)?)
        } else {
            self.evaluate_expression(expression, bindings)?
        };
        let Some(value) = value else {
            return Ok(None);
        };
        self.record_selection_provenance(value.shape);
        let site = self.access_site(span);
        let (value, outer) = self
            .state
            .storage
            .select(value, place, site, self.budget)
            .map_err(|error| self.storage_error(error, span))?;
        let value = self.transparent_live_value(value)?;
        let (value, inner) = self
            .state
            .storage
            .select(value, None, site, self.budget)
            .map_err(|error| self.storage_error(error, span))?;
        Ok(Some((value, outer, inner)))
    }

    fn finish_match_guard(
        &mut self,
        accepted: Option<bool>,
        outer: SelectionWitness,
        inner: SelectionWitness,
        captures: &[SelectedCapture],
    ) -> Result<Option<bool>, ConstantFoldError> {
        let span = self.budget.span;
        for witness in [outer, inner] {
            self.state
                .storage
                .validate_selection(witness, self.budget)
                .map_err(|error| self.storage_error(error, span))?;
        }
        for capture in captures {
            self.validate_live_value(capture.value, span)?;
        }
        Ok(accepted)
    }

    fn activate_captures(
        &mut self,
        bindings: &mut FrameBindings,
        captures: &[SelectedCapture],
    ) -> Result<(), ConstantFoldError> {
        for capture in captures.iter().filter(|capture| capture.mutable) {
            let site = self.access_site(self.budget.span);
            let entry = bindings.prepare(capture.path, self.budget)?;
            let alias = self
                .state
                .storage
                .acquire_alias(capture.place, site, self.budget)?;
            entry.install(alias);
        }
        Ok(())
    }

    /// Test one pattern and install readonly views for the guard.
    pub(super) fn pattern_matches(
        &mut self,
        pattern: &MatchPattern,
        scrutinee: LiveValue,
        bindings: &mut FrameBindings,
        selected: &mut ScratchVec<SelectedCapture>,
    ) -> Result<bool, ConstantFoldError> {
        let payload = stored_payload(self.constants, scrutinee.shape)?;
        match pattern {
            MatchPattern::OptionNone { .. } => Ok(matches!(payload, ConstValuePayload::OptionNone)),
            MatchPattern::OptionPresentCapture {
                binding_path,
                mutable,
                ..
            } => {
                if !matches!(payload, ConstValuePayload::OptionSome(_)) {
                    return Ok(false);
                }
                self.bind_capture(bindings, scrutinee, 0, *binding_path, *mutable, selected)?;
                Ok(true)
            }
            MatchPattern::Custom { tag, captures, .. } => {
                if let Some(tag) = tag {
                    let ConstValuePayload::Choice { tag: value_tag, .. } = payload else {
                        return Ok(false);
                    };
                    if value_tag != tag {
                        return Ok(false);
                    }
                }
                let type_id = self
                    .constants
                    .metadata(scrutinee.shape)
                    .ok_or_else(missing_capture)?
                    .type_id;
                let common_count = self
                    .types
                    .fields_for(type_id)
                    .ok_or_else(missing_capture)?
                    .len();
                for capture in captures {
                    let index = match capture.selector {
                        CaptureSelector::Common(index) => index,
                        CaptureSelector::Payload(index) => common_count + index,
                    };
                    self.bind_capture(
                        bindings,
                        scrutinee,
                        index,
                        capture.binding_path,
                        capture.mutable,
                        selected,
                    )?;
                }
                Ok(true)
            }
            MatchPattern::Literal(value) | MatchPattern::OptionValue { value, .. } => {
                self.present_value_matches(scrutinee, value, &Operator::Equality)
            }
            MatchPattern::Relational { op, value, .. } => {
                self.present_value_matches(scrutinee, value, &relational_operator(*op))
            }
        }
    }

    fn transparent_live_value(
        &mut self,
        mut value: LiveValue,
    ) -> Result<LiveValue, ConstantFoldError> {
        self.validate_live_value(value, self.budget.span)?;
        while matches!(
            stored_payload(self.constants, value.shape)?,
            ConstValuePayload::Coerced(_)
        ) {
            let place = self
                .state
                .storage
                .project(value, 0)?
                .ok_or_else(missing_capture)?;
            value = self.read_place(place, self.budget.span)?;
        }
        Ok(value)
    }

    fn bind_capture(
        &mut self,
        bindings: &mut FrameBindings,
        scrutinee: LiveValue,
        index: usize,
        path: crate::compiler_frontend::symbols::path_interner::PathId,
        mutable: bool,
        selected: &mut ScratchVec<SelectedCapture>,
    ) -> Result<(), ConstantFoldError> {
        let place = self
            .state
            .storage
            .project(scrutinee, index)?
            .ok_or_else(missing_capture)?;
        let value = self.read_place(place, self.budget.span)?;
        let value = self.acquire_shared_value(value, self.budget.span)?;
        self.bind_slot(bindings, path, value, Permission::ReadOnly)?;
        selected.push(
            SelectedCapture {
                path,
                place,
                value,
                mutable,
            },
            self.budget,
        )?;
        Ok(())
    }

    /// Compare the scrutinee, or the present value of an option scrutinee, with a pattern value.
    fn present_value_matches(
        &mut self,
        scrutinee: LiveValue,
        pattern: &PatternValue,
        op: &Operator,
    ) -> Result<bool, ConstantFoldError> {
        let subject = match stored_payload(self.constants, scrutinee.shape)? {
            ConstValuePayload::OptionNone => return Ok(false),
            ConstValuePayload::OptionSome(_) => {
                let place = self
                    .state
                    .storage
                    .project(scrutinee, 0)?
                    .ok_or_else(missing_capture)?;
                let inner = self.read_place(place, self.budget.span)?;
                let inner = self.transparent_live_value(inner)?;
                self.state.storage.current_shape(inner)
            }
            _ => self.state.storage.current_shape(scrutinee),
        };
        let pattern_value = match pattern.kind {
            PatternValueKind::Constant(value) => value,
            // Pattern completion normally folds every authored literal, but the typed AST may
            // still hold an unfolded pattern expression. Folding it without bindings keeps a
            // pattern from ever reading a local.
            PatternValueKind::Runtime(expression) => self
                .fold_to_constant(expression, &mut FrameBindings::default())?
                .ok_or_else(|| {
                    unsupported_error(labels::MATCH_PATTERN, pattern.span, self.string_table)
                })?,
        };
        let pattern_value = transparent_value(self.constants, pattern_value)?;
        let matched = fold_pattern_comparison(
            stored_payload(self.constants, subject)?,
            stored_payload(self.constants, pattern_value)?,
            op,
            pattern.span,
            self.string_table,
        )
        .map_err(ConstantFoldError::Diagnostic)?;
        matched.ok_or_else(|| {
            unsupported_error(labels::MATCH_PATTERN, pattern.span, self.string_table)
        })
    }
}

fn missing_capture() -> InfrastructureFailure {
    InfrastructureFailure::internal(
        CompilerStage::ConstantEvaluation,
        "a const pattern capture names a field the value lacks",
    )
}

fn relational_operator(op: RelationalPatternOp) -> Operator {
    match op {
        RelationalPatternOp::LessThan => Operator::LessThan,
        RelationalPatternOp::LessThanOrEqual => Operator::LessThanOrEqual,
        RelationalPatternOp::GreaterThan => Operator::GreaterThan,
        RelationalPatternOp::GreaterThanOrEqual => Operator::GreaterThanOrEqual,
    }
}

/// Skip transparent `Coerced` wrappers, which change a value's static type but not its content.
fn transparent_value(
    constants: &ConstValueStore,
    mut value: ConstValueId,
) -> Result<ConstValueId, InfrastructureFailure> {
    while let ConstValuePayload::Coerced(inner) = stored_payload(constants, value)? {
        value = *inner;
    }
    Ok(value)
}

fn stored_payload(
    constants: &ConstValueStore,
    value: ConstValueId,
) -> Result<&ConstValuePayload, InfrastructureFailure> {
    constants.payload(value).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::ConstantEvaluation,
            "a match operand is outside its constant owner",
        )
    })
}
