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
    InvalidStatementPositionReason, SourceScopeConstruct,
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
use crate::compiler_frontend::source::{ExtendedSpanBuilder, SourceId, SourceSpan};
use crate::compiler_frontend::symbols::identifier_policy::{
    IdentifierNamingKind, ensure_not_keyword_shadow_identifier, naming_warning_for_identifier,
};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerBuilder};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::line_scanning::{
    AlphaScopeHeaders, closer_follows_incomplete_expression, closer_layout_diagnostic,
    has_physical_line_break_between,
};
use crate::compiler_frontend::tokenizer::tokens::{
    SourceTokens, TokenCursor, TokenIndex, TokenRange, TokenRef, TokenTag,
};
use crate::compiler_frontend::traits::syntax::{
    ConformanceTargetKind, ConformanceTargetSyntax, TraitReferenceSyntax,
};
use crate::compiler_frontend::utilities::token_scan::{
    InitializerReference, NestingDepth, innermost_unclosed_delimiter,
    unclosed_delimiter_eof_diagnostic,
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
    span_builder: &mut ExtendedSpanBuilder,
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
                span_builder,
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

/// Record a terminal branch continuation on the innermost open source scope.
///
/// WHAT: records the canonical index of a top-level `else` (for an `if`) or `=>` (for a match).
/// WHY: the accepted contract lets the final `;` of those branches share the branch's physical
///      line. The checker must compare that continuation token with the closer; an earlier
///      continuation cannot excuse a closer on a different physical line.
fn mark_branch_continuation(
    open_scopes: &mut [OpenScope],
    top_level: bool,
    continuation: TokenIndex,
) {
    if top_level && let Some(scope) = open_scopes.last_mut() {
        scope.continuation_index = Some(continuation);
    }
}

/// One source scope still open inside the captured function body.
///
/// WHY: the capture walk must keep each opener's canonical index so a closer it balances can be
///      classified on the same token store. `continuation_index` is the latest top-level `else`
///      or `=>` at this scope's level; only a closer that shares its physical line may use it as
///      its effective opening site.
struct OpenScope {
    opening_index: TokenIndex,
    opening_span: SourceSpan,
    /// The construct this opener began, named by the end-of-file report.
    construct: SourceScopeConstruct,
    continuation_index: Option<TokenIndex>,
}

/// Source-order evidence for choosing a body diagnostic when capture cannot hand off to AST.
/// A wrong callback closer also beats a successful raw delimiter match: a later `}` might
/// balance the token count without closing the callback at its authored boundary.
enum CloserEvidence {
    InvalidInner(DiagnosticDraft),
    InvalidCallback(DiagnosticDraft),
    IncompleteExpression,
    StrayMatchArm,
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

/// Capture a function body directly from a canonical cursor.
///
/// Consumes the callable's own `}` and retains only its body, beginning after the signature
/// colon. Inner Alpha controls still use `;` and retain their own layout rules.
///
/// The opening `{` is already known to declaration dispatch; no second scan of the head is
/// needed to identify the callable's opener in a diagnostic.
pub(super) fn capture_function_body_range_from_cursor(
    cursor: &mut TokenCursor<'_>,
    file_id: SourceId,
    opening: TokenRef<'_>,
    string_table: &mut StringTable,
) -> HeaderDispatchResult<TokenRange> {
    let source = cursor.source_tokens();
    if source.source() != file_id {
        return Err(HeaderParseFailure::Infrastructure(
            internal_header_dispatch_error(
                "Function body cursor source owner does not match its header identity.",
                None,
            ),
        ));
    }

    let body_start = cursor.position();
    let mut record_opening = None;
    // One entry per open scope, outermost first. Only `}` can close this base entry.
    let mut open_scopes = vec![OpenScope {
        opening_index: opening.index(),
        opening_span: opening.source_span(),
        construct: SourceScopeConstruct::FunctionBody,
        continuation_index: None,
    }];
    // The most recent top-level `;` that closed a nested block, paired with the number of scopes
    // left open immediately after it. At end of file that depth identifies a closer that was a
    // direct child of the reported innermost scope, which is the only case where naming it is
    // exact. Nothing may have opened above it since.
    let mut last_inner_closer: Option<(usize, SourceSpan)> = None;
    // The first provable structural error in the body, in source order. An inner scope layout
    // error only surfaces here if normal capture fails; a malformed callback must not be hidden
    // by a later brace that happened to balance the raw delimiter count.
    let mut earliest_closer_evidence: Option<CloserEvidence> = None;
    // A `;` seen inside `(...)`, `{...}` or a template already names an earlier AST error. The
    // function-closer layout check must stay silent so the source-accurate grouped diagnostic wins.
    let mut saw_grouped_closer = false;
    let mut nesting = NestingDepth::default();
    // Keep inspecting grouped semicolons for diagnostic ordering, but do not let an
    // unmatched delimiter in a closed bracket change the callable's enclosing depth.
    let mut bracket_boundary: Option<(TokenIndex, NestingDepth)> = None;
    let mut scope_headers = AlphaScopeHeaders::new(true, false);
    // Inline value-producing `if ... then` headers still owed their `else` on this physical line.
    // That `else` belongs to the inline expression, so it must not become the continuation of the
    // enclosing block. Nested inline receivers are deferred, but counting keeps an unparenthesised
    // chain from leaking its later `else` into the block. AST rejects an inline `if` that crosses
    // a line break, so the debt ends at every `NEWLINE` and cannot claim a later block `else`.
    let mut inline_if_elses_owed: u32 = 0;
    // The scope depth of the outermost open match body. A match header ends `is:` while other
    // block headers keep a condition or binding before their colon. Its arms use `name =>`, so a
    // line-initial `name:` inside one is a malformed arm that the AST must name, and it cannot
    // declare a region there. Suppression stays on at or above that depth, so an arm-shaped colon
    // cannot invent a scope that the match body's real `;` never balances. Closing the
    // match body clears the floor.
    let mut match_body_floor: Option<usize> = None;

    // The head parser leaves the cursor at the first body token, including an authored EOF.
    let body_closer = loop {
        let current = cursor.advance().ok_or_else(|| {
            HeaderParseFailure::Infrastructure(internal_header_dispatch_error(
                "Function body capture reached the source end before its closing delimiter.",
                None,
            ))
        })?;
        // At a body-local record, the callback grammar decides whether a closer outside
        // parentheses/templates belongs to a default (e.g. catch capture pipes), or replaces a
        // callback's `}`. Probe once, and only if no earlier body error already owns recovery.
        let tag = current.tag();
        if tag == TokenTag::TEMPLATE_HEAD && bracket_boundary.is_none() {
            bracket_boundary = source
                .bracket_closer(current.index())
                .map(|close| (close, nesting));
        }
        if tag == TokenTag::TYPE_PARAMETER_BRACKET && nesting.is_top_level() {
            record_opening =
                if record_opening.is_none() && scope_headers.previous == Some(TokenTag::ASSIGN) {
                    Some(current.index())
                } else {
                    None
                };
        } else if is_wrong_callback_closer(tag)
            && nesting.in_brace_groups_only()
            && earliest_closer_evidence.is_none()
            && !saw_grouped_closer
            && let Some(opening_index) = record_opening.take()
            && let Some(diagnostic) =
                diagnose_body_local_callback_closer(*cursor, opening_index, string_table)?
        {
            earliest_closer_evidence = Some(CloserEvidence::InvalidCallback(diagnostic));
        }
        let previous_meaningful_tag = scope_headers.previous;
        let pending = scope_headers.pending;
        if let Some((construct, opening)) = scope_headers.advance(
            current,
            cursor.peek(),
            nesting.is_top_level(),
            match_body_floor.is_none(),
        ) {
            open_scopes.push(OpenScope {
                opening_index: opening.index(),
                opening_span: opening.source_span(),
                construct,
                continuation_index: None,
            });
            if construct == SourceScopeConstruct::MatchBlock && match_body_floor.is_none() {
                match_body_floor = Some(open_scopes.len());
            }
        }

        match tag {
            // A `;` closes the active block only at top-level nesting. Inside `(...)`, `{...}` or
            // a template head it is not a block closer, so it stays in the captured body range for
            // the AST to report at its own span and the cursor keeps reading the rest of the body.
            TokenTag::END if !nesting.is_top_level() => {
                // Source order decides which report wins. An earlier closer already recorded its
                // evidence, so a later grouped `;` must not suppress it.
                if earliest_closer_evidence.is_none() {
                    saw_grouped_closer = true;
                }
            }
            // Keep a stray outer `;` in the retained body. It cannot end capture, and statement
            // parsing rejects it at its source position without hiding an earlier body error.
            TokenTag::END if open_scopes.len() == 1 => {
                inline_if_elses_owed = 0;
            }
            TokenTag::END => {
                inline_if_elses_owed = 0;
                let closed_scope = open_scopes.pop();
                if match_body_floor.is_some_and(|floor| open_scopes.len() < floor) {
                    match_body_floor = None;
                }
                // An incomplete expression is earlier in source than the closer that exposed it,
                // so it outranks any invalid-closer report. The expression parser owns that
                // report; this stage only records that the closer must not speak first.
                if earliest_closer_evidence.is_none() {
                    if closer_follows_incomplete_expression(source, current.index()) {
                        earliest_closer_evidence = Some(CloserEvidence::IncompleteExpression);
                    } else if let Some(scope) = &closed_scope {
                        // An `else` or `=>` on the closer's line makes it inline without
                        // changing the original opener that a diagnostic labels.
                        let opening = scope
                            .continuation_index
                            .filter(|continuation| {
                                !has_physical_line_break_between(
                                    source,
                                    *continuation,
                                    current.index(),
                                )
                            })
                            .unwrap_or(scope.opening_index);
                        let callable_closer = cursor
                            .current()
                            .filter(|token| {
                                open_scopes.len() == 1 && token.tag() == TokenTag::CLOSE_CURLY
                            })
                            .map(TokenRef::index);
                        if let Some(diagnostic) = closer_layout_diagnostic(
                            source,
                            opening,
                            scope.opening_span,
                            current.index(),
                            current.source_span(),
                            callable_closer,
                        ) {
                            earliest_closer_evidence =
                                Some(CloserEvidence::InvalidInner(diagnostic));
                        }
                    }
                }
                last_inner_closer = Some((open_scopes.len(), current.source_span()));
            }
            // Inline headers owe their own `else`, not an enclosing scope continuation.
            TokenTag::THEN => {
                if pending == Some(SourceScopeConstruct::IfBlock) {
                    inline_if_elses_owed = inline_if_elses_owed.saturating_add(1);
                }
            }
            // A match guard resolves through `=>`. The match body stays open, but its terminal
            // arm may legally share its line with the closing `;`, so record that continuation.
            TokenTag::FAT_ARROW => {
                // `=>` only delimits match arms. One at top-level nesting outside an open match
                // means an earlier `;` closed that match, and AST reports the arm error first.
                if earliest_closer_evidence.is_none()
                    && nesting.is_top_level()
                    && open_scopes
                        .last()
                        .is_some_and(|scope| scope.construct != SourceScopeConstruct::MatchBlock)
                {
                    earliest_closer_evidence = Some(CloserEvidence::StrayMatchArm);
                }
                // A `=>` directly after a closer cannot continue an arm of the scope that is
                // still open; recording it would invent an exception for the innermost scope.
                if previous_meaningful_tag != Some(TokenTag::END) {
                    mark_branch_continuation(
                        &mut open_scopes,
                        nesting.is_top_level(),
                        current.index(),
                    );
                }
            }
            // An `else` introducing the terminal `if` body may legally share its line with the
            // final `;`; the scope that stays open must remember that continuation token. An
            // `else` owed to an inline value-producing `if` is part of that expression instead.
            TokenTag::ELSE => {
                if nesting.is_top_level() && inline_if_elses_owed > 0 {
                    inline_if_elses_owed -= 1;
                } else if previous_meaningful_tag != Some(TokenTag::END) {
                    mark_branch_continuation(
                        &mut open_scopes,
                        nesting.is_top_level(),
                        current.index(),
                    );
                }
            }
            TokenTag::CLOSE_CURLY if nesting.is_top_level() && open_scopes.len() == 1 => {
                break current;
            }
            TokenTag::CLOSE_CURLY | TokenTag::EOF
                if tag == TokenTag::EOF
                    || nesting.is_top_level()
                    || (bracket_boundary.is_none()
                        && nesting.has_open_bracket_outside_braces()) =>
            {
                // An inner closer that was already misplaced or followed by code is the first
                // structural error in the file, and this header error ends the compilation, so
                // AST never runs to report it. The authored `;` is more useful than the later
                // truncation that its misuse exposed. A `;` inside grouping already names an
                // earlier AST error, and that source-accurate report wins instead. An incomplete
                // expression before a closer is earlier still, but a body that never closed has
                // no range to hand to AST, so the unclosed-scope report below remains its only
                // available end-of-file fact.
                if !saw_grouped_closer
                    && let Some(
                        CloserEvidence::InvalidInner(diagnostic)
                        | CloserEvidence::InvalidCallback(diagnostic),
                    ) = earliest_closer_evidence.take()
                {
                    return Err(diagnostic.into());
                }
                // A still-open `(`/`{`/template already names its own opener. Otherwise the
                // innermost source scope that never closed owns the report.
                if let Some(unclosed) =
                    innermost_unclosed_delimiter(source, body_start, current.index())
                {
                    return Err(unclosed_delimiter_eof_diagnostic(
                        Some(unclosed),
                        Some(current.source_span()),
                        None,
                        string_table,
                    )
                    .into());
                }
                let Some(innermost_open) = open_scopes.last() else {
                    return Err(HeaderParseFailure::Infrastructure(
                        internal_header_dispatch_error(
                            "Function body capture reached end of file with no open scope.",
                            Some(current.source_span()),
                        ),
                    ));
                };
                // Name the last closer only when it closed a direct child of the reported
                // innermost scope and nothing has opened above it since: the stack is the same
                // depth it had immediately after that `;`.
                let inner_closer = last_inner_closer
                    .filter(|(closer_depth, _)| *closer_depth == open_scopes.len())
                    .map(|(_, closer)| closer);
                let diagnostic = token_lexical::unclosed_source_scope(
                    innermost_open.construct,
                    Some(current.source_span()),
                    innermost_open.opening_span,
                    inner_closer,
                );
                return Err(diagnostic.into());
            }
            _ => {}
        }
        if tag == TokenTag::NEWLINE {
            inline_if_elses_owed = 0;
        }
        if let Some((close, before_bracket)) = bracket_boundary
            && current.index() == close
        {
            nesting = before_bracket;
            bracket_boundary = None;
        } else {
            nesting.step_tag(tag);
        }
    };

    if let Some(CloserEvidence::InvalidCallback(diagnostic)) = earliest_closer_evidence {
        return Err(diagnostic.into());
    }

    // Grouped semicolons and stray match arms have their own earlier AST diagnostics.
    // An incomplete operand only excuses placement of its inner closer, not an outer sibling.
    if let Some(next) = cursor.current()
        && !matches!(next.tag(), TokenTag::NEWLINE | TokenTag::EOF)
        && !saw_grouped_closer
        && !matches!(
            earliest_closer_evidence,
            Some(CloserEvidence::StrayMatchArm)
        )
    {
        if let Some(CloserEvidence::InvalidInner(diagnostic)) = earliest_closer_evidence {
            return Err(diagnostic.into());
        }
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
    let body_end = body_closer.index();
    TokenRange::try_new_for(source, body_start, body_end).map_err(|error| {
        HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            format!("function body token range was invalid: {error:?}"),
        ))
    })
}

#[allow(
    clippy::too_many_arguments,
    reason = "the constant shell needs the shared cursor, context and two collection outputs \
              beside the authored spans"
)]
fn create_constant_header_payload(
    full_name: &PathId,
    cursor: &mut TokenCursor<'_>,
    file_id: SourceId,
    context: &mut HeaderBuildContext<'_>,
    local_ordering_hints: &mut HashSet<LocalDeclarationOrderingHint>,
    capacity_references: &mut Vec<InitializerReference>,
    span_builder: &mut ExtendedSpanBuilder,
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
            span_builder,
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
