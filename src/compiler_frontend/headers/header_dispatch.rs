//! Header declaration dispatch.
//!
//! WHAT: classifies one top-level declaration by the marker or syntax following its declaration name
//! and builds the concrete `HeaderKind` payload.
//! WHY: declaration-kind parsing is separate from per-file token walking and from dependency sorting.

use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow;
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, InvalidConfigReason, InvalidDeclarationReason, InvalidScopeLayoutReason,
    InvalidStatementPositionReason,
};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::generic_parameters::GenericParameterList;
use crate::compiler_frontend::symbols::string_interning::StringId;

use crate::compiler_frontend::declaration_syntax::DeclarationCursor;
use crate::compiler_frontend::declaration_syntax::choice::parse_choice_shell as parse_choice_header_payload;
use crate::compiler_frontend::declaration_syntax::declaration_shell::{
    DeclarationSyntax, parse_declaration_syntax,
};
use crate::compiler_frontend::declaration_syntax::generic_parameters::parse_generic_parameter_list_after_type_keyword;
use crate::compiler_frontend::declaration_syntax::signature_members::{
    SignatureDependency, SignatureMemberSyntax, is_wrong_callback_closer,
    parse_function_signature_syntax_with_evaluation,
};

use crate::compiler_frontend::declaration_syntax::r#struct::parse_struct_shell;
use crate::compiler_frontend::declaration_syntax::type_syntax::{
    ParsedNamedTypeReference, TypeAnnotationContext, TypeLineBreaks,
    collect_capacity_references_in_parsed_ref, for_each_named_type_in_parsed_ref,
    parse_type_annotation_cursor,
};

use super::trait_headers::{
    conformance_header_path, ensure_trait_name_is_all_caps, incompatibility_header_path,
    parse_specialized_conformance_target, parse_trait_conformance, parse_trait_declaration,
    parse_trait_incompatibility,
};
use crate::compiler_frontend::headers::HeaderParseFailure;
use crate::compiler_frontend::headers::ordering_hints::{
    collect_constant_type_hints, collect_named_type_ordering_hint,
};
use crate::compiler_frontend::headers::types::{
    Header, HeaderBuildContext, HeaderExportMode, HeaderKind, LocalDeclarationOrderingHint,
};
use crate::compiler_frontend::source::{SourceId, SourceSpan};
use crate::compiler_frontend::symbols::identifier_policy::{
    IdentifierNamingKind, ensure_not_keyword_shadow_identifier, naming_warning_for_identifier,
};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerBuilder};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::tokens::{
    SourceTokens, TokenCursor, TokenIndex, TokenRange, TokenRef, TokenTag,
};
use crate::compiler_frontend::traits::syntax::{
    ConformanceTargetKind, ConformanceTargetSyntax, TraitReferenceSyntax,
};
use crate::compiler_frontend::utilities::token_scan::{
    InitializerReference, RetainedDelimiters, skip_balanced_bracket,
};
use rustc_hash::FxHashSet;
use std::collections::HashSet;

/// Two-lane result for header dispatch.
///
/// Typed failure result for header dispatch.
///
/// WHAT: gives declaration dispatch and its local helpers one error boundary that keeps
///       authored-source diagnostics separate from internal compiler-state failures.
/// WHY: delegated declaration parsers carry both lanes, so dispatch can propagate them directly
///      across each delegation step without converting either lane.
type HeaderDispatchResult<T> = Result<T, HeaderParseFailure>;

/// Source position and visibility metadata for one declaration header.
pub(super) struct HeaderDeclarationMetadata {
    pub(super) declaration_span: SourceSpan,
    pub(super) declaration_order: usize,
    pub(super) export_mode: HeaderExportMode,
    /// Authored span of a pending `$config` source modifier, if one attaches to this declaration.
    pub(super) config_input_span: Option<SourceSpan>,
}

fn source_token_at_index<'a>(
    canonical: &'a SourceTokens,
    file_id: SourceId,
    index: usize,
    owner: &'static str,
) -> HeaderDispatchResult<TokenRef<'a>> {
    if canonical.source() != file_id {
        return Err(internal_header_dispatch_error(
            "Header dispatch source token owner does not match its file identity.",
            None,
        )
        .into());
    }
    let position = TokenIndex::try_from_index(index).ok_or_else(|| {
        HeaderParseFailure::Infrastructure(internal_header_dispatch_error(owner, None))
    })?;
    canonical.token(position).map_err(|_| {
        HeaderParseFailure::Infrastructure(internal_header_dispatch_error(owner, None))
    })
}

fn source_tag_at_cursor(
    cursor: &TokenCursor<'_>,
    file_id: SourceId,
) -> HeaderDispatchResult<TokenTag> {
    let current = cursor.current().ok_or_else(|| {
        HeaderParseFailure::Infrastructure(internal_header_dispatch_error(
            "Header dispatch cursor exceeded its source owner.",
            None,
        ))
    })?;
    if current.source() != file_id {
        return Err(internal_header_dispatch_error(
            "Header dispatch source token owner does not match its file identity.",
            Some(current.source_span()),
        )
        .into());
    }
    Ok(current.tag())
}

fn source_next_tag(
    cursor: &TokenCursor<'_>,
    file_id: SourceId,
) -> HeaderDispatchResult<Option<TokenTag>> {
    let canonical = cursor.source_tokens();
    if canonical.source() != file_id {
        return Err(internal_header_dispatch_error(
            "Header dispatch source token owner does not match its file identity.",
            cursor.current().map(|token| token.source_span()),
        )
        .into());
    }
    let next_index = cursor.position().index().checked_add(1).ok_or_else(|| {
        HeaderParseFailure::Infrastructure(internal_header_dispatch_error(
            "Header dispatch follower index overflowed its source range.",
            cursor.current().map(|token| token.source_span()),
        ))
    })?;
    if next_index >= canonical.len() {
        return Ok(None);
    }
    Ok(Some(
        source_token_at_index(
            canonical,
            file_id,
            next_index,
            "Header dispatch follower index exceeded its source owner.",
        )?
        .tag(),
    ))
}

fn set_cursor_position(
    cursor: &mut TokenCursor<'_>,
    position: TokenIndex,
    owner: &'static str,
) -> HeaderDispatchResult<()> {
    cursor.set_position(position).map_err(|error| {
        HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            format!("{owner}: {error:?}",),
        ))
    })
}

fn cursor_span(cursor: &TokenCursor<'_>, fallback: SourceSpan) -> SourceSpan {
    cursor
        .current()
        .map_or(fallback, |token| token.source_span())
}
// Dispatches on the marker or syntax following the declaration name and delegates to kind-specific
// helpers where they exist, or captures body source ranges directly for simpler cases.
//
// Dispatch summary:
//   `{` / `#{`                   → callable head + body range capture
//   `=`  (Assign)                → struct shell
//   `::` (DoubleColon)           → choice/union variants
//   `#`  (Hash)                  → compile-time constant binding
//   `must:` / `must TRAIT`       → trait declaration/conformance
pub(super) fn create_header(
    full_name: PathId,
    cursor: &mut TokenCursor<'_>,
    file_id: SourceId,
    metadata: HeaderDeclarationMetadata,
    context: &mut HeaderBuildContext<'_>,
) -> HeaderDispatchResult<Header> {
    let HeaderDeclarationMetadata {
        declaration_span,
        declaration_order,
        export_mode,
        config_input_span,
    } = metadata;
    let name_span = declaration_span;
    let Some(declaration_name) = context.path_fork.component(full_name) else {
        return Err(internal_header_dispatch_error(
            "Header declaration path is missing its declaration name.",
            Some(name_span),
        )
        .into());
    };
    // Conservative local declaration-ordering hints; binding and Stage 3 resolve them.
    let mut kind: HeaderKind = HeaderKind::StartFunction;
    let mut capacity_references: Vec<InitializerReference> = Vec::new();
    let mut local_ordering_hints: HashSet<LocalDeclarationOrderingHint> = HashSet::new();
    let generic_parameters = parse_optional_generic_parameters(cursor, file_id, context)?;
    let mut current_tag = source_tag_at_cursor(cursor, file_id)?;
    let next_tag = source_next_tag(cursor, file_id)?;
    let mut body_range = empty_token_range(cursor, file_id)?;

    // The independent `#` marker changes evaluation, not the braced callable grammar.
    let mut evaluation = CallableEvaluation::Runtime;
    if current_tag == TokenTag::HASH && next_tag == Some(TokenTag::OPEN_CURLY) {
        cursor.advance();
        current_tag = TokenTag::OPEN_CURLY;
        evaluation = CallableEvaluation::Const;
    }

    if current_tag == TokenTag::OF {
        if !generic_parameters.is_empty() {
            return Err(HeaderParseFailure::Diagnostic(
                names_declarations::invalid_declaration(
                    InvalidDeclarationReason::GenericTraitsUnsupported,
                    Some(declaration_name),
                    Some(name_span),
                ),
            ));
        }

        let mut trait_cursor = *cursor;
        let target =
            parse_specialized_conformance_target(&mut trait_cursor, declaration_name, name_span)?;
        let _ = trait_cursor.advance(); // past must

        let conformance = parse_trait_conformance(&mut trait_cursor, target, context)?;
        let cursor_position = trait_cursor.position();
        set_cursor_position(
            cursor,
            cursor_position,
            "specialized conformance cursor handoff exceeded its source owner",
        )?;
        let conformance_id = conformance_header_path(
            full_name,
            name_span,
            context.path_fork,
            context.string_table,
        )?;
        return Ok(Header {
            kind: HeaderKind::TraitConformance { conformance },
            file_role: context.file_role,
            export_mode,
            local_ordering_hints,
            name_span: Some(name_span),
            source_directives: Vec::new(),
            synthetic_content_payload: None,
            tokens: body_range,
            declaration_path: conformance_id,
            token_sequence: None,
            capacity_references,
        });
    }

    // Check for trait syntax after generic parameters and before token dispatch.
    // WHAT: `must:` begins a trait declaration; `must not` begins an incompatibility
    //      declaration; `must TRAIT` begins a conformance declaration.
    // WHY: trait declarations, conformances, and incompatibility metadata are top-level
    //      declarations that participate in header parsing.
    if current_tag == TokenTag::MUST {
        if !generic_parameters.is_empty() {
            return Err(HeaderParseFailure::Diagnostic(
                names_declarations::invalid_declaration(
                    InvalidDeclarationReason::GenericTraitsUnsupported,
                    Some(declaration_name),
                    Some(name_span),
                ),
            ));
        }

        let peek = next_tag;

        if peek == Some(TokenTag::NOT) {
            ensure_trait_name_is_all_caps(declaration_name, Some(name_span), context.string_table)?;

            // Trait incompatibility declaration: `Name must not TRAIT, TRAIT`
            let mut trait_cursor = *cursor;
            let _ = trait_cursor.advance(); // past must
            let _ = trait_cursor.advance(); // past not
            let subject = TraitReferenceSyntax {
                name: declaration_name,
                span: name_span,
            };
            let incompatibility = parse_trait_incompatibility(
                &mut trait_cursor,
                subject,
                declaration_order,
                context,
            )?;
            let cursor_position = trait_cursor.position();
            set_cursor_position(
                cursor,
                cursor_position,
                "trait incompatibility cursor handoff exceeded its source owner",
            )?;
            kind = HeaderKind::TraitIncompatibility { incompatibility };
        } else if peek == Some(TokenTag::COLON) {
            ensure_trait_name_is_all_caps(declaration_name, Some(name_span), context.string_table)?;

            // Trait declaration: `Name must: requirements ;`
            // `next_tag` already established that `must` is followed by this colon.
            let body_opening_span =
                cursor
                    .peek_next()
                    .map(TokenRef::source_span)
                    .ok_or_else(|| {
                        HeaderParseFailure::Infrastructure(internal_header_dispatch_error(
                            "Trait declaration handoff did not retain its `must:` colon.",
                            Some(name_span),
                        ))
                    })?;
            let mut trait_cursor = *cursor;
            let _ = trait_cursor.advance(); // past must
            let _ = trait_cursor.advance(); // past :

            let declaration = parse_trait_declaration(
                &mut trait_cursor,
                name_span,
                declaration_name,
                body_opening_span,
                declaration_order,
                context,
            )?;
            let cursor_position = trait_cursor.position();
            set_cursor_position(
                cursor,
                cursor_position,
                "trait declaration cursor handoff exceeded its source owner",
            )?;

            // Collect local declaration-ordering hints from requirement signatures.
            for requirement in &declaration.requirements {
                for param in &requirement.signature.parameters {
                    collect_member_type_ordering_hints(
                        param,
                        &generic_parameters,
                        full_name,
                        context,
                        &mut local_ordering_hints,
                        &mut capacity_references,
                    )?;
                }
                for ret in requirement.signature.ordinary_return_slots() {
                    collect_type_ordering_hints(
                        &ret.value.type_annotation,
                        &generic_parameters,
                        full_name,
                        context,
                        &mut local_ordering_hints,
                        &mut capacity_references,
                    )?;
                }
            }

            kind = HeaderKind::Trait { declaration };
        } else {
            // Conformance declaration: `Name must TRAIT, TRAIT`
            let mut trait_cursor = *cursor;
            let _ = trait_cursor.advance(); // past must

            let conformance = parse_trait_conformance(
                &mut trait_cursor,
                ConformanceTargetSyntax {
                    name: declaration_name,
                    kind: ConformanceTargetKind::Named,
                    span: name_span,
                },
                context,
            )?;
            let cursor_position = trait_cursor.position();
            set_cursor_position(
                cursor,
                cursor_position,
                "trait conformance cursor handoff exceeded its source owner",
            )?;

            kind = HeaderKind::TraitConformance { conformance };
        }

        let header_id = match &kind {
            HeaderKind::TraitConformance { .. } => conformance_header_path(
                full_name,
                name_span,
                context.path_fork,
                context.string_table,
            )?,
            HeaderKind::TraitIncompatibility { .. } => incompatibility_header_path(
                full_name,
                name_span,
                context.path_fork,
                context.string_table,
            )?,
            _ => full_name,
        };
        return Ok(Header {
            kind,
            file_role: context.file_role,
            export_mode,
            local_ordering_hints,
            name_span: Some(name_span),
            source_directives: Vec::new(),
            synthetic_content_payload: None,
            tokens: body_range,
            declaration_path: header_id,
            token_sequence: None,
            capacity_references,
        });
    }

    match current_tag {
        TokenTag::OPEN_CURLY => {
            let opening = source_token_at_index(
                cursor.source_tokens(),
                file_id,
                cursor.position().index(),
                "could not read the opening brace of a callable",
            )?;
            ensure_not_keyword_shadow_identifier(
                declaration_name,
                Some(name_span),
                context.string_table,
            )?;
            emit_header_naming_warning(
                context.warnings,
                declaration_name,
                Some(name_span),
                IdentifierNamingKind::ValueLike,
                context.string_table,
            );
            let (signature, cursor_position) = {
                let mut declaration_cursor = DeclarationCursor::new(*cursor);
                let signature = parse_function_signature_syntax_with_evaluation(
                    &mut declaration_cursor,
                    context.warnings,
                    context.string_table,
                    full_name,
                    context.path_fork,
                    evaluation,
                    context.pending_defaults,
                )?;
                let cursor_position = declaration_cursor.canonical_cursor().position();
                (signature, cursor_position)
            };
            set_cursor_position(
                cursor,
                cursor_position,
                "function signature cursor handoff exceeded its source owner",
            )?;

            // Local declaration-ordering hints come from parameter and return type references.
            for param in &signature.parameters {
                collect_member_type_ordering_hints(
                    param,
                    &generic_parameters,
                    full_name,
                    context,
                    &mut local_ordering_hints,
                    &mut capacity_references,
                )?;
            }

            for ret in signature.ordinary_return_slots() {
                collect_type_ordering_hints(
                    &ret.value.type_annotation,
                    &generic_parameters,
                    full_name,
                    context,
                    &mut local_ordering_hints,
                    &mut capacity_references,
                )?;
            }

            body_range = capture_function_body_range_from_cursor(
                cursor,
                file_id,
                opening,
                context.string_table,
            )?;

            kind = HeaderKind::Function {
                generic_parameters,
                signature,
            };
        }

        // `This` keyword outside trait declarations is invalid.
        TokenTag::TRAIT_THIS => {
            return Err(generics_traits_api::invalid_this_usage(crate::compiler_frontend::compiler_messages::InvalidThisUsageReason::OutsideTraitDeclaration,
            Some(cursor_span(cursor, declaration_span)),)
            .into());
        }

        // `=` only creates a declaration header for struct shells. Runtime top-level
        // `name = value` stays in the entry body outside `@config.moth`.
        TokenTag::ASSIGN => {
            if next_tag == Some(TokenTag::TYPE_PARAMETER_BRACKET) {
                ensure_not_keyword_shadow_identifier(
                    declaration_name,
                    Some(name_span),
                    context.string_table,
                )?;
                emit_header_naming_warning(
                    context.warnings,
                    declaration_name,
                    Some(name_span),
                    IdentifierNamingKind::TypeLike,
                    context.string_table,
                );
                cursor.advance();
                let (fields, cursor_position) = {
                    let mut declaration_cursor = DeclarationCursor::new(*cursor);
                    let fields = parse_struct_shell(
                        &mut declaration_cursor,
                        context.string_table,
                        context.warnings,
                        full_name,
                        context.path_fork,
                        context.pending_defaults,
                    )?;
                    let cursor_position = declaration_cursor.canonical_cursor().position();
                    (fields, cursor_position)
                };
                set_cursor_position(
                    cursor,
                    cursor_position,
                    "struct declaration cursor handoff exceeded its source owner",
                )?;
                // Collect strict type edges from field types only (no default-expression edges).
                for field in &fields {
                    collect_member_type_ordering_hints(
                        field,
                        &generic_parameters,
                        full_name,
                        context,
                        &mut local_ordering_hints,
                        &mut capacity_references,
                    )?;
                }

                kind = HeaderKind::Struct {
                    generic_parameters,
                    fields,
                };
            }
        }
        // `#` (Hash): compile-time constant declaration `name #= value` or `name #Type = value`.
        TokenTag::HASH => {
            ensure_not_keyword_shadow_identifier(
                declaration_name,
                Some(name_span),
                context.string_table,
            )?;
            emit_header_naming_warning(
                context.warnings,
                declaration_name,
                Some(name_span),
                IdentifierNamingKind::TopLevelConstant,
                context.string_table,
            );

            let constant_header = create_constant_header_payload(
                &full_name,
                cursor,
                file_id,
                context,
                &mut local_ordering_hints,
                &mut capacity_references,
                config_input_span,
            )?;

            kind = HeaderKind::Constant {
                declaration: constant_header,
            };
        }

        // `::` (DoubleColon): choice/union declaration `name :: VariantA | VariantB | ...`
        TokenTag::DOUBLE_COLON => {
            ensure_not_keyword_shadow_identifier(
                declaration_name,
                Some(name_span),
                context.string_table,
            )?;
            emit_header_naming_warning(
                context.warnings,
                declaration_name,
                Some(name_span),
                IdentifierNamingKind::TypeLike,
                context.string_table,
            );

            let (choice_header, cursor_position) = {
                let mut declaration_cursor = DeclarationCursor::new(*cursor);
                let choice_header = parse_choice_header_payload(
                    &mut declaration_cursor,
                    full_name,
                    context.path_fork,
                    context.string_table,
                    context.warnings,
                    context.pending_defaults,
                )?;
                let cursor_position = declaration_cursor.canonical_cursor().position();
                (choice_header, cursor_position)
            };
            set_cursor_position(
                cursor,
                cursor_position,
                "choice declaration cursor handoff exceeded its source owner",
            )?;

            // Collect strict type edges from payload field types.
            for variant in &choice_header {
                if let crate::compiler_frontend::declaration_syntax::choice::ChoiceVariantPayloadSyntax::Record {
                    fields,
                } = &variant.payload
                {
                    for field in fields {
                        collect_member_type_ordering_hints(
                            field,
                            &generic_parameters,
                            full_name,
                            context,
                            &mut local_ordering_hints,
                            &mut capacity_references,
                        )?;
                    }
                }
            }

            kind = HeaderKind::Choice {
                generic_parameters,
                variants: choice_header,
            };
        }

        // `as`: type alias declaration `Name as Type`
        TokenTag::AS => {
            if !generic_parameters.is_empty() {
                return Err(HeaderParseFailure::Diagnostic(
                    names_declarations::invalid_declaration(
                        InvalidDeclarationReason::ParameterizedGenericTypeAlias,
                        Some(declaration_name),
                        Some(name_span),
                    ),
                ));
            }

            ensure_not_keyword_shadow_identifier(
                declaration_name,
                Some(name_span),
                context.string_table,
            )?;
            emit_header_naming_warning(
                context.warnings,
                declaration_name,
                Some(name_span),
                IdentifierNamingKind::TypeLike,
                context.string_table,
            );

            cursor.advance();
            let (target, cursor_position) = {
                let mut declaration_cursor = DeclarationCursor::new(*cursor);
                let target = parse_type_annotation_cursor(
                    &mut declaration_cursor,
                    TypeAnnotationContext::TypeAliasTarget,
                    context.string_table,
                    TypeLineBreaks::Significant,
                )?;
                let cursor_position = declaration_cursor.canonical_cursor().position();
                (target, cursor_position)
            };
            set_cursor_position(
                cursor,
                cursor_position,
                "type alias cursor handoff exceeded its source owner",
            )?;

            let mut selection_error = None;

            for_each_named_type_in_parsed_ref(&target, &mut |type_reference| {
                if selection_error.is_none() {
                    selection_error = collect_named_type_ordering_hint(
                        type_reference,
                        context.file_dependency_clauses,
                        context.dependency_selections,
                        context.source_file,
                        context.string_table,
                        context.path_fork,
                        &mut local_ordering_hints,
                    )
                    .err();
                }
            });
            if let Some(error) = selection_error {
                return Err(error);
            }
            collect_capacity_references_in_parsed_ref(&target, &mut capacity_references);

            kind = HeaderKind::TypeAlias { target };
        }

        _ => {}
    }

    let header_id = full_name;
    Ok(Header {
        kind,
        file_role: context.file_role,
        export_mode,
        local_ordering_hints,
        name_span: Some(name_span),
        source_directives: Vec::new(),
        synthetic_content_payload: None,
        tokens: body_range,
        declaration_path: header_id,
        token_sequence: None,
        capacity_references,
    })
}

fn emit_header_naming_warning(
    warnings: &mut DiagnosticBag,
    identifier: StringId,
    span: Option<SourceSpan>,
    naming_kind: IdentifierNamingKind,
    string_table: &crate::compiler_frontend::symbols::string_interning::StringTable,
) {
    if let Some(warning) =
        naming_warning_for_identifier(identifier, span, naming_kind, string_table)
    {
        warnings.push(warning);
    }
}
fn parse_optional_generic_parameters(
    cursor: &mut TokenCursor<'_>,
    file_id: SourceId,
    context: &mut HeaderBuildContext<'_>,
) -> HeaderDispatchResult<GenericParameterList> {
    if source_tag_at_cursor(cursor, file_id)? != TokenTag::TYPE {
        return Ok(GenericParameterList::default());
    }

    // Dependency visibility is file-wide, so the complete retained clause set is not available
    // until the header parser has finished walking this file. File-level preparation validates
    // dependency-name collisions after all clauses and declaration shells are retained.
    let forbidden_names = FxHashSet::default();
    let (result, cursor_position) = {
        let mut declaration_cursor = DeclarationCursor::new(*cursor);
        let result = parse_generic_parameter_list_after_type_keyword(
            &mut declaration_cursor,
            &forbidden_names,
            context.string_table,
        )?;
        let cursor_position = declaration_cursor.canonical_cursor().position();
        (result, cursor_position)
    };
    set_cursor_position(
        cursor,
        cursor_position,
        "generic parameter cursor handoff exceeded its source owner",
    )?;
    Ok(result)
}

fn collect_member_type_ordering_hints(
    member: &SignatureMemberSyntax,
    generic_parameters: &GenericParameterList,
    current_header_path: PathId,
    context: &mut HeaderBuildContext<'_>,
    local_ordering_hints: &mut HashSet<LocalDeclarationOrderingHint>,
    capacity_references: &mut Vec<InitializerReference>,
) -> Result<(), HeaderParseFailure> {
    member.visit_dependencies(&mut |dependency| match dependency {
        SignatureDependency::Type(annotation) => collect_type_ordering_hints(
            annotation,
            generic_parameters,
            current_header_path,
            context,
            local_ordering_hints,
            capacity_references,
        ),
        SignatureDependency::Default(_) => Ok(()),
    })
}

fn collect_type_ordering_hints(
    type_ref: &crate::compiler_frontend::datatypes::parsed::ParsedTypeRef,
    generic_parameters: &GenericParameterList,
    current_header_path: PathId,
    context: &mut HeaderBuildContext<'_>,
    local_ordering_hints: &mut HashSet<LocalDeclarationOrderingHint>,
    capacity_references: &mut Vec<InitializerReference>,
) -> Result<(), HeaderParseFailure> {
    let mut selection_error = None;
    for_each_named_type_in_parsed_ref(type_ref, &mut |type_reference| {
        if selection_error.is_some() {
            return;
        }

        match type_reference {
            // Generic parameters are bare local names. A qualified path must remain intact even
            // when its terminal component happens to share a generic parameter's spelling.
            ParsedNamedTypeReference::Bare {
                name: type_name, ..
            } => {
                if generic_parameters.contains_name(type_name)
                    || context.path_fork.component(current_header_path) == Some(type_name)
                {
                    return;
                }
            }
            ParsedNamedTypeReference::Qualified { .. } => {}
        }

        selection_error = collect_named_type_ordering_hint(
            type_reference,
            context.file_dependency_clauses,
            context.dependency_selections,
            context.source_file,
            context.string_table,
            context.path_fork,
            local_ordering_hints,
        )
        .err();
    });
    if let Some(error) = selection_error {
        return Err(error);
    }
    collect_capacity_references_in_parsed_ref(type_ref, capacity_references);
    Ok(())
}

fn empty_token_range(
    cursor: &TokenCursor<'_>,
    file_id: SourceId,
) -> HeaderDispatchResult<TokenRange> {
    let index = TokenIndex::try_from_index(cursor.position().index()).ok_or_else(|| {
        HeaderParseFailure::Infrastructure(internal_header_dispatch_error(
            "Header token range exceeded the source token index space.",
            cursor.current().map(|token| token.source_span()),
        ))
    })?;
    TokenRange::new(file_id, index, index).ok_or_else(|| {
        HeaderParseFailure::Infrastructure(internal_header_dispatch_error(
            "Empty header token range was invalid.",
            cursor.current().map(|token| token.source_span()),
        ))
    })
}

/// Probe only structurally ambiguous body-local records. The ordinary AST pass still owns valid
/// records; no member paths, warnings or retained defaults from the probe are published.
fn diagnose_body_local_callback_closer(
    mut cursor: TokenCursor<'_>,
    opening: TokenIndex,
    string_table: &mut StringTable,
) -> HeaderDispatchResult<Option<DiagnosticDraft>> {
    set_cursor_position(&mut cursor, opening, "body-local record opener")?;
    let mut scratch_paths = PathInternerBuilder::new().fork_source().fork_for_module();
    match parse_struct_shell(
        &mut DeclarationCursor::new(cursor),
        string_table,
        &mut DiagnosticBag::new(),
        PathId::ROOT,
        &mut scratch_paths,
        &mut Vec::new(),
    ) {
        Err(HeaderParseFailure::Diagnostic(diagnostic))
            if diagnostic.code() == "MOTH-SYNTAX-0012" =>
        {
            Ok(Some(diagnostic))
        }
        Err(failure @ HeaderParseFailure::Infrastructure(_)) => Err(failure),
        _ => Ok(None),
    }
}

/// Consume the callable's own `}` and retain only the body after the signature colon.
/// The body parser owns statement layout, arm boundaries and nested declaration syntax.
pub(super) fn capture_function_body_range_from_cursor(
    cursor: &mut TokenCursor<'_>,
    file_id: SourceId,
    opening: TokenRef<'_>,
    string_table: &mut StringTable,
) -> HeaderDispatchResult<TokenRange> {
    let source = cursor.source_tokens();
    if source.source() != file_id {
        return Err(internal_header_dispatch_error(
            "Function body cursor source owner does not match its header identity.",
            None,
        )
        .into());
    }

    let body_start = cursor.position();
    let mut delimiters = RetainedDelimiters::function_body(opening);
    let mut record_opening = None;
    let mut callback_error = None;
    let body_closer = loop {
        let current = cursor.current().ok_or_else(|| {
            internal_header_dispatch_error("Function body capture exceeded its source owner.", None)
        })?;
        let tag = current.tag();

        if tag == TokenTag::TEMPLATE_HEAD
            && skip_balanced_bracket(cursor, current).map_err(|error| {
                InfrastructureFailure::internal(
                    CompilerStage::HeaderParsing,
                    format!("Function body bracket exceeded its source owner: {error:?}"),
                )
            })?
        {
            delimiters.record_bracket_operand();
            continue;
        }

        if tag == TokenTag::EOF {
            if let Some(diagnostic) = callback_error.or_else(|| {
                delimiters.unclosed_diagnostic(
                    source,
                    body_start,
                    current.index(),
                    Some(current.source_span()),
                    string_table,
                )
            }) {
                return Err(diagnostic.into());
            }
            return Err(internal_header_dispatch_error(
                "Function body capture reached EOF without an open delimiter.",
                Some(current.source_span()),
            )
            .into());
        }

        // A malformed record callback could steal any enclosing statement's `}`. Track the
        // record's brace owner so capture pipes inside the callback cannot end the record.
        if callback_error.is_none()
            && (tag == TokenTag::CLOSE_CURLY || is_wrong_callback_closer(tag))
            && let Some(scope) = delimiters.current_brace_scope()
        {
            match record_opening {
                Some((record, owner)) if scope != owner && is_wrong_callback_closer(tag) => {
                    record_opening = None;
                    callback_error =
                        diagnose_body_local_callback_closer(*cursor, record, string_table)?;
                }
                Some((_, owner))
                    if scope == owner
                        && matches!(
                            tag,
                            TokenTag::TYPE_PARAMETER_BRACKET | TokenTag::CLOSE_CURLY
                        ) =>
                {
                    record_opening = None;
                }
                None if tag == TokenTag::TYPE_PARAMETER_BRACKET
                    && delimiters.previous_significant_tag() == Some(TokenTag::ASSIGN) =>
                {
                    record_opening = Some((current.index(), scope));
                }
                _ => {}
            }
        }

        cursor.advance();
        delimiters.step(current, *cursor);
        if delimiters.is_top_level() {
            break current;
        }
    };

    if let Some(diagnostic) = callback_error {
        return Err(diagnostic.into());
    }
    if let Some(next) = cursor.current()
        && !matches!(next.tag(), TokenTag::NEWLINE | TokenTag::EOF)
    {
        let diagnostic = if next.tag() == TokenTag::CLOSE_CURLY {
            choices_control_flow::invalid_statement_position(
                InvalidStatementPositionReason::UnexpectedCloseCurly,
                Some(next.source_span()),
            )
        } else {
            token_lexical::invalid_scope_layout(
                InvalidScopeLayoutReason::ContentAfterCloser,
                Some(next.source_span()),
            )
            .with_label(
                Some(body_closer.source_span()),
                Some(LabelDraftMessage::ScopeCloserBeforeThis),
            )
        };
        return Err(diagnostic.into());
    }
    TokenRange::try_new_for(source, body_start, body_closer.index()).map_err(|error| {
        HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            format!("function body token range was invalid: {error:?}"),
        ))
    })
}

fn create_constant_header_payload(
    full_name: &PathId,
    cursor: &mut TokenCursor<'_>,
    file_id: SourceId,
    context: &mut HeaderBuildContext<'_>,
    local_ordering_hints: &mut HashSet<LocalDeclarationOrderingHint>,
    capacity_references: &mut Vec<InitializerReference>,
    config_input_span: Option<SourceSpan>,
) -> HeaderDispatchResult<DeclarationSyntax> {
    let Some(declaration_name) = context.path_fork.component(*full_name) else {
        return Err(internal_header_dispatch_error(
            "Constant header path is missing its declaration name.",
            cursor.current().map(|token| token.source_span()),
        )
        .into());
    };
    let (declaration_syntax, cursor_position) = {
        let mut declaration_cursor = DeclarationCursor::new(*cursor);
        let declaration_syntax = parse_declaration_syntax(
            &mut declaration_cursor,
            declaration_name,
            context.string_table,
            config_input_span,
        )?;
        let cursor_position = declaration_cursor.canonical_cursor().position();
        (declaration_syntax, cursor_position)
    };
    set_cursor_position(
        cursor,
        cursor_position,
        "constant declaration cursor handoff exceeded its source owner",
    )?;
    // A comma terminates anonymous-record fields, but it cannot terminate a top-level source
    // contract. Keep the shared declaration parser permissive for record fields and reject this
    // malformed source declaration at the header boundary.
    if declaration_syntax.initializer_range.is_none()
        && source_tag_at_cursor(cursor, file_id)? == TokenTag::COMMA
        && let Some(contract) = &declaration_syntax.config_contract
    {
        return Err(project_config::invalid_config_reason(
            Some(declaration_name),
            InvalidConfigReason::ConfigQualifierInvalidPlacement,
            Some(contract.marker_span),
        )
        .into());
    }

    // Local declaration-ordering hints: declared type annotation only.
    // WHY: constant initializer reference edges are collected separately in
    // headers/constant_dependencies.rs; this function only collects type-surface hints.
    collect_constant_type_hints(
        &declaration_syntax,
        context,
        local_ordering_hints,
        capacity_references,
    )?;

    Ok(declaration_syntax)
}

fn internal_header_dispatch_error(
    message: &'static str,
    _span: Option<SourceSpan>,
) -> InfrastructureFailure {
    InfrastructureFailure::internal(CompilerStage::HeaderParsing, message)
}
