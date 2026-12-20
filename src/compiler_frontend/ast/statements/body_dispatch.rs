//! Function-body statement dispatch loop.
//!
//! WHAT: routes one function/start-function token stream through statement-position parsing.
//! WHY: centralized dispatch keeps control flow readable while specialized helpers own detailed
//!      syntax handling (symbol statements, returns, expression statements).

use crate::ast_log;
use crate::compiler_frontend::ast::ast_nodes::{AstNode, NodeKind};
use crate::compiler_frontend::ast::const_values::ConstValueStore;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::directive_wait::DirectiveFrame;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::expressions::failure_classification::pending_function_failure_facts;
use crate::compiler_frontend::ast::module_ast::scope_context::EnclosingCallableOwner;
use crate::compiler_frontend::ast::numeric_construction::{
    BodyDraft, DeferredBody, DeferredConstruct, NumericContinuation, StatementExpression,
};
use crate::compiler_frontend::ast::statements::asserts::parse_assert_statement;
use crate::compiler_frontend::ast::statements::body_expr_stmt::push_statement_expression;
use crate::compiler_frontend::ast::statements::body_return::parse_return_statement;
use crate::compiler_frontend::ast::statements::body_symbol::{
    parse_symbol_statement, parse_this_statement, reject_numeric_dependency_in_multi_bind,
};
use crate::compiler_frontend::ast::statements::branching::create_branch;
use crate::compiler_frontend::ast::statements::collections::check_entry_bracket;
use crate::compiler_frontend::ast::statements::declared_regions::classify_deferred_declared_region_header;
use crate::compiler_frontend::ast::statements::diagnostics::{
    UnexpectedScopeCloseContext, last_child_closer_span, same_line_scope_sibling, scope_opening_at,
    unexpected_scope_close, unexpected_statement_token,
};
use crate::compiler_frontend::ast::statements::loops::create_loop;
use crate::compiler_frontend::ast::statements::multi_bind::{
    MultiBindStatement, parse_multi_bind_statement,
};
use crate::compiler_frontend::ast::statements::numeric_body_completion::complete_numeric_body;
use crate::compiler_frontend::ast::statements::value_production::parse_values::ProducedValuesParseInput;
use crate::compiler_frontend::ast::statements::value_production::{
    ProducedValues, ThenValueContinuation, ThenValueSlot, ValueReceiverKind,
    is_missing_produced_value_boundary, parse_retained_produced_values,
};
use crate::compiler_frontend::ast::templates::create_template_node::TemplatePosition;
use crate::compiler_frontend::ast::templates::template::{Template, TemplateType};
use crate::compiler_frontend::ast::templates::tir::TemplateReceivingEvidence;
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::{AstConstraintBoundary, AstConstraintStatementSpan};
use crate::compiler_frontend::ast::{ContextKind, ScopeContext};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, names_declarations, templates, token_lexical,
};
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, InvalidAssignmentTargetReason, InvalidControlFlowStatementReason,
    InvalidFallibleHandlingReason, InvalidStandaloneStatementReason,
    InvalidTemplateDirectiveReason, SourceScopeConstruct,
};
use crate::compiler_frontend::keywords::PRESENCE_GUARD_SPELLING;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::style_directives::{
    ConstraintDirectiveSpans, SourceConstraintSet, SourceOperandFoldResources,
    parse_statement_source_directive_run,
};
use crate::compiler_frontend::symbols::identifier_policy;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::syntax_errors::statement_position::check_statement_common_mistake;
use crate::compiler_frontend::tokenizer::line_scanning::ScopeOpening;
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::utilities::token_scan::NestingDepth;
use crate::compiler_frontend::value_mode::ValueMode;

/// AST body parsing carries authored diagnostics and internal retained-data failures separately.
///
/// The module emitter is the reporting boundary: it renders diagnostics and forwards
/// `InfrastructureFailure` values unchanged. Nested statement parsers therefore must not collapse this
/// result back into a diagnostic when a nested header reads a stream without canonical provenance.
type StatementDispatchResult<T> = Result<T, ExpressionParseError>;

/// One parsed statement body before its numeric-dependent positions resolve.
///
/// WHAT: an independent body root completes its construction state and returns finished nodes;
///       a nested body returns its authored-order draft, whose pending positions resolve when the
///       enclosing root completes.
/// WHY: one function body (or root/concrete-generic body) owns the numeric construction domain,
///      while nested blocks share it. Returning the draft from nested parses is what lets a
///      construct retain its body in authored order instead of re-parsing tokens later.
pub(crate) enum ParsedBody {
    /// An independent body root: pending state is complete and released.
    Complete(Vec<AstNode>),
    /// A nested body sharing an enclosing root's domain.
    Draft(BodyDraft),
}

impl ParsedBody {
    /// Demand the finished node list of an independent body root.
    ///
    /// WHAT: returns the completed nodes for a root parse, and a precise invariant failure when a
    ///       body that was entered as a root returned a nested draft instead.
    /// WHY: only a caller that passed a root context may publish body nodes; a draft at that
    ///      boundary means the context never owned a construction domain, and silently unwrapping
    ///      it would let unresolved origins reach later stages.
    pub(crate) fn expect_complete_nodes(
        self,
        position: &str,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        match self {
            ParsedBody::Complete(nodes) => Ok(nodes),
            ParsedBody::Draft(_) => Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                format!(
                    "{position} returned a nested numeric draft instead of completed body nodes"
                ),
            )
            .into()),
        }
    }
}

fn statement_dispatch_error(diagnostic: DiagnosticDraft) -> ExpressionParseError {
    diagnostic.into()
}

struct StatementTemplateResources<'a, 'env> {
    type_interner: &'a mut AstTypeInterner<'env>,
    expression_builder: &'a mut AstExpressionBuilder,
    const_values: &'a mut ConstValueStore,
    string_table: &'a mut StringTable,
    path_fork: &'a mut PathInternerFork,
}

/// Parses one template that statement dispatch owns and rejects a root body-only directive.
///
/// WHAT: a `$note` or `if from` belongs inside a template body, so a root one reports its
///       placement error at the directive. Every other parsed template returns to the caller.
/// WHY: the parsed root kind is authoritative. A literal or identifier merely spelled `note` is
///      ordinary content, and only the template parser knows which directive the head holds.
fn parse_statement_template(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    resources: StatementTemplateResources<'_, '_>,
    position: TemplatePosition,
    receiving: TemplateReceivingEvidence,
) -> StatementDispatchResult<Template> {
    let StatementTemplateResources {
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    } = resources;
    let template_span = Some(token_stream.current_span());
    let template_context = context.new_template_parsing_context();
    let template = Template::new_with_type_interner(
        token_stream,
        context.scope,
        &template_context,
        type_interner,
        expression_builder,
        const_values,
        position,
        receiving,
        string_table,
        path_fork,
    )?
    .template;
    let placement_error = {
        let store = context.template_ir_store.borrow();
        let template_ir = store
            .get_template(template.tir_reference.root)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "parsed statement template kind was missing from its module-local TIR store.",
                )
            })?;
        let directive_span = template
            .body_only_directive_span
            .unwrap_or_else(|| template_span.into());
        match template_ir.kind {
            TemplateType::Comment => Some(templates::note_outside_template_body(
                string_table.intern("note"),
                directive_span.anchor,
            )),
            // A guard is a template-body child. A statement or `~[...]` fragment root never
            // supplies the receiving application that owns its presence.
            TemplateType::Supplied(_) => Some(templates::presence_guard_outside_template_body(
                string_table.intern(PRESENCE_GUARD_SPELLING),
                directive_span,
            )),
            _ => None,
        }
    };
    match placement_error {
        Some(diagnostic) => Err(statement_dispatch_error(diagnostic)),
        None => Ok(template),
    }
}

/// Builds the typed wrong-target diagnostic for a source directive in a nested position.
///
/// WHAT: a known `$config` token is never a statement or block-value entry, so every statement
///       and block-value start routes here instead of the generic unexpected-token path.
/// WHY: one helper keeps the directive named and the span authored across body dispatch and
///      ordinary bracket constructions.
pub(crate) fn source_directive_wrong_target_error(
    token_stream: &AstCursor,
    string_table: &mut StringTable,
) -> Result<ExpressionParseError, ExpressionParseError> {
    let directive = token_stream
        .current_string_id_in(string_table)?
        .ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "statement directive token had no string payload",
            )
        })?;
    Ok(templates::invalid_template_directive(
        Some(directive),
        InvalidTemplateDirectiveReason::WrongTarget,
        Some(token_stream.current_span()),
    )
    .into())
}

/// Returns the reserved-name diagnostic when an unmatched keyword writes a binding.
///
/// WHAT: accepts a keyword or word-operator token followed by an assignment operator, a
///       type-shaped token, a comma (first multi-bind target), or a symbol, with an assignment
///       later on the same logical line.
/// WHY: `by = 1`, `by I32 = 1` and `by, bx = pair()` are name attempts, so the reserved-word
///      diagnostic explains the authored mistake. Other unmatched keyword forms keep their
///      ordinary unexpected-token path.
fn keyword_binding_name_error(
    token_stream: &AstCursor,
    string_table: &mut StringTable,
) -> Option<DiagnosticDraft> {
    let next = token_stream.peek_next_tag()?;
    let name_shape = next.is_assignment_operator()
        || next.is_builtin_scalar_type_name()
        || matches!(
            next,
            TokenTag::SYMBOL | TokenTag::DATATYPE_NONE | TokenTag::TEMPLATE_HEAD | TokenTag::COMMA
        );
    if !name_shape || !logical_line_has_assignment(token_stream) {
        return None;
    }

    identifier_policy::reject_reserved_word_token(
        token_stream.current_tag(),
        Some(token_stream.current_span()),
        string_table,
    )
}

/// True when the current logical line contains a top-level assignment operator.
///
/// A binding writes `=` after its name, and a typed declaration writes it after the type. The scan
/// stops at the line boundary so a keyword in a call or operator expression stays unexpected-token
/// syntax rather than becoming a reserved-name report.
fn logical_line_has_assignment(token_stream: &AstCursor) -> bool {
    let mut depth = NestingDepth::default();
    let mut index = token_stream.position();
    while let Some(token) = token_stream.token_ref_at(index) {
        let tag = token.tag();
        if matches!(
            tag,
            TokenTag::NEWLINE | TokenTag::CLOSE_CURLY | TokenTag::EOF
        ) {
            break;
        }
        if depth.is_top_level() && tag.is_assignment_operator() {
            return true;
        }
        depth.step_tag(tag);
        index += 1;
    }
    false
}

/// Recognize only a named place followed by an assignment operator. A method call
/// interrupts this shape and remains owned by ordinary mutable-receiver parsing.
fn starts_prefixed_write(cursor: &AstCursor) -> bool {
    let mut index = cursor.position() + 1;
    let tag = |index| cursor.token_ref_at(index).map(|token| token.tag());
    if !matches!(tag(index), Some(TokenTag::SYMBOL | TokenTag::THIS)) {
        return false;
    }
    index += 1;
    while tag(index) == Some(TokenTag::DOT) && tag(index + 1) == Some(TokenTag::SYMBOL) {
        index += 2;
    }
    tag(index).is_some_and(TokenTag::is_assignment_operator)
}

/// Detect an assignment after a non-place marker operand without parsing and rewinding
/// a completed expression. Assignments nested in call arguments are not statement writes.
fn prefixed_nonplace_write(cursor: &AstCursor) -> bool {
    let mut index = cursor.position() + 1;
    let mut depth = NestingDepth::default();
    while let Some(token) = cursor.token_ref_at(index) {
        let tag = token.tag();
        if tag == TokenTag::EOF {
            return false;
        }
        if depth.is_top_level() {
            if matches!(
                tag,
                TokenTag::NEWLINE
                    | TokenTag::COMMA
                    | TokenTag::END
                    | TokenTag::ELSE
                    | TokenTag::CATCH
                    | TokenTag::THEN
                    | TokenTag::COLON
                    | TokenTag::CLOSE_PARENTHESIS
                    | TokenTag::CLOSE_CURLY
                    | TokenTag::TEMPLATE_CLOSE
            ) {
                return false;
            }
            if tag.is_assignment_operator() {
                return true;
            }
        }
        depth.step_tag(tag);
        index += 1;
    }
    false
}

/// Constraints attached to one upcoming statement by a source-directive run.
///
/// WHAT: the set to restore once the statement finishes, the effective set to record, and the
///       target's first authored token.
/// WHY: a statement annotation applies only to the immediately following statement subtree. This
///      loop-local record keeps the reset and the verification fact at the one point where the
///      parser knows both the enclosing and attached sets without threading a second context.
struct PendingStatementConstraints {
    enclosing: SourceConstraintSet,
    effective: SourceConstraintSet,
    start_span: SourceSpan,
    directive_spans: ConstraintDirectiveSpans,
}

/// Returns the last non-newline token span before the cursor.
///
/// WHAT: walks backwards from the current position, skipping newline tokens.
/// WHY: an annotated statement's authored range must end at its final meaningful token even when
///      the statement parser leaves its trailing newline for the next loop iteration.
fn last_statement_token_span(cursor: &AstCursor<'_>) -> Option<SourceSpan> {
    let mut index = cursor.position().min(cursor.length());
    while index > 0 {
        index -= 1;
        let token = cursor.token_ref_at(index)?;
        if token.tag() != TokenTag::NEWLINE {
            return Some(token.source_span());
        }
    }
    None
}

/// Restores the enclosing constraint set and records the completed statement boundary.
fn finish_pending_statement_constraints(
    context: &mut ScopeContext,
    cursor: &AstCursor<'_>,
    pending: PendingStatementConstraints,
) {
    context.set_source_constraints(pending.enclosing);
    let Some(function) = context.constraint_function else {
        return;
    };
    let end = last_statement_token_span(cursor).unwrap_or(pending.start_span);
    context
        .source_constraint_boundaries
        .borrow_mut()
        .push(AstConstraintBoundary {
            function,
            scope: context.scope,
            statement: Some(AstConstraintStatementSpan {
                start: pending.start_span,
                end,
            }),
            constraints: pending.effective,
            directive_spans: pending.directive_spans,
        });
}

/// A mandatory declaration operand can suspend one statement. Earlier statements and their
/// lexical bindings stay in this frame; only the interrupted statement resumes its own parser.
pub(crate) struct StatementBodyFrame {
    pub(in crate::compiler_frontend::ast) scope: ScopeContext<()>,
    statement_position: usize,
    draft: BodyDraft,
    constraints: Option<PendingStatementConstraints>,
    warnings: DiagnosticBag,
}

/// Parse the statements of one function, entry or nested block body.
///
/// The opening site diagnoses a missing closing brace. Entry roots, bounded callable bodies
/// and match arms whose enclosing match owns the closing brace do not require that site.
#[allow(
    clippy::too_many_arguments,
    reason = "function body keeps stream, scope, warnings and mutable parse resources apart"
)]
pub(crate) fn parse_function_body_statements(
    token_stream: &mut AstCursor,
    mut context: ScopeContext,
    body_opening: Option<ScopeOpening>,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    warnings: &mut DiagnosticBag,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> StatementDispatchResult<ParsedBody> {
    let (mut draft, mut constraints, mut body_warnings) =
        if let Some(DirectiveFrame::StatementBody(frame)) =
            context.directive_frame_if(|frame| matches!(frame, DirectiveFrame::StatementBody(_)))
        {
            let StatementBodyFrame {
                scope,
                statement_position,
                draft,
                constraints,
                warnings,
            } = *frame;
            context = scope.resume(&context);
            token_stream.set_position(statement_position)?;
            (draft, constraints, warnings)
        } else {
            (BodyDraft::new(), None, DiagnosticBag::new())
        };
    let mut statement_position = token_stream.position();
    let statements = parse_body_draft(
        token_stream,
        &mut context,
        body_opening,
        &mut draft,
        &mut constraints,
        &mut statement_position,
        &mut body_warnings,
        StatementTemplateResources {
            type_interner,
            expression_builder,
            const_values,
            string_table,
            path_fork,
        },
    );
    if let Err(ExpressionParseError::DirectiveOperand(mut wait)) = statements {
        wait.frames.push(DirectiveFrame::StatementBody(Box::new(
            StatementBodyFrame {
                scope: context.suspend(),
                statement_position,
                draft,
                constraints,
                warnings: body_warnings,
            },
        )));
        return Err(ExpressionParseError::DirectiveOperand(wait));
    }
    warnings.append(body_warnings);
    statements?;

    if let Some(pending) = constraints.take() {
        finish_pending_statement_constraints(&mut context, token_stream, pending);
    }
    warnings.extend(context.take_emitted_warnings());
    if !context.is_numeric_body_root() {
        return Ok(ParsedBody::Draft(draft));
    }

    let completed = complete_numeric_body(
        draft,
        &context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    );

    // Chained numeric decisions can emit warnings after the draft parses, even on failure.
    warnings.extend(context.take_emitted_warnings());
    let body_nodes = completed?;

    // Only completed callable bodies prove infallibility. Branch/loop bodies and unresolved
    // recursive edges cannot close the callee's failure contract on their own.
    if context
        .enclosing_callable
        .as_deref()
        .is_some_and(|contract| {
            contract.owner == EnclosingCallableOwner::Function && contract.error_type.is_none()
        })
        && context.active_generic_type_context().is_none()
        && let Some(functions) = &context.known_infallible_functions
    {
        let facts = pending_function_failure_facts(
            &body_nodes,
            &context.template_ir_store.borrow(),
            &*expression_builder,
        )?;
        if !facts.body.summary.has_pending_implicit()
            && facts.body.summary.summary.first_typed.is_none()
            && facts.assertion_message_calls.is_empty()
        {
            functions.borrow_mut().insert(context.scope);
        }
    }

    Ok(ParsedBody::Complete(body_nodes))
}

/// Dispatch statements into the saved draft. Record the active statement before entering a
/// child parser so a mandatory operand can suspend at the corresponding source boundary.
#[allow(
    clippy::too_many_arguments,
    reason = "the draft and lexical control state resume independently of compiler services"
)]
fn parse_body_draft(
    token_stream: &mut AstCursor,
    context: &mut ScopeContext,
    body_opening: Option<ScopeOpening>,
    draft: &mut BodyDraft,
    pending_statement_constraints: &mut Option<PendingStatementConstraints>,
    statement_position: &mut usize,
    warnings: &mut DiagnosticBag,
    resources: StatementTemplateResources<'_, '_>,
) -> StatementDispatchResult<()> {
    let StatementTemplateResources {
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    } = resources;
    // Constraints already attached to a suspended statement remain active while it resumes.
    let mut directive_just_attached = pending_statement_constraints.is_some();
    while token_stream.position() < token_stream.length() {
        *statement_position = token_stream.position();
        // The iteration right after attachment parses the annotated statement itself; the
        // following iteration is the first one allowed to close the attachment.
        if directive_just_attached {
            directive_just_attached = false;
        } else if let Some(pending) = pending_statement_constraints.take() {
            finish_pending_statement_constraints(context, token_stream, pending);
        }

        let current_tag = token_stream.current_tag();

        ast_log!("Parsing Token: ", #current_tag);

        if let Some(diagnostic) = same_line_scope_sibling(token_stream) {
            return Err(diagnostic.into());
        }

        if current_tag == TokenTag::STYLE_DIRECTIVE {
            let attachment = parse_statement_source_directive_run(
                token_stream,
                context,
                SourceOperandFoldResources {
                    type_interner,
                    expression_builder,
                    const_values,
                    string_table,
                    path_fork,
                },
                |cursor| {
                    matches!(
                        cursor.current_tag(),
                        TokenTag::CASE | TokenTag::WHEN | TokenTag::ELSE
                    )
                },
            )?;
            if !attachment.constraints.is_empty() {
                let enclosing = context.source_constraints();
                let effective = enclosing.union(attachment.constraints);
                context.set_source_constraints(effective);
                *pending_statement_constraints = Some(PendingStatementConstraints {
                    enclosing,
                    effective,
                    start_span: attachment.target_span,
                    directive_spans: attachment.directive_spans,
                });
                directive_just_attached = true;
            }
            continue;
        }

        // Statement-boundary `~[...]` is the explicit runtime fragment in the compiler-owned
        // entry body. Consume the marker so the template parser sees the opening head. The
        // previous-token check runs only for this marker, not for every authored statement.
        if current_tag == TokenTag::MUTABLE
            && context.kind == ContextKind::Module
            && token_stream.peek_next_tag() == Some(TokenTag::TEMPLATE_HEAD)
            && token_stream.previous().is_none_or(|token| {
                matches!(token.tag(), TokenTag::MODULE_START | TokenTag::NEWLINE)
            })
        {
            token_stream.advance();
            let receiving = check_entry_bracket(
                token_stream,
                context,
                type_interner,
                expression_builder,
                const_values,
                string_table,
                path_fork,
            )?;
            let fragment_span = Some(token_stream.current_span());
            let template = parse_statement_template(
                token_stream,
                context,
                StatementTemplateResources {
                    type_interner,
                    expression_builder,
                    const_values,
                    string_table,
                    path_fork,
                },
                TemplatePosition::EntryFragment,
                receiving,
            )?;
            let expression = expression_builder.template(template, ValueMode::MutableOwned)?;

            draft.push_node(AstNode {
                kind: NodeKind::PushStartRuntimeFragment(expression.id()),
                span: fragment_span,
                scope: context.scope,
            });
            continue;
        }

        if let Some(operator) = super::channels::send_operator(token_stream)? {
            token_stream.set_position(operator)?;
            return Err(super::channels::channel_operation(token_stream, false));
        }

        // Arm owners consume their own markers and diagnose misplaced siblings.
        if matches!(
            context.kind,
            ContextKind::MatchArm | ContextKind::Branch | ContextKind::CatchHandler
        ) && matches!(
            current_tag,
            TokenTag::CASE | TokenTag::WHEN | TokenTag::ELSE
        ) {
            break;
        }

        if let Some(diagnostic) = classify_deferred_declared_region_header(token_stream) {
            return Err(statement_dispatch_error(diagnostic));
        }

        // Give the single target-list parser the original marker before ordinary write dispatch.
        if current_tag == TokenTag::MUTABLE
            && token_stream.peek_next_tag() == Some(TokenTag::SYMBOL)
            && let Some(multi_bind) = parse_multi_bind_statement(
                token_stream,
                context,
                type_interner,
                expression_builder,
                const_values,
                string_table,
                path_fork,
            )
            .map_err(reject_numeric_dependency_in_multi_bind)?
        {
            match multi_bind {
                MultiBindStatement::Completed(node) => draft.push_node(node),
                MultiBindStatement::Retained(continuation) => draft.push_pending(continuation),
            }
            continue;
        }

        match current_tag {
            TokenTag::MODULE_START => {
                token_stream.advance();
            }

            // Symbol statements (declarations, assignments, calls)
            TokenTag::SYMBOL => parse_symbol_statement(
                token_stream,
                draft,
                context,
                type_interner,
                expression_builder,
                const_values,
                string_table,
                path_fork,
            )?,

            TokenTag::THIS => parse_this_statement(
                token_stream,
                draft,
                context,
                type_interner,
                expression_builder,
                const_values,
                string_table,
                path_fork,
            )?,

            TokenTag::MUTABLE if starts_prefixed_write(token_stream) => {
                token_stream.advance();
                if token_stream.current_tag() == TokenTag::THIS {
                    parse_this_statement(
                        token_stream,
                        draft,
                        context,
                        type_interner,
                        expression_builder,
                        const_values,
                        string_table,
                        path_fork,
                    )?;
                } else {
                    parse_symbol_statement(
                        token_stream,
                        draft,
                        context,
                        type_interner,
                        expression_builder,
                        const_values,
                        string_table,
                        path_fork,
                    )?;
                }
            }
            TokenTag::MUTABLE if prefixed_nonplace_write(token_stream) => {
                return Err(names_declarations::invalid_assignment_target(
                    InvalidAssignmentTargetReason::MutableMarkerRequiresExistingPlace,
                    None,
                    None,
                    None,
                    Some(token_stream.current_span()),
                )
                .into());
            }

            TokenTag::OPEN_CURLY => {
                let opening = scope_opening_at(
                    token_stream,
                    token_stream.position(),
                    SourceScopeConstruct::PlainScope,
                )?;
                token_stream.advance();
                let child = match context.suspended_statement_scope() {
                    Some(saved) => saved,
                    None => context.new_child_control_flow(
                        ContextKind::PlainScope,
                        string_table,
                        path_fork,
                    )?,
                };
                let scope = child.scope;
                let parsed = parse_function_body_statements(
                    token_stream,
                    child,
                    Some(opening),
                    type_interner,
                    expression_builder,
                    const_values,
                    warnings,
                    string_table,
                    path_fork,
                )?;
                token_stream.advance();
                let span = opening.label_span;
                let body = match parsed {
                    ParsedBody::Draft(inner) if inner.has_pending() => {
                        let pending = context.register_numeric_continuation(
                            NumericContinuation::Construct(Box::new(DeferredConstruct::Scope {
                                body: DeferredBody {
                                    draft: inner,
                                    scope,
                                },
                                span,
                            })),
                        )?;
                        draft.push_pending(pending);
                        continue;
                    }
                    ParsedBody::Draft(inner) => inner.into_nodes_for_host("a plain scope")?,
                    ParsedBody::Complete(nodes) => nodes,
                };
                draft.push_node(AstNode {
                    kind: NodeKind::LexicalScope { body },
                    span: Some(span),
                    scope,
                });
            }

            TokenTag::CHANNEL_SEND | TokenTag::CHANNEL_RECEIVE => {
                return Err(super::channels::channel_operation(token_stream, true));
            }
            // Control flow
            TokenTag::LOOP => {
                token_stream.advance();

                create_loop(
                    token_stream,
                    context.new_child_control_flow(ContextKind::Loop, string_table, path_fork)?,
                    type_interner,
                    expression_builder,
                    const_values,
                    warnings,
                    string_table,
                    path_fork,
                    draft,
                )?;
            }

            TokenTag::IF => {
                token_stream.advance();

                create_branch(
                    token_stream,
                    context.new_child_control_flow(ContextKind::Branch, string_table, path_fork)?,
                    type_interner,
                    expression_builder,
                    const_values,
                    warnings,
                    string_table,
                    path_fork,
                    draft,
                )?;
            }

            TokenTag::ELSE => {
                return Err(statement_dispatch_error(
                    choices_control_flow::invalid_control_flow_statement(
                        InvalidControlFlowStatementReason::ElseOutsideIfOrMatch,
                        Some(token_stream.current_span()),
                    ),
                ));
            }

            // Whitespace
            TokenTag::NEWLINE => {
                token_stream.advance();
            }

            // Return, loop control, and result handling
            TokenTag::ASSERT => {
                parse_assert_statement(
                    token_stream,
                    draft,
                    context,
                    type_interner,
                    expression_builder,
                    const_values,
                    string_table,
                    path_fork,
                )?;
            }

            TokenTag::RETURN | TokenTag::RETURN_BANG => {
                parse_return_statement(
                    token_stream,
                    draft,
                    context,
                    type_interner,
                    expression_builder,
                    const_values,
                    string_table,
                    path_fork,
                )?;
            }

            TokenTag::BREAK => {
                if !context.is_inside_loop() {
                    return Err(statement_dispatch_error(
                        choices_control_flow::invalid_control_flow_statement(
                            InvalidControlFlowStatementReason::BreakOutsideLoop,
                            Some(token_stream.current_span()),
                        ),
                    ));
                }

                draft.push_node(AstNode {
                    kind: NodeKind::Break,
                    span: Some(token_stream.current_span()),
                    scope: context.scope,
                });
                token_stream.advance();
            }

            TokenTag::CONTINUE => {
                if !context.is_inside_loop() {
                    return Err(statement_dispatch_error(
                        choices_control_flow::invalid_control_flow_statement(
                            InvalidControlFlowStatementReason::ContinueOutsideLoop,
                            Some(token_stream.current_span()),
                        ),
                    ));
                }

                draft.push_node(AstNode {
                    kind: NodeKind::Continue,
                    span: Some(token_stream.current_span()),
                    scope: context.scope,
                });
                token_stream.advance();
            }

            TokenTag::THEN => {
                let then_span = Some(token_stream.current_span());
                token_stream.advance();

                let Some(active_target) = &context.active_value_target else {
                    let reason = match context.kind {
                        ContextKind::Loop if context.loop_blocks_value_target => {
                            InvalidFallibleHandlingReason::ThenCrossesBlockedConstruct
                        }
                        ContextKind::Loop => InvalidFallibleHandlingReason::ThenInsideLoopBody,
                        ContextKind::CatchHandler
                        | ContextKind::Template
                        | ContextKind::ConstTemplate => {
                            InvalidFallibleHandlingReason::ThenCrossesBlockedConstruct
                        }
                        _ => InvalidFallibleHandlingReason::ThenWithNoActiveValueTarget,
                    };

                    return Err(statement_dispatch_error(
                        choices_control_flow::invalid_fallible_handling(reason, then_span),
                    ));
                };

                if token_stream.current_tag() == TokenTag::NEWLINE
                    || is_missing_produced_value_boundary(token_stream.current_tag())
                {
                    return Err(statement_dispatch_error(
                        choices_control_flow::invalid_fallible_handling(
                            InvalidFallibleHandlingReason::ThenRequiresValues,
                            Some(token_stream.current_span()),
                        ),
                    ));
                }

                if active_target.result_type_ids.is_empty()
                    && active_target.receiver_kind != ValueReceiverKind::Declaration
                    && active_target.expected_arity.is_none()
                {
                    return Err(statement_dispatch_error(
                        choices_control_flow::invalid_fallible_handling(
                            InvalidFallibleHandlingReason::FallbackValuesForErrorOnlyResult,
                            then_span,
                        ),
                    ));
                }

                // Every `then` position owns its numeric deferral: a numeric-dependent fallback is
                // retained for the body root, while a fully built list keeps the ordinary eager
                // path with no continuation.
                let values = parse_retained_produced_values(ProducedValuesParseInput {
                    token_stream,
                    context,
                    type_interner,
                    expression_builder,
                    const_values,
                    target: active_target,
                    string_table,
                    path_fork,
                })?;

                if values
                    .iter()
                    .all(|value| matches!(value, StatementExpression::Built(_)))
                {
                    let mut expressions = Vec::with_capacity(values.len());
                    for value in values {
                        let StatementExpression::Built(expression) = value else {
                            return Err(InfrastructureFailure::internal(
                                CompilerStage::AstConstruction,
                                "a produced-value list reported ready while holding a retained \
                                 fallback",
                            )
                            .into());
                        };
                        expressions.push(expression);
                    }

                    draft.push_node(AstNode {
                        kind: NodeKind::ThenValue(ProducedValues {
                            expressions,
                            span: then_span,
                        }),
                        span: then_span,
                        scope: context.scope,
                    });
                } else {
                    // The receiving site may not be resolved yet, so the authored contract travels
                    // with the values and the body root completes them at their real slots.
                    let continuation = context.register_numeric_continuation(
                        NumericContinuation::ThenValue(ThenValueContinuation {
                            values: values.into_iter().map(ThenValueSlot::Pending).collect(),
                            slot_expected_types: active_target.slot_expected_types(),
                            receiver_kind: active_target.receiver_kind,
                            span: then_span,
                            scope: context.scope,
                        }),
                    )?;
                    draft.push_pending(continuation);
                }
            }

            // The caller owns the closer. A root callable is already bounded by its header.
            TokenTag::CLOSE_CURLY
                if body_opening.is_some() || context.kind == ContextKind::MatchArm =>
            {
                break;
            }
            TokenTag::END => {
                let position = match context.kind {
                    ContextKind::Expression => UnexpectedScopeCloseContext::Expression,
                    ContextKind::Template | ContextKind::ConstTemplate => {
                        UnexpectedScopeCloseContext::Template
                    }
                    _ => UnexpectedScopeCloseContext::TopLevel,
                };
                return Err(statement_dispatch_error(unexpected_scope_close(
                    position,
                    token_stream,
                )));
            }

            // Header parsing owns each line-start direct `[...]` fragment as page or builder-slot
            // metadata, and runtime fragments are marked with `~` and handled above. Any template
            // that still reaches statement dispatch is authored input in statement position, such
            // as a template inside a function body or an executable block. It is parsed first so
            // its own diagnostic wins, as for an operand after a value template.
            TokenTag::TEMPLATE_HEAD => {
                let template_span = Some(token_stream.current_span());
                parse_statement_template(
                    token_stream,
                    context,
                    StatementTemplateResources {
                        type_interner,
                        expression_builder,
                        const_values,
                        string_table,
                        path_fork,
                    },
                    TemplatePosition::Value,
                    TemplateReceivingEvidence::infer(),
                )?;
                return Err(statement_dispatch_error(
                    choices_control_flow::invalid_standalone_statement(
                        InvalidStandaloneStatementReason::StandaloneTemplate,
                        template_span,
                    ),
                ));
            }

            // End of file
            TokenTag::EOF => {
                if let Some(opening) = body_opening {
                    let inner_closer = last_child_closer_span(token_stream, opening.opener);
                    return Err(statement_dispatch_error(
                        token_lexical::unclosed_source_scope(
                            opening.construct,
                            Some(token_stream.current_span()),
                            opening.label_span,
                            inner_closer,
                        ),
                    ));
                }
                break;
            }

            // Expression statements
            TokenTag::OPEN_PARENTHESIS
            | TokenTag::NUMERIC_LITERAL
            | TokenTag::STRING_SLICE_LITERAL
            | TokenTag::BOOL_LITERAL
            | TokenTag::CHAR_LITERAL
            | TokenTag::COPY
            | TokenTag::MUTABLE => {
                // One statement-expression owner: a produced value takes the authored position,
                // and a numeric-dependent statement records its retained continuation there.
                push_statement_expression(
                    token_stream,
                    draft,
                    context,
                    type_interner,
                    expression_builder,
                    const_values,
                    string_table,
                    path_fork,
                )?;
            }

            // A directive is never a statement. Known source modifiers and template directives
            // both reach this arm, so the diagnostic names the authored directive instead of
            // collapsing into the generic unexpected-token path.
            TokenTag::STYLE_DIRECTIVE => {
                return Err(source_directive_wrong_target_error(
                    token_stream,
                    string_table,
                )?);
            }

            // Unrecognized tokens
            _ => {
                if let Some(diagnostic) = keyword_binding_name_error(token_stream, string_table) {
                    return Err(statement_dispatch_error(diagnostic));
                }

                if let Some(diagnostic) =
                    check_statement_common_mistake(token_stream.current_tag(), token_stream)
                {
                    return Err(statement_dispatch_error(diagnostic));
                }

                return Err(statement_dispatch_error(unexpected_statement_token(
                    token_stream,
                    string_table,
                )?));
            }
        }
    }

    Ok(())
}
