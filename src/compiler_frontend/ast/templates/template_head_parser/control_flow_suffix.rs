//! Template head suffix parsing for `if` and `loop`.
//!
//! WHAT: turns final template-head control-flow suffixes into a structured body
//! parser mode.
//! WHY: the head parser must recognize control flow before body parsing, but
//! body construction belongs to the body parser under the selected binding scope.

use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::field_access::project_explicit_const_record_field;
use crate::compiler_frontend::ast::numeric_construction::{
    DeferredArmPattern, StatementExpression,
};
use crate::compiler_frontend::ast::statements::if_headers::{ParsedIfHeader, parse_if_header};
use crate::compiler_frontend::ast::statements::loop_headers::{
    ParsedLoopHeader, ParsedRangeHeader, parse_loop_header_cursor,
};
use crate::compiler_frontend::ast::templates::error::TemplateError;
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBodyParseMode, TemplateBranchSelector, TemplateBranchSelectorDraft,
    TemplateControlFlowValidationMode, TemplateIfBodyParseInput, TemplateLoopBodyParseInput,
    TemplateLoopHeader, TemplateLoopHeaderDraft,
    inline_source_consts_for_const_required_expression,
    inline_source_consts_for_const_required_if_condition,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::{ContextKind, ScopeContext};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::InvalidTemplateStructureReason;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::templates;
use crate::compiler_frontend::datatypes::builtin_type_ids;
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

    let parsed_header = parse_if_header(
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    )?;

    ensure_suffix_ends_at_body_start(token_stream)?;
    token_stream.advance(); // consume `:`
    let (mut condition, mut then_context) = match parsed_header {
        ParsedIfHeader::BoolCondition { condition } => {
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

        ParsedIfHeader::OptionPresentCapture {
            scrutinee,
            pattern,
            then_context,
        } => {
            let then_context = then_context.new_child_control_flow(
                ContextKind::Branch,
                string_table,
                path_fork,
            )?;
            let selector = match (scrutinee, pattern) {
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

        ParsedIfHeader::MatchStyle { scrutinee } => {
            // The subject travels as a statement continuation, so its authored span is the span of
            // whichever shape it holds; a template head has no match-style body to host it.
            let scrutinee_span = match &scrutinee {
                StatementExpression::Built(expression) => {
                    expression_builder.view(*expression)?.span()
                }
                StatementExpression::Retained(deferred) => deferred.span,
            };

            return Err(with_token_span(
                token_stream,
                marker_span,
                templates::invalid_template_structure(
                    InvalidTemplateStructureReason::TemplateMatchStyleControlFlowUnsupported,
                    scrutinee_span,
                ),
            )
            .into());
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
#[allow(
    clippy::too_many_arguments,
    reason = "the validation mode is a separate input beside the usual parser borrows"
)]
pub(crate) fn parse_loop_suffix(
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
    let (parsed_header, mut body_context) = parse_loop_header_cursor(
        &mut window,
        header_context,
        type_interner,
        expression_builder,
        const_values,
        &mut warnings,
        string_table,
        path_fork,
    )?;

    for warning in warnings {
        context.emit_warning(warning);
    }

    let header = match parsed_header {
        ParsedLoopHeader::Conditional { condition } => match condition {
            StatementExpression::Built(mut expression) => {
                if validation_mode == TemplateControlFlowValidationMode::ConstRequired {
                    expression = inline_source_consts_for_const_required_expression(
                        expression,
                        context,
                        expression_builder,
                        const_values,
                        string_table,
                    )?;
                }

                TemplateLoopHeaderDraft::Concrete(TemplateLoopHeader::Conditional {
                    condition: expression,
                })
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
    };

    token_stream
        .set_position(body_start_index + 1)
        .map_err(TemplateError::from)?;

    if context.completes_calls_eagerly()
        && header.skips_body(context, expression_builder, const_values, string_table)?
    {
        body_context.discard_payload();
    }

    Ok(TemplateBodyParseMode::Loop(Box::new(
        TemplateLoopBodyParseInput {
            header,
            body_context,
            span: Some(SourceSpan::new(token_stream.source_id(), marker_span)),
        },
    )))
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
