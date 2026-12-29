//! Custom Type pattern parsing.
//!
//! Resolves optional variant tags and common or payload field selectors against the
//! subject's declaration. A common-only pattern does not select a variant.

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::field_access::private_field_error;
use crate::compiler_frontend::ast::numeric_construction::PendingChoicePattern;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, names_declarations, token_lexical,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    DeferredFeatureReason, InvalidFieldAccessReason, InvalidMatchPatternReason,
};
use crate::compiler_frontend::datatypes::definitions::{CustomVariantDefinition, FieldDefinition};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::{NominalTypeId, TypeId};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::identifier_policy::{
    IdentifierNamingKind, ensure_bindable_name, validate_identifier_naming,
};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::TokenTag;

use rustc_hash::FxHashMap;

use super::diagnostics::reject_deferred_pattern_lead_token;
use super::types::{
    CaptureSelector, CustomCapture, MatchPattern, ParsedCustomCapture, ParsedCustomPattern,
};

/// Typed result for choice-pattern parsing.
///
/// Diagnosed failures travel as drafts; retained-table and other compiler invariant failures
/// travel through the infrastructure lane without being reclassified.
type ChoicePatternResult<T> = Result<T, ExpressionParseError>;

/// Resolve the optional tag and named field selectors on the subject's member view.
/// A common-only pattern does not inspect the tag.
#[allow(
    clippy::too_many_arguments,
    reason = "pattern parsing borrows its subject members, scope and independent frontend stores"
)]
pub fn parse_custom_pattern(
    token_stream: &mut AstCursor,
    match_context: &ScopeContext,
    choice_nominal_path: &PathId,
    type_environment: &TypeEnvironment,
    variants: &[CustomVariantDefinition],
    common_fields: &[FieldDefinition],
    string_table: &mut StringTable,
    path_fork: &PathInternerFork,
) -> ChoicePatternResult<ParsedCustomPattern> {
    if token_stream.current_tag() != TokenTag::TYPE_PARAMETER_BRACKET
        && let Some(diagnostic) = reject_deferred_pattern_lead_token(token_stream)
    {
        return Err(diagnostic.into());
    }

    let (variant, tag, span) = if token_stream.current_tag() == TokenTag::TYPE_PARAMETER_BRACKET {
        (None, None, Some(token_stream.current_span()))
    } else {
        let (name, span, qualifier) = parse_variant_name(
            token_stream,
            match_context,
            choice_nominal_path,
            type_environment,
            path_fork,
            string_table,
        )?;
        let index = resolve_variant_to_tag(variants, name, span, || {
            qualifier.or_else(|| {
                choice_visible_name(
                    match_context,
                    choice_nominal_path,
                    type_environment,
                    path_fork,
                    string_table,
                )
            })
        })?;
        (Some(name), Some(index), span)
    };
    let payload = tag
        .map(|index| variants[index].payload.as_ref())
        .unwrap_or_default();
    let captures = parse_custom_captures(
        token_stream,
        common_fields,
        payload,
        match_context,
        type_environment,
        string_table,
        path_fork,
    )?;
    Ok(ParsedCustomPattern {
        variant,
        tag,
        captures,
        span,
    })
}

/// Build one pending choice arm's pattern once its subject instance is selected.
///
/// Keeps the optional tag and capture selectors fixed at parse time. Common selectors read
/// the selected instance's common fields; payload selectors read its selected variant.
pub(in crate::compiler_frontend::ast::statements) fn finish_pending_choice_pattern(
    pattern: PendingChoicePattern,
    subject_type_id: TypeId,
    type_environment: &TypeEnvironment,
) -> ChoicePatternResult<MatchPattern> {
    let mut captures = Vec::with_capacity(pattern.captures.len());
    for capture in pattern.captures {
        let field = match capture.selector {
            CaptureSelector::Common(index) => type_environment
                .fields_for(subject_type_id)
                .and_then(|fields| fields.get(index)),
            CaptureSelector::Payload(index) => pattern.tag.and_then(|tag| {
                type_environment
                    .variants_for(subject_type_id)
                    .and_then(|variants| variants.get(tag))
                    .and_then(|variant| variant.payload.get(index))
            }),
        }
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "a pending custom capture names a missing field",
            )
        })?;
        captures.push(CustomCapture {
            selector: capture.selector,
            mutable: capture.mutable,
            type_id: field.type_id,
            binding_path: capture.binding_path,
            span: capture.span,
            binding_span: capture.binding_span,
        });
    }
    Ok(MatchPattern::Custom {
        tag: pattern.tag,
        captures,
        span: pattern.span,
    })
}

fn parse_custom_captures(
    token_stream: &mut AstCursor,
    common_fields: &[FieldDefinition],
    payload_fields: &[FieldDefinition],
    context: &ScopeContext,
    type_environment: &TypeEnvironment,
    string_table: &mut StringTable,
    path_fork: &PathInternerFork,
) -> ChoicePatternResult<Vec<ParsedCustomCapture>> {
    if token_stream.current_tag() == TokenTag::OPEN_PARENTHESIS {
        return Err(choices_control_flow::invalid_match_pattern(
            InvalidMatchPatternReason::ParenthesisedCapture,
            None,
            None,
            Some(token_stream.current_span()),
        )
        .into());
    }
    if token_stream.current_tag() != TokenTag::TYPE_PARAMETER_BRACKET {
        return Ok(Vec::new());
    }
    token_stream.advance();
    let mut captures = Vec::new();
    let mut seen_fields = FxHashMap::default();
    let mut seen_names = FxHashMap::default();
    loop {
        token_stream.skip_newlines();
        let span = Some(token_stream.current_span());
        if token_stream.current_tag() == TokenTag::TYPE_PARAMETER_BRACKET {
            if captures.is_empty() {
                return Err(choices_control_flow::invalid_match_pattern(
                    InvalidMatchPatternReason::CaptureBindingMustBeFieldName,
                    None,
                    None,
                    span,
                )
                .into());
            }
            token_stream.advance();
            break;
        }
        let mutable = token_stream.current_tag() == TokenTag::MUTABLE;
        if mutable {
            token_stream.advance();
        }
        let field_span = Some(token_stream.current_span());
        if let Some(diagnostic) = reject_deferred_pattern_lead_token(token_stream) {
            return Err(diagnostic.into());
        }
        if token_stream.current_tag() != TokenTag::SYMBOL {
            return Err(choices_control_flow::invalid_match_pattern(
                InvalidMatchPatternReason::CaptureBindingMustBeFieldName,
                None,
                None,
                field_span,
            )
            .into());
        }
        let name = token_stream
            .current_string_id_in(string_table)?
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "capture field lacks a name",
                )
            })?;
        token_stream.advance();
        let has_alias = token_stream.current_tag() == TokenTag::AS;
        let (binding_name, binding_span) = if has_alias {
            token_stream.advance();
            let binding_span = Some(token_stream.current_span());
            if token_stream.current_tag() != TokenTag::SYMBOL {
                return Err(choices_control_flow::invalid_match_pattern(
                    InvalidMatchPatternReason::ExpectedLocalBindingAfterAs,
                    None,
                    None,
                    binding_span,
                )
                .into());
            }
            let binding = token_stream
                .current_string_id_in(string_table)?
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "capture alias lacks a name",
                    )
                })?;
            token_stream.advance();
            (binding, binding_span)
        } else {
            (name, field_span)
        };
        if token_stream.current_tag() == TokenTag::ASSIGN {
            return Err(choices_control_flow::invalid_match_pattern(
                InvalidMatchPatternReason::CaptureAssignment,
                None,
                None,
                Some(token_stream.current_span()),
            )
            .into());
        }
        if token_stream.current_tag() == TokenTag::OPEN_PARENTHESIS {
            return Err(names_declarations::deferred_feature_reason(
                DeferredFeatureReason::NestedPayloadPattern,
                Some(token_stream.current_span()),
            )
            .into());
        }
        if let Some(previous) = seen_fields.insert(name, field_span) {
            return Err(choices_control_flow::invalid_match_pattern(
                InvalidMatchPatternReason::DuplicateSelectedField,
                Some(name),
                None,
                field_span,
            )
            .with_label(previous, Some(LabelDraftMessage::EarlierSelectedField))
            .into());
        }
        let common = common_fields
            .iter()
            .position(|field| path_fork.component(field.name) == Some(name));
        let selected = common
            .map(|index| (CaptureSelector::Common(index), &common_fields[index]))
            .or_else(|| {
                payload_fields
                    .iter()
                    .position(|field| path_fork.component(field.name) == Some(name))
                    .map(|index| (CaptureSelector::Payload(index), &payload_fields[index]))
            });
        let Some((selector, field)) = selected else {
            return Err(choices_control_flow::invalid_match_pattern(
                InvalidMatchPatternReason::UnknownSelectedField,
                Some(name),
                None,
                field_span,
            )
            .into());
        };
        let rejection = if !context.can_access_field(type_environment, field.name) {
            Some(InvalidFieldAccessReason::PrivateField)
        } else if !has_alias && type_environment.is_private_field(field.name) {
            Some(InvalidFieldAccessReason::PrivateCaptureNeedsAlias)
        } else {
            None
        };
        if let Some(reason) = rejection {
            return Err(private_field_error(
                type_environment,
                field.name,
                field.span,
                field_span,
                reason,
            )
            .into());
        }
        if let Some(previous) = seen_names.insert(binding_name, binding_span) {
            return Err(choices_control_flow::invalid_match_pattern(
                InvalidMatchPatternReason::DuplicateCaptureBinding,
                Some(binding_name),
                None,
                binding_span,
            )
            .with_label(previous, Some(LabelDraftMessage::EarlierCaptureBinding))
            .into());
        }
        ensure_bindable_name(binding_name, binding_span, string_table)?;
        validate_identifier_naming(
            binding_name,
            binding_span,
            IdentifierNamingKind::ValueLike,
            string_table,
        )?;
        captures.push(ParsedCustomCapture {
            binding_name,
            selector,
            mutable,
            type_id: field.type_id,
            span: field_span,
            binding_span,
        });
        token_stream.skip_newlines();
        if token_stream.current_tag() == TokenTag::COMMA {
            token_stream.advance();
        } else if token_stream.current_tag() != TokenTag::TYPE_PARAMETER_BRACKET {
            return Err(choices_control_flow::invalid_match_pattern(
                InvalidMatchPatternReason::CustomCaptureContinuation,
                None,
                None,
                Some(token_stream.current_span()),
            )
            .into());
        }
    }
    Ok(captures)
}

/// Parse a bare or qualified variant name, retaining its authored qualifier.
fn parse_variant_name(
    token_stream: &mut AstCursor,
    match_context: &ScopeContext,
    choice_nominal_path: &PathId,
    type_environment: &TypeEnvironment,
    path_fork: &PathInternerFork,
    string_table: &mut StringTable,
) -> ChoicePatternResult<(StringId, Option<SourceSpan>, Option<StringId>)> {
    match token_stream.current_tag() {
        TokenTag::SYMBOL => {
            let first_name = token_stream
                .current_string_id_in(string_table)?
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "choice variant symbol had no string payload",
                    )
                })?;
            let first_span = Some(token_stream.current_span());
            token_stream.advance();

            if token_stream.current_tag() == TokenTag::DOUBLE_COLON {
                if let Some(gap) = token_stream.current_choice_variant_separator_gap() {
                    return Err(token_lexical::invalid_choice_variant_spacing(
                        gap,
                        Some(token_stream.current_span()),
                    )
                    .into());
                }

                let subject_nominal = type_environment.nominal_id_for_path(choice_nominal_path);
                if subject_nominal.is_none()
                    || visible_qualifier_nominal_id(match_context, type_environment, first_name)
                        != subject_nominal
                {
                    return Err(choices_control_flow::invalid_match_pattern(
                        InvalidMatchPatternReason::QualifierDoesNotMatchScrutinee,
                        Some(first_name),
                        choice_visible_name(
                            match_context,
                            choice_nominal_path,
                            type_environment,
                            path_fork,
                            string_table,
                        ),
                        first_span,
                    )
                    .into());
                }

                token_stream.advance();

                if token_stream.current_tag() != TokenTag::SYMBOL {
                    return Err(choices_control_flow::invalid_match_pattern(
                        InvalidMatchPatternReason::ExpectedVariantNameAfterQualifier,
                        None,
                        None,
                        Some(token_stream.current_span()),
                    )
                    .into());
                }
                let qualified_variant_name = token_stream
                    .current_string_id_in(string_table)?
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "qualified choice variant symbol had no string payload",
                        )
                    })?;
                let qualified_span = Some(token_stream.current_span());
                token_stream.advance();
                Ok((qualified_variant_name, qualified_span, Some(first_name)))
            } else {
                Ok((first_name, first_span, None))
            }
        }

        // Literal tokens are not valid as choice variant names.
        TokenTag::NUMERIC_LITERAL
        | TokenTag::BOOL_LITERAL
        | TokenTag::CHAR_LITERAL
        | TokenTag::STRING_SLICE_LITERAL
        | TokenTag::NEGATIVE => Err(choices_control_flow::invalid_match_pattern(
            InvalidMatchPatternReason::MustUseVariantNamesNotLiterals,
            None,
            None,
            Some(token_stream.current_span()),
        )
        .into()),
        _ => Err(choices_control_flow::invalid_match_pattern(
            InvalidMatchPatternReason::MustStartWithVariantName,
            None,
            None,
            Some(token_stream.current_span()),
        )
        .into()),
    }
}

/// Resolve a source-visible nominal qualifier through the consumer's registered path.
pub(in crate::compiler_frontend::ast::statements) fn visible_qualifier_nominal_id(
    match_context: &ScopeContext,
    type_environment: &TypeEnvironment,
    qualifier: StringId,
) -> Option<NominalTypeId> {
    if let Some(visibility) = &match_context.file_visibility {
        return visibility
            .visible_source_names
            .get(&qualifier)
            .and_then(|target| type_environment.nominal_id_for_path(target.local_path()));
    }
    let reference = match_context.get_reference(&qualifier)?;
    type_environment.nominal_id_for_path(&reference.ready_declaration()?.id)
}

/// Look up a variant name in the declared choice variant list and return its positional tag.
///
/// WHY: separating semantic resolution from token parsing produces clearer control flow
/// and keeps the error-construction logic for unknown variants in one place. The scrutinee
/// display name is resolved only when the variant is unknown.
fn resolve_variant_to_tag(
    variants: &[CustomVariantDefinition],
    variant_name: StringId,
    variant_span: Option<SourceSpan>,
    scrutinee_name: impl FnOnce() -> Option<StringId>,
) -> ChoicePatternResult<usize> {
    let Some(variant_index) = variants
        .iter()
        .position(|variant| variant.name == variant_name)
    else {
        return Err(choices_control_flow::invalid_match_pattern_with_names(
            InvalidMatchPatternReason::UnknownVariant,
            Some(variant_name),
            scrutinee_name(),
            variants.iter().map(|variant| variant.name).collect(),
            variant_span,
        )
        .into());
    };

    Ok(variant_index)
}

/// Resolves a visible choice name as the current file spells it.
///
/// WHY: an aliased import should be named by the local spelling the author wrote.
fn choice_visible_name(
    match_context: &ScopeContext,
    choice_nominal_path: &PathId,
    type_environment: &TypeEnvironment,
    path_fork: &PathInternerFork,
    string_table: &StringTable,
) -> Option<StringId> {
    let nominal = type_environment.nominal_id_for_path(choice_nominal_path)?;
    let preferred = path_fork.component(*choice_nominal_path);
    if let Some(visibility) = &match_context.file_visibility {
        if preferred.is_some_and(|name| {
            visible_qualifier_nominal_id(match_context, type_environment, name) == Some(nominal)
        }) {
            return preferred;
        }
        return visibility
            .visible_source_names
            .iter()
            .filter(|(_, target)| {
                type_environment.nominal_id_for_path(target.local_path()) == Some(nominal)
            })
            .map(|(name, _)| *name)
            .min_by(|left, right| {
                string_table
                    .resolve(*left)
                    .cmp(string_table.resolve(*right))
            });
    }
    preferred.filter(|name| {
        visible_qualifier_nominal_id(match_context, type_environment, *name) == Some(nominal)
    })
}
