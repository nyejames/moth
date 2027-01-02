//! Diagnostic payload prose shared by the output views.
//!
//! This file groups family renderers alongside the other family-specific render modules;
//! the schema row dispatches to them through `DiagnosticSubject`.

use super::subject::DiagnosticSubject;
use super::*;
use crate::builder_surface::SourceFileKind;
use crate::compiler_frontend::builtins::casts::targets::{
    BuiltinCastFallibility, BuiltinCastTarget,
};
use crate::compiler_frontend::builtins::casts::traits::{
    builtin_cast_trait_metadata, core_cast_trait_for_target_and_fallibility,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data::InvalidValueReceiverView;
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api::{
    CaseConflictingPublicExportRouteView, DuplicatePublicExportView, DuplicateTraitRequirementView,
    GenericBoundPrivateSurfaceLeakView, InvalidTraitConformanceNames, InvalidTraitConformanceShape,
    InvalidTraitConformanceView, InvalidTraitKeywordUsageView, PrivateTypeInExportedApiView,
    TraitNameUsedAsTypeView, TraitPrivateSurfaceLeakView, UnknownTraitView,
    decode_invalid_trait_conformance_names,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::imports::{
    AmbiguousImportTargetView, BareFileImportView, CrossModuleImportNotExportedView,
    DirectSpecialFileImportView, ImportNameCollisionView, MissingModuleRootPublicSurfaceView,
    MissingPackageSymbolView, NotExportedByPublicSurfaceView, NotExportedBySourceFileView,
    RootLocalDeclarationNotVisibleView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::CircularDependencyView;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config::ProjectContextEscapeView;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates::UnescapedImplicitTemplateCloseView;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::CompilerCapacityExceededView;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::{
    InvalidCharLiteralCode, InvalidCharLiteralView, InvalidCharacterContext, InvalidCharacterView,
    MissingClosingDelimiterView, UnexpectedTrailingCommaView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical::{
    NonUtf8SourceView, SourceSpanCapacityView, UnexpectedEndOfFileView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::{
    EmptyCollectionTypeAmbiguityView, EmptyLiteralProblem, TypeMismatchView,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::DurableLabelMessage;
use crate::compiler_frontend::compiler_messages::diagnostics::view::DiagnosticView;
use crate::compiler_frontend::compiler_messages::{
    DiagnosticCapacityResource, InvalidTraitKeywordUsageReason, ProjectContextEscapeReason,
    PublicGenericOwnerKind, RootLocalDeclarationRole, TypeMismatchContext, ValueReceiverContext,
};
use crate::projects::settings::CONFIG_FILE_NAME;

pub(crate) struct RenderedPayload {
    pub(crate) message: String,
    pub(crate) guidance: Vec<String>,
}

fn invalid_value_receiver_message(
    receiver: ValueReceiverContext,
    target_count: usize,
    produced_count: usize,
) -> String {
    let receiver_name = value_receiver_context_name(receiver);
    format!(
        "Invalid {receiver_name} receiver: expected {target_count} success slot(s), but this expression produces {produced_count}."
    )
}

/// WHAT: renders a value-receiver arity error and its actionable guidance.
/// WHY: the compact facts retain the receiving context and both success-slot counts.
pub(crate) fn render_invalid_value_receiver(
    _diagnostic: &DiagnosticView<'_>,
    view: &InvalidValueReceiverView,
    _context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let guidance = if view.produced_count > 1 {
        "Use a multi-bind with one target per success slot."
    } else {
        "Use an expression that produces the required success values."
    };
    RenderedPayload {
        message: invalid_value_receiver_message(
            view.receiver,
            view.target_count,
            view.produced_count,
        ),
        guidance: vec![guidance.to_owned()],
    }
}

pub(crate) fn render_compiler_capacity_exceeded(
    _diagnostic: &DiagnosticView<'_>,
    facts: &CompilerCapacityExceededView,
    _context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: capacity_message(facts.resource),
        guidance: Vec::new(),
    }
}

pub(crate) fn render_unexpected_trailing_comma(
    _diagnostic: &DiagnosticView<'_>,
    _view: &UnexpectedTrailingCommaView,
    _context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: "Unexpected trailing comma".to_owned(),
        guidance: Vec::new(),
    }
}

pub(crate) fn render_invalid_character(
    _diagnostic: &DiagnosticView<'_>,
    view: &InvalidCharacterView,
    _context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let character = view.character;
    let message = match view.context {
        InvalidCharacterContext::Ordinary => format!("Invalid character: '{character}'"),
        InvalidCharacterContext::DirectiveNameStart => {
            format!("Expected a directive name immediately after '{character}'.")
        }
    };
    RenderedPayload {
        message,
        guidance: Vec::new(),
    }
}

pub(crate) fn render_invalid_char_literal(
    _diagnostic: &DiagnosticView<'_>,
    view: &InvalidCharLiteralView,
    _context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let message = match view.reason {
        InvalidCharLiteralCode::Empty => {
            "An empty character literal is invalid. Supply exactly one Unicode scalar."
        }
        InvalidCharLiteralCode::MissingClosingQuote => {
            "Reached the end of the file without a closing single quote. A character literal needs exactly one Unicode scalar between its quotes."
        }
        InvalidCharLiteralCode::UnexpectedScalar => {
            "Expected a closing single quote here. A character literal can contain only one Unicode scalar."
        }
        InvalidCharLiteralCode::UnsupportedEscape => {
            // The scanner only constructs this reason with the offending scalar.
            let escaped = view
                .escaped
                .expect("unsupported character escape has an escaped scalar");
            // Keep invisible characters and the terse field delimiter unambiguous.
            let message = if escaped.is_ascii_graphic() && escaped != '|' {
                format!("Unsupported character escape '\\{escaped}'.")
            } else {
                format!(
                    "Unsupported character escape: backslash followed by U+{:04X}.",
                    u32::from(escaped)
                )
            };
            return RenderedPayload {
                message,
                guidance: vec![r"Character literals accept \\, \', \n, \r and \t.".to_owned()],
            };
        }
        InvalidCharLiteralCode::TrailingBackslash => {
            "Expected an escape character after the backslash."
        }
        InvalidCharLiteralCode::PhysicalNewline => {
            r"A character literal cannot contain a physical line break. Use '\n' or '\r'."
        }
        InvalidCharLiteralCode::EscapedPhysicalNewline => {
            r"A backslash can't continue a character literal across a line break. Use '\n' or '\r'."
        }
        InvalidCharLiteralCode::MissingClosingQuoteBeforeLineBreak => {
            "Expected a closing single quote before the line break."
        }
    };
    RenderedPayload {
        message: message.to_owned(),
        guidance: Vec::new(),
    }
}

pub(crate) fn render_missing_closing_delimiter(
    _diagnostic: &DiagnosticView<'_>,
    view: &MissingClosingDelimiterView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: format!(
            "Missing closing delimiter '{}'",
            context.string_table.resolve(view.expected_delimiter)
        ),
        guidance: Vec::new(),
    }
}

/// WHAT: renders a type mismatch from its compact facts.
/// WHY: type spellings come from the owning site's captured snapshot; unresolved roots retain
/// their stable `TypeId(N)` spelling.
pub(crate) fn render_type_mismatch(
    diagnostic: &DiagnosticView<'_>,
    facts: &TypeMismatchView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let expected = diagnostic.types().display_for_render(
        facts.expected,
        context.string_table,
        context.path_table(),
    );
    let found = diagnostic.types().display_for_render(
        facts.found,
        context.string_table,
        context.path_table(),
    );
    let with_origin = |display: String, type_id| match diagnostic.types().anonymous_origin(type_id)
    {
        Some(origin) => format!("{display} from {origin}"),
        None => display,
    };
    let expected = with_origin(expected, facts.expected);
    let found = with_origin(found, facts.found);
    RenderedPayload {
        message: type_mismatch_message(facts.context, &expected, &found),
        guidance: type_mismatch_guidance(facts.context, &expected, &found),
    }
}

fn type_mismatch_message(
    mismatch_context: TypeMismatchContext,
    expected: &str,
    found: &str,
) -> String {
    format!(
        "Type mismatch in {}: expected {}, found {}",
        type_mismatch_context_name(mismatch_context),
        expected,
        found
    )
}

fn type_mismatch_guidance(
    mismatch_context: TypeMismatchContext,
    expected: &str,
    found: &str,
) -> Vec<String> {
    let mut guidance = vec![format!("Expected: {expected}"), format!("Found: {found}")];
    if mismatch_context.is_catch_recovery() {
        guidance.push("Each `then` value must match the corresponding success slot.".to_owned());
    }
    guidance
}

/// WHAT: guarantees every terse record carries a non-empty message.
/// WHY: rows without message facts render empty prose, so the title supplies context.
pub(crate) fn terse_diagnostic_message(
    subject: &DiagnosticSubject<'_>,
    context: DiagnosticRenderContext<'_>,
) -> String {
    let rendered = subject.payload(context);
    if rendered.message.is_empty() {
        subject.title().to_owned()
    } else {
        rendered.message
    }
}

fn unknown_trait_message(name: StringId, string_table: &dyn StringTableResolver) -> String {
    format!("Unknown trait '{}'.", string_table.resolve(name))
}

pub(crate) fn render_unknown_trait(
    _diagnostic: &DiagnosticView<'_>,
    facts: &UnknownTraitView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: unknown_trait_message(facts.name, context.string_table),
        guidance: Vec::new(),
    }
}

fn duplicate_trait_requirement_message(
    trait_name: StringId,
    requirement_name: StringId,
    string_table: &dyn StringTableResolver,
) -> String {
    format!(
        "Trait '{}' declares duplicate requirement '{}'. Trait requirements cannot be overloaded in v1.",
        string_table.resolve(trait_name),
        string_table.resolve(requirement_name)
    )
}

pub(crate) fn render_duplicate_trait_requirement(
    _diagnostic: &DiagnosticView<'_>,
    facts: &DuplicateTraitRequirementView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: duplicate_trait_requirement_message(
            facts.trait_name,
            facts.requirement_name,
            context.string_table,
        ),
        guidance: Vec::new(),
    }
}

fn trait_private_surface_leak_message(
    trait_name: StringId,
    surface_type: &str,
    string_table: &dyn StringTableResolver,
) -> String {
    format!(
        "Exported trait '{}' exposes private type {} in its requirement surface.",
        string_table.resolve(trait_name),
        surface_type
    )
}

/// WHAT: renders a trait surface leak from its trait name and type display.
/// WHY: compaction stores a `TypeDisplayId`, not a raw `TypeId`.
pub(crate) fn render_trait_private_surface_leak(
    diagnostic: &DiagnosticView<'_>,
    facts: &TraitPrivateSurfaceLeakView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let surface_type = diagnostic.types().display_for_render(
        facts.surface_type,
        context.string_table,
        context.path_table(),
    );
    RenderedPayload {
        message: trait_private_surface_leak_message(
            facts.trait_name,
            &surface_type,
            context.string_table,
        ),
        guidance: Vec::new(),
    }
}
fn circular_dependency_message(path: PathId, context: DiagnosticRenderContext<'_>) -> String {
    format!(
        "Circular dependency at '{}'",
        context.render_declaration_path(path)
    )
}

pub(crate) fn render_circular_dependency(
    _diagnostic: &DiagnosticView<'_>,
    facts: &CircularDependencyView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: circular_dependency_message(facts.path, context),
        guidance: Vec::new(),
    }
}

fn non_utf8_source_message(path: PathId, context: DiagnosticRenderContext<'_>) -> String {
    format!("Source '{}' is not valid UTF-8", context.render_path(path))
}

/// WHAT: names the interned source path that failed UTF-8 decoding.
/// WHY: a title-only row cannot tell two invalid files apart.
pub(crate) fn render_non_utf8_source(
    _diagnostic: &DiagnosticView<'_>,
    facts: &NonUtf8SourceView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: non_utf8_source_message(facts.path, context),
        guidance: Vec::new(),
    }
}
fn source_span_capacity_message(
    start: u32,
    length: u32,
    resource: SourceSpanCapacityResource,
    path: Option<&str>,
) -> String {
    match resource {
        SourceSpanCapacityResource::ExtendedSpan => format!(
            "This source needs an exact span at byte offset {start} with length {length}, but its \
             extended span table cannot hold another long or late range."
        ),
        SourceSpanCapacityResource::LogicalPath => format!(
            "This project needs more than {length} logical path entries in its compact path \
             identity table; the four-byte path table cannot address another entry."
        ),
        SourceSpanCapacityResource::SourceIdentity => format!(
            "This project needs more than {length} source files in its compact source identity \
             table; the four-byte identity table cannot address another source."
        ),
        SourceSpanCapacityResource::PathSyntax => format!(
            "This source contains more than {length} authored path syntax rows; the compact \
             source-owned path table cannot address another row."
        ),
        SourceSpanCapacityResource::NumericLiteral => format!(
            "This source contains more than {length} retained numeric literals; the compact \
             numeric side store cannot address another row."
        ),
        SourceSpanCapacityResource::Token => format!(
            "This source contains more than {length} tokens; the compact \
             source-owned token store cannot address another token."
        ),
        SourceSpanCapacityResource::SourceSnapshot => match path {
            Some(path) => format!(
                "Source '{path}' is at least {length} bytes; a source must be shorter than {length} bytes \
                 so u32 offsets can address it."
            ),
            None => format!(
                "This source is at least {length} bytes; a source must be shorter than {length} bytes \
                 so u32 offsets can address it."
            ),
        },
    }
}

/// WHAT: renders source-span capacity facts without widening the durable record.
/// WHY: the rejected range and exhausted resource are the message facts that
/// `source_span_capacity_message` takes.
pub(crate) fn render_source_span_capacity(
    _diagnostic: &DiagnosticView<'_>,
    facts: &SourceSpanCapacityView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let start = u32::try_from(facts.start)
        .expect("stored source-span capacity starts originated as u32 values");
    let length = u32::try_from(facts.length)
        .expect("stored source-span capacity lengths originated as u32 values");
    let path = facts.path.map(|id| context.render_path(id));
    RenderedPayload {
        message: source_span_capacity_message(start, length, facts.resource, path.as_deref()),
        guidance: Vec::new(),
    }
}

fn unexpected_end_of_file_message(
    expected_delimiter: Option<StringId>,
    string_table: &dyn StringTableResolver,
) -> String {
    if let Some(expected_delimiter) = expected_delimiter {
        format!(
            "Unexpected end of file, expected '{}'",
            string_table.resolve(expected_delimiter)
        )
    } else {
        "Unexpected end of file".to_owned()
    }
}

pub(crate) fn render_unexpected_end_of_file(
    _diagnostic: &DiagnosticView<'_>,
    facts: &UnexpectedEndOfFileView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: unexpected_end_of_file_message(facts.expected_delimiter, context.string_table),
        guidance: Vec::new(),
    }
}

fn capacity_message(resource: CapacityResource) -> String {
    match resource {
        CapacityResource::Hir(resource) => hir_capacity_message(resource),
        CapacityResource::Ast(resource) => ast_capacity_message(resource),
        CapacityResource::CustomTypeNesting => "This inline field exceeds the compiler's nesting capacity for Custom Types. Extract a named type.".into(),
        CapacityResource::GeneratedSpecialization => {
            "This call exceeds the compiler's capacity for concrete generic specialisation. Reduce the number or size of the concrete types requested.".into()
        }
        CapacityResource::PathNodes => {
            "This source exceeds the compiler's capacity for path nodes.".into()
        }
        CapacityResource::Store(resource) => store_capacity_message(resource),
    }
}

fn hir_capacity_message(resource: HirCapacityResource) -> String {
    let resource_name = match resource {
        HirCapacityResource::ExpressionRows => "expression rows",
        HirCapacityResource::ValueEdges => "value edges",
        HirCapacityResource::StructFields => "struct fields",
        HirCapacityResource::VariantFields => "variant fields",
        HirCapacityResource::MapEntries => "map entries",
        HirCapacityResource::StringPieces => "string pieces",
        HirCapacityResource::PlaceProjections => "place projections",
    };
    format!("This source exceeds the compiler's capacity for HIR {resource_name}.")
}

fn store_capacity_message(resource: DiagnosticCapacityResource) -> String {
    let resource_name = match resource {
        DiagnosticCapacityResource::Records => "records",
        DiagnosticCapacityResource::Extras => "extra data rows",
        DiagnosticCapacityResource::Labels => "secondary labels",
        DiagnosticCapacityResource::LabelData => "label data rows",
        DiagnosticCapacityResource::StringIds => "string id lists",
        DiagnosticCapacityResource::Substitutions => "generic substitution rows",
        DiagnosticCapacityResource::ForeignSites => "foreign diagnostic sites",
        DiagnosticCapacityResource::IdentityContexts => "identity contexts",
        DiagnosticCapacityResource::FactValue => "fact values",
        DiagnosticCapacityResource::TypeDisplays => "type displays",
    };
    format!("This source exceeds the compiler's capacity for diagnostic {resource_name}.")
}

fn ast_capacity_message(resource: AstCapacityResource) -> String {
    match resource {
        AstCapacityResource::ExpressionRows => {
            "This source exceeds the compiler's capacity for AST expression rows.".into()
        }
        AstCapacityResource::ExpressionSideEntries => {
            "This source exceeds the compiler's capacity for AST expression side entries.".into()
        }
        AstCapacityResource::ConstValues => {
            "This source exceeds the compiler's capacity for constant values.".into()
        }
        AstCapacityResource::ChoiceTags => {
            "This source exceeds the compiler's capacity for choice variant tags.".into()
        }
        AstCapacityResource::OrderedDecisionDepth => {
            "This case exceeds the compiler's nesting capacity for ordered decisions. Split the decision into smaller functions.".into()
        }
        AstCapacityResource::GroupDistances => {
            "This source exceeds the compiler's capacity for expression group distances.".into()
        }
    }
}

fn source_kind_name(source_kind: SourceFileKind) -> &'static str {
    match source_kind {
        SourceFileKind::Moth => "Moth `.moth` source",
        SourceFileKind::MothTemplate => "Moth template `.mtf` source",
        SourceFileKind::PlainMarkdown => "plain Markdown `.md` source",
    }
}

/// WHAT: renders the implicit-template-close diagnostic from its compact source-kind fact.
/// WHY: the source kind is the only message fact; the guidance is fixed text.
pub(crate) fn render_unescaped_implicit_template_close(
    _diagnostic: &DiagnosticView<'_>,
    facts: &UnescapedImplicitTemplateCloseView,
    _context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: format!(
            "{} starts inside an implicit template body, so an unescaped `]` would close a template that is not written in the source file.",
            source_kind_name(facts.source_kind)
        ),
        guidance: vec![
            "Insert a literal closing bracket through a nested string expression such as `[\"]\"]`."
                .to_owned(),
        ],
    }
}

fn project_context_escape_message(reason: ProjectContextEscapeReason) -> String {
    match reason {
        ProjectContextEscapeReason::ExportedDeclaration => {
            "ProjectContext-dependent declaration cannot be exported through a package facade."
                .to_owned()
        }
        ProjectContextEscapeReason::ReachableExecutable => {
            "ProjectContext-dependent executable function cannot be reached through a package facade."
                .to_owned()
        }
    }
}
pub(crate) fn render_project_context_escape(
    _diagnostic: &DiagnosticView<'_>,
    facts: &ProjectContextEscapeView,
    _context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: project_context_escape_message(facts.reason),
        guidance: Vec::new(),
    }
}

fn invalid_trait_conformance_message(
    shape: &InvalidTraitConformanceShape<TypeDisplayId>,
    names: InvalidTraitConformanceNames,
    applied: Option<TypeDisplayId>,
    types: &TypeDisplaySnapshot,
    context: DiagnosticRenderContext<'_>,
) -> String {
    use InvalidTraitConformanceShape as Shape;
    let string_table = context.string_table;
    let applied = applied.map(|id| diagnostic_type_display_name(types, id, context));
    let target = applied
        .as_deref()
        .unwrap_or_else(|| string_table.resolve(names.target_name));
    let trait_text = names
        .trait_name
        .map(|name| format!(" to '{}'", string_table.resolve(name)))
        .unwrap_or_default();
    let requirement = string_table.resolve(names.requirement_name);
    match shape {
        Shape::MissingMethod => format!(
            "'{target}' cannot conform{trait_text} because runtime receiver method '{}' is missing.",
            requirement
        ),
        Shape::MethodInsteadOfField { receiver_type } => format!(
            "'{}' cannot conform{trait_text} because '{requirement}' is a receiver method, but the trait requires a common field.",
            diagnostic_type_display_name(types, *receiver_type, context)
        ),
        Shape::FieldInsteadOfMethod { receiver_type } => format!(
            "'{}' cannot conform{trait_text} because '{requirement}' is a common field, but the trait requires a runtime receiver method.",
            diagnostic_type_display_name(types, *receiver_type, context)
        ),
        Shape::FieldTypeMismatch {
            receiver_type,
            expected_type,
            found_type,
        } => format!(
            "'{}' cannot conform{trait_text} because common field '{requirement}' has type {}, expected {}.",
            diagnostic_type_display_name(types, *receiver_type, context),
            diagnostic_type_display_name(types, *found_type, context),
            diagnostic_type_display_name(types, *expected_type, context)
        ),
        Shape::ReceiverMutabilityMismatch => format!(
            "'{target}' cannot conform{trait_text} because receiver mutability for '{}' does not match the trait requirement.",
            requirement
        ),
        Shape::ParameterCountMismatch { expected, found } => format!(
            "'{target}' cannot conform{trait_text} because '{}' expects {expected} non-receiver parameter(s) but the method has {found}.",
            requirement
        ),
        Shape::ParameterModeMismatch { parameter_index } => format!(
            "'{target}' cannot conform{trait_text} because parameter {parameter_index} of '{}' has a different value mode.",
            requirement
        ),
        Shape::CallbackAccessMismatch { parameter_index } => format!(
            "'{target}' cannot conform{trait_text} because the callback in parameter {parameter_index} of '{}' disagrees about which inputs are `~`. Give each input the same access in both signatures.",
            requirement
        ),
        Shape::CallbackGuaranteeMismatch { parameter_index } => format!(
            "'{target}' cannot conform{trait_text} because the callback in parameter {parameter_index} of '{}' has different guarantees. The method must accept every callback that the requirement accepts.",
            requirement
        ),
        Shape::ParameterTypeMismatch {
            parameter_index,
            expected_type,
            found_type,
        } => format!(
            "'{target}' cannot conform{trait_text} because parameter {parameter_index} of '{}' has type {}, expected {}.",
            requirement,
            diagnostic_type_display_name(types, *found_type, context),
            diagnostic_type_display_name(types, *expected_type, context)
        ),
        Shape::ReturnCountMismatch { expected, found } => format!(
            "'{target}' cannot conform{trait_text} because '{}' expects {expected} return slot(s) but the method has {found}.",
            requirement
        ),
        Shape::ReturnTypeMismatch {
            return_index,
            expected_type,
            found_type,
        } => format!(
            "'{target}' cannot conform{trait_text} because return {return_index} of '{}' has type {}, expected {}.",
            requirement,
            diagnostic_type_display_name(types, *found_type, context),
            diagnostic_type_display_name(types, *expected_type, context)
        ),
        Shape::ReturnChannelMismatch { return_index } => format!(
            "'{target}' cannot conform{trait_text} because return {return_index} of '{}' uses a different return channel.",
            requirement
        ),
        Shape::ReturnContractMismatch => format!(
            "'{target}' cannot conform{trait_text} because the return contract of '{}' differs from the requirement; a `-> !` contract and an ordinary return contract never match.",
            requirement
        ),
        Shape::InferredFailureInInfallibleCast { .. } => {
            unreachable!("the conversion effect reason has no conformance names")
        }
    }
}

/// WHAT: renders trait conformance facts from the compact reason shape and its ordered names.
/// WHY: the shared message helper is the single owner of the prose for each conformance reason.
pub(crate) fn render_invalid_trait_conformance(
    diagnostic: &DiagnosticView<'_>,
    facts: &InvalidTraitConformanceView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    if let InvalidTraitConformanceShape::InferredFailureInInfallibleCast {
        receiver_type,
        target,
    } = facts.shape
    {
        let receiver = diagnostic_type_display_name(diagnostic.types(), receiver_type, context);
        return infallible_conversion_failure_payload(&receiver, target);
    }

    let names = decode_invalid_trait_conformance_names(diagnostic.string_ids())
        .expect("trait-conformance shape code and StringIds agree");
    // A builtin has no nominal declaration. Its demand identifies the generic
    // parameter and the same substitution the source label shows.
    let applied = match diagnostic.primary_label_message() {
        Some(DurableLabelMessage::GenericInstantiationSubstitutions(values)) => values
            .iter()
            .find(|value| value.parameter == names.target_name)
            .map(|value| value.concrete),
        _ => None,
    };
    RenderedPayload {
        message: invalid_trait_conformance_message(
            &facts.shape,
            names,
            applied,
            diagnostic.types(),
            context,
        ),
        guidance: Vec::new(),
    }
}

fn infallible_conversion_failure_payload(
    receiver: &str,
    target: BuiltinCastTarget,
) -> RenderedPayload {
    let method_name = |fallibility| {
        let method = core_cast_trait_for_target_and_fallibility(target, fallibility)
            .expect("conversion effect reason carries a source conversion target");
        builtin_cast_trait_metadata(method).requirement_name
    };
    let infallible = method_name(BuiltinCastFallibility::Infallible);
    let fallible = method_name(BuiltinCastFallibility::Fallible);
    let target = cast_conversion_target_name(target);
    RenderedPayload {
        message: format!(
            "{receiver}.{infallible} can fail, but conversion to {target} must always succeed"
        ),
        guidance: vec![format!(
            "Handle the failure locally with `catch`, or replace the method with `{fallible}` returning `{target}, Error!`."
        )],
    }
}

fn invalid_trait_keyword_usage_message(reason: InvalidTraitKeywordUsageReason) -> &'static str {
    match reason {
        InvalidTraitKeywordUsageReason::MustOutsideTraitSyntax => {
            "Keyword 'must' cannot be used here. Use it to introduce an execution constraint on a function or statement."
        }
        InvalidTraitKeywordUsageReason::ThisOutsideTraitSyntax => {
            "Keyword 'This' is trait-local syntax and cannot be used here."
        }
    }
}
pub(crate) fn render_invalid_trait_keyword_usage(
    _diagnostic: &DiagnosticView<'_>,
    view: &InvalidTraitKeywordUsageView,
    _context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: invalid_trait_keyword_usage_message(view.reason).to_owned(),
        guidance: Vec::new(),
    }
}

fn generic_bound_private_surface_leak_message(
    owner_kind: PublicGenericOwnerKind,
    owner_name: StringId,
    trait_name: StringId,
    context: DiagnosticRenderContext<'_>,
) -> String {
    let (owner_label, kept_private) = match owner_kind {
        PublicGenericOwnerKind::Function => ("function", "the function"),
        PublicGenericOwnerKind::ReceiverMethod => ("receiver method", "the receiver type"),
        PublicGenericOwnerKind::Custom => ("Custom Type", "the Custom Type"),
    };
    format!(
        "Public generic {} '{}' exposes private trait bound '{}'. Make the trait public in the module that declares it, or keep {} private.",
        owner_label,
        context.string_table.resolve(owner_name),
        context.string_table.resolve(trait_name),
        kept_private
    )
}

pub(crate) fn render_generic_bound_private_surface_leak(
    _diagnostic: &DiagnosticView<'_>,
    view: &GenericBoundPrivateSurfaceLeakView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: generic_bound_private_surface_leak_message(
            view.owner_kind,
            view.owner_name,
            view.trait_name,
            context,
        ),
        guidance: Vec::new(),
    }
}

fn trait_name_used_as_type_message(
    trait_name: StringId,
    context: DiagnosticRenderContext<'_>,
) -> String {
    let trait_text = context.string_table.resolve(trait_name);
    format!(
        "Trait '{trait_text}' is a static contract and cannot be used as a value type. Declare `Item = {trait_text}` and repeat `Item` to link inputs and results. If the function chooses the result, use a concrete type or declared variants."
    )
}
pub(crate) fn render_trait_name_used_as_type(
    _diagnostic: &DiagnosticView<'_>,
    view: &TraitNameUsedAsTypeView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: trait_name_used_as_type_message(view.trait_name, context),
        guidance: Vec::new(),
    }
}

fn duplicate_public_export_message(name: StringId, context: DiagnosticRenderContext<'_>) -> String {
    format!(
        "Duplicate public export '{}' in the same public export route. Each exported name must be unique within its route.",
        context.string_table.resolve(name)
    )
}

pub(crate) fn render_duplicate_public_export(
    _diagnostic: &DiagnosticView<'_>,
    view: &DuplicatePublicExportView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: duplicate_public_export_message(view.name, context),
        guidance: Vec::new(),
    }
}

fn case_conflicting_public_export_route_message(
    route: PathId,
    previous_route: PathId,
    context: DiagnosticRenderContext<'_>,
) -> String {
    format!(
        "Public export route '@{}' differs from '@{}' only by ASCII case. Routes under one facade must be unambiguous.",
        context.render_path(route),
        context.render_path(previous_route)
    )
}

/// WHAT: renders the case-only route conflict from both route operand path facts.
/// WHY: the authored spellings are the only evidence that distinguishes the two claims.
pub(crate) fn render_case_conflicting_public_export_route(
    _diagnostic: &DiagnosticView<'_>,
    view: &CaseConflictingPublicExportRouteView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: case_conflicting_public_export_route_message(
            view.route,
            view.previous_route,
            context,
        ),
        guidance: Vec::new(),
    }
}

fn private_type_in_exported_api_message(exported_name: &str, private_type: &str) -> String {
    format!(
        "Exported declaration '{}' exposes private type {}. Export that type through the same public surface or hide it behind a public wrapper.",
        exported_name, private_type
    )
}

/// WHAT: renders an exported-API visibility leak from its name and type facts.
/// WHY: the diagnostic type snapshot spells the type after the live type environment is gone.
pub(crate) fn render_private_type_in_exported_api(
    diagnostic: &DiagnosticView<'_>,
    view: &PrivateTypeInExportedApiView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let private_type = diagnostic.types().display_for_render(
        view.private_type,
        context.string_table,
        context.path_table(),
    );
    let exported_name = context.string_table.resolve(view.exported_name);
    RenderedPayload {
        message: private_type_in_exported_api_message(exported_name, &private_type),
        guidance: Vec::new(),
    }
}

fn missing_package_symbol_message(
    symbol: StringId,
    package_path: StringId,
    context: DiagnosticRenderContext<'_>,
) -> String {
    format!(
        "Cannot bind '{}' from package '{}': symbol not found.",
        context.string_table.resolve(symbol),
        context.string_table.resolve(package_path)
    )
}

/// Renders a missing package symbol from its compact string facts and direct-export candidates.
pub(crate) fn render_missing_package_symbol(
    diagnostic: &DiagnosticView<'_>,
    view: &MissingPackageSymbolView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let mut message = missing_package_symbol_message(view.symbol, view.package_path, context);
    let symbol = context.string_table.resolve(view.symbol);
    if let Some(suggested) =
        closest_name_suggestion(symbol, diagnostic.string_ids(), context.string_table)
    {
        message.push_str(&format!(" Did you mean '{suggested}'?"));
    }
    RenderedPayload {
        message,
        guidance: Vec::new(),
    }
}

fn cross_module_import_not_exported_message(
    symbol_path: PathId,
    context: DiagnosticRenderContext<'_>,
) -> String {
    format!(
        "Cannot bind '{}' because it is not exported by the target module's public surface.",
        context.render_declaration_path(symbol_path)
    )
}

pub(crate) fn render_cross_module_import_not_exported(
    _diagnostic: &DiagnosticView<'_>,
    view: &CrossModuleImportNotExportedView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: cross_module_import_not_exported_message(view.symbol_path, context),
        guidance: Vec::new(),
    }
}

fn not_exported_by_source_file_message(
    symbol_path: PathId,
    context: DiagnosticRenderContext<'_>,
) -> String {
    format!(
        "Cannot bind '{}' because it is not exported.",
        context.render_path(symbol_path)
    )
}

pub(crate) fn render_not_exported_by_source_file(
    _diagnostic: &DiagnosticView<'_>,
    view: &NotExportedBySourceFileView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: not_exported_by_source_file_message(view.symbol_path, context),
        guidance: Vec::new(),
    }
}

/// The root-file description named by a root-local declaration diagnostic.
fn root_local_declaration_role_text(role: RootLocalDeclarationRole) -> &'static str {
    match role {
        RootLocalDeclarationRole::NormalFacade => "the normal facade root file",
        RootLocalDeclarationRole::SupportFacade => "the support facade root file",
        RootLocalDeclarationRole::EntryRoot => "the entry root file",
    }
}

/// Renders a cross-file read of a root-local declaration from its path, role and root-file facts.
///
/// WHAT: the message names the actual authored root file rather than only a role spelling. A
///       symlinked or case-variant root therefore stays accurate, and a
///       namespace binding that passes the root file path as its symbol path still reads
///       correctly because the message states where declarations are visible, not where the
///       selected path was authored.
pub(crate) fn render_root_local_declaration_not_visible(
    _diagnostic: &DiagnosticView<'_>,
    view: &RootLocalDeclarationNotVisibleView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let symbol_path = context.render_declaration_path(view.symbol_path);
    let root_role = root_local_declaration_role_text(view.root_role);
    let root_file = context.render_path(view.root_file);
    RenderedPayload {
        message: format!(
            "Cannot bind '{symbol_path}' because root-local declarations are visible only inside {root_role} '{root_file}' itself. Another root file or an ordinary helper cannot read them; move shared implementation into an ordinary helper file."
        ),
        guidance: Vec::new(),
    }
}

fn not_exported_by_public_surface_message(
    requested_path: PathId,
    public_surface_name: StringId,
    public_surface_type: crate::compiler_frontend::compiler_messages::ImportPublicSurfaceType,
    context: DiagnosticRenderContext<'_>,
) -> String {
    let path_text = context.render_path(requested_path);
    let public_surface_name = context.string_table.resolve(public_surface_name);
    match public_surface_type {
        crate::compiler_frontend::compiler_messages::ImportPublicSurfaceType::SourcePackage => {
            format!(
                "Cannot bind '{path_text}' from source-backed package '@{public_surface_name}' because it is not exported by the package public surface."
            )
        }
        crate::compiler_frontend::compiler_messages::ImportPublicSurfaceType::ModuleRoot => {
            format!(
                "Cannot bind '{path_text}' from module '{public_surface_name}' because it is not exported by the module's public surface."
            )
        }
    }
}

pub(crate) fn render_not_exported_by_public_surface(
    _diagnostic: &DiagnosticView<'_>,
    view: &NotExportedByPublicSurfaceView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: not_exported_by_public_surface_message(
            view.requested_path,
            view.public_surface_name,
            view.public_surface_type,
            context,
        ),
        guidance: Vec::new(),
    }
}

fn missing_module_root_public_surface_message(
    symbol_path: PathId,
    context: DiagnosticRenderContext<'_>,
) -> String {
    format!(
        "Cannot bind '{}' because the target module has no public export surface. Depend on a concrete file from inside the same module, or add `$export` to declarations or direct-selection dependency clauses in the module's `@mod.moth` or `@package.moth` facade.",
        context.render_declaration_path(symbol_path)
    )
}

pub(crate) fn render_missing_module_root_public_surface(
    _diagnostic: &DiagnosticView<'_>,
    view: &MissingModuleRootPublicSurfaceView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: missing_module_root_public_surface_message(view.symbol_path, context),
        guidance: Vec::new(),
    }
}

fn import_name_collision_message(name: StringId, context: DiagnosticRenderContext<'_>) -> String {
    format!(
        "Dependency binding name collision: '{}' is already visible in this file.",
        context.string_table.resolve(name)
    )
}

pub(crate) fn render_import_name_collision(
    _diagnostic: &DiagnosticView<'_>,
    view: &ImportNameCollisionView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: import_name_collision_message(view.name, context),
        guidance: Vec::new(),
    }
}
fn ambiguous_import_target_message(path: PathId, context: DiagnosticRenderContext<'_>) -> String {
    format!(
        "Ambiguous dependency target '{}'. Use a more specific path.",
        context.render_path(path)
    )
}

pub(crate) fn render_ambiguous_import_target(
    _diagnostic: &DiagnosticView<'_>,
    view: &AmbiguousImportTargetView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: ambiguous_import_target_message(view.path, context),
        guidance: Vec::new(),
    }
}

pub(crate) fn render_direct_special_file_import(
    _diagnostic: &DiagnosticView<'_>,
    view: &DirectSpecialFileImportView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    // This family covers the reserved config source, which may be reached through an alias.
    let path = context.render_path(view.path);
    RenderedPayload {
        message: format!(
            "Cannot depend directly on '{CONFIG_FILE_NAME}' via '{path}'. `{CONFIG_FILE_NAME}` is a build-only source and is not importable."
        ),
        guidance: Vec::new(),
    }
}
fn bare_file_import_message(path: PathId, context: DiagnosticRenderContext<'_>) -> String {
    format!(
        "Bare file dependency clauses are not supported; select an exported symbol from the file '{}'.",
        context.render_path(path)
    )
}

pub(crate) fn render_bare_file_import(
    _diagnostic: &DiagnosticView<'_>,
    view: &BareFileImportView,
    context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: bare_file_import_message(view.path, context),
        guidance: Vec::new(),
    }
}

/// WHAT: renders a family that carries no message text.
/// WHY: an empty message leaves the descriptor title as the only text.
pub(crate) fn render_title_only<V>(
    _diagnostic: &DiagnosticView<'_>,
    _view: &V,
    _context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    RenderedPayload {
        message: String::new(),
        guidance: Vec::new(),
    }
}

pub(crate) fn render_empty_collection_type_ambiguity(
    _diagnostic: &DiagnosticView<'_>,
    view: &EmptyCollectionTypeAmbiguityView,
    _context: DiagnosticRenderContext<'_>,
) -> RenderedPayload {
    let message = match view.problem {
        EmptyLiteralProblem::ExpectedMap => "Expected a map, found an empty sequence `[]`. Use `[->]` for an empty map.",
        EmptyLiteralProblem::ExpectedSequence => "Expected a sequence, found an empty map `[->]`. Use `[]` for an empty sequence.",
        EmptyLiteralProblem::ExpectedFixedSequence => "Expected a fixed sequence, found an empty map `[->]`. Immutable fixed bindings need a nonempty initializer. Use `[]` for an empty mutable binding or field default.",
        EmptyLiteralProblem::MissingType => return RenderedPayload {
            message: "Cannot infer the type of an empty collection `[]` or map `[->]`. Add an explicit type annotation.".to_owned(),
        guidance: vec![
            "Supply an element type for `[]` (for example `items [I32] = []`) or both key and value types for `[->]` (for example `scores [String -> I32] = [->]`).".to_owned(),
        ],
    },
    };
    RenderedPayload {
        message: message.to_owned(),
        guidance: Vec::new(),
    }
}
