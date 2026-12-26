//! Template and compile-time diagnostic text renderers.
//!
//! WHAT: renders diagnostics for template slot structure and compile-time evaluation failures.
//! WHY: template diagnostics are a broad payload family and keeping them out of `render::mod`
//! makes the render boundary easier to scan.

use super::context::DiagnosticRenderContext;
use super::named_value_or_default;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow::CompileTimeEvaluationErrorView;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::{
    InvalidTemplateSlotView, InvalidTemplateStructureCode, InvalidTemplateStructureView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::view::DiagnosticView;
use crate::compiler_frontend::compiler_messages::render::RenderedPayload;
use crate::compiler_frontend::compiler_messages::{
    CompileTimeEvaluationErrorReason, CompilerStage, InvalidTemplateSlotReason,
    InvalidTemplateStructureReason, OrderedConstructionRestriction, SlotLoopOperation,
    StoredTemplateHeadConflict, TemplateHeadConflictOwner, TemplateHeadConflictReason,
    TemplateHeadItemKind,
};
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTableResolver};

pub(crate) fn invalid_template_slot_message(
    reason: InvalidTemplateSlotReason,
    slot_name: Option<StringId>,
    insert_name: Option<StringId>,
    string_table: &dyn StringTableResolver,
) -> String {
    let slot_text = named_value_or_default(slot_name, string_table, "this slot");

    match reason {
        InvalidTemplateSlotReason::InsertOutsideParentSlot => {
            "`[in name: ...]` and `[in name, value]` can only be used while filling an immediate parent template that defines matching `[from ...]` targets.".to_string()
        }
        InvalidTemplateSlotReason::NamedInsertOutsideParentSlot => {
            named_insert_outside_parent_slot_message(slot_name, insert_name, string_table)
        }
        InvalidTemplateSlotReason::ExtraLooseContentWithoutDefaultSlot => {
            "This template defines positional `[from n]` targets but no default `[from]`. There is more loose content than positional slots available.".to_string()
        }
        InvalidTemplateSlotReason::LooseContentWithoutDefaultSlot => {
            "This template defines named `[from name]` targets without a default `[from]`. Loose content is not allowed here. Use `[in name: ...]` or `[in name, value]`.".to_string()
        }
        InvalidTemplateSlotReason::InsertCannotTargetDefaultSlot => {
            "`[in ...]` cannot target the default slot because the parent template does not define `[from]`.".to_string()
        }
        InvalidTemplateSlotReason::InsertTargetsUnknownNamedSlot => {
            format!("`in` targets {slot_text}, which is not a named slot on the immediate parent template.")
        }
        InvalidTemplateSlotReason::InsertTargetsUnknownPositionalSlot => {
            "`[in ...]` targets a positional slot that does not exist on the immediate parent template.".to_string()
        }
        InvalidTemplateSlotReason::SlotDefinitionOutsideTemplateBody => {
            "`[from ...]` markers are only valid as direct nested templates inside template bodies.".to_string()
        }
        InvalidTemplateSlotReason::ArgumentTypeMismatch
        | InvalidTemplateSlotReason::TextCollectionArgumentMismatch => {
            "This contribution does not match the slot's receiving type.".to_owned()
        }
        InvalidTemplateSlotReason::ReceiverOutputMismatch => {
            "This wrapper's output is incompatible with the receiving construction.".to_owned()
        }
        InvalidTemplateSlotReason::ConflictingReceivingTypes => {
            "Occurrences of one slot key must agree on the receiving type.".to_owned()
        }
        InvalidTemplateSlotReason::ConflictingSlotModes => {
            format!("One key cannot both collect content and take a single value. Write the same type on every read of {slot_text}, including slot loops, or on none of them.")
        }
        InvalidTemplateSlotReason::DuplicateValueDefault => {
            format!("Every read of {slot_text} shares one value, so only one of them can declare its default.")
        }
        InvalidTemplateSlotReason::MissingValue => {
            format!("This application supplies no value for {slot_text}, which has no default.")
        }
        InvalidTemplateSlotReason::DuplicateValue => {
            format!("This application already supplied {slot_text}, which takes exactly one value.")
        }
        InvalidTemplateSlotReason::ValueBodyNotOneExpression => {
            format!("A body for {slot_text} needs exactly one bracketed expression, as in `[in key:[value]]`. Text is never parsed as a value.")
        }
        InvalidTemplateSlotReason::ControlledValue => {
            format!("A branch or loop cannot decide whether {slot_text} is supplied. Pass an optional value, move the control inside a collection body or control the whole application.")
        }
        InvalidTemplateSlotReason::ValueNeedsWholeArgument => {
            format!("A map or record can't come from a body. Pass {slot_text} as a whole argument, as in `[in key, value]`.")
        }
        InvalidTemplateSlotReason::OptionalBodyReadsSlot => {
            format!("The body for {slot_text} builds a present optional value, so it can't read a slot which is still open. Remove `?` from the type of {slot_text}, or supply a completed value.")
        }
        InvalidTemplateSlotReason::ImportedInsertNonTextOperand => {
            "This imported insert has a formatter, so it supplies finished text and only fills character-text slots. Remove the formatter, or format inside the receiving wrapper.".to_owned()
        }
    }
}

/// Renders the escaped named-insert refusal.
///
/// WHAT: names the authored insert constant and the slot it targets when both survived parsing.
/// WHY: the authored name is what the reader can search for, while the target slot names the
///      parent template shape that would make the insertion valid.
fn named_insert_outside_parent_slot_message(
    slot_name: Option<StringId>,
    insert_name: Option<StringId>,
    string_table: &dyn StringTableResolver,
) -> String {
    match (insert_name, slot_name) {
        (Some(insert), Some(slot)) => {
            let insert = string_table.resolve(insert);
            let slot = string_table.resolve(slot);
            format!(
                "The `{insert}` contribution needs a parent template that defines the `{slot}` slot, but this template has no parent template."
            )
        }
        (Some(insert), None) => {
            let insert = string_table.resolve(insert);
            format!(
                "The named insert '{insert}' needs a parent template with a matching slot, but this template has no parent template."
            )
        }
        (None, Some(slot)) => {
            let slot = string_table.resolve(slot);
            format!(
                "This named insert needs a parent template that defines the '{slot}' slot, but this template has no parent template."
            )
        }
        (None, None) => "This named insert needs a parent template with a matching slot, but this template has no parent template.".to_string(),
    }
}

/// Renders a template-slot diagnostic from its compact facts.
/// WHY: the reason and optional names are the complete input to `invalid_template_slot_message`.
pub(crate) fn render_invalid_template_slot(
    diagnostic: &DiagnosticView<'_>,
    facts: &InvalidTemplateSlotView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let mut message = invalid_template_slot_message(
        facts.reason,
        facts.slot_name,
        diagnostic.string_ids().first().copied(),
        context.string_table,
    );
    if let (Some(expected), Some(actual)) = (facts.expected_type, facts.actual_type) {
        let display = |type_id| {
            diagnostic.types().display_for_render(
                type_id,
                context.string_table,
                context.path_table(),
            )
        };
        use std::fmt::Write;
        let _ = write!(
            message,
            " Expected `{}`, found `{}`.",
            display(expected),
            display(actual)
        );
    }
    if facts.reason == InvalidTemplateSlotReason::TextCollectionArgumentMismatch {
        message.push_str(" To join text pieces into one path, spread them inside the inner construction, as in `[..base, ..file]`.");
    }
    let guidance = match facts.reason {
        InvalidTemplateSlotReason::NamedInsertOutsideParentSlot => {
            vec![named_insert_outside_parent_slot_guidance(
                facts.slot_name,
                context.string_table,
            )]
        }
        InvalidTemplateSlotReason::LooseContentWithoutDefaultSlot
        | InvalidTemplateSlotReason::ExtraLooseContentWithoutDefaultSlot => facts
            .slot_name
            .map(|slot| {
                let slot = context.string_table.resolve(slot);
                format!("This template declares a slot named `{slot}`. If you meant the type `{slot}`, declare a typed default slot as `[from, {slot}]`.")
            })
            .into_iter()
            .collect(),
        _ => Vec::new(),
    };
    RenderedPayload { message, guidance }
}

fn named_insert_outside_parent_slot_guidance(
    slot_name: Option<StringId>,
    string_table: &dyn StringTableResolver,
) -> String {
    // A string slice is the documented way to emit a literal square bracket in a template.
    const LITERAL_BRACKETS_EXAMPLE: &str = r#"[: ["[literal]"]]"#;
    match slot_name {
        Some(slot) => {
            let slot = string_table.resolve(slot);
            format!(
                "Wrap the content in a template that defines a '{slot}' slot, or write the brackets as a string slice when you meant literal text, for example {LITERAL_BRACKETS_EXAMPLE}."
            )
        }
        None => format!(
            "Wrap the content in a template that defines the matching slot, or write the brackets as a string slice when you meant literal text, for example {LITERAL_BRACKETS_EXAMPLE}."
        ),
    }
}

pub(crate) fn compile_time_evaluation_error_message(
    reason: CompileTimeEvaluationErrorReason,
    operation: Option<StringId>,
    numeric_type: Option<NumericScalar>,
    limit: Option<usize>,
    string_table: &dyn StringTableResolver,
) -> String {
    let operation_text = named_value_or_default(operation, string_table, "this expression");
    // The numeric domain is carried as a typed fact, so a failure can name the exact type that
    // overflowed instead of leaving the reader to infer it from the expression.
    let numeric_type_text = numeric_type.map(|numeric_type| numeric_type.to_string());
    let numeric_suffix = numeric_type_text
        .map(|numeric_type| format!(" in {numeric_type}"))
        .unwrap_or_default();
    let evaluating = format!("evaluating {operation_text}{numeric_suffix}");

    match reason {
        CompileTimeEvaluationErrorReason::IntegerOverflow => {
            format!("Compile-time integer overflow while {evaluating}.")
        }
        CompileTimeEvaluationErrorReason::FloatOverflow => {
            format!("Compile-time float overflow or non-finite result while {evaluating}.")
        }
        CompileTimeEvaluationErrorReason::DecExponentIntegerOverflow => {
            format!(
                "Compile-time integer overflow while {evaluating}. A Dec power takes an I32 exponent, so the exponent operand is evaluated as I32 arithmetic before the Dec power runs."
            )
        }
        CompileTimeEvaluationErrorReason::DivideByZero => "Cannot divide by zero.".to_string(),
        CompileTimeEvaluationErrorReason::InvalidExponent => {
            format!("Invalid exponent while evaluating {operation_text}.")
        }
        CompileTimeEvaluationErrorReason::InvalidOperatorForType => {
            format!("Cannot perform operation {operation_text} on this type.")
        }
        CompileTimeEvaluationErrorReason::ConstantSelfReference => {
            format!("Constant {operation_text} cannot reference itself in its initializer.")
        }
        CompileTimeEvaluationErrorReason::ConstantNotVisible => {
            format!("Constant {operation_text} is not visible in this file.")
        }
        CompileTimeEvaluationErrorReason::NonConstantReferenceInConstant => {
            format!(
                "Constants can only reference other constants. {operation_text} resolves to a non-constant value."
            )
        }
        CompileTimeEvaluationErrorReason::ConstCallRequiresConstantArguments => {
            format!(
                "Every argument to const function {operation_text} must be a compile-time constant."
            )
        }
        CompileTimeEvaluationErrorReason::ConstFunctionRuntimeOperation => {
            format!("Const function body cannot use runtime-only operation {operation_text}.")
        }
        CompileTimeEvaluationErrorReason::ConstFunctionExecutionUnsupported => {
            format!("Const function execution does not support {operation_text}.")
        }
        CompileTimeEvaluationErrorReason::ConstWorkLimitExceeded => match limit {
            Some(limit) => {
                format!("Compile-time evaluation exhausted `const_work_limit` at {limit} steps.")
            }
            None => "Compile-time evaluation exhausted `const_work_limit`.".to_owned(),
        },
        CompileTimeEvaluationErrorReason::ConstMemoryLimitExceeded => match limit {
            Some(limit) => format!(
                "Compile-time evaluation exhausted `const_memory_limit_mb` at {} MiB.",
                limit / (1024 * 1024)
            ),
            None => "Compile-time evaluation exhausted `const_memory_limit_mb`.".to_owned(),
        },
        CompileTimeEvaluationErrorReason::ConstHardSafetyLimitExceeded => {
            // The typed `limit` fact carries the fixed bound, but the family has no fact word for
            // its unit, so a bare count here would not tell the reader what was exhausted.
            "Compile-time evaluation reached a fixed compiler safety limit.".to_owned()
        }
        CompileTimeEvaluationErrorReason::ConstAssertionFailed => {
            "A compile-time assert in this const function failed.".to_owned()
        }
        CompileTimeEvaluationErrorReason::SameFileForwardConstantReference => {
            format!(
                "Constant initializer references same-file constant {operation_text} before it is declared."
            )
        }
        CompileTimeEvaluationErrorReason::ConstantInitializerNotFoldable => match operation {
            Some(_) => format!("Constant {operation_text} is not compile-time resolvable."),
            None => "This constant expression is not compile-time resolvable.".to_owned(),
        },
        CompileTimeEvaluationErrorReason::ExternalNonScalarConstantInConstantContext => {
            format!(
                "External constant {operation_text} is not a scalar value and cannot be used in a constant context."
            )
        }
        CompileTimeEvaluationErrorReason::NonCompileTimeFieldInConstantContext => {
            format!(
                "Const coercion requires compile-time field values. {operation_text} is not compile-time constant."
            )
        }
        CompileTimeEvaluationErrorReason::NoneLiteralRequiresOptionalTypeContext => {
            "The 'none' literal requires an explicit optional type context.".to_string()
        }
        CompileTimeEvaluationErrorReason::ExternalTypeConstructionNotSupported => {
            format!(
                "Cannot construct external type {operation_text} with a struct literal. External types are opaque and can only be obtained from external function calls."
            )
        }
        CompileTimeEvaluationErrorReason::StructFieldDefaultNotFoldable => {
            format!("Struct field default value {operation_text} is not compile-time resolvable.")
        }
        CompileTimeEvaluationErrorReason::StructuralStringRequiresFinalText => {
            format!(
                "Cannot use a string with a resource URL, the site root or a generated link for {operation_text}. Those pieces have no final text until the build assigns URL contexts. Keep the operation at runtime or use plain text without structural pieces."
            )
        }
        CompileTimeEvaluationErrorReason::EvaluationOutputBoundExceeded => {
            format!(
                "Compile-time evaluation of {operation_text} exceeds its supported output bound."
            )
        }
    }
}

pub(crate) fn compile_time_evaluation_error_suggestion(
    reason: CompileTimeEvaluationErrorReason,
) -> &'static str {
    match reason {
        CompileTimeEvaluationErrorReason::IntegerOverflow
        | CompileTimeEvaluationErrorReason::FloatOverflow => {
            "Use smaller values or avoid compile-time evaluation of large expressions"
        }
        CompileTimeEvaluationErrorReason::DecExponentIntegerOverflow => {
            "Use an exponent expression that fits I32. A Dec power cannot receive an exponent computed beyond I32."
        }
        CompileTimeEvaluationErrorReason::DivideByZero => {
            "Avoid division by zero in compile-time expressions"
        }
        CompileTimeEvaluationErrorReason::InvalidExponent => {
            "Use an exponent that is valid for the numeric operation"
        }
        CompileTimeEvaluationErrorReason::InvalidOperatorForType => {
            "Use an operator that is valid for the operand types"
        }
        CompileTimeEvaluationErrorReason::ConstantSelfReference => {
            "A constant cannot depend on itself. Use a different value or compute it differently."
        }
        CompileTimeEvaluationErrorReason::ConstantNotVisible => {
            "Bind the compile-time constant before using it in this constant initializer."
        }
        CompileTimeEvaluationErrorReason::NonConstantReferenceInConstant => {
            "Only reference constants in constant declarations and const templates. If the value changes at runtime, move the expression to a runtime context."
        }
        CompileTimeEvaluationErrorReason::ConstCallRequiresConstantArguments => {
            "Pass a literal, a compile-time constant or the result of another const function."
        }
        CompileTimeEvaluationErrorReason::ConstFunctionRuntimeOperation => {
            "Use compile-time values, constants and const function calls, or move this operation into an ordinary function."
        }
        CompileTimeEvaluationErrorReason::ConstFunctionExecutionUnsupported => {
            "Move this work into an ordinary function, or build the value outside the const function and pass it in."
        }
        CompileTimeEvaluationErrorReason::ConstWorkLimitExceeded => {
            "Raise `const_work_limit` or reduce the compile-time work."
        }
        CompileTimeEvaluationErrorReason::ConstMemoryLimitExceeded => {
            "Raise `const_memory_limit_mb` or reduce the retained values."
        }
        CompileTimeEvaluationErrorReason::ConstHardSafetyLimitExceeded => {
            "Reduce call depth or the size of the folded value; this fixed safety limit cannot be raised."
        }
        CompileTimeEvaluationErrorReason::ConstAssertionFailed => {
            "Fix the asserted condition or remove the assertion from the const function."
        }
        CompileTimeEvaluationErrorReason::SameFileForwardConstantReference => {
            "Move the referenced constant above this declaration, or bind it from another file."
        }
        CompileTimeEvaluationErrorReason::ConstantInitializerNotFoldable => {
            "Constants may only contain compile-time values and constant references."
        }
        CompileTimeEvaluationErrorReason::ExternalNonScalarConstantInConstantContext => {
            "Only scalar external constants (integers, binary floats and Bool) are supported in constant declarations and const templates"
        }
        CompileTimeEvaluationErrorReason::NonCompileTimeFieldInConstantContext => {
            "Use only compile-time values when constructing records or choices for top-level compile-time constants"
        }
        CompileTimeEvaluationErrorReason::NoneLiteralRequiresOptionalTypeContext => {
            "Add an explicit optional type annotation, for example `value String? = none`"
        }
        CompileTimeEvaluationErrorReason::ExternalTypeConstructionNotSupported => {
            "Use an external function that returns this type instead"
        }
        CompileTimeEvaluationErrorReason::StructFieldDefaultNotFoldable => {
            "Struct field defaults may only contain compile-time values and constant references."
        }
        CompileTimeEvaluationErrorReason::StructuralStringRequiresFinalText => {
            "Use a plain text string for compile-time character operations, or perform the operation at runtime"
        }
        CompileTimeEvaluationErrorReason::EvaluationOutputBoundExceeded => {
            "Use an input whose compile-time result fits the operation's supported range"
        }
    }
}

/// WHAT: renders a compile-time evaluation error from its compact reason and operation.
/// WHY: the reason and operation feed the message, and the reason also selects the guidance.
pub(crate) fn render_compile_time_evaluation_error(
    _diagnostic: &DiagnosticView<'_>,
    facts: &CompileTimeEvaluationErrorView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: compile_time_evaluation_error_message(
            facts.reason,
            facts.operation,
            facts.numeric_type,
            facts.limit,
            context.string_table,
        ),
        guidance: vec![compile_time_evaluation_error_suggestion(facts.reason).to_owned()],
    }
}

fn unsupported_template_head_type_message(type_name: &str) -> String {
    format!("A value of type {type_name} cannot contribute text at this position.")
}

/// Names one side of a rejected head-item pair: a directive with its `$` marker, or `an
/// expression` when the item stores no directive name.
///
/// Control-flow items never reach this helper: the caller names them by kind.
fn template_head_item_display(
    name: Option<StringId>,
    keyword: bool,
    string_table: &dyn StringTableResolver,
) -> String {
    match name {
        Some(name) if keyword => format!("`{}`", string_table.resolve(name)),
        Some(name) => format!("`${}`", string_table.resolve(name)),
        None => "an expression".to_owned(),
    }
}

/// Names both conflicting items and explains the semantic rule they violate.
fn incompatible_template_head_item_message(
    conflict: StoredTemplateHeadConflict,
    diagnostic: &DiagnosticView<'_>,
    string_table: &dyn StringTableResolver,
) -> String {
    // Directive names are stored incoming first, then earlier. Expression items store no name.
    let mut names = diagnostic.string_ids().iter();
    let mut next_name = |kind: TemplateHeadItemKind| match kind {
        TemplateHeadItemKind::Directive | TemplateHeadItemKind::Keyword => Some(
            *names
                .next()
                .expect("a directive conflict item stores its interned name"),
        ),
        TemplateHeadItemKind::Expression | TemplateHeadItemKind::ControlFlow => None,
    };
    let mut display = |kind: TemplateHeadItemKind| {
        if kind == TemplateHeadItemKind::ControlFlow {
            return "a template control-flow suffix".to_owned();
        }
        template_head_item_display(
            next_name(kind),
            kind == TemplateHeadItemKind::Keyword,
            string_table,
        )
    };
    let incoming = display(conflict.incoming_kind);
    let earlier = display(conflict.earlier_kind);

    let (subject, other) = match conflict.owner {
        TemplateHeadConflictOwner::EarlierItem => (&earlier, &incoming),
        TemplateHeadConflictOwner::IncomingItem => (&incoming, &earlier),
    };

    // A repeated directive is one item appearing twice, not two items that fail to combine.
    // Formatters keep their body-formatting explanation; every other reason already says
    // why the directive may not share the head, so the simple duplicate wording is truthful.
    let repeated_directive = conflict.earlier_kind == conflict.incoming_kind
        && matches!(
            conflict.incoming_kind,
            TemplateHeadItemKind::Directive | TemplateHeadItemKind::Keyword
        )
        && earlier == incoming;
    if repeated_directive {
        return match conflict.reason {
            TemplateHeadConflictReason::MultipleFormatters => format!(
                "{incoming} cannot appear more than once in a template head because each formatter controls template body formatting. Choose one formatter."
            ),
            _ => format!("{incoming} cannot appear more than once in a template head."),
        };
    }

    match conflict.reason {
        TemplateHeadConflictReason::MultipleFormatters => format!(
            "{earlier} and {incoming} cannot be combined because both control template body formatting. Choose one formatter."
        ),
        TemplateHeadConflictReason::DuplicateExclusiveDirective => {
            format!("{subject} cannot appear more than once in a template head.")
        }
        TemplateHeadConflictReason::SlotDeclarationMustBeExclusive => format!(
            "{subject} cannot be combined with {other} because a `[from ...]` slot declaration must be the template head's only meaningful item."
        ),
        TemplateHeadConflictReason::PresenceGuardMustBeExclusive => format!(
            "{subject} cannot be combined with {other}. An `[if from ...]` guard may share a template head only with a preceding formatter directive."
        ),
    }
}

fn spread_operand_requirement(string_required: bool) -> &'static str {
    if string_required {
        "A spread into text needs a String."
    } else {
        "A spread needs a non-optional ordered collection or String."
    }
}

pub(crate) fn invalid_template_structure_message(reason: InvalidTemplateStructureReason) -> String {
    match reason {

        // Template delimiters, nesting and direct child structure.
        InvalidTemplateStructureReason::EmptyBody { entry_fragment } => {
            if entry_fragment {
                "A template colon must introduce content. Replace the brackets with `[:[\"\"]]` for an empty entry fragment, keeping any preceding `$runtime` directive.".to_owned()
            } else {
                "A template colon must introduce content. Use `\"\"` for empty text.".to_owned()
            }
        }
        InvalidTemplateStructureReason::RedundantEmptyBody { repair } => {
            use crate::compiler_frontend::compiler_messages::RedundantTemplateBodyRepair;
            let advice = match repair {
                RedundantTemplateBodyRepair::InterpolateText => "Remove the colon from a single text child, as in `[f()]` instead of `[f():]`. To make a text body, use `[:[1]]`.",
                RedundantTemplateBodyRepair::ComposeText => "Compose the values as separate text children, as in `[:[1][2]]`.",
                RedundantTemplateBodyRepair::EntryTextBody => "Use an explicit text body, as in `[:[f()]]` or `[:[a][b]]`. Keep any preceding `$runtime` directive.",
                RedundantTemplateBodyRepair::SupplyContent => "Keep the colon and supply body content.",
                RedundantTemplateBodyRepair::PreserveCollection => "Keep the collection by writing `[[1]]` instead of `[1:]`, or `[[..page]]` instead of `[..page:]`.",
                RedundantTemplateBodyRepair::RemoveCollectionColon => "Remove the colon, as in `[1]` instead of `[1:]` or `[..page]` instead of `[..page:]`.",
            };
            format!("This colon introduces no body content. {advice}")
        }
        InvalidTemplateStructureReason::BodyChildMustBeExpression => {
            "A body child is one expression. Use `[a][b]` for two text children or `[:[a][b]]` for one composed child.".to_owned()
        }
        InvalidTemplateStructureReason::BodyChildMapMustBeOutsideText => {
            "A text body cannot render a map. Build the map outside the text body, then interpolate an individual value.".to_owned()
        }
        InvalidTemplateStructureReason::CommentOnlyBrackets => {
            "These brackets hold only a comment, so they make no value. Write a value, move the comment outside the brackets or use `[]` for an empty collection.".to_owned()
        }
        InvalidTemplateStructureReason::OrdinaryEntryFragment => {
            "Entry fragments require String; an ordinary bracket builds a collection or map. Use a text body such as `[:[42]]` or `[:[page]]`, or `[:[\"\"]]` for empty text.".to_owned()
        }
        InvalidTemplateStructureReason::SpreadInSlotArgument => {
            "A slot argument cannot start with `..`. Pass the value as one argument, as in `[img, logo]`.".to_owned()
        }
        InvalidTemplateStructureReason::SpreadRequiresCollection { .. } => {
            spread_operand_requirement(false).to_owned()
        }
        InvalidTemplateStructureReason::SpreadRequiresString { .. } => {
            spread_operand_requirement(true).to_owned()
        }
        InvalidTemplateStructureReason::SpreadRequiresCompletedValue => {
            "A spread needs a completed value. Apply the wrapper first, as in `[card:]`.".to_owned()
        }
        InvalidTemplateStructureReason::SecondHeadReceiver => {
            "A template head can apply only one receiving wrapper. Nest the second application in the body, as in `[outer:[inner:Body]]`.".to_owned()
        }
        InvalidTemplateStructureReason::OpenHeadWrapperNotApplied => {
            "An open wrapper can't be stored or rendered as a value. Apply it to arguments, as in `[card, value]`, or with no arguments, as in `[card:]`.".to_owned()
        }
        InvalidTemplateStructureReason::MissingClosingBracket => {
            "This template is not closed before the end of the file. Add `]`.".to_string()
        }
        InvalidTemplateStructureReason::SlotInHead => {
            "`[from]` declares a slot as the only item in a template body child, without a colon.".to_owned()
        }
        InvalidTemplateStructureReason::MissingHandlerBody => {
            "Template handler is missing a body.".to_string()
        }
        InvalidTemplateStructureReason::InvalidChildDirective => {
            "Invalid child directive in template.".to_string()
        }
        InvalidTemplateStructureReason::NestedTemplateNotAllowed => {
            "Nested templates are not allowed here.".to_string()
        }

        // Template-head values and compile-time requirements.
        InvalidTemplateStructureReason::HelperInConstTemplate => {
            "Top-level const templates cannot evaluate to `[in name: ...]` or `[in name, value]` helpers.".to_string()
        }
        InvalidTemplateStructureReason::NonFoldableConstTemplate => {
            "Top-level const templates must be fully foldable at compile time.".to_string()
        }
        InvalidTemplateStructureReason::FallibleValueInTemplateHead => {
            "Template heads do not implicitly unwrap fallible values. Handle the error before using the success value, with postfix `!` in a compatible fallible function or with `catch` recovery.".to_string()
        }
        InvalidTemplateStructureReason::UnsupportedTypeInTemplateHead { .. } => {
            crate::compiler_bug!(
                CompilerStage::DiagnosticReporting,
                "template-head type details are rendered from the snapshot"
            )
        }
        InvalidTemplateStructureReason::RuntimeTemplateInConst => {
            "Const templates can only capture compile-time templates.".to_string()
        }
        InvalidTemplateStructureReason::RuntimeValueInConstTemplateHead => {
            "Const templates can only capture compile-time values in the template head.".to_string()
        }

        // Head composition and runtime slot routing.
        InvalidTemplateStructureReason::EmptyPathInTemplateHead => {
            "Path token in template head cannot be empty.".to_string()
        }
        InvalidTemplateStructureReason::IncompatibleHeadItem { .. } => {
            crate::compiler_bug!(
                CompilerStage::DiagnosticReporting,
                "template-head conflicts render from their stored conflict fact and item names"
            )
        }
        InvalidTemplateStructureReason::HelperOutsideWrapperSlot => {
            "`[in name: ...]`, `[in name, value]` and other structural template directives resolve during compilation and cannot be stored or rendered as values.".to_string()
        }
        InvalidTemplateStructureReason::RuntimeControlFlowUnresolvedInsert => {
            "Runtime template control-flow bodies cannot leave unresolved `[in name: ...]` or `[in name, value]` helpers.".to_string()
        }

        // Control-flow suffix syntax.
        InvalidTemplateStructureReason::MissingCommaBeforeControlFlowSuffix => {
            "Template control-flow suffixes must be separated from earlier head items with a comma.".to_string()
        }
        InvalidTemplateStructureReason::ControlFlowSuffixNotFinal => {
            "Template control-flow suffixes must be the final item in the template head.".to_string()
        }
        InvalidTemplateStructureReason::MissingTemplateIfCondition => {
            "Template `if` suffix is missing a condition.".to_string()
        }
        InvalidTemplateStructureReason::MissingTemplateLoopHeader => {
            "Template `loop` suffix is missing a Bool condition, collection source or numeric range header."
                .to_string()
        }
        InvalidTemplateStructureReason::UnexpectedTokenAfterControlFlowSuffix => {
            "Unexpected token after template control-flow suffix.".to_string()
        }
        InvalidTemplateStructureReason::TemplateMatchStyleControlFlowUnsupported => {
            "A template `if` accepts a Bool condition or one pattern predicate. Use an ordinary `if value { ... }` block for multiple arms.".to_string()
        }

        // Const-required selectors and loop contents.
        InvalidTemplateStructureReason::TemplateIfConditionNotConst => {
            "This template must be fully evaluated at compile time, so its `if` condition must fold to a Bool.".to_string()
        }
        InvalidTemplateStructureReason::TemplateIfBranchNotConst => {
            "This template must be fully evaluated at compile time, so its `if` body must be a compile-time value even when it is not selected.".to_string()
        }
        InvalidTemplateStructureReason::TemplatePatternSubjectNotConst => {
            "This template must be fully evaluated at compile time, but the pattern subject cannot be evaluated at compile time.".to_string()
        }
        InvalidTemplateStructureReason::TemplateLoopRangeBoundsNotConst => {
            "This template must be fully evaluated at compile time, so its range-loop bounds must fold to numeric values.".to_string()
        }
        InvalidTemplateStructureReason::TemplateLoopSourceNotConst => {
            "This template must be fully evaluated at compile time, so its collection-loop source must fold to a collection.".to_string()
        }
        InvalidTemplateStructureReason::TemplateLoopStepNotConst => {
            "This template must be fully evaluated at compile time, so its loop step must fold to a constant numeric value.".to_string()
        }
        InvalidTemplateStructureReason::TemplateLoopStepIsZero => {
            "The loop step evaluates to zero at compile time. Use a positive step to ascend or a negative step to descend.".to_string()
        }
        InvalidTemplateStructureReason::TemplateLoopStepNoProgress => {
            "The range step is too small to advance the counter at its precision during compile-time evaluation. Increase the step's magnitude.".to_string()
        }
        InvalidTemplateStructureReason::TemplateLoopConditionNotConst => {
            "This template must be fully evaluated at compile time, so its conditional-loop condition must fold to a Bool.".to_string()
        }
        InvalidTemplateStructureReason::TemplateConditionalLoopConstTrue => {
            "A conditional loop that is true at compile time cannot appear in a template that must be fully evaluated at compile time because it may not terminate.".to_string()
        }
        InvalidTemplateStructureReason::TemplateLoopBodyNotConst => {
            "This template must be fully evaluated at compile time, so its loop body must be a compile-time value for every iteration.".to_string()
        }
        InvalidTemplateStructureReason::TemplateConstLoopExpansionLimitExceeded { limit } => {
            format!(
                "Const template loop expansion is limited to {} iterations.",
                limit
            )
        }
        InvalidTemplateStructureReason::BuilderRootSlotNotRegistered => {
            "A direct top-level `in` insert targets a builder destination that the active builder does not register.".to_string()
        }
        InvalidTemplateStructureReason::MissingRequiredBuilderRootSlot => {
            "A selected entry does not supply a destination which the active builder requires."
                .to_string()
        }
        InvalidTemplateStructureReason::InvalidMarkdownSectionMarker => {
            "A Markdown section marker does not follow the `@#id` grammar.".to_string()
        }
        InvalidTemplateStructureReason::DuplicateMarkdownSectionMarker { .. } => {
            "This Markdown block already has a section marker.".to_string()
        }
        InvalidTemplateStructureReason::SuppliedGuardAcrossSkippedWrapper => {
            "A compile-time template cannot export this unresolved `[if from ...]` guard: its guarded content produces no compile-time output, so the wrapper that applies only when that content emits output is dropped from the projection. Keep the guard outside output-conditioned wrappers.".to_string()
        }
        InvalidTemplateStructureReason::SlotLoopMissingCollectionType => {
            "A slot loop needs a growable ordered collection type such as `[String]` after its source key.".to_string()
        }
        InvalidTemplateStructureReason::SlotLoopMissingItemBinding => {
            "A slot loop needs an item binding. Put the item name between pipes after the collection type and before `:`.".to_string()
        }
        InvalidTemplateStructureReason::SlotLoopMapSource => {
            "A slot loop cannot iterate a map. Use a growable ordered collection such as `[String]`.".to_string()
        }
        InvalidTemplateStructureReason::SlotLoopFixedCapacitySource => {
            "A slot loop requires a growable ordered collection; fixed-capacity collections are not supported.".to_string()
        }
        InvalidTemplateStructureReason::SlotLoopSourceNotCollection => {
            "A slot loop source type must be a growable ordered collection such as `[String]`.".to_string()
        }
        InvalidTemplateStructureReason::SlotLoopFallbackNotAllowed => {
            "A slot loop source cannot have a fallback. Supply the collection when applying the wrapper.".to_string()
        }
        InvalidTemplateStructureReason::SlotLoopStepNotConstant => {
            "A slot loop `by` step must be a compile-time value, known when the wrapper is declared. Use an ordinary loop for a step known only later.".to_string()
        }
        InvalidTemplateStructureReason::SlotLoopSharedHead => {
            "A slot loop cannot share its template head with values or a receiver yet. Put the loop in its own template inside the wrapper body.".to_string()
        }
        InvalidTemplateStructureReason::SlotLoopUnsupportedOperation { operation } => {
            let action = match operation {
                SlotLoopOperation::Field => "read a field of a value computed from",
                SlotLoopOperation::Call => "call a function or method with",
                SlotLoopOperation::Arithmetic => "perform arithmetic on",
                SlotLoopOperation::Condition => "test a condition using",
                SlotLoopOperation::Source => "drive another loop with",
                SlotLoopOperation::Step => "compute a loop step from",
                SlotLoopOperation::Other => "perform this operation on",
            };
            format!("A slot loop cannot {action} its item or index yet. Prepare the values in an ordinary loop first, then supply the collection to the wrapper.")
        }
        InvalidTemplateStructureReason::SlotCaptureUnsupportedOperation { operation } => {
            let action = match operation {
                SlotLoopOperation::Field => "read a field of",
                SlotLoopOperation::Call => "call a function or method with",
                SlotLoopOperation::Arithmetic => "perform arithmetic on",
                SlotLoopOperation::Condition => "test this condition on",
                SlotLoopOperation::Source => "loop over",
                SlotLoopOperation::Step => "compute a loop step from",
                SlotLoopOperation::Other => "perform this operation on",
            };
            format!("A template cannot {action} a slot's captured value yet. Read it directly, or compare it with a constant using `is` or `is not`. Prepare any other value before supplying it to the wrapper.")
        }
        InvalidTemplateStructureReason::OrderedConstruction { restriction } => {
            ordered_construction_restriction_message(restriction).to_owned()
        }
    }
}

fn ordered_construction_restriction_message(
    restriction: OrderedConstructionRestriction,
) -> &'static str {
    match restriction {
        OrderedConstructionRestriction::Formatter => {
            "Formatters require character output and cannot apply to an ordered construction."
        }
        OrderedConstructionRestriction::Wrapper => {
            "Wrappers cannot apply to an ordered construction."
        }
        OrderedConstructionRestriction::RawText => {
            "Raw text cannot supply elements of an ordered construction. Discard layout, or interpolate typed children."
        }
        OrderedConstructionRestriction::RawFormatter => {
            "`$raw` requires character output and cannot apply to an ordered construction."
        }
        OrderedConstructionRestriction::MissingEvidence => {
            "These contributions do not establish an element type. Add an explicit output type to the definition, such as `#String` for a text wrapper."
        }
        OrderedConstructionRestriction::ConflictingEvidence => {
            "These contributions do not share one element type. Add a receiving type."
        }
        OrderedConstructionRestriction::EmptyBody => {
            "A template colon must introduce content. Use `[]` for an empty collection."
        }
        OrderedConstructionRestriction::EmptyScalarChild => {
            "A template colon must introduce content. Supply an element or omit this child."
        }
    }
}

/// WHAT: renders a compact template-structure diagnostic from its typed reason and associated facts.
/// WHY: the code rebuilds the reason `invalid_template_structure_message` consumes; type
/// displays come from the frozen display snapshot.
pub(crate) fn render_invalid_template_structure(
    diagnostic: &DiagnosticView<'_>,
    facts: &InvalidTemplateStructureView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let (message, guidance) = match facts.reason {
        InvalidTemplateStructureCode::UnsupportedTypeInTemplateHead => {
            let type_id = facts
                .type_id
                .expect("an unsupported template-head type code stores its type display");
            let type_name = diagnostic.types().display_for_render(
                type_id,
                context.string_table,
                context.path_table(),
            );
            (
                unsupported_template_head_type_message(&type_name),
                Vec::new(),
            )
        }
        InvalidTemplateStructureCode::SpreadRequiresCollection
        | InvalidTemplateStructureCode::SpreadRequiresString => {
            let type_name = diagnostic.types().display_for_render(
                facts.type_id.expect("a spread operand diagnostic stores its type"),
                context.string_table,
                context.path_table(),
            );
            let message = spread_operand_requirement(
                facts.reason == InvalidTemplateStructureCode::SpreadRequiresString,
            );
            (format!("{message} Found {type_name}."), Vec::new())
        }
        InvalidTemplateStructureCode::IncompatibleHeadItem => {
            let conflict = facts
                .head_conflict
                .expect("the incompatible-head-item code stores its conflict");
            (
                incompatible_template_head_item_message(conflict, diagnostic, context.string_table),
                Vec::new(),
            )
        }
        InvalidTemplateStructureCode::BuilderRootSlotNotRegistered => {
            let (message, guidance) =
                builder_root_slot_not_registered_message(diagnostic, context.string_table);
            (message, guidance)
        }
        InvalidTemplateStructureCode::MissingRequiredBuilderRootSlot => {
            let missing = diagnostic
                .string_ids()
                .iter()
                .map(|name| format!("`{}`", context.string_table.resolve(*name)))
                .collect::<Vec<_>>()
                .join(", ");
            (
                format!(
                    "This entry does not supply every destination which the active builder requires. Missing: {missing}."
                ),
                vec![
                    "Supply each one at the top level of the entry file, with `[in name, value]` for one whole value or `[in name: ...]` for a body."
                        .to_string(),
                ],
            )
        }
        InvalidTemplateStructureCode::InvalidMarkdownSectionMarker => (
            "A Markdown section marker does not follow the `@#id` grammar.".to_string(),
            vec![
                "Write the ID with a leading letter, then letters, digits, `_` or `-`, and separate the marker from surrounding text with whitespace. For example: `@#getting-started`."
                    .to_string(),
            ],
        ),
        InvalidTemplateStructureCode::DuplicateMarkdownSectionMarker => (
            "This Markdown block already has a section marker.".to_string(),
            vec![
                "A heading, paragraph or list item can carry one `@#id` marker. Remove the extra marker."
                    .to_string(),
            ],
        ),
        InvalidTemplateStructureCode::HelperOutsideWrapperSlot => (
            invalid_template_structure_message(
                InvalidTemplateStructureReason::HelperOutsideWrapperSlot,
            ),
            vec![
                "Place the insert in the receiving template application: use a direct `[in name: ...]` or `[in name, value]` for a named slot."
                    .to_string(),
                "Loose body content fills positional slots in order, then the default slot."
                    .to_string(),
                "For a function return, return ordinary `String` content and insert it at the call site."
                    .to_string(),
                "For a parameter default, use a constant value or compose the template in the function body."
                    .to_string(),
            ],
        ),
        reason => {
            let reason = reason
                .to_reason(None, facts.limit)
                .expect("the template-structure code stores the data its reason names");
            let guidance = match reason {
                InvalidTemplateStructureReason::SlotLoopMissingItemBinding => {
                    vec!["For example, write `[loop from [I32] |item|:[item]]`.".to_owned()]
                }
                InvalidTemplateStructureReason::SlotLoopSharedHead => {
                    vec!["For example, write `[:P[loop from [String] |item|:[item]]]`.".to_owned()]
                }
                InvalidTemplateStructureReason::SlotLoopUnsupportedOperation { .. } => {
                    vec!["For example, write `prices [String] = [loop products |product|:[:[product.price] GBP]]`, then supply `[cells:[prices]]`.".to_owned()]
                }
                _ => Vec::new(),
            };
            (invalid_template_structure_message(reason), guidance)
        }
    };
    RenderedPayload { message, guidance }
}

/// Renders the rejected builder destination and the names the active builder did register.
fn builder_root_slot_not_registered_message(
    diagnostic: &DiagnosticView<'_>,
    string_table: &dyn StringTableResolver,
) -> (String, Vec<String>) {
    let string_ids = diagnostic.string_ids();
    let (target, available) = string_ids
        .split_first()
        .expect("the builder-root-slot code stores its authored target");
    let target = string_table.resolve(*target);
    let message = format!(
        "`in {target}` targets a builder destination that the active builder does not register."
    );
    let guidance = if available.is_empty() {
        "This builder registers no named root destinations. Use an ordinary top-level const template for the default body destination.".to_string()
    } else {
        let names = available
            .iter()
            .map(|name| format!("`{}`", string_table.resolve(*name)))
            .collect::<Vec<_>>()
            .join(", ");
        format!("Registered builder destinations: {names}.")
    };
    (message, vec![guidance])
}
