//! Channel syntax stops at the capability boundary. Keep operand and body ranges separate:
//! a guard sees the outer scope, and only a winning receive introduces its binding.

use super::match_arm_boundaries::{
    advance_to_arm_boundary, consume_arm_colon, missing_arm_colon, require_line_initial_arm,
};
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, names_declarations, token_lexical,
};
use crate::compiler_frontend::compiler_messages::{
    DeferredFeatureReason, InvalidConstraintUseReason, InvalidControlFlowStatementReason,
    InvalidMatchArmReason, SourceScopeConstruct,
};
use crate::compiler_frontend::execution_constraints::misplaced_constraint_name;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::style_directives::reject_prefixed_arm;
use crate::compiler_frontend::symbols::identifier_policy::{
    IdentifierNamingKind, ensure_bindable_name, validate_identifier_naming,
};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::utilities::token_scan::{
    NestingDepth, logical_line_continues, scan_control_header_boundary,
};
use std::ops::Range;

type Parse<T> = Result<T, ExpressionParseError>;

#[derive(Debug)]
enum Operation {
    Receive(Option<(StringId, SourceSpan)>),
    Send(Range<usize>),
}

#[derive(Debug)]
struct Offer {
    operation: Operation,
    endpoint: Range<usize>,
    guard: Option<Range<usize>>,
}

#[derive(Debug)]
struct Arm {
    offer: Option<Offer>,
    body: Range<usize>,
}

fn invalid(span: SourceSpan) -> ExpressionParseError {
    choices_control_flow::invalid_control_flow_statement(
        InvalidControlFlowStatementReason::ExpectedChannelOffer,
        Some(span),
    )
    .into()
}

pub(crate) fn unavailable(span: SourceSpan) -> ExpressionParseError {
    names_declarations::deferred_feature_reason(DeferredFeatureReason::Channels, Some(span)).into()
}

fn arm_error(reason: InvalidMatchArmReason, span: SourceSpan) -> ExpressionParseError {
    choices_control_flow::invalid_match_arm(reason, Some(span)).into()
}

fn operand(cursor: &mut AstCursor, marker: SourceSpan) -> Parse<Range<usize>> {
    let start = cursor.position();
    let Some((end, _)) = scan_control_header_boundary(
        cursor,
        &[
            TokenTag::CHANNEL_SEND,
            TokenTag::CHANNEL_RECEIVE,
            TokenTag::IF,
            TokenTag::COLON,
            TokenTag::ASSIGN,
            TokenTag::COMMA,
        ],
    )?
    else {
        advance_to_arm_boundary(cursor)?;
        return Err(missing_arm_colon(marker));
    };
    if start == end
        || !cursor
            .token_ref_at(end - 1)
            .is_some_and(|t| t.tag().can_end_expression())
    {
        return Err(invalid(cursor.current_span()));
    }
    // Grouping and postfix access belong to the operand; two adjacent bare
    // values do not. In particular, `<< reader extra` is not a valid offer.
    let mut previous = None::<TokenTag>;
    let mut depth = NestingDepth::default();
    while cursor.position() < end {
        let tag = cursor.current_tag();
        if depth.is_top_level()
            && previous.is_some_and(TokenTag::can_end_expression)
            && tag.is_operand_start()
            && !matches!(tag, TokenTag::OPEN_PARENTHESIS | TokenTag::TEMPLATE_HEAD)
        {
            return Err(invalid(cursor.current_span()));
        }
        if tag == TokenTag::TEMPLATE_HEAD && cursor.skip_current_bracket()? {
            previous = Some(TokenTag::TEMPLATE_CLOSE);
            continue;
        }
        depth.step_tag(tag);
        if tag != TokenTag::NEWLINE {
            previous = Some(tag);
        }
        cursor.advance();
    }
    Ok(start..end)
}

fn parse_offer(
    cursor: &mut AstCursor,
    marker: SourceSpan,
    strings: &mut StringTable,
) -> Parse<Offer> {
    let binding = if cursor.current_tag() == TokenTag::SYMBOL
        && cursor.peek_next_tag() == Some(TokenTag::ASSIGN)
    {
        let span = cursor.current_span();
        let name = cursor
            .current_string_id_in(strings)?
            .ok_or_else(|| invalid(span))?;
        cursor.advance();
        cursor.advance();
        Some((name, span))
    } else {
        None
    };
    let operation = if cursor.current_tag() == TokenTag::CHANNEL_RECEIVE {
        Operation::Receive(binding)
    } else {
        if binding.is_some() {
            return Err(invalid(cursor.current_span()));
        }
        let value = operand(cursor, marker)?;
        if cursor.current_tag() != TokenTag::CHANNEL_SEND {
            return Err(invalid(marker));
        }
        Operation::Send(value)
    };
    cursor.advance();
    if !starts_endpoint(cursor.current_tag()) {
        return Err(invalid(cursor.current_span()));
    }
    let endpoint = operand(cursor, marker)?;
    let guard = if cursor.current_tag() == TokenTag::IF {
        cursor.advance();
        Some(operand(cursor, marker)?)
    } else {
        None
    };
    if cursor.current_tag() != TokenTag::COLON {
        return Err(invalid(cursor.current_span()));
    }
    Ok(Offer {
        operation,
        endpoint,
        guard,
    })
}

fn retain_selection(
    cursor: &mut AstCursor,
    context: &ScopeContext,
    strings: &mut StringTable,
    opening: SourceSpan,
) -> Parse<Vec<Arm>> {
    let mut arms = Vec::<Arm>::new();
    loop {
        let marker = cursor.current_span();
        let tag = cursor.current_tag();
        if tag == TokenTag::CLOSE_CURLY {
            cursor.advance();
            return Ok(arms);
        }
        if cursor.is_at_end() || tag == TokenTag::EOF {
            return Err(token_lexical::unclosed_source_scope(
                SourceScopeConstruct::IfBlock,
                Some(marker),
                opening,
                None,
            )
            .into());
        }
        if matches!(
            tag,
            TokenTag::DOC_COMMENT | TokenTag::STYLE_DIRECTIVE | TokenTag::MUST
        ) {
            return Err(reject_prefixed_arm(cursor, context, strings));
        }
        require_line_initial_arm(cursor)?;
        if arms.last().is_some_and(|arm| arm.offer.is_none()) {
            return Err(arm_error(InvalidMatchArmReason::ArmAfterElse, marker));
        }
        cursor.advance();
        let offer = match tag {
            TokenTag::WHEN => Some(parse_offer(cursor, marker, strings)?),
            TokenTag::ELSE => None,
            TokenTag::CASE => {
                return Err(arm_error(InvalidMatchArmReason::MixedCaseAndWhen, marker));
            }
            _ => return Err(arm_error(InvalidMatchArmReason::ExpectedArmHeader, marker)),
        };
        consume_arm_colon(cursor, marker)?;
        cursor.skip_newlines();
        let start = cursor.position();
        advance_to_arm_boundary(cursor)?;
        let body = start..cursor.position();
        if offer.is_some() && body.is_empty() {
            return Err(arm_error(InvalidMatchArmReason::MissingBody, marker));
        }
        arms.push(Arm { offer, body });
    }
}

/// Validate the lexical parts that do not require endpoint types. A receive result is not
/// visible in its own guard, endpoint, any sibling offer or the final fallback.
pub(crate) fn parse_readiness_selection(
    cursor: &mut AstCursor,
    context: &ScopeContext,
    strings: &mut StringTable,
    opening: SourceSpan,
) -> Parse<()> {
    let first = cursor.current_span();
    let arms = retain_selection(cursor, context, strings, opening)?;
    let mut names = Vec::new();
    for arm in &arms {
        if let Some(Offer {
            operation: Operation::Receive(Some((name, span))),
            ..
        }) = arm.offer
        {
            ensure_bindable_name(name, Some(span), strings)?;
            validate_identifier_naming(name, Some(span), IdentifierNamingKind::ValueLike, strings)?;
            if let Some(existing) = context.get_reference(&name) {
                return Err(context
                    .duplicate_declaration(name, Some(span), existing.binding_span())
                    .into());
            }
            if let Some(error) = context.check_body_binding_visibility(name, Some(span), strings) {
                return Err(error.into());
            }
            names.push(name);
        }
    }
    for arm in arms {
        let mut winner = None;
        if let Some(offer) = arm.offer {
            let value = match offer.operation {
                Operation::Send(range) => Some(range),
                Operation::Receive(binding) => {
                    winner = binding;
                    None
                }
            };
            for range in offer.guard.into_iter().chain(value).chain([offer.endpoint]) {
                check_bindings(cursor, range, &names, None, strings, context)?;
            }
        }
        check_bindings(cursor, arm.body, &names, winner, strings, context)?;
    }
    Err(unavailable(first))
}

fn check_bindings(
    cursor: &AstCursor,
    range: Range<usize>,
    names: &[StringId],
    winner: Option<(StringId, SourceSpan)>,
    strings: &mut StringTable,
    context: &ScopeContext,
) -> Parse<()> {
    let mut input = cursor.subcursor_window(range.start, range.end)?;
    let mut depth = NestingDepth::default();
    let mut locals = Vec::new();
    if let Some(binding) = winner {
        locals.push(binding);
    }
    // Each brace records its entry boundary, so sibling arms discard only their own locals.
    let mut scopes = Vec::new();
    let mut pending = Vec::new();
    let mut capture_base = None;
    let mut inline_scopes = Vec::new();
    let mut receive = None;
    let mut loop_header = false;
    let mut capture_list = false;
    let mut in_loop = context.is_inside_loop();
    let mut previous = None;
    while !input.is_at_end() && input.current_tag() != TokenTag::EOF {
        let tag = input.current_tag();
        let span = Some(input.current_span());
        if depth.is_top_level() {
            match tag {
                TokenTag::LOOP => loop_header = true,
                TokenTag::TYPE_PARAMETER_BRACKET => {
                    capture_list = !capture_list;
                    if capture_list {
                        // Captures enter scope for the guard, not just the body.
                        capture_base = Some(locals.len());
                    }
                    previous = Some(tag);
                    input.advance();
                    continue;
                }
                TokenTag::OPEN_CURLY => {
                    let base = capture_base.take().unwrap_or(locals.len());
                    scopes.push((base, in_loop, std::mem::take(&mut pending)));
                    in_loop |= std::mem::take(&mut loop_header);
                    input.advance();
                    previous = Some(tag);
                    continue;
                }
                TokenTag::CLOSE_CURLY => {
                    if let Some((count, outer_loop, outer_pending)) = scopes.pop() {
                        locals.truncate(count);
                        in_loop = outer_loop;
                        pending = outer_pending;
                    }
                    input.advance();
                    previous = Some(tag);
                    continue;
                }
                TokenTag::CASE | TokenTag::WHEN | TokenTag::ELSE
                    if tag != TokenTag::ELSE || input.peek_next_tag() == Some(TokenTag::COLON) =>
                {
                    if let Some((count, _, _)) = scopes.last() {
                        locals.truncate(*count);
                    }
                    pending.clear();
                    capture_base = None;
                    receive = None;
                }
                TokenTag::THEN => {
                    inline_scopes.push(capture_base.take().unwrap_or(locals.len()));
                }
                TokenTag::ELSE => {
                    // A bare `else` belongs to the innermost inline decision.
                    if let Some(base) = inline_scopes.pop() {
                        locals.truncate(base);
                    }
                }
                TokenTag::COLON => {
                    // A nested receive, unlike a pattern capture, is not visible to its guard.
                    if let Some(binding) = receive.take() {
                        locals.push(binding);
                    }
                    capture_base = None;
                }
                TokenTag::NEWLINE => {
                    input.skip_newlines();
                    if !logical_line_continues(previous, Some(input.current_tag())) {
                        // Inline catch handlers have no `else` to retire their capture.
                        if let Some(&base) = inline_scopes.first() {
                            locals.truncate(base);
                            inline_scopes.clear();
                        }
                        locals.append(&mut pending);
                    }
                    continue;
                }
                TokenTag::IF if input.peek_next_tag() == Some(TokenTag::OPEN_CURLY) => {
                    input.advance();
                    super::if_headers::classify_braced_if(&input, input.position())?;
                    previous = Some(tag);
                    continue;
                }
                _ => {}
            }
        }
        if tag == TokenTag::SYMBOL
            && !input.previous().is_some_and(|t| t.tag() == TokenTag::DOT)
            && let Some(name) = input.current_string_id_in(strings)?
            && names.contains(&name)
        {
            if capture_list
                && input
                    .token_ref_at(input.after_newlines(input.position() + 1))
                    .is_some_and(|token| token.tag() == TokenTag::AS)
            {
                // The field before `as` is a projection, not a binding or a local read.
                input.advance();
                continue;
            }
            let declaration = depth.is_top_level()
                && !input
                    .previous()
                    .is_some_and(|token| token.tag() == TokenTag::MUTABLE)
                && (capture_list
                    || input.peek_next_tag() == Some(TokenTag::ASSIGN)
                    || match super::body_symbol::binding_declaration_attempt(&input, name, strings)
                    {
                        super::body_symbol::BindingDeclarationAttempt::Declaration => true,
                        super::body_symbol::BindingDeclarationAttempt::Expression => false,
                        super::body_symbol::BindingDeclarationAttempt::Invalid(error) => {
                            return Err(error.into());
                        }
                    });
            if declaration {
                if let Some((_, site)) = locals.iter().find(|(bound, _)| *bound == name) {
                    return Err(context
                        .duplicate_declaration(name, span, Some(*site))
                        .into());
                }
                let binding = (name, input.current_span());
                if capture_list {
                    locals.push(binding);
                } else if previous == Some(TokenTag::WHEN) {
                    receive = Some(binding);
                } else {
                    pending.push(binding);
                }
            } else if !(input.peek_next_tag() == Some(TokenTag::ASSIGN) && !depth.is_top_level())
                && !locals.iter().any(|(bound, _)| *bound == name)
                && context.get_reference(&name).is_none()
            {
                return Err(misplaced_constraint_name(
                    InvalidConstraintUseReason::NameUsedAsValue,
                    name,
                    span,
                    strings,
                )
                .unwrap_or_else(|| names_declarations::unknown_value_name(name, span))
                .into());
            }
        }
        if depth.is_top_level() && !in_loop && matches!(tag, TokenTag::BREAK | TokenTag::CONTINUE) {
            let reason = if tag == TokenTag::BREAK {
                InvalidControlFlowStatementReason::BreakOutsideLoop
            } else {
                InvalidControlFlowStatementReason::ContinueOutsideLoop
            };
            return Err(choices_control_flow::invalid_control_flow_statement(reason, span).into());
        }
        depth.step_tag(tag);
        if tag != TokenTag::NEWLINE {
            previous = Some(tag);
        }
        input.advance();
    }
    Ok(())
}

fn starts_endpoint(tag: TokenTag) -> bool {
    matches!(
        tag,
        TokenTag::SYMBOL | TokenTag::THIS | TokenTag::MUTABLE | TokenTag::OPEN_PARENTHESIS
    )
}

/// Retain the statement extent before capability rejection. A sender may be a
/// literal, access chain, call or construction, not just a single identifier.
pub(crate) fn send_operator(cursor: &AstCursor) -> Result<Option<usize>, ExpressionParseError> {
    let tag = cursor.current_tag();
    if !(tag.is_operand_start()
        || matches!(tag, TokenTag::MUTABLE | TokenTag::COPY | TokenTag::NEGATIVE))
    {
        return Ok(None);
    }
    // Most statements begin with a binding. Do not open a header window for
    // declaration or update syntax, or for a single-operand send.
    match cursor.peek_next_tag() {
        Some(TokenTag::CHANNEL_SEND) => return Ok(Some(cursor.position() + 1)),
        Some(next)
            if next.is_assignment_operator()
                || matches!(next, TokenTag::HASH | TokenTag::MUTABLE) =>
        {
            return Ok(None);
        }
        _ => {}
    }
    let end = scan_control_header_boundary(
        cursor,
        &[TokenTag::CHANNEL_SEND, TokenTag::ASSIGN, TokenTag::COMMA],
    )?;
    Ok(end.and_then(|(index, tag)| (tag == TokenTag::CHANNEL_SEND).then_some(index)))
}

/// Dispatch and send are statements. A receive also has an operand position.
pub(crate) fn channel_operation(cursor: &mut AstCursor, prefix: bool) -> ExpressionParseError {
    let operator = cursor.current_span();
    let send = cursor.current_tag() == TokenTag::CHANNEL_SEND;
    let dispatch = prefix && send;
    let reason = if dispatch {
        InvalidControlFlowStatementReason::ExpectedChannelDispatchCall
    } else {
        InvalidControlFlowStatementReason::ExpectedChannelEndpoint
    };
    cursor.advance();
    if !starts_endpoint(cursor.current_tag()) {
        return operation_error(reason, cursor.current_span());
    }
    if cursor.current_tag() == TokenTag::MUTABLE {
        cursor.advance();
    }
    if cursor.current_tag() == TokenTag::OPEN_PARENTHESIS && !dispatch {
        if let Err(error) = take_group(cursor, false, reason) {
            return error;
        }
    } else {
        if !matches!(cursor.current_tag(), TokenTag::SYMBOL | TokenTag::THIS) {
            return operation_error(reason, cursor.current_span());
        }
        cursor.advance();
    }
    while cursor.current_tag() == TokenTag::DOT {
        cursor.advance();
        if cursor.current_tag() != TokenTag::SYMBOL {
            return operation_error(reason, cursor.current_span());
        }
        cursor.advance();
    }
    if (dispatch || cursor.current_tag() == TokenTag::OPEN_PARENTHESIS)
        && let Err(error) = take_group(cursor, true, reason)
    {
        return error;
    }
    if send
        && !matches!(
            cursor.current_tag(),
            TokenTag::NEWLINE | TokenTag::EOF | TokenTag::CLOSE_CURLY | TokenTag::CATCH
        )
    {
        return operation_error(reason, cursor.current_span());
    }
    unavailable(operator)
}

fn operation_error(
    reason: InvalidControlFlowStatementReason,
    span: SourceSpan,
) -> ExpressionParseError {
    choices_control_flow::invalid_control_flow_statement(reason, Some(span)).into()
}

#[cfg(test)]
#[path = "tests/channel_tests.rs"]
mod channel_tests;

fn take_group(
    cursor: &mut AstCursor,
    empty_allowed: bool,
    reason: InvalidControlFlowStatementReason,
) -> Parse<()> {
    if cursor.current_tag() != TokenTag::OPEN_PARENTHESIS {
        return Err(operation_error(reason, cursor.current_span()));
    }
    let start = cursor.position();
    let mut depth = NestingDepth::default();
    loop {
        let tag = cursor.current_tag();
        if cursor.is_at_end() || tag == TokenTag::EOF {
            return Err(operation_error(reason, cursor.current_span()));
        }
        if tag == TokenTag::TEMPLATE_HEAD && cursor.skip_current_bracket()? {
            continue;
        }
        depth.step_tag(tag);
        if depth.is_top_level() {
            if !empty_allowed && cursor.position() == start + 1 {
                return Err(operation_error(reason, cursor.current_span()));
            }
            cursor.advance();
            return Ok(());
        }
        cursor.advance();
    }
}
