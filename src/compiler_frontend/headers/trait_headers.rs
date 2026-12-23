//! Header-stage trait declaration and conformance syntax parsing.
//!
//! WHAT: owns parsing of trait declaration shells (`TRAIT = { ... }`) and conformance shells
//!       (`Type must TRAIT` / `Type of Generic must TRAIT`) discovered during header parsing.
//! WHY: extracting these helpers keeps `header_dispatch.rs` focused on top-level declaration
//!      dispatch/orchestration, while trait-specific syntax rules live in one focused module.
//!      This module parses syntax shells only; semantic trait resolution and evidence validation
//!      are owned by AST.

use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::compiler_messages::{
    CapacityResource, DiagnosticToken, InvalidConstraintUseReason, InvalidDeclarationReason,
    InvalidSignatureMemberReason, SourceScopeConstruct,
};
use crate::compiler_frontend::declaration_syntax::DeclarationCursor;
use crate::compiler_frontend::declaration_syntax::signature_members::{
    deferred_suspension_constraint, misplaced_constraint, parse_head_constraints,
    parse_trait_requirement_signature_syntax,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::identifier_policy::{
    IdentifierNamingKind, ensure_bindable_name, validate_identifier_naming,
};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::{TokenCursor, TokenRef, TokenTag};
use crate::compiler_frontend::traits::syntax::{
    ConformanceTargetKind, ConformanceTargetSyntax, TraitConformanceSyntax, TraitDeclarationSyntax,
    TraitIncompatibilitySyntax, TraitReferenceSyntax, TraitRequirementSyntax,
};

use crate::compiler_frontend::headers::types::{HeaderBuildContext, HeaderParseFailure};
/// Two-lane result for trait-header parsing.
///
/// WHAT: gives every trait declaration, requirement, conformance, specialized-target,
///      incompatibility and trait-name validation helper one small error boundary that keeps
///      authored-source diagnostics separate from internal compiler-state failures.
/// WHY: the signature-member boundary already carries both lanes, so trait-header
///      parsing propagates them directly across its delegation steps. The
///      header-dispatch boundary also uses two lanes, so callers stay in sync.
type TraitHeaderResult<T> = Result<T, HeaderParseFailure>;

fn cursor_span(cursor: &TokenCursor<'_>) -> Option<SourceSpan> {
    cursor.current().map(TokenRef::source_span)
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
    source_order: usize,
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
            requirements.push(parse_trait_requirement(cursor, trait_path, context)?);
        }
        needs_comma = !needs_comma;
    }

    if requirements.is_empty() && !constraints.is_empty() {
        return Err(misplaced_constraint(
            &mut first_constraint,
            context.string_table,
            InvalidConstraintUseReason::TraitWithoutRequirement,
        ));
    }

    // Suspension waits for the whole declaration, so grammar errors report first.
    let mut levels = std::iter::once(&constraints).chain(
        requirements
            .iter()
            .map(|requirement| &requirement.signature.constraints),
    );
    if let Some(deferred) = levels.find_map(deferred_suspension_constraint) {
        return Err(deferred.into());
    }

    Ok(TraitDeclarationSyntax {
        name: declaration_name,
        name_span,
        source_order,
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
        return Err(HeaderParseFailure::Diagnostic(
            token_lexical::unexpected_token_in_declaration(None),
        ));
    };
    let name_span = first.source_span();
    if first.tag() != TokenTag::SYMBOL {
        return Err(HeaderParseFailure::Diagnostic(
            token_lexical::unexpected_token_in_declaration(Some(name_span)),
        ));
    }
    let method_name = checked_symbol_id(first, context.string_table)?;
    ensure_bindable_name(method_name, Some(name_span), context.string_table)?;
    validate_identifier_naming(
        method_name,
        Some(name_span),
        IdentifierNamingKind::ValueLike,
        context.string_table,
    )?;
    let _ = cursor.advance();

    if cursor
        .current()
        .is_none_or(|token| token.tag() != TokenTag::OPEN_CURLY)
    {
        return Err(HeaderParseFailure::Diagnostic(
            token_lexical::unexpected_token_in_declaration(cursor_span(cursor)),
        ));
    }

    // Requirement-member identifiers are retained declaration syntax, so they must live below
    // the same source-owned prefix as every other header path. The trait and method suffixes
    // keep members from distinct requirements distinct without inventing a parallel namespace.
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

    Ok(TraitRequirementSyntax {
        name: method_name,
        name_span,
        signature,
        span: name_span,
    })
}

// ------------------------
//  Trait conformance parsing
// ------------------------

pub(super) fn parse_trait_conformance(
    cursor: &mut TokenCursor<'_>,
    target: ConformanceTargetSyntax,
    context: &mut HeaderBuildContext<'_>,
) -> TraitHeaderResult<TraitConformanceSyntax> {
    let mut traits = Vec::new();

    loop {
        let Some(current) = cursor.current() else {
            return Err(HeaderParseFailure::Diagnostic(
                names_declarations::invalid_declaration(
                    InvalidDeclarationReason::TraitConformanceMissingTrait,
                    Some(target.name),
                    None,
                ),
            ));
        };
        if current.tag() != TokenTag::SYMBOL {
            if traits.is_empty() {
                return Err(HeaderParseFailure::Diagnostic(
                    names_declarations::invalid_declaration(
                        InvalidDeclarationReason::TraitConformanceMissingTrait,
                        Some(target.name),
                        Some(current.source_span()),
                    ),
                ));
            }
            return Err(HeaderParseFailure::Diagnostic(
                token_lexical::unexpected_token_in_declaration(Some(current.source_span())),
            ));
        }
        let trait_name = checked_symbol_id(current, context.string_table)?;
        let trait_span = current.source_span();

        traits.push(TraitReferenceSyntax {
            name: trait_name,
            span: trait_span,
        });
        let _ = cursor.advance();

        match cursor.current().map(TokenRef::tag).unwrap_or(TokenTag::EOF) {
            TokenTag::COMMA => {
                let comma_span = cursor_span(cursor);
                let _ = cursor.advance();
                skip_cursor_newlines(cursor);

                // A comma may continue across newlines, but it must still be followed by a trait.
                if cursor
                    .current()
                    .is_none_or(|token| matches!(token.tag(), TokenTag::END | TokenTag::EOF))
                {
                    return Err(HeaderParseFailure::Diagnostic(
                        token_lexical::unexpected_trailing_comma(comma_span),
                    ));
                }
            }

            TokenTag::NEWLINE | TokenTag::EOF => break,

            TokenTag::END => {
                return Err(HeaderParseFailure::Diagnostic(
                    names_declarations::invalid_declaration(
                        InvalidDeclarationReason::TraitConformanceSemicolon,
                        Some(target.name),
                        cursor_span(cursor),
                    ),
                ));
            }

            _ => {
                return Err(HeaderParseFailure::Diagnostic(
                    token_lexical::unexpected_token_in_declaration(cursor_span(cursor)),
                ));
            }
        }
    }

    Ok(TraitConformanceSyntax { target, traits })
}

pub(super) fn parse_specialized_conformance_target(
    cursor: &mut TokenCursor<'_>,
    target_name: StringId,
    target_span: SourceSpan,
) -> TraitHeaderResult<ConformanceTargetSyntax> {
    let _ = cursor.advance(); // past `of`

    loop {
        match cursor.current().map(TokenRef::tag).unwrap_or(TokenTag::EOF) {
            TokenTag::MUST => {
                return Ok(ConformanceTargetSyntax {
                    name: target_name,
                    kind: ConformanceTargetKind::SpecializedGenericInstance,
                    span: target_span,
                });
            }

            TokenTag::NEWLINE | TokenTag::END | TokenTag::EOF => {
                return Err(HeaderParseFailure::Diagnostic(
                    token_lexical::unexpected_token_in_declaration(cursor_span(cursor)),
                ));
            }

            _ => {
                let _ = cursor.advance();
            }
        }
    }
}

pub(super) fn parse_trait_incompatibility(
    cursor: &mut TokenCursor<'_>,
    subject: TraitReferenceSyntax,
    source_order: usize,
    context: &mut HeaderBuildContext<'_>,
) -> TraitHeaderResult<TraitIncompatibilitySyntax> {
    let mut incompatible_traits = Vec::new();

    loop {
        let Some(current) = cursor.current() else {
            return Err(HeaderParseFailure::Diagnostic(
                names_declarations::invalid_declaration(
                    InvalidDeclarationReason::TraitIncompatibilityMissingTrait,
                    Some(subject.name),
                    None,
                ),
            ));
        };
        if current.tag() != TokenTag::SYMBOL {
            if incompatible_traits.is_empty() {
                return Err(HeaderParseFailure::Diagnostic(
                    names_declarations::invalid_declaration(
                        InvalidDeclarationReason::TraitIncompatibilityMissingTrait,
                        Some(subject.name),
                        Some(current.source_span()),
                    ),
                ));
            }
            return Err(HeaderParseFailure::Diagnostic(
                token_lexical::unexpected_token_in_declaration(Some(current.source_span())),
            ));
        }
        let trait_name = checked_symbol_id(current, context.string_table)?;
        let trait_span = current.source_span();

        incompatible_traits.push(TraitReferenceSyntax {
            name: trait_name,
            span: trait_span,
        });
        let _ = cursor.advance();

        match cursor.current().map(TokenRef::tag).unwrap_or(TokenTag::EOF) {
            TokenTag::COMMA => {
                let comma_span = cursor_span(cursor);
                let _ = cursor.advance();
                skip_cursor_newlines(cursor);

                if cursor
                    .current()
                    .is_none_or(|token| matches!(token.tag(), TokenTag::END | TokenTag::EOF))
                {
                    return Err(HeaderParseFailure::Diagnostic(
                        token_lexical::unexpected_trailing_comma(comma_span),
                    ));
                }
            }

            TokenTag::NEWLINE | TokenTag::EOF => break,

            TokenTag::END => {
                return Err(HeaderParseFailure::Diagnostic(
                    names_declarations::invalid_declaration(
                        InvalidDeclarationReason::TraitIncompatibilitySemicolon,
                        Some(subject.name),
                        cursor_span(cursor),
                    ),
                ));
            }

            _ => {
                return Err(HeaderParseFailure::Diagnostic(
                    token_lexical::unexpected_token_in_declaration(cursor_span(cursor)),
                ));
            }
        }
    }

    Ok(TraitIncompatibilitySyntax {
        subject,
        source_order,
        incompatible_traits,
    })
}

pub(super) fn conformance_header_path(
    target_path: PathId,
    span: SourceSpan,
    path_fork: &mut PathInternerFork,
    string_table: &mut StringTable,
) -> Result<PathId, HeaderParseFailure> {
    let name = string_table.intern(&format!("__trait_conformance_{:?}", span.local()));
    path_fork
        .try_intern_child(target_path, name)
        .ok_or_else(|| {
            HeaderParseFailure::Diagnostic(token_lexical::compiler_capacity_exceeded(
                CapacityResource::PathNodes,
                Some(span),
            ))
        })
}

pub(super) fn incompatibility_header_path(
    subject_path: PathId,
    span: SourceSpan,
    path_fork: &mut PathInternerFork,
    string_table: &mut StringTable,
) -> Result<PathId, HeaderParseFailure> {
    let name = string_table.intern(&format!("__trait_incompatibility_{:?}", span.local()));
    path_fork
        .try_intern_child(subject_path, name)
        .ok_or_else(|| {
            HeaderParseFailure::Diagnostic(token_lexical::compiler_capacity_exceeded(
                CapacityResource::PathNodes,
                Some(span),
            ))
        })
}
