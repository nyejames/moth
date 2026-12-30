//! Call and return diagnostic text renderers.
//!
//! WHAT: renders arity, argument-shape, mutability-at-call, and return-shape diagnostics.
//! WHY: call/return validation is a distinct frontend boundary with its own payload family.

use super::{
    DiagnosticRenderContext, RenderedPayload, closest_name_suggestion, named_value_or_default,
};
use crate::compiler_frontend::builtins::casts::targets::{
    BuiltinCastFallibility, BuiltinCastTarget,
};
use crate::compiler_frontend::builtins::casts::traits::{
    CoreCastTrait, builtin_cast_trait_metadata,
};
use crate::compiler_frontend::compiler_messages::diagnostic_types::TypeDisplayId;
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data::{
    self, ConversionConflictCode, ConversionConflictView, InvalidBuiltinCallView,
    InvalidCallShapeView, InvalidCastView, InvalidCopyTargetView, InvalidFieldAccessView,
    InvalidMultiBindView, InvalidReceiverCallView, InvalidReturnShapeView,
    UnavailableConversionCode, UnavailableConversionView, cast_conversion_method,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations::InvalidAssignmentTargetView;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::{
    ConversionCandidateSignature, ConversionSignatureSlot,
};
use crate::compiler_frontend::compiler_messages::diagnostics::view::DiagnosticView;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, InvalidAssignmentTargetReason, InvalidBuiltinCallReason, InvalidCallShapeReason,
    InvalidCastReason, InvalidCopyTargetReason, InvalidFieldAccessReason, InvalidMultiBindReason,
    InvalidReceiverCallReason, InvalidReturnShapeReason, ReceiverCallKind,
};
use crate::compiler_frontend::datatypes::display::{TypeDisplayShape, TypeDisplayView};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTableResolver};

/// Build a "call context" prefix that names the function being called when available.
///
/// WHAT: many call-shape diagnostics carry the callee name as an optional payload field.
/// WHY: including the function name makes the message immediately actionable instead of
/// leaving the user to cross-reference the source location.
fn call_prefix(callee_name: Option<StringId>, string_table: &dyn StringTableResolver) -> String {
    callee_name
        .map(|name| format!("Call to '{}'", string_table.resolve(name)))
        .unwrap_or_else(|| "Call".to_owned())
}

/// Resolve the parameter name for display, falling back to a 1-based position label.
fn parameter_label(
    parameter_name: Option<StringId>,
    parameter_index: usize,
    string_table: &dyn StringTableResolver,
) -> String {
    parameter_name
        .map(|name| format!("parameter '{}'", string_table.resolve(name)))
        .unwrap_or_else(|| format!("parameter {}", parameter_index + 1))
}

pub(crate) fn invalid_call_shape_message(
    reason: InvalidCallShapeReason,
    callee_name: Option<StringId>,
    string_table: &dyn StringTableResolver,
) -> String {
    let prefix = call_prefix(callee_name, string_table);

    match reason {
        InvalidCallShapeReason::MissingArgument {
            parameter_name,
            parameter_index,
        } => {
            let label = parameter_label(parameter_name, parameter_index, string_table);
            format!("{prefix} is missing an argument for {label}.")
        }
        InvalidCallShapeReason::ExtraPositionalArgument {
            expected_count,
            provided_count,
        } => {
            let argument_word = if provided_count == 1 {
                "argument"
            } else {
                "arguments"
            };
            format!(
                "{prefix} has {provided_count} positional {argument_word}, but accepts {expected_count}."
            )
        }
        InvalidCallShapeReason::DuplicateArgument {
            parameter_name,
            parameter_index,
        } => {
            let label = parameter_label(parameter_name, parameter_index, string_table);
            format!("{prefix} provides an argument for {label} more than once. Each parameter may only be supplied once.")
        }
        InvalidCallShapeReason::NamedArgumentNotFound {
            name,
            known_parameters,
       } => {
            let arg_name = string_table.resolve(name);
            let suggestion = closest_name_suggestion(arg_name, &known_parameters, string_table);
            let known = known_parameters
               .iter()
                .map(|p| string_table.resolve(*p))
                .collect::<Vec<_>>()
                .join(", ");
            match suggestion {
                Some(suggested) => {
                    format!(
                        "{prefix} has named argument '{arg_name}' which does not match any parameter. Did you mean '{suggested}'? Known parameters: [{known}]."
                    )
                }
                None => {
                    format!(
                        "{prefix} has named argument '{arg_name}' which does not match any parameter. Known parameters: [{known}]."
                    )
                }
            }
        }
        InvalidCallShapeReason::PositionalAfterNamed => {
            "Positional arguments must come before named arguments. Reorder the call so all positional arguments come first.".to_string()
        }
        InvalidCallShapeReason::NamedArgumentsNotSupported => {
            "Named arguments are not supported for this call. Use positional arguments only.".to_string()
        }
        InvalidCallShapeReason::MutableAccessRequired {
            parameter_name,
            parameter_index,
        } => {
            let label = parameter_label(parameter_name, parameter_index, string_table);
            format!("{prefix} requires explicit mutable access for {label}. Prefix the existing mutable place with `~`.")
        }
        InvalidCallShapeReason::MutableAccessNotAllowed {
            parameter_name,
            parameter_index,
        } => {
            let label = parameter_label(parameter_name, parameter_index, string_table);
            format!("{prefix} does not accept mutable access for {label}. Remove the authored `~` from this argument.")
        }
        InvalidCallShapeReason::MutableAccessOnNonPlace {
            parameter_name,
            parameter_index,
        } => {
            let label = parameter_label(parameter_name, parameter_index, string_table);
            format!("{prefix} cannot use `~` on a fresh or computed value for {label}. Remove `~` and pass the value directly.")
        }
        InvalidCallShapeReason::MutableAccessOnImmutablePlace {
            parameter_name,
            parameter_index,
            binding_name,
        }
        | InvalidCallShapeReason::ImmutablePlaceMutableAccessRequired {
            parameter_name,
            parameter_index,
            binding_name,
        } => {
            immutable_place_mutable_access_message(
                &prefix,
                parameter_label(parameter_name, parameter_index, string_table),
                binding_name,
                string_table,
            )
        }
        InvalidCallShapeReason::NeverCallUsedAsValue => {
            format!("{prefix} never returns and cannot be used as a value. Call it as a standalone terminating statement instead.")
        }
        InvalidCallShapeReason::NeverCallHandled => {
            format!("{prefix} never returns, so it has no success, error, optional or receiver value to handle. Call it as a standalone terminating statement instead.")
        }
    }
}

/// WHAT: renders call shape from its code, typed facts and code-specific string list.
/// WHY: the code rebuilds the reason `invalid_call_shape_message` consumes.
pub(crate) fn render_invalid_call_shape(
    diagnostic: &DiagnosticView<'_>,
    view: &InvalidCallShapeView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let reason = calls_data::invalid_call_shape_reason(
        view.reason,
        view.parameter_name,
        view.count,
        diagnostic.string_ids(),
    );
    let guidance = match &reason {
        InvalidCallShapeReason::ExtraPositionalArgument { .. } => {
            vec!["Remove the extra argument starting here.".to_owned()]
        }
        _ => Vec::new(),
    };
    RenderedPayload {
        message: invalid_call_shape_message(reason, view.callee_name, context.string_table),
        guidance,
    }
}

/// Render the shared immutable-place mutable-access message.
///
/// WHAT: used both for an immutable place passed without `~` and for an authored `~` on an
///       immutable place, since the binding declaration is the real mistake in both cases.
/// WHY: the two reasons differ only in which authored source the primary label points at; the
/// prose guidance is identical.
fn immutable_place_mutable_access_message(
    prefix: &str,
    parameter_label: String,
    binding_name: Option<StringId>,
    string_table: &dyn StringTableResolver,
) -> String {
    match binding_name {
        Some(binding) => {
            let binding_text = string_table.resolve(binding);
            format!(
                "{prefix} requires mutable access for {parameter_label}, but `{binding_text}` is immutable. Declare the binding as mutable, then pass the existing argument with `~`."
            )
        }
        None => {
            format!(
                "{prefix} requires mutable access for {parameter_label}, but this argument comes from an immutable binding or field. The binding must be mutable before it is passed with `~`."
            )
        }
    }
}

pub(crate) fn invalid_return_shape_message(
    reason: InvalidReturnShapeReason,
    function_name: Option<StringId>,
    string_table: &dyn StringTableResolver,
) -> String {
    let name_text = function_name
        .map(|name| format!("`{}`", string_table.resolve(name)))
        .unwrap_or_else(|| "This function".to_owned());
    match reason {
        InvalidReturnShapeReason::BareReturnWithExpectedValues { expected_count } => {
            format!("Bare 'return' in a function that expects {expected_count} return value(s).")
        }
        InvalidReturnShapeReason::ReturnValuesWithBareSignature => {
            "This function has no return signature, so 'return' must be bare.".to_string()
        }
        // Value arity is shared by returns and every `then` receiver (declarations,
        // assignments, multi-binds and catch handlers), so the wording names no receiver.
        InvalidReturnShapeReason::TooManyReturnValues { expected_count } => {
            format!("Too many values provided. Expected {expected_count} value(s).")
        }
        InvalidReturnShapeReason::TooFewReturnValues {
            expected_count,
            provided_count,
        } => {
            format!(
                "Too few values provided. Expected {expected_count} value(s), found {provided_count}."
            )
        }
        InvalidReturnShapeReason::MissingReturnBangValue => {
            "return! requires an error value.".to_string()
        }
        InvalidReturnShapeReason::FunctionMayFallThrough => {
            "This function can fall through without returning on every path. Add a return, a terminal else branch, or an `assert(false)` guard to ensure all reachable paths produce a value.".to_string()
        }
        InvalidReturnShapeReason::NeverBodyMayCompleteNormally => format!(
            "{name_text} is declared `-> !`, but its active body can complete normally. Every reachable path must diverge; remove the falling-through path or the loop `break` that exposes the post-loop continuation."
        ),
        InvalidReturnShapeReason::NeverBodyReturnsToCaller => format!(
            "{name_text} is declared `-> !`, but a reachable active path returns to its caller. A `-> !` body cannot use `return`, `return!` or a hidden return in a value block; remove the return or make every path around it diverge."
        ),
        InvalidReturnShapeReason::UnannotatedFunctionAlwaysDiverges => format!(
            "{name_text} cannot complete normally. Declare `-> !` when it is intended never to return, or declare the ordinary return type it is expected to produce when this implementation is temporary."
        ),
        InvalidReturnShapeReason::NeverProofDependsOnCycle => format!(
            "{name_text} cannot use a recursive `-> !` group as its own divergence proof. Make one callable in the cycle diverge independently before relying on another member's contract."
        ),
    }
}

/// WHAT: renders return-shape diagnostics from their code and optional value counts.
/// WHY: the row stores only the counts needed to rebuild the semantic reason.
pub(crate) fn render_invalid_return_shape(
    _diagnostic: &DiagnosticView<'_>,
    view: &InvalidReturnShapeView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let reason = view
        .reason
        .to_reason(view.expected_count, view.provided_count);
    RenderedPayload {
        message: invalid_return_shape_message(reason, view.function_name, context.string_table),
        guidance: Vec::new(),
    }
}

pub(crate) fn invalid_assignment_target_message(
    reason: InvalidAssignmentTargetReason,
    target_name: Option<StringId>,
    field_name: Option<StringId>,
    root_binding_name: Option<StringId>,
    context: DiagnosticRenderContext<'_>,
) -> String {
    let string_table = context.string_table;
    let target_text = named_value_or_default(target_name, string_table, "this target");

    let backtick_name = |name: Option<StringId>, fallback: &str| match name {
        Some(name) => format!("`{}`", string_table.resolve(name)),
        None => fallback.to_owned(),
    };

    match reason {
        InvalidAssignmentTargetReason::TemporaryNotAssignable => {
            "A temporary value cannot be assigned through. Receive it in a mutable binding first, then assign through that binding.".to_string()
        }
        InvalidAssignmentTargetReason::ImmutableBinding => {
            let binding_text = backtick_name(target_name, "this binding");
            format!("{binding_text} is immutable. Declare it mutable to update it.")
        }
        InvalidAssignmentTargetReason::ImmutableFieldRoot => match root_binding_name {
            Some(_) => {
                let field_text = backtick_name(field_name, "this field");
                let root_text = backtick_name(root_binding_name, "the root binding");
                format!("Cannot assign to field {field_text} because root binding {root_text} is immutable. Declare {root_text} as mutable before this assignment.")
            }
            None => {
                "Cannot assign to a field because the root binding is immutable. Declare the root binding as mutable before this assignment.".to_string()
            }
        },
        InvalidAssignmentTargetReason::UnavailableInCatchRecovery => {
            format!(
                "Assignment target {target_text} is unavailable inside catch recovery for the same assignment."
            )
        }
        InvalidAssignmentTargetReason::CollectionGetTargetNotWritable => {
            "Cannot assign through collection `get(...)`. Call `set(index, value)` with explicit `~` access on the collection instead, then recover with `catch` or propagate with `!` inside a compatible `Error!` function.".to_string()
        }
        InvalidAssignmentTargetReason::MapGetTargetNotWritable => {
            "Cannot assign through map `get(...)`. Call `set(key, value)` with explicit `~` access on the map instead, then recover with `catch` or propagate with `!` inside a compatible `Error!` function.".to_string()
        }

        InvalidAssignmentTargetReason::ExpectedAssignmentOperator => {
            format!("Expected assignment operator after binding {target_text}.")
        }
        InvalidAssignmentTargetReason::MissingWritePrefix { operator } => {
            let operator = operator.map_or("=", |operator| operator.source_spelling());
            match target_name {
                Some(name) => {
                    let target = string_table.resolve(name);
                    format!("Updating `{target}` requires `~{target} {operator} ...`.")
                }
                None => format!("Updating an existing place requires a leading `~`: `~place {operator} ...`."),
            }
        }
        InvalidAssignmentTargetReason::MutableMarkerRequiresExistingPlace => {
            "`~` must prefix an existing writable place.".to_string()
        }
    }
}

pub(crate) fn render_invalid_assignment_target(
    _diagnostic: &DiagnosticView<'_>,
    facts: &InvalidAssignmentTargetView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: invalid_assignment_target_message(
            facts.reason,
            facts.target_name,
            facts.field_name,
            facts.root_binding_name,
            context,
        ),
        guidance: Vec::new(),
    }
}

pub(crate) fn invalid_multi_bind_message(
    reason: InvalidMultiBindReason,
    target_name: Option<StringId>,
    string_table: &dyn StringTableResolver,
) -> String {
    let target_text = named_value_or_default(target_name, string_table, "this target");

    match reason {
        InvalidMultiBindReason::ThisTargetReserved => {
            "'this' is reserved for method receiver parameters and cannot be used in multi-bind declarations.".to_string()
        }
        InvalidMultiBindReason::ExpectedTargetName => {
            "Malformed multi-bind target list. Expected a symbol target name.".to_string()
        }
        InvalidMultiBindReason::MissingTargetAfterComma => {
            "A multi-bind comma must be followed by another target. Remove the comma to end the target line, or add the promised target before '='.".to_string()
        }
        InvalidMultiBindReason::MissingAssignmentOperator => {
            "Multi-bind target list is missing a shared '=' assignment operator.".to_string()
        }
        InvalidMultiBindReason::InvalidTokenAfterTarget => {
            "Invalid token after multi-bind target.".to_string()
        }
        InvalidMultiBindReason::MissingRightHandExpression => {
            "Multi-bind statement is missing a right-hand expression after '='.".to_string()
        }
        InvalidMultiBindReason::MultipleRightHandExpressions => {
            "Multi-bind statements accept exactly one right-hand expression.".to_string()
        }
        InvalidMultiBindReason::MutableTargetNeedsExplicitType => {
            format!("Mutable multi-bind target {target_text} requires an explicit type annotation.")
        }
        InvalidMultiBindReason::CompileTimeMarkerOnTarget => {
            format!(
                "Multi-bind target {target_text} cannot use a compile-time '#' marker. Multi-bind targets are runtime bindings, so remove the '#'."
            )
        }
        InvalidMultiBindReason::DuplicateTarget => {
            format!("Duplicate multi-bind target {target_text} in the same target list.")
        }
        InvalidMultiBindReason::UnsupportedRhs => {
            "Multi-bind requires a multi-value producer, such as a multi-return call or a value-producing block.".to_string()
        }
        InvalidMultiBindReason::ExistingTargetMutableMarker => {
            format!("Existing multi-bind target {target_text} cannot use a declaration mutability marker. Remove that marker; updating a mutable binding requires a leading `~`.")
        }
        InvalidMultiBindReason::ExistingTargetImmutable => {
            format!("Existing multi-bind target {target_text} is immutable. Declare it mutable to update it.")
        }
        InvalidMultiBindReason::ExistingTargetNeedsPrefix => {
            match target_name {
                Some(name) => {
                    let name = string_table.resolve(name);
                    format!("Multi-bind target `{name}` updates an existing binding; write `~{name}`.")
                }
                None => "This multi-bind target updates an existing binding; prefix it with `~`.".to_string(),
            }
        }
        InvalidMultiBindReason::UnknownPrefixedTarget => {
            format!("A leading '~' updates an existing multi-bind target; declare {target_text} without it.")
        }
        InvalidMultiBindReason::ArityMismatch { expected, found } => {
            format!("Multi-bind arity mismatch: {expected} target(s) but {found} value slot(s). Target count must match returned slot count exactly.")
        }
        InvalidMultiBindReason::RhsNotMultiValue => {
            "Multi-bind right-hand expression must evaluate to a multi-value return pack.".to_string()
        }
    }
}

pub(crate) fn invalid_builtin_call_message(
    reason: InvalidBuiltinCallReason,
    builtin_name: Option<StringId>,
    string_table: &dyn StringTableResolver,
) -> String {
    let builtin_text = named_value_or_default(builtin_name, string_table, "This builtin");

    match reason {
        InvalidBuiltinCallReason::MissingParentheses
            if builtin_name.is_some_and(|name| string_table.resolve(name) == "length") =>
        {
            "`length` is a method. Use `length()` to get the number of elements.".to_string()
        }
        InvalidBuiltinCallReason::MissingParentheses => {
            format!("{builtin_text} method call is missing '(' before the argument list.")
        }
        InvalidBuiltinCallReason::TakesNoArguments => {
            format!("{builtin_text} method takes no arguments.")
        }
        InvalidBuiltinCallReason::NamedArgumentsNotSupported => {
            "Named arguments are not supported for builtin member calls.".to_string()
        }
        InvalidBuiltinCallReason::UnhandledFallibleCall => {
            format!(
                "Calls to {builtin_text} must be explicitly handled with postfix `!` or `catch`."
            )
        }
        InvalidBuiltinCallReason::DoesNotAcceptMutableAccess => {
            format!("{builtin_text} does not accept explicit mutable access marker '~'.")
        }
        InvalidBuiltinCallReason::CastMissingParentheses => {
            format!("{builtin_text} cast requires parentheses and exactly one argument.")
        }
        InvalidBuiltinCallReason::CastMissingArgument => {
            format!("{builtin_text} cast requires exactly one argument.")
        }
        InvalidBuiltinCallReason::CastTooManyArguments => {
            format!("{builtin_text} cast takes exactly one argument.")
        }
        InvalidBuiltinCallReason::CastMissingClosingParenthesis => {
            format!("Expected ')' after {builtin_text} cast argument.")
        }
        InvalidBuiltinCallReason::MissingArgument => {
            format!("{builtin_text} requires at least one argument.")
        }
        InvalidBuiltinCallReason::TooManyArguments => {
            format!("{builtin_text} takes too many arguments.")
        }
        InvalidBuiltinCallReason::ExpressionPositionNotAllowed => {
            format!("{builtin_text} is a statement and cannot be used in expression position.")
        }

        InvalidBuiltinCallReason::ScalarTypeCalledAsFunction => {
            let type_name = builtin_name
                .map(|name| format!("`{}`", string_table.resolve(name)))
                .unwrap_or_else(|| "This type".to_owned());
            format!(
                "{type_name} is a type, not a conversion function. Use `cast` at an explicit typed receiving boundary."
            )
        }

        InvalidBuiltinCallReason::ByteReadTypeRequired => {
            let method = builtin_name
                .map(|name| string_table.resolve(name))
                .unwrap_or("get_le");
            format!(
                "{builtin_text} needs an expected result type at the call site. \
                 For example, write `x U16 = data.{method}(0)!`."
            )
        }
        InvalidBuiltinCallReason::ByteWriteTypeRequired => {
            const FIXED_APPEND_NOTE: &str =
                " On fixed collections, handle the append with `!` or `catch`.";
            let (example, note) = match builtin_name.map(|name| string_table.resolve(name)) {
                Some("set_le") => (
                    "~data.set_le(offset, n)!",
                    " Keep your offset and `!` or `catch`.",
                ),
                Some("set_be") => (
                    "~data.set_be(offset, n)!",
                    " Keep your offset and `!` or `catch`.",
                ),
                Some("push_be") => ("~data.push_be(n)", FIXED_APPEND_NOTE),
                _ => ("~data.push_le(n)", FIXED_APPEND_NOTE),
            };
            format!(
                "{builtin_text} needs the value's exact type before numeric defaulting. \
                 Give the original value an explicit type (for example, `n U16 = 42` or \
                 `n F32 = 1.25`), then write `{example}`.{note}"
            )
        }
        InvalidBuiltinCallReason::InvalidByteScalar => {
            format!(
                "The scalar used by {builtin_text} must be a fixed-width integer or a binary float \
                 (`F16`, `F32` or `F64`). For a generic parameter, use `INTEGER`, `FLOAT` or a \
                 narrower eligible limit. Use ordinary `get`, `set` or `push` for raw `Byte` values."
            )
        }
        InvalidBuiltinCallReason::ByteReceiverRequired => {
            format!(
                "{builtin_text} requires a `[Byte]` or `[N Byte]` receiver. \
                 `Byte` and `U8` are distinct element types."
            )
        }
        InvalidBuiltinCallReason::ByteReadNotWritable => {
            let setter = match builtin_name.map(|name| string_table.resolve(name)) {
                Some("get_le") => "set_le",
                Some("get_be") => "set_be",
                _ => {
                    return "Cannot assign through a byte read. Call `set_le` or `set_be` with \
                            the same byte order and explicit `~` access."
                        .to_string();
                }
            };
            format!(
                "Cannot assign through {builtin_text}. Give the replacement value an exact type \
                 and use `~data.{setter}(offset, value)!` in a compatible `Error!` function \
                 or handle the call with `catch`."
            )
        }
    }
}

pub(crate) fn render_invalid_builtin_call(
    _diagnostic: &DiagnosticView<'_>,
    view: &InvalidBuiltinCallView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: invalid_builtin_call_message(view.reason, view.builtin_name, context.string_table),
        guidance: Vec::new(),
    }
}

pub(crate) fn invalid_cast_message(
    reason: InvalidCastReason,
    source_type_name: Option<String>,
    target_type_name: Option<String>,
) -> String {
    let source = source_type_name.unwrap_or_else(|| "the source value".to_owned());
    let target = target_type_name.unwrap_or_else(|| "the target type".to_owned());

    match reason {
        InvalidCastReason::MissingExplicitTarget => {
            "`cast` requires an explicit builtin target type at the receiving boundary.".to_owned()
        }
        InvalidCastReason::TargetNotBuiltin => {
            format!("`cast` targets must be compiler-supported builtin types; found '{target}'.")
        }
        InvalidCastReason::TargetIsGenericParameter => {
            format!("`cast` cannot infer a generic target such as '{target}'.")
        }
        InvalidCastReason::SameSourceAndTarget => {
            format!("This value already has type '{target}'. Remove `cast`.")
        }
        InvalidCastReason::SourceIsOptional => {
            format!("`cast` does not automatically unwrap optional source values; found '{source}'.")
        }
        InvalidCastReason::OperandArityMismatch => {
            "`cast` converts exactly one source value. Cast each return slot separately.".to_owned()
        }
        InvalidCastReason::TargetArityMismatch => {
            "`cast` requires exactly one target value. Cast each target slot separately.".to_owned()
        }
        InvalidCastReason::CastPropagationRemoved => {
            "`cast!` is not a supported form. Use plain `cast`; conversion failure follows ordinary \
             delivery through local `catch`, a private inferred failure route or a compatible `Error!` \
             slot. A custom error slot requires local recovery or explicit mapping. Postfix `!` remains \
             for fallible calls."
                .to_owned()
        }
        InvalidCastReason::NoEvidence => {
            format!("No cast is available from `{source}` to `{target}`.")
        }
        InvalidCastReason::BuiltinOnlyTarget => {
            format!(
                "Cannot cast `{source}` to `{target}`: `{target}` accepts only builtin conversions, not receiver methods."
            )
        }
        InvalidCastReason::BuiltinEvidenceNotConstFoldable => {
            "This builtin cast cannot be fully evaluated at compile time yet.".to_owned()
        }
        InvalidCastReason::UserDefinedEvidenceNotConstFoldable => {
            "User-defined cast evidence must be fully evaluable at compile time.".to_owned()
        }
        InvalidCastReason::GenericBoundEvidenceNotConstFoldable => {
            "Generic-bound cast evidence must be fully evaluable at compile time.".to_owned()
        }
        InvalidCastReason::BuiltinCastFailedInConst => {
            "This builtin cast failed while evaluating a compile-time expression.".to_owned()
        }
    }
}

/// WHAT: renders cast diagnostics from snapshot type displays.
/// WHY: type names must remain valid after raw `TypeId`s are compacted.
pub(crate) fn render_invalid_cast(
    diagnostic: &DiagnosticView<'_>,
    view: &InvalidCastView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let path_table = context.path_table();
    let source_type_name = view.source_type.map(|type_id| {
        diagnostic
            .types()
            .display_for_render(type_id, context.string_table, path_table)
    });
    let target_type_name = view.target_type.map(|type_id| {
        diagnostic
            .types()
            .display_for_render(type_id, context.string_table, path_table)
    });
    RenderedPayload {
        message: invalid_cast_message(view.reason, source_type_name, target_type_name),
        guidance: Vec::new(),
    }
}

pub(crate) fn cast_conversion_target_name(target: BuiltinCastTarget) -> &'static str {
    match target {
        BuiltinCastTarget::Bool => "Bool",
        BuiltinCastTarget::Char => "Char",
        BuiltinCastTarget::String => "String",
        BuiltinCastTarget::Error => "Error",
        BuiltinCastTarget::Fixed(scalar) => scalar.name(),
        BuiltinCastTarget::Number(_) => crate::compiler_bug!(
            CompilerStage::DiagnosticReporting,
            "decimal casts do not have source conversion methods"
        ),
    }
}

pub(crate) fn cast_conversion_signature(method: CoreCastTrait, receiver: &str) -> String {
    let metadata = builtin_cast_trait_metadata(method);
    let name = metadata.requirement_name;
    let target = cast_conversion_target_name(metadata.target);
    let error_slot = match metadata.fallibility {
        BuiltinCastFallibility::Infallible => "",
        BuiltinCastFallibility::Fallible => ", Error!",
    };
    format!("{name} {{this {receiver} -> {target}{error_slot}}}")
}

pub(crate) fn render_conversion_method_label(method: CoreCastTrait, receiver: &str) -> String {
    format!("`{}`", cast_conversion_signature(method, receiver))
}

pub(crate) fn render_conversion_candidate_label(
    candidate: ConversionCandidateSignature<'_>,
    type_text: impl Fn(TypeDisplayId) -> String,
) -> String {
    let name = builtin_cast_trait_metadata(candidate.method).requirement_name;
    let const_marker = if candidate.evaluation.has_runtime_body() {
        ""
    } else {
        "#"
    };
    let receiver_access = if candidate.receiver_mutable { "~" } else { "" };
    let receiver = type_text(candidate.receiver_type);
    let mut label = format!("`{name} {const_marker}{{this {receiver_access}{receiver}");
    let mut return_separator = " -> ";
    for slot in candidate.slots() {
        match slot {
            ConversionSignatureSlot::Parameter { type_id, mutable } => {
                label.push_str(if mutable { ", ~" } else { ", " });
                label.push_str(&type_text(type_id));
            }
            ConversionSignatureSlot::Success(type_id) => {
                label.push_str(return_separator);
                label.push_str(&type_text(type_id));
                return_separator = ", ";
            }
            ConversionSignatureSlot::Error(type_id) => {
                label.push_str(return_separator);
                label.push_str(&type_text(type_id));
                label.push('!');
            }
        }
    }
    if candidate.never_returns {
        label.push_str(" -> !");
    }
    label.push_str("}`");
    label
}

pub(crate) fn render_conversion_conflict(
    diagnostic: &DiagnosticView<'_>,
    view: &ConversionConflictView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let source = conversion_type_text(diagnostic, context, view.source);
    let target = cast_conversion_target_name(view.target);
    let fallible = builtin_cast_trait_metadata(cast_conversion_method(
        view.target,
        BuiltinCastFallibility::Fallible,
    ))
    .requirement_name;
    let mut guidance = vec![format!(
        "`cast` needs one failure contract. Keep `{fallible}` if the conversion can fail, or keep the infallible method if it always succeeds. Remove or rename the other method."
    )];
    if view.reason == ConversionConflictCode::Application {
        guidance.push(format!(
            "Substituting the type arguments in `{source}` makes both signatures match. Change a method on the defining type or use a non-conflicting application."
        ));
    }
    RenderedPayload {
        message: format!("`{source}` has two conversions to `{target}`."),
        guidance,
    }
}

pub(crate) fn render_unavailable_conversion(
    diagnostic: &DiagnosticView<'_>,
    view: &UnavailableConversionView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    use UnavailableConversionCode as Reason;

    let source = conversion_type_text(diagnostic, context, view.source);
    let target = cast_conversion_target_name(view.target);
    let requested = view
        .attempt
        .requested
        .map(|fallibility| cast_conversion_method(view.target, fallibility));
    let candidate = view
        .attempt
        .candidate
        .map(|fallibility| cast_conversion_method(view.target, fallibility));
    let (definition_site, alignment) = if matches!(
        diagnostic.types().shape(view.source),
        TypeDisplayShape::GenericInstance { .. }
    ) {
        (
            "on the generic type in its defining file",
            " Use the type's generic parameters in the receiver. The signature must match after substituting the type arguments.",
        )
    } else {
        ("in the type's defining file", "")
    };

    let Some(candidate) = candidate else {
        let (message, help) = match requested {
            Some(requested) => {
                let method = builtin_cast_trait_metadata(requested).requirement_name;
                let signature = cast_conversion_signature(requested, &source);
                (
                    format!("`{source}` has no `{method}` conversion to `{target}`."),
                    format!(
                        "Declare the shared runtime method {definition_site}.{alignment} Expected shared runtime form: `{signature}`."
                    ),
                )
            }
            None => {
                let infallible =
                    cast_conversion_method(view.target, BuiltinCastFallibility::Infallible);
                let fallible =
                    cast_conversion_method(view.target, BuiltinCastFallibility::Fallible);
                let infallible_signature = cast_conversion_signature(infallible, &source);
                let fallible_signature = cast_conversion_signature(fallible, &source);
                (
                    format!("`{source}` has no conversion to `{target}`."),
                    format!(
                        "Declare one shared runtime method {definition_site}.{alignment} Expected shared runtime forms: `{infallible_signature}` if it always succeeds, or `{fallible_signature}` if it can fail."
                    ),
                )
            }
        };
        return RenderedPayload {
            message,
            guidance: vec![help],
        };
    };

    let expected = requested.unwrap_or(candidate);
    let signature = cast_conversion_signature(expected, &source);
    let candidate_metadata = builtin_cast_trait_metadata(candidate);
    let method = candidate_metadata.requirement_name;
    let qualified = format!("`{source}.{method}`");
    if view.attempt.reason == Reason::Opposite {
        let expected_method = builtin_cast_trait_metadata(expected).requirement_name;
        let existing_limit = candidate_metadata.trait_name;
        return RenderedPayload {
            message: format!(
                "Conversion of `{source}` to `{target}` requires `{expected_method}`, but only `{method}` has a matching signature."
            ),
            guidance: vec![
                format!(
                    "Use a `{existing_limit}` limit if that failure contract suits the caller."
                ),
                format!(
                    "To supply the requested conversion, remove or rename `{method}` and declare or correct `{expected_method}` {definition_site}.{alignment} Expected shared runtime form: `{signature}`."
                ),
            ],
        };
    }

    let found = view
        .found_type
        .map(|type_id| conversion_type_text(diagnostic, context, type_id));

    let (message, repair) = match view.attempt.reason {
        Reason::Access => (
            format!(
                "{qualified} requires mutable access, but conversion to `{target}` requires a shared receiver."
            ),
            "Declare `this` shared (without `~`) and avoid mutating the receiver.",
        ),
        Reason::Constant => (
            format!(
                "{qualified} is a const method, but conversion to `{target}` requires a runtime method."
            ),
            "Declare the conversion as a runtime method without `#`.",
        ),
        Reason::Parameters => (
            format!(
                "{qualified} does not take only its receiver, as required for conversion to `{target}`."
            ),
            "Remove the additional inputs from the conversion method.",
        ),
        Reason::Returns => {
            let message = match found {
                Some(found) => format!(
                    "{qualified} returns `{found}`, but conversion to `{target}` requires exactly one `{target}` success value."
                ),
                None => format!(
                    "{qualified} does not return the single `{target}` success value required by the conversion."
                ),
            };
            (
                message,
                "Change the success results to a single value of the required type.",
            )
        }
        Reason::ErrorType if candidate_metadata.fallibility == BuiltinCastFallibility::Fallible => {
            match found {
                Some(found) => (
                    format!(
                        "{qualified} returns `{found}!`, but conversion to `{target}` requires `Error!`."
                    ),
                    "Replace the custom error slot with `Error!` and explicitly map custom errors to `Error`.",
                ),
                None => (
                    format!(
                        "{qualified} has no error slot, but conversion to `{target}` requires `Error!`."
                    ),
                    "Declare the builtin `Error!` slot.",
                ),
            }
        }
        Reason::ErrorType => {
            let message = match found {
                Some(found) => format!(
                    "{qualified} declares `{found}!`, but its conversion to `{target}` must always succeed."
                ),
                None => format!(
                    "{qualified} has an error slot, but its conversion to `{target}` must always succeed."
                ),
            };
            (message, "Handle failure locally and remove the error slot.")
        }
        Reason::Missing | Reason::Opposite => crate::compiler_bug!(
            CompilerStage::DiagnosticReporting,
            "near-match rendering requires a mismatching candidate"
        ),
    };
    RenderedPayload {
        message,
        guidance: vec![format!(
            "{repair}{alignment} Expected shared runtime form: `{signature}`."
        )],
    }
}

fn conversion_type_text(
    diagnostic: &DiagnosticView<'_>,
    context: DiagnosticRenderContext<'_>,
    type_id: TypeDisplayId,
) -> String {
    diagnostic
        .types()
        .display_for_render(type_id, context.string_table, context.path_table())
}

pub(crate) fn invalid_receiver_call_message(
    reason: InvalidReceiverCallReason,
    receiver_type: Option<StringId>,
    method_name: Option<StringId>,
    receiver_kind: Option<ReceiverCallKind>,
    receiver_binding_name: Option<StringId>,
    string_table: &dyn StringTableResolver,
) -> String {
    // `receiver_type` carries the rendered type label for type-named diagnostics such as
    // `CalledAsFreeFunction`. Receiver-access diagnostics use the simple binding name and
    // receiver kind instead, so the type field is never rendered as an authored value name.
    let receiver_type_text = named_value_or_default(receiver_type, string_table, "this receiver");
    let method_text = named_value_or_default(method_name, string_table, "this method");

    match reason {
        InvalidReceiverCallReason::CalledAsFreeFunction => {
            format!("{method_text} is a receiver method for {receiver_type_text} and cannot be called as a free function.")
        }
        InvalidReceiverCallReason::MustUseParentheses => {
            format!("{method_text} is a receiver method and must be called with parentheses.")
        }
        InvalidReceiverCallReason::MutableReceiverMissingMarker => {
            let method = backtick_name(method_name, string_table, "this method");
            match receiver_kind {
                Some(ReceiverCallKind::CollectionBuiltin)
                | Some(ReceiverCallKind::MapBuiltin) => {
                    let kind_noun = receiver_kind_noun(receiver_kind);
                    format!("{method} requires a mutable {kind_noun} receiver. Call it with explicit `~` access.")
                }
                // Source methods name the receiver method form directly. When the simple
                // receiver binding name is known, show the concrete `~name.method(...)` form
                // so the guidance is source-visible rather than an internal placeholder.
                _ => {
                    let binding = backtick_name(receiver_binding_name, string_table, "");
                    if binding.is_empty() {
                        format!("Mutable receiver method {method} requires explicit mutable access. Prefix the receiver with `~`.")
                    } else {
                        // The concrete example uses raw authored names inside one code span so
                        // the rendered form matches Moth source (`~p.move(...)`) instead of
                        // nesting backticks around each token.
                        let raw_binding =
                            raw_name(receiver_binding_name, string_table, "");
                        let raw_method =
                            raw_name(method_name, string_table, "method");
                        format!("Mutable receiver method {method} requires explicit mutable access. Prefix the receiver with `~`, for example `~{raw_binding}.{raw_method}(...)`.")
                    }
                }
            }
        }
        InvalidReceiverCallReason::ImmutableReceiverMutableMethod => render_immutable_receiver(
            method_name,
            receiver_kind,
            receiver_binding_name,
            string_table,
            /*authored_marker*/ false,
        ),
        InvalidReceiverCallReason::NonPlaceReceiverMutableMethod => {
            let method = backtick_name(method_name, string_table, "this method");
            let kind_noun = receiver_kind_noun(receiver_kind);
            match receiver_kind {
                Some(ReceiverCallKind::SourceMethod) | None => format!("Mutable receiver method {method} requires a mutable place receiver. Bind this value in a mutable binding first, then call it with `~`."),
                _ => format!("{method} requires a mutable {kind_noun} receiver. Bind this value in a mutable binding first, then call it with `~`."),
            }
        }
        InvalidReceiverCallReason::MutableMarkerOnImmutableReceiver => render_immutable_receiver(
            method_name,
            receiver_kind,
            receiver_binding_name,
            string_table,
            /*authored_marker*/ true,
        ),
        InvalidReceiverCallReason::MutableMarkerOnNonPlaceReceiver => {
            let method = backtick_name(method_name, string_table, "this method");
            let kind_noun = receiver_kind_noun(receiver_kind);
            match receiver_kind {
                Some(ReceiverCallKind::SourceMethod) | None => format!("`~` accepts only an existing mutable place. Mutable receiver method {method} cannot be called on a temporary value. Bind this value in a mutable binding first, then call it with `~`."),
                _ => format!("`~` accepts only an existing mutable place. {method} requires a mutable {kind_noun} receiver and cannot be called on a temporary value. Bind this value in a mutable binding first, then call it with `~`."),
            }
        }
        InvalidReceiverCallReason::UnneededMutableAccessMarker => {
            let method = backtick_name(method_name, string_table, "this method");
            format!("{method} does not accept an explicit mutable access marker `~`. Remove the `~` from this call.")
        }
        InvalidReceiverCallReason::MutableMarkerOnNonReceiverCall => {
            "`~` is not an ordinary value operator. Use it for writes to existing places, mutable receivers or existing-place arguments to mutable parameters."
                .to_string()
        }
        InvalidReceiverCallReason::AmbiguousGenericBoundMethod => {
            format!(
                "{method_text} is provided by more than one generic bound for {receiver_type_text}. Add a more specific bound or rename one of the trait requirements."
            )
        }
        InvalidReceiverCallReason::CoreCastBoundIsNotCallable => {
            format!(
                "A core cast bound permits conversion, not a call to `{method_text}`. Use `cast` with a concrete receiving type, such as a typed local declaration."
            )
        }
    }
}

pub(crate) fn render_invalid_receiver_call(
    diagnostic: &DiagnosticView<'_>,
    view: &InvalidReceiverCallView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let binding_name = calls_data::invalid_receiver_call_binding_name(diagnostic.string_ids());
    RenderedPayload {
        message: invalid_receiver_call_message(
            view.reason,
            view.receiver_type,
            view.method_name,
            view.receiver_kind,
            binding_name,
            context.string_table,
        ),
        guidance: Vec::new(),
    }
}

/// Render an immutable-receiver diagnostic for either the missing-marker or authored-marker case.
///
/// WHAT: shares the kind-aware noun and binding-name wording between the two immutable-receiver
///       reasons, varying only the leading clause by whether `~` was authored.
/// WHY: both reasons name the binding to declare mutable; the authored-marker case additionally
///      explains that `~` accepts only an existing mutable place and points at the marker.
fn render_immutable_receiver(
    method_name: Option<StringId>,
    receiver_kind: Option<ReceiverCallKind>,
    receiver_binding_name: Option<StringId>,
    string_table: &dyn StringTableResolver,
    authored_marker: bool,
) -> String {
    let method = backtick_name(method_name, string_table, "this method");
    let kind_noun = receiver_kind_noun(receiver_kind);
    let binding = backtick_name(receiver_binding_name, string_table, "");
    let (requirement_phrase, access_command, access_gerund) = match receiver_kind {
        Some(ReceiverCallKind::SourceMethod) | None => (
            format!("Mutable receiver method {method} requires a mutable receiver"),
            "call it with `~`",
            "calling it with `~`",
        ),
        _ => (
            format!("{method} requires a mutable {kind_noun} receiver"),
            "call it with explicit `~` access",
            "calling it with explicit `~` access",
        ),
    };

    let declare_phrase = if binding.is_empty() {
        match receiver_kind {
            Some(ReceiverCallKind::SourceMethod) | None => {
                "Declare the binding as mutable".to_string()
            }
            _ => format!("Declare the {kind_noun} binding as mutable"),
        }
    } else {
        format!("Declare {binding} as mutable")
    };

    let state_clause = if binding.is_empty() {
        "the receiver is immutable".to_string()
    } else {
        format!("{binding} is immutable")
    };

    if authored_marker {
        format!(
            "`~` accepts only an existing mutable place. {requirement_phrase}, but {state_clause}. {declare_phrase} before {access_gerund}."
        )
    } else {
        format!(
            "{requirement_phrase}, but {state_clause}. {declare_phrase}, then {access_command}."
        )
    }
}

/// Render a payload name in backticks, falling back to `fallback` when the fact is absent.
///
/// WHAT: receiver-access diagnostics render authored source names (method, binding) as code
///       spans rather than the single-quoted labels used by type-named diagnostics.
/// WHY: receiver-access guidance uses code spans so the rendered example matches authored Moth
///      syntax.
fn backtick_name(
    name: Option<StringId>,
    string_table: &dyn StringTableResolver,
    fallback: &str,
) -> String {
    name.map(|n| format!("`{}`", string_table.resolve(n)))
        .unwrap_or_else(|| fallback.to_string())
}

/// Resolve a payload name to its raw source spelling, falling back to `fallback` when absent.
///
/// WHAT: used inside a single rendered code span where the name should not carry its own
///       backtick delimiters.
fn raw_name(
    name: Option<StringId>,
    string_table: &dyn StringTableResolver,
    fallback: &str,
) -> String {
    name.map(|n| string_table.resolve(n).to_string())
        .unwrap_or_else(|| fallback.to_string())
}

/// The rendered noun for a receiver-call kind, used by receiver-access diagnostics.
///
/// WHAT: maps the receiver kind payload fact to the source-facing noun.
/// WHY: collection and map builtins name their receiver kind, while source methods use the
///      "receiver method" phrasing inline, so this helper supplies the kind noun only.
fn receiver_kind_noun(kind: Option<ReceiverCallKind>) -> &'static str {
    match kind {
        Some(ReceiverCallKind::CollectionBuiltin) => "collection",
        Some(ReceiverCallKind::MapBuiltin) => "map",
        Some(ReceiverCallKind::SourceMethod) | None => "receiver",
    }
}

/// Build a "did you mean?" suggestion for a misspelled field name.
///
/// WHAT: uses the same edit-distance heuristic as named-argument suggestions.
/// WHY: typos in field access are one of the most common mistakes; suggesting the
/// correct field name is immediately actionable.
fn field_suggestion(
    field_name: Option<StringId>,
    known_fields: &[StringId],
    string_table: &dyn StringTableResolver,
) -> Option<String> {
    let name = field_name?;
    let name_str = string_table.resolve(name);
    closest_name_suggestion(name_str, known_fields, string_table)
}

/// Build a hint listing available fields when no close suggestion is found.
fn available_fields_hint(
    known_fields: &[StringId],
    string_table: &dyn StringTableResolver,
) -> String {
    if known_fields.is_empty() {
        return String::new();
    }
    let names = known_fields
        .iter()
        .map(|f| string_table.resolve(*f))
        .collect::<Vec<_>>()
        .join(", ");
    format!(" Available: [{names}]")
}

pub(crate) fn invalid_copy_target_message(reason: InvalidCopyTargetReason) -> String {
    match reason {
        InvalidCopyTargetReason::FunctionName => {
            "`copy` requires an existing binding or field projection. A function name is not a copyable value. Call the function and receive the result in a binding first, then copy that binding.".to_string()
        }
        InvalidCopyTargetReason::FunctionCall => {
            "`copy` requires an existing binding or field projection. A call returns a value that must be received in a binding first, then copy that binding.".to_string()
        }
        InvalidCopyTargetReason::NonPlace => {
            "`copy` requires an existing binding or field projection. Bind this value first, then copy that binding.".to_string()
        }
        InvalidCopyTargetReason::MutableMarkerNotAllowed => {
            "`copy` does not take `~`. Copy the existing binding or field projection without the access marker.".to_string()
        }
        InvalidCopyTargetReason::GenericCopyNotGuaranteed => {
            "`copy` requires a copyable type. The type parameter does not guarantee that every permitted value can be copied. Copy an eligible concrete value before passing it to the function.".to_string()
        }
        InvalidCopyTargetReason::NonCopyableType => {
            "This value's type is not copyable. Every common field and every possible variant payload must be copyable, including inactive variants. Copy an eligible field instead.".to_string()
        }
    }
}

pub(crate) fn render_invalid_copy_target(
    _diagnostic: &DiagnosticView<'_>,
    view: &InvalidCopyTargetView,
    _context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: invalid_copy_target_message(view.reason),
        guidance: Vec::new(),
    }
}

pub(crate) fn invalid_field_access_message(
    reason: InvalidFieldAccessReason,
    field_name: Option<StringId>,
    receiver_type_name: Option<String>,
    known_fields: &[StringId],
    string_table: &dyn StringTableResolver,
) -> String {
    let field_text = named_value_or_default(field_name, string_table, "this field");
    let receiver_text = receiver_type_name;

    match reason {
        InvalidFieldAccessReason::ExpectedNameAfterDot => {
            // The optional field-name fallback is intentionally unused here: the access ended
            // at the dot, so there is no authored member name to echo back to the user.
            "Expected a field or method name after '.', but this access ends here.".to_owned()
        }
        InvalidFieldAccessReason::UnselectedMethod => {
            format!("The defining module does not export the receiver method {field_text}. Use an exported operation instead.")
        }
        InvalidFieldAccessReason::PrivateField => {
            "Only the defining module can access this private field. Use an exported operation instead.".to_owned()
        }
        InvalidFieldAccessReason::PrivateConstructor => {
            "Only the defining module can construct this value because it has a private field. Use an exported factory instead.".to_owned()
        }
        InvalidFieldAccessReason::PrivateCaptureNeedsAlias => {
            "A private field capture needs a local name without a leading underscore. Write `as local_name` after the field.".to_owned()
        }
        InvalidFieldAccessReason::AmbiguousGenericBoundField => {
            format!("More than one limit requires the field {field_text}. Keep one limit that specifies its type.")
        }
        InvalidFieldAccessReason::FieldNotMethod => {
            format!(
                "{field_text} is a field, not a receiver method. Dot-call syntax is reserved for declared receiver methods."
            )
        }
        InvalidFieldAccessReason::ChoicePayloadMutation => {
            "Payload fields cannot be written through a dot. Match the variant and use a mutable capture on an eligible mutable place.".to_string()
        }
        InvalidFieldAccessReason::ChoicePayloadProjection => {
            "Payload fields cannot be read through a dot. Match the variant and capture the field instead."
                .to_string()
        }
        InvalidFieldAccessReason::UnknownExternalMember => match receiver_text {
            Some(receiver_text) => {
                format!("Property or method {field_text} not found for external type '{receiver_text}'.")
            }
            None => format!("Property or method {field_text} not found for external type."),
        },
        InvalidFieldAccessReason::UnknownMember => {
            let suggestion = field_suggestion(field_name, known_fields, string_table);
            match receiver_text {
                Some(receiver_text) => match suggestion {
                    Some(suggested) => {
                        format!("Property or method {field_text} not found for '{receiver_text}'. Did you mean '{suggested}'?")
                    }
                    None => {
                        let available = available_fields_hint(known_fields, string_table);
                        format!("Property or method {field_text} not found for '{receiver_text}'.{available}")
                    }
                },
                None => format!("Property or method {field_text} not found."),
            }
        }
    }
}

/// WHAT: renders field access from typed fields and the known-field string list.
/// WHY: a type snapshot preserves the same display spelling after compaction.
pub(crate) fn render_invalid_field_access(
    diagnostic: &DiagnosticView<'_>,
    view: &InvalidFieldAccessView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let receiver_type_name = view.receiver_type.map(|type_id| {
        diagnostic
            .types()
            .display_for_render(type_id, context.string_table, context.path_table())
    });
    RenderedPayload {
        message: invalid_field_access_message(
            view.reason,
            view.field_name,
            receiver_type_name,
            diagnostic.string_ids(),
            context.string_table,
        ),
        guidance: Vec::new(),
    }
}

/// WHAT: renders an invalid multi-bind from its compact facts.
/// WHY: the record stores the reason code and arity counts; the render rebuilds the reason
/// `invalid_multi_bind_message` consumes.
pub(crate) fn render_invalid_multi_bind(
    _diagnostic: &DiagnosticView<'_>,
    facts: &InvalidMultiBindView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: invalid_multi_bind_message(
            facts.reason.to_reason(facts.expected, facts.found),
            facts.target_name,
            context.string_table,
        ),
        guidance: Vec::new(),
    }
}
