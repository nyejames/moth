//! Braced conditionals, subject matches and ordered predicate decisions.
//!
//! Bodies share their enclosing numeric domain. This owner publishes ordinary `If` and `Match`
//! nodes or retains the authored positions for completion. An ordered decision places each next
//! predicate on the preceding false edge, so existing guard and exit semantics apply unchanged.

use crate::compiler_frontend::ast::ast_nodes::{
    AstNode, IfBranchMetadata, MatchExhaustiveness, NodeKind,
};
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::directive_wait::DirectiveFrame;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, OwnedExpr,
};
use crate::compiler_frontend::ast::generic_functions::{
    GenericRequestBody, GenericRequestRange, IfGenericRequestRanges,
};
use crate::compiler_frontend::ast::numeric_construction::{
    BodyDraft, DeferredArmPattern, DeferredBody, DeferredConstruct, DeferredExpressionCompletion,
    DeferredIf, DeferredMatch, DeferredMatchArm, NumericContinuation, PendingOptionPattern,
    StatementExpression,
};
use crate::compiler_frontend::ast::statements::body_dispatch::{
    ParsedBody, parse_function_body_statements,
};
use crate::compiler_frontend::ast::statements::condition_validation::ensure_match_guard_condition;
use crate::compiler_frontend::ast::statements::diagnostics::scope_opening_at;
use crate::compiler_frontend::ast::statements::if_headers::{
    IfHeaderShape, ParsedPredicateHeader, PredicateReceiver, classify_braced_if,
    decision_header_boundary, expected_opening_brace, parse_match_subject, parse_predicate,
    predicate_subject,
};
use crate::compiler_frontend::ast::statements::match_arm_boundaries::{
    advance_to_arm_boundary, consume_arm_colon, missing_arm_colon, require_line_initial_arm,
};
use crate::compiler_frontend::ast::statements::match_exhaustiveness::{
    MatchArmCoverageTracker, MatchExhaustivenessCheck, MatchExhaustivenessSubject,
    enforce_match_exhaustiveness,
};
use crate::compiler_frontend::ast::statements::match_headers::{
    ParsedMatchArmHeader, parse_match_arm_header,
};
use crate::compiler_frontend::ast::statements::match_patterns::{
    MatchArm, MatchPattern, MatchSubject, RelationalPatternOp,
    ensure_pattern_compatible_with_subject, finish_pending_choice_pattern,
    finish_pending_option_pattern, finish_retained_pattern, wrap_option_present_value,
};
use crate::compiler_frontend::ast::statements::value_production::types::ActiveValueProductionTarget;
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::{ContextKind, ScopeContext};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, token_lexical,
};
use crate::compiler_frontend::compiler_messages::{
    AstCapacityResource, DiagnosticBag, InvalidControlFlowStatementReason, InvalidMatchArmReason,
    SourceScopeConstruct, ValueReceiverContext,
};
use crate::compiler_frontend::datatypes::ids::TypeId;
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::{AstCounter, add_ast_counter};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::style_directives::reject_prefixed_arm;
use crate::compiler_frontend::symbols::path_interner::PathId;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::type_coercion::parse_context::ExpectedType;

use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::line_scanning::ScopeOpening;
use crate::compiler_frontend::tokenizer::tokens::TokenTag;

/// Branches recursively parse function bodies, so retained-data failures travel to the module
/// emission boundary instead of being recast as authored control-flow diagnostics.
type BranchingResult<T> = Result<T, ExpressionParseError>;

fn branching_error(diagnostic: DiagnosticDraft) -> ExpressionParseError {
    diagnostic.into()
}

/// One parsed nested body kept in authored order until its construct publishes or retains it.
///
/// WHAT: the authored draft plus the scope the body was parsed under.
/// WHY: a nested body shares the enclosing function's construction domain, so its numeric-dependent
///      statements cannot complete here; keeping the draft (instead of early nodes) is what lets
///      `if`/`else` and match arms hand the exact authored order to body-root completion.
struct MatchBody {
    draft: BodyDraft,
    scope: PathId,
}

impl MatchBody {
    fn from_parsed(parsed: ParsedBody, scope: PathId) -> Self {
        match parsed {
            // A nested body never completes as an independent root; wrapping finished nodes keeps
            // the one representation even if a caller ever hands back a completed body.
            ParsedBody::Complete(nodes) => {
                let mut draft = BodyDraft::new();
                draft.extend_nodes(nodes);
                Self { draft, scope }
            }
            ParsedBody::Draft(draft) => Self { draft, scope },
        }
    }

    fn has_pending(&self) -> bool {
        self.draft.has_pending()
    }

    fn is_empty(&self) -> bool {
        self.draft.entries.is_empty()
    }

    fn into_deferred(self) -> DeferredBody {
        DeferredBody {
            draft: self.draft,
            scope: self.scope,
        }
    }

    fn into_nodes(self, position: &str) -> BranchingResult<Vec<AstNode>> {
        self.draft.into_nodes_for_host(position)
    }
}

/// Intermediate result of parsing a single match arm.
struct ParsedMatchArm {
    pattern: DeferredArmPattern,
    guard: Option<StatementExpression>,
    body: MatchBody,
    /// Tracks which choice variant this arm consumes so duplicates can be rejected early.
    matched_choice_variant: Option<StringId>,
    pattern_span: Option<SourceSpan>,
}

impl ParsedMatchArm {
    /// True when the pattern, guard and body all finished at the parse position.
    fn is_ready(&self) -> bool {
        matches!(self.pattern, DeferredArmPattern::Ready(_))
            && !matches!(self.guard, Some(StatementExpression::Retained(_)))
            && !self.body.has_pending()
    }

    /// Build the concrete arm of a fully materialised match.
    fn into_ready(self, position: &str) -> BranchingResult<MatchArm> {
        let DeferredArmPattern::Ready(pattern) = self.pattern else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "a retained match pattern reached the concrete arm construction",
            )
            .into());
        };
        let guard = match self.guard {
            None => None,
            Some(StatementExpression::Built(guard)) => Some(guard),
            Some(StatementExpression::Retained(_)) => {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "a retained match guard reached the concrete arm construction",
                )
                .into());
            }
        };
        Ok(MatchArm {
            pattern,
            guard,
            request_body_scope: guard.map(|_| self.body.scope),
            body: self.body.into_nodes(position)?,
        })
    }

    /// Move the arm into the retained match representation.
    fn into_deferred(self) -> DeferredMatchArm {
        DeferredMatchArm {
            pattern: self.pattern,
            guard: self.guard,
            body: self.body.into_deferred(),
        }
    }
}

/// Parsed match block payload shared by statement and value-producing matches.
///
/// WHAT: either the fully materialised match (subject expression, ready arms and bodies) or the
/// retained record that resumes at the body root.
/// WHY: value-producing matches must reuse statement match parsing rules without manufacturing a
/// temporary statement node, and a retained match must carry exactly the authored pieces the
/// construct lane completes.
#[allow(
    clippy::large_enum_variant,
    reason = "the ready payload is the authored match result; the retained variant is already boxed, and boxing the ready payload too would only add indirection to the common path"
)]
pub(crate) enum ParsedMatchBlock {
    /// The subject, every arm pattern, guard and body finished at the parse position.
    Ready(ReadyMatchBlock),
    /// At least one position is retained; the record resumes at the enclosing body root.
    Retained(Box<DeferredMatch>),
}

/// One fully materialised match block.
pub(crate) struct ReadyMatchBlock {
    pub scrutinee: ExprId,
    pub arms: Vec<MatchArm>,
    pub default: Option<Vec<AstNode>>,
    pub exhaustiveness: MatchExhaustiveness,
    pub scope: PathId,
}

/// One retained match resumed through the completion session.
///
/// WHAT: the resolved subject, arms, default and exhaustiveness contract a completion lane needs
/// after every authored position has materialised at the subject's selected type.
/// WHY: the statement drain and the value-producing match lane must not each re-derive pattern
/// materialisation, guard validation and body resolution.
pub(crate) struct ResumedMatchBlock {
    pub(crate) scrutinee: ExprId,
    pub(crate) arms: Vec<MatchArm>,
    pub(crate) default: Option<Vec<AstNode>>,
    pub(crate) exhaustiveness: MatchExhaustiveness,
    pub(crate) span: Option<SourceSpan>,
}
/// Which receiving contract applies to bodies of a retained match.
///
/// Statement matches inherit their enclosing handler, while a value-producing match resolves its
/// arms under the value block's own contract, including an explicit inferred-contract mask.
#[derive(Clone, Copy)]
pub(crate) enum DeferredMatchBodyReceiver<'a> {
    Inherit,
    Own(Option<&'a [crate::compiler_frontend::datatypes::ids::TypeId]>),
}

/// Dispatches a statement `if` once, before applying any Bool expectation.
#[allow(
    clippy::too_many_arguments,
    reason = "statement control flow shares the body parser's state and its authored draft"
)]
pub fn create_branch(
    token_stream: &mut AstCursor,
    context: ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    warnings: &mut DiagnosticBag,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    draft: &mut BodyDraft,
) -> BranchingResult<()> {
    let header_span = token_stream.previous_span();
    let boundary = decision_header_boundary(
        token_stream,
        &[
            TokenTag::OPEN_CURLY,
            TokenTag::CATCH,
            TokenTag::NEWLINE,
            TokenTag::COLON,
            TokenTag::EOF,
        ],
    )?;
    let Some((opening_index, TokenTag::OPEN_CURLY)) = boundary else {
        let span = boundary
            .and_then(|(index, _)| token_stream.span_at(index))
            .unwrap_or_else(|| token_stream.current_span());
        return Err(expected_opening_brace(span));
    };
    let shape = classify_braced_if(token_stream, opening_index)?;
    match shape {
        IfHeaderShape::Readiness => {
            let opening_span = token_stream.current_span();
            token_stream.advance();
            token_stream.skip_newlines();
            require_line_initial_arm(token_stream)?;
            return crate::compiler_frontend::ast::statements::channels::parse_readiness_selection(
                token_stream,
                &context,
                string_table,
                opening_span,
            );
        }
        IfHeaderShape::Ordered => {
            let ordered = parse_ordered_decision(
                token_stream,
                &context,
                type_interner,
                expression_builder,
                const_values,
                warnings,
                None,
                string_table,
                path_fork,
            )?;
            let branches = ordered.lower(&context, header_span)?;
            draft.entries.extend(branches.draft.entries);
            return Ok(());
        }
        IfHeaderShape::SubjectMatch => {
            let parsed = parse_match_block(
                token_stream,
                &context,
                type_interner,
                expression_builder,
                const_values,
                warnings,
                None,
                string_table,
                path_fork,
            )?;
            return publish_match(parsed, header_span, &context, draft);
        }
        IfHeaderShape::Binary => {}
    }

    let binary = parse_binary_decision(
        token_stream,
        &context,
        type_interner,
        expression_builder,
        const_values,
        warnings,
        None,
        string_table,
        path_fork,
    )?;
    publish_binary_decision(binary, header_span, &context, context.scope, draft)
}

fn publish_binary_decision(
    binary: ParsedBinaryDecision,
    header_span: Option<SourceSpan>,
    context: &ScopeContext,
    match_scope: PathId,
    draft: &mut BodyDraft,
) -> BranchingResult<()> {
    let ParsedBinaryDecision {
        predicate,
        then_body,
        else_body,
        requests,
    } = binary;
    let condition = match predicate {
        ParsedPredicateHeader::Bool(condition) => condition,
        ParsedPredicateHeader::Pattern(predicate) => {
            let irrefutable =
                predicate.guard.is_none() && predicate.pattern.is_irrefutable_common();
            let default = match else_body {
                Some(else_body) => Some(else_body),
                None if irrefutable => None,
                None => Some(DeferredBody {
                    draft: BodyDraft::new(),
                    scope: context.scope,
                }),
            };
            if predicate.guard.is_some() {
                let range = requests.ranges().then_branch;
                GenericRequestBody::Conditional(then_body.scope).record_range(
                    &mut context
                        .shared
                        .generic_function_instantiation_requests
                        .borrow_mut(),
                    range,
                );
            }
            let parsed = build_predicate_match(
                predicate.scrutinee,
                predicate.pattern,
                predicate.guard,
                then_body,
                default,
                match_scope,
            )?;
            return publish_match(parsed, header_span, context, draft);
        }
    };
    let then_scope = then_body.scope;
    let else_scope = else_body.as_ref().map(|body| body.scope);
    let request_ranges = requests.ranges();

    #[cfg(feature = "benchmark_counters")]
    add_ast_counter(
        AstCounter::BranchLocalGenericRequests,
        request_ranges.then_branch.len() + request_ranges.else_branch.len(),
    );

    if matches!(&condition, StatementExpression::Retained(_))
        || then_body.draft.has_pending()
        || else_body
            .as_ref()
            .is_some_and(|body| body.draft.has_pending())
    {
        let deferred = DeferredIf {
            condition,
            then_body,
            else_body,
            span: header_span,
            scope: then_scope,
            then_scope,
            else_scope,
            generic_request_start: requests.then_start,
            then_request_end: requests.then_end,
            else_request_end: requests.else_end,
        };
        let continuation = context.register_numeric_continuation(
            NumericContinuation::Construct(Box::new(DeferredConstruct::If(Box::new(deferred)))),
        )?;
        draft.push_pending(continuation);
        return Ok(());
    }

    let StatementExpression::Built(condition) = condition else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "an if condition was retained after the branch decided it needs no numeric completion",
        )
        .into());
    };
    let then_block = then_body.draft.into_nodes_for_host("an if then branch")?;
    let else_block = match else_body {
        Some(body) => Some(body.draft.into_nodes_for_host("an if else branch")?),
        None => None,
    };

    draft.push_node(AstNode {
        kind: NodeKind::If(
            condition,
            then_block,
            else_block,
            IfBranchMetadata::new(request_ranges, then_scope, else_scope),
        ),
        span: header_span,
        scope: then_scope,
    });
    Ok(())
}

pub(crate) struct ParsedBinaryDecision {
    pub(crate) predicate: ParsedPredicateHeader,
    pub(crate) then_body: DeferredBody,
    pub(crate) else_body: Option<DeferredBody>,
    pub(crate) requests: BranchRequests,
}

pub(crate) struct BranchRequests {
    then_start: usize,
    then_end: usize,
    else_end: usize,
}

impl BranchRequests {
    pub(crate) fn ranges(&self) -> IfGenericRequestRanges {
        IfGenericRequestRanges {
            then_branch: GenericRequestRange::new(self.then_start, self.then_end),
            else_branch: GenericRequestRange::new(self.then_end, self.else_end),
        }
    }
}

pub(crate) enum DecisionWait {
    Binary(BinaryWait),
    Match(MatchWait),
    MatchBody(MatchArmBodyWait),
    Ordered(OrderedWait),
    OrderedBody(OrderedArmBodyWait),
}

pub(crate) struct MatchWait {
    scrutinee: StatementExpression,
    opening: ScopeOpening,
    scope: ScopeContext<()>,
    position: usize,
    arms: Vec<ParsedMatchArm>,
    else_block: Option<MatchBody>,
    coverage_tracker: MatchArmCoverageTracker,
    warnings: DiagnosticBag,
}

pub(crate) struct MatchArmBodyWait {
    pattern: DeferredArmPattern,
    guard: Option<StatementExpression>,
    scope: ScopeContext<()>,
    matched_choice_variant: Option<StringId>,
    pattern_span: Option<SourceSpan>,
    colon_span: SourceSpan,
    position: usize,
    request_start: usize,
}

pub(crate) struct OrderedWait {
    opening: ScopeOpening,
    scope: ScopeContext<()>,
    position: usize,
    arms: Vec<OrderedArm>,
    fallback: Option<DeferredBody>,
    warnings: DiagnosticBag,
}

pub(crate) struct OrderedArmBodyWait {
    predicate: ParsedPredicateHeader<ScopeContext<()>>,
    colon_span: SourceSpan,
    then_request_start: usize,
    position: usize,
}

pub(crate) struct BinaryWait {
    predicate: ParsedPredicateHeader<ScopeContext<()>>,
    opening: ScopeOpening,
    position: usize,
    then_start: usize,
    phase: BinaryPhase,
    warnings: DiagnosticBag,
}

enum BinaryPhase {
    Then,
    Else {
        then_body: DeferredBody,
        then_end: usize,
    },
}

/// A binary decision uses one brace pair, with sibling lexical scopes. Its parsed predicate and
/// completed sibling survive mandatory declaration waits in either body.
#[allow(
    clippy::too_many_arguments,
    reason = "binary control flow shares body parser state and the receiver's result target"
)]
pub(crate) fn parse_binary_decision(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    warnings: &mut DiagnosticBag,
    active_value_target: Option<ActiveValueProductionTarget>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> BranchingResult<ParsedBinaryDecision> {
    let if_span = token_stream.previous_span();
    let saved = context.directive_frame_if(|frame| {
        matches!(frame, DirectiveFrame::Decision(saved) if matches!(**saved, DecisionWait::Binary(_)))
    });
    let (predicate, opening, then_start, phase) =
        if let Some(DirectiveFrame::Decision(saved)) = saved {
            let DecisionWait::Binary(saved) = *saved else {
                return Err(DirectiveFrame::wrong_owner().into());
            };
            token_stream.set_position(saved.position)?;
            warnings.append(saved.warnings);
            (
                saved.predicate.map_scope(|scope| scope.resume(context)),
                saved.opening,
                saved.then_start,
                saved.phase,
            )
        } else {
            let receiver = if active_value_target.is_some() {
                PredicateReceiver::Value
            } else {
                PredicateReceiver::Ordinary
            };
            let predicate = parse_predicate(
                token_stream,
                context,
                type_interner,
                expression_builder,
                const_values,
                &[TokenTag::OPEN_CURLY],
                receiver,
                string_table,
                path_fork,
            )?;
            let opening = consume_decision_open(token_stream, SourceScopeConstruct::IfBlock)?;
            (
                predicate,
                opening,
                context.generic_request_checkpoint(),
                BinaryPhase::Then,
            )
        };

    let (then_body, then_end) = match phase {
        BinaryPhase::Then => {
            let position = token_stream.position();
            let then_parent = match &predicate {
                ParsedPredicateHeader::Bool(_) => context,
                ParsedPredicateHeader::Pattern(pattern) => &pattern.arm_scope,
            };
            let then_context = new_binary_body_context(
                then_parent,
                active_value_target.as_ref(),
                string_table,
                path_fork,
            )?;
            let parsed = parse_scoped_body(
                token_stream,
                then_context,
                opening,
                type_interner,
                expression_builder,
                const_values,
                warnings,
                string_table,
                path_fork,
            );
            let body = match parsed {
                Ok(body) => body,
                Err(error) => {
                    return DirectiveFrame::retain(Err(error), || {
                        DirectiveFrame::Decision(Box::new(DecisionWait::Binary(BinaryWait {
                            predicate: predicate.map_scope(|scope| scope.suspend()),
                            opening,
                            position,
                            then_start,
                            phase: BinaryPhase::Then,
                            warnings: std::mem::take(warnings),
                        })))
                    });
                }
            };
            let then_end = context.generic_request_checkpoint();
            if token_stream.current_tag() == TokenTag::CLOSE_CURLY && active_value_target.is_some()
            {
                return Err(choices_control_flow::invalid_control_flow_statement(
                    InvalidControlFlowStatementReason::ValueIfMissingElse,
                    if_span,
                )
                .into());
            }
            if token_stream.current_tag() != TokenTag::ELSE {
                consume_binary_decision_close(token_stream, opening)?;
                return Ok(ParsedBinaryDecision {
                    predicate,
                    then_body: body.into_deferred(),
                    else_body: None,
                    requests: BranchRequests {
                        then_start,
                        then_end,
                        else_end: then_end,
                    },
                });
            }
            consume_else(token_stream)?;
            (body.into_deferred(), then_end)
        }
        BinaryPhase::Else {
            then_body,
            then_end,
        } => (then_body, then_end),
    };

    let position = token_stream.position();
    let else_context = new_binary_body_context(
        context,
        active_value_target.as_ref(),
        string_table,
        path_fork,
    )?;
    let parsed = parse_scoped_body(
        token_stream,
        else_context,
        opening,
        type_interner,
        expression_builder,
        const_values,
        warnings,
        string_table,
        path_fork,
    );
    let else_body = match parsed {
        Ok(body) => body.into_deferred(),
        Err(error) => {
            return DirectiveFrame::retain(Err(error), || {
                DirectiveFrame::Decision(Box::new(DecisionWait::Binary(BinaryWait {
                    predicate: predicate.map_scope(|scope| scope.suspend()),
                    opening,
                    position,
                    then_start,
                    phase: BinaryPhase::Else {
                        then_body,
                        then_end,
                    },
                    warnings: std::mem::take(warnings),
                })))
            });
        }
    };
    let else_end = context.generic_request_checkpoint();
    consume_binary_decision_close(token_stream, opening)?;
    Ok(ParsedBinaryDecision {
        predicate,
        then_body,
        else_body: Some(else_body),
        requests: BranchRequests {
            then_start,
            then_end,
            else_end,
        },
    })
}

fn new_binary_body_context(
    parent: &ScopeContext,
    target: Option<&ActiveValueProductionTarget>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> BranchingResult<ScopeContext> {
    if let Some(scope) = parent.suspended_statement_scope() {
        return Ok(scope);
    }
    let mut child = parent.new_child_control_flow(ContextKind::Branch, string_table, path_fork)?;
    if let Some(target) = target {
        child.active_value_target = Some(target.clone());
    }
    Ok(child)
}

pub(crate) fn build_predicate_match(
    scrutinee: StatementExpression,
    pattern: DeferredArmPattern,
    guard: Option<StatementExpression>,
    body: DeferredBody,
    default: Option<DeferredBody>,
    scope: PathId,
) -> BranchingResult<ParsedMatchBlock> {
    let exhaustiveness = if default.is_some() {
        MatchExhaustiveness::HasDefault
    } else {
        MatchExhaustiveness::ExhaustiveChoice
    };
    build_parsed_match_block(
        scrutinee,
        vec![ParsedMatchArm {
            pattern,
            guard,
            body: MatchBody {
                draft: body.draft,
                scope: body.scope,
            },
            matched_choice_variant: None,
            pattern_span: None,
        }],
        default.map(|default| MatchBody {
            draft: default.draft,
            scope: default.scope,
        }),
        exhaustiveness,
        scope,
    )
}

fn publish_match(
    parsed_match: ParsedMatchBlock,
    header_span: Option<SourceSpan>,
    context: &ScopeContext,
    draft: &mut BodyDraft,
) -> BranchingResult<()> {
    match parsed_match {
        ParsedMatchBlock::Ready(ready) => {
            draft.push_node(AstNode {
                kind: NodeKind::Match {
                    scrutinee: ready.scrutinee,
                    arms: ready.arms,
                    default: ready.default,
                    exhaustiveness: ready.exhaustiveness,
                },
                span: header_span,
                scope: ready.scope,
            });
        }
        ParsedMatchBlock::Retained(mut deferred) => {
            deferred.span = header_span;
            let continuation = context.register_numeric_continuation(
                NumericContinuation::Construct(Box::new(DeferredConstruct::Match(deferred))),
            )?;
            draft.push_pending(continuation);
        }
    }

    Ok(())
}

/// Parse the shared contents of a full `if subject { case ... }` match block.
///
/// WHAT: validates arm syntax, captures, guards, duplicate/unreachable arms, and exhaustiveness,
/// then returns either the fully materialised payload or the retained record.
/// WHY: statement matches and value-producing matches have identical pattern
/// semantics; the value form only changes the active value target while parsing
/// arm bodies.
#[allow(
    clippy::too_many_arguments,
    reason = "match block parsing keeps the subject, token stream, scope, mutable interner/builder/constant/warning/string/path state, and optional value target as separate borrows"
)]
pub(crate) fn parse_match_block(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    warnings: &mut DiagnosticBag,
    active_value_target: Option<ActiveValueProductionTarget>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> BranchingResult<ParsedMatchBlock> {
    // The receiver, not an inherited target, determines this construct's body contract.
    let is_statement_match = active_value_target.is_none();
    let saved = context.directive_frame_if(|frame| {
        matches!(frame, DirectiveFrame::Decision(saved) if matches!(**saved, DecisionWait::Match(_)))
    });
    let (scrutinee, opening, match_context, mut arms, mut else_block, mut coverage_tracker) =
        if let Some(DirectiveFrame::Decision(saved)) = saved {
            let DecisionWait::Match(saved) = *saved else {
                return Err(DirectiveFrame::wrong_owner().into());
            };
            token_stream.set_position(saved.position)?;
            warnings.append(saved.warnings);
            (
                saved.scrutinee,
                saved.opening,
                saved.scope.resume(context),
                saved.arms,
                saved.else_block,
                saved.coverage_tracker,
            )
        } else {
            let scrutinee = parse_match_subject(
                token_stream,
                context,
                type_interner,
                expression_builder,
                const_values,
                string_table,
                path_fork,
            )?;
            let opening = consume_decision_open(token_stream, SourceScopeConstruct::MatchBlock)?;
            let mut scope =
                context.new_child_control_flow(ContextKind::Branch, string_table, path_fork)?;
            if let Some(target) = active_value_target {
                scope.active_value_target = Some(target);
            }
            (
                scrutinee,
                opening,
                scope,
                Vec::new(),
                None,
                MatchArmCoverageTracker::default(),
            )
        };

    let subject = predicate_subject(
        &scrutinee,
        &match_context,
        type_interner,
        expression_builder,
    )?;
    let exhaustiveness_subject = match (&scrutinee, &subject) {
        (StatementExpression::Built(scrutinee), _) => {
            let scrutinee_view = expression_builder.view(*scrutinee)?;
            MatchExhaustivenessSubject::Known {
                type_id: scrutinee_view.value_type_id()?,
                span: scrutinee_view.span(),
            }
        }
        (StatementExpression::Retained(fragment), MatchSubject::Known(type_id)) => {
            MatchExhaustivenessSubject::Known {
                type_id: *type_id,
                span: fragment.span,
            }
        }
        (StatementExpression::Retained(fragment), MatchSubject::PendingChoice(declared)) => {
            MatchExhaustivenessSubject::PendingChoice {
                declared_type_id: declared.declared_type_id,
                span: fragment.span,
            }
        }
        (StatementExpression::Retained(fragment), MatchSubject::PendingOption { .. }) => {
            MatchExhaustivenessSubject::PendingOption {
                span: fragment.span,
            }
        }
        (StatementExpression::Retained(fragment), _) => {
            MatchExhaustivenessSubject::PendingNumeric {
                span: fragment.span,
            }
        }
    };
    loop {
        token_stream.skip_newlines();
        let position = token_stream.position();
        let arm = match token_stream.current_tag() {
            TokenTag::CLOSE_CURLY | TokenTag::EOF => {
                consume_decision_close(token_stream, opening)?;
                break;
            }
            TokenTag::CASE => {
                let arm_span = begin_case(token_stream, else_block.is_some())?;
                parse_match_arm(
                    &subject,
                    &scrutinee,
                    token_stream,
                    &match_context,
                    opening,
                    arm_span,
                    type_interner,
                    expression_builder,
                    const_values,
                    warnings,
                    is_statement_match,
                    string_table,
                    path_fork,
                )
                .map(MatchArmBody::Case)
            }
            TokenTag::ELSE => {
                let arm_span = token_stream.current_span();
                require_final_else(token_stream, arms.is_empty(), else_block.is_some())?;
                let arm_context = new_match_arm_body_context(
                    &match_context,
                    is_statement_match,
                    string_table,
                    path_fork,
                )?;
                parse_scoped_body(
                    token_stream,
                    arm_context,
                    opening,
                    type_interner,
                    expression_builder,
                    const_values,
                    warnings,
                    string_table,
                    path_fork,
                )
                .map(|body| MatchArmBody::Else(body, arm_span))
            }
            TokenTag::WHEN => return Err(mixed_arms(token_stream)),
            TokenTag::DOC_COMMENT | TokenTag::STYLE_DIRECTIVE | TokenTag::MUST => {
                return Err(reject_prefixed_arm(token_stream, context, string_table));
            }
            _ => return Err(expected_arm(token_stream)),
        };
        match arm {
            Ok(MatchArmBody::Case(parsed)) => {
                let coverage = coverage_tracker.record_deferred_arm(
                    &parsed.pattern,
                    parsed.guard.is_some(),
                    parsed.matched_choice_variant,
                    expression_builder,
                    const_values,
                );
                if coverage.unreachable
                    && let Some(warning) =
                        unreachable_match_arm_warning(&match_context, parsed.pattern_span)
                {
                    warnings.push(warning);
                }
                arms.push(parsed);
            }
            Ok(MatchArmBody::Else(body, span)) => {
                if !is_statement_match && body.is_empty() {
                    return Err(empty_value_fallback(span));
                }
                else_block = Some(body);
            }
            Err(error) => {
                return DirectiveFrame::retain(Err(error), || {
                    DirectiveFrame::Decision(Box::new(DecisionWait::Match(MatchWait {
                        scrutinee,
                        opening,
                        scope: match_context.suspend(),
                        position,
                        arms,
                        else_block,
                        coverage_tracker,
                        warnings: std::mem::take(warnings),
                    })))
                });
            }
        }
    }

    enforce_match_exhaustiveness(MatchExhaustivenessCheck {
        subject: exhaustiveness_subject,
        has_default: else_block.is_some(),
        facts: coverage_tracker.facts(),
        type_environment: type_interner.environment(),
    })?;

    let exhaustiveness = if else_block.is_some() {
        MatchExhaustiveness::HasDefault
    } else {
        MatchExhaustiveness::ExhaustiveChoice
    };

    build_parsed_match_block(
        scrutinee,
        arms,
        else_block,
        exhaustiveness,
        match_context.scope,
    )
}

fn unreachable_match_arm_warning(
    context: &ScopeContext,
    span: Option<SourceSpan>,
) -> Option<DiagnosticDraft> {
    if let Some(span) = span
        && let Some(facts) = &context.generic_construction
        && !facts.should_report_unreachable_match_arm(span)
    {
        return None;
    }
    Some(choices_control_flow::unreachable_match_arm(span))
}

enum MatchArmBody {
    Case(ParsedMatchArm),
    Else(MatchBody, SourceSpan),
}

/// Publish a parsed match block, or retain it while any authored position awaits completion.
///
/// WHAT: returns the concrete payload when the subject, every pattern, guard and body finished at
/// the parse position, and the retained record otherwise.
/// WHY: a retained subject, pattern, guard or body cannot produce a typed `MatchArm` yet, so the
/// whole authored match travels to the body root instead of publishing a partial node.
fn build_parsed_match_block(
    scrutinee: StatementExpression,
    arms: Vec<ParsedMatchArm>,
    else_block: Option<MatchBody>,
    exhaustiveness: MatchExhaustiveness,
    scope: PathId,
) -> BranchingResult<ParsedMatchBlock> {
    let ready = matches!(&scrutinee, StatementExpression::Built(_))
        && arms.iter().all(ParsedMatchArm::is_ready)
        && !else_block.as_ref().is_some_and(MatchBody::has_pending);

    if !ready {
        let arms = arms
            .into_iter()
            .map(ParsedMatchArm::into_deferred)
            .collect();
        let default = else_block.map(MatchBody::into_deferred);

        return Ok(ParsedMatchBlock::Retained(Box::new(DeferredMatch {
            scrutinee,
            arms,
            default,
            exhaustiveness,
            span: None,
            scope,
        })));
    }

    let StatementExpression::Built(scrutinee) = scrutinee else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "a retained match subject reached the concrete match construction",
        )
        .into());
    };
    let arms = arms
        .into_iter()
        .map(|arm| arm.into_ready("a match arm body"))
        .collect::<BranchingResult<Vec<MatchArm>>>()?;
    let default = match else_block {
        Some(body) => Some(body.into_nodes("a match default body")?),
        None => None,
    };

    Ok(ParsedMatchBlock::Ready(ReadyMatchBlock {
        scrutinee,
        arms,
        default,
        exhaustiveness,
        scope,
    }))
}

/// Resume one retained match through the body-root completion session.
///
/// WHAT: selects the subject's exact type, materialises every retained pattern at that type,
///       completes retained guards, resolves every retained arm and default body in authored
///       order, and emits the duplicate-arm warnings that only materialisation can decide.
/// WHY: statement matches (through the body-completion drain) and value matches (through their
///      value-block driver) must not each re-derive arm materialisation, so the match producer
///      owns the one resume for the record it created; parse-time coverage cannot compare a
///      retained numeric pattern's value before the subject type exists.
pub(crate) fn resume_deferred_match<'env>(
    deferred: DeferredMatch,
    body_receiver: DeferredMatchBodyReceiver<'_>,
    completion: &mut impl DeferredExpressionCompletion<'env>,
) -> Result<ResumedMatchBlock, ExpressionParseError> {
    let DeferredMatch {
        scrutinee,
        arms,
        default,
        exhaustiveness,
        span,
        scope: _,
    } = deferred;
    let frame = NumericMatchFrame {
        arms: arms.into_iter(),
        default,
        exhaustiveness,
        span,
        resolved_arms: Vec::new(),
        coverage: MatchArmCoverageTracker::default(),
        phase: NumericMatchPhase::Subject,
    };
    let result = completion.resolve_statement_expression(scrutinee);
    let progress = continue_match_result(frame, result, body_receiver, completion)?;
    drive_match(progress, body_receiver, completion)
}

/// Only the unfinished position and already completed authored arms survive a wait.
pub(crate) struct NumericMatchFrame {
    arms: std::vec::IntoIter<DeferredMatchArm>,
    default: Option<DeferredBody>,
    exhaustiveness: MatchExhaustiveness,
    span: Option<SourceSpan>,
    resolved_arms: Vec<MatchArm>,
    coverage: MatchArmCoverageTracker,
    phase: NumericMatchPhase,
}

struct PendingArm {
    scrutinee: OwnedExpr,
    subject_type: TypeId,
    pattern: MatchPattern,
    body: DeferredBody,
    retained: bool,
}

enum NumericMatchPhase {
    Subject,
    Pattern {
        scrutinee: OwnedExpr,
        subject_type: TypeId,
        relational: Option<RelationalPatternOp>,
        option_inner: Option<TypeId>,
        guard: Option<StatementExpression>,
        body: DeferredBody,
        retained: bool,
    },
    Guard(PendingArm),
    Body {
        scrutinee: OwnedExpr,
        subject_type: TypeId,
        pattern: MatchPattern,
        guard: Option<OwnedExpr>,
        body_scope: PathId,
    },
    Default {
        scrutinee: OwnedExpr,
    },
}

pub(crate) fn continue_deferred_match<'env>(
    frame: NumericMatchFrame,
    body_receiver: DeferredMatchBodyReceiver<'_>,
    completion: &mut impl DeferredExpressionCompletion<'env>,
) -> Result<ResumedMatchBlock, ExpressionParseError> {
    let progress = match &frame.phase {
        NumericMatchPhase::Subject | NumericMatchPhase::Guard(_) => {
            let result = completion.resume_template_operand();
            continue_match_result(frame, result, body_receiver, completion)
        }
        NumericMatchPhase::Pattern { .. } => {
            let result = completion.resume_fragment();
            continue_match_result(frame, result, body_receiver, completion)
        }
        NumericMatchPhase::Body { .. } | NumericMatchPhase::Default { .. } => {
            let result = match body_receiver {
                DeferredMatchBodyReceiver::Inherit => completion.resume_deferred_body(),
                DeferredMatchBodyReceiver::Own(expectations) => {
                    completion.resume_deferred_body_with_expectations(expectations)
                }
            };
            continue_match_body(frame, result)
        }
    }?;
    drive_match(progress, body_receiver, completion)
}

#[allow(
    clippy::large_enum_variant,
    reason = "move the in-flight match between arms without a heap allocation per arm"
)]
enum MatchProgress {
    Next(NumericMatchFrame, OwnedExpr, TypeId),
    Finished(ResumedMatchBlock),
}

fn drive_match<'env>(
    mut progress: MatchProgress,
    receiver: DeferredMatchBodyReceiver<'_>,
    completion: &mut impl DeferredExpressionCompletion<'env>,
) -> Result<ResumedMatchBlock, ExpressionParseError> {
    loop {
        match progress {
            MatchProgress::Next(frame, scrutinee, subject_type) => {
                progress = advance_match(frame, scrutinee, subject_type, receiver, completion)?;
            }
            MatchProgress::Finished(result) => return Ok(result),
        }
    }
}

fn retain_match<T>(
    result: Result<T, ExpressionParseError>,
    frame: NumericMatchFrame,
) -> Result<(T, NumericMatchFrame), ExpressionParseError> {
    match result {
        Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
            wait.frames
                .push(DirectiveFrame::NumericMatch(Box::new(frame)));
            Err(ExpressionParseError::DirectiveOperand(wait))
        }
        result => Ok((result?, frame)),
    }
}

fn continue_match_result<'env>(
    frame: NumericMatchFrame,
    result: Result<OwnedExpr, ExpressionParseError>,
    receiver: DeferredMatchBodyReceiver<'_>,
    completion: &mut impl DeferredExpressionCompletion<'env>,
) -> Result<MatchProgress, ExpressionParseError> {
    let (value, mut frame) = retain_match(result, frame)?;
    match std::mem::replace(&mut frame.phase, NumericMatchPhase::Subject) {
        NumericMatchPhase::Subject => {
            let subject_type = completion
                .session_services()
                .expression_builder
                .view_owned(value)?
                .require_single(ValueReceiverContext::MatchScrutinee)?;
            Ok(MatchProgress::Next(frame, value, subject_type))
        }
        NumericMatchPhase::Pattern {
            scrutinee,
            subject_type,
            relational,
            option_inner,
            guard,
            body,
            retained,
        } => {
            let services = completion.session_services();
            let pattern = finish_retained_pattern(
                relational,
                services.expression_builder.view_owned(value)?,
            )?;
            let pattern = if let Some(inner) = option_inner {
                wrap_option_present_value(pattern, inner, services.type_interner.environment())?
            } else {
                pattern
            };
            finish_match_pattern(
                frame,
                PendingArm {
                    scrutinee,
                    subject_type,
                    pattern,
                    body,
                    retained,
                },
                guard,
                receiver,
                completion,
            )
        }
        NumericMatchPhase::Guard(arm) => {
            let services = completion.session_services();
            ensure_match_guard_condition(
                services.expression_builder.view_owned(value)?,
                services.type_interner.environment(),
            )?;
            finish_match_guard(frame, arm, Some(value), receiver, completion)
        }
        _ => Err(DirectiveFrame::wrong_owner().into()),
    }
}

fn advance_match<'env>(
    mut frame: NumericMatchFrame,
    scrutinee: OwnedExpr,
    subject_type: TypeId,
    receiver: DeferredMatchBodyReceiver<'_>,
    completion: &mut impl DeferredExpressionCompletion<'env>,
) -> Result<MatchProgress, ExpressionParseError> {
    if let Some(DeferredMatchArm {
        pattern,
        guard,
        body,
    }) = frame.arms.next()
    {
        let retained = matches!(&pattern, DeferredArmPattern::Retained(_));
        let (draft, option_inner) = match pattern {
            DeferredArmPattern::Retained(draft) => (draft, None),
            DeferredArmPattern::PendingOption(PendingOptionPattern::RetainedValue(draft)) => {
                let inner = completion
                    .session_services()
                    .type_interner
                    .environment()
                    .option_inner_type(subject_type)
                    .ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "pending option arm finished against a non-option subject",
                        )
                    })?;
                (draft, Some(inner))
            }
            other => {
                let pattern = match other {
                    DeferredArmPattern::Ready(pattern) => pattern,
                    DeferredArmPattern::PendingChoice(pending) => finish_pending_choice_pattern(
                        pending,
                        subject_type,
                        completion.session_services().type_interner.environment(),
                    )?,
                    DeferredArmPattern::PendingOption(pending) => {
                        finish_pending_option_pattern(pending, subject_type, completion)?
                    }
                    DeferredArmPattern::Retained(_) => {
                        return Err(DirectiveFrame::wrong_owner().into());
                    }
                };
                return finish_match_pattern(
                    frame,
                    PendingArm {
                        scrutinee,
                        subject_type,
                        pattern,
                        body,
                        retained,
                    },
                    guard,
                    receiver,
                    completion,
                );
            }
        };
        let expected = ExpectedType::NumericLiteral(option_inner.unwrap_or(subject_type));
        let result =
            completion.resolve_fragment(draft.value.items, expected, &draft.value.value_mode);
        frame.phase = NumericMatchPhase::Pattern {
            scrutinee,
            subject_type,
            relational: draft.relational,
            option_inner,
            guard,
            body,
            retained,
        };
        continue_match_result(frame, result, receiver, completion)
    } else if let Some(body) = frame.default.take() {
        let result = match receiver {
            DeferredMatchBodyReceiver::Inherit => completion.resolve_deferred_body(body),
            DeferredMatchBodyReceiver::Own(expectations) => {
                completion.resolve_deferred_body_with_expectations(body, expectations)
            }
        };
        frame.phase = NumericMatchPhase::Default { scrutinee };
        continue_match_body(frame, result)
    } else {
        Ok(MatchProgress::Finished(ResumedMatchBlock {
            scrutinee: scrutinee.id(),
            arms: frame.resolved_arms,
            default: None,
            exhaustiveness: frame.exhaustiveness,
            span: frame.span,
        }))
    }
}

fn finish_match_pattern<'env>(
    mut frame: NumericMatchFrame,
    arm: PendingArm,
    guard: Option<StatementExpression>,
    receiver: DeferredMatchBodyReceiver<'_>,
    completion: &mut impl DeferredExpressionCompletion<'env>,
) -> Result<MatchProgress, ExpressionParseError> {
    let services = completion.session_services();
    ensure_pattern_compatible_with_subject(
        &arm.pattern,
        arm.subject_type,
        services.type_interner.environment(),
    )?;
    if let Some(guard) = guard {
        let result = completion.resolve_statement_expression(guard);
        frame.phase = NumericMatchPhase::Guard(arm);
        continue_match_result(frame, result, receiver, completion)
    } else {
        finish_match_guard(frame, arm, None, receiver, completion)
    }
}

fn finish_match_guard<'env>(
    mut frame: NumericMatchFrame,
    arm: PendingArm,
    guard: Option<OwnedExpr>,
    receiver: DeferredMatchBodyReceiver<'_>,
    completion: &mut impl DeferredExpressionCompletion<'env>,
) -> Result<MatchProgress, ExpressionParseError> {
    let PendingArm {
        scrutinee,
        subject_type,
        pattern,
        body,
        retained,
    } = arm;
    if retained {
        let services = completion.session_services();
        if frame
            .coverage
            .record_arm(
                &pattern,
                guard.is_some(),
                None,
                services.expression_builder,
                services.const_values,
            )
            .unreachable
            && let Some(warning) = unreachable_match_arm_warning(services.context, pattern.span())
        {
            services.context.emit_warning(warning);
        }
    }
    let body_scope = body.scope;
    let result = match receiver {
        DeferredMatchBodyReceiver::Inherit => completion.resolve_deferred_body(body),
        DeferredMatchBodyReceiver::Own(expectations) => {
            completion.resolve_deferred_body_with_expectations(body, expectations)
        }
    };
    frame.phase = NumericMatchPhase::Body {
        scrutinee,
        subject_type,
        pattern,
        guard,
        body_scope,
    };
    continue_match_body(frame, result)
}

fn continue_match_body(
    frame: NumericMatchFrame,
    result: Result<Vec<AstNode>, ExpressionParseError>,
) -> Result<MatchProgress, ExpressionParseError> {
    let (body, mut frame) = retain_match(result, frame)?;
    match std::mem::replace(&mut frame.phase, NumericMatchPhase::Subject) {
        NumericMatchPhase::Body {
            scrutinee,
            subject_type,
            pattern,
            guard,
            body_scope,
        } => {
            frame.resolved_arms.push(MatchArm {
                pattern,
                guard: guard.map(OwnedExpr::id),
                body,
                request_body_scope: guard.map(|_| body_scope),
            });
            Ok(MatchProgress::Next(frame, scrutinee, subject_type))
        }
        NumericMatchPhase::Default { scrutinee } => {
            Ok(MatchProgress::Finished(ResumedMatchBlock {
                scrutinee: scrutinee.id(),
                arms: frame.resolved_arms,
                default: Some(body),
                exhaustiveness: frame.exhaustiveness,
                span: frame.span,
            }))
        }
        _ => Err(DirectiveFrame::wrong_owner().into()),
    }
}

pub(crate) fn consume_decision_open(
    token_stream: &mut AstCursor,
    construct: SourceScopeConstruct,
) -> BranchingResult<ScopeOpening> {
    if token_stream.current_tag() != TokenTag::OPEN_CURLY {
        return Err(expected_opening_brace(token_stream.current_span()));
    }
    let opening = scope_opening_at(token_stream, token_stream.position(), construct)?;
    token_stream.advance();
    Ok(opening)
}

fn consume_binary_decision_close(
    token_stream: &mut AstCursor,
    opening: ScopeOpening,
) -> BranchingResult<()> {
    if token_stream.current_tag() == TokenTag::CASE {
        return Err(choices_control_flow::invalid_match_arm(
            InvalidMatchArmReason::CaseInBinaryIf,
            Some(token_stream.current_span()),
        )
        .into());
    }
    consume_decision_close(token_stream, opening)
}

pub(crate) fn consume_decision_close(
    token_stream: &mut AstCursor,
    opening: ScopeOpening,
) -> BranchingResult<()> {
    match token_stream.current_tag() {
        TokenTag::CLOSE_CURLY => {
            token_stream.advance();
            Ok(())
        }
        TokenTag::EOF => Err(branching_error(token_lexical::unclosed_source_scope(
            opening.construct,
            Some(token_stream.current_span()),
            opening.label_span,
            None,
        ))),
        TokenTag::WHEN => Err(choices_control_flow::invalid_control_flow_statement(
            InvalidControlFlowStatementReason::WhenArmRequiresSubjectlessIf,
            Some(token_stream.current_span()),
        )
        .into()),
        TokenTag::ELSE => Err(choices_control_flow::invalid_control_flow_statement(
            InvalidControlFlowStatementReason::DuplicateElseArm,
            Some(token_stream.current_span()),
        )
        .into()),
        _ => Err(expected_arm(token_stream)),
    }
}

pub(crate) fn consume_else(token_stream: &mut AstCursor) -> BranchingResult<()> {
    require_line_initial_arm(token_stream)?;
    let arm_span = token_stream.current_span();
    if token_stream.peek_next_tag() == Some(TokenTag::IF) {
        return Err(choices_control_flow::invalid_control_flow_statement(
            InvalidControlFlowStatementReason::ElseIfUnsupported,
            Some(arm_span),
        )
        .into());
    }
    token_stream.advance();
    consume_arm_colon(token_stream, arm_span)
}

fn require_final_else(
    token_stream: &mut AstCursor,
    first_arm_missing: bool,
    seen_else: bool,
) -> BranchingResult<()> {
    if first_arm_missing || seen_else {
        let reason = if first_arm_missing {
            InvalidControlFlowStatementReason::CaseRequiredBeforeElse
        } else {
            InvalidControlFlowStatementReason::DuplicateElseArm
        };
        return Err(choices_control_flow::invalid_control_flow_statement(
            reason,
            Some(token_stream.current_span()),
        )
        .into());
    }
    consume_else(token_stream)
}

fn begin_case(token_stream: &mut AstCursor, seen_else: bool) -> BranchingResult<SourceSpan> {
    require_line_initial_arm(token_stream)?;
    let arm_span = token_stream.current_span();
    if seen_else {
        return Err(choices_control_flow::invalid_match_arm(
            InvalidMatchArmReason::ArmAfterElse,
            Some(arm_span),
        )
        .into());
    }
    token_stream.advance();
    if token_stream.current_tag() == TokenTag::COLON {
        return Err(choices_control_flow::invalid_match_arm(
            InvalidMatchArmReason::ExpectedArmHeader,
            Some(arm_span),
        )
        .into());
    }
    if decision_header_boundary(token_stream, &[TokenTag::COLON, TokenTag::CATCH])?.is_none() {
        advance_to_arm_boundary(token_stream)?;
        return Err(missing_arm_colon(arm_span));
    }
    Ok(arm_span)
}

fn mixed_arms(token_stream: &AstCursor) -> ExpressionParseError {
    choices_control_flow::invalid_match_arm(
        InvalidMatchArmReason::MixedCaseAndWhen,
        Some(token_stream.current_span()),
    )
    .into()
}

fn expected_arm(token_stream: &AstCursor) -> ExpressionParseError {
    choices_control_flow::invalid_match_arm(
        InvalidMatchArmReason::ExpectedArmHeader,
        Some(token_stream.current_span()),
    )
    .into()
}

fn empty_arm_body(span: SourceSpan) -> ExpressionParseError {
    choices_control_flow::invalid_match_arm(InvalidMatchArmReason::MissingBody, Some(span)).into()
}

fn empty_value_fallback(span: SourceSpan) -> ExpressionParseError {
    choices_control_flow::invalid_control_flow_statement(
        InvalidControlFlowStatementReason::ValueIfBranchFallsThrough,
        Some(span),
    )
    .into()
}

#[allow(
    clippy::too_many_arguments,
    reason = "nested body parsing shares the enclosing body's parser state"
)]
fn parse_scoped_body(
    token_stream: &mut AstCursor,
    scope_context: ScopeContext,
    opening: ScopeOpening,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    warnings: &mut DiagnosticBag,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> BranchingResult<MatchBody> {
    let scope = scope_context.scope;
    let body = parse_function_body_statements(
        token_stream,
        scope_context,
        Some(opening),
        type_interner,
        expression_builder,
        const_values,
        warnings,
        string_table,
        path_fork,
    )?;
    Ok(MatchBody::from_parsed(body, scope))
}

/// Parse one full-match arm; the already consumed `case` fixes this depth even on an invalid header.
#[allow(
    clippy::too_many_arguments,
    reason = "the selected subject, arm boundary and body parser state are independent inputs"
)]
fn parse_match_arm(
    subject: &MatchSubject,
    subject_expression: &StatementExpression,
    token_stream: &mut AstCursor,
    match_context: &ScopeContext,
    opening: ScopeOpening,
    arm_span: SourceSpan,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    warnings: &mut DiagnosticBag,
    is_statement_match: bool,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> BranchingResult<ParsedMatchArm> {
    let saved = match_context.directive_frame_if(|frame| {
        matches!(frame, DirectiveFrame::Decision(saved) if matches!(**saved, DecisionWait::MatchBody(_)))
    });
    let (header, colon_span, request_start) = if let Some(DirectiveFrame::Decision(saved)) = saved {
        let DecisionWait::MatchBody(saved) = *saved else {
            return Err(DirectiveFrame::wrong_owner().into());
        };
        token_stream.set_position(saved.position)?;
        (
            ParsedMatchArmHeader {
                pattern: saved.pattern,
                guard: saved.guard,
                arm_scope: saved.scope.resume(match_context),
                matched_choice_variant: saved.matched_choice_variant,
                pattern_span: saved.pattern_span,
            },
            saved.colon_span,
            saved.request_start,
        )
    } else {
        // The arm header owns its capture identities. A sibling may reuse the same name.
        let arm_context =
            match_context.new_child_control_flow(ContextKind::Branch, string_table, path_fork)?;
        let header = parse_match_arm_header(
            subject,
            subject_expression,
            token_stream,
            &arm_context,
            type_interner,
            expression_builder,
            const_values,
            &[TokenTag::COLON],
            string_table,
            path_fork,
        )?;
        let colon_span = token_stream.current_span();
        consume_arm_colon(token_stream, arm_span)?;
        (
            header,
            colon_span,
            match_context.generic_request_checkpoint(),
        )
    };
    let ParsedMatchArmHeader {
        pattern,
        guard,
        arm_scope,
        matched_choice_variant,
        pattern_span,
    } = header;
    let position = token_stream.position();
    let body_context =
        new_match_arm_body_context(&arm_scope, is_statement_match, string_table, path_fork)?;
    let body = match parse_scoped_body(
        token_stream,
        body_context,
        opening,
        type_interner,
        expression_builder,
        const_values,
        warnings,
        string_table,
        path_fork,
    ) {
        Ok(body) => body,
        Err(error) => {
            return DirectiveFrame::retain(Err(error), || {
                DirectiveFrame::Decision(Box::new(DecisionWait::MatchBody(MatchArmBodyWait {
                    pattern,
                    guard,
                    scope: arm_scope.suspend(),
                    matched_choice_variant,
                    pattern_span,
                    colon_span,
                    position,
                    request_start,
                })))
            });
        }
    };
    if body.is_empty() {
        return Err(empty_arm_body(colon_span));
    }
    if guard.is_some() {
        GenericRequestBody::Conditional(body.scope).record(
            &mut match_context
                .shared
                .generic_function_instantiation_requests
                .borrow_mut(),
            request_start,
        );
    }

    Ok(ParsedMatchArm {
        pattern,
        guard,
        body,
        matched_choice_variant,
        pattern_span,
    })
}

/// Ordered subjects are independent. Only entering a false edge can evaluate the next
/// subject, and only entering a success body makes that arm's bindings available.
pub(crate) struct OrderedDecision {
    arms: Vec<OrderedArm>,
    fallback: DeferredBody,
    request_end: usize,
}

pub(crate) struct OrderedArm {
    pub(crate) predicate: ParsedPredicateHeader,
    pub(crate) body: DeferredBody,
    span: SourceSpan,
    remaining_scope: PathId,
    then_request_start: usize,
    then_request_end: usize,
}

impl OrderedDecision {
    /// The value receiver uses the existing outer `If` / `Match` value expression. Its nested
    /// false edges are ordinary statements using that same value target.
    pub(crate) fn into_first(
        self,
        context: &ScopeContext,
    ) -> BranchingResult<(ParsedBinaryDecision, PathId)> {
        let mut arms = self.arms.into_iter();
        let first = arms.next().ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "ordered predicate dispatch admitted no case arm",
            )
        })?;
        let mut tail = self.fallback;
        for arm in arms.rev() {
            let span = Some(arm.span);
            tail = arm.lower(tail, self.request_end, span, context)?;
        }
        let scope = first.remaining_scope;
        Ok((first.into_binary(tail, self.request_end), scope))
    }

    fn lower(
        self,
        context: &ScopeContext,
        span: Option<SourceSpan>,
    ) -> BranchingResult<DeferredBody> {
        let (binary, scope) = self.into_first(context)?;
        let mut draft = BodyDraft::new();
        publish_binary_decision(binary, span, context, scope, &mut draft)?;
        Ok(DeferredBody { draft, scope })
    }
}

impl OrderedArm {
    fn into_binary(self, tail: DeferredBody, request_end: usize) -> ParsedBinaryDecision {
        ParsedBinaryDecision {
            predicate: self.predicate,
            then_body: self.body,
            else_body: Some(tail),
            requests: BranchRequests {
                then_start: self.then_request_start,
                then_end: self.then_request_end,
                else_end: request_end,
            },
        }
    }

    fn lower(
        self,
        tail: DeferredBody,
        request_end: usize,
        span: Option<SourceSpan>,
        context: &ScopeContext,
    ) -> BranchingResult<DeferredBody> {
        let scope = self.remaining_scope;
        let binary = self.into_binary(tail, request_end);
        let mut draft = BodyDraft::new();
        publish_binary_decision(binary, span, context, scope, &mut draft)?;
        Ok(DeferredBody { draft, scope })
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "ordered decisions share the body parser's state and optional receiving target"
)]
pub(crate) fn parse_ordered_decision(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    warnings: &mut DiagnosticBag,
    active_value_target: Option<ActiveValueProductionTarget>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> BranchingResult<OrderedDecision> {
    let is_statement = active_value_target.is_none();
    let saved = context.directive_frame_if(|frame| {
        matches!(frame, DirectiveFrame::Decision(saved) if matches!(**saved, DecisionWait::Ordered(_)))
    });
    let (opening, mut decision_context, mut arms, mut fallback) =
        if let Some(DirectiveFrame::Decision(saved)) = saved {
            let DecisionWait::Ordered(saved) = *saved else {
                return Err(DirectiveFrame::wrong_owner().into());
            };
            token_stream.set_position(saved.position)?;
            warnings.append(saved.warnings);
            (
                saved.opening,
                saved.scope.resume(context),
                saved.arms,
                saved.fallback,
            )
        } else {
            let opening = consume_decision_open(token_stream, SourceScopeConstruct::MatchBlock)?;
            let mut scope =
                context.new_child_control_flow(ContextKind::Branch, string_table, path_fork)?;
            if let Some(target) = active_value_target {
                scope.active_value_target = Some(target);
            }
            (opening, scope, Vec::new(), None)
        };
    loop {
        token_stream.skip_newlines();
        let position = token_stream.position();
        let arm = match token_stream.current_tag() {
            TokenTag::CASE => {
                let arm_span = begin_case(token_stream, fallback.is_some())?;
                // A flat list becomes nested false edges. Bound the resulting tree before
                // construction: visitors and destruction both consume native stack. Derive
                // depth from the completed prefix so resuming this case never charges twice.
                const MAX_ORDERED_DEPTH: usize = 64;
                decision_context.ordered_depth = context.ordered_depth + arms.len() + 1;
                if decision_context.ordered_depth > MAX_ORDERED_DEPTH {
                    return Err(branching_error(token_lexical::compiler_capacity_exceeded(
                        AstCapacityResource::OrderedDecisionDepth,
                        Some(arm_span),
                    )));
                }
                parse_ordered_arm(
                    token_stream,
                    &decision_context,
                    opening,
                    arm_span,
                    is_statement,
                    type_interner,
                    expression_builder,
                    const_values,
                    warnings,
                    string_table,
                    path_fork,
                )
                .map(OrderedArmBody::Case)
            }
            TokenTag::ELSE => {
                let arm_span = token_stream.current_span();
                require_final_else(token_stream, arms.is_empty(), fallback.is_some())?;
                let body_context = new_match_arm_body_context(
                    &decision_context,
                    is_statement,
                    string_table,
                    path_fork,
                )?;
                parse_scoped_body(
                    token_stream,
                    body_context,
                    opening,
                    type_interner,
                    expression_builder,
                    const_values,
                    warnings,
                    string_table,
                    path_fork,
                )
                .map(|body| OrderedArmBody::Else(body, arm_span))
            }
            TokenTag::CLOSE_CURLY => {
                let Some(fallback) = fallback else {
                    return Err(choices_control_flow::invalid_control_flow_statement(
                        InvalidControlFlowStatementReason::OrderedDecisionMissingElse,
                        Some(token_stream.current_span()),
                    )
                    .into());
                };
                consume_decision_close(token_stream, opening)?;
                return Ok(OrderedDecision {
                    arms,
                    fallback,
                    request_end: context.generic_request_checkpoint(),
                });
            }
            TokenTag::EOF => {
                return Err(branching_error(token_lexical::unclosed_source_scope(
                    opening.construct,
                    Some(token_stream.current_span()),
                    opening.label_span,
                    None,
                )));
            }
            TokenTag::WHEN => return Err(mixed_arms(token_stream)),
            TokenTag::DOC_COMMENT | TokenTag::STYLE_DIRECTIVE | TokenTag::MUST => {
                return Err(reject_prefixed_arm(token_stream, context, string_table));
            }
            _ => return Err(expected_arm(token_stream)),
        };
        match arm {
            Ok(OrderedArmBody::Case(arm)) => arms.push(arm),
            Ok(OrderedArmBody::Else(body, span)) => {
                if !is_statement && body.is_empty() {
                    return Err(empty_value_fallback(span));
                }
                fallback = Some(body.into_deferred());
            }
            Err(error) => {
                return DirectiveFrame::retain(Err(error), || {
                    DirectiveFrame::Decision(Box::new(DecisionWait::Ordered(OrderedWait {
                        opening,
                        scope: decision_context.suspend(),
                        position,
                        arms,
                        fallback,
                        warnings: std::mem::take(warnings),
                    })))
                });
            }
        }
    }
}

enum OrderedArmBody {
    Case(OrderedArm),
    Else(MatchBody, SourceSpan),
}

#[allow(
    clippy::too_many_arguments,
    reason = "the case boundary and body receiving mode are independent inputs"
)]
fn parse_ordered_arm(
    token_stream: &mut AstCursor,
    decision_context: &ScopeContext,
    opening: ScopeOpening,
    arm_span: SourceSpan,
    is_statement: bool,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    warnings: &mut DiagnosticBag,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> BranchingResult<OrderedArm> {
    let saved = decision_context.directive_frame_if(|frame| {
        matches!(frame, DirectiveFrame::Decision(saved) if matches!(**saved, DecisionWait::OrderedBody(_)))
    });
    let (predicate, colon_span, then_request_start) =
        if let Some(DirectiveFrame::Decision(saved)) = saved {
            let DecisionWait::OrderedBody(saved) = *saved else {
                return Err(DirectiveFrame::wrong_owner().into());
            };
            token_stream.set_position(saved.position)?;
            (
                saved
                    .predicate
                    .map_scope(|scope| scope.resume(decision_context)),
                saved.colon_span,
                saved.then_request_start,
            )
        } else {
            let predicate = parse_predicate(
                token_stream,
                decision_context,
                type_interner,
                expression_builder,
                const_values,
                &[TokenTag::COLON],
                PredicateReceiver::Ordinary,
                string_table,
                path_fork,
            )?;
            let colon_span = token_stream.current_span();
            consume_arm_colon(token_stream, arm_span)?;
            (
                predicate,
                colon_span,
                decision_context.generic_request_checkpoint(),
            )
        };
    let position = token_stream.position();
    let attempt_scope = match &predicate {
        ParsedPredicateHeader::Bool(_) => decision_context,
        ParsedPredicateHeader::Pattern(pattern) => &pattern.arm_scope,
    };
    let body_context =
        new_match_arm_body_context(attempt_scope, is_statement, string_table, path_fork)?;
    let body = match parse_scoped_body(
        token_stream,
        body_context,
        opening,
        type_interner,
        expression_builder,
        const_values,
        warnings,
        string_table,
        path_fork,
    ) {
        Ok(body) => body,
        Err(error) => {
            return DirectiveFrame::retain(Err(error), || {
                DirectiveFrame::Decision(Box::new(DecisionWait::OrderedBody(OrderedArmBodyWait {
                    predicate: predicate.map_scope(|scope| scope.suspend()),
                    colon_span,
                    then_request_start,
                    position,
                })))
            });
        }
    };
    if body.is_empty() {
        return Err(empty_arm_body(colon_span));
    }
    let then_request_end = decision_context.generic_request_checkpoint();
    // A false-edge scope contains the next test, not its successful capture bindings.
    let remaining_scope = decision_context
        .new_child_control_flow(ContextKind::Branch, string_table, path_fork)?
        .scope;
    Ok(OrderedArm {
        predicate,
        body: body.into_deferred(),
        span: arm_span,
        remaining_scope,
        then_request_start,
        then_request_end,
    })
}

fn new_match_arm_body_context(
    match_context: &ScopeContext,
    is_statement_match: bool,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<ScopeContext, crate::compiler_frontend::compiler_messages::DiagnosticDraft> {
    if let Some(scope) = match_context.suspended_statement_scope() {
        return Ok(scope);
    }
    let active_value_target = match_context.active_value_target.clone();
    let mut arm_context =
        match_context.new_child_control_flow(ContextKind::MatchArm, string_table, path_fork)?;
    arm_context.active_value_target = active_value_target;
    arm_context.in_statement_match_arm = is_statement_match;
    Ok(arm_context)
}

#[cfg(test)]
#[path = "tests/branching_tests.rs"]
mod branching_tests;
