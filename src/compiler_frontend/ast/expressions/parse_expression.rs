//! AST expression parsing and expression-list helpers.
//!
//! Owns ordinary reduction followed by receiving-boundary recovery selection. Nested parses
//! retain producer facts but do not gain a catch boundary; the root rejects typed producers
//! still unhandled after its complete expression is known.

use super::call_arguments::ParsedCallArguments;
use super::error::{ExpressionParseError, NumericDeferral};
use super::eval_expression::{
    complete_required_const_calls, evaluate_expression, extract_expression_span,
};
use super::expression_rpn::{ExpressionRpnItem, single_operand};
use super::expression_store::{AstExpressionBuilder, ExprId, ExpressionView, OwnedExpr};
use super::failure_classification::explicit_propagation_catch_diagnostic;
use super::failure_facts::{ExpressionFailureFacts, FailureDisposition, TypedErrorProducer};
use super::parse_expression_dispatch::{
    ExpressionDispatchState, ExpressionTokenStep, GroupFrame, close_innermost_group,
    dispatch_expression_token,
};
use super::parse_expression_input::{
    ExpressionParseInput, ExpressionParseResources, ExpressionTrailingPolicy,
    NumericFragmentRetention, OrderedLiteralContext,
};
use crate::ast_log;
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_values::ConstValueStore;
use crate::compiler_frontend::ast::directive_wait::DirectiveFrame;
use crate::compiler_frontend::ast::field_access::{
    DeferredCallReceiver, GenericSuccessSlots, RetainedOperandContinuation, RetainedPostfixStep,
    RetainedTerminalCall, StoredTemplateUse, retained_operand_numeric_origin_shape,
    retained_operand_result_shape, retained_terminal_call,
};
use crate::compiler_frontend::ast::generic_functions::GenericCallExpectedContext;
use crate::compiler_frontend::ast::generic_functions::numeric_origins::GenericErrorReturn;
use crate::compiler_frontend::ast::numeric_construction::{
    CapturePreflight, ConstructionResult, DeferredCall, DeferredCallArgument, DeferredCallHandling,
    DeferredExpression, DeferredExpressionSuffix, DeferredLiteralValue, DeferredNumericExpression,
    IncompleteBracketEntries, IncompleteBracketLiteral, NumericPolicy, RetainedFailures,
    RetainedPostfix, TypedErrorFact, deferred_numeric_expression,
    register_direct_reference_witness, retained_known_shape, single_direct_pending_reference,
};
use crate::compiler_frontend::ast::numeric_known_shape::{
    KnownShape, KnownShapeId, exact_shape_type, register_shape_witness,
};
use crate::compiler_frontend::ast::statements::collections::WaitingFieldLiteral;
use crate::compiler_frontend::ast::statements::fallible_handling::{
    FallibleSuccessContract, constrain_protected_by_fallbacks, incompatible_catch_producers,
    parse_completed_expression_catch, parse_fallible_handling_suffix_for_expression,
    parse_fragment_handling_suffix, raw_protected_result_shape, resume_catch_expression,
    retain_pending_catch_handler, token_stream_starts_typed_propagation_suffix,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    choices_control_flow, token_lexical,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{DiagnosticToken, InvalidFallibleHandlingReason};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::instrumentation::{AstCounter, add_ast_counter};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::syntax_errors::expression_position::c_family_operator_mistake_near;
use crate::compiler_frontend::type_coercion::parse_context::{
    CastTargetContext, ExpectedType, is_numeric_literal_destination_type_id,
};

use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::utilities::token_scan::{
    DelimiterBoundary, NestingDepth, innermost_unclosed_opener,
};

// WHAT: shared expression parser entry with configurable trailing-newline behavior.
// WHY: callers parsing comma-separated lists outside parentheses (for example
//      fallback/return lists) must preserve line boundaries between statements.
pub(crate) fn create_expression_with_trailing_newline_policy(
    input: ExpressionParseInput<'_, '_, '_>,
) -> Result<OwnedExpr, ExpressionParseError> {
    match create_parsed_expression(input, false)? {
        ParsedStatementExpression::Value(value) => Ok(value),
        ParsedStatementExpression::NeverCall(never_call) => {
            Err(never_call.used_as_value_diagnostic().into())
        }
    }
}

/// One statement-position expression: a value, or a terminating Never call.
///
/// WHAT: separates the two legal statement outcomes before evaluation.
/// WHY: a Never call has no value and must never enter the expression store. Only the statement
///      owner may lift it into `NodeKind::NeverCall`; every value owner rejects it at evaluation.
pub(crate) enum ParsedStatementExpression {
    Value(OwnedExpr),
    NeverCall(Box<crate::compiler_frontend::ast::statements::never_call::NeverCall>),
}

/// Parse one statement-position expression with the standalone Never-call rule.
///
/// WHAT: collects the authored fragment and accepts exactly one resolved Never call as a
///       terminating statement; every other fragment follows the ordinary value pipeline.
/// WHY: statement position is the only context where a Never call is legal, so the acceptance
///      decision belongs at this entry rather than inside the shared value evaluator.
pub(crate) fn create_statement_expression(
    input: ExpressionParseInput<'_, '_, '_>,
) -> Result<ParsedStatementExpression, ExpressionParseError> {
    create_parsed_expression(input, true)
}

/// Parses one expression fragment and finishes it as a value or a statement Never call.
///
/// WHAT: the one body behind both expression entries. `statement_position` enables the
///       standalone Never-call outcome and closes its operands' typed-error boundary.
/// WHY: the value and statement entries share fragment collection, numeric deferral, the
///      trailing-newline policy and the pending typed-error re-dispatch. A second copy would
///      silently diverge whenever an input field or parser flag is added.
fn create_parsed_expression(
    mut input: ExpressionParseInput<'_, '_, '_>,
    statement_position: bool,
) -> Result<ParsedStatementExpression, ExpressionParseError> {
    if !input.scope_context.defer_typed_error_validation {
        let deferred_context = input
            .scope_context
            .new_pending_typed_error_expression_context();
        let deferred_input = pending_typed_error_input(&mut input, &deferred_context);
        return match create_parsed_expression(deferred_input, statement_position)? {
            ParsedStatementExpression::Value(expression) => {
                let expression = finish_expression_calls(&mut input, expression)?;
                validate_completed_typed_errors(input.expression_builder.view_owned(expression)?)?;
                Ok(ParsedStatementExpression::Value(expression))
            }
            ParsedStatementExpression::NeverCall(mut never_call) => {
                never_call.complete_operand_calls(
                    input.scope_context,
                    input.type_interner.environment(),
                    input.expression_builder,
                    input.const_values,
                    input.string_table,
                    input.path_fork,
                )?;
                never_call.validate_typed_errors(input.expression_builder)?;
                Ok(ParsedStatementExpression::NeverCall(never_call))
            }
        };
    }

    // Keep the authored terminator until recovery has selected its expression.
    let skip_trailing_newlines = input.trailing_policy.skip_trailing_newlines;
    if let Some(expression) = resume_expression_catch(&mut input)? {
        if skip_trailing_newlines {
            input.token_stream.skip_newlines();
        }
        return Ok(ParsedStatementExpression::Value(expression));
    }
    input.trailing_policy.skip_trailing_newlines = false;
    let mut nodes = match collect_expression_fragment(&mut input)? {
        ExpressionFragment::Value(value) => {
            if skip_trailing_newlines {
                input.token_stream.skip_newlines();
            }
            return Ok(ParsedStatementExpression::Value(value));
        }
        ExpressionFragment::Nodes(nodes) => nodes,
    };

    if statement_position && matches!(nodes.as_slice(), [ExpressionRpnItem::NeverCall(_)]) {
        let Some(ExpressionRpnItem::NeverCall(never_call)) = nodes.pop() else {
            unreachable!("the fragment is exactly one Never call");
        };
        if skip_trailing_newlines {
            input.token_stream.skip_newlines();
        }
        return Ok(ParsedStatementExpression::NeverCall(never_call));
    }

    finish_collected_fragment(input, nodes, skip_trailing_newlines)
        .map(ParsedStatementExpression::Value)
}

fn resume_expression_catch(
    input: &mut ExpressionParseInput<'_, '_, '_>,
) -> Result<Option<OwnedExpr>, ExpressionParseError> {
    if let Some(DirectiveFrame::RetainedCatchExpression(frame)) = input
        .scope_context
        .directive_frame_if(|frame| matches!(frame, DirectiveFrame::RetainedCatchExpression(_)))
    {
        input.token_stream.set_position(frame.position)?;
        let deferral = finish_retained_fragment_catch(input, *frame)?;
        return Err(ExpressionParseError::NumericDeferral(Box::new(deferral)));
    }

    resume_catch_expression(
        input.token_stream,
        input.scope_context,
        input.type_interner,
        input.expression_builder,
        input.const_values,
        input.string_table,
        input.path_fork,
    )
}

/// Only the enclosing ordinary expression knows all its mandatory operands.
/// Scheduled declarations, discarded payloads and interpreted bodies have
/// independent owners for selecting calls.
fn finish_expression_calls(
    input: &mut ExpressionParseInput<'_, '_, '_>,
    expression: OwnedExpr,
) -> Result<OwnedExpr, ExpressionParseError> {
    let context = input.scope_context;
    if !context.completes_calls_eagerly() || context.stages_expression_calls() {
        return Ok(expression);
    }
    Ok(complete_required_const_calls(
        context,
        expression,
        input.type_interner.environment(),
        input.expression_builder,
        input.const_values,
        input.string_table,
        input.path_fork,
    )?)
}

/// Reborrows one expression entry's resources under the pending typed-error context.
///
/// WHAT: builds the deferred input and carries every parser flag across the re-dispatch.
/// WHY: all expression entries need the same reborrow; copying it per entry lets a newly added
///      input field silently diverge.
fn pending_typed_error_input<'a, 'env, 'tokens>(
    input: &'a mut ExpressionParseInput<'_, 'env, 'tokens>,
    deferred_context: &'a ScopeContext,
) -> ExpressionParseInput<'a, 'env, 'tokens> {
    let mut deferred_input = ExpressionParseInput::new(
        ExpressionParseResources {
            token_stream: &mut *input.token_stream,
            scope_context: deferred_context,
            type_interner: &mut *input.type_interner,
            expression_builder: &mut *input.expression_builder,
            const_values: &mut *input.const_values,
            expected_type: &mut *input.expected_type,
            cast_target_context: &mut *input.cast_target_context,
            value_mode: input.value_mode,
            string_table: &mut *input.string_table,
            path_fork: &mut *input.path_fork,
        },
        input.trailing_policy,
    );
    deferred_input.construction_receiver = input.construction_receiver;
    deferred_input.generic_call_receiver = input.generic_call_receiver;
    deferred_input.ordered_literal_receiver = input.ordered_literal_receiver;
    deferred_input.head_construction = input.head_construction;
    deferred_input.structural_insert = input.structural_insert;
    deferred_input.stop_at_named_entry = input.stop_at_named_entry;
    deferred_input.stop_at_adjacent_operand = input.stop_at_adjacent_operand;
    deferred_input.stored_template_use = input.stored_template_use;
    deferred_input.numeric_deferral_owner = input.numeric_deferral_owner;
    deferred_input.numeric_retention = input.numeric_retention;
    deferred_input.mismatch_context = input.mismatch_context;
    deferred_input
}

fn finish_collected_fragment(
    mut input: ExpressionParseInput<'_, '_, '_>,
    nodes: Vec<ExpressionRpnItem>,
    skip_trailing_newlines: bool,
) -> Result<OwnedExpr, ExpressionParseError> {
    // A fragment containing origins that only body completion can resolve is retained instead of
    // evaluated. The position's own receiving context travels with it so completion evaluates the
    // exact authored syntax at the resolved destination. An eligible origin boundary additionally
    // retains literal-only recipes, which a later exact receiver may still type.
    use crate::compiler_frontend::ast::numeric_construction::{
        NumericFamily, item_is_literal_recipe_shape, items_contain_pending,
        items_contain_unresolvable_numeric, raw_fragment_result_is_independently_fixed,
    };
    let retained = match input.numeric_retention {
        NumericFragmentRetention::ConstantElement => {
            // A comparison stops numeric context. A raw whole division can still
            // receive a sibling's type unless `//` needs integer operands.
            if nodes.iter().all(item_is_literal_recipe_shape)
                && raw_fragment_result_is_independently_fixed(
                    &nodes,
                    NumericFamily::of_items(&nodes),
                )
            {
                if nodes.iter().any(|item| {
                    matches!(
                        item,
                        ExpressionRpnItem::Operator {
                            operator: super::expression_kind::Operator::IntDivide,
                            ..
                        }
                    )
                }) {
                    *input.expected_type = ExpectedType::Infer;
                    false
                } else {
                    matches!(input.expected_type, ExpectedType::Infer)
                        && !raw_fragment_result_is_independently_fixed(
                            &nodes,
                            NumericFamily::Decimal,
                        )
                }
            } else if matches!(input.expected_type, ExpectedType::Infer) {
                items_contain_pending(&nodes)
            } else {
                items_contain_unresolvable_numeric(&nodes)
            }
        }
        NumericFragmentRetention::UnresolvedOnly | NumericFragmentRetention::InferredConstant => {
            items_contain_unresolvable_numeric(&nodes)
        }
        NumericFragmentRetention::LiteralRecipe => {
            items_contain_unresolvable_numeric(&nodes)
                || nodes.iter().all(item_is_literal_recipe_shape) && items_contain_pending(&nodes)
        }
        NumericFragmentRetention::AllPending => items_contain_pending(&nodes),
    };
    if retained {
        // A direct use of one pending origin at an exact receiving boundary is that origin's
        // receiving constraint. A mention inside a computation is not: the boundary reaches only
        // the literal leaves, and the named operands stay forward-only.
        register_retained_fragment_witness(&input, &nodes)?;
        // An authored `catch` protects the fragment's whole value. The value does not exist where
        // the catch is authored, so the handler travels with the fragment and the body root
        // rebuilds the pair through the owning catch constructor.
        if input.token_stream.current_tag() == TokenTag::CATCH {
            let deferral = retain_pending_fragment_catch(&mut input, nodes)?;
            return Err(ExpressionParseError::NumericDeferral(Box::new(deferral)));
        }
        let suffix = consume_deferred_expression_suffix(input.token_stream)?;
        let span = extract_expression_span(input.expression_builder, &nodes)?;
        return Err(ExpressionParseError::NumericDeferral(Box::new(
            NumericDeferral {
                items: nodes,
                expected: *input.expected_type,
                value_mode: input.value_mode.to_owned(),
                span,
                suffix,
                complete_fragment: input.numeric_deferral_owner,
            },
        )));
    }

    let expression = evaluate_expression(
        input.scope_context,
        nodes,
        input.type_interner,
        input.expression_builder,
        input.const_values,
        input.expected_type,
        input.mismatch_context,
        input.value_mode,
        input.string_table,
        input.path_fork,
    )?;

    let expression = complete_pending_expression(
        input.token_stream,
        input.scope_context,
        input.type_interner,
        input.expression_builder,
        input.const_values,
        expression,
        input.trailing_policy.allow_boundary_catch,
        input.string_table,
        input.path_fork,
    )?;

    if skip_trailing_newlines {
        input.token_stream.skip_newlines();
    }
    Ok(expression)
}

/// One already parsed prefix handed back into the shared expression parser.
///
/// WHAT: a completed subject contributes its retained ID, while a numeric-dependent subject
///       contributes its ordered transient fragment exactly as authored.
/// WHY: a tentative predicate must not be reparsed or discarded. A retained fragment's numeric
///      origins, forward-producer tickets and generic requests stay issued once, and its receiving
///      context travels with it into the resumed condition.
pub(crate) enum ExpressionParseSeed {
    /// A committed value reused by its identity, without rewalking the tokens that built it.
    Completed(OwnedExpr),
    /// A numeric-dependent fragment resumed before its body-root selection.
    Fragment(DeferredNumericExpression),
}

/// Parse the entire suffix window after an already parsed subject. A seeded predicate retains
/// the same whole-window contract as an unseeded one; an unrelated token before the delimiter
/// cannot be discarded just because the subject already produced a value.
pub(crate) fn create_complete_expression_until_with_seed(
    input: ExpressionParseInput<'_, '_, '_>,
    stop_tokens: &[TokenTag],
    seed: ExpressionParseSeed,
) -> Result<OwnedExpr, ExpressionParseError> {
    let (seed_items, seed_expected, seed_value_mode) = match seed {
        ExpressionParseSeed::Completed(id) => {
            input.expression_builder.view_owned(id)?;
            (vec![ExpressionRpnItem::Operand(id.id())], None, None)
        }
        ExpressionParseSeed::Fragment(fragment) => {
            let DeferredNumericExpression {
                items,
                expected,
                value_mode,
                ..
            } = fragment;
            (items, Some(expected), Some(value_mode))
        }
    };
    if let Some(expected) = seed_expected {
        *input.expected_type = expected;
    }
    // The scrutinee and its resumed condition share one value mode (both parse under
    // `ImmutableOwned`); the seed carries it so a future divergence fails loudly here.
    if let Some(mode) = seed_value_mode {
        debug_assert_eq!(
            *input.value_mode, mode,
            "seeded resume value mode must match caller"
        );
    }
    create_expression_until_with_seeded_items(input, stop_tokens, seed_items)
}

/// The authored spellings of every token that may end a bounded expression window.
///
/// WHAT: joins each stop tag's stable tokenizer spelling into the expected-delimiter fact.
/// WHY: that fact is user-facing text. The tokenizer schema owns token spellings, so a tag's
///      Debug form (`TokenTag(N)`) must never reach a diagnostic. The EOF renderer quotes the
///      joined text, so the schema's inline-prose backticks are removed here.
fn stop_token_spellings(stop_tokens: &[TokenTag]) -> String {
    stop_tokens
        .iter()
        .map(|tag| tag.descriptor().text().trim_matches('`'))
        .collect::<Vec<_>>()
        .join(", ")
}

fn create_expression_until_with_seeded_items(
    mut input: ExpressionParseInput<'_, '_, '_>,
    stop_tokens: &[TokenTag],
    seed_items: Vec<ExpressionRpnItem>,
) -> Result<OwnedExpr, ExpressionParseError> {
    if !input.scope_context.defer_typed_error_validation {
        let deferred_context = input
            .scope_context
            .new_pending_typed_error_expression_context();
        let deferred_input = pending_typed_error_input(&mut input, &deferred_context);
        let expression = create_expression_until_with_seeded_items_inner(
            deferred_input,
            stop_tokens,
            seed_items,
        )?;
        let expression = finish_expression_calls(&mut input, expression)?;
        validate_completed_typed_errors(input.expression_builder.view_owned(expression)?)?;
        return Ok(expression);
    }
    create_expression_until_with_seeded_items_inner(input, stop_tokens, seed_items)
}

fn create_expression_until_with_seeded_items_inner(
    input: ExpressionParseInput<'_, '_, '_>,
    stop_tokens: &[TokenTag],
    seed_items: Vec<ExpressionRpnItem>,
) -> Result<OwnedExpr, ExpressionParseError> {
    // Empty stop list keeps the unbounded trailing policy with the seed prefix.
    if stop_tokens.is_empty() {
        let skip_trailing_newlines = input.trailing_policy.skip_trailing_newlines;
        let mut input = input;
        input.trailing_policy.skip_trailing_newlines = false;
        let mut collected = seed_items;
        collect_expression_fragment_into(&mut input, &mut collected)?;
        return finish_collected_fragment(input, collected, skip_trailing_newlines);
    }
    // Reuse the bounded window scan: locate the stop token, narrow the cursor, collect the
    // remainder onto the seed, then restore the cursor onto the stop token.
    let start_index = input.token_stream.position();
    let mut depth = NestingDepth::default();
    while !input.token_stream.is_at_end() {
        let tag = input.token_stream.current_tag();
        if depth.is_top_level() && stop_tokens.contains(&tag) {
            break;
        }
        if tag == TokenTag::TEMPLATE_HEAD && input.token_stream.skip_current_bracket()? {
            continue;
        }
        depth.step_tag(tag);
        if tag == TokenTag::EOF {
            break;
        }
        input.token_stream.advance();
    }
    let end_index = input.token_stream.position();
    let end_tag =
        (end_index < input.token_stream.length()).then(|| input.token_stream.current_tag());
    let end_span = input.token_stream.span_at(end_index);
    input
        .token_stream
        .set_position(start_index)
        .expect("seeded expression boundary resume stays inside the active parser view");
    if end_index >= input.token_stream.length() {
        let expected_delimiter = input
            .string_table
            .intern(&stop_token_spellings(stop_tokens));
        return Err(token_lexical::unexpected_end_of_file(
            Some(expected_delimiter),
            Some(input.token_stream.current_span()),
        )
        .into());
    }
    let Some(end_tag) = end_tag else {
        let expected_delimiter = input
            .string_table
            .intern(&stop_token_spellings(stop_tokens));
        return Err(token_lexical::unexpected_end_of_file(
            Some(expected_delimiter),
            Some(input.token_stream.current_span()),
        )
        .into());
    };
    if !stop_tokens.contains(&end_tag) {
        return Err(token_lexical::unexpected_token_from_tag(
            DiagnosticToken::from_static_tag(end_tag),
            end_span,
        )
        .into());
    }
    let previous_limit = input.token_stream.set_limit(end_index)?;
    let mut inner_input = ExpressionParseInput::new(
        ExpressionParseResources {
            token_stream: input.token_stream,
            scope_context: input.scope_context,
            type_interner: input.type_interner,
            expression_builder: input.expression_builder,
            const_values: input.const_values,
            expected_type: input.expected_type,
            cast_target_context: input.cast_target_context,
            value_mode: input.value_mode,
            string_table: input.string_table,
            path_fork: input.path_fork,
        },
        ExpressionTrailingPolicy {
            consume_closing_parenthesis: false,
            skip_trailing_newlines: false,
            allow_boundary_catch: input.trailing_policy.allow_boundary_catch,
            allow_expected_result_evidence: input.trailing_policy.allow_expected_result_evidence,
        },
    );
    inner_input.numeric_deferral_owner = input.numeric_deferral_owner;
    inner_input.numeric_retention = input.numeric_retention;
    inner_input.stop_at_named_entry = input.stop_at_named_entry;
    inner_input.generic_call_receiver = input.generic_call_receiver;
    inner_input.ordered_literal_receiver = input.ordered_literal_receiver;
    inner_input.stop_at_adjacent_operand = input.stop_at_adjacent_operand;
    let mut collected = seed_items;
    let result = match collect_expression_fragment_into(&mut inner_input, &mut collected) {
        Ok(Some(value)) => Ok(value),
        Ok(None) => finish_collected_fragment(inner_input, collected, true),
        Err(error) => Err(error),
    };
    finish_bounded_window(
        input.token_stream,
        input.string_table,
        previous_limit,
        end_index,
        WindowCompletion::RequireWholeWindow,
        result,
    )
}

/// Register a retained fragment's exact receiving constraint on the origin it uses directly.
///
/// A selected slot can still be waiting for its member width. A spread
/// supplies an entire sequence, not a direct use of its scalar member.
/// WHY: a direct use constrains its origin before body-root defaults run, and a computed fragment
///      never constrains its operands backwards.
fn register_retained_fragment_witness(
    input: &ExpressionParseInput<'_, '_, '_>,
    nodes: &[ExpressionRpnItem],
) -> ConstructionResult<()> {
    if let Some(
        OrderedLiteralContext::PendingMember(member) | OrderedLiteralContext::PendingScalar(member),
    ) = input.ordered_literal_receiver
        && input.stored_template_use != StoredTemplateUse::SPREAD
        && let Some(reference) = single_direct_pending_reference(nodes)
    {
        input
            .scope_context
            .numeric_state_mut()
            .defer_template_entry_reference(member, reference);
    }
    let Some(expected_type_id) = input.expected_type.literal_destination_type_id() else {
        return Ok(());
    };
    register_direct_receiver_witness(
        input.scope_context,
        input.type_interner.environment(),
        input.expression_builder,
        nodes,
        expected_type_id,
        false,
    )
}

/// Register the exact receiver a retained fragment's origin receives.
///
/// WHAT: a fragment that is exactly one pending binding reference registers its receiver on that
///       binding, through its known shape or its scalar class. A fragment that is exactly one
///       retained literal registers its receiver through the literal's known shape. A fragment that
///       is exactly one retained operand with a known result shape (a projection, a field, a method
///       result, or a catch-protected value) registers through that shape. A numeric receiver
///       registers only through a numeric origin shape. Any other fragment, including named
///       arithmetic, registers nothing.
/// WHY: a receiving boundary is the single static type source for its origin's numeric leaves, so
///      it must register before body-root defaults. `include_unhandled_success` says whether the
///      operand's unhandled fallible step contributes its success shape. A call argument sets it,
///      because its carrier leaves through the call's own error lane. This selects success metadata
///      only; ordinary typed validation still owns the legality of the unhandled carrier.
pub(crate) fn register_direct_receiver_witness(
    scope_context: &ScopeContext,
    environment: &TypeEnvironment,
    expression_builder: &AstExpressionBuilder,
    items: &[ExpressionRpnItem],
    receiver_type_id: TypeId,
    include_unhandled_success: bool,
) -> ConstructionResult<()> {
    if let Some(reference) = single_direct_pending_reference(items) {
        let mut state = scope_context.numeric_state_mut();
        register_direct_reference_witness(&mut state, environment, &reference, receiver_type_id);
        return Ok(());
    }
    // The operand shape is derived before the state borrow: a concrete result interns into that
    // state, so deriving it while the borrow is held would double-borrow.
    let shape = match retained_known_shape(items) {
        Some(shape) => Some(shape),
        None => receiver_operand_shape(
            scope_context,
            environment,
            expression_builder,
            items,
            receiver_type_id,
            include_unhandled_success,
        )?,
    };
    if let Some(shape) = shape {
        let span = match items.first() {
            Some(item) => item.source_span(expression_builder)?,
            None => None,
        };
        let mut state = scope_context.numeric_state_mut();
        register_shape_witness(&mut state, environment, shape, receiver_type_id, span);
    }
    Ok(())
}

/// The operand shape a retained single-operand fragment constrains its receiver through.
///
/// WHAT: only a single operand with a known result shape qualifies. A non-numeric receiver takes
///       any such shape; a numeric receiver takes only a numeric origin shape, which names its
///       origin class and never a concrete result.
/// WHY: operand shapes constrain aggregate receivers, and a numeric origin's class is the only
///      shape a scalar destination can use. The scalar leaves of a computed operand stay
///      forward-only.
pub(crate) fn receiver_operand_shape(
    scope_context: &ScopeContext,
    environment: &TypeEnvironment,
    expression_builder: &AstExpressionBuilder,
    items: &[ExpressionRpnItem],
    receiver_type_id: TypeId,
    include_unhandled_success: bool,
) -> ConstructionResult<Option<KnownShapeId>> {
    let Some(item) = single_operand(items) else {
        return Ok(None);
    };
    if is_numeric_literal_destination_type_id(receiver_type_id, environment) {
        return Ok(retained_operand_numeric_origin_shape(
            item,
            scope_context,
            environment,
            receiver_type_id,
            include_unhandled_success,
            expression_builder,
        ));
    }
    retained_operand_result_shape(
        item,
        scope_context,
        environment,
        include_unhandled_success,
        expression_builder,
    )
}

/// Retain one deferred fragment whose authored `catch` suffix protects its whole value.
///
/// WHAT: parses the handler through the shared fallible-handling suffix entry, pairs it with the
///       fragment as the protected value, and raises the deferral whose single item is the catch
///       attachment rebuilt at the body root.
/// WHY: the first typed producer in evaluation order supplies the handler binding.
///      If that producer is waiting for its success receiver, its error shape
///      lets the handler retain reads without guessing the binding's type.
fn retain_pending_fragment_catch(
    input: &mut ExpressionParseInput<'_, '_, '_>,
    items: Vec<ExpressionRpnItem>,
) -> Result<NumericDeferral, ExpressionParseError> {
    let catch_span = Some(input.token_stream.current_span());
    let fragment_span = extract_expression_span(input.expression_builder, &items)?;
    let RetainedFailures {
        first,
        conflicting,
        postfix,
        members,
    } = fragment_typed_error_summary(input.expression_builder, &items)?;
    // A validated exit wins before handler typing; an unresolved suffix must first
    // validate its operand during completion.
    match postfix {
        Some(RetainedPostfix::Validated(span)) => {
            return Err(choices_control_flow::invalid_fallible_handling(
                InvalidFallibleHandlingReason::ExplicitPropagationCatchConflict,
                span,
            )
            .into());
        }
        Some(RetainedPostfix::Ready(expression)) => {
            if let Some(diagnostic) = explicit_propagation_catch_diagnostic(
                input.expression_builder.view(expression)?,
                &input.scope_context.template_ir_store.borrow(),
                &*input.expression_builder,
            )? {
                return Err(diagnostic.into());
            }
        }
        Some(RetainedPostfix::Pending) | None => {}
    }
    if postfix.is_none()
        && members.is_none()
        && let (Some(TypedErrorFact::Completed(first)), Some(TypedErrorFact::Completed(second))) =
            (first, conflicting)
    {
        return Err(incompatible_catch_producers(first, second, catch_span).into());
    }
    let mut fragment_success = fragment_success_contract(&items, input.scope_context);
    let late_error = if let Some(members) = members {
        let mut state = input.scope_context.numeric_state_mut();
        let shape = state.intern_shape(KnownShape::WaitingError)?;
        // Register at the catch boundary, between the protected producers and their handler.
        // Exact typed errors can then reach the handler's member parameters before defaults.
        if conflicting.is_none() && postfix.is_none() {
            state.defer_capture_preflight(CapturePreflight::Catch {
                shape,
                members,
                first,
            });
        }
        Some(shape)
    } else {
        None
    };
    let error_return = late_error.map(GenericErrorReturn::Retained).or_else(|| {
        first.map(|fact| match fact {
            TypedErrorFact::Completed(producer) => {
                GenericErrorReturn::Concrete(producer.error_type_id)
            }
            TypedErrorFact::Pending { error_return, .. } => {
                GenericErrorReturn::Retained(error_return)
            }
        })
    });
    if matches!(fragment_success, FragmentSuccess::Unresolved)
        && let Some(shape) = retained_known_shape(&items)
    {
        let mut state = input.scope_context.numeric_state_mut();
        if let Some(type_id) = exact_shape_type(
            &mut state,
            input.type_interner.environment_mut_for_derived_types(),
            shape,
        )? {
            fragment_success = FragmentSuccess::Single(type_id);
        }
    }
    let fragment = RetainedCatchExpressionFrame {
        position: input.token_stream.position(),
        items,
        expected: *input.expected_type,
        fragment_success,
        error_return,
        late_error,
        fragment_span,
        catch_span,
    };
    finish_retained_fragment_catch(input, fragment)
}

/// The pending protected fragment keeps its authored syntax and receiving evidence while
/// its catch body waits for a mandatory declaration.
pub(crate) struct RetainedCatchExpressionFrame {
    position: usize,
    items: Vec<ExpressionRpnItem>,
    expected: ExpectedType,
    fragment_success: FragmentSuccess,
    error_return: Option<GenericErrorReturn>,
    late_error: Option<KnownShapeId>,
    fragment_span: Option<SourceSpan>,
    catch_span: Option<SourceSpan>,
}

fn finish_retained_fragment_catch(
    input: &mut ExpressionParseInput<'_, '_, '_>,
    frame: RetainedCatchExpressionFrame,
) -> Result<NumericDeferral, ExpressionParseError> {
    let expected = frame.expected;
    let fragment_span = frame.fragment_span;
    let catch_span = frame.catch_span;
    // An authored destination is the protected value's exact type, so it is the immediate receiving
    // type of the handler's single slot. It applies to a fragment with no resolved contract and to a
    // single-slot generic call whose arity is fixed while its slot types resolve at completion; a
    // later consumer of the value never supplies it.
    let destination_type_id = match &frame.fragment_success {
        FragmentSuccess::Unresolved | FragmentSuccess::Pending { slot_count: 1 } => {
            expected.literal_destination_type_id()
        }
        _ => None,
    };
    let success_contract = match destination_type_id.as_ref() {
        Some(type_id) => FallibleSuccessContract::Known(std::slice::from_ref(type_id)),
        None => frame.fragment_success.contract(),
    };
    // The authored catch is recovery for the assignment (or mutation) whose right-hand side this
    // fragment belongs to: the ordinary `catch` entry activates the pending target names before
    // parsing the handler, so the retained suffix entry must see the same context or a read of the
    // target inside the recovery is accepted instead of rejected.
    let catch_context = input
        .scope_context
        .activate_pending_catch_assignment_targets();
    let policy = catch_context.numeric_policy.get();
    let _policy = frame.late_error.map(|_| {
        catch_context.enter_numeric_policy(NumericPolicy {
            pending_catch: true,
            ..policy
        })
    });
    let suffix = parse_fragment_handling_suffix(
        input.token_stream,
        &catch_context,
        input.type_interner,
        input.expression_builder,
        input.const_values,
        success_contract,
        frame.error_return,
        true,
        true,
        fragment_span.or(catch_span),
        input.trailing_policy.allow_boundary_catch,
        None,
        input.string_table,
        input.path_fork,
    );
    let suffix = match suffix {
        Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
            wait.frames
                .push(DirectiveFrame::RetainedCatchExpression(Box::new(frame)));
            return Err(ExpressionParseError::DirectiveOperand(wait));
        }
        result => result?,
    };
    let Some(suffix) = suffix else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "a retained fragment's authored `catch` suffix was classified as absent",
        )
        .into());
    };
    let protected_shape = raw_protected_result_shape(
        &frame.items,
        expected,
        input.scope_context,
        input.type_interner.environment_mut_for_derived_types(),
        input.expression_builder,
    )?;
    let handled = deferred_numeric_expression(
        frame.items,
        expected,
        input.value_mode.to_owned(),
        fragment_span,
        DeferredExpressionSuffix::None,
    );
    let Some(mut payload) =
        retain_pending_catch_handler(handled, protected_shape, suffix, catch_span)
    else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "a parsed `catch` suffix was classified as postfix propagation",
        )
        .into());
    };
    payload.late_error = frame.late_error;
    // The protected value's catch fallbacks join its numeric shape now, before body-root resolution
    // defaults the origins they share: a raw literal's class, or a retained generic call's result
    // slots.
    constrain_protected_by_fallbacks(
        &payload,
        &mut input.scope_context.numeric_state_mut(),
        input.type_interner.environment(),
        input.expression_builder,
        input.const_values,
    );
    Ok(NumericDeferral {
        items: vec![ExpressionRpnItem::PendingNumericExpression {
            expression: Box::new(DeferredExpression::CatchHandler(Box::new(payload))),
            span: catch_span,
        }],
        expected,
        value_mode: input.value_mode.to_owned(),
        span: fragment_span.or(catch_span),
        suffix: DeferredExpressionSuffix::None,
        complete_fragment: input.numeric_deferral_owner,
    })
}

/// The authored handling of a retained call, separate from its arguments' failures.
fn call_handling(call: &DeferredCall) -> Option<DeferredCallHandling> {
    match call {
        DeferredCall::Source(call) => Some(call.authored_handling),
        DeferredCall::Receiver(call) => Some(call.authored_handling),
        DeferredCall::External(call) => Some(call.authored_handling),
        DeferredCall::Generic(call) => Some(call.authored_handling),
        DeferredCall::Custom(_) => None,
    }
}

/// The owned success contract of a retained fragment, read back through `contract` for the
/// suffix parse.
enum FragmentSuccess {
    Known(Vec<TypeId>),
    /// One concrete success slot, kept inline.
    Single(TypeId),
    /// A generic call whose slot types all resolve at completion, at its declared arity.
    Pending {
        slot_count: usize,
    },
    /// Per-slot types of a generic call with concrete and unresolved slots: `Some` for a concrete
    /// declared slot and `None` for a slot whose type resolves at completion. Never all `Some`
    /// (`Known`) or all `None` (`Pending`).
    Partial(Vec<Option<TypeId>>),
    Unresolved,
}

impl FragmentSuccess {
    fn contract(&self) -> FallibleSuccessContract<'_> {
        match self {
            Self::Known(types) => FallibleSuccessContract::Known(types.as_slice()),
            Self::Single(type_id) => FallibleSuccessContract::Known(std::slice::from_ref(type_id)),
            Self::Pending { slot_count } => FallibleSuccessContract::Pending {
                slot_count: *slot_count,
            },
            Self::Partial(slots) => FallibleSuccessContract::Partial(slots.as_slice()),
            Self::Unresolved => FallibleSuccessContract::Unresolved,
        }
    }
}

/// The success contract the shared handler parser needs for one retained fragment.
///
/// WHAT: when the fragment is exactly one retained terminal call (groups transparent), that
///       call's own signature supplies the success contract: `Known` for a concrete signature
///       (possibly empty for zero success slots). A generic call classifies its slots: `Known` once
///       all are concrete, `Pending` while all resolve at completion, `Partial` when some are
///       concrete. A chained method call is a
///       call too, once its operand and suffix are valid. Any other retained fragment has no
///       resolved contract yet (`Unresolved`, never zero success values).
/// WHY: the fragment is still infix at this boundary, so its result slots only exist after
///      evaluation; a trailing-operand read would give `f(pending) + 10` an empty contract and
///      `1 / f(pending)` the call's I32 instead of the fragment's F64 result. Success arity is
///      independent of the typed error, so an error-free `pair(1 + 2)` keeps its declared slots.
fn fragment_success_contract(
    items: &[ExpressionRpnItem],
    scope_context: &ScopeContext,
) -> FragmentSuccess {
    match single_operand(items) {
        Some(item) => match retained_terminal_call(item) {
            Some(terminal) => terminal_call_success(terminal, scope_context),
            None => FragmentSuccess::Unresolved,
        },
        None => FragmentSuccess::Unresolved,
    }
}

/// The success contract of one retained terminal call, from its resolved or declared facts.
///
/// WHAT: a concrete signature gives its slot types, a declared-empty call is known to be empty, and
///       a generic call reads each declared slot whose type is already concrete, leaving the rest
///       unknown until completion.
/// WHY: a generic call's success slots resolve at completion, but a concrete declared slot of
///      the same signature is already a fixed receiving type. Reading only those concrete facts
///      keeps the arity and the concrete slots without resolving any generic parameter early.
fn terminal_call_success(
    call: RetainedTerminalCall<'_>,
    scope_context: &ScopeContext,
) -> FragmentSuccess {
    // A Never call declares no receiving contract. Its value-position use is rejected by the
    // completed expression owner, so this site must not fabricate a zero-slot contract for it.
    if call.is_never() {
        return FragmentSuccess::Unresolved;
    }
    if let Some(types) = call.success_types() {
        return match types {
            [type_id] => FragmentSuccess::Single(*type_id),
            types => FragmentSuccess::Known(types.to_vec()),
        };
    }
    match call.generic_success_slots(scope_context) {
        GenericSuccessSlots::Single(type_id) => FragmentSuccess::Single(type_id),
        GenericSuccessSlots::Concrete(types) => FragmentSuccess::Known(types),
        GenericSuccessSlots::Unknown(slot_count) => FragmentSuccess::Pending { slot_count },
        GenericSuccessSlots::Mixed(slots) => FragmentSuccess::Partial(slots),
    }
}

/// The first and first-disagreeing typed producers of one retained fragment.
///
/// WHAT: typed producers follow evaluation order (arguments before the call).
///       Postfix exits follow enclosing-expression order instead.
///       A numeric-dependent producer is `Pending` with its error shape.
/// WHY: a deferred call argument stores this summary when it registers as a forward producer, so
///      its enclosing call replays the summary without the fragment's items.
pub(crate) fn fragment_typed_error_summary(
    expression_builder: &AstExpressionBuilder,
    items: &[ExpressionRpnItem],
) -> Result<RetainedFailures, InfrastructureFailure> {
    typed_error_summary_from_operands(expression_builder, |visit| visit(items))
}

pub(crate) fn typed_error_summary_from_operands(
    expression_builder: &AstExpressionBuilder,
    walk: impl FnOnce(
        &mut dyn FnMut(&[ExpressionRpnItem]) -> Result<(), InfrastructureFailure>,
    ) -> Result<(), InfrastructureFailure>,
) -> Result<RetainedFailures, InfrastructureFailure> {
    /// Two producers share one error only when both are concrete and equal, or both retain the
    /// same shape. Any other pair stays a disagreement: a pending producer's type is not known
    /// until its shape completes, and the completion owner decides whether it really conflicts.
    fn known_same_error(left: TypedErrorFact, right: TypedErrorFact) -> bool {
        match (left, right) {
            (TypedErrorFact::Completed(left), TypedErrorFact::Completed(right)) => {
                left.error_type_id == right.error_type_id
            }
            (
                TypedErrorFact::Pending {
                    error_return: left, ..
                },
                TypedErrorFact::Pending {
                    error_return: right,
                    ..
                },
            ) => left == right,
            _ => false,
        }
    }

    fn record(fact: TypedErrorFact, failures: &mut RetainedFailures) {
        match failures.first {
            None => failures.first = Some(fact),
            Some(existing)
                if !known_same_error(existing, fact) && failures.conflicting.is_none() =>
            {
                failures.conflicting = Some(fact);
            }
            _ => {}
        }
    }

    fn merge(failures: &mut RetainedFailures, other: &RetainedFailures) {
        if let Some(incoming) = &other.members {
            match failures.members.as_mut() {
                Some(members) => std::rc::Rc::make_mut(members).extend(incoming.iter().cloned()),
                None => failures.members = Some(incoming.clone()),
            }
        }
        if failures.postfix.is_none() || matches!(other.postfix, Some(RetainedPostfix::Pending)) {
            failures.postfix = other.postfix;
        }
        for fact in [other.first, other.conflicting].into_iter().flatten() {
            record(fact, failures);
        }
    }

    fn record_handling(
        handling: DeferredCallHandling,
        error_return: Option<GenericErrorReturn>,
        precedes_inner_exit: bool,
        failures: &mut RetainedFailures,
    ) {
        if let DeferredCallHandling::Propagate { span } = handling {
            if matches!(error_return, Some(GenericErrorReturn::Retained(_))) {
                failures.postfix = Some(RetainedPostfix::Pending);
            } else if precedes_inner_exit
                && !matches!(failures.postfix, Some(RetainedPostfix::Pending))
            {
                failures.postfix = Some(RetainedPostfix::Validated(span));
            }
        }
    }

    /// Merge one already-built expression's pending producers; a handled child contributes none.
    fn collect_facts(facts: &ExpressionFailureFacts, failures: &mut RetainedFailures) {
        if facts.disposition != FailureDisposition::Pending {
            return;
        }
        if let Some(producer) = facts.summary.first_typed {
            record(TypedErrorFact::Completed(producer), failures);
        }
        if let Some(producer) = facts.summary.conflicting_typed {
            record(TypedErrorFact::Completed(producer), failures);
        }
    }

    fn collect_expression_facts(
        expression_builder: &AstExpressionBuilder,
        expression: ExprId,
        failures: &mut RetainedFailures,
    ) -> Result<(), InfrastructureFailure> {
        if let Some(facts) = expression_builder.view(expression)?.failure_facts() {
            if facts.postfix_exit_span.is_some() && failures.postfix.is_none() {
                failures.postfix = Some(RetainedPostfix::Ready(expression));
            }
            collect_facts(facts, failures);
        }
        Ok(())
    }

    fn collect(
        expression_builder: &AstExpressionBuilder,
        items: &[ExpressionRpnItem],
        failures: &mut RetainedFailures,
    ) -> Result<(), InfrastructureFailure> {
        for item in items {
            match item {
                ExpressionRpnItem::PendingNumericCall { call, .. } => {
                    collect_call(expression_builder, call, failures)?;
                }
                // A completed sibling operand already carries the failure summary the completed
                // call constructor merges, so an already-built typed producer must reach the
                // fragment's handler contract; a handled one contributes none.
                ExpressionRpnItem::Operand(expression) => {
                    collect_expression_facts(expression_builder, *expression, failures)?;
                }
                // A retained cast carries its own source fragment, so a fallible call inside the
                // cast supplies its error to the enclosing fragment's handler contract.
                ExpressionRpnItem::PendingNumericCast { source, .. } => {
                    collect(expression_builder, source, failures)?;
                }
                // A retained operand continuation keeps its operand and postfix steps, so a
                // pending method or builtin producer reaches the handler contract as the completed
                // chain exposes it. A deferred template likewise owns the authored operand fragments.
                ExpressionRpnItem::PendingNumericExpression { expression, .. } => {
                    match expression.as_ref() {
                        DeferredExpression::OperandContinuation(continuation) => {
                            collect_operand_continuation(
                                expression_builder,
                                continuation,
                                failures,
                            )?
                        }
                        DeferredExpression::Template(template) => {
                            merge(failures, &template.typed_errors);
                        }
                        DeferredExpression::Collection(collection) => {
                            for value in &collection.elements {
                                collect_literal_value(expression_builder, value, failures)?;
                            }
                        }
                        DeferredExpression::Map(map) => {
                            for entry in &map.entries {
                                collect_literal_value(expression_builder, &entry.key, failures)?;
                                collect_literal_value(expression_builder, &entry.value, failures)?;
                            }
                        }
                        DeferredExpression::WaitingFieldLiteral(WaitingFieldLiteral::Bracket(
                            literal,
                        )) => collect_incomplete_literal(expression_builder, literal, failures)?,
                        DeferredExpression::ValueBlock(_)
                        | DeferredExpression::CatchHandler(_)
                        | DeferredExpression::WaitingFieldLiteral(
                            WaitingFieldLiteral::Absent | WaitingFieldLiteral::Quoted(_),
                        ) => {}
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn collect_literal_value(
        expression_builder: &AstExpressionBuilder,
        value: &DeferredLiteralValue,
        failures: &mut RetainedFailures,
    ) -> Result<(), InfrastructureFailure> {
        match value {
            DeferredLiteralValue::Ready(expression) => {
                collect_expression_facts(expression_builder, *expression, failures)?;
            }
            DeferredLiteralValue::Fragment(fragment)
            | DeferredLiteralValue::WaitingFieldFragment { fragment, .. }
            | DeferredLiteralValue::WholeDivision { fragment, .. }
            | DeferredLiteralValue::Joined { fragment, .. } => {
                failures.record_suffix(fragment.suffix);
                collect(expression_builder, &fragment.items, failures)?;
            }
            DeferredLiteralValue::Forward { typed_errors, .. } => {
                merge(failures, typed_errors);
            }
            DeferredLiteralValue::Incomplete(literal) => {
                collect_incomplete_literal(expression_builder, literal, failures)?;
            }
        }
        Ok(())
    }

    fn collect_incomplete_literal(
        expression_builder: &AstExpressionBuilder,
        literal: &IncompleteBracketLiteral,
        failures: &mut RetainedFailures,
    ) -> Result<(), InfrastructureFailure> {
        match &literal.entries {
            IncompleteBracketEntries::Collection { elements, .. } => {
                for element in elements {
                    collect_literal_value(expression_builder, element, failures)?;
                }
            }
            IncompleteBracketEntries::Map { entries, .. } => {
                for entry in entries {
                    collect_literal_value(expression_builder, &entry.key, failures)?;
                    collect_literal_value(expression_builder, &entry.value, failures)?;
                }
            }
        }
        Ok(())
    }

    /// Walk one retained operand continuation in authored order: its operand first, then each
    /// postfix step. A method or builtin step owns a producer only while its authored handling is
    /// unhandled, matching the completed step; field steps are never fallible. Each step's
    /// arguments are walked before its own producer, matching the order its completed call is
    /// built in.
    fn collect_operand_continuation(
        expression_builder: &AstExpressionBuilder,
        continuation: &RetainedOperandContinuation,
        failures: &mut RetainedFailures,
    ) -> Result<(), InfrastructureFailure> {
        // Exit classification sees the outermost postfix first. Typed producers
        // still follow evaluation order, and pending validation wins over both.
        let prior = failures.postfix;
        failures.record_suffix(continuation.suffix);
        collect(expression_builder, &continuation.operand, failures)?;
        for step in &continuation.steps {
            match step {
                // The chained receiver is the preceding step's completed value, so only the
                // call's arguments and its own producer are new facts here.
                RetainedPostfixStep::Method(call) => {
                    record_handling(
                        call.authored_handling,
                        call.error_return(),
                        prior.is_none(),
                        failures,
                    );
                    collect_deferred_arguments(expression_builder, &call.arguments, failures)?;
                    if matches!(call.authored_handling, DeferredCallHandling::Unhandled) {
                        collect_error_return(call.error_return(), call.call_span, failures);
                    }
                }
                RetainedPostfixStep::Builtin(builtin) => {
                    record_handling(
                        builtin.authored_handling,
                        builtin
                            .error_return_type_id
                            .map(GenericErrorReturn::Concrete),
                        prior.is_none(),
                        failures,
                    );
                    match &builtin.arguments {
                        ParsedCallArguments::Ready(arguments) => {
                            for argument in arguments {
                                collect_expression_facts(
                                    expression_builder,
                                    argument.value,
                                    failures,
                                )?;
                            }
                        }
                        ParsedCallArguments::Retained(arguments) => {
                            collect_deferred_arguments(expression_builder, arguments, failures)?;
                        }
                    }
                    if matches!(builtin.authored_handling, DeferredCallHandling::Unhandled)
                        && let Some(error_type_id) = builtin.error_return_type_id
                    {
                        record(
                            TypedErrorFact::Completed(TypedErrorProducer {
                                span: builtin.member_span,
                                error_type_id,
                                builtin_name: Some(builtin.member_name),
                            }),
                            failures,
                        );
                    }
                }
                RetainedPostfixStep::CaptureMember(member) => {
                    let facts = member.borrow();
                    if let Some(arguments) = facts.arguments() {
                        collect_deferred_arguments(expression_builder, arguments, failures)?;
                    }
                    if facts.is_call() {
                        let members = failures.members.get_or_insert_with(Default::default);
                        std::rc::Rc::make_mut(members).push(member.clone());
                    }
                }
                RetainedPostfixStep::Field(_) | RetainedPostfixStep::PendingField(_) => {}
            }
        }
        Ok(())
    }

    /// Record one call's own producer: a concrete error is a completed producer, a retained one
    /// stays pending until its shape completes.
    fn collect_error_return(
        error_return: Option<GenericErrorReturn>,
        span: Option<SourceSpan>,
        failures: &mut RetainedFailures,
    ) {
        if let Some(error_return) = error_return {
            let fact = match error_return {
                GenericErrorReturn::Concrete(error_type_id) => {
                    TypedErrorFact::Completed(TypedErrorProducer {
                        span,
                        error_type_id,
                        builtin_name: None,
                    })
                }
                GenericErrorReturn::Retained(error_return) => {
                    TypedErrorFact::Pending { span, error_return }
                }
            };
            record(fact, failures);
        }
    }

    /// Walk a call's argument list: ready arguments contribute their facts, retained arguments
    /// their fragment items, and forwarded arguments the summary captured at registration.
    fn collect_deferred_arguments(
        expression_builder: &AstExpressionBuilder,
        arguments: &[DeferredCallArgument],
        failures: &mut RetainedFailures,
    ) -> Result<(), InfrastructureFailure> {
        for argument in arguments {
            match argument {
                DeferredCallArgument::Ready(ready) => {
                    collect_expression_facts(expression_builder, ready.value, failures)?;
                }
                DeferredCallArgument::Retained { expression, .. } => {
                    failures.record_suffix(expression.suffix);
                    collect(expression_builder, &expression.items, failures)?;
                }
                // A registered forward argument keeps its fragment items in the registry, so its
                // call replays the summary the fragment computed at registration.
                DeferredCallArgument::Forward { typed_errors, .. } => {
                    merge(failures, typed_errors);
                }
            }
        }
        Ok(())
    }

    fn collect_call(
        expression_builder: &AstExpressionBuilder,
        call: &DeferredCall,
        failures: &mut RetainedFailures,
    ) -> Result<(), InfrastructureFailure> {
        if let Some(handling) = call_handling(call) {
            record_handling(
                handling,
                call.error_return(),
                failures.postfix.is_none(),
                failures,
            );
        }
        if let DeferredCall::Receiver(deferred) = call
            && let DeferredCallReceiver::Ready(receiver) = &deferred.receiver
        {
            collect_expression_facts(expression_builder, *receiver, failures)?;
        }
        collect_deferred_arguments(expression_builder, deferred_call_arguments(call), failures)?;
        if matches!(call_handling(call), Some(DeferredCallHandling::Unhandled)) {
            collect_error_return(call.error_return(), call.call_span(), failures);
        }
        Ok(())
    }

    fn deferred_call_arguments(call: &DeferredCall) -> &[DeferredCallArgument] {
        match call {
            DeferredCall::Source(deferred) => &deferred.arguments,
            DeferredCall::Receiver(deferred) => &deferred.arguments,
            DeferredCall::External(deferred) => &deferred.arguments,
            DeferredCall::Custom(deferred) => &deferred.arguments,
            DeferredCall::Generic(deferred) => &deferred.arguments,
        }
    }

    let mut failures = RetainedFailures::default();
    walk(&mut |items| collect(expression_builder, items, &mut failures))?;
    Ok(failures)
}

/// Consume the trailing handling that a deferred expression can carry.
///
/// WHAT: an authored postfix `!` is recorded on the retained expression; any other trailing
///       recovery (`catch`, `?`) needs the resolved value's result shape, so it is reported as a
///       precise unsupported position instead of being silently dropped.
/// WHY: numeric resolution happens at the body root, after the authored suffix tokens have been
///      consumed, so every suffix the resumed expression must apply has to be retained now.
fn consume_deferred_expression_suffix(
    token_stream: &mut AstCursor<'_>,
) -> Result<DeferredExpressionSuffix, ExpressionParseError> {
    match token_stream.current_tag() {
        TokenTag::BANG => {
            let span = Some(token_stream.current_span());
            token_stream.advance();
            Ok(DeferredExpressionSuffix::Propagate { span })
        }
        TokenTag::CATCH | TokenTag::QUESTION_MARK => Err(ExpressionParseError::Infrastructure(
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "numeric-dependent expression followed by catch/option propagation cannot be \
                 retained yet; the suffix needs the resolved result shape",
            )
            .into(),
        )),
        _ => Ok(DeferredExpressionSuffix::None),
    }
}

/// Finish an existing expression at a receiving site without reparsing its primary.
///
/// Place parsing must first distinguish mutation from a call statement. Its non-mutation path
/// rejoins this owner so postfix propagation and whole-expression recovery have one meaning.
#[allow(
    clippy::too_many_arguments,
    reason = "completion keeps parser resources and the already-typed value separate"
)]
pub(crate) fn complete_pending_expression(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    mut expression: OwnedExpr,
    allow_boundary_catch: bool,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<OwnedExpr, ExpressionParseError> {
    if token_stream_starts_typed_propagation_suffix(token_stream) {
        let value_required = !expression_builder
            .view_owned(expression)?
            .success_types()
            .is_empty();
        expression = parse_fallible_handling_suffix_for_expression(
            token_stream,
            context,
            type_interner,
            expression_builder,
            const_values,
            expression,
            value_required,
            allow_boundary_catch,
            string_table,
            path_fork,
        )?;
    }
    if token_stream.current_tag() == TokenTag::CATCH {
        expression = parse_completed_expression_catch(
            token_stream,
            context,
            type_interner,
            expression_builder,
            const_values,
            expression,
            allow_boundary_catch,
            string_table,
            path_fork,
        )?;
    }
    if !context.defer_typed_error_validation {
        validate_completed_typed_errors(expression_builder.view_owned(expression)?)?;
    }
    Ok(expression)
}

pub(crate) fn validate_completed_typed_errors(
    expression: ExpressionView<'_>,
) -> Result<(), ExpressionParseError> {
    if let Some(diagnostic) = expression.unhandled_typed_error_diagnostic() {
        return Err(diagnostic.into());
    }
    Ok(())
}

/// One parsed expression before evaluation.
pub(super) enum ExpressionFragment {
    /// An infix fragment, including unresolved groups, still awaiting ordering, typing and folding.
    Nodes(Vec<ExpressionRpnItem>),
    /// A value returned early by a template or `is:` guard; it never reaches evaluation.
    Value(OwnedExpr),
}

// WHAT: collects the infix AST fragment without evaluating it.
// WHY: ordinary parentheses retain unresolved syntax so receiving and peer contexts can reach
//      literal leaves before ordering, operator typing and folding.
fn collect_expression_fragment(
    input: &mut ExpressionParseInput<'_, '_, '_>,
) -> Result<ExpressionFragment, ExpressionParseError> {
    let mut expression: Vec<ExpressionRpnItem> = Vec::new();
    match collect_expression_fragment_into(input, &mut expression)? {
        Some(value) => Ok(ExpressionFragment::Value(value)),
        None => Ok(ExpressionFragment::Nodes(expression)),
    }
}

pub(crate) struct ExpressionFrame {
    position: usize,
    items: Vec<ExpressionRpnItem>,
    groups: Vec<GroupFrame>,
    expected: ExpectedType,
    cast: CastTargetContext,
    negative: bool,
}

fn collect_expression_fragment_into(
    input: &mut ExpressionParseInput<'_, '_, '_>,
    expression: &mut Vec<ExpressionRpnItem>,
) -> Result<Option<OwnedExpr>, ExpressionParseError> {
    ast_log!(
        "Parsing ",
        #input.value_mode,
        format!("{:?}", input.expected_type),
        " Expression"
    );

    // Collect the infix AST fragment as one flat stream. Each `(` pushes a `GroupOpen` marker and a
    // frame, and the matching `)` closes the innermost frame in place. `evaluate_expression` orders
    // deferred groups into one RPN stream, resolves the final type, and folds constants.
    let root_allow_boundary_catch = input.trailing_policy.allow_boundary_catch;
    let mut next_number_negative = false;
    let mut group_frames: Vec<GroupFrame> = Vec::new();
    if let Some(saved) = input.scope_context.directive_frame() {
        let DirectiveFrame::Expression(frame) = saved else {
            return Err(DirectiveFrame::wrong_owner().into());
        };
        input.token_stream.set_position(frame.position)?;
        *expression = frame.items;
        group_frames = frame.groups;
        next_number_negative = frame.negative;
        *input.expected_type = frame.expected;
        *input.cast_target_context = frame.cast;
    }
    while input.token_stream.position() < input.token_stream.length() {
        let token = input.token_stream.current_tag();
        let in_group = !group_frames.is_empty();
        if !in_group
            && input.stop_at_named_entry
            && expression
                .last()
                .is_some_and(ExpressionRpnItem::is_operand_shape)
            && token == TokenTag::SYMBOL
            && input.token_stream.peek_next_tag() == Some(TokenTag::ASSIGN)
        {
            if let Some(error) = c_family_operator_mistake_near(input.token_stream) {
                return Err(error.into());
            }
            break;
        }
        // A directive operand owns one value. Stop at the token that would begin a second
        // operand so the directive parser reports the extra operand with its own name; an
        // ordinary expression position keeps the shared missing-operator diagnostic.
        if !in_group
            && input.stop_at_adjacent_operand
            && expression
                .last()
                .is_some_and(ExpressionRpnItem::is_operand_shape)
            && (token.is_operand_start() || token == TokenTag::TEMPLATE_HEAD)
        {
            break;
        }
        ast_log!("Parsing expression: ", #token);
        // Only a leading primary or its terminal method can use the outer receiver. The
        // postfix intake also checks the collected operand's prefix before the boundary check.
        let generic_call_expected_context = if expression.len() == group_frames.len()
                || token == TokenTag::DOT
                // Closing a leading group dispatches its postfix chain in this same step.
                || (token == TokenTag::CLOSE_PARENTHESIS
                    && group_frames.last().is_some_and(|frame| frame.item_start() == group_frames.len()))
        {
            match input.generic_call_receiver {
                Some(receiver) => receiver,
                None if input.trailing_policy.allow_expected_result_evidence
                    && !input.scope_context.expected_result_type_ids.is_empty() =>
                {
                    GenericCallExpectedContext::ImmediateResult(
                        input.scope_context.expected_result_type_ids.as_slice(),
                    )
                }
                None => GenericCallExpectedContext::None,
            }
        } else {
            GenericCallExpectedContext::None
        };
        let stored_template_use = match group_frames.last() {
            Some(frame) if expression.len() == frame.item_start() => {
                frame.parent_stored_template_use.inside_group()
            }
            None if expression.is_empty() => input.stored_template_use,
            _ => StoredTemplateUse::ORDINARY,
        };
        let mut dispatch_state = ExpressionDispatchState {
            construction_receiver: input.construction_receiver,
            ordered_literal_receiver: input.ordered_literal_receiver,
            head_construction: input.head_construction,
            structural_insert: input.structural_insert,
            expected_type: input.expected_type,
            cast_target_context: input.cast_target_context,
            value_mode: input.value_mode,
            consume_closing_parenthesis: input.trailing_policy.consume_closing_parenthesis
                || in_group,
            allow_boundary_catch: input.trailing_policy.allow_boundary_catch && !in_group,
            generic_call_expected_context,
            expression,
            next_number_negative: &mut next_number_negative,
            // The nested literal must join its own entries before the enclosing
            // expression decides whether the result is a literal recipe.
            numeric_retention: input.numeric_retention,
            stored_template_use,
            mismatch_context: input.mismatch_context,
            stop_at_adjacent_operand: input.stop_at_adjacent_operand && !in_group,
            group_frames: &mut group_frames,
            expression_builder: &mut *input.expression_builder,
            const_values: &mut *input.const_values,
        };
        let position = input.token_stream.position();
        let dispatch_step = dispatch_expression_token(
            token,
            input.token_stream,
            input.scope_context,
            input.type_interner,
            &mut dispatch_state,
            input.string_table,
            input.path_fork,
        )
        .and_then(|step| {
            let early = match step {
                ExpressionTokenStep::CloseGroup => None,
                ExpressionTokenStep::Break if dispatch_state.in_group() => None,
                ExpressionTokenStep::Return(value) if dispatch_state.in_group() => Some(value),
                other => return Ok(other),
            };
            close_innermost_group(
                input.token_stream,
                input.scope_context,
                input.type_interner,
                &mut dispatch_state,
                input.string_table,
                input.path_fork,
                early,
                root_allow_boundary_catch,
            )?;
            Ok(ExpressionTokenStep::Continue)
        });
        match dispatch_step {
            Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                wait.frames
                    .push(DirectiveFrame::Expression(Box::new(ExpressionFrame {
                        position,
                        items: std::mem::take(expression),
                        groups: group_frames,
                        expected: *input.expected_type,
                        cast: *input.cast_target_context,
                        negative: next_number_negative,
                    })));
                return Err(ExpressionParseError::DirectiveOperand(wait));
            }
            Err(error) => return Err(error),
            Ok(ExpressionTokenStep::Continue) => {}
            Ok(ExpressionTokenStep::Advance) => {
                input.token_stream.advance();
            }
            Ok(ExpressionTokenStep::CloseGroup) => crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "Expression dispatch returned a group close after closing the innermost group"
            ),
            Ok(ExpressionTokenStep::Break) => break,
            Ok(ExpressionTokenStep::Return(value)) => return Ok(Some(value)),
        }
    }

    if let Some(innermost_group) = group_frames.last() {
        // The window ended before the group's `)`, so that group has no closing delimiter.
        // An exhausted cursor has no truncation token and its `current_span()` fallback is the
        // file start. The frame retains the authored `(` span, which owns the missing delimiter.
        return Err(token_lexical::missing_closing_delimiter(
            input.string_table.intern(")"),
            Some(innermost_group.opening_span),
        )
        .into());
    }

    if input.trailing_policy.skip_trailing_newlines {
        input.token_stream.skip_newlines();
    }

    Ok(None)
}

// WHAT: parses an expression from a bounded token slice without consuming the stop token.
// WHY: some parent parsers need normal expression semantics while reserving a delimiter for the
//      surrounding grammar layer to inspect and consume itself.
pub(crate) fn create_expression_until(
    input: ExpressionParseInput<'_, '_, '_>,
    stop_tokens: &[TokenTag],
) -> Result<OwnedExpr, ExpressionParseError> {
    create_expression_until_with_policy(input, stop_tokens, WindowCompletion::AllowEarlyStop)
}

/// Parse a bounded window whose expression must consume every token before its stop token.
///
/// WHAT: parses like `create_expression_until`, then reports the authored token an early-stopping
///       fragment left behind instead of discarding it with the window.
/// WHY: A literal entry owns its complete syntax, so `[1; 2]` must name the authored `;`
///      rather than silently accepting the literal after dropping `; 2`.
pub(crate) fn create_complete_expression_until(
    input: ExpressionParseInput<'_, '_, '_>,
    stop_tokens: &[TokenTag],
) -> Result<OwnedExpr, ExpressionParseError> {
    create_expression_until_with_policy(input, stop_tokens, WindowCompletion::RequireWholeWindow)
}

/// Whether a bounded window's expression must consume every authored token before its stop token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowCompletion {
    /// A fragment that stops early keeps its current meaning; the rest of the window is skipped.
    AllowEarlyStop,
    /// A fragment that stops early is a source error at the token it stopped on.
    RequireWholeWindow,
}

/// A bracket terminates its own operand even when a group inside it is still open.
pub(super) fn unexpected_bracket_close(
    closer: SourceSpan,
    opening: Option<SourceSpan>,
) -> ExpressionParseError {
    let mut diagnostic = token_lexical::unexpected_token_from_tag(
        DiagnosticToken::from_static_tag(TokenTag::TEMPLATE_CLOSE),
        Some(closer),
    );
    if let Some(opening) = opening {
        diagnostic = diagnostic.with_label(
            Some(opening),
            Some(LabelDraftMessage::UnclosedDelimiterStartsHere),
        );
    }
    diagnostic.into()
}

fn create_expression_until_with_policy(
    input: ExpressionParseInput<'_, '_, '_>,
    stop_tokens: &[TokenTag],
    completion: WindowCompletion,
) -> Result<OwnedExpr, ExpressionParseError> {
    let allow_boundary_catch = input.trailing_policy.allow_boundary_catch;
    let allow_expected_result_evidence = input.trailing_policy.allow_expected_result_evidence;

    // Fast path: no stop tokens means an unbounded parse with the same boundary policy.
    if stop_tokens.is_empty() {
        let mut unbounded_input = input;
        unbounded_input.trailing_policy = ExpressionTrailingPolicy {
            consume_closing_parenthesis: false,
            skip_trailing_newlines: true,
            allow_boundary_catch,
            allow_expected_result_evidence,
        };

        return create_expression_with_trailing_newline_policy(unbounded_input);
    }

    // ------------------------
    //  Locate expression window
    // ------------------------
    let start_index = input.token_stream.position();
    // The boundary scan walks the live cursor and restores the entry position:
    // indexed reads re-scan segment prefixes on every step.
    let mut depth = NestingDepth::default();
    while !input.token_stream.is_at_end() {
        let tag = input.token_stream.current_tag();
        if stop_tokens.contains(&tag) {
            if depth.is_top_level() {
                break;
            }
            // A bracket closer cannot close an inner parenthesis or brace.
            // The owning literal's window ends here, not in the next statement.
            if tag == TokenTag::TEMPLATE_CLOSE && !depth.in_bracket() {
                let opening = innermost_unclosed_opener(
                    start_index..input.token_stream.position(),
                    DelimiterBoundary::BracketClose,
                    |index| input.token_stream.token_ref_at(index),
                );
                return Err(unexpected_bracket_close(
                    input.token_stream.current_span(),
                    opening.map(|token| token.source_span()),
                ));
            }
        }
        if tag == TokenTag::TEMPLATE_HEAD && input.token_stream.skip_current_bracket()? {
            continue;
        }
        depth.step_tag(tag);
        // A malformed payload is surfaced by typed readers at the consuming parser boundary.
        if tag == TokenTag::EOF {
            break;
        }
        input.token_stream.advance();
    }
    let end_index = input.token_stream.position();
    let end_tag =
        (end_index < input.token_stream.length()).then(|| input.token_stream.current_tag());
    let end_span = input.token_stream.span_at(end_index);
    input
        .token_stream
        .set_position(start_index)
        .expect("expression boundary resume stays inside the active parser view");

    // ------------------------
    //  Validate window bounds
    // ------------------------
    if end_index >= input.token_stream.length() {
        let expected_delimiter = input
            .string_table
            .intern(&stop_token_spellings(stop_tokens));
        return Err(token_lexical::unexpected_end_of_file(
            Some(expected_delimiter),
            Some(input.token_stream.current_span()),
        )
        .into());
    }

    let Some(end_tag) = end_tag else {
        let expected_delimiter = input
            .string_table
            .intern(&stop_token_spellings(stop_tokens));
        return Err(token_lexical::unexpected_end_of_file(
            Some(expected_delimiter),
            Some(input.token_stream.current_span()),
        )
        .into());
    };

    if end_index == start_index {
        return Err(token_lexical::unexpected_token_from_tag(
            DiagnosticToken::from_static_tag(end_tag),
            end_span,
        )
        .into());
    }

    if !stop_tokens.contains(&end_tag) {
        return Err(token_lexical::unexpected_token_from_tag(
            DiagnosticToken::from_static_tag(end_tag),
            end_span,
        )
        .into());
    }

    // ------------------------
    //  Parse within window
    // ------------------------
    let window_token_count = end_index.saturating_sub(start_index);
    add_ast_counter(AstCounter::BoundedExpressionTokenWindows, 1);
    add_ast_counter(
        AstCounter::BoundedExpressionTokenCopiesAvoided,
        window_token_count,
    );

    // Narrow the visible token stream so the inner parser stops at the stop token
    // without needing to copy the slice. The original limit is restored after parsing.
    let previous_limit = input.token_stream.set_limit(end_index)?;

    let mut inner_input = ExpressionParseInput::new(
        ExpressionParseResources {
            token_stream: input.token_stream,
            scope_context: input.scope_context,
            type_interner: input.type_interner,
            expression_builder: input.expression_builder,
            const_values: input.const_values,
            expected_type: input.expected_type,
            cast_target_context: input.cast_target_context,
            value_mode: input.value_mode,
            string_table: input.string_table,
            path_fork: input.path_fork,
        },
        ExpressionTrailingPolicy {
            consume_closing_parenthesis: false,
            skip_trailing_newlines: true,
            allow_boundary_catch,
            allow_expected_result_evidence,
        },
    );
    // The bounded window is the position's whole authored syntax, so the position's numeric
    // retention ownership travels into the inner parse exactly like the unbounded path. Without
    // this, a deferral raised inside a bounded parse would look like a swallowed sub-fragment and
    // its consumer could never retain the complete position.
    inner_input.numeric_deferral_owner = input.numeric_deferral_owner;
    inner_input.numeric_retention = input.numeric_retention;
    inner_input.generic_call_receiver = input.generic_call_receiver;
    inner_input.ordered_literal_receiver = input.ordered_literal_receiver;

    let result = create_expression_with_trailing_newline_policy(inner_input);
    finish_bounded_window(
        input.token_stream,
        input.string_table,
        previous_limit,
        end_index,
        completion,
        result,
    )
}

/// Restore the caller's view on every outcome, including a suspended operand. A complete
/// numeric deferral owns its syntax like a finished expression but can leave trailing newlines.
fn finish_bounded_window(
    token_stream: &mut AstCursor,
    string_table: &mut StringTable,
    previous_limit: usize,
    end_index: usize,
    completion: WindowCompletion,
    result: Result<OwnedExpr, ExpressionParseError>,
) -> Result<OwnedExpr, ExpressionParseError> {
    let leftover = if completion == WindowCompletion::RequireWholeWindow
        && match &result {
            Ok(_) => true,
            Err(ExpressionParseError::NumericDeferral(deferral)) => deferral.complete_fragment,
            Err(_) => false,
        } {
        token_stream.after_newlines(token_stream.position())
    } else {
        end_index
    };
    token_stream.restore_limit(previous_limit);
    token_stream.set_position(end_index)?;

    if leftover < end_index {
        token_stream.set_position(leftover)?;
        let found = token_stream.current_diagnostic_token(string_table);
        let span = token_stream.current_span();
        token_stream.set_position(end_index)?;
        let found = found.map_err(|error| {
            InfrastructureFailure::malformed_token_projection(
                "bounded expression unconsumed token",
                error,
            )
        })?;
        if let Some(found) = found {
            return Err(token_lexical::unexpected_token_from_tag(found, Some(span)).into());
        }
    }
    result
}

#[cfg(test)]
#[path = "tests/bounded_expression_tests.rs"]
mod bounded_expression_tests;
