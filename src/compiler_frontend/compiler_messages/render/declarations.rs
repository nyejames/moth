//! Declaration and signature diagnostic text renderers.
//!
//! WHAT: renders diagnostics for declaration syntax, function signatures, generic instantiation,
//! and receiver-method declarations.
//! WHY: declarations are resolved before executable body parsing and form their own payload family.

use super::{
    DiagnosticRenderContext, RenderedPayload, closest_name_suggestion,
    closest_name_suggestion_with_extra, duplicate_declaration_message, namespace_misuse_message,
    token_kind_name, unknown_name_message,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api::{
    GenericInstantiationExtra, GenericInstantiationShape, InvalidFunctionSignatureView,
    InvalidGenericInstantiationView, InvalidReceiverDeclarationCode,
    InvalidReceiverDeclarationView, decode_generic_instantiation_extra,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations::{
    DuplicateDeclarationView, IdentifierNamingConventionView, InvalidDeclarationCode,
    InvalidDeclarationView, InvalidSignatureMemberView, InvalidStructDefaultValueView,
    MissingDeclarationInitializerView, ReservedBuiltinNameView, ReservedNameCollisionView,
    TypeUsedAsValueView, UnknownNameView, UnknownNamespaceMemberView, UnknownTypeNameView,
    UnknownValueNameView, UnsupportedRuntimeMemberView, ValueUsedAsTypeView,
    decode_invalid_declaration_reason,
};
use crate::compiler_frontend::compiler_messages::diagnostics::view::DiagnosticView;
use crate::compiler_frontend::compiler_messages::{
    CompilerStage, InvalidDeclarationReason, InvalidFunctionSignatureReason,
    InvalidSignatureMemberReason, NameNamespace, NamingConvention, ReservedNameOwner,
    TypeUsedAsValueReason, UnknownTypeNameSite,
};
use crate::compiler_frontend::datatypes::display::builtin_type_annotation_spellings;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTableResolver};

pub(crate) fn render_unsupported_runtime_member(
    _diagnostic: &DiagnosticView<'_>,
    facts: &UnsupportedRuntimeMemberView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let path = context.string_table.resolve(facts.path);
    RenderedPayload {
        message: format!(
            "The constant member `{path}` cannot be materialised at runtime. Project a runtime-eligible member instead."
        ),
        guidance: Vec::new(),
    }
}

pub(crate) fn invalid_signature_member_message(reason: InvalidSignatureMemberReason) -> String {
    match reason {
        InvalidSignatureMemberReason::MutableField => {
            "Fields cannot be marked mutable. Use a mutable parent or capture and mark the write with `~`.".to_string()
        }
        InvalidSignatureMemberReason::CompileTimeParameterDeferred => {
            "The '#' binding marker is not supported in parameter or field lists. Compile-time parameters are deferred.".to_string()
        }
        InvalidSignatureMemberReason::ThisNotAllowed => {
            "'this' is reserved for method receiver parameters and is not valid in this context."
                .to_string()
        }
        InvalidSignatureMemberReason::TraitReceiverMustBeThis => {
            "Trait receiver parameters must use 'This' or '~This'.".to_string()
        }
        InvalidSignatureMemberReason::TraitMutableThisOnlyFirstParameter => {
            "'~This' is only valid as the first parameter of a trait requirement.".to_string()
        }
        InvalidSignatureMemberReason::TraitBareThisOnlyReceiver => {
            "Bare `This` is only valid as the first trait receiver parameter. Name non-receiver `This` parameters, for example `other This`."
                .to_string()
        }
        InvalidSignatureMemberReason::TraitRequirementDefaultValue => {
            "Trait requirements cannot declare default parameter values.".to_string()
        }
        InvalidSignatureMemberReason::TraitFieldDefaultValue => {
            "A trait field requirement cannot set a default. Put the default on the Custom Type's field.".to_string()
        }
        InvalidSignatureMemberReason::TraitFieldAccessMarker => {
            "A trait field requirement does not specify access. Remove the access marker.".to_string()
        }
        InvalidSignatureMemberReason::GenericDefaultValue => {
            "A default can't depend on a generic parameter. Give this parameter a concrete type or remove its default.".to_string()
        }
        InvalidSignatureMemberReason::MissingDefaultValue => {
            "Expected a default value after '='.".to_string()
        }
        InvalidSignatureMemberReason::CallbackNestingLimit => {
            "Callback signatures are nested too deeply.".to_string()
        }
        InvalidSignatureMemberReason::ClosureBinderCount => {
            "A closure must name each input its callback parameter declares, in order.".to_string()
        }
        InvalidSignatureMemberReason::ClosureWithoutCallbackSlot => {
            "A closure can only be passed to a parameter that declares a callback signature."
                .to_string()
        }
        InvalidSignatureMemberReason::ForwardedCallbackFailure => {
            "This callback and its receiving parameter disagree about `must NOT_FAIL`. Declare it in both signatures."
                .to_string()
        }
        InvalidSignatureMemberReason::ForwardedCallbackFastMath => {
            "This callback and its receiving parameter disagree about `must NOT_USE_FAST_MATH`. Declare it in both signatures."
                .to_string()
        }
        InvalidSignatureMemberReason::CallbackAsValue => {
            "A callback can only be called or passed to another callback parameter.".to_string()
        }
        InvalidSignatureMemberReason::ForwardedCallbackAccess => {
            "This callback and its receiving parameter disagree about which inputs are `~`. Give each input the same access in both signatures."
                .to_string()
        }
        InvalidSignatureMemberReason::ExpectedHeadMemberBoundary => {
            "Expected `,`, `->` or `}` after the parameter or receiver.".to_string()
        }
        InvalidSignatureMemberReason::ExpectedParameter => {
            "Expected a parameter declaration (`name Type`).".to_string()
        }
    }
}

pub(crate) fn render_invalid_signature_member(
    _diagnostic: &DiagnosticView<'_>,
    facts: &InvalidSignatureMemberView,
    _context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: invalid_signature_member_message(facts.reason),
        guidance: Vec::new(),
    }
}

fn identifier_naming_convention_message(
    name: StringId,
    expected_style: NamingConvention,
    string_table: &dyn StringTableResolver,
) -> String {
    let name = string_table.resolve(name);
    let style_name = match expected_style {
        NamingConvention::CamelCase => "PascalCase",
        NamingConvention::LowercaseWithUnderscores => "snake_case",
        NamingConvention::UppercaseWithUnderscores => "UPPER_CASE",
        NamingConvention::LeadingUnderscoreReservedForFields => {
            return format!(
                "Identifier '{name}' cannot start with '_'; a leading underscore is reserved for private fields"
            );
        }
        NamingConvention::FieldSnakeCase => "snake_case with at most one leading '_'",
    };
    format!("Identifier '{name}' must use {style_name}")
}

pub(crate) fn render_identifier_naming_convention(
    _diagnostic: &DiagnosticView<'_>,
    facts: &IdentifierNamingConventionView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: identifier_naming_convention_message(
            facts.name,
            facts.expected_style,
            context.string_table,
        ),
        guidance: Vec::new(),
    }
}

fn reserved_builtin_name_message(name: StringId, string_table: &dyn StringTableResolver) -> String {
    format!("Reserved builtin name '{}'", string_table.resolve(name))
}

pub(crate) fn render_reserved_builtin_name(
    _diagnostic: &DiagnosticView<'_>,
    facts: &ReservedBuiltinNameView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: reserved_builtin_name_message(facts.name, context.string_table),
        guidance: Vec::new(),
    }
}

fn reserved_name_owner_label(reserved_by: ReservedNameOwner) -> &'static str {
    match reserved_by {
        ReservedNameOwner::BuiltinType => "builtin type",
        ReservedNameOwner::Keyword => "keyword",
        ReservedNameOwner::CoreTrait => "core trait",
        ReservedNameOwner::PredefinedTypeAlias => "predefined type alias",
        ReservedNameOwner::ExecutionConstraint => "execution constraint",
        ReservedNameOwner::NumericFamily => "numeric family",
    }
}

fn reserved_name_collision_message(
    name: StringId,
    reserved_by: ReservedNameOwner,
    string_table: &dyn StringTableResolver,
) -> String {
    format!(
        "Reserved name collision: '{}' is a reserved {}",
        string_table.resolve(name),
        reserved_name_owner_label(reserved_by)
    )
}

/// Suggests the repair for a name that collides with a reserved word.
///
/// WHAT: names the reserved owner and tells the author to choose another name.
/// WHY: the message states the collision, so the guidance line must carry the practical fix.
fn reserved_name_collision_guidance(
    name: StringId,
    reserved_by: ReservedNameOwner,
    string_table: &dyn StringTableResolver,
) -> String {
    let name = string_table.resolve(name);
    let owner = reserved_name_owner_label(reserved_by);
    match reserved_by {
        ReservedNameOwner::ExecutionConstraint => format!(
            "Write `must {name}` to require the constraint, or choose a different name for this declaration."
        ),
        _ => format!("Choose a different name that does not reuse the {owner} '{name}'."),
    }
}

pub(crate) fn render_reserved_name_collision(
    _diagnostic: &DiagnosticView<'_>,
    facts: &ReservedNameCollisionView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: reserved_name_collision_message(
            facts.name,
            facts.reserved_by,
            context.string_table,
        ),
        guidance: vec![reserved_name_collision_guidance(
            facts.name,
            facts.reserved_by,
            context.string_table,
        )],
    }
}

pub(crate) fn invalid_function_signature_message(
    reason: &InvalidFunctionSignatureReason,
    string_table: &dyn StringTableResolver,
) -> String {
    match reason {
        InvalidFunctionSignatureReason::MissingArrowOrColon { found } => {
            format!(
                "Expected `->` or `:` after function parameters, but found {}.",
                token_kind_name(found, string_table)
            )
        }
        InvalidFunctionSignatureReason::UnexpectedEndAfterParameters => {
            "Expected `:` to begin the function body.".to_string()
        }
        InvalidFunctionSignatureReason::MissingReturnType => {
            "Function signature is missing a return type after '->'. Add a type followed by ':', or remove '->' for a no-value function.".to_string()
        }
        InvalidFunctionSignatureReason::MissingTraitRequirementReturnType => {
            "Trait requirement is missing a return type after '->'. Add a type, or remove '->' for a no-value requirement.".to_string()
        }
        InvalidFunctionSignatureReason::MissingColonAfterReturns => {
            "Function return declarations must end with ':'.".to_string()
        }
        InvalidFunctionSignatureReason::UnexpectedArrowInReturns => {
            "Unexpected '->' inside function return declarations.".to_string()
        }
        InvalidFunctionSignatureReason::MissingCommaOrColon { found } => {
            format!(
                "Expected `,` or `:` after function return declaration, found {}.",
                token_kind_name(found, string_table)
            )
        }
        InvalidFunctionSignatureReason::VoidNotAllowed => {
            "Void is not a valid function return declaration.".to_string()
        }
        InvalidFunctionSignatureReason::MultipleErrorReturnSlots => {
            "Function signatures can only declare one distinguished error return slot.".to_string()
        }
        InvalidFunctionSignatureReason::ErrorSlotNotLast => {
            "The error return slot must be the final return slot in v1.".to_string()
        }
        InvalidFunctionSignatureReason::GenericWhereConstraintsUnsupported => {
            "Moth does not use `where`. Declare a limit such as `Item = TRAIT` at file scope and use `Item` in the signature."
                .to_string()
        }
        InvalidFunctionSignatureReason::NeverCannotCombine { found } => {
            format!(
                "`-> !` is a whole return contract and cannot be combined with other return syntax, but found {}.",
                token_kind_name(found, string_table)
            )
        }
    }
}

/// WHAT: renders an invalid function signature from its reason code and optional token.
/// WHY: the code determines whether the token fact is required.
pub(crate) fn render_invalid_function_signature(
    _diagnostic: &DiagnosticView<'_>,
    facts: &InvalidFunctionSignatureView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let reason = facts
        .code
        .to_reason(facts.found)
        .expect("a function-signature code stores its required token");
    RenderedPayload {
        message: invalid_function_signature_message(&reason, context.string_table),
        guidance: Vec::new(),
    }
}

pub(crate) fn invalid_declaration_message(
    reason: InvalidDeclarationReason,
    name: Option<StringId>,
    string_table: &dyn StringTableResolver,
    cycle_ids: Option<&[StringId]>,
) -> String {
    let name_text = name.map(|name| format!("'{}'", string_table.resolve(name)));
    let name_text = name_text.as_deref().unwrap_or("This declaration");

    match reason {
        InvalidDeclarationReason::ReservedBuiltinName => {
            format!("{name_text} is reserved as a builtin language type.")
        }
        InvalidDeclarationReason::DeclarationRequiresModuleTopLevel => {
            format!("Declaration {name_text} cannot appear inside an executable body. Declare it at module top level.")
        }
        InvalidDeclarationReason::ConstantCannotBeMutable => "Constants cannot be mutable.".to_string(),
        InvalidDeclarationReason::ExternalTypeLiteralConstruction => {
            "Cannot construct external type with a struct literal. External types are opaque and can only be obtained from external function calls.".to_string()
        }
        InvalidDeclarationReason::ParameterizedGenericTypeAlias => {
            "Generic type aliases with parameters are not supported. Alias a fully concrete generic instance instead.".to_string()
        }
        InvalidDeclarationReason::ExpectedReusableGenericParameter { parameter_name } => format!("'{}' is not a reusable generic declared in this file. The `of` list must name reusable generics in type argument order.", string_table.resolve(parameter_name)),
        InvalidDeclarationReason::UnlistedNominalGenericParameter { parameter_name } => format!("Generic '{}' is used by a field or variant but is missing from the type's `of` list.", string_table.resolve(parameter_name)),
        InvalidDeclarationReason::GenericParameterOutsideOwner { parameter_name } => format!("Generic '{}' is not in scope here. Use it in the enclosing function signature or the type's `of` list, or provide a concrete type.", string_table.resolve(parameter_name)),
        InvalidDeclarationReason::UnusedGenericParameter { parameter_name } => format!("Generic parameter '{}' is listed in `of` but not used in a field or variant.", string_table.resolve(parameter_name)),
        InvalidDeclarationReason::RecursiveGenericType => {
            format!(
                "Recursive generic types are not supported yet. Generic type '{}' cannot contain itself.",
                name_text.trim_matches('\'')
            )
        }
        InvalidDeclarationReason::RecursiveRuntimeStruct { cycle } => {
            let cycle = cycle_ids.unwrap_or(cycle.as_slice());
            let mut cycle_text = String::new();
            for (index, component) in cycle.iter().enumerate() {
                if index > 0 {
                    cycle_text.push_str(" -> ");
                }
                cycle_text.push_str(string_table.resolve(*component));
            }
            format!("Recursive runtime struct definitions are not supported in v1. Cycle: {cycle_text}")
        }
        InvalidDeclarationReason::ExternalTypeAlias { type_name } => {
            let type_name_str = string_table.resolve(type_name);
            format!("Cannot create a type alias for external type '{type_name_str}'. External types are opaque and cannot be aliased.")
        }
        InvalidDeclarationReason::DuplicateGenericParameter { parameter_name } => {
            let parameter_name_str = string_table.resolve(parameter_name);
            format!("Duplicate generic parameter '{parameter_name_str}'. Parameter names must be unique.")
        }
        InvalidDeclarationReason::GenericParameterNameCollision { parameter_name } => {
            let parameter_name_str = string_table.resolve(parameter_name);
            format!("Generic parameter '{parameter_name_str}' collides with an existing visible type name.")
        }
        InvalidDeclarationReason::ReservedGenericParameterName { parameter_name } => {
            let parameter_name_str = string_table.resolve(parameter_name);
            format!("Generic parameter '{parameter_name_str}' collides with a builtin type name.")
        }
        InvalidDeclarationReason::GenericTraitsUnsupported => {
            "Generic trait declarations are outside Moth's trait design scope. Trait declarations cannot have generic parameters."
                .to_string()
        }
        InvalidDeclarationReason::GenericRequiresFileScope => {
            "Declare the reusable generic at the top level of a source file that allows declarations, outside any body and not in `@config.moth`.".to_string()
        }
        InvalidDeclarationReason::GenericMustBePrivate => {
            "Reusable generics are file-private. Export the function or Custom Type that uses the generic instead.".to_string()
        }
        InvalidDeclarationReason::GenericRequiresSingleLimit => {
            "A reusable generic needs exactly one limit. Use `{}`, a numeric family or one visible trait.".to_string()
        }
        InvalidDeclarationReason::GenericCannotBeCopied => {
            "A reusable generic cannot be copied or aliased. Repeat its name to link types or declare another generic with its own limit.".to_string()
        }
        InvalidDeclarationReason::GenericRequiresEquals => {
            "Declare a reusable generic with `=` and no type or value modifiers, for example `Item = {}` or `Number = NUMERIC`.".to_string()
        }
        InvalidDeclarationReason::RemovedTraitClaim => {
            "Trait claims are no longer supported. Members are checked automatically. Remove this claim.".to_string()
        }
        InvalidDeclarationReason::RemovedTraitExclusion => {
            "User traits can overlap. Remove this exclusion.".to_string()
        }
        InvalidDeclarationReason::MissingInitializerExpression => {
            format!("Declaration {name_text} is missing an initializer expression after '='.")
        }
        InvalidDeclarationReason::ConstFunctionCannotBeGeneric => {
            format!(
                "Const function {name_text} cannot declare generic parameters. Use a concrete signature or make it an ordinary function."
            )
        }
        InvalidDeclarationReason::ConstFunctionUnsupportedParameter { parameter_name } => {
            format!(
                "Const function {name_text} cannot use mutable parameter '{}'. Remove the parameter's mutable marker or make it an ordinary function.",
                string_table.resolve(parameter_name)
            )
        }
        InvalidDeclarationReason::ConstFunctionCannotReturnError => {
            format!(
                "Const function {name_text} cannot return a fallible error channel. Return success values only, or make it an ordinary function."
            )
        }
        InvalidDeclarationReason::ConstFunctionCannotReturnNever => {
            format!(
                "Const function {name_text} cannot declare a Never return. Const calls must produce a compile-time value."
            )
        }
        InvalidDeclarationReason::DuplicatePublicConstantOrigin => {
            format!(
                "This module exports two different helper constants named {name_text}. Rename one at its declaration or keep it private. An export alias or route does not change the defining name."
            )
        }
    }
}

pub(crate) fn render_invalid_declaration(
    diagnostic: &DiagnosticView<'_>,
    facts: &InvalidDeclarationView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let reason = decode_invalid_declaration_reason(facts.code, facts.detail)
        .expect("invalid declaration code stores its required detail");
    let cycle_ids = match facts.code {
        InvalidDeclarationCode::RecursiveRuntimeStruct => Some(diagnostic.string_ids()),
        _ => None,
    };

    RenderedPayload {
        message: invalid_declaration_message(reason, facts.name, context.string_table, cycle_ids),
        guidance: Vec::new(),
    }
}

pub(crate) fn render_invalid_struct_default_value(
    _diagnostic: &DiagnosticView<'_>,
    _facts: &InvalidStructDefaultValueView,
    _context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: "Invalid struct default value".to_owned(),
        guidance: Vec::new(),
    }
}

fn missing_declaration_initializer_message(
    name: StringId,
    string_table: &dyn StringTableResolver,
) -> String {
    format!(
        "Declaration '{}' requires '=' followed by an initializer expression.",
        string_table.resolve(name)
    )
}

pub(crate) fn render_missing_declaration_initializer(
    _diagnostic: &DiagnosticView<'_>,
    facts: &MissingDeclarationInitializerView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: missing_declaration_initializer_message(facts.name, context.string_table),
        guidance: Vec::new(),
    }
}

pub(crate) fn render_invalid_generic_instantiation(
    diagnostic: &DiagnosticView<'_>,
    facts: &InvalidGenericInstantiationView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    use GenericInstantiationExtra as Extra;
    use GenericInstantiationShape as Shape;

    let extra = decode_generic_instantiation_extra(facts.shape.code(), diagnostic.string_ids())
        .expect("generic-instantiation reason code and extra string ids agree");
    let type_name = match extra {
        Extra::ConflictingInference { type_name, .. } => type_name,
        _ => facts.shape.type_name(),
    };
    let type_name = type_name
        .map(|name| format!("'{}'", context.string_table.resolve(name)))
        .unwrap_or_else(|| "This type".to_owned());
    let message = match (&facts.shape, extra) {
        (
            Shape::WrongArgumentCount {
                expected, found, ..
            },
            Extra::None,
        ) => format!(
            "Generic type {type_name} expects {expected} type argument{}, but {found} were provided.",
            if *expected == 1 { "" } else { "s" }
        ),
        (Shape::OptionTypeSyntaxNotSupported { .. }, Extra::None) => {
            "`Option of T` is not Moth type syntax. Use the `T?` optional suffix.".to_string()
        }
        (Shape::ResultTypeSyntaxNotSupported { .. }, Extra::None) => {
            "`Result of T, E` is not Moth type syntax. Fallible functions declare a final `E!` error return slot.".to_string()
        }
        (Shape::TypeDoesNotAcceptArguments { .. }, Extra::None) => {
            format!("Type {type_name} does not accept generic arguments.")
        }
        (Shape::ExternalTypeArgumentsUnsupported { .. }, Extra::None) => format!(
            "External package type {type_name} cannot be generic. Expose a concrete external type instead."
        ),
        (Shape::MissingTypeArguments { .. }, Extra::None) => {
            format!("Generic type {type_name} requires type arguments.")
        }
        (Shape::CannotInferArguments { .. }, Extra::MissingParameters(missing_parameters)) => {
            let missing = missing_parameters
                .iter()
                .map(|parameter| context.string_table.resolve(*parameter))
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "Cannot infer type argument(s) for generic type {type_name}: {missing}. Give this constructor an explicit applied receiving type."
            )
        }
        (
            Shape::CannotInferFunctionArguments { .. },
            Extra::MissingParameters(missing_parameters),
        ) => {
            let missing = missing_parameters
                .iter()
                .map(|parameter| context.string_table.resolve(*parameter))
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "Cannot infer type argument(s) for generic function {type_name}: {missing}. Add an immediate receiving-site type annotation or pass arguments that fix the type."
            )
        }
        (
            Shape::ConflictingInference {
                subject,
                existing_type,
                replacement_type,
            },
            Extra::ConflictingInference {
                parameter_name, ..
            },
        ) => {
            let parameter = context.string_table.resolve(parameter_name);
            let existing_type = diagnostic.types().display_for_render(
                *existing_type,
                context.string_table,
                context.path_table(),
            );
            let replacement_type = diagnostic.types().display_for_render(
                *replacement_type,
                context.string_table,
                context.path_table(),
            );
            let subject = match subject {
                crate::compiler_frontend::compiler_messages::GenericInferenceSubject::Function => {
                    "generic function"
                }
                crate::compiler_frontend::compiler_messages::GenericInferenceSubject::NominalType => {
                    "generic type"
                }
            };
            format!(
                "Generic parameter '{parameter}' in {subject} {type_name} was inferred as both {existing_type} and {replacement_type}."
            )
        }
        (
            Shape::MissingTraitEvidence { concrete_type, .. } | Shape::MissingNominalTraitEvidence { concrete_type, .. },
            Extra::MissingTraitEvidence {parameter_name,trait_name,member_name},
        ) => {
            let subject = if matches!(&facts.shape, Shape::MissingNominalTraitEvidence {..}) {"type"} else {"function"};
            let parameter = context.string_table.resolve(parameter_name);
            let trait_name = context.string_table.resolve(trait_name);
            let concrete_type = diagnostic.types().display_for_render(
                *concrete_type, context.string_table, context.path_table(),
            );
            if let Some(member) = member_name {
                let member = context.string_table.resolve(member);
                format!("Generic {subject} {type_name} requires '{parameter}' to satisfy trait '{trait_name}', but {concrete_type} does not conform to that trait. Required member: '{member}'.")
            } else {
                format!("Generic {subject} {type_name} requires '{parameter}' to satisfy trait '{trait_name}', but no builtin conversion from {concrete_type} satisfies '{trait_name}'.")
            }
        }
        (Shape::RecursiveFunctionInstantiation { .. }, Extra::None) => format!(
            "Generic function {type_name} recursively instantiates itself, which is deferred for Alpha."
        ),
        (Shape::ExplicitCallTypeArgumentsUnsupported { .. }, Extra::None) => {
            "Explicit generic call-site type arguments are not supported. Add an ordinary type annotation to the receiving declaration or argument instead.".to_string()
        }
        (Shape::GenericFunctionValueDeferred { .. }, Extra::None) => format!(
            "Generic functions cannot be used as values. Call {type_name} directly or write a concrete wrapper function."
        ),
        _ => crate::compiler_bug!(
            CompilerStage::DiagnosticReporting,
            "generic-instantiation code and decoded fact shapes agree"
        ),
    };
    let guidance = match &facts.shape {
        Shape::CannotInferFunctionArguments { .. } => vec![
            "Add a type annotation to the receiving declaration, for example `value I32 = ...`."
                .to_owned(),
        ],
        _ => Vec::new(),
    };
    RenderedPayload { message, guidance }
}

pub(crate) fn invalid_receiver_declaration_message(
    code: InvalidReceiverDeclarationCode,
    function_name: Option<StringId>,
    type_name: Option<String>,
    string_table: &dyn StringTableResolver,
) -> String {
    use InvalidReceiverDeclarationCode as Code;

    match code {
        Code::NonlocalSourceType => {
            "Receiver methods and their types must belong to the same module. A root can attach methods only to types declared in that root."
                .to_string()
        }
        Code::BuiltinScalarType => {
            "Source-authored receiver methods cannot target builtin scalar types. Use a free function for builtin values."
                .to_string()
        }
        Code::ExternalOpaqueType => {
            "Source-authored receiver methods cannot target external opaque types. Use a free function for values owned by another package."
                .to_string()
        }
        Code::FieldNameConflict => {
            "A Custom Type cannot declare a field and a method with the same name.".to_string()
        }
        Code::DuplicateMethod => "Duplicate receiver method for this receiver and name.".to_string(),
        Code::GenericReceiverType => {
            "Receiver methods on instantiated generic receiver types are not supported. Define the method on the generic type declaration using the receiver type's own parameters."
                .to_string()
        }
        Code::UnsupportedType => format!(
            "Function '{}' uses unsupported receiver type '{}'. Source-authored receiver methods must target a user-defined struct or choice.",
            string_table.resolve(function_name.expect("unsupported receiver type stores its function name")),
            type_name.expect("unsupported receiver type stores its type")
        ),
        Code::ReceiverMethodImportOrExportNotAllowed => {
            "Receiver methods are not dependency-bound, exported, or aliased independently. In the defining facade, export the receiver type and list its public methods separately under bare `$export`. Call them through receiver-call syntax."
                .to_string()
        }
        Code::GenericOwnerAlignment => {
            "A generic receiver method requires a generic receiver type whose parameters it can reuse."
                .to_string()
        }
        Code::GenericParameterAlignment => {
            "Generic receiver parameters must match the receiver type's order and limits. A method cannot add independent generic parameters."
                .to_string()
        }
        Code::MethodSelectionRequiresPublishedNominal => {
            "A receiver method selection must use the facade's exported binding for a named Custom Type, not a transparent type alias."
                .to_string()
        }
        Code::MethodSelectionForeignNominal => {
            "Select methods only in the module that defines the receiver type. A re-export preserves its original selection."
                .to_string()
        }
        Code::MethodSelectionIsField => {
            "This selection names a field, not a receiver method.".to_string()
        }
        Code::MethodSelectionUnknownMethod => {
            "This receiver has no reachable method with that name. Check the spelling and that the defining helper is reached by an ordinary dependency."
                .to_string()
        }
        Code::DuplicateMethodSelection => {
            "This method is already selected on the same receiver in this facade.".to_string()
        }
        Code::PairedFacadeMethodSelectionMismatch => {
            "Paired facades must select the same methods when both publish the same Custom Type."
                .to_string()
        }
    }
}

/// WHAT: renders a receiver declaration from its reason code and retained name/type facts.
/// WHY: the type display id resolves through the diagnostic's type snapshot, not the live
/// type environment.
pub(crate) fn render_invalid_receiver_declaration(
    diagnostic: &DiagnosticView<'_>,
    facts: &InvalidReceiverDeclarationView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let type_name = match facts.code {
        InvalidReceiverDeclarationCode::UnsupportedType => Some(
            diagnostic.types().display_for_render(
                facts
                    .type_id
                    .expect("unsupported receiver type stores its type"),
                context.string_table,
                context.path_table(),
            ),
        ),
        _ => None,
    };
    RenderedPayload {
        message: invalid_receiver_declaration_message(
            facts.code,
            facts.function_name,
            type_name,
            context.string_table,
        ),
        guidance: Vec::new(),
    }
}

pub(crate) fn render_duplicate_declaration(
    _diagnostic: &DiagnosticView<'_>,
    facts: &DuplicateDeclarationView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: duplicate_declaration_message(facts.name, context.string_table),
        guidance: Vec::new(),
    }
}

/// WHAT: renders an unknown value name, with namespace qualification when exactly one
/// visible namespace exposes the name as a direct value member.
/// WHY: the family stores optional alias and package-path facts rather than pre-rendered prose.
pub(crate) fn render_unknown_value_name(
    _diagnostic: &DiagnosticView<'_>,
    facts: &UnknownValueNameView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let message = match facts.namespace_alias {
        Some(alias) => {
            let name = context.string_table.resolve(facts.name);
            let alias = context.string_table.resolve(alias);
            match facts.package_path {
                Some(package_path) => {
                    let package_path = context.string_table.resolve(package_path);
                    format!(
                        "Unknown value '{name}'. It is available as '{alias}.{name}' from the '{package_path}' namespace. Use '{package_path} {name}' if you want the bare name."
                    )
                }
                None => format!("Unknown value '{name}'. It is available as '{alias}.{name}'."),
            }
        }
        None => unknown_name_message(facts.name, NameNamespace::Value, context.string_table),
    };
    RenderedPayload {
        message,
        guidance: Vec::new(),
    }
}

/// WHAT: renders an unknown member of an exact resolved namespace node.
/// WHY: the family stores the source-visible namespace path, requested member, and
/// role-filtered candidates; `closest_name_suggestion` is the only suggestion policy.
pub(crate) fn render_unknown_namespace_member(
    diagnostic: &DiagnosticView<'_>,
    facts: &UnknownNamespaceMemberView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    // Tests assert kind and role; the message uses the names.
    let _ = (facts.namespace_kind, facts.member_role);
    let member = context.string_table.resolve(facts.member);
    let namespace = context.string_table.resolve(facts.namespace);
    let mut message = format!("Unknown member '{member}' on namespace '{namespace}'.");
    if let Some(suggested) =
        closest_name_suggestion(member, diagnostic.string_ids(), context.string_table)
    {
        message.push_str(&format!(" Did you mean '{suggested}'?"));
    }
    RenderedPayload {
        message,
        guidance: Vec::new(),
    }
}

/// WHAT: renders an unknown type name from its compact facts and optional close candidates.
/// WHY: the family fixes the type namespace, so the record stores the name plus visible
/// candidates; builtin spellings are compared only for type-annotation sites.
pub(crate) fn render_unknown_type_name(
    diagnostic: &DiagnosticView<'_>,
    facts: &UnknownTypeNameView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let mut message = unknown_name_message(facts.name, NameNamespace::Type, context.string_table);
    let name_str = context.string_table.resolve(facts.name);
    let suggested = match facts.site {
        UnknownTypeNameSite::TypeAnnotation => closest_name_suggestion_with_extra(
            name_str,
            diagnostic.string_ids(),
            builtin_type_annotation_spellings(),
            context.string_table,
        ),
        UnknownTypeNameSite::NamespaceMember => {
            closest_name_suggestion(name_str, diagnostic.string_ids(), context.string_table)
        }
    };
    if let Some(suggested) = suggested {
        message.push_str(&format!(" Did you mean '{suggested}'?"));
    }
    RenderedPayload {
        message,
        guidance: Vec::new(),
    }
}

pub(crate) fn render_unknown_name(
    _diagnostic: &DiagnosticView<'_>,
    facts: &UnknownNameView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: namespace_misuse_message(
            facts.name,
            facts.expected,
            facts.found,
            context.string_table,
        ),
        guidance: Vec::new(),
    }
}

pub(crate) fn render_value_used_as_type(
    _diagnostic: &DiagnosticView<'_>,
    facts: &ValueUsedAsTypeView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: namespace_misuse_message(
            facts.name,
            facts.expected,
            facts.found,
            context.string_table,
        ),
        guidance: Vec::new(),
    }
}

pub(crate) fn render_type_used_as_value(
    _diagnostic: &DiagnosticView<'_>,
    facts: &TypeUsedAsValueView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let name = context.string_table.resolve(facts.name);
    match facts.reason {
        TypeUsedAsValueReason::GenericStructApplication => RenderedPayload {
            message: format!(
                "`{name} of ...` is a type annotation, not a value expression. Construct the value with `{name}(...)` and provide a concrete receiving type when inference needs it."
            ),
            guidance: Vec::new(),
        },
        TypeUsedAsValueReason::GenericChoiceApplication => RenderedPayload {
            message: format!(
                "`{name} of ...` is a type annotation, not a value expression. Construct one of the `{name}` variants instead and provide a concrete receiving type when inference needs it."
            ),
            guidance: Vec::new(),
        },
        TypeUsedAsValueReason::BareTypeName => RenderedPayload {
            message: namespace_misuse_message(
                facts.name,
                facts.expected,
                facts.found,
                context.string_table,
            ),
            guidance: Vec::new(),
        },
    }
}
