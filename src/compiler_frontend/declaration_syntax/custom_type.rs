//! Retained Custom Type declarations: common fields and optional variant payloads.
//!
//! This parser owns each parenthesised declaration once. Default expressions remain
//! source-owned token ranges for the header publisher and later semantic resolution.

use super::DeclarationCursor;
use super::signature_members::{
    PendingSignatureDefault, SignatureMemberContext, SignatureMemberParseOutputs,
    SignatureMemberSyntax, parse_signature_members_syntax,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, names_declarations, token_lexical,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    CapacityResource, CompilerStage, DiagnosticToken, InvalidChoiceVariantReason,
};
use crate::compiler_frontend::headers::HeaderParseFailure;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::identifier_policy::{
    IdentifierNamingKind, ensure_not_keyword_shadow_identifier, validate_identifier_naming,
};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathIdRemap, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringIdRemap, StringTable};
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::utilities::token_scan::{
    NestingDepth, UnclosedDelimiter, unclosed_delimiter_eof_diagnostic,
};
use rustc_hash::FxHashMap;

/// A non-identifier path segment keeps payload owners distinct from common fields,
/// even when a variant and an uncased common field have the same spelling.
pub(crate) const VARIANT_NAMESPACE: &str = "::";

#[derive(Clone, Debug, Default)]
pub struct CustomTypeSyntax {
    pub fields: Vec<SignatureMemberSyntax>,
    pub variants: Vec<CustomVariantSyntax>,
    /// First rejected bare field assignment in the declaration tree, classified during binding.
    pub(crate) untyped_field_reference: Option<Box<UntypedFieldReference>>,
}

#[derive(Clone, Debug)]
pub(crate) struct UntypedFieldReference {
    pub(crate) name: StringId,
    pub(crate) name_span: Option<SourceSpan>,
    pub(crate) reference: DiagnosticToken,
    pub(crate) reference_span: Option<SourceSpan>,
}

#[derive(Clone, Debug)]
pub struct CustomVariantSyntax {
    pub id: StringId,
    pub fields: Vec<SignatureMemberSyntax>,
    pub span: Option<SourceSpan>,
}

impl CustomTypeSyntax {
    /// Children precede their receiving field so a single walk can publish complete defaults.
    pub(crate) fn visit_definitions<'a, E>(
        &'a self,
        owner: PathId,
        origin: Option<SourceSpan>,
        visit: &mut impl FnMut(PathId, &'a Self, Option<SourceSpan>) -> Result<(), E>,
    ) -> Result<(), E> {
        for member in self.all_fields() {
            if let super::signature_members::SignatureMemberKind::Inline(child) = &member.kind {
                child.visit_definitions(member.id, member.span, visit)?;
            }
        }
        visit(owner, self, origin)
    }

    /// A field-only empty child supplies a default even without an authored expression.
    pub(crate) fn has_field_defaults(&self) -> bool {
        self.all_fields().any(|field| field.default.is_some() || matches!(
            &field.kind, super::signature_members::SignatureMemberKind::Inline(child)
                if (child.fields.is_empty() && child.variants.is_empty()) || child.has_field_defaults()
        ))
    }

    pub(crate) fn all_fields(&self) -> impl Iterator<Item = &SignatureMemberSyntax> {
        self.fields
            .iter()
            .chain(self.variants.iter().flat_map(|variant| &variant.fields))
    }

    pub fn remap_string_ids(&mut self, remap: &StringIdRemap) {
        if let Some(field) = &mut self.untyped_field_reference {
            field.name = remap.get(field.name);
            field.reference.remap_string_ids(remap);
        }
        for field in &mut self.fields {
            field.remap_string_ids(remap);
        }
        for variant in &mut self.variants {
            variant.id = remap.get(variant.id);
            for field in &mut variant.fields {
                field.remap_string_ids(remap);
            }
        }
    }

    pub fn remap_path_ids(&mut self, remap: &PathIdRemap) {
        for field in &mut self.fields {
            field.remap_path_ids(remap);
        }
        for variant in &mut self.variants {
            for field in &mut variant.fields {
                field.remap_path_ids(remap);
            }
        }
    }

    pub fn validate_required_source_prefixes(
        &self,
        source: PathId,
        paths: &PathInternerFork,
    ) -> Result<(), InfrastructureFailure> {
        for field in &self.fields {
            field.validate_required_source_prefix(source, paths)?;
        }
        for variant in &self.variants {
            for field in &variant.fields {
                field.validate_required_source_prefix(source, paths)?;
            }
        }
        Ok(())
    }
}

/// Entry is the opening parenthesis; success leaves the cursor after its closer.
pub(crate) fn parse_custom_type_shell(
    cursor: &mut DeclarationCursor<'_>,
    strings: &mut StringTable,
    owner: PathId,
    paths: &mut PathInternerFork,
    pending_defaults: &mut Vec<PendingSignatureDefault>,
) -> Result<CustomTypeSyntax, HeaderParseFailure> {
    let mut outputs = SignatureMemberParseOutputs {
        path_fork: paths,
        pending_defaults,
        has_defaults: false,
        untyped_field_reference: None,
    };
    let mut declaration = parse_custom_type_nested(cursor, strings, &mut outputs, owner, 0)?;
    declaration.untyped_field_reference = outputs.untyped_field_reference.map(Box::new);
    Ok(declaration)
}

/// A bare reference is always an invalid field. Skip remaining siblings without
/// replacing its diagnostic, retaining the closer for the owning declaration.
fn recover_rejected_fields(cursor: &mut DeclarationCursor<'_>, mut depth: NestingDepth) {
    while let Some(token) = cursor.current_token_ref() {
        let tag = token.tag();
        if tag == TokenTag::EOF || (depth.is_top_level() && tag == TokenTag::CLOSE_PARENTHESIS) {
            break;
        }
        depth.step_tag(tag);
        cursor.advance();
    }
}

// One budget covers inline children and callback heads so their combined walk is bounded too.
const MAX_CUSTOM_TYPE_DEPTH: u8 = 32;

pub(super) fn parse_custom_type_nested(
    cursor: &mut DeclarationCursor<'_>,
    strings: &mut StringTable,
    outputs: &mut SignatureMemberParseOutputs<'_>,
    owner: PathId,
    depth: u8,
) -> Result<CustomTypeSyntax, HeaderParseFailure> {
    if cursor.current_tag() != TokenTag::OPEN_PARENTHESIS {
        let found = cursor.current_diagnostic_token(strings).map_err(|error| {
            InfrastructureFailure::malformed_token_projection(
                "custom type opener diagnostic",
                error,
            )
        })?;
        return Err(token_lexical::expected_token_from_projections(
            DiagnosticToken::from_static_tag(TokenTag::OPEN_PARENTHESIS),
            found,
            cursor.current_span(),
        )
        .into());
    }
    let opening = cursor.current_span().ok_or_else(|| {
        InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "custom type opener has no source span",
        )
    })?;
    if depth >= MAX_CUSTOM_TYPE_DEPTH {
        return Err(token_lexical::compiler_capacity_exceeded(
            CapacityResource::CustomTypeNesting,
            Some(opening),
        )
        .into());
    }
    cursor.advance();
    let fields = parse_signature_members_syntax(
        cursor,
        strings,
        outputs,
        SignatureMemberContext::StructField,
        owner,
        depth,
    )?;
    if outputs.untyped_field_reference.is_some() {
        recover_rejected_fields(cursor, NestingDepth::default());
    }
    let mut variants = Vec::new();
    if cursor.current_tag() == TokenTag::COLON {
        cursor.advance();
        let common_names: FxHashMap<_, _> = fields
            .iter()
            .filter_map(|field| {
                outputs
                    .path_fork
                    .component(field.id)
                    .map(|name| (name, field.span))
            })
            .collect();
        let mut seen = FxHashMap::default();
        let mut expecting_variant = true;
        loop {
            cursor.skip_newlines();
            let span = cursor.current_span();
            match cursor.current_tag() {
                TokenTag::EOF => {
                    return Err(unclosed_delimiter_eof_diagnostic(
                        Some(UnclosedDelimiter::Parenthesis(opening)),
                        span,
                        None,
                        strings,
                    )
                    .into());
                }
                TokenTag::CLOSE_PARENTHESIS => {
                    if variants.is_empty() {
                        return Err(choices_control_flow::invalid_choice_variant(
                            InvalidChoiceVariantReason::MissingVariants,
                            None,
                            None,
                            vec![],
                            span,
                        )
                        .into());
                    }
                    break;
                }
                TokenTag::COMMA if !expecting_variant => {
                    cursor.advance();
                    expecting_variant = true;
                }
                TokenTag::SYMBOL if expecting_variant => {
                    let id = cursor
                        .current_string_id_in(strings)
                        .map_err(HeaderParseFailure::Infrastructure)?
                        .ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::HeaderParsing,
                                "variant symbol has no string payload",
                            )
                        })?;
                    ensure_not_keyword_shadow_identifier(id, span, strings)?;
                    if let Some(first) = seen.get(&id) {
                        return Err(names_declarations::duplicate_declaration(id, span)
                            .with_label(Some(*first), Some(LabelDraftMessage::PreviousDeclaration))
                            .into());
                    }
                    if let Some(span) = span {
                        seen.insert(id, span);
                    }
                    validate_identifier_naming(id, span, IdentifierNamingKind::TypeLike, strings)?;
                    cursor.advance();
                    cursor.skip_newlines();
                    let payload = if cursor.current_tag() == TokenTag::ASSIGN {
                        cursor.advance();
                        cursor.skip_newlines();
                        if cursor.current_tag() != TokenTag::OPEN_PARENTHESIS {
                            return Err(
                                super::declaration_shell_token_error(cursor, strings)?.into()
                            );
                        }
                        let payload_opening = cursor.current_span().ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::HeaderParsing,
                                "variant payload opener has no source span",
                            )
                        })?;
                        let path = outputs
                            .path_fork
                            .try_intern_child(owner, strings.intern(VARIANT_NAMESPACE))
                            .and_then(|namespace| outputs.path_fork.try_intern_child(namespace, id))
                            .ok_or_else(|| {
                                token_lexical::compiler_capacity_exceeded(
                                    CapacityResource::PathNodes,
                                    span,
                                )
                            })?;
                        cursor.advance();
                        cursor.skip_newlines();
                        let payload = parse_signature_members_syntax(
                            cursor,
                            strings,
                            outputs,
                            SignatureMemberContext::ChoicePayloadField,
                            path,
                            depth,
                        )?;
                        if outputs.untyped_field_reference.is_some() {
                            // Keep the parsed prefix: segmented defaults already queued for
                            // these fields must remain paired with their retained owners.
                            variants.push(CustomVariantSyntax {
                                id,
                                fields: payload,
                                span,
                            });
                            // Recover past both the payload and all remaining variants.
                            let mut depth = NestingDepth::default();
                            depth.step_tag(TokenTag::OPEN_PARENTHESIS);
                            recover_rejected_fields(cursor, depth);
                            break;
                        }
                        if cursor.current_tag() == TokenTag::EOF {
                            return Err(unclosed_delimiter_eof_diagnostic(
                                Some(UnclosedDelimiter::Parenthesis(payload_opening)),
                                cursor.current_span(),
                                None,
                                strings,
                            )
                            .into());
                        }
                        if cursor.current_tag() != TokenTag::CLOSE_PARENTHESIS {
                            return Err(
                                super::declaration_shell_token_error(cursor, strings)?.into()
                            );
                        }
                        if payload.is_empty() {
                            return Err(choices_control_flow::invalid_choice_variant(
                                InvalidChoiceVariantReason::EmptyRecordBody,
                                None,
                                None,
                                vec![],
                                span,
                            )
                            .into());
                        }
                        cursor.advance();
                        for field in &payload {
                            let name = outputs.path_fork.component(field.id).ok_or_else(|| {
                                InfrastructureFailure::internal(
                                    CompilerStage::HeaderParsing,
                                    "payload field has no name",
                                )
                            })?;
                            if let Some(common_span) = common_names.get(&name) {
                                return Err(names_declarations::duplicate_declaration(
                                    name, field.span,
                                )
                                .with_label(
                                    *common_span,
                                    Some(LabelDraftMessage::PreviousDeclaration),
                                )
                                .into());
                            }
                        }
                        payload
                    } else {
                        Vec::new()
                    };
                    variants.push(CustomVariantSyntax {
                        id,
                        fields: payload,
                        span,
                    });
                    expecting_variant = false;
                }
                _ if !expecting_variant => {
                    let found = cursor.current_diagnostic_token(strings).map_err(|error| {
                        InfrastructureFailure::malformed_token_projection(
                            "variant separator diagnostic",
                            error,
                        )
                    })?;
                    return Err(token_lexical::expected_token_from_projections(
                        DiagnosticToken::from_static_tag(TokenTag::COMMA),
                        found,
                        span,
                    )
                    .into());
                }
                _ => return Err(super::declaration_shell_token_error(cursor, strings)?.into()),
            }
        }
    }
    if cursor.current_tag() == TokenTag::EOF {
        return Err(unclosed_delimiter_eof_diagnostic(
            Some(UnclosedDelimiter::Parenthesis(opening)),
            cursor.current_span(),
            None,
            strings,
        )
        .into());
    }
    if cursor.current_tag() != TokenTag::CLOSE_PARENTHESIS {
        return Err(super::declaration_shell_token_error(cursor, strings)?.into());
    }
    cursor.advance();
    Ok(CustomTypeSyntax {
        fields,
        variants,
        untyped_field_reference: None,
    })
}
