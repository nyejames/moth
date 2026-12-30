//! Parses ordinary bracket constructions using the shared expression parser.
//! Numeric entries that need receiving evidence stay with the literal until body completion.

use std::collections::HashMap;

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_eval::{
    ConstStringRequirement, concrete_payload_text, require_concrete_text,
};
use crate::compiler_frontend::ast::const_values::store::{ConstValuePayload, ConstValueStore};
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::directive_wait::DirectiveFrame;
use crate::compiler_frontend::ast::expressions::error::{ExpressionParseError, NumericDeferral};
use crate::compiler_frontend::ast::expressions::expression::{
    CollectionExpressionType, MapLiteralExpressionType,
};
use crate::compiler_frontend::ast::expressions::expression_rpn::{
    ExpressionRpnItem, single_operand,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOperationView, ExpressionView, MapEntry, OwnedExpr,
};
use crate::compiler_frontend::ast::expressions::parse_expression::{
    create_complete_expression_until, create_expression_with_trailing_newline_policy,
    fragment_typed_error_summary, receiver_operand_shape,
};
use crate::compiler_frontend::ast::expressions::parse_expression_input::{
    ExpressionParseInput, ExpressionParseResources, NumericFragmentRetention,
    OrderedLiteralContext, OrderedLiteralReceiver,
};
use crate::compiler_frontend::ast::fixed_capacity::{
    check_exact_capacity, construct_fixed_chars, fixed_char_receiver,
};
use crate::compiler_frontend::ast::generic_functions::numeric_origins::set_forward_destinations;
use crate::compiler_frontend::ast::generic_functions::waiting::{
    WaitingCall, WaitingQueue, missing_call, receive_linked_result, waiting_call, waiting_call_mut,
};
use crate::compiler_frontend::ast::generic_functions::{
    GenericCallExpectedContext, WaitingElementContext,
};
use crate::compiler_frontend::ast::numeric_construction::{
    DeferredCall, DeferredCollectionLiteral, DeferredCollectionReceiver, DeferredExpression,
    DeferredExpressionCompletion, DeferredExpressionServices, DeferredExpressionSuffix,
    DeferredLiteralValue, DeferredMapEntry, DeferredMapLiteral, DeferredNumericExpression,
    IncompleteBracketEntries, IncompleteBracketLiteral, IncompleteLiteralCompletion, NumericFamily,
    binding_known_shape, deferred_numeric_expression, item_is_literal_recipe_shape,
    raw_fragment_result_is_independently_fixed, register_ordered_direct_reference_witness,
    retained_known_shape, single_direct_pending_reference,
};
use crate::compiler_frontend::ast::numeric_known_shape::{
    KnownShape, KnownShapeId, fragment_shape, register_open_literal_shape_hint,
    register_ordered_shape_witness, register_shape_witness, shape_has_forward_leaf,
    shapes_join_refused, union_shape_classes,
};
use crate::compiler_frontend::ast::statements::body_dispatch::source_directive_wrong_target_error;
use crate::compiler_frontend::ast::statements::fallible_handling::apply_completed_handling_suffix;
use crate::compiler_frontend::ast::templates::template_head_parser::TemplateHeadLookup;
use crate::compiler_frontend::ast::templates::tir::resolve_wrapper_application;
use crate::compiler_frontend::ast::templates::tir::{RootDestinations, TemplateReceivingEvidence};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::ast::type_resolution::validate_map_key_type;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::diagnostics::families::types_borrows_targets::EmptyLiteralProblem;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    calls_data, choices_control_flow, templates, token_lexical, types_borrows_targets,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    CompileTimeEvaluationErrorReason, CompilerStage, DiagnosticToken, InvalidExpressionReason,
    InvalidMapLiteralReason, InvalidTemplateStructureReason, TypeMismatchContext,
    ValueReceiverContext,
};
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::syntax_errors::expression_position::map_arrow_spacing_error;
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::type_coercion::contextual::coerce_expression_to_explicit_type_boundary;
use crate::compiler_frontend::type_coercion::parse_context::{
    CastDestination, CastTargetContext, ExpectedCollectionContext, ExpectedMapContext,
    ExpectedType, cast_target_context_for_type_id, parse_expectation_for_type_id,
};
use crate::compiler_frontend::utilities::token_scan::{BracketHead, classify_ast_bracket};
use crate::compiler_frontend::value_mode::ValueMode;
use moth_lexical::numeric::fixed_scalar::FixedScalarValue;

/// Stage-local result for collection and map literal parsing.
///
/// WHY: collection entries delegate to the ordinary expression parser, whose retained-data
///      failures must stay in the infrastructure lane instead of being rebuilt as source
///      diagnostics at this syntax boundary.
type CollectionParseResult<T> = Result<T, ExpressionParseError>;

/// An ordinary bracket construction at the expression boundary.
pub(crate) enum BracketLiteral {
    Ready(OwnedExpr),
    Retained(DeferredExpression),
    Incomplete(IncompleteBracketLiteral),
}

/// A parsed literal waiting for an independently resolved constructor field, not an inference seed.
#[derive(Clone, Debug)]
pub(crate) enum WaitingFieldLiteral {
    Bracket(Box<IncompleteBracketLiteral>),
    Quoted(StringId),
    Absent,
}

/// Only the whole literal, through transparent groups, can receive the field slot.
pub(crate) fn waiting_field_literal(items: &[ExpressionRpnItem]) -> Option<&WaitingFieldLiteral> {
    match single_operand(items) {
        Some(ExpressionRpnItem::PendingNumericExpression { expression, .. }) => {
            if let DeferredExpression::WaitingFieldLiteral(literal) = expression.as_ref() {
                return Some(literal);
            }
            None
        }
        _ => None,
    }
}

fn missing_literal_type_error(span: SourceSpan) -> ExpressionParseError {
    types_borrows_targets::empty_literal_error(
        types_borrows_targets::EmptyLiteralProblem::MissingType,
        Some(span),
    )
    .into()
}

impl IncompleteBracketLiteral {
    pub(crate) fn completes_locally(&self) -> bool {
        self.completion == IncompleteLiteralCompletion::Local
    }

    /// Only the expression boundary knows that no enclosing literal can
    /// still supply a peer. Never expose a slot's own shape to those joins.
    pub(crate) fn into_ordered_splice(
        self,
        mismatch_context: TypeMismatchContext,
        value_mode: ValueMode,
    ) -> CollectionParseResult<DeferredExpression> {
        let IncompleteBracketEntries::Collection {
            elements,
            pending_splice: Some(element_shape),
        } = self.entries
        else {
            return Err(missing_literal_type_error(self.missing_element_span));
        };
        Ok(DeferredExpression::Collection(Box::new(
            DeferredCollectionLiteral {
                shape: None,
                element_shape,
                elements,
                receiver: None,
                mismatch_context,
                span: Some(self.span),
                value_mode,
            },
        )))
    }
}

/// On a rejected bracket `=`, distinguish misplaced declarations from map typos.
pub(crate) fn bracket_operator_error(
    cursor: &AstCursor,
    context: &ScopeContext,
    strings: &mut StringTable,
    reason: crate::compiler_frontend::compiler_messages::CommonSyntaxMistakeReason,
    span: SourceSpan,
) -> Result<DiagnosticDraft, InfrastructureFailure> {
    let name = cursor.after_newlines(cursor.position() + 1);
    if cursor
        .token_ref_at(name)
        .is_some_and(|token| token.tag() == TokenTag::SYMBOL)
        && cursor
            .token_ref_at(name + 1)
            .is_some_and(|token| token.tag() == TokenTag::ASSIGN && token.source_span() == span)
        && let Some(problem) =
            super::declarations::misplaced_generic(cursor, name + 1, context, strings)?
    {
        return Ok(problem);
    }
    Ok(token_lexical::common_syntax_mistake(reason, Some(span)))
}

pub(crate) fn classify_value_bracket(
    token_stream: &AstCursor,
    string_table: &mut StringTable,
    lookup: TemplateHeadLookup<'_>,
) -> CollectionParseResult<BracketHead> {
    let mut head = classify_ast_bracket(token_stream);
    if let Some((reason, span)) = head.operator_mistake {
        return Err(bracket_operator_error(
            token_stream,
            lookup.context,
            string_table,
            reason,
            span,
        )?
        .into());
    }
    if let Some(span) = head.spread_typo {
        return Err(token_lexical::invalid_expression(
            InvalidExpressionReason::SpreadTypo,
            Some(span),
        )
        .into());
    }
    if let (Some(_), Some(spread)) = (head.map_arrow, head.ordinary_dots) {
        return Err(calls_data::invalid_map_literal(
            InvalidMapLiteralReason::SpreadNotAllowed,
            Some(spread),
        )
        .into());
    }
    if let (Some(_), Some(colon)) = (head.map_arrow, head.body_colon) {
        return Err(calls_data::invalid_map_literal(
            InvalidMapLiteralReason::BodyNotAllowed,
            Some(colon),
        )
        .into());
    }
    if let Some(span) = head.arrow_after_unkeyed {
        return Err(calls_data::invalid_map_literal(
            InvalidMapLiteralReason::MixedCollectionMapEntries,
            Some(span),
        )
        .into());
    }
    let pending = resolve_wrapper_application(
        &mut head,
        token_stream,
        token_stream.position(),
        string_table,
        lookup,
    )?;
    if let Some(wait) = pending {
        return Err(wait.into_error());
    }
    Ok(head)
}

/// Entry fragments receive text. Parse ordinary operands normally before
/// checking the fragment contract; neither ordinary result kind is String.
#[allow(
    clippy::too_many_arguments,
    reason = "the entry head keeps stream, scope and mutable parse resources apart"
)]
pub(crate) fn check_entry_bracket(
    token_stream: &mut AstCursor,
    scope_context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
    root_destinations: Option<&RootDestinations>,
) -> CollectionParseResult<TemplateReceivingEvidence> {
    let head = classify_value_bracket(
        token_stream,
        string_table,
        TemplateHeadLookup {
            context: scope_context,
            expression_builder,
            const_values,
            path_fork,
            environment: type_interner.environment(),
        },
    )?;
    if head.uses_template_construction() {
        let mut receiving = TemplateReceivingEvidence {
            classified_head: Some((&head).into()),
            ..TemplateReceivingEvidence::text()
        };
        if let Some(destinations) = root_destinations
            && let Some((intake, insert)) =
                destinations.receive(&head, token_stream, string_table)?
        {
            receiving.slot_intake = Some(intake);
            receiving.structural_insert = Some(insert);
        }
        return Ok(receiving);
    }
    let opening = token_stream.current_span();
    if !head.is_empty
        && let BracketLiteral::Incomplete(literal) = parse_bracket_literal(
            ExpressionParseResources {
                token_stream,
                scope_context,
                type_interner,
                expression_builder,
                const_values,
                expected_type: &mut ExpectedType::Infer,
                cast_target_context: &mut CastTargetContext::None,
                value_mode: &ValueMode::ImmutableOwned,
                string_table,
                path_fork,
            },
            &head,
            TypeMismatchContext::General,
            NumericFragmentRetention::UnresolvedOnly,
            None,
            false,
        )?
    {
        return Err(missing_literal_type_error(literal.missing_element_span));
    }
    Err(templates::invalid_template_structure(
        InvalidTemplateStructureReason::OrdinaryEntryFragment,
        Some(opening),
    )
    .into())
}

/// A group can wrap a contribution, but not lend its receiver to a postfix base.
pub(crate) fn bracket_supplies_ordered_contribution(cursor: &AstCursor<'_>, close: usize) -> bool {
    let mut next = close + 1;
    while let Some(token) = cursor.token_ref_at(next) {
        match token.tag() {
            TokenTag::NEWLINE | TokenTag::CLOSE_PARENTHESIS => next += 1,
            TokenTag::TEMPLATE_CLOSE | TokenTag::COMMA | TokenTag::START_TEMPLATE_BODY => {
                return true;
            }
            _ => return false,
        }
    }
    // An ordinary literal entry's bounded expression hides its comma or closer.
    next == cursor.length()
}
/// Parse an already classified ordinary bracket. The receiver supplies types, not syntax.
pub(crate) fn parse_bracket_literal(
    mut resources: ExpressionParseResources<'_, '_, '_>,
    head: &BracketHead,
    mismatch_context: TypeMismatchContext,
    retain: NumericFragmentRetention,
    ordered: Option<OrderedLiteralContext>,
    waiting_field: bool,
) -> CollectionParseResult<BracketLiteral> {
    let (ordered, pending_member) = match ordered {
        Some(OrderedLiteralContext::Ready(receiver)) => (Some(receiver), None),
        Some(OrderedLiteralContext::PendingMember(member)) => (None, Some(member)),
        Some(OrderedLiteralContext::PendingScalar(_)) | None => (None, None),
    };
    let token_stream = &mut *resources.token_stream;
    let expected = match *resources.expected_type {
        ExpectedType::Known(type_id) => Some(type_id),
        _ => None,
    };
    let environment = resources.type_interner.environment();
    let expected = expected.map(|type_id| receiving_literal_type(environment, type_id));
    let collection_context = |type_id| collection_literal_context(environment, type_id);
    let map_context = |type_id| map_literal_context(environment, type_id);
    let (collection, candidates, map) = if let Some(ordered) = ordered {
        let store = receiving_literal_type(environment, ordered.store);
        let splice = receiving_literal_type(environment, ordered.splice);
        let (collection, candidates) = match (collection_context(store), collection_context(splice))
        {
            (Some(first), Some(second)) if store != splice => (None, Some([first, second])),
            (first, second) => (first.or(second), None),
        };
        (
            collection,
            candidates,
            map_context(store).or_else(|| map_context(splice)),
        )
    } else {
        (
            expected.and_then(collection_context),
            None,
            expected.and_then(map_context),
        )
    };
    // A concrete opposite receiver rules out this spelling, not just its inferred type.
    if head.is_empty
        && ordered.is_none()
        && let Some(diagnostic) = empty_bracket_mismatch(
            head.map_arrow.is_some(),
            collection,
            map.is_some(),
            Some(token_stream.current_span()),
        )
    {
        return Err(diagnostic.into());
    }
    let supplies_literal_shape = if head.map_arrow.is_some() {
        map.is_some()
    } else {
        collection.is_some() || candidates.is_some()
    };
    let site = LiteralSite {
        pending_member,
        opening_span: token_stream.current_span(),
        mismatch_context: if supplies_literal_shape
            && ordered.is_some_and(|receiver| receiver.named_slot)
        {
            TypeMismatchContext::RoutedSlotLiteralEntry
        } else {
            mismatch_context
        },
        is_empty: head.is_empty,
        value_mode: *resources.value_mode,
        waiting_field,
    };

    // Keep the authored `]` visible to operand diagnostics, but never let an
    // operand borrow tokens from the next statement.
    let previous_limit = head
        .closing_position
        .map(|close| token_stream.set_limit(close + 1))
        .transpose()?;
    token_stream.advance();
    token_stream.skip_newlines();
    let result = if head.map_arrow.is_some() {
        let retain = match retain {
            NumericFragmentRetention::ConstantElement => NumericFragmentRetention::InferredConstant,
            other => other,
        };
        parse_map_literal(&mut resources, map, site, retain)
    } else {
        parse_collection_literal(
            &mut resources,
            collection,
            candidates,
            site,
            if pending_member.is_some() {
                NumericFragmentRetention::AllPending
            } else {
                retain
            },
        )
    };
    if let Some(previous_limit) = previous_limit {
        resources.token_stream.restore_limit(previous_limit);
    }
    result
}

impl WaitingFieldLiteral {
    /// Project the resolved field through its literal entries before any body-root defaults.
    pub(crate) fn register_receivers<'a>(
        &'a mut self,
        receiver: TypeId,
        context: &ScopeContext,
        environment: &TypeEnvironment,
        expression_builder: &AstExpressionBuilder,
        queue: &mut WaitingQueue<'a>,
    ) -> CollectionParseResult<()> {
        if let Self::Bracket(literal) = self {
            literal.register_receivers(
                receiver,
                context,
                environment,
                expression_builder,
                queue,
            )?;
        }
        Ok(())
    }
}

impl IncompleteBracketLiteral {
    fn register_receivers<'a>(
        &'a mut self,
        receiver: TypeId,
        context: &ScopeContext,
        environment: &TypeEnvironment,
        expressions: &AstExpressionBuilder,
        queue: &mut WaitingQueue<'a>,
    ) -> CollectionParseResult<()> {
        let receiver = receiving_literal_type(environment, receiver);
        match &mut self.entries {
            IncompleteBracketEntries::Collection { elements, .. } => {
                if let Some(shape) = environment.collection_shape(receiver) {
                    for element in elements {
                        register_waiting_entry_receiver(
                            element,
                            shape.element_type,
                            EntryEnd::ItemOrKey,
                            context,
                            environment,
                            expressions,
                            queue,
                        )?;
                    }
                }
            }
            IncompleteBracketEntries::Map { entries, .. } => {
                if let Some(shape) = environment.map_shape(receiver) {
                    for entry in entries {
                        register_waiting_entry_receiver(
                            &mut entry.key,
                            shape.key_type,
                            EntryEnd::ItemOrKey,
                            context,
                            environment,
                            expressions,
                            queue,
                        )?;
                        register_waiting_entry_receiver(
                            &mut entry.value,
                            shape.value_type,
                            EntryEnd::Value,
                            context,
                            environment,
                            expressions,
                            queue,
                        )?;
                    }
                }
            }
        }
        Ok(())
    }
}

fn register_waiting_entry_receiver<'a>(
    entry: &'a mut DeferredLiteralValue,
    receiver: TypeId,
    end: EntryEnd,
    context: &ScopeContext,
    environment: &TypeEnvironment,
    expressions: &AstExpressionBuilder,
    queue: &mut WaitingQueue<'a>,
) -> CollectionParseResult<()> {
    match entry {
        DeferredLiteralValue::Incomplete(literal) => {
            literal.register_receivers(receiver, context, environment, expressions, queue)
        }
        DeferredLiteralValue::WaitingFieldFragment {
            fragment,
            authored_order,
            producers,
        } => {
            let waits_for_application = matches!(
                single_operand(&fragment.items),
                Some(ExpressionRpnItem::PendingNumericCall { call, .. })
                    if matches!(call.as_ref(), DeferredCall::Custom(child) if child.type_id.is_none())
            );
            let waits_for_value_result = matches!(end, EntryEnd::Value)
                && matches!(
                    waiting_call(&fragment.items),
                    Some(WaitingCall::Call(DeferredCall::Generic(_)))
                );
            if waits_for_application || waits_for_value_result {
                let (call, propagates_option) =
                    waiting_call_mut(&mut fragment.items).expect("checked whole waiting call");
                queue.push_back((call, receiver, propagates_option));
                return Ok(());
            }
            // Like eager intake, only a map value supplies generic result evidence.
            if matches!(end, EntryEnd::Value) {
                receive_linked_result(&mut fragment.items, receiver, context, environment)?;
            }
            let items = &fragment.items;
            if let Some(reference) = single_direct_pending_reference(items) {
                let mut state = context.numeric_state_mut();
                let receiver = if binding_known_shape(&state, reference.binding).is_none() {
                    receiving_literal_type(environment, receiver)
                } else {
                    receiver
                };
                register_ordered_direct_reference_witness(
                    &mut state,
                    environment,
                    &reference,
                    receiver,
                    *authored_order,
                );
            } else {
                let shape = match retained_known_shape(items) {
                    Some(shape) => Some(shape),
                    None => receiver_operand_shape(
                        context,
                        environment,
                        expressions,
                        items,
                        receiver,
                        false,
                    )?,
                };
                if let Some(shape) = shape {
                    let mut state = context.numeric_state_mut();
                    register_ordered_shape_witness(
                        &mut state,
                        environment,
                        shape,
                        receiver,
                        fragment.span,
                        *authored_order,
                    );
                    set_forward_destinations(&mut state, environment, shape, receiver, producers);
                }
            }
            Ok(())
        }
        // A completed entry keeps its type. Bare `none` has no origin to constrain.
        _ => Ok(()),
    }
}

/// The waiting field supplies one exact receiver, not a shape to join or infer from.
pub(crate) fn complete_waiting_field_literal<'env>(
    literal: WaitingFieldLiteral,
    destination: Option<TypeId>,
    span: Option<SourceSpan>,
    value_mode: ValueMode,
    session: &mut impl DeferredExpressionCompletion<'env>,
) -> CollectionParseResult<OwnedExpr> {
    match literal {
        WaitingFieldLiteral::Bracket(literal) => {
            let receiver = destination
                .ok_or_else(|| missing_literal_type_error(literal.missing_element_span))?;
            complete_incomplete_numeric_entry(
                session,
                *literal,
                receiver,
                TypeMismatchContext::ConstructorArgument,
                value_mode,
            )
        }
        WaitingFieldLiteral::Quoted(text) => {
            let services = session.session_services();
            if let Some(receiver) = destination
                .and_then(|ty| fixed_char_receiver(ty, services.type_interner.environment()))
            {
                construct_fixed_chars(
                    services.string_table.resolve(text),
                    receiver,
                    span,
                    value_mode,
                    services.type_interner.environment_mut_for_derived_types(),
                    services.expression_builder,
                    services.const_values,
                )
            } else {
                Ok(services.expression_builder.string_slice(
                    services.const_values,
                    text,
                    span,
                    value_mode,
                )?)
            }
        }
        WaitingFieldLiteral::Absent => {
            let services = session.session_services();
            let inner = destination
                .and_then(|receiver| {
                    services
                        .type_interner
                        .environment()
                        .option_inner_type(receiver)
                })
                .ok_or_else(|| missing_none_type(span))?;
            Ok(services.expression_builder.option_none_with_type_id(
                services.const_values,
                inner,
                services.type_interner.environment_mut_for_derived_types(),
                span,
            )?)
        }
    }
}

/// No slot of the bracket's form exists. Infer the authored value from its already parsed
/// entries so ordinary boundary validation can report its actual type.
fn infer_waiting_bracket(
    literal: IncompleteBracketLiteral,
    mismatch_context: TypeMismatchContext,
    value_mode: ValueMode,
    services: &mut DeferredExpressionServices<'_, '_>,
) -> CollectionParseResult<BracketLiteral> {
    let site = LiteralSite {
        pending_member: None,
        opening_span: literal.span,
        mismatch_context,
        value_mode,
        is_empty: false,
        waiting_field: false,
    };
    match literal.entries {
        IncompleteBracketEntries::Collection {
            elements,
            pending_splice,
        } => {
            if elements.is_empty() {
                return Ok(BracketLiteral::Incomplete(IncompleteBracketLiteral {
                    completion: IncompleteLiteralCompletion::Local,
                    entries: IncompleteBracketEntries::Collection {
                        elements,
                        pending_splice,
                    },
                    ..literal
                }));
            }
            let mut build = CollectionBuild::new(None, &site, services.type_interner.environment());
            for element in elements {
                let element =
                    infer_waiting_entry(element, build.element.mismatch_context, services)?;
                let element = settle_side_value(
                    &mut build.element,
                    element,
                    None,
                    services.context,
                    services.type_interner,
                    services.expression_builder,
                )?;
                build.entries.push(element);
            }
            finish_collection_literal(
                build,
                None,
                None,
                services.context,
                services.type_interner,
                services.expression_builder,
                site,
            )
        }
        IncompleteBracketEntries::Map { entries, .. } => {
            if entries.is_empty() {
                return Err(missing_literal_type_error(literal.span));
            }
            let mut build = MapBuild::new(None, &site, services.type_interner.environment());
            for entry in entries {
                let key = infer_waiting_entry(entry.key, build.key.mismatch_context, services)?;
                let value =
                    infer_waiting_entry(entry.value, build.value.mismatch_context, services)?;
                settle_map_entry(&mut build, key, value, services)?;
            }
            finish_map_literal(
                build,
                None,
                services.context,
                services.type_interner,
                services.expression_builder,
                site,
            )
        }
    }
}

fn infer_waiting_entry(
    entry: DeferredLiteralValue,
    mismatch: TypeMismatchContext,
    services: &mut DeferredExpressionServices<'_, '_>,
) -> CollectionParseResult<DeferredLiteralValue> {
    match entry {
        DeferredLiteralValue::Incomplete(literal) => {
            let span = Some(literal.span);
            let literal =
                infer_waiting_bracket(literal, mismatch, ValueMode::ImmutableOwned, services)?;
            Ok(retain_bracket_entry(literal, span))
        }
        DeferredLiteralValue::WaitingFieldFragment { fragment, .. } => {
            // A differently shaped field did not supply an immediate map-value slot.
            if let Some(call @ WaitingCall::Call(DeferredCall::Generic(_))) =
                waiting_call(&fragment.items)
            {
                return Err(missing_call(
                    call,
                    services.type_interner.environment(),
                    services.path_fork,
                ));
            }
            Ok(DeferredLiteralValue::Fragment(fragment))
        }
        DeferredLiteralValue::Fragment(fragment)
            if matches!(
                waiting_field_literal(&fragment.items),
                Some(WaitingFieldLiteral::Absent)
            ) =>
        {
            Err(missing_none_type(fragment.span).into())
        }
        value => Ok(value),
    }
}

fn missing_none_type(span: Option<SourceSpan>) -> DiagnosticDraft {
    choices_control_flow::compile_time_evaluation_error(
        CompileTimeEvaluationErrorReason::NoneLiteralRequiresOptionalTypeContext,
        None,
        span,
    )
}

fn empty_bracket_mismatch(
    is_map: bool,
    collection: Option<ExpectedCollectionContext>,
    receives_map: bool,
    span: Option<SourceSpan>,
) -> Option<DiagnosticDraft> {
    let problem = match is_map {
        false if receives_map => EmptyLiteralProblem::ExpectedMap,
        true if collection.is_some_and(|shape| shape.fixed_capacity.is_some()) => {
            EmptyLiteralProblem::ExpectedFixedSequence
        }
        true if collection.is_some() => EmptyLiteralProblem::ExpectedSequence,
        _ => return None,
    };
    Some(types_borrows_targets::empty_literal_error(problem, span))
}

/// Only a fresh, unconstrained literal leaf can borrow the slot's numeric
/// width. A row can store or splice, so peel a layer on both sides before
/// deciding which member receives the leaf. Never join it to the receiver.
fn ordered_literal_target<'env>(
    session: &mut impl DeferredExpressionCompletion<'env>,
    mut leaf: KnownShapeId,
    mut member: KnownShapeId,
) -> Option<(KnownShapeId, KnownShapeId)> {
    {
        let services = session.session_services();
        let mut state = services.context.numeric_state_mut();
        while let KnownShape::Collection { element, .. } = state.shape(leaf) {
            let KnownShape::Collection { element: inner, .. } = state.shape(member) else {
                return None;
            };
            leaf = element;
            member = inner;
        }
        let KnownShape::Numeric(class) = state.shape(leaf) else {
            return None;
        };
        if state.class_pinned_family(class).is_some()
            || !state.class_accepts_template_literal_hint(class)
        {
            return None;
        }
        if let KnownShape::Collection { element, .. } = state.shape(member) {
            member = element;
        }
    }
    Some((leaf, member))
}

/// Finishes a retained collection literal once its element type is known.
///
/// WHAT: `destination` is the collection type a consumer chose for this literal, when one was chosen. It may add
///       optional wraps to the element at each raw nesting level (`[T?]`, `[[T?]]`), see `optional_collection_element`.
/// WHY: the optional template slot is the only record of the element's `?`; the literal's own origin keeps the
///      raw numeric element, so without the destination the entries materialise bare and fail the field.
pub(crate) fn complete_deferred_collection<'env>(
    literal: DeferredCollectionLiteral,
    destination: Option<TypeId>,
    session: &mut impl DeferredExpressionCompletion<'env>,
) -> Result<OwnedExpr, ExpressionParseError> {
    let DeferredCollectionLiteral {
        shape: _,
        element_shape,
        elements,
        receiver,
        mismatch_context,
        span,
        value_mode,
    } = literal;

    let element_mismatch_context =
        literal_entry_mismatch_context(mismatch_context, ValueReceiverContext::CollectionElement);

    let (collection_context, collection_candidates) = match receiver {
        Some(DeferredCollectionReceiver::Exact(value)) => (Some(value), None),
        Some(DeferredCollectionReceiver::StoreOrSplice(candidates)) => (None, Some(candidates)),
        Some(DeferredCollectionReceiver::PendingMember(member)) => {
            if let Some((leaf, target)) = ordered_literal_target(session, element_shape, member) {
                match session.materialise_shape(target) {
                    Ok(target_type) => {
                        let services = session.session_services();
                        register_open_literal_shape_hint(
                            &mut services.context.numeric_state_mut(),
                            services.type_interner.environment(),
                            leaf,
                            target_type,
                            span,
                        );
                    }
                    Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                        wait.frames.push(DirectiveFrame::NumericCollection(Box::new(
                            NumericCollectionFrame::PendingMember {
                                literal: DeferredCollectionLiteral {
                                    shape: None,
                                    element_shape,
                                    elements,
                                    receiver,
                                    mismatch_context,
                                    span,
                                    value_mode,
                                },
                                destination,
                                member: target,
                            },
                        )));
                        return Err(ExpressionParseError::DirectiveOperand(wait));
                    }
                    Err(error) => return Err(error),
                }
            }
            (None, None)
        }
        None => (None, None),
    };
    let entry_count = elements.len();
    finish_numeric_literal(
        NumericLiteralProgress {
            kind: NumericLiteralKind::Collection {
                element_shape,
                context: collection_context,
                candidates: collection_candidates,
            },
            destination,
            mismatch_context: element_mismatch_context,
            span,
            value_mode,
            remaining: NumericLiteralRemaining::Values(elements.into_iter()),
            forwarded: Vec::with_capacity(entry_count),
            completed: Vec::new(),
            known_keys: HashMap::new(),
            phase: NumericLiteralPhase::Forward,
        },
        None,
        session,
    )
}

/// Finishes a retained map literal once its key and value types are known.
///
/// WHAT: `destination` is the map type a consumer chose for this literal, when one was chosen. It may add
///       optional wraps to the value at each raw nesting level (`[K -> T?]`, `[K -> [T?]]`), see `optional_map_sides`.
/// WHY: the optional template slot is the only record of the value's `?`; the literal's own origin keeps the
///      raw numeric value, so without the destination the entry would fail the instantiated field.
pub(crate) fn complete_deferred_map<'env>(
    literal: DeferredMapLiteral,
    destination: Option<TypeId>,
    session: &mut impl DeferredExpressionCompletion<'env>,
) -> Result<OwnedExpr, ExpressionParseError> {
    let DeferredMapLiteral {
        shape: _,
        key_shape,
        value_shape,
        entries,
        map_context,
        mismatch_context,
        span,
        value_mode,
    } = literal;

    let entry_count = entries.len() * 2;
    finish_numeric_literal(
        NumericLiteralProgress {
            kind: NumericLiteralKind::Map {
                key_shape,
                value_shape,
                context: map_context,
            },
            destination,
            mismatch_context,
            span,
            value_mode,
            remaining: NumericLiteralRemaining::Map {
                entries: entries.into_iter(),
                value: None,
            },
            forwarded: Vec::with_capacity(entry_count),
            completed: Vec::new(),
            known_keys: HashMap::new(),
            phase: NumericLiteralPhase::Forward,
        },
        None,
        session,
    )
}

// Each frame owns only unfinished work. Child frames remain underneath it on the
// directive stack, so neither completed entries nor numeric producers are replayed.
pub(crate) enum NumericCollectionFrame {
    Literal(NumericLiteralProgress, NumericChild),
    Shape(NumericLiteralProgress, KnownShapeId),
    PendingMember {
        literal: DeferredCollectionLiteral,
        destination: Option<TypeId>,
        member: KnownShapeId,
    },
    Fragment(DeferredExpressionSuffix),
    Entry(
        TypeId,
        ValueReceiverContext,
        TypeMismatchContext,
        NumericChild,
    ),
    Forward(ValueReceiverContext, Option<KnownShapeId>, NumericChild),
    Incomplete(TypeId, TypeMismatchContext),
}

#[derive(Clone, Copy)]
pub(crate) enum NumericChild {
    Fragment,
    Forward,
    Collection,
}

enum NumericLiteralKind {
    Collection {
        element_shape: KnownShapeId,
        context: Option<ExpectedCollectionContext>,
        candidates: Option<[ExpectedCollectionContext; 2]>,
    },
    Map {
        key_shape: KnownShapeId,
        value_shape: KnownShapeId,
        context: Option<ExpectedMapContext>,
    },
}

#[derive(Clone, Copy)]
enum NumericLiteralPhase {
    Forward,
    Entries {
        first: TypeId,
        second: Option<TypeId>,
    },
}

enum NumericLiteralRemaining {
    Values(std::vec::IntoIter<DeferredLiteralValue>),
    Map {
        entries: std::vec::IntoIter<DeferredMapEntry>,
        value: Option<DeferredLiteralValue>,
    },
}

impl NumericLiteralRemaining {
    fn next(&mut self) -> Option<DeferredLiteralValue> {
        match self {
            Self::Values(values) => values.next(),
            Self::Map { entries, value } => {
                if value.is_some() {
                    return value.take();
                }
                let entry = entries.next()?;
                *value = Some(entry.value);
                Some(entry.key)
            }
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Values(values) => values.len(),
            Self::Map { entries, value } => entries.len() * 2 + usize::from(value.is_some()),
        }
    }
}

pub(crate) struct NumericLiteralProgress {
    kind: NumericLiteralKind,
    destination: Option<TypeId>,
    mismatch_context: TypeMismatchContext,
    span: Option<SourceSpan>,
    value_mode: ValueMode,
    remaining: NumericLiteralRemaining,
    forwarded: Vec<DeferredLiteralValue>,
    completed: Vec<ExprId>,
    known_keys: KnownMapKeys,
    phase: NumericLiteralPhase,
}

fn resume_numeric_child<'env>(
    session: &mut impl DeferredExpressionCompletion<'env>,
    child: NumericChild,
) -> CollectionParseResult<OwnedExpr> {
    let nested = session
        .session_services()
        .context
        .directive_frame_if(|frame| matches!(frame, DirectiveFrame::NumericCollection(_)));
    if let Some(DirectiveFrame::NumericCollection(frame)) = nested {
        return resume_deferred_collection(*frame, session);
    }
    match child {
        NumericChild::Fragment => session.resume_fragment(),
        NumericChild::Forward => session.resume_forward_producer(),
        NumericChild::Collection => Err(DirectiveFrame::wrong_owner().into()),
    }
}

pub(crate) fn resume_deferred_collection<'env>(
    frame: NumericCollectionFrame,
    session: &mut impl DeferredExpressionCompletion<'env>,
) -> CollectionParseResult<OwnedExpr> {
    match frame {
        NumericCollectionFrame::Literal(progress, child) => {
            match resume_numeric_child(session, child) {
                Ok(expression) => finish_numeric_literal(progress, Some(expression), session),
                Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                    wait.frames.push(DirectiveFrame::NumericCollection(Box::new(
                        NumericCollectionFrame::Literal(progress, child),
                    )));
                    Err(ExpressionParseError::DirectiveOperand(wait))
                }
                Err(error) => Err(error),
            }
        }
        NumericCollectionFrame::Shape(progress, shape) => {
            match session.resume_settle_forward_producers(shape) {
                Ok(()) => finish_numeric_literal(progress, None, session),
                Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                    wait.frames.push(DirectiveFrame::NumericCollection(Box::new(
                        NumericCollectionFrame::Shape(progress, shape),
                    )));
                    Err(ExpressionParseError::DirectiveOperand(wait))
                }
                Err(error) => Err(error),
            }
        }
        NumericCollectionFrame::PendingMember {
            literal,
            destination,
            member,
        } => match session.resume_settle_forward_producers(member) {
            Ok(()) => complete_deferred_collection(literal, destination, session),
            Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                wait.frames.push(DirectiveFrame::NumericCollection(Box::new(
                    NumericCollectionFrame::PendingMember {
                        literal,
                        destination,
                        member,
                    },
                )));
                Err(ExpressionParseError::DirectiveOperand(wait))
            }
            Err(error) => Err(error),
        },
        NumericCollectionFrame::Fragment(suffix) => {
            let result = resume_numeric_child(session, NumericChild::Fragment);
            let expression = DirectiveFrame::retain(result, || {
                DirectiveFrame::NumericCollection(Box::new(NumericCollectionFrame::Fragment(
                    suffix,
                )))
            })?;
            let services = session.session_services();
            apply_completed_handling_suffix(
                expression,
                suffix,
                services.context,
                services.type_interner,
                services.expression_builder,
            )
        }
        NumericCollectionFrame::Entry(side_type, receiver, mismatch, child) => {
            let result = resume_numeric_child(session, child);
            let expression = DirectiveFrame::retain(result, || {
                DirectiveFrame::NumericCollection(Box::new(NumericCollectionFrame::Entry(
                    side_type, receiver, mismatch, child,
                )))
            })?;
            finish_completed_entry(session, expression, side_type, receiver, mismatch)
        }
        NumericCollectionFrame::Forward(receiver, shape, child) => {
            let result = resume_numeric_child(session, child);
            let expression = DirectiveFrame::retain(result, || {
                DirectiveFrame::NumericCollection(Box::new(NumericCollectionFrame::Forward(
                    receiver, shape, child,
                )))
            })?;
            finish_forward_expression(session, expression, receiver, shape)?;
            Ok(expression)
        }
        NumericCollectionFrame::Incomplete(side_type, mismatch) => {
            let result = resume_numeric_child(session, NumericChild::Collection);
            let expression = DirectiveFrame::retain(result, || {
                DirectiveFrame::NumericCollection(Box::new(NumericCollectionFrame::Incomplete(
                    side_type, mismatch,
                )))
            })?;
            let services = session.session_services();
            Ok(coerce_expression_to_explicit_type_boundary(
                expression,
                side_type,
                services.type_interner.environment(),
                mismatch,
                services.expression_builder,
            )?)
        }
    }
}

fn finish_numeric_literal<'env>(
    mut progress: NumericLiteralProgress,
    resumed: Option<OwnedExpr>,
    session: &mut impl DeferredExpressionCompletion<'env>,
) -> CollectionParseResult<OwnedExpr> {
    if let Some(expression) = resumed {
        match progress.phase {
            NumericLiteralPhase::Forward => progress
                .forwarded
                .push(DeferredLiteralValue::Ready(expression.id())),
            NumericLiteralPhase::Entries { first, second } => {
                progress.completed.push(expression.id());
                validate_completed_map_key(&mut progress, first, second, session)?;
            }
        }
    }
    loop {
        if let Some(value) = progress.remaining.next() {
            let position = match progress.phase {
                NumericLiteralPhase::Forward => progress.forwarded.len(),
                NumericLiteralPhase::Entries { .. } => progress.completed.len(),
            };
            let map_key =
                matches!(&progress.kind, NumericLiteralKind::Map { .. }) && position % 2 == 0;
            let receiver = match &progress.kind {
                NumericLiteralKind::Collection { .. } => ValueReceiverContext::CollectionElement,
                NumericLiteralKind::Map { .. } if map_key => ValueReceiverContext::MapKey,
                NumericLiteralKind::Map { .. } => ValueReceiverContext::MapValue,
            };
            match progress.phase {
                NumericLiteralPhase::Forward => {
                    let explicit = match &progress.kind {
                        NumericLiteralKind::Collection { context, .. } => {
                            context.map(|c| c.element_type_id)
                        }
                        NumericLiteralKind::Map { context, .. } => context.as_ref().map(|c| {
                            if map_key {
                                c.key_type_id
                            } else {
                                c.value_type_id
                            }
                        }),
                    };
                    let child = match &value {
                        DeferredLiteralValue::Forward { .. } => NumericChild::Forward,
                        _ => NumericChild::Fragment,
                    };
                    match complete_forward_value(session, value, explicit, receiver) {
                        Ok(value) => progress.forwarded.push(value),
                        Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                            wait.frames.push(DirectiveFrame::NumericCollection(Box::new(
                                NumericCollectionFrame::Literal(progress, child),
                            )));
                            return Err(ExpressionParseError::DirectiveOperand(wait));
                        }
                        Err(error) => return Err(error),
                    }
                }
                NumericLiteralPhase::Entries { first, second } => {
                    let side_type = if map_key {
                        first
                    } else {
                        second.unwrap_or(first)
                    };
                    let mismatch = if second.is_some() {
                        literal_entry_mismatch_context(progress.mismatch_context, receiver)
                    } else {
                        progress.mismatch_context
                    };
                    let child = match &value {
                        DeferredLiteralValue::Forward { .. } => NumericChild::Forward,
                        DeferredLiteralValue::Incomplete(_) => NumericChild::Collection,
                        _ => NumericChild::Fragment,
                    };
                    match complete_entry_value(session, value, side_type, receiver, mismatch) {
                        Ok(value) => {
                            progress.completed.push(value.id());
                            validate_completed_map_key(&mut progress, first, second, session)?;
                        }
                        Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                            wait.frames.push(DirectiveFrame::NumericCollection(Box::new(
                                NumericCollectionFrame::Literal(progress, child),
                            )));
                            return Err(ExpressionParseError::DirectiveOperand(wait));
                        }
                        Err(error) => return Err(error),
                    }
                }
            }
            continue;
        }

        if matches!(progress.phase, NumericLiteralPhase::Forward) {
            let (first_shape, second_shape) = match &progress.kind {
                NumericLiteralKind::Collection { element_shape, .. } => (*element_shape, None),
                NumericLiteralKind::Map {
                    key_shape,
                    value_shape,
                    ..
                } => (*key_shape, Some(*value_shape)),
            };
            for shape in [Some(first_shape), second_shape].into_iter().flatten() {
                match session.settle_forward_producers(shape) {
                    Ok(()) => {}
                    Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                        wait.frames.push(DirectiveFrame::NumericCollection(Box::new(
                            NumericCollectionFrame::Shape(progress, shape),
                        )));
                        return Err(ExpressionParseError::DirectiveOperand(wait));
                    }
                    Err(error) => return Err(error),
                }
            }
            let (first, second) = match &mut progress.kind {
                NumericLiteralKind::Collection {
                    element_shape,
                    context,
                    candidates,
                } => {
                    let materialised = session.materialise_shape(*element_shape)?;
                    let selected = candidates.and_then(|candidates| {
                        let services = session.session_services();
                        select_collection_candidate(
                            candidates,
                            materialised,
                            services.type_interner.environment(),
                        )
                    });
                    if let (Some(candidate), Some(span)) = (selected, progress.span) {
                        check_exact_capacity(
                            candidate.fixed_capacity,
                            progress.forwarded.len(),
                            span,
                        )?;
                    }
                    let element = selected.map_or_else(
                        || optional_collection_element(session, progress.destination, materialised),
                        |candidate| candidate.element_type_id,
                    );
                    *context = (*context).or(selected);
                    (element, None)
                }
                NumericLiteralKind::Map {
                    key_shape,
                    value_shape,
                    ..
                } => {
                    let key = session.materialise_shape(*key_shape)?;
                    let value = session.materialise_shape(*value_shape)?;
                    let (key, value) =
                        optional_map_sides(session, progress.destination, key, value);
                    (key, Some(value))
                }
            };
            progress.remaining = NumericLiteralRemaining::Values(
                std::mem::take(&mut progress.forwarded).into_iter(),
            );
            progress.completed = Vec::with_capacity(progress.remaining.len());
            progress.phase = NumericLiteralPhase::Entries { first, second };
            continue;
        }
        let NumericLiteralPhase::Entries { first, second } = progress.phase else {
            unreachable!()
        };
        let services = session.session_services();
        return match progress.kind {
            NumericLiteralKind::Collection { context, .. } => build_collection_expression(
                progress.completed,
                first,
                context,
                progress.span,
                progress.value_mode,
                services.type_interner,
                services.expression_builder,
            ),
            NumericLiteralKind::Map { context, .. } => {
                let value_type = second
                    .ok_or_else(|| internal_literal_error("map literal lost its value type"))?;
                let mut entries = Vec::with_capacity(progress.completed.len() / 2);
                let mut values = progress.completed.into_iter();
                while let Some(key) = values.next() {
                    let value = values
                        .next()
                        .ok_or_else(|| internal_literal_error("map literal lost its value"))?;
                    entries.push(MapEntry { key, value });
                }
                build_map_expression(
                    entries,
                    first,
                    value_type,
                    context,
                    progress.span,
                    progress.value_mode,
                    services.type_interner,
                    services.expression_builder,
                )
            }
        };
    }
}

fn validate_completed_map_key<'env>(
    progress: &mut NumericLiteralProgress,
    key_type: TypeId,
    value_type: Option<TypeId>,
    session: &mut impl DeferredExpressionCompletion<'env>,
) -> CollectionParseResult<()> {
    if value_type.is_some() && progress.completed.len().is_multiple_of(2) {
        let key = progress.completed[progress.completed.len() - 2];
        let services = session.session_services();
        validate_map_key_entry(
            services.expression_builder.view(key)?,
            key_type,
            services.context,
            services.type_interner,
            services.const_values,
            services.string_table,
            &mut progress.known_keys,
        )?;
    }
    Ok(())
}

/// Returns the collection element a consumer destination asks a raw entry to take.
///
/// WHAT: `destination` is the collection type the consumer chose, optionally inside an optional envelope.
///       Its element replaces `element` only when it is `element` with an optional wrap at each raw nesting level.
/// WHY: a constructor's optional template slot (`[T?]` or `[[T?]]`) is the only place the `?` lives. A raw
///      literal entry takes those wraps, so nested entries materialise at the authored field type. Typed
///      entries never match here, because they coerce to the element and an aggregate does not gain a `?`.
fn optional_collection_element<'env>(
    session: &mut impl DeferredExpressionCompletion<'env>,
    destination: Option<TypeId>,
    element: TypeId,
) -> TypeId {
    let Some(destination) = destination else {
        return element;
    };
    let services = session.session_services();
    let environment = services.type_interner.environment();
    let destination = environment
        .option_inner_type(destination)
        .unwrap_or(destination);
    let Some(destination_element) = environment
        .collection_shape(destination)
        .map(|shape| shape.element_type)
    else {
        return element;
    };
    optional_entry_destination(environment, destination_element, element)
}

/// Returns the map key and value a consumer destination asks a raw literal to take.
///
/// WHAT: `destination` is the map type the consumer chose, optionally inside an optional envelope. The value is
///       replaced only when the destination key is the materialised key and its value is the materialised value
///       with an optional wrap at each raw nesting level.
/// WHY: as for collections, a key mismatch means the destination does not describe this literal, so neither
///      side changes.
fn optional_map_sides<'env>(
    session: &mut impl DeferredExpressionCompletion<'env>,
    destination: Option<TypeId>,
    key: TypeId,
    value: TypeId,
) -> (TypeId, TypeId) {
    let Some(destination) = destination else {
        return (key, value);
    };
    let services = session.session_services();
    let environment = services.type_interner.environment();
    let destination = environment
        .option_inner_type(destination)
        .unwrap_or(destination);
    let Some(shape) = environment.map_shape(destination) else {
        return (key, value);
    };
    if shape.key_type != key {
        return (key, value);
    }
    (
        key,
        optional_entry_destination(environment, shape.value_type, value),
    )
}

/// Returns `destination_entry` when it describes `entry` with optional wraps at its raw nesting levels.
///
/// WHAT: `destination_entry` is the element or value type the consumer chose. It is returned only when
///       `optional_entry_matches` accepts it, otherwise `entry` stays.
/// WHY: returning the destination type itself, rather than rebuilding it, lets the nested literal's own
///      destination check see the same type the outer entry was completed against.
fn optional_entry_destination(
    environment: &TypeEnvironment,
    destination_entry: TypeId,
    entry: TypeId,
) -> TypeId {
    if optional_entry_matches(environment, destination_entry, entry) {
        destination_entry
    } else {
        entry
    }
}

/// Reports whether `destination_entry` is `entry` with one optional wrap at each raw nesting level.
///
/// WHAT: a destination matches when it equals `entry`, when its payload (after one envelope) equals `entry`,
///       or when both are collections or both are maps whose entries match recursively. Collections must share
///       a fixed capacity and maps must share a key type.
/// WHY: only raw literal structure recurses. A typed `[U64]` entry does not match `[U64?]` here, so a typed
///      aggregate never becomes an optional-entry aggregate and still fails the field at its own boundary.
fn optional_entry_matches(
    environment: &TypeEnvironment,
    destination_entry: TypeId,
    entry: TypeId,
) -> bool {
    if destination_entry == entry {
        return true;
    }
    let payload = environment
        .option_inner_type(destination_entry)
        .unwrap_or(destination_entry);
    if payload == entry {
        return true;
    }
    if let (Some(destination_shape), Some(entry_shape)) = (
        environment.collection_shape(payload),
        environment.collection_shape(entry),
    ) {
        return destination_shape.fixed_capacity == entry_shape.fixed_capacity
            && optional_entry_matches(
                environment,
                destination_shape.element_type,
                entry_shape.element_type,
            );
    }
    if let (Some(destination_shape), Some(entry_shape)) =
        (environment.map_shape(payload), environment.map_shape(entry))
    {
        return destination_shape.key_type == entry_shape.key_type
            && optional_entry_matches(
                environment,
                destination_shape.value_type,
                entry_shape.value_type,
            );
    }
    false
}

// ------------------------
//  Shared literal entries
// ------------------------

/// Which expression boundary a literal entry stops at.
#[derive(Clone, Copy)]
enum EntryEnd {
    /// A collection item or a map key: stops before `->`, `,` or `]`.
    ItemOrKey,
    /// A map value can own catch recovery.
    Value,
}

/// Expected-type state for one literal entry.
///
/// WHY: a side whose type is still unknown is parsed with `Infer`, while a known side passes its
///      type down so nested literals and numeric recipes resolve against it.
struct EntryExpectation {
    expected_type: ExpectedType,
    cast_target_context: CastTargetContext,
    expected_types: Vec<TypeId>,
    mismatch_context: TypeMismatchContext,
    ordered: Option<OrderedLiteralContext>,
    waiting: Option<WaitingEntry>,
}

struct WaitingEntry {
    declared_type: Option<TypeId>,
    producer_start: usize,
}

impl EntryExpectation {
    fn infer(mismatch_context: TypeMismatchContext) -> Self {
        Self {
            expected_type: ExpectedType::Infer,
            cast_target_context: CastTargetContext::None,
            expected_types: Vec::new(),
            mismatch_context,
            ordered: None,
            waiting: None,
        }
    }
}

/// Builds the expectation for one entry from its side's known type, if any.
fn side_expectation(
    side: &mut LiteralSide,
    resources: &mut ExpressionParseResources<'_, '_, '_>,
) -> EntryExpectation {
    if side.waiting_field {
        let start = *side.waiting_producer_start.get_or_insert_with(|| {
            resources
                .scope_context
                .numeric_state()
                .forward_producer_checkpoint()
        });
        let mut expectation = EntryExpectation::infer(side.mismatch_context);
        expectation.waiting = Some(WaitingEntry {
            declared_type: side.known_type,
            producer_start: start,
        });
        return expectation;
    }
    match side.known_type {
        Some(type_id) => EntryExpectation {
            expected_type: parse_expectation_for_type_id(
                type_id,
                resources.type_interner.environment(),
            ),
            cast_target_context: cast_target_context_for_type_id(
                type_id,
                resources.type_interner.environment(),
                resources.string_table,
                resources.path_fork,
            ),
            expected_types: vec![type_id],
            mismatch_context: side.mismatch_context,
            ordered: None,
            waiting: None,
        },
        None => EntryExpectation::infer(side.mismatch_context),
    }
}

/// Parses one literal entry, retaining a pending numeric fragment instead of failing.
///
/// The literal captures unfinished producers regardless of whether `retain` also
/// keeps literal-only recipes for peer inference.
fn parse_literal_entry(
    resources: &mut ExpressionParseResources<'_, '_, '_>,
    expectation: &mut EntryExpectation,
    end: EntryEnd,
    retain: NumericFragmentRetention,
) -> CollectionParseResult<DeferredLiteralValue> {
    let ExpressionParseResources {
        token_stream,
        scope_context: context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
        ..
    } = resources;
    // A source directive cannot begin a literal entry. Route it to the
    // shared wrong-target diagnostic if the expression reaches one.
    if token_stream.current_tag() == TokenTag::STYLE_DIRECTIVE {
        return Err(source_directive_wrong_target_error(
            token_stream,
            string_table,
        )?);
    }

    let mut entry_context = context.new_child_expression(expectation.expected_types.clone());
    // Propagate the parent context kind so that constant-context restrictions apply to entries.
    entry_context.kind = context.kind.clone();

    // Entries are read as immutable owned values: a literal copies each element from its source, so
    // an entry's access follows its source rather than the container's mutability.
    let entry_value_mode = ValueMode::ImmutableOwned;
    let resources = ExpressionParseResources {
        token_stream,
        scope_context: &entry_context,
        type_interner,
        expression_builder,
        const_values,
        expected_type: &mut expectation.expected_type,
        cast_target_context: &mut expectation.cast_target_context,
        value_mode: &entry_value_mode,
        string_table,
        path_fork,
    };
    // A whole bracket operand needs no expression operators or postfix handling.
    // Its receiving literal can keep an incomplete row without a numeric deferral.
    let waiting_field = expectation.waiting.is_some();
    if (matches!(*resources.expected_type, ExpectedType::Infer)
        || expectation
            .ordered
            .as_ref()
            .is_some_and(OrderedLiteralContext::accepts_bracket))
        && let Some((opening, end)) = whole_literal_entry(resources.token_stream, waiting_field)
    {
        let start = resources.token_stream.position();
        if opening != start {
            resources.token_stream.set_position(opening)?;
        }
        if matches!(
            resources.token_stream.current_tag(),
            TokenTag::NONE_LITERAL | TokenTag::STRING_SLICE_LITERAL
        ) {
            let literal = if resources.token_stream.current_tag() == TokenTag::NONE_LITERAL {
                WaitingFieldLiteral::Absent
            } else {
                WaitingFieldLiteral::Quoted(crate::compiler_frontend::ast::expressions::parse_expression_literals::quoted_text(resources.token_stream,resources.string_table)?)
            };
            let span = Some(resources.token_stream.current_span());
            resources.token_stream.set_position(end)?;
            return Ok(DeferredLiteralValue::Fragment(deferred_numeric_expression(
                vec![ExpressionRpnItem::PendingNumericExpression {
                    expression: Box::new(DeferredExpression::WaitingFieldLiteral(literal)),
                    span,
                }],
                ExpectedType::Infer,
                entry_value_mode,
                span,
                DeferredExpressionSuffix::None,
            )));
        }
        let head = classify_value_bracket(
            resources.token_stream,
            resources.string_table,
            TemplateHeadLookup {
                context: resources.scope_context,
                expression_builder: resources.expression_builder,
                const_values: resources.const_values,
                path_fork: resources.path_fork,
                environment: resources.type_interner.environment(),
            },
        )?;
        if !head.uses_template_construction() {
            let span = Some(resources.token_stream.current_span());
            let token_stream = &mut *resources.token_stream;
            // The bracket can project declared slot types without treating the full
            // application as known by the enclosing expression.
            let mut expected_type = expectation
                .waiting
                .as_ref()
                .and_then(|entry| entry.declared_type)
                .map_or(*resources.expected_type, ExpectedType::Known);
            let literal = parse_bracket_literal(
                ExpressionParseResources {
                    token_stream: &mut *token_stream,
                    expected_type: &mut expected_type,
                    ..resources
                },
                &head,
                expectation.mismatch_context,
                retain,
                expectation.ordered,
                waiting_field,
            )?;
            while token_stream.position() < end {
                token_stream.advance();
            }
            return Ok(retain_bracket_entry(literal, span));
        }
        if opening != start {
            resources.token_stream.set_position(start)?;
        }
    }

    let mut input = match end {
        EntryEnd::ItemOrKey => ExpressionParseInput::without_boundary_catch(resources, false),
        EntryEnd::Value => ExpressionParseInput::ordinary(resources, false),
    }
    .with_mismatch_context(expectation.mismatch_context);
    input.ordered_literal_receiver = expectation.ordered;
    if let Some(entry) = &expectation.waiting {
        let receiver = match end {
            EntryEnd::ItemOrKey => WaitingElementContext::Stored(entry.declared_type),
            EntryEnd::Value => WaitingElementContext::MapValue(entry.declared_type),
        };
        input =
            input.with_generic_call_receiver(GenericCallExpectedContext::WaitingElement(receiver));
    } else if matches!(end, EntryEnd::ItemOrKey)
        && let [slot] = expectation.expected_types.as_slice()
    {
        input = input.with_generic_call_receiver(GenericCallExpectedContext::PostfixResult(*slot));
    }
    // The literal owns each complete entry. Nested producers must retain their own syntax before
    // the entry can retain the whole value, so a non-owning child deferral still propagates.
    let mut input = input.with_numeric_deferral_owner();
    input.numeric_retention = if waiting_field {
        NumericFragmentRetention::AllPending
    } else {
        retain
    };

    let parsed = match end {
        EntryEnd::ItemOrKey => create_complete_expression_until(
            input,
            &[TokenTag::ARROW, TokenTag::COMMA, TokenTag::TEMPLATE_CLOSE],
        ),
        EntryEnd::Value => create_expression_with_trailing_newline_policy(input),
    };

    match parsed {
        Ok(expression) => Ok(DeferredLiteralValue::Ready(expression.id())),
        // Retain only the complete entry, never a nested argument that lost its enclosing producer.
        Err(ExpressionParseError::NumericDeferral(deferral)) if deferral.complete_fragment => {
            let NumericDeferral {
                items,
                expected,
                value_mode,
                span,
                suffix,
                complete_fragment: _,
            } = *deferral;
            let fragment = deferred_numeric_expression(items, expected, value_mode, span, suffix);
            if let Some(entry) = &expectation.waiting {
                let mut state = context.numeric_state_mut();
                return Ok(DeferredLiteralValue::WaitingFieldFragment {
                    fragment,
                    authored_order: state.take_authored_order(),
                    producers: entry.producer_start..state.forward_producer_checkpoint(),
                });
            }
            if retain == NumericFragmentRetention::ConstantElement
                && fragment.items.iter().all(item_is_literal_recipe_shape)
                && raw_fragment_result_is_independently_fixed(
                    &fragment.items,
                    NumericFamily::of_items(&fragment.items),
                )
            {
                // Comparisons and divisions containing `//` have already completed.
                // The result contributes the floating default to raw siblings,
                // while the operands keep their own whole-number spelling.
                let mut state = context.numeric_state_mut();
                let class = state.create_class()?;
                state.note_class_family(class, NumericFamily::Decimal);
                let shape = state.intern_shape(KnownShape::Numeric(class))?;
                return Ok(DeferredLiteralValue::WholeDivision { fragment, shape });
            }
            Ok(DeferredLiteralValue::Fragment(fragment))
        }
        Err(error) => Err(error),
    }
}

fn retain_bracket_entry(literal: BracketLiteral, span: Option<SourceSpan>) -> DeferredLiteralValue {
    match literal {
        BracketLiteral::Ready(value) => DeferredLiteralValue::Ready(value.id()),
        BracketLiteral::Incomplete(value) => DeferredLiteralValue::Incomplete(value),
        BracketLiteral::Retained(expression) => {
            DeferredLiteralValue::Fragment(deferred_numeric_expression(
                vec![ExpressionRpnItem::PendingNumericExpression {
                    expression: Box::new(expression),
                    span,
                }],
                ExpectedType::Infer,
                ValueMode::ImmutableOwned,
                span,
                DeferredExpressionSuffix::None,
            ))
        }
    }
}

/// Finds a standalone bracket or waiting absence through transparent parentheses.
/// Operators and postfixes at any group depth leave the entry to expression parsing.
fn whole_literal_entry(cursor: &AstCursor<'_>, waiting_field: bool) -> Option<(usize, usize)> {
    let mut opening = cursor.position();
    let mut groups = 0;
    while cursor.token_ref_at(opening)?.tag() == TokenTag::OPEN_PARENTHESIS {
        groups += 1;
        opening += 1;
        while cursor.token_ref_at(opening)?.tag() == TokenTag::NEWLINE {
            opening += 1;
        }
    }
    let mut next = match cursor.token_ref_at(opening)?.tag() {
        TokenTag::TEMPLATE_HEAD => cursor.bracket_closer_position(opening)? + 1,
        TokenTag::NONE_LITERAL | TokenTag::STRING_SLICE_LITERAL if waiting_field => opening + 1,
        _ => return None,
    };
    loop {
        match cursor.token_ref_at(next)?.tag() {
            TokenTag::NEWLINE => {}
            TokenTag::CLOSE_PARENTHESIS if groups > 0 => groups -= 1,
            TokenTag::COMMA | TokenTag::TEMPLATE_CLOSE if groups == 0 => {
                return Some((opening, next));
            }
            TokenTag::ARROW if waiting_field && groups == 0 => return Some((opening, next)),
            _ => return None,
        }
        next += 1;
    }
}

fn receiving_literal_type(environment: &TypeEnvironment, type_id: TypeId) -> TypeId {
    // An optional receiver supplies the container shape; the receiving boundary
    // wraps the completed literal as a present value.
    environment.option_inner_type(type_id).unwrap_or(type_id)
}

fn collection_literal_context(
    environment: &TypeEnvironment,
    type_id: TypeId,
) -> Option<ExpectedCollectionContext> {
    let shape = environment.collection_shape(type_id)?;
    Some(ExpectedCollectionContext {
        collection_type_id: type_id,
        element_type_id: shape.element_type,
        fixed_capacity: shape.fixed_capacity,
    })
}

fn map_literal_context(
    environment: &TypeEnvironment,
    type_id: TypeId,
) -> Option<ExpectedMapContext> {
    let shape = environment.map_shape(type_id)?;
    Some(ExpectedMapContext {
        key_type_id: shape.key_type,
        value_type_id: shape.value_type,
        map_type_id: Some(type_id),
    })
}

struct LiteralSite {
    pending_member: Option<KnownShapeId>,
    opening_span: SourceSpan,
    mismatch_context: TypeMismatchContext,
    value_mode: ValueMode,
    is_empty: bool,
    waiting_field: bool,
}

/// Type and shape state for one side of a literal (a collection element, or a map key or value).
///
/// WHAT: `known_type` is the declared type or the first entry's concrete type. A waiting side
///       uses an unresolved declared type only as a shape hint, not as inference evidence.
///       `shape` exists only once a pending numeric fragment joins an ordinary side.
/// WHY: plain entries stay on the fast path with no known-shape graph. Only literals that actually
///      defer build shapes, and an unknown side never stores a sentinel type.
///
/// Invariant: when `known_type` is `Some` and `shape` is `Some`, the shape's concrete leaf is the
/// known type and fragments contribute receiver witnesses only.
struct LiteralSide {
    known_type: Option<TypeId>,
    shape: Option<KnownShapeId>,
    /// A partially typed map supplies its key before a sibling supplies its value.
    incomplete_map_key: Option<KnownShapeId>,
    first_empty_collection: Option<SourceSpan>,
    has_incomplete_numeric_entry: bool,
    receiver: ValueReceiverContext,
    waiting_field: bool,
    /// Keep the beginning of this entry across directive waits in its parser.
    waiting_producer_start: Option<usize>,
    /// The mismatch context this side reports when an entry keeps the wrong type.
    mismatch_context: TypeMismatchContext,
}

impl LiteralSide {
    fn new(
        known_type: Option<TypeId>,
        receiver: ValueReceiverContext,
        site: &LiteralSite,
        environment: &TypeEnvironment,
    ) -> Self {
        // A slot independent of the pending application keeps its ordinary receiving context.
        let waiting_field = site.waiting_field
            && known_type.is_none_or(|type_id| environment.contains_generic_parameter(type_id));
        Self {
            known_type,
            shape: None,
            incomplete_map_key: None,
            first_empty_collection: None,
            has_incomplete_numeric_entry: false,
            receiver,
            waiting_field,
            waiting_producer_start: None,
            mismatch_context: literal_entry_mismatch_context(site.mismatch_context, receiver),
        }
    }
}

/// Refine an enclosing receiving context to the literal slot an entry occupies.
///
/// WHAT: gives collection elements, map keys and map values their own mismatch context, and keeps
///       the enclosing `catch` recovery visible for every nested slot.
/// WHY: the entry check runs before the literal reaches its receiver, so it must report the slot
///      the author wrote and still name the recovery that owns the whole value.
fn literal_entry_mismatch_context(
    enclosing_context: TypeMismatchContext,
    receiver: ValueReceiverContext,
) -> TypeMismatchContext {
    if enclosing_context == TypeMismatchContext::RoutedSlotLiteralEntry {
        return enclosing_context;
    }
    let recovered = enclosing_context.is_catch_recovery();
    match receiver {
        ValueReceiverContext::CollectionElement if recovered => {
            TypeMismatchContext::CatchRecoveryCollectionElement
        }
        ValueReceiverContext::MapKey if recovered => TypeMismatchContext::CatchRecoveryMapKey,
        ValueReceiverContext::MapValue if recovered => TypeMismatchContext::CatchRecoveryMapValue,
        ValueReceiverContext::CollectionElement => TypeMismatchContext::CollectionElement,
        ValueReceiverContext::MapKey => TypeMismatchContext::MapKey,
        ValueReceiverContext::MapValue => TypeMismatchContext::MapValue,
        _ => enclosing_context,
    }
}

pub(crate) struct CollectionBuild {
    element: LiteralSide,
    entries: CollectionEntries,
    has_whole_division: bool,
}

pub(crate) struct MapBuild {
    pending_key: Option<DeferredLiteralValue>,
    key: LiteralSide,
    value: LiteralSide,
    known_keys: KnownMapKeys,
    entries: MapEntries,
}

impl CollectionBuild {
    fn new(element: Option<TypeId>, site: &LiteralSite, environment: &TypeEnvironment) -> Self {
        Self {
            element: LiteralSide::new(
                element,
                ValueReceiverContext::CollectionElement,
                site,
                environment,
            ),
            entries: CollectionEntries::Ready(Vec::new()),
            has_whole_division: false,
        }
    }
}

impl MapBuild {
    fn new(
        map: Option<&ExpectedMapContext>,
        site: &LiteralSite,
        environment: &TypeEnvironment,
    ) -> Self {
        Self {
            pending_key: None,
            key: LiteralSide::new(
                map.map(|shape| shape.key_type_id),
                ValueReceiverContext::MapKey,
                site,
                environment,
            ),
            value: LiteralSide::new(
                map.map(|shape| shape.value_type_id),
                ValueReceiverContext::MapValue,
                site,
                environment,
            ),
            known_keys: HashMap::new(),
            entries: MapEntries::Ready(Vec::new()),
        }
    }
}

/// Element entries of one collection literal while it is parsed.
///
/// WHAT: `Ready` holds fully typed child `ExprId`s. `Deferred` holds entries once a numeric fragment
///       has joined the element side; the earlier ready entries move into it, in order, at that point.
/// WHY: a literal without pending numeric entries never allocates the deferred record, and a literal
///      that defers pays for exactly one transition.
enum CollectionEntries {
    Ready(Vec<ExprId>),
    Deferred(Vec<DeferredLiteralValue>),
}

impl CollectionEntries {
    fn len(&self) -> usize {
        match self {
            Self::Ready(items) => items.len(),
            Self::Deferred(items) => items.len(),
        }
    }

    fn push(&mut self, value: DeferredLiteralValue) {
        match self {
            Self::Deferred(items) => items.push(value),
            Self::Ready(items) => match value {
                DeferredLiteralValue::Ready(expression) => items.push(expression),
                value => {
                    let mut deferred: Vec<DeferredLiteralValue> = std::mem::take(items)
                        .into_iter()
                        .map(DeferredLiteralValue::Ready)
                        .collect();
                    deferred.push(value);
                    *self = Self::Deferred(deferred);
                }
            },
        }
    }

    fn into_deferred(self) -> Vec<DeferredLiteralValue> {
        match self {
            Self::Ready(items) => items.into_iter().map(DeferredLiteralValue::Ready).collect(),
            Self::Deferred(items) => items,
        }
    }
}

/// Entries of one map literal while it is parsed, with the same transition as `CollectionEntries`.
enum MapEntries {
    Ready(Vec<MapEntry>),
    Deferred(Vec<DeferredMapEntry>),
}

impl MapEntries {
    fn push(&mut self, key: DeferredLiteralValue, value: DeferredLiteralValue) {
        match self {
            Self::Deferred(entries) => entries.push(DeferredMapEntry { key, value }),
            Self::Ready(entries) => match (key, value) {
                (DeferredLiteralValue::Ready(key), DeferredLiteralValue::Ready(value)) => {
                    entries.push(MapEntry { key, value });
                }
                (key, value) => {
                    let mut deferred: Vec<DeferredMapEntry> = std::mem::take(entries)
                        .into_iter()
                        .map(|entry| DeferredMapEntry {
                            key: DeferredLiteralValue::Ready(entry.key),
                            value: DeferredLiteralValue::Ready(entry.value),
                        })
                        .collect();
                    deferred.push(DeferredMapEntry { key, value });
                    *self = Self::Deferred(deferred);
                }
            },
        }
    }

    fn into_deferred(self) -> Vec<DeferredMapEntry> {
        match self {
            Self::Ready(entries) => entries
                .into_iter()
                .map(|entry| DeferredMapEntry {
                    key: DeferredLiteralValue::Ready(entry.key),
                    value: DeferredLiteralValue::Ready(entry.value),
                })
                .collect(),
            Self::Deferred(entries) => entries,
        }
    }
}

fn intern_concrete_shape(
    context: &ScopeContext,
    type_id: TypeId,
    span: Option<SourceSpan>,
) -> CollectionParseResult<KnownShapeId> {
    context
        .numeric_state_mut()
        .intern_shape(KnownShape::Concrete { type_id, span })
}

fn internal_literal_error(message: &'static str) -> ExpressionParseError {
    ExpressionParseError::Infrastructure(
        InfrastructureFailure::internal(CompilerStage::AstConstruction, message).into(),
    )
}

fn unclosed_literal(
    resources: &mut ExpressionParseResources<'_, '_, '_>,
    opening_span: SourceSpan,
) -> ExpressionParseError {
    token_lexical::unexpected_end_of_file(
        Some(resources.string_table.intern("]")),
        Some(resources.token_stream.current_span()),
    )
    .with_label(
        Some(opening_span),
        Some(LabelDraftMessage::UnclosedDelimiterStartsHere),
    )
    .into()
}

/// Joins one incoming shape into a side, creating the side's shape on first use.
fn join_side_shape(
    context: &ScopeContext,
    type_interner: &AstTypeInterner<'_>,
    side: &mut LiteralSide,
    incoming: KnownShapeId,
) -> CollectionParseResult<()> {
    if let Some(key) = side.incomplete_map_key {
        join_incomplete_map_key(context, type_interner, key, incoming);
    }
    match side.shape {
        Some(existing) => {
            union_shape_classes(
                &mut context.numeric_state_mut(),
                type_interner.environment(),
                existing,
                incoming,
            );
        }
        None => {
            let shape = match side.known_type {
                Some(type_id) => {
                    let concrete = intern_concrete_shape(context, type_id, None)?;
                    union_shape_classes(
                        &mut context.numeric_state_mut(),
                        type_interner.environment(),
                        concrete,
                        incoming,
                    );
                    concrete
                }
                None => incoming,
            };
            side.shape = Some(shape);
        }
    }

    Ok(())
}

fn nested_incomplete_map_key(entries: &IncompleteBracketEntries) -> Option<KnownShapeId> {
    match entries {
        IncompleteBracketEntries::Map { key_shape, .. } => *key_shape,
        IncompleteBracketEntries::Collection { elements, .. } => {
            elements.iter().find_map(|element| match element {
                DeferredLiteralValue::Incomplete(inner) => {
                    nested_incomplete_map_key(&inner.entries)
                }
                _ => None,
            })
        }
    }
}

fn join_incomplete_map_key(
    context: &ScopeContext,
    type_interner: &AstTypeInterner<'_>,
    partial_key: KnownShapeId,
    mut incoming: KnownShapeId,
) {
    let environment = type_interner.environment();
    let mut state = context.numeric_state_mut();
    loop {
        match state.shape(incoming) {
            KnownShape::Optional { inner } => incoming = inner,
            KnownShape::Collection { element, .. } => incoming = element,
            KnownShape::Map { key, .. } => {
                union_shape_classes(&mut state, environment, partial_key, key);
                return;
            }
            KnownShape::Concrete { type_id, span } => {
                let received = receiving_literal_type(environment, type_id);
                if let Some(map) = environment.map_shape(received) {
                    register_shape_witness(
                        &mut state,
                        environment,
                        partial_key,
                        map.key_type,
                        span,
                    );
                    return;
                }
                let Some(collection) = environment.collection_shape(received) else {
                    return;
                };
                let element_type = collection.element_type;
                drop(state);
                let Ok(shape) = intern_concrete_shape(context, element_type, span) else {
                    return;
                };
                incoming = shape;
                state = context.numeric_state_mut();
            }
            _ => return,
        }
    }
}

/// Joins one fragment's shape into a side, refusing a join that would retype a pinned whole origin.
///
/// WHAT: a pinned bound whole leaf and a decimal-family peer do not share one class. A refused
///       fragment is not unioned: it stays its own entry and completes against the side's
///       materialised type, which reports any real mismatch at its own span.
/// WHY: the class union merges families unconditionally, so joining a bound whole with a decimal
///      peer would silently turn the integer origin into a decimal.
fn join_fragment_shape(
    context: &ScopeContext,
    type_interner: &AstTypeInterner<'_>,
    side: &mut LiteralSide,
    incoming: KnownShapeId,
) -> CollectionParseResult<()> {
    let refused = match side.shape {
        Some(existing) => shapes_join_refused(
            &mut context.numeric_state_mut(),
            type_interner.environment(),
            existing,
            incoming,
        ),
        None => false,
    };
    if refused {
        return Ok(());
    }

    join_side_shape(context, type_interner, side, incoming)
}

/// Records one settled entry on its side, coercing ready values to a known side type.
///
/// WHAT: the first ready entry fixes an unknown side's type, including when fragments joined the
///       side before it. Those fragments then complete against that type, so the side's shape
///       becomes its concrete leaf. A fragment never fixes the type; it joins the shape and is
///       resolved at completion against the materialised type.
fn settle_side_value(
    side: &mut LiteralSide,
    value: DeferredLiteralValue,
    candidates: Option<[ExpectedCollectionContext; 2]>,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
) -> CollectionParseResult<DeferredLiteralValue> {
    if side.waiting_field {
        // The resolved field, not a peer entry, supplies the exact context of each literal slot.
        side.waiting_producer_start = None;
        return Ok(value);
    }
    match value {
        DeferredLiteralValue::Incomplete(literal) => {
            if let Some(key_shape) = nested_incomplete_map_key(&literal.entries) {
                if let Some(previous_key) = side.incomplete_map_key {
                    union_shape_classes(
                        &mut context.numeric_state_mut(),
                        type_interner.environment(),
                        previous_key,
                        key_shape,
                    );
                } else {
                    side.incomplete_map_key = Some(key_shape);
                }
                if let Some(sibling) = side.shape {
                    join_incomplete_map_key(context, type_interner, key_shape, sibling);
                }
            }
            if !literal.completes_locally() {
                side.has_incomplete_numeric_entry = true;
                if side.shape.is_none()
                    && let Some(type_id) = side.known_type
                {
                    side.shape = Some(intern_concrete_shape(context, type_id, None)?);
                }
            } else if let Some(type_id) = side.known_type {
                return Ok(DeferredLiteralValue::Ready(complete_non_numeric_entry(
                    DeferredLiteralValue::Incomplete(literal),
                    type_id,
                    side.mismatch_context,
                    type_interner,
                    expression_builder,
                )?));
            }
            side.first_empty_collection
                .get_or_insert(literal.missing_element_span);
            Ok(DeferredLiteralValue::Incomplete(literal))
        }
        DeferredLiteralValue::Ready(expression) => {
            let view = expression_builder.view(expression)?;
            view.require_single(side.receiver)?;
            let view_type = view.value_type_id()?;
            let view_span = view.span();
            let expression = match side.known_type {
                Some(type_id) => coerce_expression_to_explicit_type_boundary(
                    expression_builder.own(expression),
                    type_id,
                    type_interner.environment(),
                    side.mismatch_context,
                    expression_builder,
                )?
                .id(),
                None => {
                    let element = candidates
                        .and_then(|candidates| {
                            select_collection_candidate(
                                candidates,
                                view_type,
                                type_interner.environment(),
                            )
                        })
                        .map_or(view_type, |candidate| candidate.element_type_id);
                    let expression = if element == view_type {
                        expression
                    } else {
                        coerce_expression_to_explicit_type_boundary(
                            expression_builder.own(expression),
                            element,
                            type_interner.environment(),
                            side.mismatch_context,
                            expression_builder,
                        )?
                        .id()
                    };
                    side.known_type = Some(element);
                    if let Some(previous_shape) = side.shape {
                        // A ready peer types raw origins but never retypes a pinned whole leaf.
                        register_shape_witness(
                            &mut context.numeric_state_mut(),
                            type_interner.environment(),
                            previous_shape,
                            element,
                            view_span,
                        );
                    }
                    if side.shape.is_some() || side.has_incomplete_numeric_entry {
                        side.shape = Some(intern_concrete_shape(context, element, view_span)?);
                    }
                    return Ok(DeferredLiteralValue::Ready(expression));
                }
            };

            if side.shape.is_some() {
                let view = expression_builder.view(expression)?;
                let incoming = intern_concrete_shape(context, view.value_type_id()?, view.span())?;
                join_side_shape(context, type_interner, side, incoming)?;
            }

            Ok(DeferredLiteralValue::Ready(expression))
        }
        DeferredLiteralValue::WholeDivision { shape, .. } => {
            join_fragment_shape(context, type_interner, side, shape)?;
            Ok(value)
        }
        DeferredLiteralValue::Fragment(fragment) => {
            // A cast back to this side consumes the existing shape. Treating it
            // as a forward producer would feed its own default back as evidence.
            if let Some(ExpressionRpnItem::PendingNumericCast {
                destination: CastDestination::PendingOrderedEntry(shape),
                ..
            }) = single_operand(&fragment.items)
                && Some(*shape) == side.shape
            {
                return Ok(DeferredLiteralValue::Joined {
                    shape: *shape,
                    fragment,
                    forward: false,
                });
            }
            let incoming = fragment_shape(
                context,
                type_interner.environment_mut_for_derived_types(),
                &fragment.items,
                expression_builder,
            )?;
            // Forward facts are read before the join: joining ORs a forward peer's flag into the
            // shared root, which would make a raw literal read as a forward producer.
            let forward_class = context.numeric_state_mut().forward_numeric_class(incoming);
            let forward = shape_has_forward_leaf(&context.numeric_state_mut(), incoming);
            join_fragment_shape(context, type_interner, side, incoming)?;
            // A forward class registers its producer now, so the fragment completes from its
            // natural result before any literal default chooses the class's type.
            match forward_class {
                Some(class) => {
                    let mut typed_errors =
                        fragment_typed_error_summary(expression_builder, &fragment.items)?;
                    typed_errors.record_suffix(fragment.suffix);
                    let producer = context.numeric_state_mut().register_forward_producer(
                        class,
                        incoming,
                        fragment,
                        context.numeric_policy.get(),
                    )?;
                    Ok(DeferredLiteralValue::Forward {
                        producer,
                        typed_errors,
                    })
                }
                None => Ok(DeferredLiteralValue::Joined {
                    fragment,
                    shape: incoming,
                    forward,
                }),
            }
        }
        DeferredLiteralValue::Joined { .. }
        | DeferredLiteralValue::Forward { .. }
        | DeferredLiteralValue::WaitingFieldFragment { .. } => Err(internal_literal_error(
            "literal entry reached inference settlement after routing",
        )),
    }
}

fn known_side_type(side: &LiteralSide) -> CollectionParseResult<TypeId> {
    if side.known_type.is_none()
        && let Some(span) = side.first_empty_collection
    {
        return Err(missing_literal_type_error(span));
    }
    side.known_type.ok_or_else(|| {
        internal_literal_error("literal side reached the ready-literal path without a known type")
    })
}

/// Returns the shape a retained literal side contributes to its deferred record.
fn side_shape_or_concrete(
    side: &LiteralSide,
    context: &ScopeContext,
) -> CollectionParseResult<KnownShapeId> {
    match (side.shape, side.known_type) {
        (Some(shape), _) => Ok(shape),
        (None, Some(type_id)) => intern_concrete_shape(context, type_id, None),
        (None, None) if let Some(span) = side.first_empty_collection => {
            Err(missing_literal_type_error(span))
        }
        (None, None) => Err(internal_literal_error(
            "retained literal side has neither a shape nor a known type",
        )),
    }
}

/// Completes one retained entry against its side's materialised type.
fn complete_entry_value<'env>(
    session: &mut impl DeferredExpressionCompletion<'env>,
    value: DeferredLiteralValue,
    side_type: TypeId,
    receiver: ValueReceiverContext,
    mismatch_context: TypeMismatchContext,
) -> Result<OwnedExpr, ExpressionParseError> {
    let destination = match &value {
        DeferredLiteralValue::WholeDivision { shape, .. } => session.shape_receiver(*shape)?,
        _ => Some(side_type),
    };
    let expression = match value {
        DeferredLiteralValue::Incomplete(literal) if !literal.completes_locally() => {
            return complete_incomplete_numeric_entry(
                session,
                literal,
                side_type,
                mismatch_context,
                ValueMode::ImmutableOwned,
            );
        }
        DeferredLiteralValue::Incomplete(_) => {
            let services = session.session_services();
            let id = complete_non_numeric_entry(
                value,
                side_type,
                mismatch_context,
                services.type_interner,
                services.expression_builder,
            )?;
            return Ok(services.expression_builder.own(id));
        }
        DeferredLiteralValue::Ready(expression) => session
            .session_services()
            .expression_builder
            .own(expression),
        DeferredLiteralValue::Forward { producer, .. } => {
            let result = session.take_forward_producer(producer, None);
            DirectiveFrame::retain(result, || {
                DirectiveFrame::NumericCollection(Box::new(NumericCollectionFrame::Entry(
                    side_type,
                    receiver,
                    mismatch_context,
                    NumericChild::Forward,
                )))
            })?
        }
        DeferredLiteralValue::Fragment(fragment)
        | DeferredLiteralValue::WaitingFieldFragment { fragment, .. }
        | DeferredLiteralValue::WholeDivision { fragment, .. }
        | DeferredLiteralValue::Joined { fragment, .. } => {
            let expected = entry_expectation(session, destination).unwrap_or(ExpectedType::Infer);
            let result = complete_fragment_expression(session, fragment, expected);
            DirectiveFrame::retain(result, || {
                DirectiveFrame::NumericCollection(Box::new(NumericCollectionFrame::Entry(
                    side_type,
                    receiver,
                    mismatch_context,
                    NumericChild::Fragment,
                )))
            })?
        }
    };

    finish_completed_entry(session, expression, side_type, receiver, mismatch_context)
}

fn finish_completed_entry<'env>(
    session: &mut impl DeferredExpressionCompletion<'env>,
    expression: OwnedExpr,
    side_type: TypeId,
    receiver: ValueReceiverContext,
    mismatch_context: TypeMismatchContext,
) -> CollectionParseResult<OwnedExpr> {
    let services = session.session_services();
    services
        .expression_builder
        .view_owned(expression)?
        .require_single(receiver)?;
    coerce_expression_to_explicit_type_boundary(
        expression,
        side_type,
        services.type_interner.environment(),
        mismatch_context,
        services.expression_builder,
    )
    .map_err(ExpressionParseError::from)
}

/// Finish a partially typed literal through the ordinary numeric completion lane.
/// The surrounding side supplies the missing type; any retained entries still
/// resolve against that type rather than defaulting before the sibling is seen.
fn complete_incomplete_numeric_entry<'env>(
    session: &mut impl DeferredExpressionCompletion<'env>,
    literal: IncompleteBracketLiteral,
    side_type: TypeId,
    mismatch_context: TypeMismatchContext,
    value_mode: ValueMode,
) -> CollectionParseResult<OwnedExpr> {
    let mut services = session.session_services();
    let environment = services.type_interner.environment();
    let receiver = receiving_literal_type(environment, side_type);
    let missing_type = || missing_literal_type_error(literal.missing_element_span);
    let span = Some(literal.span);
    let collection = collection_literal_context(environment, receiver);
    let map = map_literal_context(environment, receiver);
    let incompatible = match &literal.entries {
        IncompleteBracketEntries::Collection { elements, .. } => {
            collection.is_none() && !elements.is_empty()
        }
        IncompleteBracketEntries::Map { entries, .. } => map.is_none() && !entries.is_empty(),
    };
    let result = if incompatible && literal.completion == IncompleteLiteralCompletion::WaitingField
    {
        match infer_waiting_bracket(literal, mismatch_context, value_mode, &mut services)? {
            BracketLiteral::Ready(value) => Ok(value),
            BracketLiteral::Incomplete(literal) => {
                Err(missing_literal_type_error(literal.missing_element_span))
            }
            BracketLiteral::Retained(DeferredExpression::Collection(literal)) => {
                complete_deferred_collection(*literal, None, session)
            }
            BracketLiteral::Retained(DeferredExpression::Map(literal)) => {
                complete_deferred_map(*literal, None, session)
            }
            BracketLiteral::Retained(_) => Err(internal_literal_error(
                "ordinary bracket retained a non-bracket expression",
            )),
        }
    } else {
        match literal.entries {
            IncompleteBracketEntries::Collection { elements, .. } => {
                if elements.is_empty()
                    && let Some(diagnostic) =
                        empty_bracket_mismatch(false, collection, map.is_some(), span)
                {
                    return Err(diagnostic.into());
                }
                let context = collection.ok_or_else(missing_type)?;
                check_exact_capacity(context.fixed_capacity, elements.len(), literal.span)?;
                let element_shape =
                    intern_concrete_shape(services.context, context.element_type_id, span)?;
                complete_deferred_collection(
                    DeferredCollectionLiteral {
                        shape: None,
                        element_shape,
                        elements,
                        receiver: Some(DeferredCollectionReceiver::Exact(context)),
                        mismatch_context,
                        span,
                        value_mode,
                    },
                    Some(receiver),
                    session,
                )
            }
            IncompleteBracketEntries::Map { entries, .. } => {
                if entries.is_empty()
                    && let Some(diagnostic) =
                        empty_bracket_mismatch(true, collection, map.is_some(), span)
                {
                    return Err(diagnostic.into());
                }
                let context = map.ok_or_else(missing_type)?;
                let key_shape = intern_concrete_shape(services.context, context.key_type_id, span)?;
                let value_shape =
                    intern_concrete_shape(services.context, context.value_type_id, span)?;
                let shape_id =
                    services
                        .context
                        .numeric_state_mut()
                        .intern_shape(KnownShape::Map {
                            key: key_shape,
                            value: value_shape,
                        })?;
                complete_deferred_map(
                    DeferredMapLiteral {
                        shape: shape_id,
                        key_shape,
                        value_shape,
                        entries,
                        map_context: Some(context),
                        mismatch_context,
                        span,
                        value_mode,
                    },
                    Some(receiver),
                    session,
                )
            }
        }
    };
    let expression = DirectiveFrame::retain(result, || {
        DirectiveFrame::NumericCollection(Box::new(NumericCollectionFrame::Incomplete(
            side_type,
            mismatch_context,
        )))
    })?;
    let services = session.session_services();
    Ok(coerce_expression_to_explicit_type_boundary(
        expression,
        side_type,
        services.type_interner.environment(),
        mismatch_context,
        services.expression_builder,
    )?)
}

/// Finish empty-only entries locally once their side has a concrete receiver.
fn complete_non_numeric_entry(
    value: DeferredLiteralValue,
    side_type: TypeId,
    mismatch_context: TypeMismatchContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
) -> CollectionParseResult<ExprId> {
    let literal = match value {
        DeferredLiteralValue::Ready(id) => return Ok(id),
        DeferredLiteralValue::Incomplete(literal) => literal,
        _ => {
            return Err(internal_literal_error(
                "numeric entry reached non-numeric literal completion",
            ));
        }
    };
    let receiver = receiving_literal_type(type_interner.environment(), side_type);
    let missing_type = || missing_literal_type_error(literal.missing_element_span);
    let expression = match literal.entries {
        IncompleteBracketEntries::Collection { elements, .. } => {
            let shape = type_interner
                .environment()
                .collection_shape(receiver)
                .ok_or_else(missing_type)?;
            check_exact_capacity(shape.fixed_capacity, elements.len(), literal.span)?;
            let child_context = literal_entry_mismatch_context(
                mismatch_context,
                ValueReceiverContext::CollectionElement,
            );
            let items = elements
                .into_iter()
                .map(|item| {
                    complete_non_numeric_entry(
                        item,
                        shape.element_type,
                        child_context,
                        type_interner,
                        expression_builder,
                    )
                })
                .collect::<Result<_, _>>()?;
            build_collection_expression(
                items,
                shape.element_type,
                Some(ExpectedCollectionContext {
                    collection_type_id: receiver,
                    element_type_id: shape.element_type,
                    fixed_capacity: shape.fixed_capacity,
                }),
                Some(literal.span),
                ValueMode::ImmutableOwned,
                type_interner,
                expression_builder,
            )?
        }
        IncompleteBracketEntries::Map { entries, .. } => {
            let shape = type_interner
                .environment()
                .map_shape(receiver)
                .ok_or_else(missing_type)?;
            let key_context =
                literal_entry_mismatch_context(mismatch_context, ValueReceiverContext::MapKey);
            let value_context =
                literal_entry_mismatch_context(mismatch_context, ValueReceiverContext::MapValue);
            let entries = entries
                .into_iter()
                .map(|entry| {
                    let key = complete_non_numeric_entry(
                        entry.key,
                        shape.key_type,
                        key_context,
                        type_interner,
                        expression_builder,
                    )?;
                    let key = coerce_expression_to_explicit_type_boundary(
                        expression_builder.own(key),
                        shape.key_type,
                        type_interner.environment(),
                        key_context,
                        expression_builder,
                    )?
                    .id();
                    let value = complete_non_numeric_entry(
                        entry.value,
                        shape.value_type,
                        value_context,
                        type_interner,
                        expression_builder,
                    )?;
                    Ok(MapEntry { key, value })
                })
                .collect::<CollectionParseResult<_>>()?;
            build_map_expression(
                entries,
                shape.key_type,
                shape.value_type,
                Some(ExpectedMapContext {
                    key_type_id: shape.key_type,
                    value_type_id: shape.value_type,
                    map_type_id: Some(receiver),
                }),
                Some(literal.span),
                ValueMode::ImmutableOwned,
                type_interner,
                expression_builder,
            )?
        }
    };
    Ok(coerce_expression_to_explicit_type_boundary(
        expression,
        side_type,
        type_interner.environment(),
        mismatch_context,
        expression_builder,
    )?
    .id())
}

/// Resolves one retained numeric fragment against `expected`, then applies its handling suffix.
fn complete_fragment_expression<'env>(
    session: &mut impl DeferredExpressionCompletion<'env>,
    fragment: DeferredNumericExpression,
    expected: ExpectedType,
) -> Result<OwnedExpr, ExpressionParseError> {
    let items = fragment.items;
    let value_mode = fragment.value_mode;
    let suffix = fragment.suffix;

    let result = session.resolve_fragment(items, expected, &value_mode);
    let resolved = DirectiveFrame::retain(result, || {
        DirectiveFrame::NumericCollection(Box::new(NumericCollectionFrame::Fragment(suffix)))
    })?;

    let services = session.session_services();
    apply_completed_handling_suffix(
        resolved,
        suffix,
        services.context,
        services.type_interner,
        services.expression_builder,
    )
}

/// Completes a forward entry from its natural result before its side's type is chosen.
///
/// WHAT: a forward-class entry was registered as a producer at parse time. It completes here
///       against the side's explicit type when one was authored, otherwise with the destination
///       its immediate result gave it, or its natural result. A joined entry that held a forward
///       leaf when it joined resolves against the explicit type or `Infer` and registers its
///       natural result as a peer witness. Every other entry is returned unchanged.
/// WHY: a forward result is fixed by its operation, so it must not wait for a literal default chosen
///      from raw peers.
fn complete_forward_value<'env>(
    session: &mut impl DeferredExpressionCompletion<'env>,
    value: DeferredLiteralValue,
    explicit_type: Option<TypeId>,
    receiver: ValueReceiverContext,
) -> Result<DeferredLiteralValue, ExpressionParseError> {
    match value {
        DeferredLiteralValue::Forward { producer, .. } => {
            let expected = entry_expectation(session, explicit_type);
            let result = session.take_forward_producer(producer, expected);
            let expression = DirectiveFrame::retain(result, || {
                DirectiveFrame::NumericCollection(Box::new(NumericCollectionFrame::Forward(
                    receiver,
                    None,
                    NumericChild::Forward,
                )))
            })?;
            finish_forward_expression(session, expression, receiver, None)?;
            Ok(DeferredLiteralValue::Ready(expression.id()))
        }
        DeferredLiteralValue::Joined {
            fragment,
            shape,
            forward,
        } => {
            if !forward {
                return Ok(DeferredLiteralValue::Joined {
                    fragment,
                    shape,
                    forward,
                });
            }

            let expected = entry_expectation(session, explicit_type).unwrap_or(ExpectedType::Infer);
            let result = complete_fragment_expression(session, fragment, expected);
            let expression = DirectiveFrame::retain(result, || {
                DirectiveFrame::NumericCollection(Box::new(NumericCollectionFrame::Forward(
                    receiver,
                    Some(shape),
                    NumericChild::Fragment,
                )))
            })?;
            finish_forward_expression(session, expression, receiver, Some(shape))?;
            Ok(DeferredLiteralValue::Ready(expression.id()))
        }
        other => Ok(other),
    }
}

fn finish_forward_expression<'env>(
    session: &mut impl DeferredExpressionCompletion<'env>,
    expression: OwnedExpr,
    receiver: ValueReceiverContext,
    shape: Option<KnownShapeId>,
) -> CollectionParseResult<()> {
    let services = session.session_services();
    let view = services.expression_builder.view_owned(expression)?;
    view.require_single(receiver)?;
    if let Some(shape) = shape {
        let view_type = view.value_type_id()?;
        let view_span = view.span();
        register_shape_witness(
            &mut services.context.numeric_state_mut(),
            services.type_interner.environment(),
            shape,
            view_type,
            view_span,
        );
    }
    Ok(())
}

/// The destination an entry completes against, when the side supplies one.
///
/// WHAT: `None` leaves the producer with its own destination.
/// WHY: an immediate result may already have given the producer a literal destination; an `Infer`
///      expectation here would overwrite it and default the forward leaf before its class is solved.
fn entry_expectation<'env>(
    session: &mut impl DeferredExpressionCompletion<'env>,
    destination: Option<TypeId>,
) -> Option<ExpectedType> {
    destination.map(|type_id| {
        let services = session.session_services();
        parse_expectation_for_type_id(type_id, services.type_interner.environment())
    })
}

// ------------------------
//  Collection literal parsing
// ------------------------

fn select_collection_candidate(
    candidates: [ExpectedCollectionContext; 2],
    element: TypeId,
    environment: &TypeEnvironment,
) -> Option<ExpectedCollectionContext> {
    candidates
        .into_iter()
        .find(|candidate| candidate.element_type_id == element)
        .or_else(|| {
            candidates.into_iter().find(|candidate| {
                environment.option_inner_type(candidate.element_type_id) == Some(element)
            })
        })
}

fn parse_collection_literal(
    resources: &mut ExpressionParseResources<'_, '_, '_>,
    collection_context: Option<ExpectedCollectionContext>,
    candidates: Option<[ExpectedCollectionContext; 2]>,
    site: LiteralSite,
    retain: NumericFragmentRetention,
) -> CollectionParseResult<BracketLiteral> {
    if !site.waiting_field && site.is_empty && collection_context.is_none() {
        // A scalar member leaves only splice. A collection member might
        // instead store one row; keep that choice open for sibling evidence.
        let pending_splice = site.pending_member.filter(|&member| {
            matches!(
                resources.scope_context.numeric_state().shape(member),
                KnownShape::Numeric(_)
            )
        });
        return Ok(BracketLiteral::Incomplete(IncompleteBracketLiteral {
            span: site.opening_span,
            missing_element_span: site.opening_span,
            completion: IncompleteLiteralCompletion::Local,
            entries: IncompleteBracketEntries::Collection {
                elements: Vec::new(),
                pending_splice,
            },
        }));
    }
    let known_element = collection_context.map(|expected| expected.element_type_id);
    let mut build = if let Some(saved) = resources.scope_context.directive_frame() {
        let DirectiveFrame::Collection(position, build) = saved else {
            return Err(DirectiveFrame::wrong_owner().into());
        };
        resources.token_stream.set_position(position)?;
        *build
    } else {
        CollectionBuild::new(known_element, &site, resources.type_interner.environment())
    };
    let mut position = resources.token_stream.position();
    match parse_collection_entries(
        resources,
        &mut build,
        candidates,
        retain,
        &site,
        &mut position,
    ) {
        Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
            wait.frames
                .push(DirectiveFrame::Collection(position, Box::new(build)));
            return Err(ExpressionParseError::DirectiveOperand(wait));
        }
        result => result?,
    }
    // Use the actual entry type to select a capacity and receiver. Before that
    // point, incomplete children wait in the ordinary sibling inference path.
    let collection_context = collection_context.or_else(|| {
        select_collection_candidate(
            candidates?,
            build.element.known_type?,
            resources.type_interner.environment(),
        )
    });

    finish_collection_literal(
        build,
        collection_context,
        candidates.filter(|_| collection_context.is_none()),
        resources.scope_context,
        resources.type_interner,
        resources.expression_builder,
        site,
    )
}

fn finish_collection_literal(
    build: CollectionBuild,
    collection_context: Option<ExpectedCollectionContext>,
    collection_candidates: Option<[ExpectedCollectionContext; 2]>,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    site: LiteralSite,
) -> CollectionParseResult<BracketLiteral> {
    if site.waiting_field {
        return Ok(BracketLiteral::Incomplete(IncompleteBracketLiteral {
            span: site.opening_span,
            missing_element_span: site.opening_span,
            completion: IncompleteLiteralCompletion::WaitingField,
            entries: IncompleteBracketEntries::Collection {
                elements: build.entries.into_deferred(),
                pending_splice: None,
            },
        }));
    }
    let fixed_capacity = collection_context.and_then(|expected| expected.fixed_capacity);

    check_exact_capacity(fixed_capacity, build.entries.len(), site.opening_span)?;
    if let Some(element_shape) = build.element.shape {
        let shape = context
            .numeric_state_mut()
            .intern_shape(KnownShape::Collection {
                element: element_shape,
                fixed_capacity,
            })?;
        return Ok(BracketLiteral::Retained(DeferredExpression::Collection(
            Box::new(DeferredCollectionLiteral {
                shape: Some(shape),
                element_shape,
                elements: build.entries.into_deferred(),
                receiver: collection_context
                    .map(DeferredCollectionReceiver::Exact)
                    .or_else(|| {
                        collection_candidates.map(DeferredCollectionReceiver::StoreOrSplice)
                    })
                    .or_else(|| {
                        site.pending_member
                            .map(DeferredCollectionReceiver::PendingMember)
                    }),
                mismatch_context: site.mismatch_context,
                span: Some(site.opening_span),
                value_mode: site.value_mode,
            }),
        )));
    }
    if build.element.known_type.is_none()
        && let Some(missing_element_span) = build.element.first_empty_collection
    {
        let elements = build.entries.into_deferred();
        // A child can disambiguate the rank without becoming an exact peer.
        let pending_splice = site.pending_member.filter(|_| {
            elements.iter().any(|entry| {
                matches!(
                    entry,
                    DeferredLiteralValue::Incomplete(IncompleteBracketLiteral {
                        entries: IncompleteBracketEntries::Collection {
                            pending_splice: Some(_),
                            ..
                        },
                        ..
                    })
                )
            })
        });
        return Ok(BracketLiteral::Incomplete(IncompleteBracketLiteral {
            span: site.opening_span,
            missing_element_span,
            completion: if build.element.has_incomplete_numeric_entry {
                IncompleteLiteralCompletion::Numeric
            } else {
                IncompleteLiteralCompletion::Local
            },
            entries: IncompleteBracketEntries::Collection {
                elements,
                pending_splice,
            },
        }));
    }

    let element_type_id = known_side_type(&build.element)?;
    let items = match build.entries {
        CollectionEntries::Ready(items) => items,
        CollectionEntries::Deferred(items) => items
            .into_iter()
            .map(|item| {
                complete_non_numeric_entry(
                    item,
                    element_type_id,
                    build.element.mismatch_context,
                    type_interner,
                    expression_builder,
                )
            })
            .collect::<Result<_, _>>()?,
    };

    Ok(BracketLiteral::Ready(build_collection_expression(
        items,
        element_type_id,
        collection_context,
        Some(site.opening_span),
        site.value_mode,
        type_interner,
        expression_builder,
    )?))
}

/// Parses collection items and leaves the closing `]` for expression dispatch.
fn parse_collection_entries(
    resources: &mut ExpressionParseResources<'_, '_, '_>,
    build: &mut CollectionBuild,
    candidates: Option<[ExpectedCollectionContext; 2]>,
    retain: NumericFragmentRetention,
    site: &LiteralSite,
    position: &mut usize,
) -> CollectionParseResult<()> {
    let pending = site
        .pending_member
        .map(|member| OrderedLiteralContext::pending_entry(resources.scope_context, member));
    let retain = match retain {
        NumericFragmentRetention::InferredConstant => NumericFragmentRetention::ConstantElement,
        other => other,
    };
    let mut awaiting_item = true;

    while resources.token_stream.position() < resources.token_stream.length() {
        match resources.token_stream.current_tag() {
            TokenTag::TEMPLATE_CLOSE => return Ok(()),
            TokenTag::EOF | TokenTag::CLOSE_CURLY => {
                return Err(unclosed_literal(resources, site.opening_span));
            }

            TokenTag::NEWLINE => {
                resources.token_stream.advance();
            }

            TokenTag::COMMA => {
                if awaiting_item {
                    return Err(token_lexical::missing_collection_item(Some(
                        resources.token_stream.current_span(),
                    ))
                    .into());
                }
                awaiting_item = true;
                resources.token_stream.advance();
            }

            _ => {
                if !awaiting_item {
                    return Err(token_lexical::missing_collection_item(Some(
                        resources.token_stream.current_span(),
                    ))
                    .into());
                }
                *position = resources.token_stream.position();
                let mut expectation = side_expectation(&mut build.element, resources);
                if build.element.known_type.is_none()
                    && let Some([store, splice]) = candidates
                {
                    let ordered = OrderedLiteralReceiver {
                        store: store.element_type_id,
                        splice: splice.element_type_id,
                        named_slot: build.element.mismatch_context
                            == TypeMismatchContext::RoutedSlotLiteralEntry,
                    };
                    let environment = resources.type_interner.environment();
                    if let Some(type_id) = ordered.numeric_literal_target(environment) {
                        expectation.expected_type = ExpectedType::NumericLiteral(type_id);
                        expectation.cast_target_context = cast_target_context_for_type_id(
                            type_id,
                            environment,
                            resources.string_table,
                            resources.path_fork,
                        );
                    }
                    expectation.ordered = Some(OrderedLiteralContext::Ready(ordered));
                } else if let Some((entry, nested)) = pending {
                    // A peer is not the cast's destination. The slot was selected
                    // before the literal and its receiver finishes before replay.
                    expectation.cast_target_context =
                        CastTargetContext::Target(CastDestination::PendingOrderedEntry(entry));
                    expectation.ordered = Some(nested);
                } else if build.has_whole_division
                    && build.element.known_type.is_none()
                    && let Some(result) = build.element.shape
                {
                    // A whole division used to supply its result to subsequent casts
                    // immediately. Wait for the same result without making the cast
                    // an independent floating-point witness for the operands.
                    expectation.cast_target_context =
                        CastTargetContext::Target(CastDestination::PendingOrderedEntry(result));
                }
                let parsed_item =
                    parse_literal_entry(resources, &mut expectation, EntryEnd::ItemOrKey, retain)?;

                let settled = settle_side_value(
                    &mut build.element,
                    parsed_item,
                    candidates,
                    resources.scope_context,
                    resources.type_interner,
                    resources.expression_builder,
                )?;
                build.has_whole_division |=
                    matches!(settled, DeferredLiteralValue::WholeDivision { .. });
                build.entries.push(settled);

                awaiting_item = false;
            }
        }
    }

    Err(unclosed_literal(resources, site.opening_span))
}

// ------------------------
//  Map literal parsing
// ------------------------

/// Foldable literal keys that can be checked for duplicates at parse time.
///
/// Integer and `Byte` keys arrive as exact fixed scalar values, so the scalar identity and its
/// exact payload both take part in key equality; no lossy host-number projection is involved.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum KnownMapKey {
    String(StringId),
    FixedScalar(FixedScalarValue),
    Bool(bool),
    Char(char),
}

/// Tracks scalar literal keys that have already appeared so duplicate keys
/// can be diagnosed at parse time.
type KnownMapKeys = HashMap<KnownMapKey, Option<SourceSpan>>;

/// Attempt to extract a `KnownMapKey` from a coerced key view so duplicate-key detection runs
/// for folded and named constant keys without cloning declaration content.
fn try_extract_known_map_key(
    payload: Option<&ConstValuePayload>,
    span: Option<SourceSpan>,
    string_table: &mut StringTable,
) -> Option<KnownMapKey> {
    let known_key = match payload {
        Some(payload @ ConstValuePayload::String(_)) => {
            // A key whose final text is still unresolved is simply not knowable here, exactly like
            // a runtime operand. The constant-context check above owns the refusal, so duplicate
            // detection must not raise a second one from this collector.
            let Ok(Some(id)) = concrete_payload_text(
                payload,
                span,
                ConstStringRequirement::DuplicateKeyValidation,
                string_table,
            ) else {
                return None;
            };
            KnownMapKey::String(id)
        }
        // Every exact integer and `Byte` key keeps its scalar identity and payload, so
        // negatives and unsigned range facts stay part of what duplicate detection compares.
        Some(ConstValuePayload::FixedScalar(value)) => KnownMapKey::FixedScalar(*value),
        Some(ConstValuePayload::Bool(value)) => KnownMapKey::Bool(*value),
        Some(ConstValuePayload::Char(value)) => KnownMapKey::Char(*value),
        _ => return None,
    };

    Some(known_key)
}

/// Require concrete text before a string enters compile-time map-key handling.
///
/// WHAT: refuses a resource-bearing or site-root key only inside a constant context.
/// WHY: a constant map must have its complete key set at compile time, so an unresolved key is a
/// real error there. An ordinary runtime map may be keyed by a structural string, whose text the
/// build resolves later, so rejecting it would remove legal expressive power; such a key is merely
/// unknowable for compile-time duplicate detection.
fn validate_compile_time_map_key(
    key: ExpressionView<'_>,
    const_values: &ConstValueStore,
    context: &ScopeContext,
    string_table: &mut StringTable,
) -> CollectionParseResult<()> {
    if !context.kind.is_constant_context() {
        return Ok(());
    }
    let ExpressionOperationView::Constant(_) = key.operation() else {
        return Ok(());
    };
    require_concrete_text(
        key,
        const_values,
        ConstStringRequirement::CompileTimeMapKey,
        string_table,
    )
    .map_err(ExpressionParseError::from)?;
    Ok(())
}

fn record_known_map_key(
    known_keys: &mut KnownMapKeys,
    payload: Option<&ConstValuePayload>,
    span: Option<SourceSpan>,
    string_table: &mut StringTable,
) -> Result<(), DiagnosticDraft> {
    let Some(known_key) = try_extract_known_map_key(payload, span, string_table) else {
        return Ok(());
    };

    if let Some(earlier) = known_keys.insert(known_key, span) {
        // A named or imported key does not show its value, so point at the entry it repeats.
        return Err(calls_data::invalid_map_literal(
            InvalidMapLiteralReason::DuplicateKnownKey,
            span,
        )
        .with_label(earlier, Some(LabelDraftMessage::EarlierMapKey)));
    }
    Ok(())
}

/// Validates one ready map key: key type policy, constant-context text, then duplicate detection.
fn validate_map_key_entry(
    key: ExpressionView<'_>,
    key_type_id: TypeId,
    context: &ScopeContext,
    type_interner: &AstTypeInterner<'_>,
    const_values: &ConstValueStore,
    string_table: &mut StringTable,
    known_keys: &mut KnownMapKeys,
) -> CollectionParseResult<()> {
    validate_map_key_type(key_type_id, type_interner.environment(), key.span())?;
    validate_compile_time_map_key(key, const_values, context, string_table)?;
    Ok(record_known_map_key(
        known_keys,
        const_values.folded_payload(key),
        key.span(),
        string_table,
    )?)
}

/// Staged calls can make a previously unknown key concrete. Preserve the
/// literal's duplicate check without requiring runtime keys to be known.
pub(crate) fn check_completed_map_keys<'a>(
    keys: impl Iterator<Item = ExpressionView<'a>>,
    constants: &ConstValueStore,
    strings: &mut StringTable,
) -> Result<(), DiagnosticDraft> {
    check_map_key_payloads(
        keys.map(|key| (constants.folded_payload(key), key.span())),
        strings,
    )
}

/// Validate concrete keys at the execution boundary without allocating replacement AST nodes.
pub(crate) fn check_map_key_payloads<'a>(
    keys: impl Iterator<Item = (Option<&'a ConstValuePayload>, Option<SourceSpan>)>,
    strings: &mut StringTable,
) -> Result<(), DiagnosticDraft> {
    let mut known = KnownMapKeys::default();
    for (key, span) in keys {
        record_known_map_key(&mut known, key, span, strings)?;
    }
    Ok(())
}

/// Report a scope closer where a literal entry belongs.
///
/// WHAT: names the authored `;` as the unexpected token at its own span.
/// WHY: `;` closes a scope, never a literal entry, so the literal owner names the token instead of
///      falling through to missing-item wording or an empty fragment.
fn unexpected_statement_end(token_stream: &AstCursor) -> ExpressionParseError {
    token_lexical::unexpected_token_from_tag(
        DiagnosticToken::from_static_tag(TokenTag::END),
        Some(token_stream.current_span()),
    )
    .into()
}

fn consume_map_entry_separator(token_stream: &mut AstCursor) -> CollectionParseResult<()> {
    let Some(arrow) = token_stream
        .current()
        .filter(|token| token.tag() == TokenTag::ARROW)
    else {
        return Err(calls_data::invalid_map_literal(
            InvalidMapLiteralReason::MixedCollectionMapEntries,
            Some(token_stream.current_span()),
        )
        .into());
    };
    if let Some(error) = map_arrow_spacing_error(arrow) {
        return Err(error.into());
    }

    token_stream.advance();
    Ok(())
}

fn reject_missing_map_key_expression(token_stream: &AstCursor) -> CollectionParseResult<()> {
    if token_stream.current_tag() == TokenTag::ARROW {
        return Err(calls_data::invalid_map_literal(
            InvalidMapLiteralReason::MissingKeyExpression,
            Some(token_stream.current_span()),
        )
        .into());
    }
    Ok(())
}

fn reject_missing_map_value_expression(token_stream: &mut AstCursor) -> CollectionParseResult<()> {
    while token_stream.current_tag() == TokenTag::NEWLINE {
        token_stream.advance();
    }

    match token_stream.current_tag() {
        TokenTag::TEMPLATE_CLOSE | TokenTag::COMMA | TokenTag::CLOSE_CURLY => {
            Err(calls_data::invalid_map_literal(
                InvalidMapLiteralReason::MissingValueExpression,
                Some(token_stream.current_span()),
            )
            .into())
        }
        _ => Ok(()),
    }
}

fn parse_map_literal(
    resources: &mut ExpressionParseResources<'_, '_, '_>,
    map_context: Option<ExpectedMapContext>,
    site: LiteralSite,
    retain: NumericFragmentRetention,
) -> CollectionParseResult<BracketLiteral> {
    if site.is_empty {
        if map_context.is_none() && !site.waiting_field {
            return Err(types_borrows_targets::empty_literal_error(
                types_borrows_targets::EmptyLiteralProblem::MissingType,
                Some(site.opening_span),
            )
            .into());
        }
        resources.token_stream.advance();
        resources.token_stream.skip_newlines();
    }
    let mut build = if let Some(saved) = resources.scope_context.directive_frame() {
        let DirectiveFrame::Map(position, build) = saved else {
            return Err(DirectiveFrame::wrong_owner().into());
        };
        resources.token_stream.set_position(position)?;
        *build
    } else {
        MapBuild::new(
            map_context.as_ref(),
            &site,
            resources.type_interner.environment(),
        )
    };
    let mut position = resources.token_stream.position();
    match parse_map_entries(
        resources,
        &mut build,
        retain,
        site.opening_span,
        &mut position,
    ) {
        Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
            wait.frames
                .push(DirectiveFrame::Map(position, Box::new(build)));
            return Err(ExpressionParseError::DirectiveOperand(wait));
        }
        result => result?,
    }

    finish_map_literal(
        build,
        map_context,
        resources.scope_context,
        resources.type_interner,
        resources.expression_builder,
        site,
    )
}

fn finish_map_literal(
    build: MapBuild,
    map_context: Option<ExpectedMapContext>,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    site: LiteralSite,
) -> CollectionParseResult<BracketLiteral> {
    if site.waiting_field {
        return Ok(BracketLiteral::Incomplete(IncompleteBracketLiteral {
            span: site.opening_span,
            missing_element_span: site.opening_span,
            completion: IncompleteLiteralCompletion::WaitingField,
            entries: IncompleteBracketEntries::Map {
                key_shape: None,
                entries: build.entries.into_deferred(),
            },
        }));
    }
    if build.value.known_type.is_none()
        && build.value.shape.is_none()
        && let Some(missing_element_span) = build.value.first_empty_collection
    {
        return Ok(BracketLiteral::Incomplete(IncompleteBracketLiteral {
            span: site.opening_span,
            missing_element_span,
            completion: if build.key.shape.is_some() || build.value.has_incomplete_numeric_entry {
                IncompleteLiteralCompletion::Numeric
            } else {
                IncompleteLiteralCompletion::Local
            },
            entries: IncompleteBracketEntries::Map {
                key_shape: Some(side_shape_or_concrete(&build.key, context)?),
                entries: build.entries.into_deferred(),
            },
        }));
    }
    if build.key.shape.is_some() || build.value.shape.is_some() {
        let key_shape = side_shape_or_concrete(&build.key, context)?;
        let value_shape = side_shape_or_concrete(&build.value, context)?;
        let shape = context.numeric_state_mut().intern_shape(KnownShape::Map {
            key: key_shape,
            value: value_shape,
        })?;
        return Ok(BracketLiteral::Retained(DeferredExpression::Map(Box::new(
            DeferredMapLiteral {
                shape,
                key_shape,
                value_shape,
                entries: build.entries.into_deferred(),
                map_context,
                mismatch_context: site.mismatch_context,
                span: Some(site.opening_span),
                value_mode: site.value_mode,
            },
        ))));
    }

    let key_type_id = known_side_type(&build.key)?;
    let value_type_id = known_side_type(&build.value)?;
    let entries = match build.entries {
        MapEntries::Ready(entries) => entries,
        MapEntries::Deferred(entries) => entries
            .into_iter()
            .map(|entry| {
                let key = complete_non_numeric_entry(
                    entry.key,
                    key_type_id,
                    build.key.mismatch_context,
                    type_interner,
                    expression_builder,
                )?;
                let value = complete_non_numeric_entry(
                    entry.value,
                    value_type_id,
                    build.value.mismatch_context,
                    type_interner,
                    expression_builder,
                )?;
                Ok(MapEntry { key, value })
            })
            .collect::<CollectionParseResult<_>>()?,
    };
    Ok(BracketLiteral::Ready(build_map_expression(
        entries,
        key_type_id,
        value_type_id,
        map_context,
        Some(site.opening_span),
        site.value_mode,
        type_interner,
        expression_builder,
    )?))
}

/// Parses map entries and leaves the closing `]` for expression dispatch.
fn parse_map_entries(
    resources: &mut ExpressionParseResources<'_, '_, '_>,
    build: &mut MapBuild,
    retain: NumericFragmentRetention,
    opening_span: SourceSpan,
    position: &mut usize,
) -> CollectionParseResult<()> {
    let mut awaiting_entry = true;

    while resources.token_stream.position() < resources.token_stream.length() {
        match resources.token_stream.current_tag() {
            TokenTag::TEMPLATE_CLOSE => return Ok(()),
            TokenTag::EOF | TokenTag::CLOSE_CURLY => {
                return Err(unclosed_literal(resources, opening_span));
            }

            TokenTag::NEWLINE => {
                resources.token_stream.advance();
            }

            TokenTag::COMMA => {
                if awaiting_entry {
                    return Err(token_lexical::missing_collection_item(Some(
                        resources.token_stream.current_span(),
                    ))
                    .into());
                }
                awaiting_entry = true;
                resources.token_stream.advance();
            }

            TokenTag::ARROW if !awaiting_entry => {
                return Err(calls_data::invalid_map_literal(
                    InvalidMapLiteralReason::ChainedArrow,
                    Some(resources.token_stream.current_span()),
                )
                .into());
            }

            // A map value's expression stops at a scope closer, which never separates entries.
            TokenTag::END => return Err(unexpected_statement_end(resources.token_stream)),

            _ => {
                if !awaiting_entry {
                    return Err(token_lexical::missing_collection_item(Some(
                        resources.token_stream.current_span(),
                    ))
                    .into());
                }
                *position = resources.token_stream.position();
                let parsed_key = if let Some(key) = build.pending_key.take() {
                    key
                } else {
                    reject_missing_map_key_expression(resources.token_stream)?;
                    let mut key_expectation = side_expectation(&mut build.key, resources);
                    let key = parse_literal_entry(
                        resources,
                        &mut key_expectation,
                        EntryEnd::ItemOrKey,
                        retain,
                    )?;
                    consume_map_entry_separator(resources.token_stream)?;
                    reject_missing_map_value_expression(resources.token_stream)?;
                    *position = resources.token_stream.position();
                    key
                };

                let value_expectation = side_expectation(&mut build.value, resources);
                finish_map_entry(resources, build, parsed_key, value_expectation, retain)?;

                awaiting_entry = false;
            }
        }
    }

    Err(unclosed_literal(resources, opening_span))
}

/// Parses the separator and value of one map entry whose key is already parsed, then records it.
fn finish_map_entry(
    resources: &mut ExpressionParseResources<'_, '_, '_>,
    build: &mut MapBuild,
    key: DeferredLiteralValue,
    mut value_expectation: EntryExpectation,
    retain: NumericFragmentRetention,
) -> CollectionParseResult<()> {
    let parsed_value =
        match parse_literal_entry(resources, &mut value_expectation, EntryEnd::Value, retain) {
            Err(error @ ExpressionParseError::DirectiveOperand(_)) => {
                build.pending_key = Some(key);
                return Err(error);
            }
            result => result?,
        };

    settle_map_entry(
        build,
        key,
        parsed_value,
        &mut DeferredExpressionServices {
            context: resources.scope_context,
            type_interner: resources.type_interner,
            expression_builder: resources.expression_builder,
            const_values: resources.const_values,
            string_table: resources.string_table,
            path_fork: resources.path_fork,
        },
    )
}

fn settle_map_entry(
    build: &mut MapBuild,
    key: DeferredLiteralValue,
    value: DeferredLiteralValue,
    services: &mut DeferredExpressionServices<'_, '_>,
) -> CollectionParseResult<()> {
    let key = settle_side_value(
        &mut build.key,
        key,
        None,
        services.context,
        services.type_interner,
        services.expression_builder,
    )?;
    let value = settle_side_value(
        &mut build.value,
        value,
        None,
        services.context,
        services.type_interner,
        services.expression_builder,
    )?;
    if let (DeferredLiteralValue::Ready(key), Some(key_type_id)) = (&key, build.key.known_type) {
        validate_map_key_entry(
            services.expression_builder.view(*key)?,
            key_type_id,
            services.context,
            services.type_interner,
            services.const_values,
            services.string_table,
            &mut build.known_keys,
        )?;
    }
    build.entries.push(key, value);
    Ok(())
}

// ------------------------
//  Expression builders
// ------------------------

/// Builds a collection handle, interning its collection type when no explicit one exists.
fn build_collection_expression(
    items: Vec<ExprId>,
    element_type_id: TypeId,
    collection_context: Option<ExpectedCollectionContext>,
    span: Option<SourceSpan>,
    value_mode: ValueMode,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
) -> CollectionParseResult<OwnedExpr> {
    if collection_context.is_none()
        && type_interner
            .environment()
            .exposes_anonymous_type(element_type_id)
    {
        return Err(names_declarations::anonymous_type_boundary(span).into());
    }
    let (collection_type_id, fixed_capacity) = match collection_context {
        Some(expected) => (Some(expected.collection_type_id), expected.fixed_capacity),
        None => (None, None),
    };

    Ok(expression_builder.collection_with_type_id(
        expression_builder.own_slice(&items),
        CollectionExpressionType {
            element_type_id,
            fixed_capacity,
            collection_type_id,
        },
        type_interner.environment_mut_for_derived_types(),
        span,
        value_mode,
    )?)
}

/// Builds a map handle from child IDs in the phase-owned map-entry range.
#[allow(
    clippy::too_many_arguments,
    reason = "map expression keeps entries, types, context, span, value mode and interner/builder apart"
)]
fn build_map_expression(
    entries: Vec<MapEntry>,
    key_type_id: TypeId,
    value_type_id: TypeId,
    map_context: Option<ExpectedMapContext>,
    span: Option<SourceSpan>,
    value_mode: ValueMode,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
) -> CollectionParseResult<OwnedExpr> {
    if map_context.is_none()
        && [key_type_id, value_type_id]
            .into_iter()
            .any(|ty| type_interner.environment().exposes_anonymous_type(ty))
    {
        return Err(names_declarations::anonymous_type_boundary(span).into());
    }
    let map_type_id = map_context.and_then(|context| context.map_type_id);
    Ok(expression_builder.map_literal_with_type_id(
        expression_builder.own_slice(&entries),
        MapLiteralExpressionType {
            key_type_id,
            value_type_id,
            map_type_id,
        },
        type_interner.environment_mut_for_derived_types(),
        span,
        value_mode,
    )?)
}

#[cfg(test)]
#[path = "tests/byte_encoding_tests.rs"]
mod byte_encoding_tests;

#[cfg(test)]
#[path = "tests/collections_tests.rs"]
mod collections_tests;
