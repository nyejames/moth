//! Structural `if` dispatch and shared Bool/single-pattern predicate parsing.
//!
//! A body marker classifies the external syntax before any subject is typed. The predicate
//! owner then parses each subject once, handing scalar `is` back to ordinary expression parsing.
//! Arm headers, templates and repeated loops supply their own delimiter and receiving policy.

use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::directive_wait::DirectiveFrame;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::AstExpressionBuilder;
use crate::compiler_frontend::ast::expressions::parse_expression::{
    ExpressionParseSeed, create_complete_expression_until,
    create_complete_expression_until_with_seed, create_expression_with_trailing_newline_policy,
};
use crate::compiler_frontend::ast::expressions::parse_expression_input::{
    ExpressionParseInput, ExpressionParseResources,
};
use crate::compiler_frontend::ast::numeric_construction::{
    DeferredArmPattern, StatementExpression, deferred_numeric_expression,
};
use crate::compiler_frontend::ast::statements::condition_validation::ensure_if_statement_condition;
use crate::compiler_frontend::ast::statements::match_headers::{
    parse_match_arm_header, parse_scrutinee_until_is, retained_match_subject,
};
use crate::compiler_frontend::ast::statements::match_patterns::MatchSubject;
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::{ContextKind, ScopeContext};
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, templates, token_lexical,
};
use crate::compiler_frontend::compiler_messages::{
    InvalidControlFlowStatementReason, InvalidFallibleHandlingReason, InvalidMatchPatternReason,
    InvalidTemplateStructureReason, SourceScopeConstruct, ValueReceiverContext,
};
use crate::compiler_frontend::datatypes::definitions::FieldDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::type_coercion::parse_context::{CastTargetContext, ExpectedType};
use crate::compiler_frontend::utilities::token_scan::scan_control_header_boundary;
use crate::compiler_frontend::value_mode::ValueMode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IfHeaderShape {
    Binary,
    SubjectMatch,
    Ordered,
    Readiness,
}

/// Syntax-only dispatch at a known opening brace. An ill-placed arm still fixes the grammar so
/// its owner diagnoses it there instead of retrying the header as a Boolean condition.
pub(crate) fn classify_braced_if(
    token_stream: &AstCursor,
    opening_index: usize,
) -> Result<IfHeaderShape, ExpressionParseError> {
    let first_arm = token_stream.after_newlines(opening_index + 1);
    let first_token = token_stream.token_ref_at(first_arm);
    let tag = first_token
        .map(|token| token.tag())
        .unwrap_or(TokenTag::EOF);
    let subjectless = opening_index == token_stream.position();
    match (subjectless, tag) {
        (false, TokenTag::CASE) => Ok(IfHeaderShape::SubjectMatch),
        (true, TokenTag::CASE) => Ok(IfHeaderShape::Ordered),
        (true, TokenTag::WHEN) => Ok(IfHeaderShape::Readiness),
        (true, TokenTag::EOF) => {
            let opening = token_stream
                .span_at(opening_index)
                .ok_or_else(DirectiveFrame::wrong_owner)?;
            Err(token_lexical::unclosed_source_scope(
                SourceScopeConstruct::MatchBlock,
                first_token.map(|token| token.source_span()),
                opening,
                None,
            )
            .into())
        }
        (false, TokenTag::WHEN) => Err(choices_control_flow::invalid_control_flow_statement(
            InvalidControlFlowStatementReason::WhenArmRequiresSubjectlessIf,
            first_token.map(|token| token.source_span()),
        )
        .into()),
        (false, _) => Ok(IfHeaderShape::Binary),
        (true, _) => Err(choices_control_flow::invalid_control_flow_statement(
            InvalidControlFlowStatementReason::ExpectedCaseOrWhenAfterIf,
            first_token
                .map(|token| token.source_span())
                .or_else(|| token_stream.span_at(opening_index)),
        )
        .into()),
    }
}

pub(crate) enum ParsedPredicateHeader<Scope = ScopeContext> {
    Bool(StatementExpression),
    Pattern(Box<ParsedPatternPredicate<Scope>>),
}

pub(crate) struct ParsedPatternPredicate<Scope = ScopeContext> {
    pub(crate) scrutinee: StatementExpression,
    pub(crate) pattern: DeferredArmPattern,
    pub(crate) guard: Option<StatementExpression>,
    pub(crate) arm_scope: Scope,
}

impl<Scope> ParsedPredicateHeader<Scope> {
    pub(crate) fn map_scope<Next>(
        self,
        map: impl FnOnce(Scope) -> Next,
    ) -> ParsedPredicateHeader<Next> {
        match self {
            Self::Bool(condition) => ParsedPredicateHeader::Bool(condition),
            Self::Pattern(predicate) => {
                let ParsedPatternPredicate {
                    scrutinee,
                    pattern,
                    guard,
                    arm_scope,
                } = *predicate;
                ParsedPredicateHeader::Pattern(Box::new(ParsedPatternPredicate {
                    scrutinee,
                    pattern,
                    guard,
                    arm_scope: map(arm_scope),
                }))
            }
        }
    }
}

/// A suspended header keeps just the lexical cut and any successfully parsed prefix.
pub(crate) enum PredicateWait {
    Subject(ScopeContext<()>),
    Bool {
        scope: ScopeContext<()>,
        position: usize,
    },
    Pattern {
        scrutinee: StatementExpression,
        scope: ScopeContext<()>,
        position: usize,
    },
}

#[derive(Clone, Copy)]
pub(crate) enum PredicateReceiver {
    Ordinary,
    Value,
    Template,
}

/// Parses a statement predicate, retaining unresolved numeric origins in the owning body.
#[allow(
    clippy::too_many_arguments,
    reason = "the header has its own delimiter and shares parser state with the body"
)]
pub(crate) fn parse_predicate_header(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    end_tags: &[TokenTag],
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<ParsedPredicateHeader, ExpressionParseError> {
    parse_predicate(
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        end_tags,
        PredicateReceiver::Ordinary,
        string_table,
        path_fork,
    )
}

/// The body owner has already found its delimiter. Look for a top-level `is` before that
/// delimiter; a non-structural subject resumes with its parsed value or numeric fragment.
#[allow(
    clippy::too_many_arguments,
    reason = "the predicate owns its delimiter and receiving restrictions beside common parser state"
)]
pub(crate) fn parse_predicate(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    end_tags: &[TokenTag],
    receiver: PredicateReceiver,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<ParsedPredicateHeader, ExpressionParseError> {
    let subject_span = token_stream.current_span();
    let waiting = context.directive_frame_if(|frame| matches!(frame, DirectiveFrame::Predicate(_)));
    let condition_context = match waiting {
        Some(DirectiveFrame::Predicate(saved)) => match *saved {
            PredicateWait::Subject(scope) => scope.resume(context),
            PredicateWait::Bool { scope, position } => {
                token_stream.set_position(position)?;
                return finish_bool_predicate(
                    token_stream,
                    &scope.resume(context),
                    type_interner,
                    expression_builder,
                    const_values,
                    end_tags,
                    None,
                    string_table,
                    path_fork,
                );
            }
            PredicateWait::Pattern {
                scrutinee,
                scope,
                position,
            } => {
                token_stream.set_position(position)?;
                return finish_pattern_predicate(
                    scrutinee,
                    token_stream,
                    &scope.resume(context),
                    type_interner,
                    expression_builder,
                    const_values,
                    end_tags,
                    string_table,
                    path_fork,
                );
            }
        },
        _ => context.new_child_control_flow(ContextKind::Condition, string_table, path_fork)?,
    };
    let mut seed = None;

    // A short-circuit operator before `is` belongs to the ordinary expression. Parsing that
    // prefix as a match subject would change precedence and could execute a skipped operand.
    let predicate_stops = [
        TokenTag::IS,
        TokenTag::AND,
        TokenTag::OR,
        TokenTag::OPEN_CURLY,
        TokenTag::THEN,
        TokenTag::COLON,
        TokenTag::START_TEMPLATE_BODY,
        TokenTag::TEMPLATE_CLOSE,
        TokenTag::COMMA,
    ];
    if let Some((is_index, TokenTag::IS)) =
        scan_control_header_boundary(token_stream, &predicate_stops)?
        && let Some(pattern_index) =
            pattern_predicate_start(token_stream, is_index, end_tags, receiver)?
    {
        let scrutinee = DirectiveFrame::retain(
            parse_scrutinee_until_is(
                token_stream,
                &condition_context,
                type_interner,
                expression_builder,
                const_values,
                string_table,
                path_fork,
            ),
            || {
                DirectiveFrame::Predicate(Box::new(PredicateWait::Subject(
                    condition_context.suspend(),
                )))
            },
        )?;
        if token_stream.current_tag() != TokenTag::IS {
            return Err(choices_control_flow::invalid_control_flow_statement(
                InvalidControlFlowStatementReason::ExpectedOpeningBraceAfterCondition,
                Some(token_stream.current_span()),
            )
            .into());
        }

        let pattern_tag = token_stream
            .token_ref_at(pattern_index)
            .map(|token| token.tag());
        let pipe = pattern_tag == Some(TokenTag::TYPE_PARAMETER_BRACKET);
        let subject = predicate_subject(&scrutinee, context, type_interner, expression_builder)?;
        let optional = match &subject {
            MatchSubject::Known(type_id) => type_interner
                .environment()
                .option_inner_type(*type_id)
                .is_some(),
            MatchSubject::PendingOption { .. } => true,
            _ => false,
        };
        let environment = type_interner.environment();
        let choice = match &subject {
            MatchSubject::Known(type_id)
                if environment
                    .custom_type_for(*type_id)
                    .is_some_and(|definition| definition.has_variants()) =>
            {
                Some(*type_id)
            }
            MatchSubject::PendingChoice(declared) => Some(declared.declared_type_id),
            _ => None,
        };
        if matches!(receiver, PredicateReceiver::Value) && optional {
            let reason = match pattern_tag {
                Some(TokenTag::NONE_LITERAL) => {
                    Some(InvalidControlFlowStatementReason::ValueIfOptionNonePredicate)
                }
                Some(
                    TokenTag::STRING_SLICE_LITERAL
                    | TokenTag::RAW_STRING_LITERAL
                    | TokenTag::NUMERIC_LITERAL
                    | TokenTag::CHAR_LITERAL
                    | TokenTag::BOOL_LITERAL,
                ) if end_tags.contains(&TokenTag::THEN) => {
                    Some(InvalidControlFlowStatementReason::ValueIfOptionLiteralPredicate)
                }
                _ => None,
            };
            if let Some(reason) = reason {
                return Err(choices_control_flow::invalid_control_flow_statement(
                    reason,
                    Some(subject_span),
                )
                .into());
            }
        }
        if matches!(receiver, PredicateReceiver::Template)
            && matches!(
                pattern_tag,
                Some(TokenTag::START_TEMPLATE_BODY | TokenTag::TEMPLATE_CLOSE)
            )
        {
            return Err(templates::invalid_template_structure(
                InvalidTemplateStructureReason::TemplateMatchStyleControlFlowUnsupported,
                Some(subject_span),
            )
            .into());
        }
        if pipe && !optional && choice.is_none() {
            return Err(choices_control_flow::invalid_match_pattern(
                InvalidMatchPatternReason::OptionalPresentCaptureOnNonOptional,
                None,
                None,
                Some(subject_span),
            )
            .into());
        }
        let optional_guarded_pattern = if optional && pattern_tag.is_some() && !pipe {
            let pattern_cursor =
                token_stream.subcursor_window(pattern_index, token_stream.length())?;
            scan_control_header_boundary(&pattern_cursor, &[TokenTag::IF])?.is_some()
        } else {
            false
        };
        let choice_pattern = if let Some(choice) = choice {
            is_choice_predicate_pattern(
                token_stream,
                pattern_index,
                choice,
                receiver,
                context,
                environment,
                string_table,
                path_fork,
            )?
        } else {
            false
        };
        if pattern_index == token_stream.position() + 1
            && (choice_pattern || (optional && pipe) || optional_guarded_pattern)
        {
            token_stream.advance(); // `is` belongs to the pattern, not equality.
            let arm_context =
                context.new_child_control_flow(ContextKind::Branch, string_table, path_fork)?;
            return finish_pattern_predicate(
                scrutinee,
                token_stream,
                &arm_context,
                type_interner,
                expression_builder,
                const_values,
                end_tags,
                string_table,
                path_fork,
            );
        }
        seed = Some(scrutinee);
    }

    finish_bool_predicate(
        token_stream,
        &condition_context,
        type_interner,
        expression_builder,
        const_values,
        end_tags,
        seed,
        string_table,
        path_fork,
    )
}

/// An unqualified variant is contextual unless the name resolves as an ordinary operand.
/// A qualified variant can be tested by tag; a qualified constructor with value arguments
/// remains ordinary equality. Explicit guards/captures still enter the pattern parser.
#[allow(
    clippy::too_many_arguments,
    reason = "the predicate host and nominal identity determine whether this is equality or a capture"
)]
fn is_choice_predicate_pattern(
    token_stream: &AstCursor,
    pattern_index: usize,
    choice_type: TypeId,
    receiver: PredicateReceiver,
    context: &ScopeContext,
    environment: &TypeEnvironment,
    string_table: &mut StringTable,
    path_fork: &PathInternerFork,
) -> Result<bool, ExpressionParseError> {
    let mut rhs = token_stream.subcursor_window(pattern_index, token_stream.length())?;
    if rhs.current_tag() == TokenTag::TYPE_PARAMETER_BRACKET {
        return Ok(true);
    }
    if rhs.current_tag() != TokenTag::SYMBOL {
        return Ok(false);
    }
    let name = rhs.current_string_id_in(string_table)?;
    rhs.advance();

    if rhs.current_tag() != TokenTag::DOUBLE_COLON {
        if matches!(
            rhs.current_tag(),
            TokenTag::IF | TokenTag::TYPE_PARAMETER_BRACKET
        ) {
            return Ok(true);
        }
        if name.is_some_and(|name| context.get_reference(&name).is_some()) {
            return Ok(false);
        }
        if rhs.current_tag() == TokenTag::OPEN_PARENTHESIS {
            return Ok(environment
                .variants_for(choice_type)
                .is_some_and(|variants| {
                    variants.iter().any(|variant| Some(variant.name) == name)
                }));
        }
        return Ok(is_choice_predicate_end(rhs.current_tag()));
    }

    rhs.advance(); // `::`
    let variant = if rhs.current_tag() == TokenTag::SYMBOL {
        let variant = rhs.current_string_id_in(string_table)?;
        rhs.advance();
        variant
    } else {
        None
    };
    if matches!(
        rhs.current_tag(),
        TokenTag::IF | TokenTag::TYPE_PARAMETER_BRACKET
    ) {
        return Ok(true);
    }
    // Closed value receivers use qualified bare tags as variant tests. Let the
    // pattern owner diagnose a qualifier that does not match the subject.
    if matches!(receiver, PredicateReceiver::Value) && is_choice_predicate_end(rhs.current_tag()) {
        return Ok(true);
    }
    if let Some(qualifier_path) =
        name.and_then(|name| context.get_reference(&name))
            .and_then(|reference| {
                reference
                    .ready_declaration()
                    .map(|declaration| declaration.id)
            })
        && environment.nominal_path(choice_type) != Some(&qualifier_path)
    {
        return Ok(false);
    }
    if rhs.current_tag() == TokenTag::OPEN_PARENTHESIS {
        let payload = environment
            .variants_for(choice_type)
            .and_then(|variants| variants.iter().find(|entry| Some(entry.name) == variant))
            .map(|variant| variant.payload.as_ref());
        return match payload {
            Some(payload) if !payload.is_empty() => {
                is_qualified_payload_capture(&mut rhs, context, payload, string_table, path_fork)
            }
            _ => Ok(false),
        };
    }
    Ok(is_choice_predicate_end(rhs.current_tag()))
}

fn is_choice_predicate_end(tag: TokenTag) -> bool {
    matches!(
        tag,
        TokenTag::OPEN_CURLY
            | TokenTag::THEN
            | TokenTag::COLON
            | TokenTag::START_TEMPLATE_BODY
            | TokenTag::TEMPLATE_CLOSE
            | TokenTag::NEWLINE
            | TokenTag::COMMA
            | TokenTag::EOF
    )
}

/// Until the unified capture grammar replaces parenthesised captures, a qualified
/// `Variant(field)` still binds a matching unbound payload name. Literals, named
/// arguments and visible value names instead belong to the constructor expression.
fn is_qualified_payload_capture(
    rhs: &mut AstCursor,
    context: &ScopeContext,
    payload: &[FieldDefinition],
    string_table: &mut StringTable,
    path_fork: &PathInternerFork,
) -> Result<bool, ExpressionParseError> {
    rhs.advance(); // `(`
    rhs.skip_newlines();
    let mut captures_only = rhs.current_tag() != TokenTag::CLOSE_PARENTHESIS;
    while rhs.current_tag() == TokenTag::SYMBOL {
        let field = rhs.current_string_id_in(string_table)?;
        rhs.advance();
        if rhs.current_tag() == TokenTag::AS {
            return Ok(true);
        }
        captures_only &= field.is_some_and(|field| {
            context.get_reference(&field).is_none()
                && payload
                    .iter()
                    .any(|candidate| path_fork.component(candidate.name) == Some(field))
        });
        rhs.skip_newlines();
        if rhs.current_tag() != TokenTag::COMMA {
            break;
        }
        rhs.advance();
        rhs.skip_newlines();
    }
    Ok(captures_only && rhs.current_tag() == TokenTag::CLOSE_PARENTHESIS)
}

fn pattern_predicate_start(
    token_stream: &AstCursor,
    is_index: usize,
    end_tags: &[TokenTag],
    receiver: PredicateReceiver,
) -> Result<Option<usize>, ExpressionParseError> {
    let next_index = is_index + 1;
    let next_tag = token_stream
        .token_ref_at(next_index)
        .map(|token| token.tag());
    // A continuation does not change the receiver-only diagnostic for `none`. It does
    // not make a capture pipe on a later line adjacent to `is`.
    if next_tag == Some(TokenTag::NEWLINE) && matches!(receiver, PredicateReceiver::Value) {
        let continued = token_stream.after_newlines(next_index);
        return Ok(token_stream
            .token_ref_at(continued)
            .is_some_and(|token| token.tag() == TokenTag::NONE_LITERAL)
            .then_some(continued));
    }
    let candidate = match next_tag {
        Some(TokenTag::SYMBOL | TokenTag::TYPE_PARAMETER_BRACKET) => true,
        Some(tag) if matches!(receiver, PredicateReceiver::Template) && end_tags.contains(&tag) => {
            true
        }
        Some(
            TokenTag::NONE_LITERAL
            | TokenTag::STRING_SLICE_LITERAL
            | TokenTag::RAW_STRING_LITERAL
            | TokenTag::NUMERIC_LITERAL
            | TokenTag::CHAR_LITERAL
            | TokenTag::BOOL_LITERAL,
        ) if matches!(receiver, PredicateReceiver::Value) => true,
        Some(
            TokenTag::NONE_LITERAL
            | TokenTag::STRING_SLICE_LITERAL
            | TokenTag::RAW_STRING_LITERAL
            | TokenTag::NUMERIC_LITERAL
            | TokenTag::CHAR_LITERAL
            | TokenTag::BOOL_LITERAL
            | TokenTag::NEGATIVE
            | TokenTag::LESS_THAN
            | TokenTag::LESS_THAN_OR_EQUAL
            | TokenTag::GREATER_THAN
            | TokenTag::GREATER_THAN_OR_EQUAL,
        ) => {
            let pattern = token_stream.subcursor_window(next_index, token_stream.length())?;
            scan_control_header_boundary(&pattern, &[TokenTag::IF])?.is_some()
        }
        // A parenthesised right operand is an ordinary value, including for nominal equality.
        _ => false,
    };
    Ok(candidate.then_some(next_index))
}

#[allow(
    clippy::too_many_arguments,
    reason = "the selected pattern owns an independent subject and guard scope"
)]
fn finish_pattern_predicate(
    scrutinee: StatementExpression,
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    end_tags: &[TokenTag],
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<ParsedPredicateHeader, ExpressionParseError> {
    let position = token_stream.position();
    let subject = predicate_subject(&scrutinee, context, type_interner, expression_builder)?;
    let parsed = match parse_match_arm_header(
        &subject,
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        end_tags,
        string_table,
        path_fork,
    ) {
        Ok(parsed) => parsed,
        Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
            wait.frames.push(DirectiveFrame::Predicate(Box::new(
                PredicateWait::Pattern {
                    scrutinee,
                    scope: context.suspend(),
                    position,
                },
            )));
            return Err(ExpressionParseError::DirectiveOperand(wait));
        }
        Err(error) => return Err(error),
    };
    Ok(ParsedPredicateHeader::Pattern(Box::new(
        ParsedPatternPredicate {
            scrutinee,
            pattern: parsed.pattern,
            guard: parsed.guard,
            arm_scope: parsed.arm_scope,
        },
    )))
}

#[allow(
    clippy::too_many_arguments,
    reason = "the ordinary condition keeps its seed and header delimiter"
)]
fn finish_bool_predicate(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    end_tags: &[TokenTag],
    seed: Option<StatementExpression>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<ParsedPredicateHeader, ExpressionParseError> {
    let bool_type = type_interner.environment().builtins().bool;
    let position = token_stream.position();
    let condition = DirectiveFrame::retain(
        parse_header_expression(
            token_stream,
            context,
            type_interner,
            expression_builder,
            const_values,
            end_tags,
            Some(bool_type),
            seed,
            string_table,
            path_fork,
        ),
        || {
            DirectiveFrame::Predicate(Box::new(PredicateWait::Bool {
                scope: context.suspend(),
                position,
            }))
        },
    )?;
    if let StatementExpression::Built(condition) = condition {
        ensure_if_statement_condition(
            expression_builder.view(condition)?,
            type_interner.environment(),
        )?;
    }
    Ok(ParsedPredicateHeader::Bool(condition))
}

pub(crate) fn predicate_subject(
    scrutinee: &StatementExpression,
    context: &ScopeContext,
    type_interner: &AstTypeInterner<'_>,
    expression_builder: &AstExpressionBuilder,
) -> Result<MatchSubject, ExpressionParseError> {
    Ok(match scrutinee {
        StatementExpression::Built(expression) => MatchSubject::Known(
            expression_builder
                .view(*expression)?
                .require_single(ValueReceiverContext::MatchScrutinee)?,
        ),
        StatementExpression::Retained(fragment) => retained_match_subject(
            context,
            type_interner.environment(),
            &fragment.items,
            expression_builder,
        ),
    })
}

/// Parse a complete subject or condition. Completion receives Bool only for a predicate, not
/// for a match subject that is still selecting its own type.
#[allow(
    clippy::too_many_arguments,
    reason = "a retained header preserves the authored expression and its exact receiving contract"
)]
pub(crate) fn parse_header_expression(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    end_tags: &[TokenTag],
    required_type: Option<TypeId>,
    seed: Option<StatementExpression>,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<StatementExpression, ExpressionParseError> {
    let mut expected = ExpectedType::Infer;
    let mut cast_target_context = CastTargetContext::None;
    let seed = seed.map(|seed| match seed {
        StatementExpression::Built(expression) => {
            ExpressionParseSeed::Completed(expression_builder.own(expression))
        }
        StatementExpression::Retained(fragment) => ExpressionParseSeed::Fragment(fragment),
    });
    let mut input = ExpressionParseInput::until(ExpressionParseResources {
        token_stream,
        scope_context: context,
        type_interner,
        expression_builder,
        const_values,
        expected_type: &mut expected,
        cast_target_context: &mut cast_target_context,
        value_mode: &ValueMode::ImmutableOwned,
        string_table,
        path_fork,
    })
    .with_numeric_deferral_owner();
    input.trailing_policy.skip_trailing_newlines = false;
    let expression = match seed {
        Some(seed) => create_complete_expression_until_with_seed(input, end_tags, seed),
        None if end_tags.is_empty() => create_expression_with_trailing_newline_policy(input),
        None => create_complete_expression_until(input, end_tags),
    };
    match expression {
        Ok(expression) => Ok(StatementExpression::Built(expression.id())),
        Err(error @ ExpressionParseError::NumericDeferral(_)) => {
            let deferral = error.take_numeric_deferral("a control-flow header")?;
            Ok(StatementExpression::Retained(deferred_numeric_expression(
                deferral.items,
                required_type.map_or(ExpectedType::Infer, ExpectedType::Known),
                deferral.value_mode,
                deferral.span,
                deferral.suffix,
            )))
        }
        Err(error) => Err(error),
    }
}

/// A full match subject has no Bool expectation and preserves its condition scope if a
/// nested template directive interrupts its expression.
#[allow(
    clippy::too_many_arguments,
    reason = "a match subject uses the enclosing parser services"
)]
pub(crate) fn parse_match_subject(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<StatementExpression, ExpressionParseError> {
    let saved = context.directive_frame_if(|frame| matches!(frame, DirectiveFrame::Predicate(_)));
    let subject_context = match saved {
        Some(DirectiveFrame::Predicate(saved)) => {
            let PredicateWait::Subject(scope) = *saved else {
                return Err(DirectiveFrame::wrong_owner().into());
            };
            scope.resume(context)
        }
        _ => context.new_child_control_flow(ContextKind::Condition, string_table, path_fork)?,
    };
    DirectiveFrame::retain(
        parse_header_expression(
            token_stream,
            &subject_context,
            type_interner,
            expression_builder,
            const_values,
            &[TokenTag::OPEN_CURLY],
            None,
            None,
            string_table,
            path_fork,
        ),
        || DirectiveFrame::Predicate(Box::new(PredicateWait::Subject(subject_context.suspend()))),
    )
}

/// A `catch` is not a condition or arm guard. Recognise it before its brace (or inline `then`)
/// can be mistaken for the receiving decision's own delimiter.
pub(crate) fn decision_header_boundary(
    token_stream: &AstCursor,
    stops: &[TokenTag],
) -> Result<Option<(usize, TokenTag)>, ExpressionParseError> {
    let boundary = scan_control_header_boundary(token_stream, stops)?;
    if let Some((index, TokenTag::CATCH)) = boundary {
        return Err(choices_control_flow::invalid_fallible_handling(
            InvalidFallibleHandlingReason::CatchOutsideBoundary,
            token_stream.span_at(index),
        )
        .into());
    }
    Ok(boundary)
}

pub(crate) fn expected_opening_brace(span: SourceSpan) -> ExpressionParseError {
    choices_control_flow::invalid_control_flow_statement(
        InvalidControlFlowStatementReason::ExpectedOpeningBraceAfterCondition,
        Some(span),
    )
    .into()
}
