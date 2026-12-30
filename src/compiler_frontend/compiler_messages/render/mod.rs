//! Renders structured diagnostics for terminal, terse and dev-server views.
//!
//! `subject` exposes a record view and dispatches its family schema row to a renderer;
//! family renderers produce a shared payload before the output views format it. `context`
//! resolves retained identities and labels and also renders some families. `paths` handles
//! path presentation, and `suggestions` ranks names. Family prose also lives in this file
//! and the family-named files, including `payload`; unit fallible-handling reasons still
//! supply prose from diagnostics. `infrastructure` presents `InfrastructureErrors`, including
//! operational and compiler-defect classifications, in a separate failure lane.

pub(crate) mod dev_server;
pub(crate) mod infrastructure;
pub(crate) mod terminal;
pub(crate) mod terse;

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use tests::infrastructure_tests::assert_compiler_bug_views;

mod borrow;
mod calls;
mod constraints;
pub(super) mod context;
mod control_flow;
mod declarations;
mod documentation;
mod import_config;
mod paths;
mod payload;
pub(super) mod subject;
mod suggestions;
mod syntax;
mod templates;

pub(crate) use borrow::*;
pub(crate) use calls::*;
pub(crate) use constraints::*;
pub(crate) use context::*;
pub(crate) use control_flow::*;
pub(crate) use declarations::*;
pub(crate) use documentation::*;
pub(crate) use import_config::*;
pub(crate) use paths::*;
pub(crate) use payload::*;
pub(crate) use suggestions::*;
pub(crate) use syntax::*;
pub(crate) use templates::*;

use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data::{
    InvalidCollectionTypeView, InvalidLoopOperandView, InvalidMapLiteralView, InvalidMapTypeCode,
    InvalidMapTypeView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow::{
    InvalidChoiceVariantView, invalid_choice_variant_available_variants,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api::{
    GenericNumericShape, InvalidGenericApplicationView, InvalidGenericParameterView,
    NumericFamilyView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations::DeferredFeatureView;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::{
    InvalidGeneratedLinkView, InvalidHtmlSlotContributionView, UnsupportedBuilderPackageView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::{
    InvalidTemplateDirectiveCode, InvalidTemplateDirectiveView, MalformedCssTemplateView,
    MalformedHtmlTemplateView,
};

use crate::compiler_frontend::compiler_messages::diagnostic_types::{
    TypeDisplayId, type_display_snapshot::TypeDisplaySnapshot,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::{
    IncompatibleChoiceComparisonCode, IncompatibleChoiceComparisonView, InvalidConstAccessView,
    UnsupportedBackendFeatureView, UnsupportedExternalFunctionView, UnsupportedOperatorTypesView,
    incompatible_choice_comparison_field_name,
};
use crate::compiler_frontend::compiler_messages::diagnostics::view::DiagnosticView;
use crate::compiler_frontend::compiler_messages::{
    AstCapacityResource, BorrowAccessKind, CapacityResource, CssTemplateWarning,
    DeferredFeatureReason, DiagnosticOperator, DiagnosticPlace, ExternalJsAnnotationDirective,
    ExternalJsDeclarationKind, GeneratedLinkReason, GenericApplicationErrorReason,
    HirCapacityResource, HtmlTemplateWarning, InvalidChoiceVariantReason,
    InvalidCollectionTypeReason, InvalidCompileTimePathReason, InvalidConfigReason,
    InvalidConstAccessReason, InvalidDependencyClauseReason, InvalidExportRouteReason,
    InvalidExpressionReason, InvalidExternalModuleReason, InvalidGenericParameterReason,
    InvalidHtmlSlotContributionReason, InvalidImportPathReason, InvalidLoopOperandReason,
    InvalidMapLiteralReason, InvalidMutableAccessReason, InvalidOutputFolderReason,
    InvalidTemplateDirectiveReason, LoopOperandKind, MalformedTemplateReason, NameNamespace,
    NamespaceTypeValueMisuseKind, PathKind, RetiredTemplateDirective, SourceSpanCapacityResource,
    UnsupportedBackendFeatureReason,
};
use crate::compiler_frontend::compiler_messages::{DiagnosticToken, TokenDescriptorPayload};
use crate::compiler_frontend::datatypes::display::{
    BOOL_TYPE_SPELLING, TypeDisplayShape, TypeDisplayView,
};
use crate::compiler_frontend::datatypes::numeric_operators::common_fixed_integer;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTableResolver};
use moth_lexical::numeric::fixed_scalar::{FixedScalar, FixedScalarClass};

pub(crate) fn malformed_template_message(
    reason: MalformedTemplateReason,
    string_table: &dyn StringTableResolver,
) -> String {
    match reason {
        MalformedTemplateReason::Css(reason) => css_template_warning_message(reason, string_table),
        MalformedTemplateReason::Html(reason) => html_template_warning_message(reason),
    }
}

/// WHAT: renders a compact CSS-template warning through `malformed_template_message`.
/// WHY: the warning code and its optional detail facts rebuild `CssTemplateWarning` exactly.
pub(crate) fn render_malformed_css_template(
    _diagnostic: &crate::compiler_frontend::compiler_messages::diagnostics::view::DiagnosticView<
        '_,
    >,
    facts: &MalformedCssTemplateView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let reason = facts
        .reason
        .to_reason(facts.expected, facts.property_name)
        .expect("a CSS template warning code stores its required detail");
    RenderedPayload {
        message: malformed_template_message(
            MalformedTemplateReason::Css(reason),
            context.string_table,
        ),
        guidance: Vec::new(),
    }
}

pub(crate) fn render_malformed_html_template(
    _diagnostic: &crate::compiler_frontend::compiler_messages::diagnostics::view::DiagnosticView<
        '_,
    >,
    facts: &MalformedHtmlTemplateView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: malformed_template_message(
            MalformedTemplateReason::Html(facts.reason.to_reason()),
            context.string_table,
        ),
        guidance: Vec::new(),
    }
}

fn css_template_warning_message(
    reason: CssTemplateWarning,
    string_table: &dyn StringTableResolver,
) -> String {
    match reason {
        CssTemplateWarning::MismatchedClosingBrace { expected } => format!(
            "Malformed template: Mismatched closing brace. Expected '{expected}' to close before '}}'."
        ),
        CssTemplateWarning::UnexpectedClosingBrace => {
            "Malformed template: Unexpected closing brace '}' with no matching '{'.".to_owned()
        }
        CssTemplateWarning::MismatchedClosingParenthesis { expected } => format!(
            "Malformed template: Mismatched closing parenthesis. Expected '{expected}' to close before ')'."
        ),
        CssTemplateWarning::UnexpectedClosingParenthesis => {
            "Malformed template: Unexpected closing parenthesis ')' with no matching '('.".to_owned()
        }
        CssTemplateWarning::UnclosedDelimiter { opening } => {
            format!("Malformed template: Unclosed '{opening}' in CSS template body.")
        }
        CssTemplateWarning::InlineSelectorBlock => {
            "Malformed template: Inline '$css \"inline\"' templates only allow declarations and cannot contain selector blocks.".to_owned()
        }
        CssTemplateWarning::MissingSelectorOrAtRulePrelude => {
            "Malformed template: CSS block is missing a selector or at-rule prelude before '{'."
                .to_owned()
        }
        CssTemplateWarning::NestedBlock => {
            "Malformed template: Nested CSS blocks are only lightly validated in '$css'. Use nested at-rules for predictable results.".to_owned()
        }
        CssTemplateWarning::TopLevelContent => {
            "Malformed template: Top-level CSS content should be selector blocks or at-rules."
                .to_owned()
        }
        CssTemplateWarning::MalformedDeclaration => {
            "Malformed template: Malformed CSS declaration. Expected 'property: value'."
                .to_owned()
        }
        CssTemplateWarning::InvalidPropertyName { name } => format!(
            "Malformed template: Malformed CSS declaration. Invalid property name '{}'.",
            string_table.resolve(name)
        ),
        CssTemplateWarning::MissingDeclarationValue => {
            "Malformed template: Malformed CSS declaration. Missing value after ':'."
                .to_owned()
        }
    }
}

fn html_template_warning_message(reason: HtmlTemplateWarning) -> String {
    match reason {
        HtmlTemplateWarning::ScriptTag => {
            "Malformed template: Potentially unsafe '<script' tag found in '$html' template."
                .to_owned()
        }
        HtmlTemplateWarning::JavascriptUrl => {
            "Malformed template: Potentially unsafe 'javascript:' URL found in '$html' template."
                .to_owned()
        }
        HtmlTemplateWarning::InlineEventHandler => {
            "Malformed template: Potentially unsafe inline 'on*=' event handler found in '$html' template.".to_owned()
        }
    }
}

pub(crate) fn invalid_generic_application_message(
    reason: GenericApplicationErrorReason,
) -> &'static str {
    match reason {
        GenericApplicationErrorReason::OnNonNamedType => {
            "Generic application can only be used with a named type."
        }
        GenericApplicationErrorReason::EmptyArgumentList => {
            "Generic application requires at least one type argument."
        }
        GenericApplicationErrorReason::MissingArgumentAfterComma => {
            "Generic application is missing a type argument after ','."
        }
        GenericApplicationErrorReason::NestedApplication => {
            "Nested generic type applications are not supported in a single annotation."
        }
    }
}

pub(crate) fn render_invalid_generic_application(
    _diagnostic: &DiagnosticView<'_>,
    facts: &InvalidGenericApplicationView,
    _context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: invalid_generic_application_message(facts.reason).to_owned(),
        guidance: Vec::new(),
    }
}

fn invalid_collection_type_message(reason: InvalidCollectionTypeReason) -> String {
    match reason {
        InvalidCollectionTypeReason::NegativeCapacity => {
            "Fixed collection capacity must be greater than zero."
        }
        InvalidCollectionTypeReason::ShorthandCapacityNotAllowed => {
            "A fixed collection type requires both a capacity and an element type."
        }
        InvalidCollectionTypeReason::ZeroCapacity => {
            "Fixed collection capacity must be greater than zero."
        }
        InvalidCollectionTypeReason::CapacityNotInt => "Collection capacity must be an integer.",
        InvalidCollectionTypeReason::CapacityNotConstant => {
            "Collection capacity must be a positive integer literal or the bare name of a visible compile-time integer constant."
        }
        InvalidCollectionTypeReason::CapacityOverflow => "Collection capacity is too large.",
        InvalidCollectionTypeReason::EmptyImmutableFixedCollection => {
            "Immutable binding initialized with an empty fixed collection literal is not allowed."
        }
        InvalidCollectionTypeReason::InitializerExceedsFixedCapacity {
            capacity,
            length: Some(length),
        } => return format!(
            "Collection construction has an upper bound of {length} elements, exceeding fixed capacity {capacity}."
        ),
        InvalidCollectionTypeReason::InitializerExceedsFixedCapacity {
            capacity,
            length: None,
        } => return format!(
            "Collection construction bound overflows and exceeds fixed capacity {capacity}."
        ),
        InvalidCollectionTypeReason::UnprovenFixedCapacity { capacity } => return format!(
            "Collection construction has no proven bound for fixed capacity {capacity}."
        ),
    }.to_owned()
}

/// WHAT: renders collection-type diagnostics from a typed reason code and its details.
/// WHY: the compact row preserves the fields that rebuild `InvalidCollectionTypeReason` for
/// `invalid_collection_type_message`.
pub(crate) fn render_invalid_collection_type(
    _diagnostic: &DiagnosticView<'_>,
    view: &InvalidCollectionTypeView,
    _context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let reason = view.reason.to_reason(view.capacity, view.length);
    RenderedPayload {
        message: invalid_collection_type_message(reason),
        guidance: Vec::new(),
    }
}

pub(crate) fn invalid_map_type_message(
    reason: InvalidMapTypeCode,
    key_type_name: Option<String>,
    depth: Option<usize>,
) -> String {
    match reason {
        InvalidMapTypeCode::UnsupportedKeyType => {
            let type_name = key_type_name.expect("unsupported-key code stores its key type");
            format!(
                "Map key type '{type_name}' is not supported. Builtin hashmap keys are limited to String, Bool, Char, I8, I16, I32, I64, U8, U16, U32, U64, and Byte. Use a package or user-defined map type for custom key behavior."
            )
        }
        InvalidMapTypeCode::ExcessiveInlineNesting => {
            let depth = depth.expect("nested-map code stores its depth");
            format!(
                "Map types nested {depth} levels deep are not allowed inline. Use a type alias instead."
            )
        }
        InvalidMapTypeCode::EmptyMapKeyType => {
            "Map type is missing the key type before the '->' separator.".to_owned()
        }
        InvalidMapTypeCode::EmptyMapValueType => {
            "Map type is missing the value type after the '->' separator.".to_owned()
        }
        InvalidMapTypeCode::MultipleMapSeparators => {
            "Map type can only contain one top-level '->' separator.".to_owned()
        }
        InvalidMapTypeCode::FixedCapacityNotAllowed => {
            "Fixed or capacity map syntax is outside Moth's builtin hashmap design.".to_owned()
        }
    }
}

/// WHAT: renders map-type diagnostics from compact type displays and their reason code.
/// WHY: key type names come from the diagnostic's captured display records.
pub(crate) fn render_invalid_map_type(
    diagnostic: &DiagnosticView<'_>,
    view: &InvalidMapTypeView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let path_table = context.path_table();
    let key_type_name = view.key_type.map(|type_id| {
        diagnostic
            .types()
            .display_for_render(type_id, context.string_table, path_table)
    });
    RenderedPayload {
        message: invalid_map_type_message(view.reason, key_type_name, view.depth),
        guidance: Vec::new(),
    }
}

pub(crate) fn invalid_map_literal_message(reason: InvalidMapLiteralReason) -> String {
    match reason {
        InvalidMapLiteralReason::MixedCollectionMapEntries => {
            "Map literal entries must all use `key -> value` syntax. Mixed collection and map entries are not allowed.".to_owned()
        }
        InvalidMapLiteralReason::DuplicateKnownKey => {
            "Duplicate key in map literal. A foldable key with the same value appears more than once.".to_owned()
        }
        InvalidMapLiteralReason::MissingKeyExpression => {
            "Map literal entry is missing a key expression before '->'.".to_owned()
        }
        InvalidMapLiteralReason::BodyNotAllowed => {
            "A map literal cannot have a template body.".to_owned()
        }
        InvalidMapLiteralReason::SpreadNotAllowed => {
            "A map literal cannot spread entries, keys or values. Use `key -> value` for each entry.".to_owned()
        }
        InvalidMapLiteralReason::ChainedArrow => {
            "A map literal entry has one '->'. Separate entries with a comma, or nest a map with `key -> [inner_key -> value]`.".to_owned()
        }
        InvalidMapLiteralReason::MissingValueExpression => {
            "Map literal entry is missing a value expression after '->'.".to_owned()
        }
    }
}
pub(crate) fn render_invalid_map_literal(
    _diagnostic: &DiagnosticView<'_>,
    view: &InvalidMapLiteralView,
    _context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: invalid_map_literal_message(view.reason),
        guidance: Vec::new(),
    }
}

pub(crate) fn invalid_generic_parameter_message(
    reason: &InvalidGenericParameterReason,
    string_table: &dyn StringTableResolver,
) -> String {
    match reason {
        InvalidGenericParameterReason::EmptyParameterList => {
            "Expected at least one reusable generic name after `of`.".to_owned()
        }
        InvalidGenericParameterReason::InvalidToken { found } => {
            format!(
                "Invalid generic parameter token {}.",
                token_kind_name(found, string_table)
            )
        }
    }
}

/// WHAT: renders an invalid generic parameter from its reason code and optional token.
/// WHY: the code determines whether the token fact is required.
pub(crate) fn render_invalid_generic_parameter(
    _diagnostic: &DiagnosticView<'_>,
    facts: &InvalidGenericParameterView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let reason = facts
        .code
        .to_reason(facts.found)
        .expect("an invalid generic parameter code stores its required token");
    RenderedPayload {
        message: invalid_generic_parameter_message(&reason, context.string_table),
        guidance: Vec::new(),
    }
}

pub(crate) fn invalid_template_directive_message(
    directive_name: Option<StringId>,
    reason: InvalidTemplateDirectiveReason,
    string_table: &dyn StringTableResolver,
) -> String {
    let name = directive_name
        .map(|id| string_table.resolve(id))
        .unwrap_or("unknown");

    match reason {
        InvalidTemplateDirectiveReason::UnknownDirective => {
            format!("Unknown directive '{name}'.")
        }
        InvalidTemplateDirectiveReason::MissingArgument => match name {
            "region" => "`$region` requires a bare label, such as `$region scratch`.".to_owned(),
            "in" => "`in` needs a bare slot name. Write `[in title: ...]` or `[in title, value]`.".to_owned(),
            "from" => "Supply a compile-time default after `=` or remove `=` to leave the slot without a default.".to_owned(),
            _ => format!("Template directive '{name}' is missing a required argument."),
        },
        InvalidTemplateDirectiveReason::RetiredDirective { directive } => match directive {
            RetiredTemplateDirective::Slot => {
                "Retired directive `$slot`. Write `[from]`, `[from title]`, `[from 1]` or `[from title = default]` instead.".to_owned()
            }
            RetiredTemplateDirective::Supplied => {
                "Retired directive `$supplied`. Write `[if from title: ...]` instead.".to_owned()
            }
            RetiredTemplateDirective::In => {
                "Retired directive `$in`. Write `[in title: ...]` or `[in title, value]` instead.".to_owned()
            }
            RetiredTemplateDirective::Before => {
                "Retired directive `$before`. Child decorators were removed. Write the markup in the wrapper body or use `loop from` to repeat it for each supplied item.".to_owned()
            }
            RetiredTemplateDirective::After => {
                "Retired directive `$after`. Child decorators were removed. Write the markup in the wrapper body or use `loop from` to repeat it for each supplied item.".to_owned()
            }
            RetiredTemplateDirective::Fresh => {
                "Retired directive `$fresh`. Child decorators were removed, so there is nothing to suppress. Delete it.".to_owned()
            }
        },
        InvalidTemplateDirectiveReason::PipedSlotKey => {
            "Slot keys are bare names. Write `[from title]` without pipes.".to_owned()
        }
        InvalidTemplateDirectiveReason::PipedInsertKey => {
            "Slot keys are bare names. Write `[in title: ...]` or `[in title, value]` without pipes.".to_owned()
        }
        InvalidTemplateDirectiveReason::PipedGuardKey => {
            "Slot keys are bare names. Write `[if from title: ...]` without pipes.".to_owned()
        }
        InvalidTemplateDirectiveReason::PipedLoopSlotKey => {
            "Slot keys are bare names. Write `[loop from rows [String] ...]` without pipes.".to_owned()
        }
        InvalidTemplateDirectiveReason::InvalidArgument { detail } => {
            let message = match name {
                "region" => "`$region` requires one bare snake_case label, not `_` or a value.".to_owned(),
                _ => format!("Invalid argument for template directive '{name}'."),
            };
            match detail {
                Some(detail_id) => format!("{message} {}", string_table.resolve(detail_id)),
                None => message,
            }
        }
        InvalidTemplateDirectiveReason::DirectiveNotAllowedHere => match name {
            "runtime" => "`$runtime` requires a direct fragment in the active entry file.".to_owned(),
            "region" => "`$region` cannot declare a runtime region in configuration.".to_owned(),
            "export" => {
                "`$export` is only valid in `@mod.moth` or `@package.moth`, on its own line before an eligible public declaration or direct-selection dependency clause.".to_owned()
            }
            "config" => {
                "`$config` is only valid on an explicitly typed top-level compile-time `#` binding."
                    .to_owned()
            }
            _ => format!("Directive '{name}' is not allowed here."),
        },
        InvalidTemplateDirectiveReason::UnexpectedArguments => match name {
            "region" => "Supply exactly one bare label after `$region`.".to_owned(),
            "runtime" => "`$runtime` takes no operand. Put the entry fragment on the following line.".to_owned(),
            "config" => {
                format!(
                    "`${name}` takes no operand and must occupy its own line. Remove the operand, colon, or parentheses after it."
                )
            }
            "from" => {
                "`from` takes one optional slot name or position, an optional type and at most one compile-time default.\n                 Use `[from]`, `[from title = \"Untitled\"]`, `[from 1 String]` or `[from, I32]`. Remove parentheses or a second value.".to_owned()
            }
            "in" => {
                "`in` takes one bare slot name, then a `:` body or one value. Write `[in title: ...]` or `[in title, value]`. Remove parentheses or an extra value.".to_owned()
            }
            "if from" => {
                "`if from` takes one optional slot target and at most one `is` test, followed by a `:` body.\n                 Use `[if from title: ...]`, `[if from disabled is true: ...]` or `[if from, String? is none: ...]`. Remove parentheses or the extra value.".to_owned()
            }
            "code" => {
                "`$code` takes at most one bare language operand.\n                 Write `$code \"rust\": ...`, never `$code(\"rust\")` or a second value.".to_owned()
            }
            "css" => {
                "`$css` takes at most one bare mode operand.\n                 Write `$css \"inline\": ...`, never `$css(\"inline\")` or a second value.".to_owned()
            }
            _ => format!("`${name}` takes no operand. Remove the value or parentheses after it."),
        },
        InvalidTemplateDirectiveReason::InvalidExportRouteOperand => {
            "`$export` takes at most one bare `@route` path. Remove the extra token or parentheses after it."
                .to_owned()
        }
        InvalidTemplateDirectiveReason::InvalidExportRoute { reason } => match reason {
            InvalidExportRouteReason::PublicRoot => {
                "`$export` routes name a suffix under the facade. Replace `@/` with a named suffix such as `@tables`, or omit the operand for a root export."
                    .to_owned()
            }
            InvalidExportRouteReason::CurrentDirectorySegment => {
                "`$export` route components cannot start with `.`. Remove `./`; write `$export @forms` instead of `$export @./forms`."
                    .to_owned()
            }
            InvalidExportRouteReason::ParentDirectorySegment => {
                "`$export` routes cannot step up with `..`. Write a suffix under this facade, for example `$export @tables`."
                    .to_owned()
            }
            InvalidExportRouteReason::ExtensionSegment => {
                "`$export` route components cannot carry a file extension. A route names public namespace segments, for example `$export @tables/layout`."
                    .to_owned()
            }
        },
        InvalidTemplateDirectiveReason::InvalidSlotTarget if name == "loop from" => {
            "After `loop from`, omit the key or use a bare name or positive whole-number position before the collection type, as in `loop from 1 [I32]`.".to_owned()
        }
        InvalidTemplateDirectiveReason::InvalidSlotTarget => {
            "`from` accepts no target, a name or a positive whole-number position.\n                 Use `[from]`, `[from title]` or `[from 1]`. A type for the default slot follows a comma, as in `[from, I32]`.".to_owned()
        }
        InvalidTemplateDirectiveReason::InvalidSlotDefault => {
            "A `from` default must be a compile-time `String` value.\n                 Use `[from title = \"Untitled\"]`.".to_owned()
        }
        InvalidTemplateDirectiveReason::InvalidTypedSlotDefault => {
            "A `from` default must be a completed compile-time value of the slot's receiving type.".to_owned()
        }
        InvalidTemplateDirectiveReason::MissingSlotType => {
            "`from,` declares one typed value for the default slot. Write its type after the comma, as in `[from, I32]`, or write `[from]` to collect content.".to_owned()
        }
        InvalidTemplateDirectiveReason::InvalidSuppliedTarget => {
            "`if from` accepts no target, a name or a positive whole-number position.\n                 Use `[if from: ...]`, `[if from title: ...]` or `[if from 1: ...]`.".to_owned()
        }
        InvalidTemplateDirectiveReason::PredicateTypeWithoutTest => {
            "`if from` takes a type only with a test. Add `is true`, `is false`, `is none` or `is |name|`, or remove the type to test whether the slot was supplied.".to_owned()
        }
        InvalidTemplateDirectiveReason::InvalidPredicateTest => {
            "`if from KEY is` takes exactly `true`, `false`, `none` or `|name|` followed by `:`.".to_owned()
        }
        InvalidTemplateDirectiveReason::MutablePredicateCapture => {
            "A slot capture is immutable. Remove `~` from the capture.".to_owned()
        }
        InvalidTemplateDirectiveReason::PredicateNeedsOptionalType => {
            "`is none` and `is |name|` need an optional slot type. Write it in the test, as in `[if from title String? is |text|:]`, or declare it earlier in this template.".to_owned()
        }
        InvalidTemplateDirectiveReason::PredicateNeedsBoolType => {
            "`is true` and `is false` need a `Bool` or `Bool?` slot.".to_owned()
        }
        InvalidTemplateDirectiveReason::InvalidSuppliedDefault => {
            "`if from` does not accept a slot default. Remove the `= ...` assignment. Declare a fallback on a `[from]` read of the same slot.".to_owned()
        }
        InvalidTemplateDirectiveReason::MissingSuppliedBody => {
            "`if from` requires a `:` body. Add `:` before `]`, as in `[if from title:]`.".to_owned()
        }
        InvalidTemplateDirectiveReason::MissingDirectiveBody => match name {
            "in" => "`in` needs a `:` body or one whole value. Write `[in title:]` or `[in title, value]`.".to_owned(),
            _ => format!("`${name}` requires a `:` body. Add `:` before `]`, as in `[${name} x:]`."),
        },
        InvalidTemplateDirectiveReason::MissingInsertOperand => {
            "`in` needs one value after the comma. Write `[in title, value]` or `[in title:]`.".to_owned()
        }
        InvalidTemplateDirectiveReason::WholeInsertNotAlone => {
            "`[in title, value]` takes exactly one whole value and nothing else in its head. Remove the extra item, or write `[in title: ...]` for a body.".to_owned()
        }
        InvalidTemplateDirectiveReason::UnconstrainedStoredInsertOperand => {
            "A stored `[in title, value]` helper needs a complete operand type at its definition. Annotate the declaration, as in `#[T]`, name a typed value first or write the insert inline where the receiving slot supplies the type.".to_owned()
        }
        InvalidTemplateDirectiveReason::MissingFormatterBody => {
            format!("`${name}` requires a `:` body. Use `\"\"` for empty text.")
        }
        InvalidTemplateDirectiveReason::MissingAppliedFormatterBody => {
            format!(
                "`${name}` requires a `:` body. Add `:` before `]`, as in `[card, value, ${name}:]`."
            )
        }
        InvalidTemplateDirectiveReason::MissingEntryFormatterBody => {
            format!("`${name}` requires a `:` body. Use `[:[\"\"]]` for an empty entry fragment.")
        }
        InvalidTemplateDirectiveReason::InvalidInsertTarget => {
            "`in` requires a slot name.\n                 Use `[in title: ...]` or `[in title, value]`.".to_owned()
        }
        InvalidTemplateDirectiveReason::WrongContext => match name {
            "runtime" => {
                "`$runtime` is a source directive, not a template-head directive. Place it before one direct unnamed entry fragment on a later line, with no intervening blank line.".to_owned()
            }
            "region" => {
                "`$region name` is a source directive, not a template-head directive. Place it before an eligible standalone runtime scope, loop or statement `if` on a later line, with no intervening blank line.".to_owned()
            }
            "config" => {
                "`$config` is a source modifier and cannot appear in a template head.".to_owned()
            }
            "export" => {
                "`$export` is a source modifier and cannot appear in a template head.".to_owned()
            }
            "fast_math" => {
                format!("`${name}` is a source modifier and cannot appear in a template head.")
            }
            "in" => {
                "Move `[in title: ...]` or `[in title, value]` into a template body that applies the receiving wrapper.".to_owned()
            }
            "if from" => {
                "`if from` is only allowed as a child template in a template body. Write `[if from title: ...]` inside the template body.".to_owned()
            }
            _ => format!(
                "Template directive '{name}' can only appear in a template head, not in source code."
            ),
        },
        InvalidTemplateDirectiveReason::DuplicateModifier => {
            format!(
                "Each directive name may appear at most once in one source-directive run. '${name}' conflicts with the earlier directive."
            )
        }
        InvalidTemplateDirectiveReason::DanglingModifier => match name {
            "runtime" => "`$runtime` must precede one direct unnamed entry fragment on a later line, with no intervening blank line. Add that fragment or remove the directive.".to_owned(),
            "region" => "`$region name` must precede an eligible standalone runtime scope, loop or statement `if` on a later line, with no intervening blank line. Add that construct or remove the directive.".to_owned(),
            "export" => "`$export` must immediately precede an eligible public declaration or direct-selection dependency clause.\n                 Add an eligible item on the following line, or remove the directive.".to_owned(),
            "config" => "`$config` must immediately precede an explicitly typed top-level compile-time `#` binding.\n                 Add that binding on the following line, or remove the directive.".to_owned(),
            "fast_math" => format!(
                "`${name}` must immediately precede a function declaration or a complete executable statement.\n                 Add that construct on the following line, or remove the directive."
            ),
            _ => format!(
                "`${name}` must immediately precede an eligible declaration or dependency clause.\n                 Add an eligible item on the following line, or remove the directive."
            ),
        },
        InvalidTemplateDirectiveReason::MissingSeparator => {
            format!(
                "`${name}` must be separated from the previous directive by whitespace. Add a space before `${name}`, or put it on its own line."
            )
        }
        InvalidTemplateDirectiveReason::WrongTarget => match name {
            "runtime" => "`$runtime` must precede a direct entry fragment on a later line.".to_owned(),
            "region" => "`$region` must precede a standalone runtime scope, loop or statement `if`.".to_owned(),
            "config" => {
                "`$config` must modify one explicitly typed top-level compile-time `#` binding."
                    .to_owned()
            }
            "export" => {
                "`$export` must modify an eligible public declaration or a direct-selection dependency clause."
                    .to_owned()
            }
            "fast_math" => format!(
                "`${name}` must attach to a runtime function declaration (including methods and generic functions) or a complete executable statement."
            ),
            _ => format!("`${name}` cannot modify this item."),
        },
        InvalidTemplateDirectiveReason::CompileTimeFunctionTarget => format!(
            "`${name}` cannot attach to a compile-time `#` function or to a statement inside one.\n                 Compile-time functions and their bodies are not constraint targets. Remove the directive, or move it to a runtime function or statement."
        ),
    }
}

/// WHAT: renders a compact template-directive diagnostic through `invalid_template_directive_message`.
/// WHY: the reason code and optional detail rebuild `InvalidTemplateDirectiveReason`.
pub(crate) fn render_invalid_template_directive(
    _diagnostic: &crate::compiler_frontend::compiler_messages::diagnostics::view::DiagnosticView<
        '_,
    >,
    facts: &InvalidTemplateDirectiveView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let reason = facts.reason.to_reason(facts.detail);
    // The terse protocol reserves pipes for field separators. Keep binding examples in guidance.
    let guidance = match facts.reason {
        InvalidTemplateDirectiveCode::UnknownDirective => vec![
            "Known directives include `$md`, `$raw`, `$html`, `$css`, `$escape_html`, `$code` and the `$export`, `$config` and `$fast_math` source modifiers.".to_owned(),
        ],
        InvalidTemplateDirectiveCode::RetiredBeforeDirective
        | InvalidTemplateDirectiveCode::RetiredAfterDirective => {
            vec!["For example, write `[loop from [String] |item|:<li>[item]</li>]`.".to_owned()]
        }
        InvalidTemplateDirectiveCode::InvalidSlotTarget
            if facts.directive_name.is_some_and(|id| context.string_table.resolve(id) == "loop from") =>
        {
            vec!["For example, write `[loop from 1 [I32] |item|:[item]]`.".to_owned()]
        }
        _ => Vec::new(),
    };
    RenderedPayload {
        message: invalid_template_directive_message(
            facts.directive_name,
            reason,
            context.string_table,
        ),
        guidance,
    }
}

pub(crate) fn namespace_misuse_message(
    name: StringId,
    expected: NameNamespace,
    found: NameNamespace,
    string_table: &dyn StringTableResolver,
) -> String {
    let name = string_table.resolve(name);

    match (expected, found) {
        (NameNamespace::Type, NameNamespace::Value) => {
            format!("'{name}' is a value and cannot be used as a type.")
        }
        (NameNamespace::Value, NameNamespace::Type) => {
            format!("'{name}' is a type and cannot be used as a value.")
        }
        _ => {
            let expected = namespace_name(expected);
            let found = namespace_name(found);
            format!(
                "'{name}' is in the {found} namespace, but the {expected} namespace was expected."
            )
        }
    }
}

pub(crate) fn unsupported_operator_types_message(
    operator: DiagnosticOperator,
    lhs: TypeDisplayId,
    rhs: Option<TypeDisplayId>,
    types: &TypeDisplaySnapshot,
    context: DiagnosticRenderContext<'_>,
) -> String {
    if let Some(message) = generic_parameter_operator_message(operator, lhs, rhs, types, context) {
        return message;
    }

    let operator_spelling = operator.source_spelling();
    if operator == DiagnosticOperator::Not {
        let expected = BOOL_TYPE_SPELLING;
        let found = diagnostic_type_display_name(types, lhs, context);
        return format!(
            "Operator `{operator_spelling}` requires a `{expected}` operand, found `{found}`."
        );
    }

    if operator == DiagnosticOperator::Add
        && let Some(rhs) = rhs
        && exactly_one_operand_is_plain_string(lhs, rhs, types)
    {
        let left = diagnostic_type_display_name(types, lhs, context);
        let right = diagnostic_type_display_name(types, rhs, context);
        return format!(
            "Operator `{operator_spelling}` cannot concatenate `{left}` and `{right}`. Use a template for mixed textual interpolation."
        );
    }

    let is_unary_minus = operator == DiagnosticOperator::Subtract && rhs.is_none();
    if is_arithmetic_operator(operator)
        && (diagnostic_fixed_scalar(types, lhs) == Some(FixedScalar::Byte)
            || rhs
                .is_some_and(|rhs| diagnostic_fixed_scalar(types, rhs) == Some(FixedScalar::Byte)))
    {
        return "`Byte` has no arithmetic operators.".to_owned();
    }

    if is_unary_minus
        && let Some(scalar) = diagnostic_fixed_scalar(types, lhs)
        && scalar.class() == FixedScalarClass::UnsignedInteger
    {
        let operand = diagnostic_type_display_name(types, lhs, context);
        return format!(
            "Unary `-` does not apply to unsigned `{operand}`. Convert the value to a signed type with `cast` first."
        );
    }

    if is_arithmetic_operator(operator)
        && let Some(rhs) = rhs
        && let (Some(left_scalar), Some(right_scalar)) = (
            diagnostic_fixed_scalar(types, lhs),
            diagnostic_fixed_scalar(types, rhs),
        )
        && is_fixed_integer(left_scalar)
        && is_fixed_integer(right_scalar)
        && common_fixed_integer(left_scalar, right_scalar).is_none()
    {
        let left = diagnostic_type_display_name(types, lhs, context);
        let right = diagnostic_type_display_name(types, rhs, context);
        return format!(
            "`{left}` and `{right}` have no common integer type for `{operator_spelling}`. Convert one operand with `cast` first."
        );
    }

    if (is_arithmetic_operator(operator) || is_comparison_operator(operator))
        && let Some(rhs) = rhs
        && implicitly_mixed_numeric_pair(types, lhs, rhs)
    {
        let left = diagnostic_type_display_name(types, lhs, context);
        let right = diagnostic_type_display_name(types, rhs, context);
        return format!(
            "`{left}` and `{right}` do not mix implicitly. Convert one operand with `cast` first."
        );
    }

    if let Some(rhs) = rhs {
        let left = diagnostic_type_display_name(types, lhs, context);
        let right = diagnostic_type_display_name(types, rhs, context);
        format!(
            "Operator `{operator_spelling}` does not support operand types `{left}` and `{right}`."
        )
    } else {
        let operand = diagnostic_type_display_name(types, lhs, context);
        format!("Operator `{operator_spelling}` does not support operand type `{operand}`.")
    }
}

pub(crate) fn render_unsupported_operator_types(
    diagnostic: &DiagnosticView<'_>,
    facts: &UnsupportedOperatorTypesView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: unsupported_operator_types_message(
            facts.operator,
            facts.lhs,
            facts.rhs,
            diagnostic.types(),
            context,
        ),
        guidance: Vec::new(),
    }
}

fn is_arithmetic_operator(operator: DiagnosticOperator) -> bool {
    matches!(
        operator,
        DiagnosticOperator::Add
            | DiagnosticOperator::Subtract
            | DiagnosticOperator::Multiply
            | DiagnosticOperator::Divide
            | DiagnosticOperator::IntDivide
            | DiagnosticOperator::Modulus
            | DiagnosticOperator::Exponent
    )
}

fn is_comparison_operator(operator: DiagnosticOperator) -> bool {
    matches!(
        operator,
        DiagnosticOperator::GreaterThan
            | DiagnosticOperator::GreaterThanOrEqual
            | DiagnosticOperator::LessThan
            | DiagnosticOperator::LessThanOrEqual
            | DiagnosticOperator::Equality
            | DiagnosticOperator::NotEqual
    )
}

fn diagnostic_fixed_scalar(
    types: &TypeDisplaySnapshot,
    type_id: TypeDisplayId,
) -> Option<FixedScalar> {
    match types.shape(type_id) {
        TypeDisplayShape::FixedScalar(scalar) => Some(scalar),
        _ => None,
    }
}

fn is_fixed_integer(scalar: FixedScalar) -> bool {
    matches!(
        scalar.class(),
        FixedScalarClass::SignedInteger | FixedScalarClass::UnsignedInteger
    )
}

fn implicitly_mixed_numeric_pair(
    types: &TypeDisplaySnapshot,
    lhs: TypeDisplayId,
    rhs: TypeDisplayId,
) -> bool {
    match (
        diagnostic_fixed_scalar(types, lhs),
        diagnostic_fixed_scalar(types, rhs),
    ) {
        (Some(left), Some(right)) => {
            (is_fixed_integer(left) && right.class() == FixedScalarClass::BinaryFloat)
                || (left.class() == FixedScalarClass::BinaryFloat && is_fixed_integer(right))
        }
        (Some(_), None) | (None, Some(_)) | (None, None) => false,
    }
}

pub(crate) fn render_numeric_family_diagnostic(
    diagnostic: &DiagnosticView<'_>,
    facts: &NumericFamilyView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let types = diagnostic.types();
    match facts.shape {
        GenericNumericShape::FamilyMismatch {
            required,
            actual,
            witness,
        } => {
            let required_name = required.name();
            let actual_name = diagnostic_type_display_name(types, actual, context);
            let message = match witness {
                Some(counterexample) => format!(
                    "Expected numeric family `{required_name}`, but `{actual_name}` also admits `{counterexample}`, which is outside `{required_name}`."
                ),
                None => {
                    format!(
                        "Type `{actual_name}` does not belong to numeric family `{required_name}`."
                    )
                }
            };
            RenderedPayload {
                message,
                guidance: vec![format!(
                    "Pass a value whose declared type or numeric family limit implies `{required_name}`. Declared numeric limits validate arguments and never convert their types."
                )],
            }
        }
        GenericNumericShape::UnsupportedOperator {
            operator,
            left,
            right,
            family,
            left_witness,
            right_witness,
        } => {
            let spelling = operator.source_spelling();
            let family_name = family.name();
            let left_name = diagnostic_type_display_name(types, left, context);
            let message = match (right, right_witness) {
                (Some(right_type), Some(right_witness)) => {
                    let subject = generic_numeric_operand_subject(types, left, right_type, context);
                    format!(
                        "Operator `{spelling}` is not supported for {subject}. The declared limits include `{family_name}`: counterexample operands `{left_witness}` and `{right_witness}` cannot be combined with `{spelling}`."
                    )
                }
                _ => format!(
                    "Operator `{spelling}` is not supported for `{left_name}` over numeric family `{family_name}`: counterexample operand `{left_witness}` does not support `{spelling}`."
                ),
            };
            RenderedPayload {
                message,
                guidance: vec![format!(
                    "Restrict the operand's limit to a numeric family that supports `{spelling}` for every member, or use a concrete numeric type at this operation. Generic bodies never narrow their declared limit implicitly."
                )],
            }
        }
        GenericNumericShape::VaryingResult {
            operator,
            left,
            right,
            family,
            first_result,
            second_result,
            alternate,
        } => {
            let subject = match right {
                Some(right_type) => {
                    generic_numeric_operand_subject(types, left, right_type, context)
                }
                None => format!("`{}`", diagnostic_type_display_name(types, left, context)),
            };
            RenderedPayload {
                message: {
                    let spelling = operator.source_spelling();
                    let [a,b,c] = first_result;
                    let [x,y,z] = second_result;
                    let mut message = format!("Operator `{spelling}` on {subject} has no uniform result type. The declared limits include `{}`: `{a} {spelling} {b}` produces `{c}`, while `{x} {spelling} {y}` produces `{z}`.", family.name());
                    if let Some(other) = alternate {
                        message.push_str(&format!(" Another substitution produces `{other}`."));
                    }
                    message.push_str(" The result follows neither operand for every substitution.");
                    message
                },
                guidance: vec![
                    "Use one shared generic parameter for linked operands, an explicitly typed concrete numeric operand, or a narrower numeric limit with a uniform result relationship. Implicit casts and computed promotion types are not inferred in generic bodies.".to_string(),
                ],
            }
        }
        GenericNumericShape::InvalidLiteral {
            text,
            family,
            witness,
        } => {
            let literal_text = context.string_table.resolve(text);
            let family_name = family.name();
            RenderedPayload {
                message: format!(
                    "Literal `{literal_text}` is not valid for every member of numeric family `{family_name}`: `{witness}` cannot receive it."
                ),
                guidance: vec![format!(
                    "Choose a literal that every `{family_name}` member can materialise, or declare a narrower numeric limit that admits this literal. Literal validity is checked against the whole declared family."
                )],
            }
        }
    }
}

fn generic_numeric_operand_subject(
    types: &TypeDisplaySnapshot,
    left: TypeDisplayId,
    right: TypeDisplayId,
    context: DiagnosticRenderContext<'_>,
) -> String {
    if left == right {
        return format!("`{}`", diagnostic_type_display_name(types, left, context));
    }
    format!(
        "`{}` and `{}`",
        diagnostic_type_display_name(types, left, context),
        diagnostic_type_display_name(types, right, context),
    )
}

fn generic_parameter_operator_message(
    operator: DiagnosticOperator,
    lhs: TypeDisplayId,
    rhs: Option<TypeDisplayId>,
    types: &TypeDisplaySnapshot,
    context: DiagnosticRenderContext<'_>,
) -> Option<String> {
    let lhs_name = generic_parameter_name(lhs, types, context);
    let rhs_name = rhs
        .filter(|rhs| *rhs != lhs)
        .and_then(|rhs| generic_parameter_name(rhs, types, context));
    let subject = match (lhs_name.as_deref(), rhs_name.as_deref()) {
        (None, None) => return None,
        (Some(name), None) | (None, Some(name)) => format!("generic parameter `{name}`"),
        (Some(lhs), Some(rhs)) => format!("generic parameters `{lhs}` and `{rhs}`"),
    };
    if matches!(
        operator,
        DiagnosticOperator::Not | DiagnosticOperator::And | DiagnosticOperator::Or
    ) {
        return Some(format!(
            "Operator `{}` requires `Bool` operands, not {subject}. Compare numeric values first to obtain a `Bool`.",
            operator.source_spelling()
        ));
    }
    Some(format!(
        "Operator `{}` is not available for {subject}. Unrestricted parameters have no numeric guarantees, ordinary trait limits supply only their declared methods, and numeric family limits admit only operators valid for every member. Use a concrete type, declare a suitable numeric family limit such as `Number = NUMERIC`, or call a method provided by an explicit trait bound.",
        operator.source_spelling()
    ))
}

fn exactly_one_operand_is_plain_string(
    lhs: TypeDisplayId,
    rhs: TypeDisplayId,
    types: &TypeDisplaySnapshot,
) -> bool {
    is_plain_string(types, lhs) != is_plain_string(types, rhs)
}

fn is_plain_string(types: &TypeDisplaySnapshot, type_id: TypeDisplayId) -> bool {
    crate::compiler_frontend::datatypes::display::is_text_type(types, type_id)
}

/// The generic parameter an operand names, if its captured type snapshot records one.
fn generic_parameter_name(
    type_id: TypeDisplayId,
    types: &TypeDisplaySnapshot,
    context: DiagnosticRenderContext<'_>,
) -> Option<String> {
    types
        .is_generic_parameter(type_id)
        .then(|| diagnostic_type_display_name(types, type_id, context))
}

fn diagnostic_type_display_name(
    types: &TypeDisplaySnapshot,
    type_id: TypeDisplayId,
    context: DiagnosticRenderContext<'_>,
) -> String {
    types.display_for_render(type_id, context.string_table, context.path_table())
}
fn namespace_name(namespace: NameNamespace) -> &'static str {
    match namespace {
        NameNamespace::Value => "value",
        NameNamespace::Type => "type",
        NameNamespace::Module => "module",
        NameNamespace::Field => "field",
        NameNamespace::Variant => "variant",
        NameNamespace::Function => "function",
        NameNamespace::Method => "method",
        NameNamespace::TemplateSlot => "template slot",
        NameNamespace::ConfigKey => "config key",
    }
}

pub(crate) fn render_unsupported_external_function(
    _diagnostic: &DiagnosticView<'_>,
    facts: &UnsupportedExternalFunctionView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    use super::diagnostics::families::types_borrows_targets::ExternalTarget;
    let function = context.string_table.resolve(facts.function_name);
    let origin = facts
        .package_or_site
        .map(|id| context.string_table.resolve(id));
    let mut message = match facts.target {
        ExternalTarget::HostedWat => format!(
            "External function '{function}' at {} is not supported by the Wasm backend. WAT imports use the HTML JavaScript asset route, not direct Wasm linking.",
            origin.expect("hosted WAT diagnostics carry a portable site")
        ),
        target => {
            let backend = if matches!(target, ExternalTarget::Wasm) {
                "Wasm"
            } else {
                "JavaScript"
            };
            match origin {
                Some(package) => format!(
                    "External function '{function}' from package '{package}' is not supported by the {backend} backend."
                ),
                None => format!(
                    "External function '{function}' is not supported by the {backend} backend."
                ),
            }
        }
    };
    if let Some(contract) = facts.result_contract {
        message.push_str(&format!(
            " No direct adapter is registered for the result contract '{}'.",
            context.string_table.resolve(contract)
        ));
    }
    RenderedPayload {
        message,
        guidance: Vec::new(),
    }
}

fn unsupported_backend_feature_message(
    backend_name: StringId,
    reason: UnsupportedBackendFeatureReason,
    string_table: &dyn StringTableResolver,
) -> String {
    format!(
        "Backend '{}' does not support {} yet.",
        string_table.resolve(backend_name),
        reason.feature_name()
    )
}

pub(crate) fn render_unsupported_backend_feature(
    _diagnostic: &DiagnosticView<'_>,
    facts: &UnsupportedBackendFeatureView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: unsupported_backend_feature_message(
            facts.backend_name,
            facts.reason,
            context.string_table,
        ),
        guidance: Vec::new(),
    }
}

/// WHAT: formats declared variant names as the "Available variants" hint suffix.
/// WHY: choice constructor and choice match diagnostics must word this list identically.
fn format_available_variants_hint(
    available_variants: &[StringId],
    string_table: &dyn StringTableResolver,
) -> String {
    if available_variants.is_empty() {
        return String::new();
    }

    let names = available_variants
        .iter()
        .map(|name| string_table.resolve(*name).to_owned())
        .collect::<Vec<_>>()
        .join(", ");
    format!(" Available variants: [{names}].")
}

pub(crate) fn invalid_choice_variant_message(
    reason: InvalidChoiceVariantReason,
    choice_name: Option<StringId>,
    variant_name: Option<StringId>,
    available_variants: &[StringId],
    string_table: &dyn StringTableResolver,
) -> String {
    let choice_name = choice_name
        .map(|name| string_table.resolve(name).to_owned())
        .unwrap_or_default();
    let variant_name = variant_name
        .map(|name| string_table.resolve(name).to_owned())
        .unwrap_or_default();

    // Keep name suggestions consistent across named arguments, fields and choice variants.
    let variant_suggestion =
        closest_name_suggestion(&variant_name, available_variants, string_table);

    let available_variants_hint = format_available_variants_hint(available_variants, string_table);

    match reason {
        InvalidChoiceVariantReason::EmptyRecordBody => {
            "A variant payload needs at least one field. Use a bare variant name for a fieldless variant.".to_owned()
        }
        InvalidChoiceVariantReason::RecursiveDeclaration => {
            "Recursive choice declarations are not supported.".to_owned()
        }
        InvalidChoiceVariantReason::MissingVariants => {
            "A variant section must declare at least one variant after `:`.".to_owned()
        }
        InvalidChoiceVariantReason::UnknownVariant => match variant_suggestion.as_deref() {
            Some(suggested) => format!(
                "Unknown variant '{choice_name}::{variant_name}'. Did you mean '{suggested}'?{available_variants_hint}"
            ),
            None => {
                format!("Unknown variant '{choice_name}::{variant_name}'.{available_variants_hint}")
            }
        },
        InvalidChoiceVariantReason::UnitVariantWithParentheses => {
            format!(
                "Unit variant '{choice_name}::{variant_name}' cannot be called with empty parentheses."
            )
        }
        InvalidChoiceVariantReason::UnitVariantAsConstructor => {
            format!(
                "Unit variant '{choice_name}::{variant_name}' cannot be called as a constructor."
            )
        }
        InvalidChoiceVariantReason::FieldOnlyQualifier => "A field-only Custom Type has no variants. Use its named constructor.".to_owned(),
        InvalidChoiceVariantReason::MissingVariant => "This Custom Type requires a variant. Use `Type::Variant` and supply its fields.".to_owned(),
        InvalidChoiceVariantReason::AliasConstructor => "An alias cannot construct or qualify a Custom Type. Use the original type name.".to_owned(),
        InvalidChoiceVariantReason::UnreceivedVariant => "`::Variant` needs a known receiving type. Qualify it with the type name.".to_owned(),
        InvalidChoiceVariantReason::VariantMissingParentheses => {
            format!(
                "Variant '{choice_name}::{variant_name}' has fields and requires constructor parentheses. Use `()` when all fields have defaults."
            )
        }
    }
}

/// WHAT: renders an invalid choice variant from its compact facts and available-name list.
/// WHY: the row preserves the reason, names, and suggestion candidates that
/// `invalid_choice_variant_message` consumes.
pub(crate) fn render_invalid_choice_variant(
    diagnostic: &DiagnosticView<'_>,
    facts: &InvalidChoiceVariantView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: invalid_choice_variant_message(
            facts.reason,
            facts.choice_name,
            facts.variant_name,
            invalid_choice_variant_available_variants(diagnostic),
            context.string_table,
        ),
        guidance: Vec::new(),
    }
}

pub(crate) fn incompatible_choice_comparison_message(
    reason: IncompatibleChoiceComparisonCode,
    lhs_name: &str,
    rhs_name: &str,
    field_name: Option<StringId>,
    field_type_name: Option<&str>,
    string_table: &dyn StringTableResolver,
) -> String {
    match reason {
        IncompatibleChoiceComparisonCode::DifferentChoiceTypes => {
            format!("Cannot compare choices of different types: '{lhs_name}' and '{rhs_name}'.")
        }
        IncompatibleChoiceComparisonCode::ChoiceWithNonChoice => {
            format!(
                "Cannot compare choice '{lhs_name}' with '{rhs_name}'. Choices can only be compared with values of the same choice type."
            )
        }
        IncompatibleChoiceComparisonCode::PrivateStorageEqualityNotSupported => {
            format!(
                "Cannot compare '{lhs_name}' values because a private field does not support equality."
            )
        }
        IncompatibleChoiceComparisonCode::PayloadEqualityNotSupported => {
            let field_name = string_table
                .resolve(field_name.expect("payload-equality code stores its field name"));
            let field_type_name =
                field_type_name.expect("payload-equality code stores its field type");
            format!(
                "Choice payload equality is not supported because field '{field_name}' has type '{field_type_name}', which does not support equality."
            )
        }
    }
}

/// Renders an incompatible choice comparison from the code and type-display facts.
pub(crate) fn render_incompatible_choice_comparison(
    diagnostic: &DiagnosticView<'_>,
    facts: &IncompatibleChoiceComparisonView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let field_name =
        incompatible_choice_comparison_field_name(facts.reason, diagnostic.string_ids());
    let lhs_name = diagnostic_type_display_name(diagnostic.types(), facts.lhs, context);
    let rhs_name = diagnostic_type_display_name(diagnostic.types(), facts.rhs, context);
    let field_type_name = facts
        .field_type
        .map(|field_type| diagnostic_type_display_name(diagnostic.types(), field_type, context));
    RenderedPayload {
        message: incompatible_choice_comparison_message(
            facts.reason,
            &lhs_name,
            &rhs_name,
            field_name,
            field_type_name.as_deref(),
            context.string_table,
        ),
        guidance: Vec::new(),
    }
}

pub(crate) fn deferred_feature_message(
    reason: &DeferredFeatureReason,
    string_table: &dyn StringTableResolver,
) -> String {
    if let DeferredFeatureReason::NamedFeature { feature } = reason {
        return format!("Deferred feature: {}.", string_table.resolve(*feature));
    }

    deferred_feature_static_message(reason).to_owned()
}

pub(crate) fn render_deferred_feature(
    _diagnostic: &DiagnosticView<'_>,
    facts: &DeferredFeatureView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let reason = facts
        .code
        .to_reason(facts.feature)
        .expect("a deferred-feature code stores its required data");
    RenderedPayload {
        message: deferred_feature_message(&reason, context.string_table),
        guidance: Vec::new(),
    }
}

fn deferred_feature_static_message(reason: &DeferredFeatureReason) -> &'static str {
    match reason {
        DeferredFeatureReason::NamedFeature { .. } => "Deferred feature.",
        DeferredFeatureReason::CaptureTaggedPattern => {
            "Capture/tagged patterns using '|...|' are deferred for Alpha."
        }
        DeferredFeatureReason::NegatedMatchPattern => {
            "Negated match patterns (for example 'case not ...:') are deferred."
        }
        DeferredFeatureReason::NestedPayloadPattern => {
            "Nested payload patterns are deferred. Use flat capture bindings with declared field names only."
        }
        DeferredFeatureReason::GenericReceiverMethod => {
            "Receiver methods on instantiated generic receiver types are not supported. Define the method on the generic type declaration using the receiver type's own parameters."
        }
        DeferredFeatureReason::DeclaredRegion => {
            "Declared regions using `$region name` and `into name` are not implemented yet."
        }
        DeferredFeatureReason::CallbackSlot => {
            "Keeping a callback after its call is not supported yet. A plain callback parameter lasts for one call."
        }
        DeferredFeatureReason::Channels => {
            "Channel operations and child tasks are not supported yet."
        }
    }
}

pub(crate) fn invalid_loop_operand_message(
    operand: LoopOperandKind,
    found_type_name: &str,
    reason: InvalidLoopOperandReason,
) -> String {
    let operand_name = match operand {
        LoopOperandKind::Start => "start",
        LoopOperandKind::End => "end",
        LoopOperandKind::Step => "step",
    };
    match reason {
        InvalidLoopOperandReason::BoundNotNumeric => {
            format!(
                "Range {operand_name} must be an integer or binary-float type. Found '{found_type_name}'"
            )
        }
        InvalidLoopOperandReason::BoundIncompatibleDomain => format!(
            "Range {operand_name} type '{found_type_name}' has no shared numeric domain with the other bound. Integer and binary-float operands do not mix, and integer bounds need one type that holds both ranges. Convert the operand explicitly with `cast` at a typed declaration."
        ),
        InvalidLoopOperandReason::StepNotSignedInteger => format!(
            "Loop step must be a signed fixed-width integer (I8, I16, I32 or I64). Found '{found_type_name}'. The step keeps its own type and never changes the loop counter or collection source type."
        ),
        InvalidLoopOperandReason::StepNotConvertibleToFloatCounter => format!(
            "Range step type '{found_type_name}' cannot convert safely to the binary-float counter type. A float range needs a binary-float step at the same or narrower precision than the counter, and a typed integer step never becomes a float step."
        ),
    }
}

/// WHAT: renders a loop operand diagnostic from its compact facts.
/// WHY: the type snapshot supplies the same source-facing type name after compaction.
pub(crate) fn render_invalid_loop_operand(
    diagnostic: &DiagnosticView<'_>,
    view: &InvalidLoopOperandView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let found_type_name = diagnostic.types().display_for_render(
        view.found_type,
        context.string_table,
        context.path_table(),
    );
    RenderedPayload {
        message: invalid_loop_operand_message(view.operand, &found_type_name, view.reason),
        guidance: Vec::new(),
    }
}

pub(crate) fn unsupported_builder_package_message(
    package_path: StringId,
    string_table: &dyn StringTableResolver,
) -> String {
    let package_path_str = string_table.resolve(package_path);
    format!(
        "Core package '{package_path_str}' is not supported by this builder. \
         Use a builder that exposes this core package or remove the dependency clause."
    )
}
pub(crate) fn render_unsupported_builder_package(
    _diagnostic: &DiagnosticView<'_>,
    facts: &UnsupportedBuilderPackageView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: unsupported_builder_package_message(facts.package_path, context.string_table),
        guidance: Vec::new(),
    }
}

pub(crate) fn invalid_html_slot_contribution_message(
    slot: StringId,
    reason: InvalidHtmlSlotContributionReason,
    value: Option<StringId>,
    string_table: &dyn StringTableResolver,
) -> String {
    let slot = string_table.resolve(slot);
    let value = value.map_or("", |value| string_table.resolve(value));
    match reason {
        InvalidHtmlSlotContributionReason::MissingResource => format!(
            "The `{slot}` HTML builder slot requires exactly one tracked resource reference; this contribution contains none."
        ),
        InvalidHtmlSlotContributionReason::NotAStaticResource => format!(
            "The `{slot}` HTML builder slot accepts one tracked resource reference and formatting whitespace; this contribution contains literal text instead."
        ),
        InvalidHtmlSlotContributionReason::MultipleResources => format!(
            "The `{slot}` HTML builder slot accepts exactly one resource reference; this contribution contains more than one."
        ),
        InvalidHtmlSlotContributionReason::SiteRoot => format!(
            "The `{slot}` HTML builder slot cannot use the site root; reference one tracked resource instead."
        ),
        InvalidHtmlSlotContributionReason::NonCssResource => format!(
            "The `{slot}` HTML builder slot requires a CSS resource; this contribution references a non-CSS file."
        ),
        InvalidHtmlSlotContributionReason::NeedsDirectoryBuild => format!(
            "The `{slot}` HTML builder slot adds outputs below a directory page, and a single-file build has none. Build the project directory instead."
        ),
        InvalidHtmlSlotContributionReason::UnresolvedRoutePath => {
            "A route path must be plain text. This one contains a site root or resource URL, which is only known after output planning.".to_owned()
        }
        InvalidHtmlSlotContributionReason::InvalidRoutePath => format!(
            "Route path '{value}' must be one portable name, such as 'hello-world' or 'feed.xml'. It can't be empty, contain a separator, escape, URL delimiter or control character, end in a dot or space, or be a reserved device name."
        ),
        InvalidHtmlSlotContributionReason::RouteFileWithoutExtension => format!(
            "Generated file '{value}' needs an extension, such as '{value}.txt'. Use `Route::Page` for a page."
        ),
    }
}
pub(crate) fn render_invalid_html_slot_contribution(
    _diagnostic: &DiagnosticView<'_>,
    facts: &InvalidHtmlSlotContributionView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: invalid_html_slot_contribution_message(
            facts.slot,
            facts.reason,
            facts.value,
            context.string_table,
        ),
        guidance: Vec::new(),
    }
}

pub(crate) fn invalid_generated_link_message(
    reason: GeneratedLinkReason,
    target: Option<StringId>,
    existing: Option<StringId>,
    string_table: &dyn StringTableResolver,
) -> String {
    let link = target.map_or_else(String::new, |target| {
        format!("'@{}'", string_table.resolve(target))
    });
    match reason {
        GeneratedLinkReason::InvalidKey => {
            "The key after `::` must be one portable output name, such as `hello-world` or `feed.xml`. Compute any other valid name in parentheses, as in `@blog::(name)`.".to_owned()
        }
        GeneratedLinkReason::InvalidFamily => {
            "The path before `::` names the directory of an entry page, so it takes no `.`, `..` or `*` component. Start it at this module, as in `@posts::hello-world`, or at the site root, as in `@/blog::hello-world`.".to_owned()
        }
        GeneratedLinkReason::NeedsProjectModule => {
            "This link starts at its own module, but only a project module has a place in the site. Start at the site root, as in `@/blog::hello-world`.".to_owned()
        }
        GeneratedLinkReason::RuntimeKey => {
            "A generated output is checked while the site is built, so its key must be known at compile time.".to_owned()
        }
        GeneratedLinkReason::NoSite => format!(
            "{link} names a generated output, but only a directory build has any. Build the project directory instead."
        ),
        GeneratedLinkReason::MissingFamily => format!(
            "{link} has no target, because no entry page exists at that family. A family names the directory of an `@entry.moth`."
        ),
        GeneratedLinkReason::MissingKey => format!(
            "{link} has no target. The entry at that family contributes no output with this key to `routes`."
        ),
        GeneratedLinkReason::AuthoredPage => format!(
            "{link} names an authored page, not a generated output. Link to it with `@/` instead."
        ),
        GeneratedLinkReason::CaseMismatch => format!(
            "{link} differs from the generated output '@{}' only in letter case. Use the exact name.",
            existing.map_or("", |existing| string_table.resolve(existing))
        ),
    }
}

pub(crate) fn render_invalid_generated_link(
    _diagnostic: &DiagnosticView<'_>,
    facts: &InvalidGeneratedLinkView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: invalid_generated_link_message(
            facts.reason,
            facts.target,
            facts.existing,
            context.string_table,
        ),
        guidance: Vec::new(),
    }
}

pub(crate) fn invalid_expression_message(reason: InvalidExpressionReason) -> String {
    match reason {
        InvalidExpressionReason::ExpectedOperatorBeforeExpression => {
            "Expected an operator before this expression.".to_owned()
        }
        InvalidExpressionReason::UnresolvedStackShape => {
            "This expression does not resolve to exactly one value.".to_owned()
        }
        InvalidExpressionReason::MothFileHasNoValue => {
            "A `.moth` source has no file value. Bind its declarations through a dependency clause. To read an example, place it in a resource-only directory.".to_owned()
        }
        InvalidExpressionReason::ExtensionlessFileValue => {
            "A file value needs an explicit extension. Write the path with a file extension, or use a dependency clause to bind declarations.".to_owned()
        }
        InvalidExpressionReason::AnonymousRecordFieldNotNamed => {
            "Each anonymous literal field needs a value. Write `name = value`.".to_owned()
        }
        InvalidExpressionReason::NotAfterOperand => {
            "`not` negates the value after it, so it cannot follow a value. Write `not value`, or `left is not right` to compare.".to_owned()
        }
        InvalidExpressionReason::MisplacedSpread => {
            "Spread `..` is only valid as an ordinary collection head item.".to_owned()
        }
        InvalidExpressionReason::SpreadTypo => {
            "Use two dots (`..`), not three (`...`), to spread a collection head item.".to_owned()
        }
        InvalidExpressionReason::MissingSpreadOperand => {
            "Spread `..` must be followed by the collection or text to spread.".to_owned()
        }
        InvalidExpressionReason::FromOutsideTemplateHead => {
            "`from` is only valid in a template head. Use `[from]` to declare a slot, `[if from key: ...]` to test one or `[loop from key [Type] ...]` for a slot loop.".to_owned()
        }
        InvalidExpressionReason::InOutsideTemplateHead => {
            "`in` is only valid in a template head. Use `[in key: ...]` or `[in key, value]` to fill a named slot.".to_owned()
        }
    }
}

fn named_value_or_default(
    name: Option<StringId>,
    string_table: &dyn StringTableResolver,
    fallback: &'static str,
) -> String {
    name.map(|name| format!("'{}'", string_table.resolve(name)))
        .unwrap_or_else(|| fallback.to_string())
}
