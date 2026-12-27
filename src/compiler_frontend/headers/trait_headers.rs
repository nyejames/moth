//! Header-stage parsing for trait declarations and their retained requirements.
//!
//! The header stage retains syntax only; AST owns trait resolution and requirement matching.

use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::documentation;
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::compiler_messages::{
    CapacityResource, DiagnosticToken, InvalidConstraintUseReason, InvalidDeclarationReason,
    InvalidSignatureMemberReason, SourceScopeConstruct,
};
use crate::compiler_frontend::datatypes::parsed::ParsedTypeRef;
use crate::compiler_frontend::declaration_syntax::DeclarationCursor;
use crate::compiler_frontend::declaration_syntax::signature_members::{
    FunctionSignatureSyntax, misplaced_constraint, parse_head_constraints,
    parse_trait_requirement_signature_syntax,
};
use crate::compiler_frontend::declaration_syntax::type_syntax::{
    TypeAnnotationContext, TypeLineBreaks, parse_type_annotation_cursor,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::identifier_policy::{
    IdentifierNamingKind, ensure_bindable_name, validate_identifier_naming,
};
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::{TokenCursor, TokenRef, TokenTag};
use crate::compiler_frontend::traits::syntax::{
    TraitDeclarationSyntax, TraitRequirementSyntax, TraitRequirementSyntaxKind,
};
use rustc_hash::FxHashMap;

use crate::compiler_frontend::headers::types::{HeaderBuildContext, HeaderParseFailure};
/// Two-lane result for trait-header parsing.
///
/// Signature parsing supplies both authored diagnostics and internal failures. Keep the
/// two lanes distinct across the trait header and its requirements.
type TraitHeaderResult<T> = Result<T, HeaderParseFailure>;

fn cursor_span(cursor: &TokenCursor<'_>) -> Option<SourceSpan> {
    cursor.current().map(TokenRef::source_span)
}

fn unexpected_trait_token(cursor: &TokenCursor<'_>) -> HeaderParseFailure {
    let span = cursor_span(cursor);
    HeaderParseFailure::Diagnostic(
        cursor
            .current()
            .and_then(|token| documentation::misplaced_documentation(token.tag(), span))
            .unwrap_or_else(|| token_lexical::unexpected_token_in_declaration(span)),
    )
}

fn skip_cursor_newlines(cursor: &mut TokenCursor<'_>) {
    while cursor
        .current()
        .is_some_and(|token| token.tag() == TokenTag::NEWLINE)
    {
        let _ = cursor.advance();
    }
}

fn checked_symbol_id(
    token: TokenRef<'_>,
    string_table: &StringTable,
) -> TraitHeaderResult<StringId> {
    let Some(name) = token.string_id() else {
        return Err(HeaderParseFailure::Infrastructure(
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "canonical symbol token is missing its string payload",
            ),
        ));
    };
    token
        .string_spelling(string_table)
        .map_err(|error| {
            HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                format!("canonical symbol payload could not be read: {error:?}",),
            ))
        })?
        .ok_or_else(|| {
            HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "canonical symbol token is missing its string payload",
            ))
        })?;
    Ok(name)
}

// ------------------------
//  Trait declaration parsing
// ------------------------

pub(super) fn parse_trait_declaration(
    cursor: &mut TokenCursor<'_>,
    trait_path: PathId,
    name_span: SourceSpan,
    declaration_name: StringId,
    context: &mut HeaderBuildContext<'_>,
) -> TraitHeaderResult<TraitDeclarationSyntax> {
    let opening = cursor_span(cursor).ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "trait opener is missing its source span",
        )
    })?;
    cursor.advance();

    // The trait's own constraints share the callable-head prefix grammar.
    skip_cursor_newlines(cursor);
    let mut first_constraint = DeclarationCursor::new(*cursor);
    let mut prefix_cursor = DeclarationCursor::new(*cursor);
    let constraints = parse_head_constraints(&mut prefix_cursor, context.string_table)?;
    *cursor = prefix_cursor.canonical_cursor();

    let mut requirements = Vec::new();
    let mut member_spans = FxHashMap::default();
    let mut has_method = false;
    let mut needs_comma = false;
    loop {
        skip_cursor_newlines(cursor);
        let Some(token) = cursor
            .current()
            .filter(|token| token.tag() != TokenTag::EOF)
        else {
            return Err(token_lexical::unclosed_source_scope(
                SourceScopeConstruct::TraitDeclaration,
                cursor_span(cursor),
                opening,
                None,
            )
            .into());
        };
        if token.tag() == TokenTag::CLOSE_CURLY {
            let closer = token.source_span();
            cursor.advance();
            super::header_dispatch::check_header_closer(cursor, closer)?;
            break;
        }
        if needs_comma {
            if token.tag() != TokenTag::COMMA {
                let found = DeclarationCursor::new(*cursor)
                    .current_diagnostic_token(context.string_table)
                    .map_err(|error| {
                        InfrastructureFailure::malformed_token_projection(
                            "trait requirement separator",
                            error,
                        )
                    })?;
                return Err(token_lexical::expected_token_from_projections(
                    DiagnosticToken::from_static_tag(TokenTag::COMMA),
                    found,
                    cursor_span(cursor),
                )
                .into());
            }
            cursor.advance();
        } else if token.tag() == TokenTag::MUST {
            return Err(misplaced_constraint(
                &mut DeclarationCursor::new(*cursor),
                context.string_table,
                InvalidConstraintUseReason::AfterRequirement,
            ));
        } else {
            let requirement = parse_trait_requirement(cursor, trait_path, context)?;
            if let Some(first_span) = member_spans.insert(requirement.name, requirement.span) {
                return Err(generics_traits_api::duplicate_trait_requirement(
                    declaration_name,
                    requirement.name,
                    Some(first_span),
                    Some(requirement.span),
                )
                .into());
            }
            has_method |= matches!(requirement.kind, TraitRequirementSyntaxKind::Method(_));
            requirements.push(requirement);
        }
        needs_comma = !needs_comma;
    }

    if !has_method && !constraints.is_empty() {
        return Err(misplaced_constraint(
            &mut first_constraint,
            context.string_table,
            InvalidConstraintUseReason::TraitWithoutRequirement,
        ));
    }

    if requirements.is_empty() {
        return Err(names_declarations::invalid_declaration(
            InvalidDeclarationReason::EmptyTraitDeclaration,
            Some(declaration_name),
            Some(name_span),
        )
        .into());
    }
    ensure_bindable_name(declaration_name, Some(name_span), context.string_table)?;
    validate_identifier_naming(
        declaration_name,
        Some(name_span),
        IdentifierNamingKind::Trait,
        context.string_table,
    )?;

    Ok(TraitDeclarationSyntax {
        name: declaration_name,
        name_span,
        constraints,
        requirements,
        span: name_span,
    })
}

fn parse_trait_requirement(
    cursor: &mut TokenCursor<'_>,
    trait_path: PathId,
    context: &mut HeaderBuildContext<'_>,
) -> TraitHeaderResult<TraitRequirementSyntax> {
    let Some(first) = cursor.current() else {
        return Err(unexpected_trait_token(cursor));
    };
    if matches!(first.tag(), TokenTag::MUTABLE | TokenTag::HASH) {
        return Err(names_declarations::invalid_signature_member(
            InvalidSignatureMemberReason::TraitFieldAccessMarker,
            Some(first.source_span()),
        )
        .into());
    }
    if first.tag() != TokenTag::SYMBOL {
        return Err(unexpected_trait_token(cursor));
    }

    let span = first.source_span();
    let name = checked_symbol_id(first, context.string_table)?;
    cursor.advance();
    skip_cursor_newlines(cursor);

    // A braced head is always a method, even when it lacks its receiver. Never retry it as a
    // callback field. Choose the grammar before validating the spelling of the member name.
    let kind = if cursor
        .current()
        .is_some_and(|token| token.tag() == TokenTag::OPEN_CURLY)
    {
        TraitRequirementSyntaxKind::Method(parse_trait_method(
            cursor, trait_path, name, span, context,
        )?)
    } else {
        TraitRequirementSyntaxKind::Field(parse_trait_field(cursor, context.string_table)?)
    };

    ensure_bindable_name(name, Some(span), context.string_table)?;
    validate_identifier_naming(
        name,
        Some(span),
        IdentifierNamingKind::ValueLike,
        context.string_table,
    )?;
    Ok(TraitRequirementSyntax { name, span, kind })
}

fn parse_trait_field(
    cursor: &mut TokenCursor<'_>,
    string_table: &mut StringTable,
) -> TraitHeaderResult<ParsedTypeRef> {
    let mut declaration_cursor = DeclarationCursor::new(*cursor);
    reject_trait_field_modifier(&mut declaration_cursor, string_table)?;
    let field_type = parse_type_annotation_cursor(
        &mut declaration_cursor,
        TypeAnnotationContext::TraitField,
        string_table,
        TypeLineBreaks::Whitespace,
    )?;
    declaration_cursor.skip_newlines();
    reject_trait_field_modifier(&mut declaration_cursor, string_table)?;
    *cursor = declaration_cursor.canonical_cursor();
    Ok(field_type)
}

fn reject_trait_field_modifier(
    cursor: &mut DeclarationCursor<'_>,
    string_table: &mut StringTable,
) -> TraitHeaderResult<()> {
    let reason = match cursor.current_tag() {
        TokenTag::ASSIGN => InvalidSignatureMemberReason::TraitFieldDefaultValue,
        TokenTag::MUTABLE | TokenTag::HASH => InvalidSignatureMemberReason::TraitFieldAccessMarker,
        TokenTag::MUST => {
            return Err(misplaced_constraint(
                cursor,
                string_table,
                InvalidConstraintUseReason::TraitField,
            ));
        }
        _ => return Ok(()),
    };
    Err(names_declarations::invalid_signature_member(reason, cursor.current_span()).into())
}

fn parse_trait_method(
    cursor: &mut TokenCursor<'_>,
    trait_path: PathId,
    method_name: StringId,
    name_span: SourceSpan,
    context: &mut HeaderBuildContext<'_>,
) -> TraitHeaderResult<FunctionSignatureSyntax> {
    // Parameter paths remain under their retained declaration's source-owned prefix.
    let method_path = context
        .path_fork
        .try_intern_child(trait_path, method_name)
        .ok_or_else(|| {
            HeaderParseFailure::Diagnostic(token_lexical::compiler_capacity_exceeded(
                CapacityResource::PathNodes,
                Some(name_span),
            ))
        })?;

    let mut declaration_cursor = DeclarationCursor::new(*cursor);
    let signature = parse_trait_requirement_signature_syntax(
        &mut declaration_cursor,
        context.string_table,
        method_path,
        context.path_fork,
        context.pending_defaults,
    )?;
    *cursor = declaration_cursor.canonical_cursor();

    // Every non-empty requirement must start with `This` or `~This`.
    if let Some(first_param) = signature.parameters.first() {
        let param_name = context
            .path_fork
            .component(first_param.id)
            .map(|id| context.string_table.resolve(id))
            .unwrap_or("");
        if param_name != "This" {
            return Err(HeaderParseFailure::Diagnostic(
                names_declarations::invalid_signature_member(
                    InvalidSignatureMemberReason::TraitReceiverMustBeThis,
                    first_param.span,
                ),
            ));
        }
    } else {
        return Err(HeaderParseFailure::Diagnostic(
            names_declarations::invalid_signature_member(
                InvalidSignatureMemberReason::TraitReceiverMustBeThis,
                Some(name_span),
            ),
        ));
    }

    Ok(signature)
}
