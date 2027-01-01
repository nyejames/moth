//! Per-file header splitting.
//!
//! WHAT: orchestrates one tokenized Moth file into top-level declaration headers, dependency
//! records, const-fragment metadata, and the implicit entry `start` body.
//! WHY: file-level control flow is different from declaration parsing, dependency recording and
//! const-template handling. This module keeps the high-level loop visible while delegated modules
//! own details.

use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow;
use crate::compiler_frontend::compiler_messages::diagnostics::families::constraints::invalid_constraint_use;
use crate::compiler_frontend::compiler_messages::diagnostics::families::documentation::invalid_documentation;
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::trait_keyword_diagnostics::{
    reserved_trait_keyword_error, reserved_trait_keyword_for_tag,
};
use crate::compiler_frontend::compiler_messages::{
    CapacityResource, CompilerStage, DiagnosticToken,
};
use crate::compiler_frontend::compiler_messages::{
    InvalidConstraintUseReason, InvalidDocumentationReason, InvalidReceiverDeclarationReason,
    InvalidStatementPositionReason, InvalidTemplateDirectiveReason,
};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::parsed::ParsedTypeRef;
use crate::compiler_frontend::declaration_syntax::signature_members::SignatureDefaultTokens;
use crate::compiler_frontend::headers::dependency_paths::validate_export_route;
use crate::compiler_frontend::headers::file_dependency_clauses::parse_and_record_dependency;
use crate::compiler_frontend::headers::file_state::HeaderFileParseState;
use crate::compiler_frontend::headers::header_dispatch::{
    HeaderDeclarationMetadata, HeaderDispatch, create_header,
};
use crate::compiler_frontend::headers::ordering_hints::collect_content_source_ordering_hints;
use crate::compiler_frontend::headers::public_export_route_conflicts::{
    PublicExportRouteClaim, case_conflicting_public_export_route_diagnostic,
};
use crate::compiler_frontend::headers::qualified_references::{
    HeaderExpressionRange, collect_export_operand_paths, collect_qualified_references,
    push_header_expression_ranges,
};
use crate::compiler_frontend::headers::reusable_generics::{
    CandidateLimit, ReusableGenericCandidate,
};
use crate::compiler_frontend::headers::start_capture::capture_entry_bracket_range;
use crate::compiler_frontend::headers::symbol_collection::is_receiver_method_candidate;
use crate::compiler_frontend::headers::top_level_classifier::{
    HeaderFileItem, SymbolStatementStart, classify_current_item_ref,
    classify_symbol_statement_start_at_source,
};
use crate::compiler_frontend::headers::trait_headers::skip_cursor_newlines;
use crate::compiler_frontend::headers::types::{
    FileFrontendPrepareFailure, FileFrontendPrepareOutput, FileRole, HeaderBuildContext,
    HeaderExportMode, HeaderKind, HeaderParseContext, HeaderParseFailure, ReceiverMethodSelection,
    RetainedDocument, SourceTokenOwner,
};
use crate::compiler_frontend::module_metadata::DocumentationTarget;
use crate::compiler_frontend::paths::file_references::classify_prepared_file_references;
use crate::compiler_frontend::paths::path_syntax::PathSyntaxTable;
use crate::compiler_frontend::source::{SourceId, SourceSpan};
use crate::compiler_frontend::source_packages::root_file::file_name_is_config_file;
use crate::compiler_frontend::style_directives::{
    PrefixAnnotation, PrefixAnnotationKind, PreparedEntryRun, SourceDirectiveKind,
    SourceDirectiveOperand, SourceModifierOperand, SourceOperandCaptureError,
    StyleDirectiveRegistry, capture_constraint_prefix, capture_documentation,
    capture_source_directive_operand, source_modifier_contract,
};
use crate::compiler_frontend::symbols::identifier_policy::{
    IdentifierNamingKind, validate_identifier_naming,
};
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::{
    SourceTokens, TokenCursor, TokenIndex, TokenRange, TokenRef, TokenTag,
};
use crate::compiler_frontend::utilities::token_scan::RetainedDelimiters;
use std::sync::Arc;

type FileParserResult<T> = Result<T, HeaderParseFailure>;

fn diagnostic_failure(diagnostic: DiagnosticDraft) -> HeaderParseFailure {
    HeaderParseFailure::Diagnostic(diagnostic)
}

impl From<SourceOperandCaptureError> for HeaderParseFailure {
    fn from(error: SourceOperandCaptureError) -> Self {
        match error {
            SourceOperandCaptureError::Diagnostic(diagnostic) => Self::Diagnostic(diagnostic),
            SourceOperandCaptureError::Infrastructure(error) => Self::Infrastructure(error),
        }
    }
}

/// Derive one header or dependency clause's export mode from its attached directive run.
///
/// WHAT: finds the single `$export` annotation, validates its optional route spelling and carries
///       the retained route onto the public mode.
/// WHY: declarations and dependency clauses attach through different parse branches but must
///      derive the same public fact from one authored annotation. Duplicate directives are
///      rejected before this point, so one lookup cannot hide a second route.
fn export_mode_for(
    annotations: &[PrefixAnnotation],
    context: &HeaderParseContext<'_>,
) -> FileParserResult<HeaderExportMode> {
    let Some((name, operand)) = annotations
        .iter()
        .find_map(|annotation| match annotation.kind {
            PrefixAnnotationKind::Directive {
                kind: SourceDirectiveKind::Export,
                name,
                operand,
            } => Some((name, operand)),
            _ => None,
        })
    else {
        return Ok(HeaderExportMode::Private);
    };

    let route = match operand {
        SourceDirectiveOperand::None => None,
        SourceDirectiveOperand::PublicRoute(route) => {
            if let Err(reason) =
                validate_export_route(route.path, context.path_fork, context.string_table)
            {
                return Err(diagnostic_failure(templates::invalid_template_directive(
                    Some(name),
                    InvalidTemplateDirectiveReason::InvalidExportRoute { reason },
                    Some(route.span),
                )));
            }
            Some(route)
        }
        SourceDirectiveOperand::RegionLabel { .. } => {
            crate::compiler_bug!(
                CompilerStage::HeaderParsing,
                "`$export` retained a label though its contract accepts only a public route",
            );
        }
    };
    Ok(HeaderExportMode::Public { route })
}

/// Resolve one checked source-owned token at a canonical cursor index.
///
/// All Stage 0 facts come from the canonical source owner; retained parser state stores only
/// checked source ranges and sequence handles.
fn source_token_at_index<'a>(
    canonical: &'a SourceTokens,
    file_id: SourceId,
    index: TokenIndex,
    owner: &str,
) -> FileParserResult<TokenRef<'a>> {
    if canonical.source() != file_id {
        return Err(HeaderParseFailure::Infrastructure(
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                format!("{owner} source token owner does not match its file identity"),
            ),
        ));
    }
    canonical.token(index).map_err(|error| {
        HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            format!("{owner} token index exceeded its source token owner: {error:?}"),
        ))
    })
}

fn record_start_body_token_from_source(
    state: &mut HeaderFileParseState,
    canonical: &SourceTokens,
    file_id: SourceId,
    index: TokenIndex,
) -> FileParserResult<()> {
    let token = source_token_at_index(canonical, file_id, index, "start-body token")?;
    state
        .record_start_body_token_ref(token)
        .map_err(HeaderParseFailure::Infrastructure)
}

/// Records a statement-attached directive run into the entry body.
///
/// Keep the prepared annotations in source order alongside the start sequence. Their
/// authored range includes the separator but excludes the immediate statement target.
fn record_pending_run_for_statement(
    canonical: &SourceTokens,
    state: &mut HeaderFileParseState,
    pending: Option<PendingSourceDirectiveRun>,
    target_index: TokenIndex,
) -> FileParserResult<()> {
    let Some(pending) = pending else {
        return Ok(());
    };
    let range =
        TokenRange::try_new_for(canonical, pending.start_index, target_index).map_err(|error| {
            HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                format!("source-directive run did not form a valid token range: {error:?}"),
            ))
        })?;
    state.entry_runs.push(PreparedEntryRun {
        range,
        annotations: pending.annotations,
    });
    state
        .record_start_body_source_range_from_source_tokens(range, canonical)
        .map_err(HeaderParseFailure::Infrastructure)
}

// Top-level declarations are same-module-visible by default; cross-module public visibility
// comes only from `$export`-marked facade items. Non-declaration statements are collected into
// the compiler-owned entry header for that file.

/// One contiguous source-directive run waiting for its target construct.
///
/// WHAT: retains the first authored directive token and every parsed annotation in order.
/// WHY: a run attaches as one unit once the target item is known. Keeping the start index lets a
///      run whose target is an executable statement be recorded into the entry body, where the
///      statement parser owns attachment without a second header lookahead.
#[derive(Clone)]
struct PendingSourceDirectiveRun {
    start_index: TokenIndex,
    annotations: Vec<PrefixAnnotation>,
    /// Set when the walk observes a line break after the most recent prefix.
    ///
    /// WHAT: resets when the run gains another prefix.
    /// WHY: the target must start on a later line than the final prefix, not merely later than
    ///      the first one.
    saw_line_break: bool,
}

impl PendingSourceDirectiveRun {
    fn first(&self) -> &PrefixAnnotation {
        self.annotations
            .first()
            .expect("a pending source directive run is never empty")
    }

    /// Add one prefix after checking that the pending run doesn't already hold it.
    fn extend_unique(
        pending: &mut Option<Self>,
        annotation: PrefixAnnotation,
        start_index: TokenIndex,
    ) -> FileParserResult<()> {
        if let Some(earlier) = pending.as_ref().and_then(|pending| {
            pending
                .annotations
                .iter()
                .find(|earlier| annotation.repeats(earlier))
        }) {
            return Err(diagnostic_failure(earlier.repeated(annotation.span)));
        }
        Self::extend(pending, annotation, start_index);
        Ok(())
    }

    /// Add one prefix to the pending run, starting the run when none is waiting.
    fn extend(pending: &mut Option<Self>, annotation: PrefixAnnotation, start_index: TokenIndex) {
        match pending {
            Some(pending) => {
                pending.annotations.push(annotation);
                pending.saw_line_break = false;
            }
            None => {
                *pending = Some(Self {
                    start_index,
                    annotations: vec![annotation],
                    saw_line_break: false,
                });
            }
        }
    }
}

/// Settles a run that a blank line or the end of the file separates from any target.
///
/// WHAT: documentation on its own describes the file when no source item precedes it. Every other
///       run is missing its target.
/// WHY: only the header walk sees both the blank line and whether the file has begun.
fn finish_untargeted_run(
    run: PendingSourceDirectiveRun,
    source_item_seen: bool,
    source_file: PathId,
    state: &mut HeaderFileParseState,
) -> FileParserResult<()> {
    let template = match run.annotations.as_slice() {
        [
            PrefixAnnotation {
                kind: PrefixAnnotationKind::Documentation { template },
                ..
            },
        ] if !source_item_seen => *template,
        _ => return Err(diagnostic_failure(run.first().dangling())),
    };
    let marker = run.first().span;
    if let Some(earlier) = state.file_documentation_marker {
        return Err(diagnostic_failure(
            invalid_documentation(InvalidDocumentationReason::RepeatedForFile, Some(marker))
                .with_label(Some(earlier), Some(LabelDraftMessage::EarlierDocumentation)),
        ));
    }
    state.file_documentation_marker = Some(marker);
    state.documents.push(RetainedDocument {
        template,
        target: DocumentationTarget::File(source_file),
    });
    Ok(())
}

/// Build the diagnostic for a declaration header that rejects a prefix.
///
/// WHAT: fast mode and constraints on a compile-time `#` function get their own reason, because
///       such a function never runs. A constraint above a runtime function belongs in its head.
/// WHY: the generic wrong-target text would ask the author to choose another declaration kind,
///      which could never satisfy the prefix.
fn rejected_header_prefix(kind: &HeaderKind, annotation: &PrefixAnnotation) -> DiagnosticDraft {
    let HeaderKind::Function { signature, .. } = kind else {
        return annotation.wrong_target();
    };
    let compile_time = signature.evaluation == CallableEvaluation::Const;
    match annotation.kind {
        PrefixAnnotationKind::Directive {
            kind: SourceDirectiveKind::FastMath,
            ..
        }
        | PrefixAnnotationKind::Constraint { .. }
            if compile_time =>
        {
            annotation.compile_time_target()
        }
        PrefixAnnotationKind::Constraint { name, .. } => invalid_constraint_use(
            InvalidConstraintUseReason::BelongsInHead,
            Some(name),
            Some(annotation.span),
        ),
        PrefixAnnotationKind::Directive { .. } | PrefixAnnotationKind::Documentation { .. } => {
            annotation.wrong_target()
        }
    }
}

/// Whether this file may author the directive's declared target at all.
///
/// WHAT: `$export` belongs only to an API facade root; `$config` keeps its existing placement
///       contract, which its declaration-level target check owns.
/// WHY: an ineligible file is a placement failure at the directive, not a missing or wrong target
///      on the next item.
fn source_directive_allowed_in_file(
    kind: SourceDirectiveKind,
    context: &HeaderParseContext<'_>,
) -> bool {
    match kind {
        SourceDirectiveKind::Config | SourceDirectiveKind::FastMath => true,
        SourceDirectiveKind::Region => !context.is_config_file,
        SourceDirectiveKind::Runtime => {
            !context.is_config_file && context.file_role.is_executable_entry()
        }
        SourceDirectiveKind::Export => {
            !context.is_config_file && context.file_role.is_export_capable()
        }
    }
}

/// Resolve one recognised directive token to its source-directive contract.
///
/// WHY: the lexer only emits registered names, and the header walk resolves the name's declared
///      context before parsing attachment. A known template-only name stays a typed
///      wrong-context error instead of falling into unknown-name or generic syntax diagnostics.
fn source_directive_for(
    context: &HeaderParseContext<'_>,
    name_id: StringId,
    span: SourceSpan,
) -> FileParserResult<(SourceDirectiveKind, SourceModifierOperand)> {
    let directive_name = context.string_table.resolve(name_id);
    let Some(spec) = context.style_directives.find(directive_name) else {
        return Err(diagnostic_failure(templates::invalid_template_directive(
            Some(name_id),
            InvalidTemplateDirectiveReason::UnknownDirective,
            Some(span),
        )));
    };

    source_modifier_contract(spec).ok_or_else(|| {
        diagnostic_failure(templates::invalid_template_directive(
            Some(name_id),
            InvalidTemplateDirectiveReason::WrongContext,
            Some(span),
        ))
    })
}

/// Whether one declaration header accepts the prefix's declared target.
///
/// WHAT: compares the built declaration kind against the spec's eligible-target contract. No
///       declaration accepts a constraint prefix.
/// WHY: attachment is a syntactic fact, but recording the prefix on an ineligible declaration
///      would hand a later stage a target its contract cannot accept.
fn header_accepts_prefix(kind: &HeaderKind, prefix: PrefixAnnotationKind) -> bool {
    let directive = match prefix {
        PrefixAnnotationKind::Directive { kind, .. } => kind,
        PrefixAnnotationKind::Constraint { .. } => return false,
        PrefixAnnotationKind::Documentation { .. } => {
            return matches!(
                kind,
                HeaderKind::Function { .. }
                    | HeaderKind::Custom { .. }
                    | HeaderKind::TypeAlias { .. }
                    | HeaderKind::Trait { .. }
                    | HeaderKind::Constant { .. }
            );
        }
    };
    match directive {
        SourceDirectiveKind::Config => {
            matches!(
                kind,
                HeaderKind::Constant { declaration }
                    if declaration.binding_mode.is_compile_time()
                        && !matches!(declaration.type_annotation, ParsedTypeRef::Inferred)
            )
        }
        SourceDirectiveKind::Region | SourceDirectiveKind::Runtime => false,
        SourceDirectiveKind::Export => kind.is_authored_public_export_declaration(),
        // Free functions, receiver methods and generic functions are all this header kind. Const
        // functions run only at compile time, so they never select a runtime numeric mode.
        SourceDirectiveKind::FastMath => matches!(
            kind,
            HeaderKind::Function { signature, .. }
                if signature.evaluation == CallableEvaluation::Runtime
        ),
    }
}

/// Whether the AST statement owner may validate this prefix against a following statement.
///
/// WHAT: documentation, region labels, fast mode and constraints travel into the entry body for
///       statement attachment. Export and config never do.
/// WHY: the header walk must keep rejecting declaration-only directives at the header boundary
///       while leaving runtime root statements to the one statement parser that owns them.
pub(super) fn prefix_may_target_statement(prefix: PrefixAnnotationKind) -> bool {
    matches!(
        prefix,
        PrefixAnnotationKind::Constraint { .. }
            | PrefixAnnotationKind::Documentation { .. }
            | PrefixAnnotationKind::Directive {
                kind: SourceDirectiveKind::Region | SourceDirectiveKind::FastMath,
                ..
            }
    )
}

pub(super) fn parse_headers_in_file(
    cursor: &mut TokenCursor<'_>,
    file_id: SourceId,
    source_file: PathId,
    token_count: usize,
    context: &mut HeaderParseContext<'_>,
) -> Result<HeaderFileParseState, FileFrontendPrepareFailure> {
    let mut state = HeaderFileParseState::new(token_count);
    match parse_headers_in_file_inner(cursor, file_id, source_file, context, &mut state) {
        Ok(()) => Ok(state),
        Err(HeaderParseFailure::Diagnostic(diagnostic)) => Err(
            FileFrontendPrepareFailure::Diagnosed(state.into_error(diagnostic)),
        ),
        Err(HeaderParseFailure::Infrastructure(error)) => {
            Err(FileFrontendPrepareFailure::Infrastructure(error))
        }
    }
}

fn parse_headers_in_file_inner(
    cursor: &mut TokenCursor<'_>,
    file_id: SourceId,
    source_file: PathId,
    context: &mut HeaderParseContext<'_>,
    state: &mut HeaderFileParseState,
) -> FileParserResult<()> {
    let canonical = cursor.source_tokens();
    if canonical.source() != file_id {
        return Err(HeaderParseFailure::Infrastructure(
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "header walk source token owner does not match its file identity",
            ),
        ));
    }

    // Declarations consume their own complete ranges. A brace opened in the retained
    // entry body keeps every nested declaration, directive and template in that body.
    let mut runtime_delimiters = RetainedDelimiters::default();
    // One source-modifier run awaiting its next eligible top-level item.
    let mut pending_source_directive: Option<PendingSourceDirectiveRun> = None;
    // Set by the first token that isn't documentation. Only documentation before it can describe
    // the file.
    let mut source_item_seen = false;
    loop {
        let current_index = cursor.position();
        let current = cursor.current().ok_or_else(|| {
            HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "header cursor exceeded its source token owner",
            ))
        })?;
        let current_tag = current.tag();
        if !matches!(
            current_tag,
            TokenTag::MODULE_START | TokenTag::NEWLINE | TokenTag::EOF | TokenTag::DOC_COMMENT
        ) {
            source_item_seen = true;
        }
        if !runtime_delimiters.is_top_level() && current_tag != TokenTag::EOF {
            if current_tag == TokenTag::TEMPLATE_HEAD {
                // A rejected foreign-root body has no AST consumer, so validate nested template
                // balance here.
                cursor.advance();
                let range =
                    capture_entry_bracket_range(current, cursor, file_id, context.string_table)?;
                state
                    .record_start_body_source_range_from_source_tokens(range, canonical)
                    .map_err(HeaderParseFailure::Infrastructure)?;
                runtime_delimiters.record_bracket_operand();
                continue;
            }
            state
                .record_start_body_token_ref(current)
                .map_err(HeaderParseFailure::Infrastructure)?;
            cursor.advance();
            runtime_delimiters.step(current, *cursor);
            continue;
        }
        let follower_index = current_index.index().checked_add(1).ok_or_else(|| {
            HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "header token follower index overflowed its source range",
            ))
        })?;
        let current_span = current.source_span();
        let item = if current_tag == TokenTag::STYLE_DIRECTIVE
            && pending_source_directive.is_some()
            && let Some(name_id) = current.string_id()
        {
            // A same-line directive continues the pending run even though it is not a fresh
            // statement boundary. The duplicate check still runs in the directive arm.
            HeaderFileItem::StyleDirective(name_id)
        } else if current_tag == TokenTag::MUST && pending_source_directive.is_some() {
            // A constraint sharing a directive's line reports the line rule, not the target.
            HeaderFileItem::ConstraintPrefix
        } else {
            classify_current_item_ref(*cursor, current)?
        };
        let reusable_reference = if matches!(item, HeaderFileItem::Symbol(_)) {
            let mut after_name = *cursor;
            after_name.advance();
            potential_reusable_reference(after_name)
        } else {
            None
        };

        // A blank physical line ends the run. Comment-only lines keep it because comments produce
        // no token and do not add a line break to this token.
        let ends_run = current_tag == TokenTag::EOF
            || (current_tag == TokenTag::NEWLINE && current.shape().newline_has_blank_line());
        if ends_run && let Some(run) = pending_source_directive.take() {
            finish_untargeted_run(run, source_item_seen, source_file, state)?;
        }

        if let Some(pending) = pending_source_directive.as_ref() {
            if current_tag == TokenTag::NEWLINE {
                if let Some(pending) = pending_source_directive.as_mut() {
                    pending.saw_line_break = true;
                }
                cursor.advance();
                continue;
            }

            if !pending.saw_line_break
                && !matches!(
                    item,
                    HeaderFileItem::StyleDirective(_)
                        | HeaderFileItem::ConstraintPrefix
                        | HeaderFileItem::Documentation
                )
            {
                return Err(diagnostic_failure(pending.first().wrong_target()));
            }

            if pending.saw_line_break
                && matches!(
                    item,
                    HeaderFileItem::Symbol(_)
                        | HeaderFileItem::ReservedTraitSyntax
                        | HeaderFileItem::ConstraintPrefix
                )
                && cursor.peek_next().map(TokenRef::tag) == Some(TokenTag::DOT)
            {
                let is_bare_export = |annotation: &PrefixAnnotation| {
                    matches!(
                        annotation.kind,
                        PrefixAnnotationKind::Directive {
                            kind: SourceDirectiveKind::Export,
                            operand: SourceDirectiveOperand::None,
                            ..
                        }
                    )
                };
                let targets_method_list = if matches!(item, HeaderFileItem::Symbol(_)) {
                    pending
                        .annotations
                        .iter()
                        .any(|annotation| annotation.is_directive(SourceDirectiveKind::Export))
                } else {
                    // Only a bare export makes a reserved keyword a potential receiver.
                    // Otherwise preserve the directive and trait/constraint dispatch below.
                    matches!(
                        pending.annotations.as_slice(),
                        [annotation] if is_bare_export(annotation)
                    )
                };
                if targets_method_list {
                    if let Some(annotation) = pending
                        .annotations
                        .iter()
                        .find(|annotation| !is_bare_export(annotation))
                    {
                        return Err(diagnostic_failure(annotation.wrong_target()));
                    }
                    parse_receiver_method_selections(
                        cursor,
                        pending.first(),
                        &mut state.receiver_method_selections,
                        context.string_table,
                    )?;
                    pending_source_directive = None;
                    continue;
                }
            }

            match &item {
                // The next prefix is handled by its own arm so a repeat can cite both authored
                // spans.
                HeaderFileItem::StyleDirective(_)
                | HeaderFileItem::ConstraintPrefix
                | HeaderFileItem::Documentation => {}
                HeaderFileItem::Dependency => {
                    if let Some(annotation) = pending
                        .annotations
                        .iter()
                        .find(|annotation| !annotation.is_directive(SourceDirectiveKind::Export))
                    {
                        return Err(diagnostic_failure(annotation.wrong_target()));
                    }
                }
                HeaderFileItem::Symbol(_) => {
                    let starts_declaration = classify_symbol_statement_start_at_source(
                        canonical,
                        follower_index,
                        context.string_table,
                    )
                    .starts_header_declaration();
                    if !starts_declaration && reusable_reference.is_none() {
                        if let Some(annotation) = pending
                            .annotations
                            .iter()
                            .find(|annotation| !prefix_may_target_statement(annotation.kind))
                        {
                            return Err(diagnostic_failure(annotation.wrong_target()));
                        }
                        // A top-level entry binding is a runtime-body local declaration. The
                        // statement owner distinguishes it from an ordinary expression and
                        // attaches documentation only when the declaration shape is eligible.
                        record_pending_run_for_statement(
                            canonical,
                            state,
                            pending_source_directive.take(),
                            current_index,
                        )?;
                        continue;
                    }
                }
                // The bracket owner below selects the role and validates its companion directives.
                HeaderFileItem::DirectBracketFragment => {}
                HeaderFileItem::StartBodyToken | HeaderFileItem::ReservedTraitSyntax => {
                    if let Some(annotation) = pending
                        .annotations
                        .iter()
                        .find(|annotation| !prefix_may_target_statement(annotation.kind))
                    {
                        return Err(diagnostic_failure(annotation.wrong_target()));
                    }
                    // Statement attachment validates documentation against a declaration. Carry
                    // the complete run into the entry body instead of rejecting targets here.
                    record_pending_run_for_statement(
                        canonical,
                        state,
                        pending_source_directive.take(),
                        current_index,
                    )?;
                    continue;
                }
                // The end of the file already ended the run above.
                HeaderFileItem::Eof => {}
            }
        }

        cursor.advance();
        match item {
            HeaderFileItem::Symbol(name_id) => {
                if let Some((limit, modifier, end)) = reusable_reference {
                    let pending = pending_source_directive.take();
                    let statement_start = pending
                        .as_ref()
                        .map_or(current_index, |run| run.start_index);
                    // Keep the separator before this statement. Its trailing newlines can
                    // leave with it, so adjacent generics never create one segment per line.
                    cursor
                        .set_position(end)
                        .map_err(|_| invalid_candidate_range())?;
                    skip_cursor_newlines(cursor);
                    let statement =
                        retained_candidate_range(canonical, statement_start, cursor.position())?;
                    let (prefix_range, annotations) = if let Some(pending) = pending {
                        let range = retained_candidate_range(
                            canonical,
                            pending.start_index,
                            current_index,
                        )?;
                        (Some(range), pending.annotations)
                    } else {
                        (None, Vec::new())
                    };
                    state.record_start_body_range(statement);
                    state
                        .reusable_generic_syntax
                        .candidates
                        .push(ReusableGenericCandidate {
                            name: name_id,
                            span: current_span,
                            limit,
                            follows_header: state.encountered_symbols.contains_key(&name_id),
                            modifier,
                            statement: Some(statement),
                            prefix_range,
                            annotations,
                        });
                    continue;
                }
                handle_symbol_item(
                    cursor,
                    file_id,
                    source_file,
                    state,
                    context,
                    SymbolItemRequest {
                        name_id,
                        current_span,
                        current_index,
                        source_directives: pending_source_directive
                            .take()
                            .map(|run| run.annotations)
                            .unwrap_or_default(),
                    },
                )?;
            }

            HeaderFileItem::Dependency => {
                let annotations = pending_source_directive
                    .take()
                    .map(|run| run.annotations)
                    .unwrap_or_default();
                let export_mode = export_mode_for(&annotations, context)?;
                parse_and_record_dependency(
                    cursor,
                    file_id,
                    state,
                    context,
                    export_mode,
                    current_span,
                )?;
            }

            HeaderFileItem::DirectBracketFragment => {
                if let Some(run) = pending_source_directive.take() {
                    let runtime = run
                        .annotations
                        .iter()
                        .any(|annotation| annotation.is_directive(SourceDirectiveKind::Runtime));
                    for annotation in &run.annotations {
                        let allowed = matches!(
                            annotation.kind,
                            PrefixAnnotationKind::Constraint { .. }
                                | PrefixAnnotationKind::Directive {
                                    kind: SourceDirectiveKind::Runtime
                                        | SourceDirectiveKind::FastMath,
                                    ..
                                }
                        );
                        if !runtime || !allowed {
                            return Err(diagnostic_failure(annotation.wrong_target()));
                        }
                    }
                    record_pending_run_for_statement(canonical, state, Some(run), current_index)?;
                    handle_runtime_bracket_fragment(cursor, file_id, state, context, current)?;
                } else {
                    handle_direct_bracket_fragment(
                        cursor,
                        file_id,
                        source_file,
                        state,
                        context,
                        current_span,
                    )?;
                }
                require_root_fragment_line_end(cursor, context.file_role)?;
            }

            HeaderFileItem::ReservedTraitSyntax => {
                handle_trait_keyword_header_item(current_tag, current_span)?;
            }

            HeaderFileItem::ConstraintPrefix => {
                let name_id = cursor
                    .current()
                    .filter(|token| token.tag() == TokenTag::SYMBOL)
                    .and_then(|token| token.string_id());
                let annotation =
                    capture_constraint_prefix(cursor, current, name_id, context.string_table)
                        .map_err(diagnostic_failure)?;
                PendingSourceDirectiveRun::extend_unique(
                    &mut pending_source_directive,
                    annotation,
                    current_index,
                )?;
            }

            HeaderFileItem::Documentation => {
                let annotation = capture_documentation(cursor, current, context.string_table)?;
                PendingSourceDirectiveRun::extend_unique(
                    &mut pending_source_directive,
                    annotation,
                    current_index,
                )?;
            }

            HeaderFileItem::StyleDirective(name_id) => {
                // Resolve the incoming name before comparing it with the pending run. A
                // template-only directive that follows `$config` is a wrong-context use, not a
                // duplicate of the pending source directive.
                let (kind, operand_contract) =
                    source_directive_for(context, name_id, current_span)?;
                if !source_directive_allowed_in_file(kind, context) {
                    return Err(diagnostic_failure(templates::invalid_template_directive(
                        Some(name_id),
                        InvalidTemplateDirectiveReason::DirectiveNotAllowedHere,
                        Some(current_span),
                    )));
                }

                if let Some(earlier) = pending_source_directive.as_ref().and_then(|pending| {
                    pending
                        .annotations
                        .iter()
                        .find(|annotation| annotation.is_directive(kind))
                }) {
                    return Err(diagnostic_failure(earlier.repeated(current_span)));
                }
                if pending_source_directive.is_some()
                    && current.shape().style_directive_is_attached()
                {
                    return Err(diagnostic_failure(templates::invalid_template_directive(
                        Some(name_id),
                        InvalidTemplateDirectiveReason::MissingSeparator,
                        Some(current_span),
                    )));
                }

                let operand = capture_source_directive_operand(
                    cursor,
                    operand_contract,
                    name_id,
                    current_span,
                    &context.path_syntax,
                )?;
                PendingSourceDirectiveRun::extend(
                    &mut pending_source_directive,
                    PrefixAnnotation {
                        kind: PrefixAnnotationKind::Directive {
                            kind,
                            name: name_id,
                            operand,
                        },
                        span: current_span,
                    },
                    current_index,
                );
            }

            HeaderFileItem::Eof => {
                record_start_body_token_from_source(state, canonical, file_id, current_index)?;
                break;
            }

            HeaderFileItem::StartBodyToken
                if current_tag == TokenTag::TEMPLATE_HEAD
                    && canonical.bracket_closer(current.index()).is_some() =>
            {
                let range =
                    capture_entry_bracket_range(current, cursor, file_id, context.string_table)?;
                state
                    .record_start_body_source_range_from_source_tokens(range, canonical)
                    .map_err(HeaderParseFailure::Infrastructure)?;
            }

            HeaderFileItem::StartBodyToken => {
                runtime_delimiters.step(current, *cursor);
                record_start_body_token_from_source(state, canonical, file_id, current_index)?;
            }
        }
    }

    Ok(())
}

/// Retain one facade list without installing bindings or discovering a provider.
fn parse_receiver_method_selections(
    cursor: &mut TokenCursor<'_>,
    export: &PrefixAnnotation,
    selections: &mut Vec<ReceiverMethodSelection>,
    string_table: &mut StringTable,
) -> FileParserResult<()> {
    let missing_token = || {
        InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "facade method selection cursor exceeded its source token owner",
        )
    };
    loop {
        let receiver_token = cursor.advance().ok_or_else(missing_token)?;
        let receiver = receiver_selection_name(receiver_token, string_table)?;
        let dot = cursor.advance().ok_or_else(missing_token)?;
        if dot.tag() != TokenTag::DOT {
            return Err(receiver_selection_syntax_error(
                dot,
                Some(TokenTag::DOT),
                string_table,
            ));
        }
        let method_token = cursor.advance().ok_or_else(missing_token)?;
        let method = receiver_selection_name(method_token, string_table)?;
        selections.push(ReceiverMethodSelection {
            receiver,
            receiver_span: receiver_token.source_span(),
            method,
            method_span: method_token.source_span(),
        });

        let separator = cursor.current().ok_or_else(missing_token)?;
        match separator.tag() {
            TokenTag::NEWLINE | TokenTag::EOF => return Ok(()),
            // Calls and writes are runtime items, not a facade list. Retain the directive's
            // established wrong-target diagnostic rather than reporting a missing comma.
            TokenTag::OPEN_PARENTHESIS | TokenTag::ASSIGN => {
                return Err(diagnostic_failure(export.wrong_target()));
            }
            TokenTag::COMMA => {
                cursor.advance();
                skip_cursor_newlines(cursor);
                // As with direct dependency selections, only a comma crosses a newline,
                // and it always requires another item.
                let next = cursor.current().ok_or_else(missing_token)?;
                if matches!(next.tag(), TokenTag::END | TokenTag::EOF) {
                    return Err(token_lexical::unexpected_trailing_comma(Some(
                        separator.source_span(),
                    ))
                    .into());
                }
            }
            _ => {
                return Err(receiver_selection_syntax_error(
                    separator,
                    Some(TokenTag::COMMA),
                    string_table,
                ));
            }
        }
    }
}

fn receiver_selection_name(
    token: TokenRef<'_>,
    string_table: &mut StringTable,
) -> FileParserResult<StringId> {
    if token.tag() == TokenTag::SYMBOL
        && let Some(name) = token.string_id()
    {
        return Ok(name);
    }
    handle_trait_keyword_header_item(token.tag(), token.source_span())?;
    Err(receiver_selection_syntax_error(token, None, string_table))
}

fn receiver_selection_syntax_error(
    token: TokenRef<'_>,
    expected: Option<TokenTag>,
    string_table: &mut StringTable,
) -> HeaderParseFailure {
    let found = match DiagnosticToken::try_from_token_ref_in(token, None, string_table) {
        Ok(found) => found,
        Err(error) => {
            return InfrastructureFailure::malformed_token_projection(
                "facade method selection",
                error,
            )
            .into();
        }
    };
    let span = Some(token.source_span());
    match expected {
        Some(tag) => token_lexical::expected_token_from_projections(
            DiagnosticToken::from_static_tag(tag),
            Some(found),
            span,
        ),
        None => token_lexical::unexpected_token_from_tag(found, span),
    }
    .into()
}

fn potential_reusable_reference(
    mut follower: TokenCursor<'_>,
) -> Option<(CandidateLimit, Option<SourceSpan>, TokenIndex)> {
    let mut marker = follower.advance()?;
    let modifier = if marker.tag() == TokenTag::MUTABLE {
        let span = marker.source_span();
        marker = follower.advance()?;
        Some(span)
    } else {
        None
    };
    if marker.tag() != TokenTag::ASSIGN {
        return None;
    }
    if modifier.is_some()
        && let Some((limit, end)) = CandidateLimit::empty_braces(follower)
    {
        return Some((limit, modifier, end));
    }
    let (limit, end) = CandidateLimit::named_at(follower)?;
    Some((limit, modifier, end))
}

fn retained_candidate_range(
    canonical: &SourceTokens,
    start: TokenIndex,
    end: TokenIndex,
) -> FileParserResult<TokenRange> {
    TokenRange::try_new_for(canonical, start, end).map_err(|_| invalid_candidate_range().into())
}

fn invalid_candidate_range() -> InfrastructureFailure {
    InfrastructureFailure::internal(
        CompilerStage::HeaderParsing,
        "generic candidate exceeded its retained source tokens",
    )
}

/// One already-read top-level symbol with the source facts its header dispatch needs.
struct SymbolItemRequest {
    name_id: StringId,
    current_span: SourceSpan,
    current_index: TokenIndex,
    /// Ordered source directives that attach to this declaration.
    source_directives: Vec<PrefixAnnotation>,
}

fn handle_symbol_item(
    cursor: &mut TokenCursor<'_>,
    file_id: SourceId,
    source_file: PathId,
    state: &mut HeaderFileParseState,
    context: &mut HeaderParseContext<'_>,
    symbol: SymbolItemRequest,
) -> FileParserResult<()> {
    let SymbolItemRequest {
        name_id,
        current_span,
        current_index,
        mut source_directives,
    } = symbol;
    // `$export` is the only authored public-surface form. An unmarked declaration stays private.
    let export_mode = export_mode_for(&source_directives, context)?;
    let follower_index = cursor.position();
    let canonical = cursor.source_tokens();
    if canonical.source() != file_id {
        return Err(HeaderParseFailure::Infrastructure(
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "symbol lookahead source token owner does not match its file identity",
            ),
        ));
    }
    let follower = canonical.token(follower_index).map_err(|_| {
        HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "symbol lookahead index exceeded its source token owner",
        ))
    })?;
    let follower_tag = follower.tag();

    let previous_header = state.encountered_symbols.get(&name_id).copied();
    let duplicate = |previous| {
        diagnostic_failure(
            names_declarations::duplicate_declaration(name_id, Some(current_span))
                .with_label(Some(previous), Some(LabelDraftMessage::PreviousDeclaration)),
        )
    };
    let mut deferred_collision = false;
    if previous_header.is_some() || state.start_body_symbols.contains(&name_id) {
        let start = classify_symbol_statement_start_at_source(
            canonical,
            follower_index.index(),
            context.string_table,
        );
        if !start.starts_header_declaration() {
            record_start_body_token_from_source(
                state,
                cursor.source_tokens(),
                file_id,
                current_index,
            )?;
            return Ok(());
        }
        if let Some(previous) = previous_header {
            let syntax = &state.reusable_generic_syntax;
            deferred_collision = syntax.duplicate_header.is_some()
                || syntax
                    .candidates
                    .iter()
                    .any(|candidate| candidate.name == name_id && !candidate.follows_header);
            // A duplicate ordinary declaration takes precedence over its naming convention.
            // An empty requirement head still belongs to ordered file binding.
            // Only a parsed signature tells a method, which reserves no name, from a function.
            if !deferred_collision
                && !matches!(
                    start,
                    SymbolStatementStart::Requirements
                        | SymbolStatementStart::CompileTimeBinding
                        | SymbolStatementStart::Function
                )
            {
                return Err(duplicate(previous));
            }
        }
    }

    let mut pending_defaults = Vec::new();
    let mut build_context = HeaderBuildContext {
        pending_defaults: &mut pending_defaults,
        source_file,
        file_dependency_clauses: &state.file_dependency_clauses,
        dependency_selections: &state.dependency_selections,
        string_table: context.string_table,
        path_fork: context.path_fork,
        file_role: context.file_role,
    };
    let declaration_path = build_context
        .path_fork
        .try_intern_child(source_file, name_id)
        .ok_or_else(|| {
            HeaderParseFailure::Diagnostic(token_lexical::compiler_capacity_exceeded(
                CapacityResource::PathNodes,
                Some(current_span),
            ))
        })?;
    let header = create_header(
        declaration_path,
        cursor,
        file_id,
        HeaderDeclarationMetadata {
            declaration_span: current_span,
            export_mode,
            config_input_span: source_directives
                .iter()
                .find(|directive| directive.is_directive(SourceDirectiveKind::Config))
                .map(|directive| directive.span),
        },
        &mut build_context,
    )?;
    let (mut header, modified_limit) = match header {
        HeaderDispatch::Declaration {
            header,
            modified_limit,
        } => (header, modified_limit),
        HeaderDispatch::Unrestricted { opener } => {
            state
                .reusable_generic_syntax
                .candidates
                .push(ReusableGenericCandidate {
                    name: name_id,
                    span: current_span,
                    limit: CandidateLimit::Unrestricted { span: opener },
                    follows_header: previous_header.is_some(),
                    modifier: None,
                    statement: None,
                    prefix_range: None,
                    annotations: source_directives,
                });
            return Ok(());
        }
    };

    if let Some(limit) = modified_limit {
        // Binding must classify the RHS before diagnosing a forbidden generic modifier
        // or reporting a duplicate ordinary constant.
        deferred_collision = true;
        state
            .reusable_generic_syntax
            .candidates
            .push(ReusableGenericCandidate {
                name: name_id,
                span: current_span,
                limit,
                follows_header: false,
                modifier: Some(follower.source_span()),
                statement: None,
                prefix_range: None,
                annotations: Vec::new(),
            });
    }

    if let Some(annotation) = source_directives
        .iter()
        .find(|annotation| !header_accepts_prefix(&header.kind, annotation.kind))
    {
        return Err(diagnostic_failure(rejected_header_prefix(
            &header.kind,
            annotation,
        )));
    }
    // `export_mode` already owns the route, and documentation folds after every header, so
    // neither stays on the header it was written above.
    let declaration_path = header.declaration_path;
    source_directives.retain(|annotation| {
        if let PrefixAnnotationKind::Documentation { template } = annotation.kind {
            state.documents.push(RetainedDocument {
                template,
                target: DocumentationTarget::Declaration(declaration_path),
            });
            return false;
        }
        !annotation.is_directive(SourceDirectiveKind::Export)
    });
    header.source_directives = source_directives;

    let is_receiver_method = matches!(&header.kind, HeaderKind::Function { signature, .. }
        if is_receiver_method_candidate(signature, context.string_table, context.path_fork));

    // Structural directive targets are already settled by the pending-run preflight and
    // `header_accepts_prefix`; only receiver-method ownership needs an extra check.
    if export_mode.is_public() && is_receiver_method {
        return Err(diagnostic_failure(
            generics_traits_api::invalid_receiver_declaration(
                InvalidReceiverDeclarationReason::ReceiverMethodImportOrExportNotAllowed,
                Some(current_span),
            ),
        ));
    }

    match &header.kind {
        HeaderKind::StartFunction { .. } => {
            record_start_body_token_from_source(
                state,
                cursor.source_tokens(),
                file_id,
                current_index,
            )?;
            state.register_start_body_symbol(name_id);
            // Only an assignment introduces a runtime binding a constant context could name.
            // A call or other executable statement head is not a value declaration.
            if follower_tag.is_assignment_operator() {
                state.register_start_body_binding(name_id, current_span);
            }
        }
        _ => {
            let name_span = header
                .name_span
                .expect("authored declaration headers carry a source span");
            let is_function = matches!(&header.kind, HeaderKind::Function { .. });
            if is_receiver_method {
                if let Some(previous) = state
                    .receiver_method_spans
                    .insert(declaration_path, name_span)
                {
                    return Err(diagnostic_failure(
                        generics_traits_api::duplicate_receiver_method(
                            Some(previous),
                            Some(name_span),
                        ),
                    ));
                }
            } else {
                if let Some(previous) = previous_header {
                    if !deferred_collision {
                        return Err(duplicate(previous));
                    }
                    state
                        .reusable_generic_syntax
                        .duplicate_header
                        .get_or_insert((name_id, previous, current_span));
                    return Ok(());
                }
                state.encountered_symbols.insert(name_id, name_span);
            }
            if is_function {
                validate_identifier_naming(
                    name_id,
                    Some(name_span),
                    IdentifierNamingKind::ValueLike,
                    context.string_table,
                )?;
            }
            if !pending_defaults.is_empty() {
                state
                    .pending_defaults
                    .push((state.headers.len(), pending_defaults));
            }
            state.register_header(header);
        }
    }

    Ok(())
}

fn handle_trait_keyword_header_item(
    current_tag: TokenTag,
    current_span: SourceSpan,
) -> FileParserResult<()> {
    if let Some(keyword) = reserved_trait_keyword_for_tag(current_tag) {
        return Err(diagnostic_failure(reserved_trait_keyword_error(
            keyword,
            Some(current_span),
        )));
    }

    Ok(())
}

/// Rejects authored code after a root fragment on the same physical line.
///
/// WHAT: in the entry root, the token after a captured fragment must end its line or the file. A
///       `;` passes to the top-level closer check, which names the stray closer itself.
/// WHY: each top-level construct starts its own line. Header capture consumes only the fragment,
///      so without this check the code after it would silently enter the start body on its own.
///      Every other role rejects the fragment itself through its own owner, which names the real
///      problem instead of a layout repair.
fn require_root_fragment_line_end(
    cursor: &TokenCursor<'_>,
    file_role: FileRole,
) -> FileParserResult<()> {
    if !file_role.is_executable_entry() {
        return Ok(());
    }
    let next = cursor.current().ok_or_else(|| {
        HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "root fragment capture exceeded its source token owner",
        ))
    })?;
    if matches!(
        next.tag(),
        TokenTag::NEWLINE | TokenTag::EOF | TokenTag::END
    ) {
        return Ok(());
    }
    Err(diagnostic_failure(
        choices_control_flow::invalid_statement_position(
            InvalidStatementPositionReason::ContentAfterRootFragment,
            Some(next.source_span()),
        ),
    ))
}

/// Retain a bare bracket fragment for AST to check as compile-time entry output.
///
/// The insertion index preserves source order among runtime fragments.
fn handle_direct_bracket_fragment(
    cursor: &mut TokenCursor<'_>,
    file_id: SourceId,
    source_file: PathId,
    state: &mut HeaderFileParseState,
    context: &mut HeaderParseContext<'_>,
    current_span: SourceSpan,
) -> FileParserResult<()> {
    if context.file_role == FileRole::Normal {
        return Err(names_declarations::deferred_feature(
            context
                .string_table
                .intern("top-level const templates in ordinary source files"),
            Some(current_span),
        )
        .into());
    }

    // A reached foreign facade keeps its declaration surface but owns no start or root runtime
    // in this compilation.
    if matches!(context.file_role, FileRole::ReachedApiFacadeRoot(_)) {
        return Err(
            names_declarations::invalid_top_level_runtime_statement(Some(current_span)).into(),
        );
    }

    if matches!(context.file_role, FileRole::ActiveApiOnlyModuleRoot(_)) {
        return Err(
            names_declarations::invalid_top_level_runtime_statement(Some(current_span)).into(),
        );
    }

    let opening_index = cursor
        .position()
        .index()
        .checked_sub(1)
        .and_then(TokenIndex::try_from_index)
        .ok_or_else(|| {
            HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "direct template opening preceded the source token index",
            ))
        })?;
    let canonical = cursor.source_tokens();
    if canonical.source() != file_id {
        return Err(HeaderParseFailure::Infrastructure(
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "direct template source token owner does not match its file identity",
            ),
        ));
    }
    let opening = canonical.token(opening_index).map_err(|error| {
        HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            format!("direct template opening exceeded its source token owner: {error:?}"),
        ))
    })?;

    let const_template_number = context
        .const_template_offset
        .checked_add(state.const_template_count)
        .ok_or_else(|| {
            HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "const-template number overflowed its module source range",
            ))
        })?;

    let mut build_context = HeaderBuildContext {
        pending_defaults: &mut Vec::new(),
        source_file,
        file_dependency_clauses: &state.file_dependency_clauses,
        dependency_selections: &state.dependency_selections,
        string_table: context.string_table,
        path_fork: context.path_fork,
        file_role: context.file_role,
    };
    let (header, root_insert) =
        crate::compiler_frontend::headers::const_fragments::create_top_level_const_template(
            source_file,
            opening,
            const_template_number,
            cursor,
            &mut build_context,
            context.span_builder,
        )?;

    state.const_template_count = state.const_template_count.checked_add(1).ok_or_else(|| {
        HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "const-template count overflowed its source state",
        ))
    })?;

    let runtime_insertion_index = context
        .runtime_fragment_offset
        .checked_add(state.runtime_fragment_count)
        .ok_or_else(|| {
            HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "runtime insertion index overflowed its module source range",
            ))
        })?;
    let fragment_path = header.declaration_path;
    let fragment = crate::compiler_frontend::headers::types::TopLevelConstFragment {
        runtime_insertion_index,
        span: header
            .name_span
            .expect("authored const-template headers carry a source span"),
        header_path: fragment_path,
        root_insert,
    };
    state.register_top_level_const_fragment(fragment, header);

    Ok(())
}

fn handle_runtime_bracket_fragment(
    cursor: &mut TokenCursor<'_>,
    file_id: SourceId,
    state: &mut HeaderFileParseState,
    context: &mut HeaderParseContext<'_>,
    opening: TokenRef<'_>,
) -> FileParserResult<()> {
    // Runtime top-level templates stay in the start-function body and are evaluated in source
    // order by the compiler-owned entry. The runtime fragment count lets later const fragments
    // record their insertion point relative to already-seen runtime fragments.
    let canonical = cursor.source_tokens();
    if canonical.source() != file_id {
        return Err(HeaderParseFailure::Infrastructure(
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "runtime template source token owner does not match its file identity",
            ),
        ));
    }
    let range = capture_entry_bracket_range(opening, cursor, file_id, context.string_table)?;
    state
        .record_start_body_source_range_from_source_tokens(range, canonical)
        .map_err(HeaderParseFailure::Infrastructure)?;
    if context.file_role.synthesizes_entry_start() {
        state.runtime_fragment_count =
            state.runtime_fragment_count.checked_add(1).ok_or_else(|| {
                HeaderParseFailure::Infrastructure(InfrastructureFailure::internal(
                    CompilerStage::HeaderParsing,
                    "runtime fragment count overflowed its source state",
                ))
            })?;
    }

    Ok(())
}

pub(super) fn finish_file_output(
    mut owner: SourceTokenOwner,
    source_file: crate::compiler_frontend::symbols::path_interner::PathId,
    path_syntax: Arc<PathSyntaxTable>,
    end_index: TokenIndex,
    context: &mut HeaderParseContext<'_>,
    mut state: HeaderFileParseState,
) -> Result<FileFrontendPrepareOutput, FileFrontendPrepareFailure> {
    if context.file_role.is_export_capable() {
        // Every route of one facade is authored in its single facade root file, so declaration
        // and clause claims are merged here while their original PathIds and authored order are
        // still available. Stage 0 and header binding consume this validation instead of
        // rebuilding folded-route indexes from cross-boundary summaries.
        let claims = state
            .headers
            .iter()
            .filter_map(|header| header.export_mode.route())
            .chain(
                state
                    .file_dependency_clauses
                    .iter()
                    .filter_map(|clause| clause.export_mode.route()),
            )
            .map(|route| PublicExportRouteClaim {
                route: route.path,
                span: route.span,
                path_syntax: route.path_syntax,
            });
        if let Some(diagnostic) = case_conflicting_public_export_route_diagnostic(
            claims,
            &*context.path_fork,
            context.string_table,
        ) {
            return Err(FileFrontendPrepareFailure::Diagnosed(
                state.into_error(diagnostic),
            ));
        }
    }

    if matches!(
        context.file_role,
        FileRole::Normal | FileRole::ActiveApiOnlyModuleRoot(_) | FileRole::ReachedApiFacadeRoot(_)
    ) && let Some((_, span)) = state.first_runtime_token
    {
        if state.reusable_generic_syntax.candidates.is_empty() {
            return Err(FileFrontendPrepareFailure::Diagnosed(state.into_error(
                names_declarations::invalid_top_level_runtime_statement(Some(span)),
            )));
        }
        state.reusable_generic_syntax.other_runtime = state.first_runtime_token;
    }

    // The parsing cursor's shared borrow has ended; register before publishing this source.
    for (header_index, defaults) in state.pending_defaults.drain(..) {
        let mut pending = defaults.into_iter().peekable();
        state.headers[header_index]
            .kind
            .visit_member_lists_mut(|members| {
                for member in members {
                    member.visit_defaults_mut(&mut |default| -> Result<
                        (),
                        FileFrontendPrepareFailure,
                    > {
                        if let SignatureDefaultTokens::Range(range) = default
                            && pending
                                .peek()
                                .is_some_and(|entry| entry.start == range.start())
                            && let Some(entry) = pending.next()
                        {
                            let sequence = owner
                                .register_token_sequence(&entry.runs)
                                .map_err(FileFrontendPrepareFailure::Infrastructure)?;
                            *default = SignatureDefaultTokens::Sequence(sequence);
                        }
                        Ok(())
                    })?;
                }
                Ok::<_, FileFrontendPrepareFailure>(())
            })?;
        if pending.next().is_some() {
            return Err(FileFrontendPrepareFailure::Infrastructure(
                InfrastructureFailure::internal(
                    CompilerStage::HeaderParsing,
                    "segmented default has no matching retained member",
                ),
            ));
        }
    }

    let mut output = if context.file_role.synthesizes_entry_start() {
        state
            .into_entry_output(
                owner,
                source_file,
                path_syntax,
                end_index,
                context.file_role,
            )
            .map_err(FileFrontendPrepareFailure::Infrastructure)?
    } else {
        state.into_non_entry_output(owner, source_file, path_syntax, context.file_role)
    };
    let canonical_owner = output
        .source_token_stream
        .as_ref()
        .map(Arc::clone)
        .ok_or_else(|| {
            FileFrontendPrepareFailure::Infrastructure(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "prepared file output is missing its canonical source token owner",
            ))
        })?;
    if let Err(failure) = attach_structural_file_facts(
        &mut output,
        &canonical_owner,
        &context.style_directives,
        context.string_table,
        context.path_fork,
    ) {
        return Err(FileFrontendPrepareFailure::from_header_parse(failure));
    }
    if let Some(dependencies) = context.config_dependencies.take() {
        output.external_package_declarations = dependencies.into_declarations();
    }
    Ok(output)
}

/// Classify this file's graph-active file-value paths and derive shell ordering facts from them.
///
/// WHAT: recognizes expression-qualified occurrences and classifies every non-consumed path row
///       once, then records content-source ordering hints from the classified rows into each
///       declaration shell that folds before body emission.
/// WHY: classification is the single graph-activity fact source, and the content ordering edges
///       must come from the same prepared rows at token level rather than an expression parse.
///       Source `$config` initializers are excluded until their primitive-only contract validation
///       succeeds, so an invalid default cannot affect Stage 0 source discovery.
fn attach_structural_file_facts(
    output: &mut FileFrontendPrepareOutput,
    canonical: &SourceTokens,
    style_directives: &StyleDirectiveRegistry,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<(), HeaderParseFailure> {
    let is_config_file = output.file_role == FileRole::ConfigBootstrap
        || path_fork
            .component(output.source_file)
            .is_some_and(|name| file_name_is_config_file(string_table.resolve(name)));
    if canonical.source() != output.file_id {
        return Err(InfrastructureFailure::internal(
            CompilerStage::HeaderParsing,
            "source token owner does not match its file stream identity",
        )
        .into());
    }
    let mut consumed_path_syntax_ids = Vec::new();
    consumed_path_syntax_ids.extend(
        output
            .file_dependency_clauses
            .iter()
            .map(|clause| clause.dependency.path_syntax),
    );
    if output.file_role == FileRole::ConfigBootstrap {
        // The header walk has claimed every qualifier as a config declaration before this point.
        consumed_path_syntax_ids.extend(
            output
                .path_syntax
                .table()
                .iter()
                .map(|(path, _)| path)
                .filter(|path| output.path_syntax.table().build_qualifier(*path).is_some()),
        );
    }
    // A public export route is directive-owned namespace syntax. Its path row must never become
    // a structural provider or file-value reference.
    consumed_path_syntax_ids.extend(
        output
            .file_dependency_clauses
            .iter()
            .filter_map(|clause| clause.export_mode.route().map(|route| route.path_syntax))
            .chain(
                output
                    .headers
                    .iter()
                    .filter_map(|header| header.export_mode.route().map(|route| route.path_syntax)),
            ),
    );
    // An invalid export on a deferred binding still owns its directive operand. It doesn't
    // declare a public route or create a structural source dependency.
    for candidate in &output.reusable_generic_syntax.candidates {
        for prefix in &candidate.annotations {
            if let PrefixAnnotationKind::Directive {
                operand: SourceDirectiveOperand::PublicRoute(route),
                ..
            } = prefix.kind
            {
                consumed_path_syntax_ids.push(route.path_syntax);
            }
        }
    }
    let mut qualified_reference_ranges = Vec::new();
    let mut header_ranges = Vec::new();
    fn append_source_range_paths(
        output: &mut Vec<crate::compiler_frontend::paths::path_syntax::PathSyntaxId>,
        canonical: &SourceTokens,
        range: TokenRange,
    ) -> Result<(), InfrastructureFailure> {
        let cursor = canonical.cursor(range).map_err(|error| {
            InfrastructureFailure::internal(CompilerStage::HeaderParsing, format!(
                "retained declaration range could not be resolved for path collection: {error:?}"
            ))
        })?;
        append_source_paths(output, cursor);
        Ok(())
    }
    fn append_source_paths(
        output: &mut Vec<crate::compiler_frontend::paths::path_syntax::PathSyntaxId>,
        mut cursor: TokenCursor<'_>,
    ) {
        while let Some(token) = cursor.advance() {
            if let Some(path_syntax_id) = token.path_syntax_id() {
                output.push(path_syntax_id);
            }
            if token.is_eof() {
                break;
            }
        }
    }

    for (header_index, header) in output.headers.iter().enumerate() {
        if header.tokens.source() != output.file_id {
            return Err(InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "retained header range does not match its source token owner",
            )
            .into());
        }
        header_ranges.clear();
        push_header_expression_ranges(header, header_index, canonical, &mut header_ranges)?;
        if matches!(header.kind, HeaderKind::StartFunction { .. })
            && let Some(ranges) = &output.reusable_generic_syntax.entry_ranges
        {
            header_ranges.extend(
                ranges
                    .iter()
                    .map(|range| HeaderExpressionRange::expression(header_index, *range)),
            );
        }
        // A `$export` in a retained range can never attach to an eligible target. Consume the
        // exact row its optional-public-route operand owns before either recognition lane sees
        // it; the AST statement, expression and template owners stay the diagnostic owners.
        consumed_path_syntax_ids.extend(collect_export_operand_paths(
            canonical,
            header_ranges
                .iter()
                .map(|expression_range| expression_range.range),
            output.path_syntax.table(),
            style_directives,
            string_table,
        )?);
        if is_config_file {
            // Config syntax paths are values, not qualified-reference occurrences.
            continue;
        }
        let config_owned = matches!(
            &header.kind,
            HeaderKind::Constant { declaration } if declaration.config_contract.is_some()
        );
        if !config_owned {
            // Ordinary expression context: recognize `PATH SYMBOL` occurrences in this header's
            // body, initializer and defaults.
            qualified_reference_ranges.append(&mut header_ranges);
            continue;
        }

        // A contract's declared type is contract vocabulary, but its initializer and body path
        // rows are still consumed so the file-reference classifier never treats them as file
        // values. Reuse the same range collection the expression lane uses instead of repeating
        // its header match.
        for expression_range in &header_ranges {
            append_source_range_paths(
                &mut consumed_path_syntax_ids,
                canonical,
                expression_range.range,
            )?;
        }
    }

    // Documentation orders no header but discovers paths like any other expression. Tentative
    // entry runs already contribute their prefixes through the start-body ranges above.
    let document_ranges = || {
        output
            .documents
            .iter()
            .map(|document| document.template)
            .chain(
                output
                    .reusable_generic_syntax
                    .candidates
                    .iter()
                    .filter(|candidate| {
                        !output.file_role.synthesizes_entry_start() || candidate.statement.is_none()
                    })
                    .flat_map(|candidate| &candidate.annotations)
                    .filter_map(|prefix| match prefix.kind {
                        PrefixAnnotationKind::Documentation { template } => Some(template),
                        _ => None,
                    }),
            )
    };
    consumed_path_syntax_ids.extend(collect_export_operand_paths(
        canonical,
        document_ranges(),
        output.path_syntax.table(),
        style_directives,
        string_table,
    )?);
    if !is_config_file {
        qualified_reference_ranges
            .extend(document_ranges().map(HeaderExpressionRange::documentation));
    }

    let first_occurrence_shell_ordinal = u32::try_from(output.file_dependency_clauses.len())
        .map_err(|_| {
            InfrastructureFailure::internal(
                CompilerStage::HeaderParsing,
                "dependency clause count exceeded the file-local shell ordinal domain",
            )
        })?;
    let qualified_references = collect_qualified_references(
        canonical,
        qualified_reference_ranges,
        &consumed_path_syntax_ids,
        output.file_id,
        first_occurrence_shell_ordinal,
        output.path_syntax.table(),
        string_table,
        path_fork,
    )?;
    consumed_path_syntax_ids.extend(
        qualified_references
            .iter()
            .map(|occurrence| occurrence.dependency.path_syntax),
    );
    output.qualified_references = qualified_references;

    output.structural_file_references = classify_prepared_file_references(
        output.path_syntax.table(),
        consumed_path_syntax_ids,
        output.file_id,
        path_fork,
        string_table,
    );

    collect_content_source_ordering_hints(
        &mut output.headers,
        canonical,
        &output.structural_file_references,
        output.path_syntax.table(),
        string_table,
        path_fork,
    )
    .map_err(HeaderParseFailure::Infrastructure)
}

#[cfg(test)]
#[path = "tests/structural_file_reference_tests.rs"]
mod structural_file_reference_tests;
