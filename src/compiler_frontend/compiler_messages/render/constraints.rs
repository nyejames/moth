//! Renderers for execution-constraint diagnostics.
//!
//! WHAT: turns the typed misuse and verification facts into the user-facing messages and guidance.
//! WHY: parsing and verification emit typed facts, and only these renderers own British-English
//!      prose. Stable reasons keep test assertions independent of wording changes.

use super::payload::RenderedPayload;
use crate::compiler_frontend::compiler_messages::diagnostics::families::constraints::{
    InvalidConstraintUseView, InvalidSourceConstraintView, MissingBoundMethodGuaranteeView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::DurableLabelMessage;
use crate::compiler_frontend::compiler_messages::diagnostics::view::DiagnosticView;
use crate::compiler_frontend::compiler_messages::render::DiagnosticRenderContext;
use crate::compiler_frontend::compiler_messages::{
    InvalidConstraintUseReason, InvalidSourceConstraintReason,
};
use crate::compiler_frontend::execution_constraints::ExecutionConstraint;

pub(crate) fn render_missing_bound_method_guarantee(
    _diagnostic: &DiagnosticView<'_>,
    view: &MissingBoundMethodGuaranteeView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let constraint = view.constraint.name();
    let trait_name = context.string_table.resolve(view.trait_name);
    let method = context.string_table.resolve(view.method_name);
    RenderedPayload {
        message: format!(
            "The `{trait_name}` limit does not guarantee `must {constraint}` for `{method}`."
        ),
        guidance: vec![format!(
            "Use a limit that guarantees `must {constraint}` for this method, or move the call outside the constrained body or statement."
        )],
    }
}

/// Renders one constraint that is not accepted where it was written.
pub(crate) fn render_invalid_constraint_use(
    _diagnostic: &DiagnosticView<'_>,
    view: &InvalidConstraintUseView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let name = view
        .constraint_name
        .map_or("NAME", |name| context.string_table.resolve(name));
    let [first, second, third] = ExecutionConstraint::ALL.map(ExecutionConstraint::name);
    let known_names = || format!("The constraint names are `{first}`, `{second}` and `{third}`.");
    let accepted_positions = || {
        let statement_position = match ExecutionConstraint::from_name(name) {
            Some(ExecutionConstraint::NotSuspend) => "",
            _ => ", or alone on the line directly above a complete executable statement",
        };
        format!(
            "Write `must {name}` first in a function or closure head, a trait or a trait method{statement_position}."
        )
    };
    let misplaced_name = |expected: &str| {
        (
            format!("`{name}` is an execution constraint, not a {expected}."),
            accepted_positions(),
        )
    };
    let (message, guidance) = match view.reason {
        InvalidConstraintUseReason::NameExpected => (
            "Expected a constraint name after `must`.".to_owned(),
            known_names(),
        ),
        InvalidConstraintUseReason::UnknownConstraint => (
            format!("`{name}` is not a constraint."),
            known_names(),
        ),
        InvalidConstraintUseReason::Duplicate => (
            format!("`must {name}` is already required here."),
            "Remove the repeated constraint.".to_owned(),
        ),
        InvalidConstraintUseReason::AfterParameters => (
            format!("`must {name}` appears after a parameter or in the results."),
            "Write constraints first in the head, before the parameters and `->`.".to_owned(),
        ),
        InvalidConstraintUseReason::NotOnOwnLine => (
            format!("`must {name}` must be alone on its line."),
            "Write each constraint on its own line directly above the statement, with no comma."
                .to_owned(),
        ),
        InvalidConstraintUseReason::Dangling => (
            format!("`must {name}` has nothing to apply to."),
            accepted_positions(),
        ),
        InvalidConstraintUseReason::WrongTarget => (
            format!("`must {name}` cannot apply to this item."),
            accepted_positions(),
        ),
        InvalidConstraintUseReason::BelongsInHead => (
            format!("`must {name}` cannot be written above a function."),
            format!("Write it first in the function head, for example `name {{must {name}, ...`."),
        ),
        InvalidConstraintUseReason::CompileTimeTarget => (
            format!("`must {name}` cannot apply to compile-time code."),
            "Constraints apply to runtime functions and statements. Remove it from the `#` function."
                .to_owned(),
        ),
        InvalidConstraintUseReason::SuspensionOnStatement => (
            format!("`must {name}` cannot apply to a statement."),
            "It applies to a whole function or closure and is written first in its head."
                .to_owned(),
        ),
        InvalidConstraintUseReason::NameUsedAsType => misplaced_name("type"),
        InvalidConstraintUseReason::NameUsedAsValue => misplaced_name("value"),
        InvalidConstraintUseReason::NameUsedAsTrait => misplaced_name("trait"),
        InvalidConstraintUseReason::AfterRequirement => (
            format!("`must {name}` appears after a trait requirement."),
            "Write the trait's constraints first, or write this one first in the head of the method it applies to."
                .to_owned(),
        ),
        InvalidConstraintUseReason::TraitWithoutRequirement => (
            format!("`must {name}` has no method to apply to, because this trait requires none."),
            "Add a method requirement, or remove the constraint.".to_owned(),
        ),
        InvalidConstraintUseReason::TraitField => (
            format!("`must {name}` cannot apply to a trait field."),
            "Move the constraint into a method head, or remove it.".to_owned(),
        ),
    };
    RenderedPayload {
        message,
        guidance: vec![guidance],
    }
}

/// Renders a boundary that failed to prove one of its constraints.
pub(crate) fn render_invalid_source_constraint(
    diagnostic: &DiagnosticView<'_>,
    view: &InvalidSourceConstraintView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let callee = view.callee.map(|name| context.string_table.resolve(name));
    let from_trait = matches!(
        diagnostic.primary_label_message(),
        Some(DurableLabelMessage::ConformanceConstraint)
    );
    let mut guidance = Vec::with_capacity(3);

    if from_trait {
        let method = view.conforming_method.map_or_else(
            || "The conforming method".to_owned(),
            |name| format!("`{}`", context.string_table.resolve(name)),
        );
        guidance.push(format!(
            "The trait requires this guarantee. {method} must prove it, even when nothing calls it."
        ));
    }
    let from_callback = matches!(
        diagnostic.primary_label_message(),
        Some(DurableLabelMessage::ClosureConstraint)
    );
    let message = source_constraint_message(view.reason, callee, from_callback);
    // Neither a method nor a closure can drop a guarantee it was given, so the way out differs.
    let removal = match (from_trait, view.conforming_method) {
        _ if from_callback => ConstraintRemoval::Callback,
        (true, _) => ConstraintRemoval::Conformance,
        (false, Some(_)) => ConstraintRemoval::BoundaryAndConformance,
        (false, None) => ConstraintRemoval::Boundary,
    };
    guidance.push(source_constraint_guidance(view.reason, callee, removal));

    let hop_count = diagnostic
        .durable_labels()
        .filter(|label| matches!(label.message, DurableLabelMessage::ConstraintCallHop))
        .count();
    if hop_count > 0 {
        guidance.push(format!(
            "The witness follows {hop_count} call {} from this boundary; each marked call site is one hop.",
            if hop_count == 1 { "hop" } else { "hops" }
        ));
    }

    RenderedPayload { message, guidance }
}

fn source_constraint_message(
    reason: InvalidSourceConstraintReason,
    callee: Option<&str>,
    in_closure: bool,
) -> String {
    match reason {
        InvalidSourceConstraintReason::FastOperation => {
            "`must NOT_USE_FAST_MATH` forbids fast numeric semantics, but this boundary selects a fast arithmetic operation."
                .to_owned()
        }
        InvalidSourceConstraintReason::FastRangeGuard => {
            "`must NOT_USE_FAST_MATH` forbids fast numeric semantics, but this boundary's range guard uses fast semantics."
                .to_owned()
        }
        InvalidSourceConstraintReason::FastWriteBack => {
            "`must NOT_USE_FAST_MATH` forbids fast numeric semantics, but this boundary writes back a fast compound assignment."
                .to_owned()
        }
        InvalidSourceConstraintReason::UnknownFastEvidence => format!(
            "`must NOT_USE_FAST_MATH` cannot be proved because `{}` is an unknown external with no trusted numeric contract.",
            callee.unwrap_or("the called function")
        ),
        InvalidSourceConstraintReason::UnavailableCalleeFastEvidence => format!(
            "`must NOT_USE_FAST_MATH` cannot be proved because `{}` reports fast semantics and its body is not available for a local witness.",
            callee.unwrap_or("the called function")
        ),
        InvalidSourceConstraintReason::FastEvidenceBeyondWitnessBound => format!(
            "`must NOT_USE_FAST_MATH` cannot be proved: fast evidence lies beyond the three-call-hop witness bound through `{}`.",
            callee.unwrap_or("a called function")
        ),
        InvalidSourceConstraintReason::FastEvidenceRecursiveCycle => format!(
            "`must NOT_USE_FAST_MATH` cannot be proved: the witness search returned to an already visited function through `{}` without reaching fast evidence.",
            callee.unwrap_or("a called function")
        ),
        InvalidSourceConstraintReason::TrapOverflow => {
            "`must NOT_FAIL` forbids reachable traps, but this boundary's arithmetic may overflow."
                .to_owned()
        }
        InvalidSourceConstraintReason::TrapDivision => {
            "`must NOT_FAIL` forbids reachable traps, but this boundary's integer division may divide by zero or overflow."
                .to_owned()
        }
        InvalidSourceConstraintReason::TrapDivideByZero => {
            "`must NOT_FAIL` forbids reachable traps, but this boundary's integer division or remainder may divide by zero."
                .to_owned()
        }
        InvalidSourceConstraintReason::TrapExponent => {
            "`must NOT_FAIL` forbids reachable traps, but this boundary's integer power may overflow or reject a negative exponent."
                .to_owned()
        }
        InvalidSourceConstraintReason::TrapFloatNonFinite => {
            "`must NOT_FAIL` forbids reachable traps, but this boundary's floating-point arithmetic may produce a non-finite result."
                .to_owned()
        }
        InvalidSourceConstraintReason::TrapFloatDivision => {
            "`must NOT_FAIL` forbids reachable traps, but this boundary's floating-point division may divide by zero or produce a non-finite result."
                .to_owned()
        }
        InvalidSourceConstraintReason::TrapRangeGuard => {
            "`must NOT_FAIL` forbids reachable traps, but this boundary's range-loop guard may trap on an invalid step."
                .to_owned()
        }
        InvalidSourceConstraintReason::TrapWriteBack => {
            "`must NOT_FAIL` forbids reachable traps, but this boundary's fast compound write-back may not fit its target."
                .to_owned()
        }
        InvalidSourceConstraintReason::TrapAssertion => {
            "`must NOT_FAIL` forbids reachable traps, but this boundary's assertion may fail."
                .to_owned()
        }
        InvalidSourceConstraintReason::TrapFloatValidation => {
            "`must NOT_FAIL` forbids reachable traps, but validation of an external floating-point result may trap."
                .to_owned()
        }
        InvalidSourceConstraintReason::TrapConversion => {
            "`must NOT_FAIL` forbids reachable traps, but this boundary's checked conversion may trap."
                .to_owned()
        }
        InvalidSourceConstraintReason::UnknownTrapEvidence => format!(
            "`must NOT_FAIL` cannot be proved because `{}` is an unknown external with no trusted numeric contract.",
            callee.unwrap_or("the called function")
        ),
        InvalidSourceConstraintReason::UnavailableCalleeTrapEvidence => format!(
            "`must NOT_FAIL` cannot be proved because `{}` reports a possible trap and its body is not available for a local witness.",
            callee.unwrap_or("the called function")
        ),
        InvalidSourceConstraintReason::TrapEvidenceBeyondWitnessBound => format!(
            "`must NOT_FAIL` cannot be proved: trap evidence lies beyond the three-call-hop witness bound through `{}`.",
            callee.unwrap_or("a called function")
        ),
        InvalidSourceConstraintReason::TrapEvidenceRecursiveCycle => format!(
            "`must NOT_FAIL` cannot be proved: the witness search returned to an already visited function through `{}` without reaching trap evidence.",
            callee.unwrap_or("a called function")
        ),
        InvalidSourceConstraintReason::EscapingError => {
            "`must NOT_FAIL` forbids escaping recoverable errors, but this boundary can return an `Error`."
                .to_owned()
        }
        InvalidSourceConstraintReason::CallbackMayFail => format!(
            "`must NOT_FAIL` cannot be proved because the callback `{}` may fail.",
            callee.unwrap_or("called here")
        ),
        InvalidSourceConstraintReason::CallbackMayUseFastMath => format!(
            "`must NOT_USE_FAST_MATH` cannot be proved because the callback `{}` may use fast math.",
            callee.unwrap_or("called here")
        ),
        InvalidSourceConstraintReason::UnknownSuspension
        | InvalidSourceConstraintReason::SuspendingCallee
        | InvalidSourceConstraintReason::SuspensionBeyondWitnessBound
        | InvalidSourceConstraintReason::SuspensionRecursiveCycle => {
            suspension_message(reason, callee.unwrap_or("a called function"), in_closure)
        }
    }
}

/// Nobody has to write `must NOT_SUSPEND` for a closure to owe it, so its rule is stated instead.
fn suspension_message(
    reason: InvalidSourceConstraintReason,
    callee: &str,
    in_closure: bool,
) -> String {
    let rule = if in_closure {
        "Every closure must finish without waiting"
    } else {
        "`must NOT_SUSPEND` forbids waiting"
    };
    let evidence = match reason {
        InvalidSourceConstraintReason::UnknownSuspension => {
            format!("nothing shows that `{callee}` returns without waiting")
        }
        InvalidSourceConstraintReason::SuspensionBeyondWitnessBound => {
            format!("a call that may wait lies more than three calls away, through `{callee}`")
        }
        InvalidSourceConstraintReason::SuspensionRecursiveCycle => format!(
            "the search returned to `{callee}` through recursion before it found the call that may wait"
        ),
        _ => format!("this boundary calls `{callee}`, which may wait"),
    };
    format!("{rule}, but {evidence}.")
}

/// Everything that has to go before a boundary stops owing one guarantee.
#[derive(Clone, Copy)]
enum ConstraintRemoval {
    Boundary,
    Conformance,
    BoundaryAndConformance,
    Callback,
}

fn source_constraint_guidance(
    reason: InvalidSourceConstraintReason,
    callee: Option<&str>,
    removal: ConstraintRemoval,
) -> String {
    let remove = |constraint: ExecutionConstraint| {
        let name = constraint.name();
        match removal {
            ConstraintRemoval::Callback => {
                format!("remove `must {name}` from the callback parameter")
            }
            ConstraintRemoval::Boundary => format!("remove `must {name}` from this boundary"),
            ConstraintRemoval::Conformance => {
                "use a limit that does not require this guarantee".to_owned()
            }
            ConstraintRemoval::BoundaryAndConformance => {
                format!("remove `must {name}` here and use a limit that does not require it")
            }
        }
    };
    let remove_not_fast = || remove(ExecutionConstraint::NotUseFastMath);
    let remove_not_fail = || remove(ExecutionConstraint::NotFail);
    let remove_not_suspend = || match removal {
        // Every closure owes this one, so there is nothing to remove.
        ConstraintRemoval::Callback => String::new(),
        _ => format!(", or {}", remove(ExecutionConstraint::NotSuspend)),
    };
    match reason {
        InvalidSourceConstraintReason::FastOperation
        | InvalidSourceConstraintReason::FastRangeGuard
        | InvalidSourceConstraintReason::FastWriteBack => format!(
            "Move the fast operation outside this boundary, or {}.",
            remove_not_fast()
        ),
        InvalidSourceConstraintReason::UnknownFastEvidence => format!(
            "Register a trusted closed numeric contract for `{}`, or keep this boundary from calling it.",
            callee.unwrap_or("the callable")
        ),
        InvalidSourceConstraintReason::UnavailableCalleeFastEvidence => format!(
            "Replace `{}` with a callable whose contract proves ordinary semantics, or {}.",
            callee.unwrap_or("the callable"),
            remove_not_fast()
        ),
        InvalidSourceConstraintReason::FastEvidenceBeyondWitnessBound => format!(
            "Inspect `{}` directly; only the first three call hops are rendered.",
            callee.unwrap_or("the named callee")
        ),
        InvalidSourceConstraintReason::FastEvidenceRecursiveCycle => format!(
            "Inspect `{}` directly. The recursive cycle hides the fast evidence that rejects this boundary.",
            callee.unwrap_or("the named callee")
        ),
        InvalidSourceConstraintReason::TrapOverflow
        | InvalidSourceConstraintReason::TrapDivision
        | InvalidSourceConstraintReason::TrapDivideByZero
        | InvalidSourceConstraintReason::TrapExponent
        | InvalidSourceConstraintReason::TrapFloatNonFinite
        | InvalidSourceConstraintReason::TrapFloatDivision => format!(
            "Prove the operation total with exact operand facts, or {}.",
            remove_not_fail()
        ),
        InvalidSourceConstraintReason::TrapRangeGuard => format!(
            "Use a literal step proved non-zero and progressing, or {}.",
            remove_not_fail()
        ),
        InvalidSourceConstraintReason::TrapWriteBack => format!(
            "Use a write-back whose converted value always fits, or {}.",
            remove_not_fail()
        ),
        InvalidSourceConstraintReason::TrapAssertion => format!(
            "Remove the assertion, prove it cannot fail, or {}.",
            remove_not_fail()
        ),
        InvalidSourceConstraintReason::TrapFloatValidation => format!(
            "Handle the external float validation explicitly, or {}.",
            remove_not_fail()
        ),
        InvalidSourceConstraintReason::TrapConversion => format!(
            "Make the checked operation total, or {}.",
            remove_not_fail()
        ),
        InvalidSourceConstraintReason::UnknownTrapEvidence => format!(
            "Register a trusted closed numeric contract for `{}`, or keep this boundary from calling it.",
            callee.unwrap_or("the callable")
        ),
        InvalidSourceConstraintReason::UnavailableCalleeTrapEvidence => format!(
            "Replace `{}` with a callable whose contract proves trap freedom, or {}.",
            callee.unwrap_or("the callable"),
            remove_not_fail()
        ),
        InvalidSourceConstraintReason::TrapEvidenceBeyondWitnessBound => format!(
            "Inspect `{}` directly; only the first three call hops are rendered.",
            callee.unwrap_or("the named callee")
        ),
        InvalidSourceConstraintReason::TrapEvidenceRecursiveCycle => format!(
            "Inspect `{}` directly. The recursive cycle hides the trap evidence that rejects this boundary.",
            callee.unwrap_or("the named callee")
        ),
        InvalidSourceConstraintReason::CallbackMayFail => format!(
            "Declare `must NOT_FAIL` first in the signature of `{}`, or {}.",
            callee.unwrap_or("the callback"),
            remove_not_fail()
        ),
        InvalidSourceConstraintReason::CallbackMayUseFastMath => format!(
            "Declare `must NOT_USE_FAST_MATH` first in the signature of `{}`, or {}.",
            callee.unwrap_or("the callback"),
            remove_not_fast()
        ),
        InvalidSourceConstraintReason::EscapingError => format!(
            "Catch and handle the error inside the boundary, or {}.",
            remove_not_fail()
        ),
        InvalidSourceConstraintReason::UnknownSuspension
        | InvalidSourceConstraintReason::SuspendingCallee => format!(
            "Call `{}` outside this {}{}.",
            callee.unwrap_or("the function"),
            match removal {
                ConstraintRemoval::Callback => "closure",
                _ => "function",
            },
            remove_not_suspend()
        ),
        InvalidSourceConstraintReason::SuspensionBeyondWitnessBound
        | InvalidSourceConstraintReason::SuspensionRecursiveCycle => format!(
            "Check what `{}` calls{}.",
            callee.unwrap_or("the named function"),
            remove_not_suspend()
        ),
    }
}
