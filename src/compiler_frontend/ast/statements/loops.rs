//! Statement loop construction and normalization.
//!
//! This owner binds the external header and braced body. Ordinary headers share
//! their parsing with templates; repeated pattern predicates use ordinary match
//! lowering inside an unconditional loop.

use std::rc::Rc;

use crate::ast_log;
use crate::compiler_frontend::ast::ast_nodes::{AstNode, NodeKind};
use crate::compiler_frontend::ast::const_values::ConstValueStore;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::directive_wait::DirectiveFrame;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::generic_functions::GenericRequestBody;
use crate::compiler_frontend::ast::numeric_construction::{
    BodyDraft, DeferredArmPattern, DeferredBody, DeferredConstruct, DeferredLoop,
    DeferredLoopHeader, DeferredRangeHeader, NumericContinuation, StatementExpression,
};
use crate::compiler_frontend::ast::statements::body_dispatch::{
    ParsedBody, parse_function_body_statements,
};
use crate::compiler_frontend::ast::statements::branching::{
    ParsedMatchBlock, build_predicate_match,
};
use crate::compiler_frontend::ast::statements::diagnostics::{
    scope_opening_at, unexpected_statement_token,
};
use crate::compiler_frontend::ast::statements::if_headers::{
    ParsedPatternPredicate, ParsedPredicateHeader, PredicateReceiver, parse_predicate,
};
use crate::compiler_frontend::ast::statements::loop_headers::{
    ParsedLoopHeader, ParsedRangeHeader, parse_loop_header_cursor,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::{ContextKind, ScopeContext};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, token_lexical,
};
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, InvalidLoopHeaderReason, SourceScopeConstruct,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::utilities::token_scan::scan_control_header_boundary;
use crate::compiler_frontend::value_mode::ValueMode;

/// Stage-local result for loop statement AST construction.
///
/// WHY: loop-header parsing can detect an invalid frozen token-table lifecycle. That is an
/// internal compiler error, while ordinary loop syntax remains a typed source diagnostic.
type LoopResult<T> = Result<T, ExpressionParseError>;

/// The test at the start of each attempted iteration, with bindings already
/// visible in the parsed success body. A failed test has only the loop exit.
struct LoopPredicate {
    scrutinee: StatementExpression,
    pattern: DeferredArmPattern,
    guard: Option<StatementExpression>,
}

/// Parse a complete `loop` statement after the `loop` keyword has been consumed.
///
/// WHAT: pushes the finished loop node, or records one retained construct when the header
///       condition, the header operands or the body still hold numeric-dependent positions. A
///       loop whose header needs completion is retained even when its body parsed every statement
///       in place, and the body then reaches the body root as an authored draft.
/// WHY: a nested body's pending positions resolve at the body root, so the loop must keep its
///      authored header, body draft and request boundaries until then.
#[allow(
    clippy::too_many_arguments,
    reason = "loop construction keeps the token stream, scope, the shared type, expression and constant stores, warnings, string and path services, and the body draft as separate borrows"
)]
pub fn create_loop(
    token_stream: &mut AstCursor,
    context: ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    warnings: &mut DiagnosticBag,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    draft: &mut BodyDraft,
) -> LoopResult<()> {
    ast_log!("Creating a Loop");

    let span = token_stream.previous_span();
    let context =
        match context.directive_frame_if(|frame| matches!(frame, DirectiveFrame::LoopScope(_))) {
            Some(DirectiveFrame::LoopScope(saved)) => saved.resume(&context),
            _ => context,
        };
    // The loop's retained construct registers in the enclosing body's construction domain, while
    // the header and body parses consume this context; keeping the shared handle registers the
    // continuation without cloning the scope payload or re-deriving the domain.
    let numeric_construction = context.numeric_construction_handle();
    let (scope, parsed, request_start) = if let Some(DirectiveFrame::StatementLoop(saved)) =
        context.directive_frame_if(|frame| matches!(frame, DirectiveFrame::StatementLoop(_)))
    {
        let StatementLoopFrame {
            scope,
            header,
            predicate,
            body_open,
            request_start,
        } = *saved;
        (
            scope,
            StatementLoop {
                header,
                predicate,
                body_context: context
                    .suspended_statement_scope()
                    .ok_or_else(DirectiveFrame::wrong_owner)?,
                body_open,
            },
            request_start,
        )
    } else {
        let scope = context.scope;
        let parsed = parse_statement_loop_header(
            token_stream,
            context,
            span,
            type_interner,
            expression_builder,
            const_values,
            string_table,
            path_fork,
        )?;
        let request_start = parsed.body_context.generic_request_checkpoint();
        (scope, parsed, request_start)
    };
    let StatementLoop {
        header,
        predicate,
        body_context,
        body_open,
    } = parsed;

    let opening = scope_opening_at(token_stream, body_open, SourceScopeConstruct::LoopBlock)?;
    token_stream.set_position(body_open + 1)?;

    let body_scope = body_context.scope;
    let body_policy = body_context.numeric_policy.get();
    let request_ledger = Rc::clone(&body_context.shared.generic_function_instantiation_requests);
    let parsed_body = match parse_function_body_statements(
        token_stream,
        body_context,
        Some(opening),
        type_interner,
        expression_builder,
        const_values,
        warnings,
        string_table,
        path_fork,
    ) {
        Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
            wait.frames.push(DirectiveFrame::StatementLoop(Box::new(
                StatementLoopFrame {
                    scope,
                    header,
                    predicate,
                    body_open,
                    request_start,
                },
            )));
            return Err(ExpressionParseError::DirectiveOperand(wait));
        }
        result => result?,
    };
    match token_stream.current_tag() {
        TokenTag::CLOSE_CURLY => token_stream.advance(),
        TokenTag::EOF => {
            return Err(token_lexical::unclosed_source_scope(
                opening.construct,
                Some(token_stream.current_span()),
                opening.label_span,
                None,
            )
            .into());
        }
        _ => return Err(unexpected_statement_token(token_stream, string_table)?.into()),
    }

    let conditional_body = if let Some(predicate) = &predicate {
        predicate.guard.is_some().then_some(body_scope)
    } else {
        matches!(header, ParsedLoopHeader::Conditional { .. }).then_some(scope)
    };
    if let Some(body) = conditional_body {
        GenericRequestBody::Conditional(body)
            .record(&mut request_ledger.borrow_mut(), request_start);
    }

    let mut body = match parsed_body {
        ParsedBody::Draft(draft) => DeferredBody {
            draft,
            scope: body_scope,
        },
        ParsedBody::Complete(nodes) => {
            let mut draft = BodyDraft::new();
            draft.extend_nodes(nodes);
            DeferredBody {
                draft,
                scope: body_scope,
            }
        }
    };

    let register = |draft: &mut BodyDraft, construct| -> LoopResult<()> {
        let continuation = NumericContinuation::Construct(Box::new(construct));
        let continuation = numeric_construction
            .borrow_mut()
            .register_continuation(continuation, body_policy)?;
        draft.push_pending(continuation);
        Ok(())
    };

    if let Some(predicate) = predicate {
        // The match lives inside the loop, so its subject and guard run once
        // on each attempt. The mismatch break and every authored loop exit
        // are handled by the existing nearest-loop machinery.
        let irrefutable = predicate.guard.is_none() && predicate.pattern.is_irrefutable_common();
        let default = if irrefutable {
            None
        } else {
            let mut fallback = BodyDraft::new();
            fallback.push_node(AstNode {
                kind: NodeKind::Break,
                span,
                scope,
            });
            Some(DeferredBody {
                draft: fallback,
                scope,
            })
        };
        let selection = build_predicate_match(
            predicate.scrutinee,
            predicate.pattern,
            predicate.guard,
            body,
            default,
            scope,
        )?;

        let mut iteration = BodyDraft::new();
        match selection {
            ParsedMatchBlock::Ready(ready) => iteration.push_node(AstNode {
                kind: NodeKind::Match {
                    scrutinee: ready.scrutinee,
                    arms: ready.arms,
                    default: ready.default,
                    exhaustiveness: ready.exhaustiveness,
                },
                span,
                scope,
            }),
            ParsedMatchBlock::Retained(mut deferred) => {
                deferred.span = span;
                register(&mut iteration, DeferredConstruct::Match(deferred))?;
            }
        }
        body = DeferredBody {
            draft: iteration,
            scope,
        };
    }

    if header_needs_completion(&header) || body.draft.has_pending() {
        let deferred = DeferredLoop {
            header: deferred_loop_header(header),
            body,
            span,
            scope,
        };
        return register(draft, DeferredConstruct::Loop(Box::new(deferred)));
    }

    let body = body.draft.into_nodes_for_host("a loop body")?;
    let kind = match header {
        ParsedLoopHeader::Conditional { condition } => {
            let StatementExpression::Built(condition) = condition else {
                return Err(InfrastructureFailure::internal(CompilerStage::AstConstruction,
                    "a loop condition was retained after the loop decided it needs no numeric completion",
                )
                .into());
            };
            NodeKind::WhileLoop(condition, body)
        }
        ParsedLoopHeader::Range(header) => {
            let ParsedRangeHeader::Concrete { bindings, range } = header else {
                return Err(InfrastructureFailure::internal(CompilerStage::AstConstruction,
                    "a range header was retained after the loop decided it needs no numeric completion",
                )
                .into());
            };
            NodeKind::RangeLoop {
                bindings,
                range,
                body,
            }
        }
        ParsedLoopHeader::Collection {
            bindings,
            iterable,
            step,
            step_marker_span: _,
            pending_item,
        } => {
            let (StatementExpression::Built(iterable), None) = (iterable, pending_item) else {
                return Err(InfrastructureFailure::internal(CompilerStage::AstConstruction,
                    "a collection loop source was retained after the loop decided it needs no numeric completion",
                )
                .into());
            };
            let step = match step {
                Some(StatementExpression::Built(step)) => Some(step),
                Some(StatementExpression::Retained(_)) => {
                    return Err(InfrastructureFailure::internal(CompilerStage::AstConstruction,
                        "a collection loop header held a retained step after the loop decided it needs no numeric completion",
                    )
                    .into());
                }
                None => None,
            };
            NodeKind::CollectionLoop {
                bindings,
                iterable,
                step,
                body,
            }
        }
    };

    draft.push_node(AstNode { kind, span, scope });
    Ok(())
}

/// True when one parsed loop header still holds a numeric-dependent position.
fn header_needs_completion(header: &ParsedLoopHeader) -> bool {
    match header {
        ParsedLoopHeader::Conditional { condition } => {
            matches!(condition, StatementExpression::Retained(_))
        }
        ParsedLoopHeader::Range(header) => matches!(header, ParsedRangeHeader::Deferred(_)),
        ParsedLoopHeader::Collection { iterable, step, .. } => {
            matches!(iterable, StatementExpression::Retained(_))
                || step
                    .as_ref()
                    .is_some_and(|step| matches!(step, StatementExpression::Retained(_)))
        }
    }
}

/// Move one parsed loop header into its retained representation.
fn deferred_loop_header(header: ParsedLoopHeader) -> DeferredLoopHeader {
    match header {
        ParsedLoopHeader::Conditional { condition } => {
            DeferredLoopHeader::Conditional { condition }
        }
        ParsedLoopHeader::Range(header) => match header {
            // A concrete header whose loop stayed retained because of its body: the spec and its
            // bindings are final, so the body root only assembles the node.
            ParsedRangeHeader::Concrete { bindings, range } => {
                DeferredLoopHeader::Range(Box::new(DeferredRangeHeader::Ready { bindings, range }))
            }
            ParsedRangeHeader::Deferred(header) => DeferredLoopHeader::Range(Box::new(header)),
        },
        ParsedLoopHeader::Collection {
            bindings,
            iterable,
            step,
            step_marker_span,
            pending_item,
        } => DeferredLoopHeader::Collection {
            bindings,
            iterable,
            step,
            step_marker_span,
            pending_item,
        },
    }
}

/// A typed loop header is not parsed again when a directive in the loop body waits.
pub(crate) struct StatementLoopFrame {
    scope: PathId,
    header: ParsedLoopHeader,
    predicate: Option<LoopPredicate>,
    body_open: usize,
    request_start: usize,
}

/// Statement-only header facts after bounds and capture placement are known.
struct StatementLoop {
    header: ParsedLoopHeader,
    predicate: Option<LoopPredicate>,
    body_context: ScopeContext,
    body_open: usize,
}

#[allow(
    clippy::too_many_arguments,
    reason = "statement header shares the ordinary loop and predicate parser services"
)]
fn parse_statement_loop_header(
    token_stream: &AstCursor<'_>,
    context: ScopeContext,
    span: Option<SourceSpan>,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> LoopResult<StatementLoop> {
    let boundary = scan_control_header_boundary(
        token_stream,
        &[TokenTag::OPEN_CURLY, TokenTag::NEWLINE, TokenTag::COLON],
    )?;
    let Some((body_open, TokenTag::OPEN_CURLY)) = boundary else {
        let authored_boundary = boundary
            .and_then(|(index, _)| token_stream.span_at(index))
            .unwrap_or_else(|| token_stream.current_span());
        return Err(choices_control_flow::invalid_loop_header(
            InvalidLoopHeaderReason::MissingOpeningBrace,
            Some(authored_boundary),
        )
        .into());
    };

    let start = token_stream.position();
    let true_header = |expression_builder: &mut AstExpressionBuilder,
                       const_values: &mut ConstValueStore|
     -> LoopResult<ParsedLoopHeader> {
        let condition = expression_builder
            .bool(const_values, true, span, ValueMode::ImmutableOwned)?
            .id();
        Ok(ParsedLoopHeader::Conditional {
            condition: StatementExpression::Built(condition),
        })
    };

    if start == body_open {
        return Ok(StatementLoop {
            header: true_header(expression_builder, const_values)?,
            predicate: None,
            body_context: context,
            body_open,
        });
    }

    let eof_span = token_stream
        .span_at(body_open)
        .unwrap_or_else(|| token_stream.current_span());
    let mut window = token_stream
        .subcursor_window(start, body_open)?
        .with_synthetic_eof_span(eof_span);

    // Commit to a predicate before its pipes can look like collection bindings.
    // A preceding range, step or binding pipe keeps the ordinary header grammar.
    let markers = [
        TokenTag::IS,
        TokenTag::TYPE_PARAMETER_BRACKET,
        TokenTag::EXCLUSIVE_RANGE,
        TokenTag::THROUGH,
        TokenTag::BY,
    ];
    if matches!(
        scan_control_header_boundary(&window, &markers)?,
        Some((_, TokenTag::IS))
    ) {
        // Predicate parsing stops at a real delimiter, including after a guard.
        // The ordinary loop header remains bounded before the opening brace.
        let mut window = token_stream
            .subcursor_window(start, body_open + 1)?
            .with_synthetic_eof_span(eof_span);
        let parsed = DirectiveFrame::retain(
            parse_predicate(
                &mut window,
                &context,
                type_interner,
                expression_builder,
                const_values,
                &[TokenTag::OPEN_CURLY, TokenTag::BY],
                PredicateReceiver::Ordinary,
                string_table,
                path_fork,
            ),
            || DirectiveFrame::LoopScope(Box::new(context.suspend())),
        )?;
        window.skip_newlines();
        if window.current_tag() == TokenTag::BY {
            return Err(choices_control_flow::invalid_loop_header(
                InvalidLoopHeaderReason::StepOnConditionalLoop,
                Some(window.current_span()),
            )
            .into());
        }
        if window.position() != body_open || window.current_tag() != TokenTag::OPEN_CURLY {
            return Err(unexpected_statement_token(&window, string_table)?.into());
        }
        return match parsed {
            ParsedPredicateHeader::Bool(condition) => Ok(StatementLoop {
                header: ParsedLoopHeader::Conditional { condition },
                predicate: None,
                body_context: context,
                body_open,
            }),
            ParsedPredicateHeader::Pattern(predicate) => {
                let ParsedPatternPredicate {
                    scrutinee,
                    pattern,
                    guard,
                    mut arm_scope,
                } = *predicate;
                // Captures add a child frame, but the authored body is still a loop.
                arm_scope.kind = ContextKind::Loop;
                Ok(StatementLoop {
                    header: true_header(expression_builder, const_values)?,
                    predicate: Some(LoopPredicate {
                        scrutinee,
                        pattern,
                        guard,
                    }),
                    body_context: arm_scope,
                    body_open,
                })
            }
        };
    }

    let (header, body_context) = parse_loop_header_cursor(
        &mut window,
        None,
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    )?;
    Ok(StatementLoop {
        header,
        predicate: None,
        body_context,
        body_open,
    })
}

#[cfg(test)]
#[path = "tests/loop_parsing_tests.rs"]
mod loop_parsing_tests;
