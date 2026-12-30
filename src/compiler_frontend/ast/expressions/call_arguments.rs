//! Shared call-argument syntax and retained parameter-slot routing.
//!
//! WHAT: owns parentheses, separators, named targets, mutable markers, expression boundaries,
//!       cast-target threading, the one parser-time named/positional slot router used by every
//!       call-shaped AST surface, and per-argument numeric-deferral retention for the receiving
//!       lanes that resume a retained call at the body root.
//! WHY: each call consumer must parse the same syntax once and carry the selected parameter slot
//!      into final validation instead of rebuilding call meaning after expression parsing. A
//!      call whose argument needs body-root numeric completion retains that argument's authored
//!      fragment, routing shape and receiving constraint instead of propagating the deferral past
//!      the call that must resume it.
//!
//! This module does not own call result handling, defaults, type compatibility, access
//! validation, generic inference or call-specific AST construction. Those policies consume the
//! [`crate::compiler_frontend::ast::expressions::call_argument::ParameterSlot`] retained here.

use crate::ast_log;
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::const_values::required_calls::has_deferred_required_call;
use crate::compiler_frontend::ast::const_values::resolver::classify_template_from_effective_tir;
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::call_argument::{
    CallAccessMode, CallArgument, ParameterSlot,
};
use crate::compiler_frontend::ast::expressions::call_validation::{
    CallDiagnosticName, ExpectedParameterType, ParameterExpectation,
};
use crate::compiler_frontend::ast::expressions::closures::{
    parse_closure_argument, parse_forwarded_callback,
};
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_rpn::ExpressionRpnItem;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOperationView, ExpressionView, OwnedExpr,
};
use crate::compiler_frontend::ast::expressions::parse_expression::{
    create_expression_with_trailing_newline_policy, fragment_typed_error_summary,
    register_direct_receiver_witness, unexpected_bracket_close,
};
use crate::compiler_frontend::ast::expressions::parse_expression_input::{
    ExpressionParseInput, ExpressionParseResources,
};
use crate::compiler_frontend::ast::field_access::StoredTemplateUse;
use crate::compiler_frontend::ast::generic_functions::GenericCallExpectedContext;
use crate::compiler_frontend::ast::generic_functions::numeric_origins::set_forward_destinations;
use crate::compiler_frontend::ast::numeric_construction::{
    DeferredCallArgument, DeferredCallArgumentShape, DeferredNumericExpression,
    deferred_numeric_expression, require_byte_write_width,
};
use crate::compiler_frontend::ast::numeric_known_shape::{
    fragment_shape, fragment_shape_with_handling, register_shape_witness, union_shape_classes,
};
use crate::compiler_frontend::ast::statements::numeric_body_completion::parse_independent_operand;
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow;
use crate::compiler_frontend::compiler_messages::diagnostics::families::documentation;
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    CompileTimeEvaluationErrorReason, DiagnosticToken, InvalidBuiltinCallReason,
    InvalidCallShapeReason, InvalidExpressionReason, InvalidGenericInstantiationReason,
    ValueReceiverContext,
};
use crate::compiler_frontend::datatypes::display::STRING_TYPE_SPELLING;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::syntax_errors::expression_position::{
    c_family_operator_mistake_at, c_family_operator_mistake_near,
};
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::type_coercion::parse_context::{
    CastDestination, CastTargetContext, ExpectedType, cast_destination_for_context,
    cast_target_context_for_type_id, is_numeric_literal_destination_type_id,
};
use crate::compiler_frontend::utilities::token_scan::count_remaining_top_level_positional_items;
use crate::compiler_frontend::value_mode::ValueMode;
use rustc_hash::FxHashMap;

/// Classification of an expression that starts with an opening parenthesis.
///
/// WHAT: inspects only the first significant token and its immediate successor.
/// WHY: anonymous records and ordinary grouping share delimiters; nested calls and later
/// separators belong to their own parsers and must not affect this local decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ParenthesizedExpressionKind {
    Empty,
    NamedEntries,
    DoubledEquals { operator_start: usize },
    Group,
}

/// Classify a parenthesized expression without advancing the cursor.
///
/// The caller must leave the cursor on `(`. Newlines immediately after the opener are trivia;
/// a newline between a label and `=` is not part of the named-entry recognizer.
pub(crate) fn classify_parenthesized_expression(
    token_stream: &AstCursor,
) -> ParenthesizedExpressionKind {
    if token_stream.current_tag() != TokenTag::OPEN_PARENTHESIS {
        return ParenthesizedExpressionKind::Group;
    }

    let mut first_index = token_stream.position().saturating_add(1);
    while lookahead_tag_at(token_stream, first_index) == Some(TokenTag::NEWLINE) {
        first_index = first_index.saturating_add(1);
    }

    match lookahead_tag_at(token_stream, first_index) {
        Some(TokenTag::CLOSE_PARENTHESIS) => ParenthesizedExpressionKind::Empty,
        Some(TokenTag::SYMBOL)
            if lookahead_tag_at(token_stream, first_index.saturating_add(1))
                == Some(TokenTag::ASSIGN) =>
        {
            if c_family_operator_mistake_at(token_stream, first_index.saturating_add(1)).is_some() {
                ParenthesizedExpressionKind::DoubledEquals {
                    operator_start: first_index.saturating_add(1),
                }
            } else {
                ParenthesizedExpressionKind::NamedEntries
            }
        }
        _ => ParenthesizedExpressionKind::Group,
    }
}

/// The authored surface controls argument syntax and its diagnostics.
#[derive(Clone, Copy)]
pub(crate) enum CallArgumentSyntax {
    Supported {
        callee_name: Option<StringId>,
    },
    Constructor {
        callee_name: CallDiagnosticName<'static>,
    },
    Assertion {
        callee_name: Option<StringId>,
    },
    UnsupportedCall {
        callee_name: Option<StringId>,
    },
    UnsupportedBuiltinMember {
        member_name: Option<StringId>,
        takes_no_arguments: bool,
    },
    /// A received anonymous literal has named entries and declaration-order slots.
    AnonymousCustom,
    /// Anonymous const-record fields have no callee or declaration-order slots.
    AnonymousConstRecord,
}

/// Whether a receiving owner can retain a numeric-dependent argument for body-root completion.
///
/// Owners with a completion or consumption lane keep complete argument deferrals. Others
/// propagate them to their enclosing owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CallArgumentNumericRetention {
    /// The owner propagates numeric deferrals to its enclosing receiving boundary.
    Propagate,
    /// The owner keeps a complete numeric-dependent argument as a retained list item.
    Retain,
}

/// One retained-capable call-argument list: fully complete, or holding retained arguments.
///
/// WHAT: separates the two completion states the shared list loop can produce before the caller
///       chooses its lane.
/// WHY: ready lists keep their ordinary `CallArgument` vector; only a real deferral promotes the
///      list to retained-argument storage.
#[derive(Debug, Clone)]
pub(crate) enum ParsedCallArguments<E = ExprId> {
    /// Every argument completed; the list is ready for ordinary validation.
    Ready(Vec<CallArgument<E>>),
    /// At least one argument was retained; completed arguments keep their authored routing.
    Retained(Vec<DeferredCallArgument>),
}

impl<E> ParsedCallArguments<E> {
    pub(crate) fn map_values<T>(self, mut map: impl FnMut(E) -> T) -> ParsedCallArguments<T> {
        match self {
            Self::Ready(arguments) => ParsedCallArguments::Ready(
                arguments
                    .into_iter()
                    .map(|argument| argument.map_value(&mut map))
                    .collect(),
            ),
            Self::Retained(arguments) => ParsedCallArguments::Retained(arguments),
        }
    }
}

/// Parse a call-shaped list whose owner propagates numeric deferrals.
///
/// Expectations supply declaration-order slots and immediate receivers such as cast targets.
/// Named-only records have no declaration-order slots.
#[allow(
    clippy::too_many_arguments,
    reason = "argument parsing keeps the token stream, scope, mutable interner/string/path state, syntax contexts, and optional expectations as separate borrows"
)]
pub(in crate::compiler_frontend::ast::expressions) fn parse_call_arguments_ready(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    expectations: Option<&[ParameterExpectation]>,
    argument_syntax: CallArgumentSyntax,
    path_fork: &mut PathInternerFork,
) -> Result<Vec<CallArgument<OwnedExpr>>, ExpressionParseError> {
    match parse_call_arguments_inner(
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        CallArgumentSyntaxContext::Ordinary,
        argument_syntax,
        CallArgumentNumericRetention::Propagate,
        expectations,
        path_fork,
    )? {
        ParsedCallArguments::Ready(arguments) => Ok(arguments),
        // This entry has no retained-argument completion lane.
        ParsedCallArguments::Retained(_) => Err(
            crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "a call surface without numeric-call retention retained a numeric-dependent \
                 argument",
            )
            .into(),
        ),
    }
}

/// Parses a call's argument list while retaining numeric-dependent arguments.
///
/// WHAT: shared entry for receiving owners that keep a complete numeric-dependent argument until
///       their body-root completion or consumption boundary.
/// WHY: argument compatibility cannot run before numeric selection. Retained arguments preserve
///      authored fragments, slot routing, access modes, spans and receiving constraints so the
///      owner resumes the exact authored list without reparsing.
#[allow(
    clippy::too_many_arguments,
    reason = "argument parsing keeps the token stream, scope, type interner, expression builder, const store, string table, expectations, syntax, and path fork as separate borrows"
)]
pub(crate) fn parse_call_arguments_typed_with_numeric_retention(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    expectations: &[ParameterExpectation],
    argument_syntax: CallArgumentSyntax,
    path_fork: &mut PathInternerFork,
) -> Result<ParsedCallArguments<OwnedExpr>, ExpressionParseError> {
    parse_call_arguments_inner(
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        CallArgumentSyntaxContext::Ordinary,
        argument_syntax,
        CallArgumentNumericRetention::Retain,
        Some(expectations),
        path_fork,
    )
}

/// Parses an ordinary argument list when the authored callee has no resolved signature.
///
/// WHAT: consumes named and positional values through the shared parser and router without
///       creating a callee identity, parameter slots, arity or type expectations.
/// WHY: rejected member occurrences still contain authored value expressions whose nested calls
///      must register their own witnesses, but the missing member has no contract to validate.
pub(crate) fn parse_call_arguments_without_expectations(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<ParsedCallArguments<OwnedExpr>, ExpressionParseError> {
    parse_call_arguments_inner(
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        CallArgumentSyntaxContext::Ordinary,
        CallArgumentSyntax::Supported { callee_name: None },
        CallArgumentNumericRetention::Retain,
        None,
        path_fork,
    )
}

/// Retain a call's authored arguments before its receiver selects their parameter slots.
#[allow(
    clippy::too_many_arguments,
    reason = "uses the shared argument parser with the caller's parser resources"
)]
pub(crate) fn parse_pending_member_arguments(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<Vec<DeferredCallArgument>, ExpressionParseError> {
    let arguments = parse_call_arguments_inner(
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        CallArgumentSyntaxContext::PendingMember,
        CallArgumentSyntax::Supported { callee_name: None },
        CallArgumentNumericRetention::Retain,
        None,
        path_fork,
    )?;
    Ok(match arguments {
        ParsedCallArguments::Ready(arguments) => arguments
            .into_iter()
            .map(|argument| DeferredCallArgument::Ready(argument.map_value(OwnedExpr::id)))
            .collect(),
        ParsedCallArguments::Retained(arguments) => arguments,
    })
}

#[allow(
    clippy::too_many_arguments,
    reason = "generic argument parsing keeps syntax, callee expectations and stage-owned stores separate"
)]
pub(crate) fn parse_generic_call_arguments_typed(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    generic_function_name: Option<StringId>,
    argument_syntax: CallArgumentSyntax,
    expectations: &[ParameterExpectation],
    path_fork: &mut PathInternerFork,
) -> Result<ParsedCallArguments<OwnedExpr>, ExpressionParseError> {
    parse_call_arguments_inner(
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        CallArgumentSyntaxContext::GenericFunction {
            function_name: generic_function_name,
        },
        argument_syntax,
        CallArgumentNumericRetention::Retain,
        Some(expectations),
        path_fork,
    )
}

#[derive(Clone, Copy)]
enum CallArgumentSyntaxContext {
    Ordinary,
    PendingMember,
    GenericFunction { function_name: Option<StringId> },
}

/// Preserves parse-time context for literals whose type cannot be inferred from their token.
///
/// WHAT: passes an optional parameter type into expression parsing so a call argument such as
///      `message = none` can resolve its inner type before ordinary call validation runs.
///      Bare `none` keeps the baseline option slot; any other argument into a numeric
///      (bare or optional) slot carries a literal destination. Every exact numeric receiver
///      (fixed scalar, `Byte`, `Dec`, and their optional forms) qualifies. Named arithmetic
///      stays forward-only: a completed named result keeps its own type.
/// WHY: call arguments otherwise parse with natural-type inference, which is correct for most
///      values but rejects context-sensitive literals before the receiving slot is known.
///      Call validation keeps owning every argument type diagnostic.
fn expected_type_for_parameter_expectation(
    expectation: &ParameterExpectation,
    type_environment: &mut TypeEnvironment,
    token_stream: &AstCursor,
    constructor_field: bool,
) -> ExpectedType {
    let type_id = match expectation.expected_type {
        ExpectedParameterType::Known(type_id) => type_id,
        ExpectedParameterType::GenericParameter(type_id) => {
            // A waiting constructor retypes the retained absence at its exact field slot.
            // Ordinary generic calls still need the optional layer without payload evidence.
            return if !constructor_field
                && type_environment.is_option(type_id)
                && argument_is_bare_none(token_stream)
            {
                ExpectedType::Known(
                    type_environment.intern_option(type_environment.builtins().none),
                )
            } else {
                ExpectedType::Infer
            };
        }
        ExpectedParameterType::ConstructionShape(_)
        | ExpectedParameterType::ByteScalar(_)
        | ExpectedParameterType::UnknownExternal => return ExpectedType::Infer,
    };

    if (type_environment.is_option(type_id) && argument_is_bare_none(token_stream))
        || type_environment.is_anonymous_custom_type(
            type_environment
                .option_inner_type(type_id)
                .unwrap_or(type_id),
        )
    {
        return ExpectedType::Known(type_id);
    }

    expected_type_for_resolved_parameter(type_id, type_environment)
}

/// Destination for a retained argument once its parameter type is materialised.
///
/// WHAT: a numeric destination carries its literal context; any other destination keeps the
///       ordinary inference the completed lane already uses.
/// WHY: a construction-shape slot has no type while its argument parses. Completion resumes the
///      retained argument once that slot is materialised and must map it exactly as a concrete
///      numeric slot would.
pub(crate) fn expected_type_for_resolved_parameter(
    type_id: TypeId,
    type_environment: &TypeEnvironment,
) -> ExpectedType {
    if is_numeric_literal_destination_type_id(type_id, type_environment) {
        ExpectedType::NumericLiteral(type_id)
    } else {
        ExpectedType::Infer
    }
}

/// Builds a `CastTargetContext` from a single parameter expectation.
///
/// WHAT: converts the parameter's expected type into the same cast-target channel used by
///      declarations and assignments. `UnknownExternal` parameters are not builtin cast targets.
/// WHY: keeps call arguments consistent with other explicit typed boundaries without making
///      ordinary expression parsing globally type-directed.
fn cast_target_context_for_parameter_expectation(
    expectation: &ParameterExpectation,
    type_environment: &TypeEnvironment,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> CastTargetContext {
    match expectation.expected_type {
        ExpectedParameterType::Known(type_id)
        | ExpectedParameterType::GenericParameter(type_id) => {
            cast_target_context_for_type_id(type_id, type_environment, string_table, path_fork)
        }
        ExpectedParameterType::ConstructionShape(_) => {
            // Unresolved shapes never supply a cast target; cast targets stay immediate concrete.
            CastTargetContext::None
        }
        ExpectedParameterType::ByteScalar(_) | ExpectedParameterType::UnknownExternal => {
            CastTargetContext::None
        }
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "argument parsing keeps the token stream, scope, mutable interner/string/path state, syntax contexts, and optional expectations as separate borrows"
)]
fn parse_call_arguments_inner(
    token_stream: &mut AstCursor,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    syntax_context: CallArgumentSyntaxContext,
    argument_syntax: CallArgumentSyntax,
    numeric_retention: CallArgumentNumericRetention,
    expectations: Option<&[ParameterExpectation]>,
    path_fork: &mut PathInternerFork,
) -> Result<ParsedCallArguments<OwnedExpr>, ExpressionParseError> {
    ast_log!("Creating function call arguments");
    let untyped_record = matches!(argument_syntax, CallArgumentSyntax::AnonymousConstRecord);
    let named_record =
        untyped_record || matches!(argument_syntax, CallArgumentSyntax::AnonymousCustom);
    let routed_expectations = if untyped_record { None } else { expectations };

    if let CallArgumentSyntax::UnsupportedBuiltinMember {
        member_name: Some(member_name),
        takes_no_arguments: true,
    } = argument_syntax
    {
        if token_stream.current_tag() != TokenTag::OPEN_PARENTHESIS {
            return Err(calls_data::invalid_builtin_call(
                InvalidBuiltinCallReason::MissingParentheses,
                Some(member_name),
                Some(token_stream.current_span()),
            )
            .into());
        }

        token_stream.advance();
        token_stream.skip_newlines();

        if token_stream.current_tag() != TokenTag::CLOSE_PARENTHESIS {
            return Err(calls_data::invalid_builtin_call(
                InvalidBuiltinCallReason::TakesNoArguments,
                Some(member_name),
                Some(token_stream.current_span()),
            )
            .into());
        }

        token_stream.advance();
        return Ok(ParsedCallArguments::Ready(Vec::new()));
    }

    // ------------------------
    //  Consume opening paren
    // ------------------------
    if token_stream.current_tag() != TokenTag::OPEN_PARENTHESIS {
        let found = token_stream
            .current_diagnostic_token(string_table)
            .map_err(|error| {
                InfrastructureFailure::malformed_token_projection(
                    "call opening-delimiter diagnostic",
                    error,
                )
            })?;
        return Err(token_lexical::expected_token_from_projections(
            DiagnosticToken::from_static_tag(TokenTag::OPEN_PARENTHESIS),
            found,
            Some(token_stream.current_span()),
        )
        .into());
    }

    let opening = token_stream.position();
    token_stream.advance();
    token_stream.skip_newlines();
    if token_stream.current_tag() == TokenTag::CLOSE_PARENTHESIS {
        token_stream.advance();
        return Ok(ParsedCallArguments::Ready(Vec::new()));
    }

    // Only a paired `]` ends the enclosing operand. A stray `]` in `f(1])`
    // is unexpected but does not establish that the call is unclosed.
    let interrupted_call = |stream: &AstCursor<'_>| {
        let opener = stream
            .current()
            .filter(|token| {
                stream
                    .source_tokens()
                    .is_paired_bracket_close(token.index())
            })
            .and_then(|_| stream.span_at(opening));
        unexpected_bracket_close(stream.current_span(), opener)
    };
    use crate::compiler_frontend::ast::directive_wait::DirectiveFrame;
    let (mut arguments, mut slot_router, mut current) =
        if let Some(saved) = context.directive_frame() {
            let DirectiveFrame::Arguments(frame) = saved else {
                return Err(DirectiveFrame::wrong_owner().into());
            };
            token_stream.set_position(frame.position)?;
            (frame.arguments, frame.router, Some(frame.current))
        } else {
            (
                ParsedCallArguments::Ready(Vec::new()),
                ParameterSlotRouter::new(routed_expectations, argument_syntax),
                None,
            )
        };
    // ------------------------
    //  Parse each argument
    // ------------------------
    loop {
        token_stream.skip_newlines();
        match token_stream.current_tag() {
            TokenTag::CLOSE_PARENTHESIS => {
                token_stream.advance();
                break;
            }
            TokenTag::TEMPLATE_CLOSE => return Err(interrupted_call(token_stream)),
            _ => {}
        }

        let RoutedArgument {
            named_target,
            parameter_slot,
            access_mode,
            marker_span,
        } = if let Some(current) = current.take() {
            current
        } else {
            let argument_span = Some(token_stream.current_span());
            // A missing name or the argument order must not take the blame.
            if let Some(misplaced) =
                documentation::misplaced_documentation(token_stream.current_tag(), argument_span)
            {
                return Err(misplaced.into());
            }

            reject_simple_generic_argument_type_ascription(
                token_stream,
                syntax_context,
                string_table,
            )?;
            let lookahead_base = token_stream.position();

            // Detect named-target syntax (`name = expr`) or reject unsupported variants.
            // Pure lookahead only: probe deeper tokens without advancing the stream.
            let lookahead_third_is_assign =
                lookahead_tag_at(token_stream, lookahead_base.saturating_add(2))
                    == Some(TokenTag::ASSIGN);
            let lookahead_third_is_close_paren =
                lookahead_tag_at(token_stream, lookahead_base.saturating_add(2))
                    == Some(TokenTag::CLOSE_PARENTHESIS);
            let lookahead_fourth_is_assign =
                lookahead_tag_at(token_stream, lookahead_base.saturating_add(3))
                    == Some(TokenTag::ASSIGN);
            let named_target = match token_stream.current_tag() {
                // `~name = expr` is not supported.
                TokenTag::MUTABLE
                    if next_token_tag(token_stream) == Some(TokenTag::SYMBOL)
                        && lookahead_third_is_assign =>
                {
                    return Err(token_lexical::unexpected_token_from_tag(
                        DiagnosticToken::from_static_tag(TokenTag::MUTABLE),
                        Some(token_stream.current_span()),
                    )
                    .into());
                }

                // Standard named argument: `name = expr`.
                TokenTag::SYMBOL if next_token_tag(token_stream) == Some(TokenTag::ASSIGN) => {
                    if let Some(error) = c_family_operator_mistake_near(token_stream) {
                        return Err(error.into());
                    }
                    let target_span = Some(token_stream.current_span());
                    let target_name = token_stream
                    .current_string_id_in(string_table)?
                    .ok_or_else(|| {
                        crate::compiler_frontend::compiler_errors::InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "named argument symbol had no string payload",
                        )
                    })?;
                    token_stream.advance();
                    token_stream.advance();
                    token_stream.skip_newlines();
                    Some((target_name, target_span))
                }

                // Parenthesized names like `(name) = expr` are not supported.
                TokenTag::OPEN_PARENTHESIS
                    if next_token_tag(token_stream) == Some(TokenTag::SYMBOL)
                        && lookahead_third_is_close_paren
                        && lookahead_fourth_is_assign =>
                {
                    return Err(token_lexical::unexpected_token_from_tag(
                        DiagnosticToken::from_static_tag(TokenTag::OPEN_PARENTHESIS),
                        Some(token_stream.current_span()),
                    )
                    .into());
                }

                _ => None,
            };

            if named_record && named_target.is_none() {
                return Err(token_lexical::invalid_expression(
                    InvalidExpressionReason::AnonymousRecordFieldNotNamed,
                    Some(token_stream.current_span()),
                )
                .into());
            }

            let parameter_slot = slot_router.route(
                routed_expectations,
                named_target.as_ref(),
                argument_span,
                || count_remaining_top_level_positional_items(token_stream),
                string_table,
            )?;

            let (access_mode, marker_span) = if token_stream.current_tag() == TokenTag::MUTABLE {
                let marker_span = Some(token_stream.current_span());
                token_stream.advance();
                token_stream.skip_newlines();
                (CallAccessMode::Mutable, marker_span)
            } else {
                (CallAccessMode::Shared, None)
            };

            // A named target or access mode without a following value is an error.
            if token_stream.current_tag() == TokenTag::TEMPLATE_CLOSE {
                return Err(interrupted_call(token_stream));
            }
            if token_stream.current_tag() == TokenTag::COMMA
                || token_stream.current_tag() == TokenTag::CLOSE_PARENTHESIS
            {
                let found = token_stream
                    .current_diagnostic_token(string_table)
                    .map_err(|error| {
                        InfrastructureFailure::malformed_token_projection(
                            "call argument value diagnostic",
                            error,
                        )
                    })?
                    .unwrap_or_else(|| {
                        DiagnosticToken::from_static_tag(token_stream.current_tag())
                    });
                let diagnostic = if named_record {
                    token_lexical::invalid_expression(
                        InvalidExpressionReason::AnonymousRecordFieldNotNamed,
                        Some(token_stream.current_span()),
                    )
                } else {
                    token_lexical::unexpected_token_from_tag(
                        found,
                        Some(token_stream.current_span()),
                    )
                };
                return Err(diagnostic.into());
            }

            RoutedArgument {
                named_target,
                parameter_slot,
                access_mode,
                marker_span,
            }
        };
        let position = token_stream.position();
        let parameter_expectation = parameter_slot
            .and_then(|slot| routed_expectations.and_then(|items| items.get(slot.index())));

        let callback_slot = parameter_expectation.and_then(|expectation| {
            match (&expectation.callback, &expectation.expected_type) {
                (
                    Some(contract),
                    ExpectedParameterType::Known(type_id)
                    | ExpectedParameterType::GenericParameter(type_id),
                ) => Some((*type_id, contract)),
                _ => None,
            }
        });
        let callback_argument =
            if token_stream.current_tag() == TokenTag::OPEN_CURLY && !named_record {
                let value = parse_closure_argument(
                    token_stream,
                    context,
                    callback_slot,
                    expression_builder,
                    string_table,
                    path_fork,
                )?;
                token_stream.skip_newlines();
                Some(value)
            } else if let Some((_, slot)) = callback_slot {
                parse_forwarded_callback(
                    token_stream,
                    context,
                    slot,
                    expression_builder,
                    string_table,
                )?
            } else {
                None
            };

        // A construction-shape slot keeps its literal unresolved until completion, and its ready
        // and retained arguments join the slot's numeric class.
        let construction_shape =
            parameter_expectation.and_then(|expectation| match expectation.expected_type {
                ExpectedParameterType::ConstructionShape(shape) => Some(shape),
                ExpectedParameterType::Known(_)
                | ExpectedParameterType::GenericParameter(_)
                | ExpectedParameterType::ByteScalar(_)
                | ExpectedParameterType::UnknownExternal => None,
            });
        let byte_write = match parameter_expectation.map(|slot| &slot.expected_type) {
            Some(ExpectedParameterType::ByteScalar(member)) => Some(*member),
            _ => None,
        };
        let constructor_field = matches!(
            argument_syntax,
            CallArgumentSyntax::Constructor { .. } | CallArgumentSyntax::AnonymousCustom
        );
        let mut inferred = parameter_expectation
            .map(|expectation| {
                expected_type_for_parameter_expectation(
                    expectation,
                    type_interner.environment_mut_for_derived_types(),
                    token_stream,
                    constructor_field,
                )
            })
            .unwrap_or(ExpectedType::Infer);
        let cast_target_context = parameter_expectation
            .map(|expectation| {
                cast_target_context_for_parameter_expectation(
                    expectation,
                    type_interner.environment(),
                    string_table,
                    &*path_fork,
                )
            })
            .unwrap_or(
                if matches!(syntax_context, CallArgumentSyntaxContext::PendingMember) {
                    CastTargetContext::Target(CastDestination::PendingArgument)
                } else {
                    CastTargetContext::None
                },
            );
        let mut cast_target_context = cast_target_context;
        // A Retain argument into an exact collection or map slot, or into one optional layer over
        // either, keeps its pending fragment, so the slot's exact receiver types the fragment's
        // literal leaves before body-root defaults run. The optional layer peels exactly as the
        // receiver witness peels it. A generic-parameter slot is handled by `generic_slot` below.
        // A `#` initializer has no later body-root completion: its concrete parameter already
        // supplies the context needed to type the literal at this boundary.
        let retains_known_aggregate = !context.kind.is_constant_context()
            && numeric_retention == CallArgumentNumericRetention::Retain
            && parameter_expectation.is_some_and(|expectation| match expectation.expected_type {
                ExpectedParameterType::Known(type_id) => {
                    let environment = type_interner.environment();
                    let receiver = environment.option_inner_type(type_id).unwrap_or(type_id);
                    environment.collection_shape(receiver).is_some()
                        || environment.map_shape(receiver).is_some()
                }
                ExpectedParameterType::ConstructionShape(_)
                | ExpectedParameterType::GenericParameter(_)
                | ExpectedParameterType::ByteScalar(_)
                | ExpectedParameterType::UnknownExternal => false,
            });
        // Every generic-parameter slot retains its pending fragment, so the completed call can link the
        // fragment's numeric origin to its declared generic parameter before any default applies.
        let generic_slot = parameter_expectation.is_some_and(|expectation| {
            matches!(
                expectation.expected_type,
                ExpectedParameterType::GenericParameter(_)
            )
        });
        // Only an argument list that can retain a deferral treats its arguments as owners of their
        // own complete fragment. Every other surface keeps raising non-owning deferrals, so a
        // nested parse that swallowed enclosing structure can never be consumed as a whole
        // argument by an outer retention site.
        let producer_start = context.numeric_state().forward_producer_checkpoint();
        let resources = ExpressionParseResources {
            token_stream,
            scope_context: context,
            type_interner,
            expression_builder,
            const_values,
            expected_type: &mut inferred,
            cast_target_context: &mut cast_target_context,
            value_mode: &ValueMode::ImmutableOwned,
            string_table,
            path_fork,
        };
        let argument_result = if let Some(value) = callback_argument {
            Ok(value)
        } else if untyped_record {
            // The record's type is built from its finished field types and no later receiver can
            // supply them, so each value completes here.
            parse_independent_operand(resources, |resources| {
                let mut input = ExpressionParseInput::call_argument(
                    resources,
                    true,
                    GenericCallExpectedContext::None,
                );
                input.stored_template_use = StoredTemplateUse::CONSTANT_COMPOSITION;
                input.stop_at_named_entry = true;
                create_expression_with_trailing_newline_policy(input)
            })
        } else {
            let generic_call_receiver = match parameter_expectation.map(|slot| &slot.expected_type)
            {
                Some(ExpectedParameterType::Known(type_id)) => {
                    GenericCallExpectedContext::ArgumentResult(*type_id)
                }
                Some(ExpectedParameterType::GenericParameter(_))
                    if matches!(
                        syntax_context,
                        CallArgumentSyntaxContext::GenericFunction { .. }
                    ) =>
                {
                    GenericCallExpectedContext::WaitingArgument
                }
                Some(ExpectedParameterType::GenericParameter(field)) if constructor_field => {
                    GenericCallExpectedContext::WaitingField(*field)
                }
                _ if matches!(syntax_context, CallArgumentSyntaxContext::PendingMember) => {
                    GenericCallExpectedContext::WaitingArgument
                }
                _ => GenericCallExpectedContext::None,
            };
            let mut input = ExpressionParseInput::call_argument(
                resources,
                numeric_retention == CallArgumentNumericRetention::Retain,
                generic_call_receiver,
            );
            input.construction_receiver =
                parameter_expectation.and_then(|expectation| match expectation.expected_type {
                    ExpectedParameterType::Known(type_id) => Some(type_id),
                    _ => None,
                });
            // Preserve raw byte-write arguments until width evidence can be checked.
            if construction_shape.is_some()
                || retains_known_aggregate
                || generic_slot
                || byte_write.is_some()
                || matches!(syntax_context, CallArgumentSyntaxContext::PendingMember)
            {
                input = input.with_retained_pending_numeric_fragment();
            }
            input.stop_at_named_entry = named_record;
            create_expression_with_trailing_newline_policy(input)
        };
        let argument = match argument_result {
            Ok(value) => {
                validate_argument_value(
                    const_values,
                    expression_builder,
                    expression_builder.view_owned(value)?,
                    context,
                    path_fork,
                    argument_syntax,
                )?;
                // Preserve the value-expression span, named-parameter span, and authored `~`
                // marker span independently so diagnostics can point at whichever source the
                // author must change.
                let value_span = expression_builder.view_owned(value)?.span();
                let argument = if let Some((name, target_span)) = named_target {
                    CallArgument::named(value, name, access_mode, value_span, target_span)
                } else {
                    CallArgument::positional(value, access_mode, value_span)
                };
                let argument = argument.with_marker_span(marker_span);
                let argument = if let Some(parameter_slot) = parameter_slot {
                    argument.with_parameter_slot(parameter_slot)
                } else {
                    argument
                };

                if let Some(shape) = construction_shape {
                    let mut state = context.numeric_state_mut();
                    register_shape_witness(
                        &mut state,
                        type_interner.environment(),
                        shape,
                        expression_builder
                            .view_owned(argument.value)?
                            .value_type_id()?,
                        argument.span,
                    );
                }

                DeferredCallArgument::Ready(argument)
            }
            Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                wait.frames
                    .push(DirectiveFrame::Arguments(Box::new(ArgumentFrame {
                        arguments,
                        router: slot_router,
                        position,
                        current: RoutedArgument {
                            named_target,
                            parameter_slot,
                            access_mode,
                            marker_span,
                        },
                    })));
                return Err(ExpressionParseError::DirectiveOperand(wait));
            }
            Err(error) => {
                if numeric_retention == CallArgumentNumericRetention::Propagate {
                    return Err(error);
                }

                // Only the argument's own complete fragment may be retained: a nested parse that
                // swallowed enclosing argument structure would otherwise lose that structure.
                let deferral = error.take_numeric_deferral("a call argument")?;
                // A known non-numeric parameter is the exact receiver of its argument's direct origin,
                // so its shape constrains the origin's numeric leaves before body-root defaults. A
                // numeric parameter already registers through its literal destination.
                let known_receiver =
                    parameter_expectation.and_then(|expectation| match expectation.expected_type {
                        ExpectedParameterType::Known(type_id) => Some(type_id),
                        ExpectedParameterType::ConstructionShape(_)
                        | ExpectedParameterType::GenericParameter(_)
                        | ExpectedParameterType::ByteScalar(_)
                        | ExpectedParameterType::UnknownExternal => None,
                    });
                if let Some(receiver_type_id) = known_receiver.filter(|type_id| {
                    !is_numeric_literal_destination_type_id(*type_id, type_interner.environment())
                }) {
                    // The argument's carrier leaves through its call's own error lane, so the call owns
                    // any unhandled step there; the success value still constrains the parameter.
                    register_direct_receiver_witness(
                        context,
                        type_interner.environment(),
                        expression_builder,
                        &deferral.items,
                        receiver_type_id,
                        true,
                    )?;
                    // The argument's own producers take the parameter's exact receiver, so its
                    // aggregate leaves are typed by the parameter, not by defaults or later witnesses.
                    let owned_producers =
                        producer_start..context.numeric_state().forward_producer_checkpoint();
                    let fragment = fragment_shape(
                        context,
                        type_interner.environment_mut_for_derived_types(),
                        &deferral.items,
                        expression_builder,
                    )?;
                    let mut state = context.numeric_state_mut();
                    set_forward_destinations(
                        &mut state,
                        type_interner.environment(),
                        fragment,
                        receiver_type_id,
                        &owned_producers,
                    );
                }
                // A construction-shape slot joins the retained fragment's class before any default
                // applies, so its literal shares the slot's numeric family. A forward fragment in
                // that class registers its own producer, so its natural result completes before the
                // class defaults.
                // A generic slot instead keeps its fragment as the origin of a declared generic
                // relation, linked at completion. Only a forward fragment registers a producer here.
                let (forward, origin_shape) = match construction_shape {
                    Some(shape) => {
                        let fragment = fragment_shape(
                            context,
                            type_interner.environment_mut_for_derived_types(),
                            &deferral.items,
                            expression_builder,
                        )?;
                        let mut state = context.numeric_state_mut();
                        // The forward flag is read before the union, which ORs a forward shape's
                        // flag into the class; a raw fragment must not register as a producer.
                        let class = state.forward_numeric_class(fragment);
                        union_shape_classes(
                            &mut state,
                            type_interner.environment(),
                            fragment,
                            shape,
                        );
                        (class.map(|class| (class, fragment)), None)
                    }
                    None if generic_slot
                        && (crate::compiler_frontend::ast::generic_functions::waiting::waiting_call(
                            &deferral.items,
                        )
                        .is_some()
                            || crate::compiler_frontend::ast::statements::collections::waiting_field_literal(
                                &deferral.items,
                            )
                            .is_some()) =>
                    {
                        // This is a signature dependency, not a numeric origin or forward producer.
                        (None, None)
                    }
                    None if generic_slot => {
                        let fragment = fragment_shape_with_handling(
                            context,
                            type_interner.environment_mut_for_derived_types(),
                            &deferral.items,
                            expression_builder,
                            true,
                        )?;
                        let class = context.numeric_state_mut().forward_numeric_class(fragment);
                        (class.map(|class| (class, fragment)), Some(fragment))
                    }
                    None => (None, None),
                };

                let (target_param, target_span) = match named_target {
                    Some((name, span)) => (Some(name), span),
                    None => (None, None),
                };
                let argument_shape = || {
                    let mut state = context.numeric_state_mut();
                    DeferredCallArgumentShape {
                        target_param,
                        access_mode,
                        marker_span,
                        value_span: deferral.span,
                        target_span,
                        parameter_slot,
                        following_separator_span: None,
                        origin_shape,
                        order: state.take_authored_order(),
                        producers: producer_start..state.forward_producer_checkpoint(),
                    }
                };
                let expression = deferred_numeric_expression(
                    deferral.items,
                    deferral.expected,
                    deferral.value_mode,
                    deferral.span,
                    deferral.suffix,
                );
                if let Some(member) = byte_write {
                    require_byte_write_width(
                        &expression,
                        member,
                        context,
                        type_interner.environment(),
                        expression_builder,
                    )?;
                }
                match forward {
                    Some((class, fragment)) => {
                        let mut typed_errors =
                            fragment_typed_error_summary(expression_builder, &expression.items)?;
                        typed_errors.record_suffix(expression.suffix);
                        let producer = context.numeric_state_mut().register_forward_producer(
                            class,
                            fragment,
                            expression,
                            context.numeric_policy.get(),
                        )?;
                        DeferredCallArgument::Forward {
                            shape: argument_shape(),
                            producer,
                            typed_errors,
                        }
                    }
                    None => DeferredCallArgument::Retained {
                        shape: argument_shape(),
                        expression,
                    },
                }
            }
        };

        // A number-dependent argument stops before its trailing newlines, unlike a finished one.
        token_stream.skip_newlines();
        let (argument, list_ended) = match token_stream.current_tag() {
            TokenTag::COMMA => {
                let separator_span = Some(token_stream.current_span());
                token_stream.advance();
                token_stream.skip_newlines();
                let argument = with_following_separator_span(argument, separator_span);
                (argument, false)
            }
            TokenTag::CLOSE_PARENTHESIS => {
                token_stream.advance();
                (argument, true)
            }
            TokenTag::TEMPLATE_CLOSE => return Err(interrupted_call(token_stream)),
            _ => {
                let found = token_stream
                    .current_diagnostic_token(string_table)
                    .map_err(|error| {
                        InfrastructureFailure::malformed_token_projection(
                            "call argument separator diagnostic",
                            error,
                        )
                    })?
                    .unwrap_or_else(|| {
                        DiagnosticToken::from_static_tag(token_stream.current_tag())
                    });
                let diagnostic = if named_record && current_token_starts_named_entry(token_stream) {
                    token_lexical::expected_token_from_projections(
                        DiagnosticToken::from_static_tag(TokenTag::COMMA),
                        Some(found),
                        Some(token_stream.current_span()),
                    )
                } else {
                    token_lexical::unexpected_token_from_tag(
                        found,
                        Some(token_stream.current_span()),
                    )
                };
                return Err(diagnostic.into());
            }
        };

        arguments = match (arguments, argument) {
            (ParsedCallArguments::Ready(mut ready), DeferredCallArgument::Ready(argument)) => {
                ready.push(argument);
                ParsedCallArguments::Ready(ready)
            }
            (
                ParsedCallArguments::Ready(ready),
                retained @ (DeferredCallArgument::Retained { .. }
                | DeferredCallArgument::Forward { .. }),
            ) => {
                let mut retained_arguments = Vec::with_capacity(ready.len() + 1);
                retained_arguments.extend(ready.into_iter().map(|argument| {
                    DeferredCallArgument::Ready(argument.map_value(OwnedExpr::id))
                }));
                retained_arguments.push(retained.map_value(OwnedExpr::id));
                ParsedCallArguments::Retained(retained_arguments)
            }
            (ParsedCallArguments::Retained(mut retained), argument) => {
                retained.push(argument.map_value(OwnedExpr::id));
                ParsedCallArguments::Retained(retained)
            }
        };
        if list_ended {
            break;
        }
    }

    Ok(arguments)
}

/// Records the authored comma span on a completed or retained argument.
///
/// WHY: both argument shapes carry the separator only for diagnostics, and the retained shape
///      must keep it as the authored routing fact instead of a rebuilt argument.
fn with_following_separator_span<E>(
    argument: DeferredCallArgument<E>,
    separator_span: Option<SourceSpan>,
) -> DeferredCallArgument<E> {
    match argument {
        DeferredCallArgument::Ready(argument) => {
            DeferredCallArgument::Ready(argument.with_following_separator_span(separator_span))
        }
        DeferredCallArgument::Retained {
            mut shape,
            expression,
        } => {
            shape.following_separator_span = separator_span;
            DeferredCallArgument::Retained { shape, expression }
        }
        DeferredCallArgument::Forward {
            mut shape,
            producer,
            typed_errors,
        } => {
            shape.following_separator_span = separator_span;
            DeferredCallArgument::Forward {
                shape,
                producer,
                typed_errors,
            }
        }
    }
}

/// Returns whether the current argument is exactly `none` before its call delimiter.
///
fn argument_is_bare_none(token_stream: &AstCursor) -> bool {
    if token_stream.current_tag() != TokenTag::NONE_LITERAL {
        return false;
    }

    let mut next_index = token_stream.position().saturating_add(1);
    while lookahead_tag_at(token_stream, next_index) == Some(TokenTag::NEWLINE) {
        next_index = next_index.saturating_add(1);
    }

    lookahead_tag_at(token_stream, next_index)
        .is_some_and(|tag| matches!(tag, TokenTag::COMMA | TokenTag::CLOSE_PARENTHESIS))
}

/// Validate required operands before a projection can hide a field. They
/// cannot become stored values until declaration completion selects the call.
pub(super) fn retains_const_field(
    value: ExprId,
    context: &ScopeContext,
    expression_builder: &AstExpressionBuilder,
    const_values: &ConstValueStore,
    path_fork: &PathInternerFork,
) -> Result<bool, ExpressionParseError> {
    if !has_deferred_required_call(value, expression_builder, context)? {
        return Ok(false);
    }
    // Routed dependencies are not yet values. The scheduler validates them before execution.
    Ok(context.schedules_required_calls()
        || context.is_const_body()
        || super::function_calls::const_argument_kind(
            expression_builder.view(value)?,
            context,
            expression_builder,
            const_values,
            path_fork,
        )?
        .is_compile_time_value())
}

/// Validate the argument at its own receiving boundary.
///
/// Anonymous records reuse the canonical expression const classifier rather than filtering
/// tokens or adding another evaluator.
fn validate_argument_value(
    const_values: &ConstValueStore,
    expression_builder: &AstExpressionBuilder,
    value: ExpressionView<'_>,
    context: &ScopeContext,
    path_fork: &PathInternerFork,
    syntax: CallArgumentSyntax,
) -> Result<(), ExpressionParseError> {
    let receiver = match syntax {
        CallArgumentSyntax::Constructor { .. }
        | CallArgumentSyntax::AnonymousCustom
        | CallArgumentSyntax::AnonymousConstRecord => ValueReceiverContext::ConstructorArgument,
        CallArgumentSyntax::Assertion { .. } => ValueReceiverContext::AssertionArgument,
        _ => ValueReceiverContext::FunctionArgument,
    };
    value.require_single(receiver)?;
    if !matches!(syntax, CallArgumentSyntax::AnonymousConstRecord) {
        return Ok(());
    }

    let is_placeholder_reference =
        if let ExpressionOperationView::Reference(path) = value.operation() {
            path_fork
                .component(path)
                .and_then(|name| context.get_reference(&name))
                .and_then(|reference| {
                    reference
                        .ready_declaration()
                        .map(|declaration| context.is_unresolved_constant_placeholder(declaration))
                })
                .unwrap_or(false)
        } else {
            false
        };

    let is_compile_time_value = is_placeholder_reference
        || retains_const_field(
            value.id(),
            context,
            expression_builder,
            const_values,
            path_fork,
        )?
        || value
            .const_value_kind_with_template_classifier(const_values, &mut |template| {
                classify_template_from_effective_tir(
                    template,
                    &context.template_ir_store,
                    expression_builder,
                    const_values,
                    Some(context.external_package_registry.as_ref()),
                )
            })?
            .is_compile_time_value();

    if is_compile_time_value {
        return Ok(());
    }

    Err(choices_control_flow::compile_time_evaluation_error(
        CompileTimeEvaluationErrorReason::ConstantInitializerNotFoldable,
        None,
        value.span(),
    )
    .into())
}

pub(crate) struct ArgumentFrame {
    arguments: ParsedCallArguments<OwnedExpr>,
    router: ParameterSlotRouter,
    current: RoutedArgument,
    position: usize,
}

struct RoutedArgument {
    named_target: Option<(StringId, Option<SourceSpan>)>,
    parameter_slot: Option<ParameterSlot>,
    access_mode: CallAccessMode,
    marker_span: Option<SourceSpan>,
}

struct ParameterSlotRouter {
    argument_syntax: CallArgumentSyntax,
    parameter_name_to_slot: FxHashMap<StringId, usize>,
    named_target_spans: Option<FxHashMap<StringId, Option<SourceSpan>>>,
    positional_cursor: usize,
    saw_named_argument: bool,
    supplied_at: Vec<Option<SourceSpan>>,
}

impl ParameterSlotRouter {
    fn new(
        expectations: Option<&[ParameterExpectation]>,
        argument_syntax: CallArgumentSyntax,
    ) -> Self {
        let parameter_name_to_slot = expectations
            .filter(|_| !matches!(argument_syntax, CallArgumentSyntax::UnsupportedCall { .. }))
            .map(|items| {
                items
                    .iter()
                    .enumerate()
                    .filter_map(|(index, expectation)| expectation.name.map(|name| (name, index)))
                    .collect()
            })
            .unwrap_or_default();
        let named_target_spans =
            matches!(argument_syntax, CallArgumentSyntax::AnonymousConstRecord)
                .then(FxHashMap::default);

        Self {
            argument_syntax,
            parameter_name_to_slot,
            named_target_spans,
            positional_cursor: 0,
            saw_named_argument: false,
            supplied_at: vec![None; expectations.map_or(0, <[_]>::len)],
        }
    }

    fn route(
        &mut self,
        expectations: Option<&[ParameterExpectation]>,
        named_target: Option<&(StringId, Option<SourceSpan>)>,
        argument_span: Option<SourceSpan>,
        remaining_positional: impl FnOnce() -> usize,
        string_table: &mut StringTable,
    ) -> Result<Option<ParameterSlot>, ExpressionParseError> {
        if let Some(named_target_spans) = self.named_target_spans.as_mut()
            && let Some((target_name, target_span)) = named_target
        {
            if let Some(first_span) = named_target_spans.get(target_name) {
                let diagnostic =
                    names_declarations::duplicate_declaration(*target_name, *target_span);
                let diagnostic = if let Some(first_span) = first_span {
                    diagnostic.with_label(
                        Some(*first_span),
                        Some(LabelDraftMessage::PreviousDeclaration),
                    )
                } else {
                    diagnostic
                };
                return Err(diagnostic.into());
            }
            named_target_spans.insert(*target_name, *target_span);
        }

        if let Some((_, target_span)) = named_target {
            match self.argument_syntax {
                CallArgumentSyntax::UnsupportedCall { callee_name } => {
                    return Err(calls_data::invalid_call_shape(
                        InvalidCallShapeReason::NamedArgumentsNotSupported,
                        callee_name,
                        *target_span,
                    )
                    .into());
                }
                CallArgumentSyntax::UnsupportedBuiltinMember { member_name, .. } => {
                    return Err(calls_data::invalid_builtin_call(
                        InvalidBuiltinCallReason::NamedArgumentsNotSupported,
                        member_name,
                        *target_span,
                    )
                    .into());
                }
                _ => {}
            }
        }

        let Some(expectations) = expectations else {
            if named_target.is_some() {
                self.saw_named_argument = true;
            } else {
                self.positional_cursor += 1;
            }

            return Ok(None);
        };

        if let Some((target_name, target_span)) = named_target {
            self.saw_named_argument = true;
            let Some(slot) = self.parameter_name_to_slot.get(target_name).copied() else {
                return Err(calls_data::invalid_call_shape(
                    InvalidCallShapeReason::NamedArgumentNotFound {
                        name: *target_name,
                        known_parameters: known_parameter_names(expectations),
                    },
                    self.callee_name(string_table),
                    *target_span,
                )
                .into());
            };

            if let Some(first) = self.supplied_at[slot] {
                let diagnostic = calls_data::invalid_call_shape(
                    InvalidCallShapeReason::DuplicateArgument {
                        parameter_name: expectations[slot].name,
                        parameter_index: slot,
                    },
                    self.callee_name(string_table),
                    *target_span,
                )
                .with_label(Some(first), None);
                return Err(diagnostic.into());
            }
            self.supplied_at[slot] = *target_span;
            return Ok(Some(ParameterSlot::new(slot)));
        }

        if self.saw_named_argument {
            return Err(calls_data::invalid_call_shape(
                InvalidCallShapeReason::PositionalAfterNamed,
                self.callee_name(string_table),
                argument_span,
            )
            .into());
        }

        // Positional arguments precede all named arguments, so this is a dense prefix.
        let slot_count = expectations.len();
        if self.positional_cursor >= slot_count {
            let remaining = remaining_positional().max(1);
            return Err(calls_data::invalid_call_shape(
                InvalidCallShapeReason::ExtraPositionalArgument {
                    expected_count: slot_count,
                    provided_count: self.positional_cursor + remaining,
                },
                self.callee_name(string_table),
                argument_span,
            )
            .into());
        }

        let slot = self.positional_cursor;
        self.supplied_at[slot] = argument_span;
        self.positional_cursor += 1;
        Ok(Some(ParameterSlot::new(slot)))
    }

    fn callee_name(&self, string_table: &mut StringTable) -> Option<StringId> {
        match self.argument_syntax {
            CallArgumentSyntax::Supported { callee_name }
            | CallArgumentSyntax::Assertion { callee_name }
            | CallArgumentSyntax::UnsupportedCall { callee_name } => callee_name,
            CallArgumentSyntax::Constructor { callee_name } => {
                Some(callee_name.diagnostic_callee_name(string_table))
            }
            CallArgumentSyntax::UnsupportedBuiltinMember { .. }
            | CallArgumentSyntax::AnonymousCustom
            | CallArgumentSyntax::AnonymousConstRecord => None,
        }
    }
}

/// Route an authored argument list exactly once, when the late receiver selects its contract.
pub(crate) fn route_pending_member_arguments(
    arguments: &mut [DeferredCallArgument],
    expectations: &[ParameterExpectation],
    syntax: CallArgumentSyntax,
    string_table: &mut StringTable,
) -> Result<(), ExpressionParseError> {
    let mut router = ParameterSlotRouter::new(Some(expectations), syntax);
    let total = arguments.len();
    for (index, argument) in arguments.iter_mut().enumerate() {
        let (name, name_span, span, slot) = match argument {
            DeferredCallArgument::Ready(argument) => (
                argument.target_param,
                argument.target_span,
                argument.span,
                &mut argument.parameter_slot,
            ),
            DeferredCallArgument::Retained { shape, .. }
            | DeferredCallArgument::Forward { shape, .. } => (
                shape.target_param,
                shape.target_span,
                shape.value_span,
                &mut shape.parameter_slot,
            ),
        };
        if let CallArgumentSyntax::UnsupportedBuiltinMember {
            member_name,
            takes_no_arguments: true,
        } = syntax
        {
            return Err(calls_data::invalid_builtin_call(
                InvalidBuiltinCallReason::TakesNoArguments,
                member_name,
                name_span.or(span),
            )
            .into());
        }
        *slot = router.route(
            Some(expectations),
            name.map(|name| (name, name_span)).as_ref(),
            name_span.or(span),
            || total - index,
            string_table,
        )?;
    }
    Ok(())
}

/// Apply the selected slot to retained argument syntax; casts do not inherit literal witnesses.
pub(crate) fn give_pending_member_argument_receiver(
    expression: &mut DeferredNumericExpression,
    expectation: &ParameterExpectation,
    context: &ScopeContext,
    type_interner: &AstTypeInterner<'_>,
    expression_builder: &AstExpressionBuilder,
    string_table: &StringTable,
    path_fork: &PathInternerFork,
) -> Result<(), ExpressionParseError> {
    let environment = type_interner.environment();
    if let ExpectedParameterType::Known(type_id) = expectation.expected_type {
        expression.expected = expected_type_for_resolved_parameter(type_id, environment);
    }
    for item in &mut expression.items {
        if let ExpressionRpnItem::PendingNumericCast {
            destination: destination @ CastDestination::PendingArgument,
            span,
            ..
        } = item
        {
            let target = match expectation.expected_type {
                ExpectedParameterType::Known(type_id) => {
                    cast_target_context_for_type_id(type_id, environment, string_table, path_fork)
                }
                ExpectedParameterType::GenericParameter(target_type_id) => {
                    CastTargetContext::TargetIsGenericParameter { target_type_id }
                }
                _ => CastTargetContext::None,
            };
            *destination = cast_destination_for_context(target, *span)?;
        }
    }
    if let ExpectedParameterType::ByteScalar(member) = expectation.expected_type {
        require_byte_write_width(expression, member, context, environment, expression_builder)?;
    }
    Ok(())
}

fn known_parameter_names(expectations: &[ParameterExpectation]) -> Vec<StringId> {
    expectations
        .iter()
        .filter_map(|expectation| expectation.name)
        .collect()
}
/// Read-only tag lookahead through the canonical cursor view.
///
/// WHAT: probes one stable token tag without advancing the stream.
/// WHY: call-argument named-target and bare-`none` scans must not clone wide payload-bearing
/// token values.
fn lookahead_tag_at(token_stream: &AstCursor, index: usize) -> Option<TokenTag> {
    token_stream.token_ref_at(index).map(|token| token.tag())
}

fn next_token_tag(token_stream: &AstCursor) -> Option<TokenTag> {
    token_stream.token_ref_at_offset(1).map(|token| token.tag())
}

fn current_token_starts_named_entry(token_stream: &AstCursor) -> bool {
    token_stream.current_tag() == TokenTag::SYMBOL
        && next_token_tag(token_stream) == Some(TokenTag::ASSIGN)
}

fn reject_simple_generic_argument_type_ascription(
    token_stream: &AstCursor,
    syntax_context: CallArgumentSyntaxContext,
    string_table: &mut StringTable,
) -> Result<(), ExpressionParseError> {
    let CallArgumentSyntaxContext::GenericFunction { function_name } = syntax_context else {
        return Ok(());
    };

    if !starts_simple_value_with_attached_type(token_stream, string_table)? {
        return Ok(());
    }

    let type_span = token_stream.span_at(token_stream.position().saturating_add(1));
    let Some(type_span) = type_span else {
        return Ok(());
    };

    Err(generics_traits_api::invalid_generic_instantiation(
        function_name,
        InvalidGenericInstantiationReason::ExplicitCallTypeArgumentsUnsupported,
        Some(type_span),
    )
    .into())
}
/// True for a simple literal followed by a predefined type spelling.
///
/// This deliberately stays small: broader type-looking symbol recovery would be speculative in
/// the shared call parser and could change ordinary call errors.
fn starts_simple_value_with_attached_type(
    token_stream: &AstCursor,
    string_table: &mut StringTable,
) -> Result<bool, InfrastructureFailure> {
    let base = token_stream.position();
    let Some(value_tag) = lookahead_tag_at(token_stream, base) else {
        return Ok(false);
    };
    let type_position = base.saturating_add(1);
    let Some(type_tag) = lookahead_tag_at(token_stream, type_position) else {
        return Ok(false);
    };
    let Some(boundary_tag) = lookahead_tag_at(token_stream, base.saturating_add(2)) else {
        return Ok(false);
    };

    if !matches!(
        value_tag,
        TokenTag::NUMERIC_LITERAL
            | TokenTag::STRING_SLICE_LITERAL
            | TokenTag::BOOL_LITERAL
            | TokenTag::CHAR_LITERAL
            | TokenTag::NONE_LITERAL
    ) || !matches!(
        boundary_tag,
        TokenTag::COMMA | TokenTag::CLOSE_PARENTHESIS | TokenTag::NEWLINE
    ) {
        return Ok(false);
    }

    Ok(type_tag.is_builtin_scalar_type_name()
        || type_tag == TokenTag::DATATYPE_NONE
        || (type_tag == TokenTag::SYMBOL
            && token_stream
                .token_string_id_at_in(type_position, string_table)?
                .is_some_and(|name| string_table.resolve(name) == STRING_TYPE_SPELLING)))
}

#[cfg(test)]
#[path = "tests/function_call_tests.rs"]
mod function_call_tests;
