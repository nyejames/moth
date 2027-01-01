//! Header declaration dispatch.
//!
//! WHAT: classifies one top-level declaration by the marker or syntax following its declaration name
//! and builds the concrete `HeaderKind` payload.
//! WHY: declaration-kind parsing is separate from per-file token walking and from dependency sorting.

use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow;
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::diagnostics::families::project_config;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    InvalidConfigReason, InvalidDeclarationReason, InvalidScopeLayoutReason,
    InvalidStatementPositionReason,
};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::generic_parameters::GenericParameterList;

use super::top_level_classifier::{
    SymbolStatementStart, classify_symbol_statement_start_at_source,
};
use crate::compiler_frontend::declaration_syntax::DeclarationCursor;
use crate::compiler_frontend::declaration_syntax::custom_type::parse_custom_type_shell;
use crate::compiler_frontend::declaration_syntax::declaration_shell::{
    DeclarationSyntax, parse_declaration_syntax,
};
use crate::compiler_frontend::declaration_syntax::parse_nominal_generic_names;
use crate::compiler_frontend::declaration_syntax::signature_members::{
    SignatureDependency, SignatureMemberSyntax, parse_function_signature_syntax_with_evaluation,
};

use crate::compiler_frontend::declaration_syntax::type_syntax::{
    ParsedNamedTypeReference, TypeAnnotationContext, TypeLineBreaks,
    collect_capacity_references_in_parsed_ref, for_each_named_type_in_parsed_ref,
    parse_type_annotation_cursor,
};

use super::trait_headers::{parse_trait_declaration, skip_cursor_newlines};
use crate::compiler_frontend::headers::HeaderParseFailure;
use crate::compiler_frontend::headers::ordering_hints::{
    collect_constant_type_hints, collect_named_type_ordering_hint, collect_slot_source_type_hints,
};
use crate::compiler_frontend::headers::reusable_generics::CandidateLimit;
use crate::compiler_frontend::headers::types::{
    Header, HeaderBuildContext, HeaderExportMode, HeaderKind, LocalDeclarationOrderingHint,
};
use crate::compiler_frontend::source::{SourceId, SourceSpan};
use crate::compiler_frontend::symbols::identifier_policy::{
    IdentifierNamingKind, ensure_bindable_name, validate_identifier_naming,
};
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::tokens::{
    SourceTokens, TokenCursor, TokenIndex, TokenRange, TokenRef, TokenTag,
};
use crate::compiler_frontend::traits::syntax::TraitRequirementSyntaxKind;
use crate::compiler_frontend::utilities::token_scan::{
    InitializerReference, RetainedDelimiters, TokenFactView, collect_scanned_symbol_references,
    skip_balanced_bracket,
};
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
#[allow(
    clippy::large_enum_variant,
    reason = "ordinary header dispatch must not allocate a separate declaration shell"
)]
pub(super) enum HeaderDispatch {
    Declaration {
        header: Header,
        modified_limit: Option<CandidateLimit>,
    },
    Unrestricted {
        opener: SourceSpan,
    },
}

/// Dispatches on the marker or syntax following the declaration name and delegates to the
/// corresponding shell parser.
pub(super) fn create_header(
    full_name: PathId,
    cursor: &mut TokenCursor<'_>,
    file_id: SourceId,
    metadata: HeaderDeclarationMetadata,
    context: &mut HeaderBuildContext<'_>,
) -> HeaderDispatchResult<HeaderDispatch> {
    let HeaderDeclarationMetadata {
        declaration_span,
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
    let mut kind: HeaderKind = HeaderKind::StartFunction { runs: Vec::new() };
    let mut declaration_path = full_name;
    let mut capacity_references: Vec<InitializerReference> = Vec::new();
    let mut modified_limit = None;
    let mut local_ordering_hints: HashSet<LocalDeclarationOrderingHint> = HashSet::new();
    let has_nominal_parameters = source_tag_at_cursor(cursor, file_id)? == TokenTag::OF;
    let generic_parameters = if has_nominal_parameters {
        let mut declaration_cursor = DeclarationCursor::new(*cursor);
        let parameters =
            parse_nominal_generic_names(&mut declaration_cursor, context.string_table)?;
        *cursor = declaration_cursor.canonical_cursor();
        parameters
    } else {
        GenericParameterList::default()
    };
    let mut current_tag = source_tag_at_cursor(cursor, file_id)?;
    let assignment = (current_tag == TokenTag::ASSIGN && !has_nominal_parameters).then(|| {
        classify_symbol_statement_start_at_source(
            cursor.source_tokens(),
            cursor.position().index(),
            context.string_table,
        )
    });
    let mut body_range = empty_token_range(cursor, file_id)?;

    // The independent `#` marker changes evaluation, not the braced callable grammar.
    let mut evaluation = CallableEvaluation::Runtime;
    if current_tag == TokenTag::HASH
        && source_next_tag(cursor, file_id)? == Some(TokenTag::OPEN_CURLY)
    {
        cursor.advance();
        current_tag = TokenTag::OPEN_CURLY;
        evaluation = CallableEvaluation::Const;
    }

    match current_tag {
        TokenTag::ASSIGN if assignment == Some(SymbolStatementStart::Requirements) => {
            cursor.advance(); // `=`
            skip_cursor_newlines(cursor);
            let opener = cursor_span(cursor, name_span);
            let declaration =
                parse_trait_declaration(cursor, full_name, name_span, declaration_name, context)?;
            if declaration.requirements.is_empty() {
                return Ok(HeaderDispatch::Unrestricted { opener });
            }
            ensure_bindable_name(declaration_name, Some(name_span), context.string_table)?;
            validate_identifier_naming(
                declaration_name,
                Some(name_span),
                IdentifierNamingKind::Trait,
                context.string_table,
            )?;

            for requirement in &declaration.requirements {
                match &requirement.kind {
                    TraitRequirementSyntaxKind::Field(annotation) => {
                        collect_type_ordering_hints(
                            annotation,
                            full_name,
                            context,
                            &mut local_ordering_hints,
                            &mut capacity_references,
                        )?;
                    }
                    TraitRequirementSyntaxKind::Method(signature) => {
                        for param in &signature.parameters {
                            collect_member_type_ordering_hints(
                                param,
                                full_name,
                                context,
                                &mut local_ordering_hints,
                                &mut capacity_references,
                            )?;
                        }
                        for ret in signature.ordinary_return_slots() {
                            collect_type_ordering_hints(
                                &ret.value.type_annotation,
                                full_name,
                                context,
                                &mut local_ordering_hints,
                                &mut capacity_references,
                            )?;
                        }
                    }
                }
            }

            kind = HeaderKind::Trait { declaration };
        }
        TokenTag::OPEN_CURLY => {
            let opening = source_token_at_index(
                cursor.source_tokens(),
                file_id,
                cursor.position().index(),
                "could not read the opening brace of a callable",
            )?;
            // The caller checks the naming convention after duplicates, which need the signature.
            ensure_bindable_name(declaration_name, Some(name_span), context.string_table)?;
            let (signature, cursor_position) = {
                let mut declaration_cursor = DeclarationCursor::new(*cursor);
                let signature = parse_function_signature_syntax_with_evaluation(
                    &mut declaration_cursor,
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

            // Parameters are children of the callable path, which a receiver moves.
            if let Some(path) = signature
                .parameters
                .first()
                .and_then(|parameter| context.path_fork.parent(parameter.id))
            {
                declaration_path = path;
            }

            // Local declaration-ordering hints come from parameter and return type references.
            for param in &signature.parameters {
                collect_member_type_ordering_hints(
                    param,
                    full_name,
                    context,
                    &mut local_ordering_hints,
                    &mut capacity_references,
                )?;
            }

            for ret in signature.ordinary_return_slots() {
                collect_type_ordering_hints(
                    &ret.value.type_annotation,
                    full_name,
                    context,
                    &mut local_ordering_hints,
                    &mut capacity_references,
                )?;
            }

            let body_start = DeclarationCursor::new(*cursor);
            body_range = capture_function_body_range_from_cursor(
                cursor,
                file_id,
                opening,
                context.string_table,
            )?;
            // A const function builds its slot loops while constants fold.
            if evaluation == CallableEvaluation::Const {
                collect_slot_source_type_hints(
                    body_start,
                    DeclarationCursor::new(*cursor).position(),
                    context,
                    &mut local_ordering_hints,
                )?;
            }

            kind = HeaderKind::Function {
                // Unlike nominal `of` lists, callable slots are established only during binding.
                generic_parameters: GenericParameterList::default(),
                signature,
            };
        }

        // `This` keyword outside trait declarations is invalid.
        TokenTag::TRAIT_THIS => {
            return Err(generics_traits_api::invalid_this_usage(crate::compiler_frontend::compiler_messages::InvalidThisUsageReason::OutsideTraitDeclaration,
            Some(cursor_span(cursor, declaration_span)),)
            .into());
        }

        TokenTag::ASSIGN
            if has_nominal_parameters || assignment == Some(SymbolStatementStart::Custom) =>
        {
            ensure_bindable_name(declaration_name, Some(name_span), context.string_table)?;
            validate_identifier_naming(
                declaration_name,
                Some(name_span),
                IdentifierNamingKind::TypeLike,
                context.string_table,
            )?;
            cursor.advance();
            let mut shell = DeclarationCursor::new(*cursor);
            shell.skip_newlines();
            let members = parse_custom_type_shell(
                &mut shell,
                context.string_table,
                full_name,
                context.path_fork,
                context.pending_defaults,
            )?;
            *cursor = shell.canonical_cursor();
            if let Some(closer) = cursor.parser_previous() {
                check_header_closer(cursor, closer.source_span())?;
            }
            for field in members.all_fields() {
                collect_member_type_ordering_hints(
                    field,
                    full_name,
                    context,
                    &mut local_ordering_hints,
                    &mut capacity_references,
                )?;
            }
            kind = HeaderKind::Custom {
                generic_parameters,
                members,
            };
        }
        TokenTag::ASSIGN => {}
        // `#` (Hash): compile-time constant declaration `name #= value` or `name #Type = value`.
        TokenTag::HASH => {
            let mut assignment = *cursor;
            let marker = assignment.advance().map(TokenRef::source_span);
            if assignment
                .advance()
                .is_some_and(|token| token.tag() == TokenTag::ASSIGN)
                && CandidateLimit::empty_braces(assignment).is_some()
            {
                return Err(names_declarations::invalid_declaration(
                    InvalidDeclarationReason::GenericRequiresEquals,
                    Some(declaration_name),
                    marker,
                )
                .into());
            }
            ensure_bindable_name(declaration_name, Some(name_span), context.string_table)?;

            let constant_header = create_constant_header_payload(
                &full_name,
                cursor,
                file_id,
                context,
                &mut local_ordering_hints,
                &mut capacity_references,
                config_input_span,
            )?;
            // A bare RHS may be a trait introduced by a later or imported declaration. Bound
            // classification checks its marker before applying the ordinary constant naming rule.
            modified_limit = constant_header
                .initializer_range
                .and_then(|range| CandidateLimit::from_single_token(cursor.source_tokens(), range));
            if modified_limit.is_none() {
                validate_identifier_naming(
                    declaration_name,
                    Some(name_span),
                    IdentifierNamingKind::ValueLike,
                    context.string_table,
                )?;
            }

            kind = HeaderKind::Constant {
                declaration: constant_header,
            };
        }

        // `as`: type alias declaration `Name as Type`
        TokenTag::AS => {
            ensure_bindable_name(declaration_name, Some(name_span), context.string_table)?;
            validate_identifier_naming(
                declaration_name,
                Some(name_span),
                IdentifierNamingKind::TypeLike,
                context.string_table,
            )?;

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

    Ok(HeaderDispatch::Declaration {
        header: Header {
            kind,
            file_role: context.file_role,
            export_mode,
            local_ordering_hints,
            name_span: Some(name_span),
            source_directives: Vec::new(),
            synthetic_content_payload: None,
            tokens: body_range,
            declaration_path,
            token_sequence: None,
            capacity_references,
        },
        modified_limit,
    })
}

fn collect_member_type_ordering_hints(
    member: &SignatureMemberSyntax,
    current_header_path: PathId,
    context: &mut HeaderBuildContext<'_>,
    local_ordering_hints: &mut HashSet<LocalDeclarationOrderingHint>,
    capacity_references: &mut Vec<InitializerReference>,
) -> Result<(), HeaderParseFailure> {
    member.visit_dependencies(&mut |dependency| match dependency {
        SignatureDependency::Type(annotation) => collect_type_ordering_hints(
            annotation,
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

        if let ParsedNamedTypeReference::Bare { name, .. } = type_reference
            && context.path_fork.component(current_header_path) == Some(name)
        {
            return;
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
            if let Some(diagnostic) = delimiters.unclosed_diagnostic(
                source,
                body_start,
                current.index(),
                Some(current.source_span()),
                string_table,
            ) {
                return Err(diagnostic.into());
            }
            return Err(internal_header_dispatch_error(
                "Function body capture reached EOF without an open delimiter.",
                Some(current.source_span()),
            )
            .into());
        }

        cursor.advance();
        delimiters.step(current, *cursor);
        if delimiters.is_top_level() {
            break current;
        }
    };

    check_header_closer(cursor, body_closer.source_span())?;
    TokenRange::try_new_for(source, body_start, body_closer.index()).map_err(|error| {
        HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            format!("function body token range was invalid: {error:?}"),
        ))
    })
}

/// A top-level body can share a line with its closer, but not with the next statement.
pub(super) fn check_header_closer(
    cursor: &TokenCursor<'_>,
    closer: SourceSpan,
) -> HeaderDispatchResult<()> {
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
            .with_label(Some(closer), Some(LabelDraftMessage::ScopeCloserBeforeThis))
        };
        return Err(diagnostic.into());
    }
    Ok(())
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
    let declaration_start = *cursor;
    let (declaration_syntax, cursor_position, declaration_end) = {
        let mut declaration_cursor = DeclarationCursor::new(*cursor);
        let mut declaration_syntax = parse_declaration_syntax(
            &mut declaration_cursor,
            declaration_name,
            context.string_table,
            config_input_span,
        )?;
        // Dependency hints belong to prepared module constants only. A local declaration
        // can be parsed from a frozen donor whose string IDs are not in this table.
        if let Some(range) = declaration_syntax.initializer_range {
            let facts =
                TokenFactView::from_source_range(cursor.source_tokens(), range).map_err(|_| {
                    internal_header_dispatch_error("initializer escaped its retained source", None)
                })?;
            declaration_syntax.initializer_references =
                collect_scanned_symbol_references(facts, file_id, context.string_table);
        }
        let cursor_position = declaration_cursor.canonical_cursor().position();
        (
            declaration_syntax,
            cursor_position,
            declaration_cursor.position(),
        )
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
    if !declaration_syntax.initializer_references.is_empty() {
        collect_slot_source_type_hints(
            DeclarationCursor::new(declaration_start),
            declaration_end,
            context,
            local_ordering_hints,
        )?;
    }

    Ok(declaration_syntax)
}

fn internal_header_dispatch_error(
    message: &'static str,
    _span: Option<SourceSpan>,
) -> InfrastructureFailure {
    InfrastructureFailure::internal(CompilerStage::HeaderParsing, message)
}
