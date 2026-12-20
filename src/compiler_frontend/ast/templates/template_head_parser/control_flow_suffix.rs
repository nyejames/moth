//! Template head suffix parsing for `if` and `loop`.
//!
//! WHAT: turns final template-head control-flow suffixes into a structured body
//! parser mode.
//! WHY: the head parser must recognize control flow before body parsing, but
//! body construction belongs to the body parser under the selected binding scope.

use super::core_directives::{SlotKeyForm, parse_slot_key};
use crate::compiler_frontend::ast::ast_nodes::LoopBindings;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::field_access::project_explicit_const_record_field;
use crate::compiler_frontend::ast::numeric_construction::{
    DeferredArmPattern, PendingOptionPattern, StatementExpression,
};
use crate::compiler_frontend::ast::statements::if_headers::{
    ParsedPredicateHeader, PredicateReceiver, parse_predicate,
};
use crate::compiler_frontend::ast::statements::loop_headers::{
    ParsedLoopHeader, ParsedRangeHeader, parse_loop_header_cursor, parse_slot_loop_bindings_cursor,
};
use crate::compiler_frontend::ast::statements::match_patterns::MatchPattern;
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template::{SlotKey, Style, TemplateType};
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBodyParseMode, TemplateBranchSelector, TemplateBranchSelectorDraft,
    TemplateControlFlowValidationMode, TemplateIfBodyParseInput, TemplateLoopBodyParseInput,
    TemplateLoopHeader, TemplateLoopHeaderDraft,
    inline_source_consts_for_const_required_expression,
    inline_source_consts_for_const_required_if_condition,
};
use crate::compiler_frontend::ast::templates::tir::refs::TemplateTirChildReference;
use crate::compiler_frontend::ast::templates::tir::{
    ConstructionOutput, TemplateIr, TemplateIrNode, TemplateIrNodeId, TemplateIrNodeKind,
    TemplateTirPhase, TemplateViewContext, TirSlotPlaceholder, summarize_existing_root,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::type_resolution::{
    TypeResolutionContext, TypeResolutionContextInputs, resolve_parsed_type_annotation,
};
use crate::compiler_frontend::ast::{ContextKind, ScopeContext};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::InvalidTemplateStructureReason;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::datatypes::builtin_type_ids;
use crate::compiler_frontend::declaration_syntax::type_syntax::{
    TypeAnnotationContext, TypeLineBreaks, parse_type_annotation_cursor,
};
use crate::compiler_frontend::headers::HeaderParseFailure;
use crate::compiler_frontend::source::{LocalSpan, SourceSpan};
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::utilities::token_scan::NestingDepth;

/// Template head control flow joins ordinary expression parsing with template construction. It
/// preserves both authored diagnostics and retained-data infrastructure failures until the
/// template's owning construction boundary.
type ControlFlowSuffixResult<T> = Result<T, TemplateError>;

/// Parse a template `if` suffix after the `if` token has been seen.
#[allow(
    clippy::too_many_arguments,
    reason = "the validation mode is a separate input beside the usual parser borrows"
)]
pub(crate) fn parse_if_suffix(
    token_stream: &mut AstCursor<'_>,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    validation_mode: TemplateControlFlowValidationMode,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> ControlFlowSuffixResult<TemplateBodyParseMode> {
    let marker_span = current_token_local_span(token_stream);
    token_stream.advance(); // consume `if`

    if next_meaningful_token_is_body_boundary(token_stream) {
        return Err(with_token_span(
            token_stream,
            marker_span,
            templates::invalid_template_structure(
                InvalidTemplateStructureReason::MissingTemplateIfCondition,
                Some(SourceSpan::new(token_stream.source_id(), marker_span)),
            ),
        )
        .into());
    }

    let parsed_header = parse_predicate(
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        &[
            TokenTag::START_TEMPLATE_BODY,
            TokenTag::TEMPLATE_CLOSE,
            TokenTag::COMMA,
        ],
        PredicateReceiver::Template,
        string_table,
        path_fork,
    )?;

    ensure_suffix_ends_at_body_start(token_stream)?;
    token_stream.advance(); // consume `:`
    let (mut condition, mut then_context) = match parsed_header {
        ParsedPredicateHeader::Bool(condition) => {
            let then_context =
                context.new_child_control_flow(ContextKind::Branch, string_table, path_fork)?;
            (
                match condition {
                    StatementExpression::Built(condition) => TemplateBranchSelectorDraft::Concrete(
                        TemplateBranchSelector::Bool(condition),
                    ),
                    StatementExpression::Retained(deferred) => {
                        TemplateBranchSelectorDraft::RetainedBool {
                            domain: context.numeric_domain_id(),
                            deferred: Box::new(deferred),
                        }
                    }
                },
                then_context,
            )
        }

        ParsedPredicateHeader::Pattern(predicate) => {
            // The retained TIR selector has one option payload binding, not a general
            // guard or tagged capture plan. Keep those pattern forms in ordinary code.
            if predicate.guard.is_some()
                || !matches!(
                    predicate.pattern,
                    DeferredArmPattern::Ready(MatchPattern::OptionPresentCapture { .. })
                        | DeferredArmPattern::PendingOption(PendingOptionPattern::PresentCapture(
                            _
                        ))
                )
            {
                return Err(with_token_span(
                    token_stream,
                    marker_span,
                    templates::invalid_template_structure(
                        InvalidTemplateStructureReason::TemplateMatchStyleControlFlowUnsupported,
                        None,
                    ),
                )
                .into());
            }
            let then_context = predicate.arm_scope.new_child_control_flow(
                ContextKind::Branch,
                string_table,
                path_fork,
            )?;
            let selector = match (predicate.scrutinee, predicate.pattern) {
                (StatementExpression::Built(scrutinee), DeferredArmPattern::Ready(pattern)) => {
                    TemplateBranchSelectorDraft::Concrete(
                        TemplateBranchSelector::OptionPresentCapture {
                            scrutinee,
                            pattern: Box::new(pattern),
                        },
                    )
                }
                (StatementExpression::Retained(deferred), pattern) => {
                    TemplateBranchSelectorDraft::RetainedOptionPresent {
                        domain: context.numeric_domain_id(),
                        deferred: Box::new(deferred),
                        pattern: Box::new(pattern),
                    }
                }
                (StatementExpression::Built(_), _) => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "a built template option capture reached a deferred pattern shape",
                    )
                    .into());
                }
            };
            (selector, then_context)
        }
    };

    if validation_mode == TemplateControlFlowValidationMode::ConstRequired {
        condition = match condition {
            TemplateBranchSelectorDraft::Concrete(selector) => {
                TemplateBranchSelectorDraft::Concrete(
                    inline_source_consts_for_const_required_if_condition(
                        selector,
                        context,
                        expression_builder,
                        const_values,
                        string_table,
                        path_fork,
                    )?,
                )
            }
            // A retained fragment cannot exist in a const-required template: const contexts have
            // no pending numeric origins, so the position completes before this mode matters.
            retained => retained,
        };
    }

    // Required declarations and interpreted bodies already own selection.
    // Runtime intake normally completes calls eagerly, before TIR exists.
    if context.completes_calls_eagerly()
        && let TemplateBranchSelectorDraft::Concrete(selector) = &condition
        && selector.skips_body(expression_builder, const_values)?
    {
        then_context.discard_payload();
    }

    Ok(TemplateBodyParseMode::If(Box::new(
        TemplateIfBodyParseInput {
            selector: condition,
            then_context,
            span: Some(SourceSpan::new(token_stream.source_id(), marker_span)),
        },
    )))
}

/// Parse a template `loop` suffix after the `loop` token has been seen.
///
/// `shared_head` reports values, spreads or a receiver earlier in the same head.
#[allow(
    clippy::too_many_arguments,
    reason = "the validation mode is a separate input beside the usual parser borrows"
)]
pub(crate) fn parse_loop_suffix(
    token_stream: &mut AstCursor<'_>,
    shared_head: bool,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    validation_mode: TemplateControlFlowValidationMode,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> ControlFlowSuffixResult<TemplateBodyParseMode> {
    let marker_span = current_token_local_span(token_stream);
    token_stream.advance(); // consume `loop`

    if next_meaningful_token_is_body_boundary(token_stream) {
        return Err(with_token_span(
            token_stream,
            marker_span,
            templates::invalid_template_structure(
                InvalidTemplateStructureReason::MissingTemplateLoopHeader,
                Some(SourceSpan::new(token_stream.source_id(), marker_span)),
            ),
        )
        .into());
    }

    let start_index = token_stream.position();
    // `from` always commits the suffix to a slot loop, so a bare `[loop from]` reports the
    // missing `[T]` collection type at `from` rather than the generic missing-body error.
    if let Some(from_span) = bare_slot_loop_from_span(token_stream, start_index) {
        return Err(with_token_span(
            token_stream,
            from_span.local(),
            templates::invalid_template_structure(
                InvalidTemplateStructureReason::SlotLoopMissingCollectionType,
                Some(from_span),
            ),
        )
        .into());
    }
    let body_start_index = find_template_body_start(token_stream)?;
    let mut window = token_stream
        .subcursor_window(start_index, body_start_index)
        .map_err(TemplateError::from)?;
    let mut warnings = Vec::new();
    if has_top_level_suffix_separator_in_window(&mut window) {
        return Err(with_token_span(
            token_stream,
            marker_span,
            templates::invalid_template_structure(
                InvalidTemplateStructureReason::ControlFlowSuffixNotFinal,
                Some(SourceSpan::new(token_stream.source_id(), marker_span)),
            ),
        )
        .into());
    }
    let eof_span = window
        .span_at(body_start_index.saturating_sub(1))
        .unwrap_or_else(|| SourceSpan::new(token_stream.source_id(), marker_span));
    let mut window = window.with_synthetic_eof_span(eof_span);
    use crate::compiler_frontend::ast::directive_wait::DirectiveFrame;
    let header_context = if let Some(DirectiveFrame::LoopScope(saved)) =
        context.directive_frame_if(|frame| matches!(frame, DirectiveFrame::LoopScope(_)))
    {
        saved.resume(context)
    } else {
        context.new_child_control_flow(ContextKind::Loop, string_table, path_fork)?
    };
    let trimmed_header_end = slot_loop_header_end(&window, start_index, body_start_index);
    let slot_source =
        detect_slot_loop_source(&mut window, start_index, trimmed_header_end, string_table)?;
    let (parsed_header, mut body_context) = if let Some(slot_source) = slot_source {
        // Publication keeps a slot loop as its own structural piece, so a head prefix or
        // receiver sharing its aggregate boundary would be lost on import.
        if shared_head {
            return Err(with_token_span(
                token_stream,
                marker_span,
                templates::invalid_template_structure(
                    InvalidTemplateStructureReason::SlotLoopSharedHead,
                    Some(SourceSpan::new(token_stream.source_id(), marker_span)),
                ),
            )
            .into());
        }
        let (slot_header, body_context) = parse_slot_loop_header(
            &mut window,
            slot_source,
            token_stream.span_at(body_start_index),
            trimmed_header_end,
            header_context,
            context,
            type_interner,
            expression_builder,
            const_values,
            &mut warnings,
            string_table,
            path_fork,
            SourceSpan::new(token_stream.source_id(), marker_span),
        )?;
        (ParsedTemplateLoopHeader::Slot(slot_header), body_context)
    } else {
        let required_template = matches!(
            validation_mode,
            TemplateControlFlowValidationMode::ConstRequired
        )
        .then(|| SourceSpan::new(token_stream.source_id(), marker_span));
        let (parsed_header, body_context) = parse_loop_header_cursor(
            &mut window,
            required_template,
            header_context,
            type_interner,
            expression_builder,
            const_values,
            &mut warnings,
            string_table,
            path_fork,
        )?;
        (
            ParsedTemplateLoopHeader::Ordinary(parsed_header),
            body_context,
        )
    };

    for warning in warnings {
        context.emit_warning(warning);
    }

    let mut header = match parsed_header {
        ParsedTemplateLoopHeader::Slot(slot_header) => TemplateLoopHeaderDraft::SlotCollection {
            bindings: slot_header.bindings,
            key: slot_header.key,
            source: slot_header.source,
            output: slot_header.output,
        },
        ParsedTemplateLoopHeader::Ordinary(parsed_header) => match parsed_header {
            ParsedLoopHeader::Conditional { condition } => match condition {
                StatementExpression::Built(condition) => {
                    TemplateLoopHeaderDraft::Concrete(TemplateLoopHeader::Conditional { condition })
                }

                StatementExpression::Retained(deferred) => {
                    // The condition's fragment belongs to the body that raised it: this suffix's
                    // enclosing context owns the numeric domain whose root completion selects the
                    // origin's type.
                    TemplateLoopHeaderDraft::RetainedCondition {
                        domain: context.numeric_domain_id(),
                        deferred: Box::new(deferred),
                    }
                }
            },

            ParsedLoopHeader::Range(header) => match header {
                ParsedRangeHeader::Concrete { bindings, range } => {
                    TemplateLoopHeaderDraft::Concrete(TemplateLoopHeader::Range { bindings, range })
                }

                ParsedRangeHeader::Deferred(header) => TemplateLoopHeaderDraft::RetainedRange {
                    // The header's exact domain is a forward result of its bounds' selected types;
                    // this suffix's enclosing context owns the numeric domain whose root completes it.
                    domain: context.numeric_domain_id(),
                    header: Box::new(header),
                },
            },
            ParsedLoopHeader::Collection {
                bindings,
                iterable,
                step,
                step_marker_span,
                pending_item,
            } => {
                // Select stored text before TIR classifies the header, preserving the
                // authored field span and the projected constant's provenance.
                let iterable = match iterable {
                    StatementExpression::Built(source)
                        if expression_builder.view(source)?.success_types()
                            == [builtin_type_ids::STRING] =>
                    {
                        let original = expression_builder.own(source);
                        let projected = project_explicit_const_record_field(
                            original,
                            context,
                            path_fork,
                            expression_builder,
                            const_values,
                        )?;
                        StatementExpression::Built(match projected {
                            Some(projected) => expression_builder
                                .preserve_authored_metadata(projected, original)?
                                .id(),
                            None => source,
                        })
                    }
                    other => other,
                };
                let retained_step = step
                    .as_ref()
                    .is_some_and(|slot| matches!(slot, StatementExpression::Retained(_)));
                match (iterable, pending_item) {
                    (StatementExpression::Built(iterable), None) if !retained_step => {
                        let step = match step {
                            Some(StatementExpression::Built(step)) => Some(step),
                            Some(StatementExpression::Retained(_)) => {
                                return Err(TemplateError::from(InfrastructureFailure::internal(
                                    CompilerStage::AstConstruction,
                                    "a collection loop step was retained after its header parsed as concrete.",
                                )));
                            }
                            None => None,
                        };
                        TemplateLoopHeaderDraft::Concrete(TemplateLoopHeader::Collection {
                            bindings,
                            iterable,
                            step,
                        })
                    }

                    (StatementExpression::Built(_), Some(_)) => {
                        return Err(TemplateError::from(InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "a collection loop source was built after its loop declared a pending item.",
                        )));
                    }

                    (iterable, pending_item) => {
                        TemplateLoopHeaderDraft::RetainedCollection {
                            // The retained slot's origin type is selected at the body root, and this
                            // suffix's enclosing context owns the numeric domain whose root completes
                            // it. The bindings are concrete except a pending item, which that root
                            // declares from the source. The step marker span keeps a completed `Bool`
                            // source's diagnostic at the authored `by`.
                            domain: context.numeric_domain_id(),
                            bindings,
                            pending_item,
                            iterable,
                            step,
                            step_marker_span,
                        }
                    }
                }
            }
        },
    };

    // A required template can be prepared again without the declaration's
    // visibility table. Retain every resolved header operand in source order.
    if validation_mode == TemplateControlFlowValidationMode::ConstRequired
        && let TemplateLoopHeaderDraft::Concrete(header) = &mut header
    {
        let mut resolve = |operand| {
            inline_source_consts_for_const_required_expression(
                operand,
                context,
                expression_builder,
                const_values,
                string_table,
                path_fork,
            )
        };
        match header {
            TemplateLoopHeader::Conditional { condition } => *condition = resolve(*condition)?,
            TemplateLoopHeader::Range { range, .. } => {
                range.start = resolve(range.start)?;
                range.end = resolve(range.end)?;
                range.step = range.step.map(resolve).transpose()?;
            }
            TemplateLoopHeader::Collection { iterable, step, .. } => {
                *iterable = resolve(*iterable)?;
                *step = step.map(resolve).transpose()?;
            }
            TemplateLoopHeader::SlotCollection { .. } => {}
        }
    }

    token_stream
        .set_position(body_start_index + 1)
        .map_err(TemplateError::from)?;

    if context.completes_calls_eagerly()
        && header.skips_body(context, expression_builder, const_values, string_table)?
    {
        body_context.discard_payload();
    }

    let span = SourceSpan::new(token_stream.source_id(), marker_span);
    body_context.enter_template_loop(
        matches!(&header, TemplateLoopHeaderDraft::SlotCollection { .. }).then_some(span),
    );

    Ok(TemplateBodyParseMode::Loop(Box::new(
        TemplateLoopBodyParseInput {
            header,
            body_context,
            span: Some(span),
        },
    )))
}

/// Parsed slot-loop source metadata from the loop suffix.
struct SlotLoopSourceSyntax {
    key: SlotKey,
    /// Opening bracket of `[T]`, or the `from`/key span when the type is missing.
    type_syntax: Result<usize, Option<SourceSpan>>,
}

/// One parsed slot loop header ready for body construction.
struct ParsedSlotLoopHeader {
    bindings: Box<LoopBindings>,
    key: SlotKey,
    source: TemplateIrNodeId,
    output: ConstructionOutput,
}

/// Parsed loop header before body construction.
enum ParsedTemplateLoopHeader {
    Ordinary(ParsedLoopHeader),
    Slot(ParsedSlotLoopHeader),
}

/// Exclusive end of the loop header, excluding trailing newline tokens.
fn slot_loop_header_end(
    token_stream: &AstCursor<'_>,
    header_start: usize,
    body_start: usize,
) -> usize {
    let mut end = body_start;
    while end > header_start
        && token_stream
            .token_ref_at(end - 1)
            .is_some_and(|token| token.tag() == TokenTag::NEWLINE)
    {
        end -= 1;
    }
    end
}

/// First non-newline token in a bounded half-open window.
fn first_near_token(token_stream: &AstCursor<'_>, start: usize, end: usize) -> Option<usize> {
    (start..end).find(|index| {
        token_stream
            .token_ref_at(*index)
            .is_some_and(|token| token.tag() != TokenTag::NEWLINE)
    })
}

fn token_tag_in_window(token_stream: &AstCursor<'_>, index: usize) -> Option<TokenTag> {
    token_stream.token_ref_at(index).map(|token| token.tag())
}

/// Exact span covering two short tokens when their local ranges are inline.
fn inline_token_range_span(
    token_stream: &AstCursor<'_>,
    start_index: usize,
    end_index: usize,
) -> Option<SourceSpan> {
    let start = token_stream.span_at(start_index)?;
    let end = token_stream.span_at(end_index)?;
    let start_range = start.local().inline_range()?;
    let end_range = end.local().inline_range()?;
    let length = end_range.end().checked_sub(start_range.start())?;
    let local = LocalSpan::exact_inline(start_range.start(), length)?;
    Some(SourceSpan::new(start.source(), local))
}

/// Span of a slot-loop `from` that nothing but newlines separates from the head boundary.
///
/// WHAT: matches `[loop from]` and `[loop from:...]`, whose `from` has no key or type.
fn bare_slot_loop_from_span(token_stream: &AstCursor<'_>, start: usize) -> Option<SourceSpan> {
    let end = token_stream.length();
    let from = first_near_token(token_stream, start, end)?;
    if token_tag_in_window(token_stream, from) != Some(TokenTag::FROM) {
        return None;
    }
    let boundary = first_near_token(token_stream, from + 1, end);
    let boundary_tag = boundary.and_then(|index| token_tag_in_window(token_stream, index));
    match boundary_tag {
        Some(TokenTag::TEMPLATE_CLOSE | TokenTag::START_TEMPLATE_BODY) => {
            token_stream.span_at(from)
        }
        _ => None,
    }
}

/// Detect the slot-loop spelling immediately after `loop`: `from [T]`,
/// `from key [T]` or `from <positive integer> [T]`.
///
/// The `from` keyword always introduces a slot-loop source, so the shared key parser
/// validates its optional key and rejects piped or malformed targets through the same
/// diagnostics as `[from]`, `[in]` and `[if from]`.
fn detect_slot_loop_source(
    token_stream: &mut AstCursor<'_>,
    header_start: usize,
    header_end: usize,
    string_table: &mut StringTable,
) -> ControlFlowSuffixResult<Option<SlotLoopSourceSyntax>> {
    let Some(first) = first_near_token(token_stream, header_start, header_end) else {
        return Ok(None);
    };
    if token_tag_in_window(token_stream, first) != Some(TokenTag::FROM) {
        return Ok(None);
    }
    let Some(after_from) = first_near_token(token_stream, first + 1, header_end) else {
        return Ok(Some(SlotLoopSourceSyntax {
            key: SlotKey::Default,
            type_syntax: Err(token_stream.span_at(first)),
        }));
    };
    token_stream
        .set_position(after_from)
        .map_err(TemplateError::from)?;
    let directive_name = string_table.intern("loop from");
    let key = parse_slot_key(
        directive_name,
        token_stream,
        string_table,
        SlotKeyForm::Loop,
    )?;
    let type_start = first_near_token(token_stream, token_stream.position(), header_end);
    let type_syntax = match type_start {
        Some(index)
            if token_tag_in_window(token_stream, index) == Some(TokenTag::TEMPLATE_HEAD) =>
        {
            Ok(index)
        }
        _ => {
            let key_span = match key {
                SlotKey::Default => None,
                _ => token_stream.span_at(after_from),
            };
            Err(inline_token_range_span(token_stream, first, after_from).or(key_span))
        }
    };
    Ok(Some(SlotLoopSourceSyntax { key, type_syntax }))
}

/// Parse and resolve the slot-loop type, bindings and source child construction.
#[allow(
    clippy::too_many_arguments,
    reason = "slot loop parsing consumes the shared suffix parser inputs and source identity"
)]
fn parse_slot_loop_header(
    token_stream: &mut AstCursor<'_>,
    syntax: SlotLoopSourceSyntax,
    body_separator: Option<SourceSpan>,
    header_end: usize,
    header_context: ScopeContext,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    warnings: &mut Vec<DiagnosticDraft>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    loop_span: SourceSpan,
) -> ControlFlowSuffixResult<(ParsedSlotLoopHeader, ScopeContext)> {
    let SlotLoopSourceSyntax { key, type_syntax } = syntax;
    let type_index = match type_syntax {
        Ok(type_index) => type_index,
        Err(missing_span) => {
            return Err(templates::invalid_template_structure(
                InvalidTemplateStructureReason::SlotLoopMissingCollectionType,
                missing_span.or(Some(loop_span)),
            )
            .into());
        }
    };
    let authored_type_span = token_stream.span_at(type_index).unwrap_or(loop_span);
    let after_open = first_near_token(token_stream, type_index + 1, header_end);
    if let Some(closing_index) = after_open
        .filter(|index| token_tag_in_window(token_stream, *index) == Some(TokenTag::TEMPLATE_CLOSE))
    {
        let missing_span = inline_token_range_span(token_stream, type_index, closing_index)
            .or(Some(authored_type_span));
        return Err(templates::invalid_template_structure(
            InvalidTemplateStructureReason::SlotLoopMissingCollectionType,
            missing_span,
        )
        .into());
    }

    let (parsed_type, type_end) = {
        token_stream
            .set_position(type_index)
            .map_err(TemplateError::from)?;
        let mut declaration = token_stream.declaration_cursor();
        let parsed = parse_type_annotation_cursor(
            &mut declaration,
            TypeAnnotationContext::SignatureParameter,
            string_table,
            TypeLineBreaks::Whitespace,
        )
        .map_err(|failure| match failure {
            HeaderParseFailure::Diagnostic(diagnostic) => TemplateError::Diagnostic(diagnostic),
            HeaderParseFailure::Infrastructure(error) => TemplateError::from(error),
        })?;
        (parsed, declaration.position())
    };
    let mut type_end = type_end.min(header_end);
    while type_end > type_index + 1
        && token_tag_in_window(token_stream, type_end - 1) == Some(TokenTag::NEWLINE)
    {
        type_end -= 1;
    }
    let type_span = inline_token_range_span(token_stream, type_index, type_end.saturating_sub(1))
        .or(Some(authored_type_span));
    let collection_type = {
        let mut type_resolution_context =
            TypeResolutionContext::from_inputs(TypeResolutionContextInputs {
                declaration_table: &context.top_level_declarations,
                visible_declaration_ids: context.visible_declaration_ids.as_ref(),
                visible_external_symbols: context
                    .file_visibility
                    .as_ref()
                    .map(|fv| &fv.visible_external_symbols),
                visible_source_bindings: context
                    .file_visibility
                    .as_ref()
                    .map(|fv| &fv.visible_source_names),
                visible_type_aliases: context
                    .file_visibility
                    .as_ref()
                    .map(|fv| &fv.visible_type_alias_names),
                resolved_type_aliases: context.resolved_type_aliases.as_deref(),
                generic_declarations_by_path: context.generic_declarations_by_path.as_deref(),
                resolved_struct_fields_by_path: context.resolved_struct_fields_by_path.as_deref(),
                type_environment: type_interner.environment_mut_for_derived_types(),
                const_values: &*const_values,
                visible_namespace_records: context
                    .file_visibility
                    .as_ref()
                    .map(|fv| &fv.visible_namespace_records),
                trait_environment: Some(context.trait_environment()),
                trait_evidence_environment: Some(context.trait_evidence_environment()),
                visible_trait_names: context
                    .file_visibility
                    .as_ref()
                    .map(|fv| &fv.visible_trait_names),
            })
            .with_active_generic_type_context(context.active_generic_type_context());
        resolve_parsed_type_annotation(
            &parsed_type,
            type_span,
            &mut type_resolution_context,
            string_table,
            Some(context),
        )?
    };
    let Some(collection_type) = collection_type.type_id else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "slot loop collection type annotation resolved without a TypeId",
        )
        .into());
    };
    let element_type = {
        let environment = type_interner.environment();
        if environment.is_map_type(collection_type) {
            return Err(templates::invalid_template_structure(
                InvalidTemplateStructureReason::SlotLoopMapSource,
                type_span,
            )
            .into());
        }
        if environment
            .collection_fixed_capacity(collection_type)
            .is_some()
        {
            return Err(templates::invalid_template_structure(
                InvalidTemplateStructureReason::SlotLoopFixedCapacitySource,
                type_span,
            )
            .into());
        }
        let Some(element_type) = environment.collection_element_type(collection_type) else {
            return Err(templates::invalid_template_structure(
                InvalidTemplateStructureReason::SlotLoopSourceNotCollection,
                type_span,
            )
            .into());
        };
        // `[Char]` is `String`, whose text contract an ordered source receiver cannot share.
        if element_type == environment.builtins().char {
            return Err(templates::invalid_template_structure(
                InvalidTemplateStructureReason::SlotLoopTextSource,
                type_span,
            )
            .into());
        }
        element_type
    };

    for index in type_end..header_end {
        match token_tag_in_window(token_stream, index) {
            Some(TokenTag::BY) => {
                return Err(templates::invalid_template_structure(
                    InvalidTemplateStructureReason::SlotLoopStepNotSupported,
                    token_stream.span_at(index),
                )
                .into());
            }
            Some(TokenTag::ASSIGN) => {
                return Err(templates::invalid_template_structure(
                    InvalidTemplateStructureReason::SlotLoopFallbackNotAllowed,
                    token_stream.span_at(index),
                )
                .into());
            }
            _ => {}
        }
    }

    // Unlike an ordinary collection loop, a slot loop must name its item. The colon
    // is just outside the bounded header, even when newlines follow the type.
    let Some(binding_start) = first_near_token(token_stream, type_end, header_end) else {
        return Err(templates::invalid_template_structure(
            InvalidTemplateStructureReason::SlotLoopMissingItemBinding,
            body_separator,
        )
        .into());
    };
    if token_tag_in_window(token_stream, binding_start) != Some(TokenTag::TYPE_PARAMETER_BRACKET) {
        return Err(templates::invalid_template_structure(
            InvalidTemplateStructureReason::UnexpectedTokenAfterControlFlowSuffix,
            token_stream.span_at(binding_start),
        )
        .into());
    }
    let (bindings, header_context) = parse_slot_loop_bindings_cursor(
        token_stream,
        type_index,
        header_end,
        header_context,
        element_type,
        type_interner,
        expression_builder,
        const_values,
        warnings,
        string_table,
        path_fork,
    )?;

    let output = ConstructionOutput::Ordered {
        collection_type,
        element_type,
    };
    let source = {
        let mut store = context.template_ir_store.borrow_mut();
        let occurrence_id = store.next_slot_occurrence_id();
        let placeholder = TirSlotPlaceholder::new(key, occurrence_id, None);
        // The collection type is the receiving contract that diagnostics name.
        let slot_node = store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Slot { placeholder },
            type_span,
        ));
        let root = store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::Sequence {
                children: vec![slot_node],
            },
            Some(loop_span),
        ));
        let summary = summarize_existing_root(&store, root)?;
        let mut template = TemplateIr::new(
            root,
            Style::default(),
            TemplateType::String,
            summary,
            Some(loop_span),
        );
        template.output = output;
        let template_id = store.push_template(template);
        store.push_node(TemplateIrNode::new(
            TemplateIrNodeKind::ChildTemplate {
                reference: TemplateTirChildReference::new(
                    template_id,
                    TemplateTirPhase::Parsed,
                    TemplateViewContext::default(),
                ),
            },
            Some(loop_span),
        ))
    };

    Ok((
        ParsedSlotLoopHeader {
            bindings,
            key,
            source,
            output,
        },
        header_context,
    ))
}

/// Walk past newlines to the next meaningful token.
///
/// WHAT: reports whether that token ends the suffix instead of opening a header.
/// WHY: the suffix header must reject `loop` with nothing between it and the body.
fn next_meaningful_token_is_body_boundary(token_stream: &mut AstCursor) -> bool {
    let resume = token_stream.position();
    let end = token_stream.length();
    let mut boundary = true;
    while token_stream.position() < end && !token_stream.is_at_end() {
        let tag = token_stream.current_tag();
        if matches!(
            tag,
            TokenTag::START_TEMPLATE_BODY | TokenTag::TEMPLATE_CLOSE | TokenTag::EOF
        ) {
            break;
        }
        if tag != TokenTag::NEWLINE {
            boundary = false;
            break;
        }
        token_stream.advance();
    }
    token_stream
        .set_position(resume)
        .expect("suffix boundary resume stays inside the active parser view");
    boundary
}

fn ensure_suffix_ends_at_body_start(token_stream: &AstCursor) -> ControlFlowSuffixResult<()> {
    match token_stream.current_tag() {
        TokenTag::START_TEMPLATE_BODY => Ok(()),
        TokenTag::COMMA => Err(with_current_token_span(
            token_stream,
            templates::invalid_template_structure(
                InvalidTemplateStructureReason::ControlFlowSuffixNotFinal,
                None,
            ),
        )
        .into()),
        _ => Err(with_current_token_span(
            token_stream,
            templates::invalid_template_structure(
                InvalidTemplateStructureReason::UnexpectedTokenAfterControlFlowSuffix,
                None,
            ),
        )
        .into()),
    }
}

/// Walk to the terminator that ends a control-flow suffix.
///
/// WHAT: reports the top-level `StartTemplateBody` index, or the ready diagnostic when the
/// suffix reaches a `TemplateClose` or `Eof` first.
fn find_template_body_start(token_stream: &mut AstCursor) -> ControlFlowSuffixResult<usize> {
    let resume = token_stream.position();
    let end = token_stream.length();
    let mut nesting_depth = NestingDepth::default();
    let mut outcome: Option<ControlFlowSuffixResult<usize>> = None;
    while token_stream.position() < end && !token_stream.is_at_end() {
        let tag = token_stream.current_tag();
        let is_top_level = nesting_depth.is_top_level();
        if is_top_level && tag == TokenTag::START_TEMPLATE_BODY {
            outcome = Some(Ok(token_stream.position()));
            break;
        }
        if is_top_level && matches!(tag, TokenTag::TEMPLATE_CLOSE | TokenTag::EOF) {
            let span = token_stream.current_span();
            outcome = Some(Err(with_token_span(
                token_stream,
                span.local(),
                templates::invalid_template_structure(
                    InvalidTemplateStructureReason::UnexpectedTokenAfterControlFlowSuffix,
                    Some(span),
                ),
            )
            .into()));
            break;
        }
        // A nested `Eof` never advances; stop instead of re-reading it.
        if tag == TokenTag::EOF {
            break;
        }
        nesting_depth.step_tag(tag);
        token_stream.advance();
    }
    token_stream
        .set_position(resume)
        .map_err(TemplateError::from)?;
    outcome.unwrap_or_else(|| {
        Err(with_current_token_span(
            token_stream,
            templates::invalid_template_structure(
                InvalidTemplateStructureReason::UnexpectedTokenAfterControlFlowSuffix,
                None,
            ),
        )
        .into())
    })
}

/// Attach the exact source span for a direct suffix diagnostic.
fn with_current_token_span(
    token_stream: &AstCursor,
    mut diagnostic: DiagnosticDraft,
) -> DiagnosticDraft {
    if diagnostic.primary_span().is_none() {
        diagnostic.set_primary_span(Some(token_stream.current_span()));
    }
    diagnostic
}
fn with_token_span(
    token_stream: &AstCursor,
    span: LocalSpan,
    mut diagnostic: DiagnosticDraft,
) -> DiagnosticDraft {
    if diagnostic.primary_span().is_none() {
        diagnostic.set_primary_span(Some(SourceSpan::new(token_stream.source_id(), span)));
    }
    diagnostic
}

/// Read-only current-token local span on the canonical cursor view.
///
/// WHAT: reports the `LocalSpan` of the suffix marker token without advancing
/// the stream.
/// WHY: marker payloads join with `source_id` at the diagnostic site.
fn current_token_local_span(token_stream: &AstCursor) -> LocalSpan {
    token_stream.current_span().local()
}

/// Walk the canonical suffix window looking for a top-level `,`.
///
/// WHAT: reports whether the suffix window holds a top-level comma outside `|...|` bindings.
/// WHY: the window enforces the half-open bound (dense segmented coordinates included), so the
/// scan cannot observe tokens after the `StartTemplateBody` terminator.
fn has_top_level_suffix_separator_in_window(window: &mut AstCursor) -> bool {
    let resume = window.position();
    let end = window.length();
    let mut nesting_depth = NestingDepth::default();
    let mut pipe_depth = 0usize;
    let mut separated = false;
    while window.position() < end && !window.is_at_end() {
        let tag = window.current_tag();
        if nesting_depth.is_top_level() {
            if tag == TokenTag::TYPE_PARAMETER_BRACKET {
                pipe_depth = if pipe_depth == 0 { 1 } else { 0 };
            } else if pipe_depth == 0 && tag == TokenTag::COMMA {
                separated = true;
                break;
            }
        }
        // `Eof` never advances, so stop before re-reading it.
        if tag == TokenTag::EOF {
            break;
        }
        nesting_depth.step_tag(tag);
        window.advance();
    }
    window
        .set_position(resume)
        .expect("suffix separator resume stays inside the active parser view");
    separated
}
