//! Generic free-function call inference.
//!
//! Infers type arguments and substitutes the declared signature for source functions and trusted
//! scalar bindings. Executable source calls request body materialisation; bindings finish as
//! ordinary external calls with registry-owned targets. Symbolic template validation publishes
//! neither kind of executable work.

use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::expressions::call_argument::{
    CallArgument, order_call_argument_refs_by_retained_slot,
};
use crate::compiler_frontend::ast::expressions::call_arguments::{
    CallArgumentSyntax, ParsedCallArguments, expected_type_for_resolved_parameter,
    parse_generic_call_arguments_typed,
};
use crate::compiler_frontend::ast::expressions::call_validation::{
    CallArgumentResolutionContext, CallDiagnosticContext, CallDiagnosticName,
    ExpectedParameterType, ParameterExpectation, expectations_from_user_parameters,
    generic_template_expectations, resolve_call_arguments, resolve_call_arguments_shape_and_access,
};
use crate::compiler_frontend::ast::expressions::closures::instantiate_closure_slot;
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExpressionOperationView, OwnedExpr, ResolvedCallableTarget,
};
use crate::compiler_frontend::ast::expressions::expression_types::FallibleExpressionHandling;
use crate::compiler_frontend::ast::expressions::function_calls::{
    CallFinishContext, ParsedExternalFunctionCall, ParsedFunctionCallExpression,
    RetainedCallHandlingInput, emit_external_function_call,
    external_call_requires_float_validation, finish_external_function_call_expression,
    parse_retained_call_authored_handling, retained_pending_call_operand,
};
use crate::compiler_frontend::ast::expressions::option_propagation::option_propagation_operand_receiver;
use crate::compiler_frontend::ast::expressions::parse_expression_dispatch::generic_call_receiver_boundary;
use crate::compiler_frontend::ast::generic_bounds::{
    BoundDemand, BoundEvidenceSelection, BoundLookup, GenericBoundEvidenceContext, select_bound,
    validate_numeric_limit,
};
use crate::compiler_frontend::ast::generic_functions::diagnostics::{
    cannot_infer_generic_function_arguments, conflicting_generic_function_argument,
    recursive_generic_function_instantiation,
};
use crate::compiler_frontend::ast::generic_functions::numeric_origins::{
    GenericErrorReturn, GenericNumericSignatureInput, link_generic_numeric_signature,
};
use crate::compiler_frontend::ast::generic_functions::{
    GenericFunctionInstanceKey, GenericFunctionInstantiationRequest, GenericFunctionTemplate,
};
use crate::compiler_frontend::ast::module_ast::scope_context::ScopeContext;
use crate::compiler_frontend::ast::numeric_construction::{
    CompletedExpression, DeferredCall, DeferredCallArgument, DeferredCallHandling,
    DeferredExpressionCompletion, DeferredExpressionServices, DeferredGenericCall,
    item_is_literal_recipe_shape, merged_receiver_type,
};
use crate::compiler_frontend::ast::numeric_known_shape::{KnownShape, materialise_known_shape};
use crate::compiler_frontend::ast::statements::fallible_handling::{
    FallibleCallSite, HandledFallibleCall, call_success_is_optional, non_fallible_handler_reason,
    parse_fallible_handling_suffix_for_call_expression,
    token_stream_starts_typed_propagation_suffix, validate_postfix_propagation_contract,
};
use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
use crate::compiler_frontend::ast::statements::never_call::{NeverCall, NeverCallTarget};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CapacityResource;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow::invalid_fallible_handling;
use crate::compiler_frontend::compiler_messages::diagnostics::families::names_declarations;
use crate::compiler_frontend::compiler_messages::diagnostics::families::token_lexical;
use crate::compiler_frontend::compiler_messages::{
    DiagnosticBag, InvalidCallShapeReason, ValueReceiverContext,
};
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::generic_bindings::{BindingConflict, GenericTypeBindings};
use crate::compiler_frontend::datatypes::ids::{
    GenericParameterId, GenericParameterListId, TypeId,
};
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::datatypes::{CallableEvaluation, FunctionReturnContract};
use crate::compiler_frontend::external_packages::ExternalFunctionId;
use crate::compiler_frontend::instrumentation::ast_counters::{AstCounter, increment_ast_counter};
#[cfg(feature = "benchmark_counters")]
use crate::compiler_frontend::instrumentation::{FrontendCounter, increment_frontend_counter};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use crate::compiler_frontend::type_coercion::parse_context::ExpectedType;
use rustc_hash::FxHashMap;
use std::fmt::Write as _;
use std::rc::Rc;
use std::sync::Arc;

/// A ready call can borrow either template. A retained binding reuses the environment's shared
/// projection rather than cloning its signature per call.
#[derive(Clone, Copy)]
pub(crate) enum GenericCallTemplate<'a> {
    Source(&'a GenericFunctionTemplate),
    External(&'a Arc<GenericFunctionTemplate>),
}

impl<'a> GenericCallTemplate<'a> {
    fn as_template(self) -> &'a GenericFunctionTemplate {
        match self {
            Self::Source(template) => template,
            Self::External(template) => template,
        }
    }

    fn into_retained(self, context: &ScopeContext) -> Arc<GenericFunctionTemplate> {
        match self {
            Self::Source(template) => context.retain_source_template(template),
            Self::External(template) => Arc::clone(template),
        }
    }
}

/// Input bundle for generic call inference.
pub(crate) struct GenericFunctionCallParseInput<'a, 'b, 'tokens> {
    pub(crate) token_stream: &'a mut AstCursor<'tokens>,
    pub(crate) template: GenericCallTemplate<'a>,
    pub(crate) context: &'a ScopeContext,
    pub(crate) expected_context: GenericCallExpectedContext<'a>,
    pub(crate) enclosing_groups: usize,
    pub(crate) value_required: bool,
    pub(crate) allow_boundary_catch: bool,
    pub(crate) call_span: Option<SourceSpan>,
    pub(crate) warnings: Option<&'a mut DiagnosticBag>,
    pub(crate) type_interner: &'a mut AstTypeInterner<'b>,
    pub(crate) expression_builder: &'a mut AstExpressionBuilder,
    pub(crate) const_values: &'a mut ConstValueStore,
    pub(crate) string_table: &'a mut StringTable,
    pub(crate) path_fork: &'a mut PathInternerFork,
}

/// Only an immediate receiving slot can park an unresolved call. A free
/// expression must select its types now, except for existing numeric origins.
#[derive(Clone, Copy)]
pub(crate) enum GenericCallExpectedContext<'a> {
    ImmediateResult(&'a [TypeId]),
    ArgumentResult(TypeId),
    /// A known entry type can select a scalar member without enabling generic
    /// result inference or boundary recovery in a nested collection expression.
    PostfixResult(TypeId),
    WaitingArgument,
    /// A generic field of an as-yet unapplied constructor. It can also own
    /// incomplete literals that will receive the enclosing application.
    WaitingField(TypeId),
    /// The declared entry type, if known, can identify contextual constructors.
    WaitingElement(WaitingElementContext),
    None,
}

#[derive(Clone, Copy)]
pub(crate) enum WaitingElementContext {
    /// A collection element or map key can wait only for a constructor receiver.
    Stored(Option<TypeId>),
    /// A whole map value also receives generic success-result evidence.
    MapValue(Option<TypeId>),
}

impl GenericCallExpectedContext<'_> {
    pub(crate) fn accepts_waiting_result(self, boundary: TokenTag) -> bool {
        match self {
            Self::WaitingArgument | Self::WaitingField(_) => {
                matches!(boundary, TokenTag::COMMA | TokenTag::CLOSE_PARENTHESIS)
            }
            Self::WaitingElement(WaitingElementContext::MapValue(_)) => {
                matches!(
                    boundary,
                    TokenTag::COMMA | TokenTag::TEMPLATE_CLOSE | TokenTag::CATCH
                )
            }
            _ => false,
        }
    }
}

/// Result evidence after checking the whole authored expression boundary.
pub(crate) enum GenericCallResultReceiver<'a> {
    Results(&'a [TypeId]),
    Single(TypeId),
    WaitingArgument,
    None,
}

impl GenericCallResultReceiver<'_> {
    pub(crate) fn expected_context(&self) -> GenericCallExpectedContext<'_> {
        match self {
            Self::Results(results) => GenericCallExpectedContext::ImmediateResult(results),
            Self::Single(result) => {
                GenericCallExpectedContext::ImmediateResult(std::slice::from_ref(result))
            }
            Self::WaitingArgument => GenericCallExpectedContext::WaitingArgument,
            Self::None => GenericCallExpectedContext::None,
        }
    }
}

/// Keep the receiving site's evidence only when the call consumes the whole expression.
/// Lookahead respects grouping and handling without consuming either.
pub(crate) fn generic_call_result_receiver<'a>(
    expected_context: GenericCallExpectedContext<'a>,
    token_stream: &AstCursor<'_>,
    enclosing_groups: usize,
    scope_context: &ScopeContext,
    type_environment: &mut TypeEnvironment,
) -> GenericCallResultReceiver<'a> {
    if matches!(expected_context, GenericCallExpectedContext::None) {
        return GenericCallResultReceiver::None;
    }
    let Some((boundary, propagates_option)) =
        generic_call_receiver_boundary(token_stream, enclosing_groups, true)
    else {
        return GenericCallResultReceiver::None;
    };
    let results = match expected_context {
        GenericCallExpectedContext::ArgumentResult(receiver)
            if matches!(boundary, TokenTag::COMMA | TokenTag::CLOSE_PARENTHESIS) =>
        {
            return GenericCallResultReceiver::Single(if propagates_option {
                option_propagation_operand_receiver(receiver, scope_context, type_environment)
            } else {
                receiver
            });
        }
        context if context.accepts_waiting_result(boundary) => {
            return GenericCallResultReceiver::WaitingArgument;
        }
        GenericCallExpectedContext::ImmediateResult(results) if boundary == TokenTag::COMMA => {
            // A comma after the whole producer selects one slot, not a multi-success return.
            &results[..results.len().min(1)]
        }
        GenericCallExpectedContext::ImmediateResult(results) => results,
        _ => return GenericCallResultReceiver::None,
    };
    if let ([result], true) = (results, propagates_option) {
        GenericCallResultReceiver::Single(option_propagation_operand_receiver(
            *result,
            scope_context,
            type_environment,
        ))
    } else {
        GenericCallResultReceiver::Results(results)
    }
}

struct GenericFunctionCallFinishInput<'a, 'b, 'tokens> {
    token_stream: &'a mut AstCursor<'tokens>,
    context: &'a ScopeContext,
    call: HandledFallibleCall,
    declaration_path: PathId,
    error_return_type_id: Option<TypeId>,
    value_required: bool,
    allow_boundary_catch: bool,
    warnings: Option<&'a mut DiagnosticBag>,
    type_interner: &'a mut AstTypeInterner<'b>,
    expression_builder: &'a mut AstExpressionBuilder,
    const_values: &'a mut ConstValueStore,
    string_table: &'a mut StringTable,
    path_fork: &'a mut PathInternerFork,
}

/// Which lane a generic call is parsed in.
///
/// WHAT: an instance call infers, validates, resolves, and publishes an instantiation request; a
///       template-validation call checks only the template body's own call shapes.
/// WHY: validating a generic body must never instantiate it, so template calls never publish.
#[derive(Clone, Copy)]
enum GenericCallLane {
    Instance,
    TemplateValidation,
}

fn parse_generic_call_in_lane(
    input: GenericFunctionCallParseInput<'_, '_, '_>,
    lane: GenericCallLane,
) -> Result<ParsedFunctionCallExpression, ExpressionParseError> {
    increment_ast_counter(AstCounter::GenericCallIntakes);
    let template = input.template.as_template();
    let callee_name = input.path_fork.component(template.function_path);
    let argument_syntax = if template.external_binding.is_some() {
        CallArgumentSyntax::UnsupportedCall { callee_name }
    } else {
        CallArgumentSyntax::Supported { callee_name }
    };
    let parameter_expectations = generic_template_expectations(
        &template.signature.parameters,
        input.path_fork,
        input.type_interner.environment(),
    );
    let producer_start = input.context.numeric_state().forward_producer_checkpoint();
    let parsed_arguments = parse_generic_call_arguments_typed(
        input.token_stream,
        input.context,
        input.type_interner,
        input.expression_builder,
        input.const_values,
        input.string_table,
        callee_name,
        argument_syntax,
        &parameter_expectations,
        input.path_fork,
    )?;
    let owned_producers =
        producer_start..input.context.numeric_state().forward_producer_checkpoint();

    // Bindings have required positional slots. Diagnose an omitted slot before the absence
    // of its type evidence can turn an arity error into an inference error.
    if template.external_binding.is_some() {
        let provided_count = match &parsed_arguments {
            ParsedCallArguments::Ready(arguments) => arguments.len(),
            ParsedCallArguments::Retained(arguments) => arguments.len(),
        };
        if provided_count < parameter_expectations.len() {
            return Err(calls_data::invalid_call_shape(
                InvalidCallShapeReason::MissingArgument {
                    parameter_name: None,
                    parameter_index: provided_count,
                },
                callee_name,
                input.call_span,
            )
            .into());
        }
    }

    let result_receiver = generic_call_result_receiver(
        input.expected_context,
        input.token_stream,
        input.enclosing_groups,
        input.context,
        input.type_interner.environment_mut_for_derived_types(),
    );
    let expected_context = result_receiver.expected_context();
    let raw_arguments = match parsed_arguments {
        ParsedCallArguments::Ready(arguments) => arguments,
        ParsedCallArguments::Retained(arguments) => {
            return retain_generic_call(
                input,
                expected_context,
                parameter_expectations,
                arguments,
                owned_producers,
                lane,
            );
        }
    };
    // An open argument destination is permission to wait, not a reason to
    // retain a call whose own arguments already determine its signature.
    let Some(inference) = infer_generic_function_call_with_expectations(
        GenericFunctionInferenceInput {
            template,
            context: input.context,
            raw_arguments: &raw_arguments,
            expression_builder: input.expression_builder,
            expected_context,
            call_span: input.call_span,
            receiver: None,
            type_environment: input.type_interner.environment_mut_for_derived_types(),
            string_table: input.string_table,
            path_fork: input.path_fork,
        },
        &parameter_expectations,
    )?
    else {
        let arguments = raw_arguments
            .into_iter()
            .map(|argument| DeferredCallArgument::Ready(argument.map_value(OwnedExpr::id)))
            .collect();
        return retain_generic_call(
            input,
            expected_context,
            parameter_expectations,
            arguments,
            owned_producers,
            lane,
        );
    };
    finish_ready_generic_call(input, raw_arguments, inference, lane)
}

/// Records propagation on a waiting free call before its error type is known.
/// The declaration must provide an error channel, and wakeup checks its resolved type.
pub(crate) fn parse_waiting_generic_propagation(
    token_stream: &mut AstCursor<'_>,
    context: &ScopeContext,
    environment: &TypeEnvironment,
    template: &GenericFunctionTemplate,
    waiting: bool,
) -> Result<Option<DeferredCallHandling>, ExpressionParseError> {
    if !waiting
        || template.signature.return_contract.error_slot().is_none()
        || token_stream.current_tag() != TokenTag::BANG
    {
        return Ok(None);
    }
    let span = Some(token_stream.current_span());
    token_stream.advance();
    validate_postfix_propagation_contract(context, None, environment, span)?;
    Ok(Some(DeferredCallHandling::Propagate { span }))
}

/// Retains one generic call whose argument values still depend on pending numeric resolution.
///
/// WHAT: links the callee's numeric origins into result shapes and an error slot, settles the
///       authored `!` against that error slot and stores the template expectations and arguments
///       for body completion. Only a call that needs an executable source body reserves a ticket.
fn retain_generic_call(
    input: GenericFunctionCallParseInput<'_, '_, '_>,
    expected_context: GenericCallExpectedContext<'_>,
    mut parameter_expectations: Vec<ParameterExpectation>,
    mut arguments: Vec<DeferredCallArgument>,
    owned_producers: std::ops::Range<usize>,
    lane: GenericCallLane,
) -> Result<ParsedFunctionCallExpression, ExpressionParseError> {
    let GenericFunctionCallParseInput {
        token_stream,
        template,
        context,
        expected_context: source_context,
        enclosing_groups,
        value_required,
        allow_boundary_catch,
        call_span,
        warnings,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    } = input;
    let template_handle = template;
    let template = template_handle.as_template();
    let needs_source_instance =
        matches!(lane, GenericCallLane::Instance) && template.external_binding.is_none();
    // A Never call has no result, so no receiving site may supply expected-result evidence.
    let expected_context = if template.signature.return_contract.is_never() {
        GenericCallExpectedContext::None
    } else {
        expected_context
    };

    let numeric_signature = link_generic_numeric_signature(GenericNumericSignatureInput {
        template,
        arguments: &mut arguments,
        expectations: &mut parameter_expectations,
        expected_context,
        context,
        expression_builder,
        type_interner,
        path_fork,
        call_span,
        owned_producers,
        known_receiver_shape: None,
    })?;
    let expected_result_type_ids = match expected_context {
        GenericCallExpectedContext::ImmediateResult(type_ids) => {
            Some(type_ids.to_vec().into_boxed_slice())
        }
        GenericCallExpectedContext::WaitingArgument
        | GenericCallExpectedContext::WaitingField(_)
        | GenericCallExpectedContext::WaitingElement(_)
        | GenericCallExpectedContext::ArgumentResult(_)
        | GenericCallExpectedContext::PostfixResult(_)
        | GenericCallExpectedContext::None => None,
    };
    if template.signature.return_contract.is_never() {
        // The call has no success or error channel, so no authored `!` or `catch` can apply.
        let callee_name = path_fork
            .component(template.function_path)
            .unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::AstConstruction,
                    "a resolved Never generic call has no terminal path component"
                )
            });
        crate::compiler_frontend::ast::expressions::function_calls::reject_never_call_continuation(
            token_stream,
            callee_name,
            call_span,
        )?;
        let ticket = needs_source_instance.then(|| context.reserve_pending_generic_request());
        let call = DeferredCall::Generic(Box::new(DeferredGenericCall {
            template: template_handle.into_retained(context),
            parameter_expectations,
            arguments,
            call_span,
            authored_handling: DeferredCallHandling::Unhandled,
            result_shapes: numeric_signature.result_shapes,
            waiting: None,
            expected_result_type_ids: None,
            error_return: None,
            ticket,
        }));
        return Ok(retained_pending_call_operand(call, call_span));
    }

    let success_result_type_ids = match &template.signature.return_contract {
        FunctionReturnContract::Returns(shape) => shape.success(),
        // The explicit Never arm above returns before any ordinary completion runs.
        FunctionReturnContract::Never => crate::compiler_bug!(
            CompilerStage::AstConstruction,
            "a Never generic call reached ordinary retained completion"
        ),
    };
    let authored_handling = parse_retained_call_authored_handling(RetainedCallHandlingInput {
        token_stream,
        context,
        type_interner,
        expression_builder,
        const_values,
        success_result_type_ids,
        error_return: numeric_signature.error_return,
        authored_failure_lane: template.external_binding.is_none()
            && context.source_call_has_private_failure_lane(template.function_path),
        value_required,
        call_span,
        allow_boundary_catch,
        warnings,
        string_table,
        path_fork,
    })?;
    if let Some(waiting) = numeric_signature.waiting.as_ref()
        && !generic_call_receiver_boundary(
            token_stream,
            enclosing_groups,
            matches!(authored_handling, DeferredCallHandling::Unhandled),
        )
        .is_some_and(|(tag, _)| source_context.accepts_waiting_result(tag))
    {
        // An intermediate member, cast or arithmetic expression does not
        // receive the enclosing slot's success requirement.
        return Err(cannot_infer_generic_function_arguments(
            path_fork.component(template.function_path),
            waiting.missing.clone(),
            call_span,
        )
        .into());
    }

    // Reserved last so a parse failure above never strands a pending ticket.
    let ticket = needs_source_instance.then(|| context.reserve_pending_generic_request());
    let call = DeferredCall::Generic(Box::new(DeferredGenericCall {
        template: template_handle.into_retained(context),
        parameter_expectations,
        arguments,
        call_span,
        authored_handling,
        result_shapes: numeric_signature.result_shapes,
        waiting: numeric_signature.waiting,
        expected_result_type_ids,
        error_return: numeric_signature.error_return,
        ticket,
    }));
    Ok(retained_pending_call_operand(call, call_span))
}

/// Lifts one generic call whose contract is `-> !` into the shared statement payload.
///
/// WHAT: resolves the visible template name and builds the `NeverCall` with the completed
///       argument routing and the instance-or-template target.
/// WHY: ready instance calls, ready template validation and body-root completion all lift the
///      same call shape; one constructor keeps target, name and span consistent.
fn never_generic_call(
    path_fork: &PathInternerFork,
    name_path: PathId,
    target: PathId,
    arguments: Vec<CallArgument<OwnedExpr>>,
    span: Option<SourceSpan>,
) -> NeverCall {
    let name = path_fork.component(name_path).unwrap_or_else(|| {
        crate::compiler_bug!(
            CompilerStage::AstConstruction,
            "a resolved Never generic call has no terminal path component"
        )
    });
    NeverCall {
        target: NeverCallTarget::Source(target),
        receiver: None,
        arguments: arguments
            .into_iter()
            .map(|argument| argument.map_value(OwnedExpr::id))
            .collect(),
        name,
        span,
    }
}

fn finish_ready_generic_call(
    input: GenericFunctionCallParseInput<'_, '_, '_>,
    raw_arguments: Vec<CallArgument<OwnedExpr>>,
    inference: GenericFunctionInference,
    lane: GenericCallLane,
) -> Result<ParsedFunctionCallExpression, ExpressionParseError> {
    let GenericFunctionCallParseInput {
        token_stream,
        template,
        context,
        value_required,
        allow_boundary_catch,
        call_span,
        warnings,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
        ..
    } = input;
    let template = template.as_template();
    let selected_evidence = validate_generic_function_bound_evidence(
        template,
        &inference,
        context,
        type_interner.environment(),
        path_fork,
        string_table,
        call_span,
    )?;
    let symbolic_validation = matches!(lane, GenericCallLane::TemplateValidation);
    let arguments = resolve_inferred_call_arguments(
        template,
        &inference.signature,
        raw_arguments,
        symbolic_validation,
        call_span,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    )?;

    if let Some(declaration) = template.external_binding {
        let call = inferred_external_call(
            declaration,
            inference,
            arguments,
            context,
            type_interner.environment_mut_for_derived_types(),
            call_span,
        );
        return finish_external_function_call_expression(
            call,
            CallFinishContext {
                token_stream,
                context,
                evaluation: CallableEvaluation::Runtime,
                value_required,
                allow_boundary_catch,
                warnings,
                type_interner,
                expression_builder,
                const_values,
                string_table,
                path_fork,
            },
        )
        .map(ParsedFunctionCallExpression::Value);
    }

    let request = if symbolic_validation {
        None
    } else {
        Some(source_generic_instance_request(
            template,
            inference.key,
            selected_evidence,
            context,
            path_fork,
            string_table,
            call_span,
        )?)
    };
    let call_name = request
        .as_ref()
        .map_or(template.function_path, |request| request.instance_path);
    let completed = match &inference.signature.return_contract {
        FunctionReturnContract::Never => {
            let never_call = never_generic_call(
                path_fork,
                template.function_path,
                call_name,
                arguments,
                call_span,
            );
            crate::compiler_frontend::ast::expressions::function_calls::reject_never_call_continuation(
                token_stream,
                never_call.name,
                call_span,
            )?;
            ParsedFunctionCallExpression::Terminating(Box::new(never_call))
        }
        FunctionReturnContract::Returns(shape) => {
            let expression = finish_generic_function_call(GenericFunctionCallFinishInput {
                token_stream,
                context,
                call: HandledFallibleCall {
                    name: call_name,
                    args: arguments,
                    result_type_ids: shape.success().to_vec(),
                    call_span,
                },
                declaration_path: template.function_path,
                error_return_type_id: shape.error(),
                value_required,
                allow_boundary_catch,
                warnings,
                type_interner,
                expression_builder,
                const_values,
                string_table,
                path_fork,
            })?;
            ParsedFunctionCallExpression::Value(expression)
        }
    };
    if let Some(request) = request {
        context.record_generic_function_instantiation_request(request);
    }
    Ok(completed)
}

#[allow(
    clippy::too_many_arguments,
    reason = "resolved call validation borrows stage-owned stores separately"
)]
fn resolve_inferred_call_arguments(
    template: &GenericFunctionTemplate,
    signature: &FunctionSignature,
    arguments: Vec<CallArgument<OwnedExpr>>,
    symbolic_validation: bool,
    call_span: Option<SourceSpan>,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &PathInternerFork,
) -> Result<Vec<CallArgument<OwnedExpr>>, ExpressionParseError> {
    let component = path_fork.component(template.function_path);
    let mut expectations = expectations_from_user_parameters(&signature.parameters, path_fork);
    let diagnostics = if template.external_binding.is_some() {
        for expectation in &mut expectations {
            expectation.name = None;
        }
        CallDiagnosticContext::host_function(CallDiagnosticName::PathComponent {
            component,
            fallback: "<external function>",
        })
    } else {
        CallDiagnosticContext::function(CallDiagnosticName::PathComponent {
            component,
            fallback: "<generic function>",
        })
    };

    // Source shapes may include unresolved symbolic structure. The binding profile contains
    // only bare numeric parameters and exact scalar slots, so its substituted types can be
    // compared directly even in a symbolic body. In particular, check the fixed slots there.
    if symbolic_validation && template.external_binding.is_none() {
        return Ok(resolve_call_arguments_shape_and_access(
            diagnostics,
            arguments,
            &expectations,
            call_span,
            expression_builder,
            const_values,
            string_table,
            type_interner.environment(),
            path_fork,
        )?);
    }

    let type_check_context = type_interner.type_check_context();
    Ok(resolve_call_arguments(
        diagnostics,
        arguments,
        &expectations,
        call_span,
        CallArgumentResolutionContext {
            expression_builder,
            const_values,
            string_table,
            type_environment: type_check_context.type_environment,
            compatibility_cache: type_check_context.compatibility_cache,
            path_fork,
        },
    )?)
}

fn inferred_external_call(
    declaration: ExternalFunctionId,
    inference: GenericFunctionInference,
    args: Vec<CallArgument<OwnedExpr>>,
    context: &ScopeContext,
    environment: &mut TypeEnvironment,
    span: Option<SourceSpan>,
) -> ParsedExternalFunctionCall {
    let returns = inference
        .signature
        .return_contract
        .ordinary()
        .unwrap_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "a trusted scalar binding must have an ordinary return contract"
            )
        });
    let registry = &context.external_package_registry;
    let resolved = match inference.key.type_arguments.as_ref() {
        [argument] => NumericScalar::from_type_id(*argument, environment)
            .map(|scalar| registry.resolve_scalar_call(declaration, &[scalar], environment)),
        arguments => arguments
            .iter()
            .map(|&ty| NumericScalar::from_type_id(ty, environment))
            .collect::<Option<Vec<_>>>()
            .map(|scalars| registry.resolve_scalar_call(declaration, &scalars, environment)),
    };
    let id = match resolved {
        Some(id) => id,
        // Validated numeric limits prove any remaining symbolic arguments are numeric. This
        // call is only a template witness; its executable body will select a concrete target.
        None if context.generic_template_validation => declaration,
        None => crate::compiler_bug!(
            CompilerStage::AstConstruction,
            "an executable scalar binding argument must be a concrete numeric type"
        ),
    };
    ParsedExternalFunctionCall {
        id,
        args,
        result_type_ids: returns.success().to_vec(),
        requires_external_float_validation: external_call_requires_float_validation(
            returns.success(),
            environment,
        ),
        error_return_type_id: returns.error(),
        span,
    }
}

pub(super) fn source_generic_instance_request(
    template: &GenericFunctionTemplate,
    key: GenericFunctionInstanceKey,
    evidence: Box<[BoundEvidenceSelection]>,
    context: &ScopeContext,
    path_fork: &mut PathInternerFork,
    string_table: &mut StringTable,
    call_span: Option<SourceSpan>,
) -> Result<GenericFunctionInstantiationRequest, ExpressionParseError> {
    if context.is_generic_function_instantiation_active(&key) {
        return Err(recursive_generic_function_instantiation(
            path_fork.component(template.function_path),
            call_span,
        )
        .into());
    }
    let instance_path = generic_function_instance_path(
        template.function_path,
        &key.type_arguments,
        path_fork,
        string_table,
        call_span,
    )?;
    Ok(GenericFunctionInstantiationRequest {
        declaration_identity: template.declaration_identity.clone(),
        evidence,
        key,
        instance_path,
        call_span,
    })
}

pub(crate) fn parse_generic_function_call_expression(
    input: GenericFunctionCallParseInput<'_, '_, '_>,
) -> Result<ParsedFunctionCallExpression, ExpressionParseError> {
    parse_generic_call_in_lane(input, GenericCallLane::Instance)
}

pub(crate) fn validate_generic_function_template_call_expression(
    input: GenericFunctionCallParseInput<'_, '_, '_>,
) -> Result<ParsedFunctionCallExpression, ExpressionParseError> {
    parse_generic_call_in_lane(input, GenericCallLane::TemplateValidation)
}

/// Resumes a generic call with the argument routing fixed at its source site. An executable
/// source call publishes its reserved request last; a binding emits its selected external call
/// directly. If source completion fails, abandon its request ticket.
pub(crate) fn complete_deferred_generic_call<
    'env,
    S: DeferredExpressionCompletion<'env> + ?Sized,
>(
    deferred: DeferredGenericCall,
    session: &mut S,
) -> Result<CompletedExpression, ExpressionParseError> {
    let ticket = deferred.ticket;
    let completion = finish_deferred_generic_call(deferred, &mut *session);
    match (completion, ticket) {
        (Err(error), Some(ticket)) => {
            // A failed completion must not leave its reserved slot Pending: commit would then
            // report an abandoned request as a missing publication.
            let DeferredExpressionServices { context, .. } = session.session_services();
            context.abandon_pending_generic_request(ticket)?;
            Err(error)
        }
        (completion, _) => completion,
    }
}

/// Chooses one retained generic-call argument's destination from its linked numeric class.
///
/// A retained argument keeps its own destination if already established. Otherwise an exact
/// class witness can type its literals before defaulting. A symbolic witness only reaches a
/// raw recipe, never the named or forward operands sharing its class.
pub(crate) fn choose_retained_argument_destination<
    'env,
    S: DeferredExpressionCompletion<'env> + ?Sized,
>(
    argument: DeferredCallArgument,
    session: &mut S,
) -> Result<DeferredCallArgument, ExpressionParseError> {
    match argument {
        DeferredCallArgument::Retained {
            shape,
            mut expression,
        } => {
            if let Some(origin) = shape.origin_shape {
                let DeferredExpressionServices {
                    context,
                    type_interner,
                    ..
                } = session.session_services();
                let mut state = context.numeric_state_mut();
                let class = match state.shape(origin) {
                    KnownShape::Numeric(class) => Some(class),
                    _ => None,
                };
                let receiver = match class {
                    Some(class) => merged_receiver_type(&mut state, class)?,
                    None => None,
                };
                let environment = type_interner.environment();
                if let Some(type_id) = receiver
                    && matches!(expression.expected, ExpectedType::Infer)
                    && (environment.numeric_parameter_family(type_id).is_none()
                        || expression.items.iter().all(item_is_literal_recipe_shape))
                {
                    expression.expected =
                        expected_type_for_resolved_parameter(type_id, environment);
                }
            }
            Ok(DeferredCallArgument::Retained { shape, expression })
        }
        other => Ok(other),
    }
}

fn finish_deferred_generic_call<'env, S: DeferredExpressionCompletion<'env> + ?Sized>(
    deferred: DeferredGenericCall,
    session: &mut S,
) -> Result<CompletedExpression, ExpressionParseError> {
    let DeferredGenericCall {
        template,
        parameter_expectations,
        arguments,
        call_span,
        authored_handling,
        expected_result_type_ids,
        error_return,
        ticket,
        ..
    } = deferred;

    let mut raw_arguments = Vec::with_capacity(arguments.len());
    for argument in arguments {
        let argument = choose_retained_argument_destination(argument, &mut *session)?;
        raw_arguments.push(session.complete_call_argument(argument)?);
    }

    let DeferredExpressionServices {
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    } = session.session_services();
    let expected_context = match expected_result_type_ids.as_deref() {
        Some(type_ids) => GenericCallExpectedContext::ImmediateResult(type_ids),
        None => GenericCallExpectedContext::None,
    };
    let inference = infer_generic_function_call_with_expectations(
        GenericFunctionInferenceInput {
            template: &template,
            context,
            raw_arguments: &raw_arguments,
            expression_builder,
            expected_context,
            call_span,
            receiver: None,
            type_environment: type_interner.environment_mut_for_derived_types(),
            string_table,
            path_fork,
        },
        &parameter_expectations,
    )?
    .expect("a completion cannot introduce a waiting argument");
    verify_completed_error_return(
        error_return,
        inference.signature.return_contract.error_slot(),
        context,
        type_interner,
    )?;
    if let Some(GenericErrorReturn::Retained(_)) = error_return {
        verify_retained_propagation_error(
            &authored_handling,
            inference.signature.return_contract.error_slot(),
            context,
            type_interner.environment(),
        )?;
    }
    let selected_evidence = validate_generic_function_bound_evidence(
        &template,
        &inference,
        context,
        type_interner.environment(),
        path_fork,
        string_table,
        call_span,
    )?;

    let arguments = resolve_inferred_call_arguments(
        &template,
        &inference.signature,
        raw_arguments,
        ticket.is_none(),
        call_span,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    )?;
    if let Some(declaration) = template.external_binding {
        let call = inferred_external_call(
            declaration,
            inference,
            arguments,
            context,
            type_interner.environment_mut_for_derived_types(),
            call_span,
        );
        return emit_external_function_call(call, authored_handling, expression_builder)
            .map(CompletedExpression::Value);
    }

    let pending_request = if let Some(ticket) = ticket {
        let request = source_generic_instance_request(
            &template,
            inference.key,
            selected_evidence,
            context,
            path_fork,
            string_table,
            call_span,
        )?;
        Some((ticket, request))
    } else {
        None
    };
    let call_name = pending_request
        .as_ref()
        .map_or(template.function_path, |(_, request)| request.instance_path);

    let completed = match &inference.signature.return_contract {
        // The completed signature owns the contract: a Never template has no success or error
        // slot. Completion keeps the resolved instance (or template) target and the completed
        // argument routing for statement lifting.
        FunctionReturnContract::Never => {
            CompletedExpression::NeverCall(Box::new(never_generic_call(
                path_fork,
                template.function_path,
                call_name,
                arguments,
                call_span,
            )))
        }
        FunctionReturnContract::Returns(shape) => {
            let call = HandledFallibleCall {
                name: call_name,
                args: arguments,
                result_type_ids: shape.success().to_vec(),
                call_span,
            };
            CompletedExpression::Value(finish_retained_generic_call(
                call,
                shape.error(),
                authored_handling,
                template.function_path,
                context,
                expression_builder,
            )?)
        }
    };

    if let Some((ticket, request)) = pending_request {
        context.publish_pending_generic_request(ticket, request)?;
    }
    Ok(completed)
}

/// Checks that a completed generic call agrees with the error role linked when it was retained.
///
/// WHAT: `None` must complete to `None`; a `Concrete` link must complete to the same type; a
///       `Retained` link must materialise through its numeric origins to the completed error type.
/// WHY: the parse-time `!` decision was made from the linked error role, so a divergence means the
///      parse and completion lanes disagree about the callee's error slot and must not publish.
pub(crate) fn verify_completed_error_return(
    linked: Option<GenericErrorReturn>,
    completed: Option<TypeId>,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
) -> Result<(), ExpressionParseError> {
    let agrees = match (linked, completed) {
        (None, None) => true,
        (Some(GenericErrorReturn::Concrete(linked_type)), Some(completed_type)) => {
            linked_type == completed_type
        }
        (Some(GenericErrorReturn::Retained(shape)), Some(completed_type)) => {
            let mut state = context.numeric_state_mut();
            let materialised = materialise_known_shape(
                &mut state,
                type_interner.environment_mut_for_derived_types(),
                shape,
            )?;
            materialised == completed_type
        }
        (_, _) => false,
    };
    if agrees {
        return Ok(());
    }
    Err(InfrastructureFailure::internal(
        CompilerStage::GenericMaterialisation,
        "generic call error return changed between retained parse and completion",
    )
    .into())
}

/// Checks an authored `!` on a retained generic call against the enclosing function's error slot.
///
/// WHAT: a retained error has no resolved type at parse time, so the propagated error's
///       compatibility is decided here, where the producer completes and its error type is known.
/// WHY: the parse-time `!` check compares only a concrete declared error, so a retained error that
///      skipped this check would propagate an error the enclosing function cannot return.
pub(crate) fn verify_retained_propagation_error(
    authored_handling: &DeferredCallHandling,
    completed_error_type_id: Option<TypeId>,
    context: &ScopeContext,
    type_environment: &TypeEnvironment,
) -> Result<(), ExpressionParseError> {
    let DeferredCallHandling::Propagate { span } = authored_handling else {
        return Ok(());
    };
    let Some(actual_error_type_id) = completed_error_type_id else {
        crate::compiler_bug!(
            CompilerStage::GenericMaterialisation,
            "a retained generic call completed without the error slot it was linked to",
        );
    };
    validate_postfix_propagation_contract(
        context,
        Some(actual_error_type_id),
        type_environment,
        *span,
    )
}

/// Applies the authored `!` settled at parse time to a completed generic call.
///
/// WHAT: `Propagate` routes the call through the typed propagation producer; `Unhandled` keeps the
///       call's own error slot and private failure candidate exactly as the ready path does.
/// WHY: the parse-time decision already consumed the `!` token, so completion must not re-read it.
fn finish_retained_generic_call(
    call: HandledFallibleCall,
    error_return_type_id: Option<TypeId>,
    authored_handling: DeferredCallHandling,
    declaration_path: PathId,
    context: &ScopeContext,
    expression_builder: &mut AstExpressionBuilder,
) -> Result<OwnedExpr, ExpressionParseError> {
    let call_span = call.call_span;
    match authored_handling {
        DeferredCallHandling::Propagate { span } => {
            let Some(error_type) = error_return_type_id else {
                crate::compiler_bug!(
                    CompilerStage::GenericMaterialisation,
                    "propagating generic call completed without an error contract",
                );
            };
            let expression = expression_builder
                .handled_fallible_function_call_with_typed_arguments(
                    call.name,
                    call.args,
                    call.result_type_ids,
                    error_type,
                    FallibleExpressionHandling::Propagate,
                    call_span,
                )?;
            Ok(expression_builder.with_propagation_span(expression, span.or(call_span))?)
        }
        DeferredCallHandling::Unhandled => match error_return_type_id {
            None => {
                let call_path = call.name;
                let expression = expression_builder.function_call_with_typed_arguments(
                    call.name,
                    call.args,
                    call.result_type_ids,
                    call_span,
                )?;
                if context.source_call_has_private_failure_lane(declaration_path) {
                    Ok(expression_builder
                        .with_private_call_failure_candidate(expression, call_path)?)
                } else {
                    Ok(expression)
                }
            }
            Some(error_return_type_id) => {
                let expression = expression_builder
                    .handled_fallible_function_call_with_typed_arguments(
                        call.name,
                        call.args,
                        call.result_type_ids,
                        error_return_type_id,
                        FallibleExpressionHandling::Recover,
                        call_span,
                    )?;
                Ok(expression_builder.with_typed_error_producer(
                    expression,
                    error_return_type_id,
                    None,
                )?)
            }
        },
    }
}

fn finish_generic_function_call(
    input: GenericFunctionCallFinishInput<'_, '_, '_>,
) -> Result<OwnedExpr, ExpressionParseError> {
    let GenericFunctionCallFinishInput {
        token_stream,
        context,
        call,
        declaration_path,
        error_return_type_id,
        value_required,
        allow_boundary_catch,
        warnings,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    } = input;

    let Some(error_return_type_id) = error_return_type_id else {
        if token_stream.current_tag() == TokenTag::BANG {
            let operand_is_optional = call_success_is_optional(
                call.result_type_ids.as_slice(),
                type_interner.environment(),
            );
            return Err(invalid_fallible_handling(
                non_fallible_handler_reason(token_stream.current_tag(), operand_is_optional),
                Some(token_stream.current_span()),
            )
            .into());
        }

        let call_path = call.name;
        let expression = expression_builder.function_call_with_typed_arguments(
            call.name,
            call.args,
            call.result_type_ids,
            call.call_span,
        )?;
        return if context.source_call_has_private_failure_lane(declaration_path) {
            Ok(expression_builder.with_private_call_failure_candidate(expression, call_path)?)
        } else {
            Ok(expression)
        };
    };

    if token_stream_starts_typed_propagation_suffix(token_stream) {
        return parse_fallible_handling_suffix_for_call_expression(
            token_stream,
            context,
            FallibleCallSite {
                call,
                error_return_type_id,
                value_required,
                allow_boundary_catch,
            },
            warnings,
            type_interner,
            expression_builder,
            const_values,
            string_table,
            path_fork,
        );
    }

    let expression = expression_builder.handled_fallible_function_call_with_typed_arguments(
        call.name,
        call.args,
        call.result_type_ids,
        error_return_type_id,
        FallibleExpressionHandling::Recover,
        call.call_span,
    )?;
    Ok(expression_builder.with_typed_error_producer(expression, error_return_type_id, None)?)
}

pub(crate) struct GenericFunctionInferenceInput<'a> {
    pub(crate) template: &'a GenericFunctionTemplate,
    /// Holds the closures among the arguments, whose bodies wait for this call's type arguments.
    pub(crate) context: &'a ScopeContext,
    pub(crate) raw_arguments: &'a [CallArgument<OwnedExpr>],
    pub(crate) expression_builder: &'a AstExpressionBuilder,
    pub(super) receiver: Option<GenericReceiverInferenceFacts>,
    pub(crate) expected_context: GenericCallExpectedContext<'a>,
    pub(crate) call_span: Option<SourceSpan>,
    pub(crate) type_environment: &'a mut TypeEnvironment,
    pub(crate) string_table: &'a StringTable,
    pub(crate) path_fork: &'a PathInternerFork,
}

/// The hidden receiver's exact type, available even before a retained chain produces its value.
pub(super) struct GenericReceiverInferenceFacts {
    pub(super) type_id: TypeId,
    pub(super) span: Option<SourceSpan>,
}

pub(crate) struct GenericFunctionInference {
    evidence_locations: GenericBindingEvidenceLocations,
    pub(crate) key: GenericFunctionInstanceKey,
    pub(crate) signature: Rc<FunctionSignature>,
}

/// A present non-optional result can fill one optional receiver layer. An
/// unrestricted bare parameter may itself be optional, so keep its exact type.
pub(super) fn receiving_payload(
    declared: TypeId,
    receiver: TypeId,
    environment: &TypeEnvironment,
    bindings: &GenericTypeBindings,
) -> TypeId {
    let Some(payload) = environment.option_inner_type(receiver) else {
        return receiver;
    };
    if environment.is_option(declared) {
        return receiver;
    }
    if let Some(parameter) = environment.bare_generic_parameter(declared)
        && environment.numeric_parameter_family(declared).is_none()
        && bindings.get(parameter) != Some(payload)
    {
        return receiver;
    }
    payload
}

pub(super) struct GenericBindingEvidenceLocations {
    spans_by_parameter: FxHashMap<GenericParameterId, GenericEvidenceLocation>,
}

#[derive(Clone)]
struct GenericEvidenceLocation {
    span: Option<SourceSpan>,
}

struct GenericBindingEvidenceContext<'a> {
    template: &'a GenericFunctionTemplate,
    bindings: &'a mut GenericTypeBindings,
    evidence_locations: &'a mut GenericBindingEvidenceLocations,
    type_environment: &'a TypeEnvironment,
    path_fork: &'a PathInternerFork,
}

impl GenericBindingEvidenceLocations {
    /// Reconcile independently available arguments before any dependent call
    /// chooses a specialisation. Use the same spans and conflicts as final inference.
    pub(super) fn collect(
        &mut self,
        template: &GenericFunctionTemplate,
        bindings: &mut GenericTypeBindings,
        type_environment: &TypeEnvironment,
        path_fork: &PathInternerFork,
        pair: (TypeId, TypeId),
        span: Option<SourceSpan>,
    ) -> Result<(), ExpressionParseError> {
        collect_binding_evidence(
            &mut GenericBindingEvidenceContext {
                template,
                bindings,
                evidence_locations: self,
                type_environment,
                path_fork,
            },
            pair.0,
            pair.1,
            span,
        )
    }

    pub(super) fn new() -> Self {
        Self {
            spans_by_parameter: FxHashMap::default(),
        }
    }

    fn previous(&self, parameter_id: GenericParameterId) -> Option<GenericEvidenceLocation> {
        self.spans_by_parameter.get(&parameter_id).cloned()
    }

    pub(super) fn record_first_bindings(
        &mut self,
        parameters: &[GenericParameterId],
        span: Option<SourceSpan>,
    ) {
        for &parameter in parameters {
            increment_ast_counter(AstCounter::GenericBindingEvidenceParameterVisits);
            self.spans_by_parameter
                .entry(parameter)
                .or_insert(GenericEvidenceLocation { span });
        }
    }
}

pub(crate) fn infer_generic_function_call(
    input: GenericFunctionInferenceInput<'_>,
) -> Result<GenericFunctionInference, ExpressionParseError> {
    let expectations = generic_template_expectations(
        &input.template.signature.parameters,
        input.path_fork,
        input.type_environment,
    );
    Ok(
        infer_generic_function_call_with_expectations(input, &expectations)?
            .expect("a receiver method is not an open argument slot"),
    )
}

/// `None` only for an incomplete single success in an open argument position.
fn infer_generic_function_call_with_expectations(
    input: GenericFunctionInferenceInput<'_>,
    expectations: &[ParameterExpectation],
) -> Result<Option<GenericFunctionInference>, ExpressionParseError> {
    let GenericFunctionInferenceInput {
        template,
        context,
        raw_arguments,
        expression_builder,
        receiver,
        expected_context,
        call_span,
        type_environment,
        string_table,
        path_fork,
    } = input;
    let receiver_slot_offset = usize::from(receiver.is_some());
    let routed_arguments = order_call_argument_refs_by_retained_slot(
        raw_arguments,
        expectations.len(),
        receiver_slot_offset,
    )?;
    let mut bindings = GenericTypeBindings::new();
    let mut evidence_locations = GenericBindingEvidenceLocations::new();
    collect_call_argument_bindings(
        template,
        &routed_arguments,
        expectations,
        receiver.as_ref(),
        &mut bindings,
        &mut evidence_locations,
        expression_builder,
        type_environment,
        path_fork,
    )?;

    let mut type_arguments =
        bindings.concrete_arguments_for(template.generic_parameter_list_id, type_environment);
    if type_arguments.is_none()
        && let FunctionReturnContract::Returns(shape) = &template.signature.return_contract
        && let Some(expected_result_type_ids) =
            expected_context.matching_success_results(shape.success().len())
    {
        collect_expected_result_bindings(
            template,
            shape.success(),
            expected_result_type_ids,
            &mut bindings,
            &mut evidence_locations,
            type_environment,
            path_fork,
            call_span,
        )?;
        type_arguments =
            bindings.concrete_arguments_for(template.generic_parameter_list_id, type_environment);
    }

    let Some(type_arguments) = type_arguments else {
        if matches!(
            expected_context,
            GenericCallExpectedContext::WaitingArgument
        ) && template
            .signature
            .return_contract
            .ordinary()
            .and_then(|returns| returns.single_success_slot())
            .is_some_and(|result| type_environment.contains_generic_parameter(result))
        {
            return Ok(None);
        }
        let missing_parameters =
            missing_generic_parameter_names(template, &bindings, type_environment);
        return Err(cannot_infer_generic_function_arguments(
            path_fork.component(template.function_path),
            missing_parameters,
            call_span,
        )
        .into());
    };

    // A quoted source directory can have the same path components as a trusted package.
    let target = match template.external_binding {
        Some(id) => ResolvedCallableTarget::Host(id),
        None => ResolvedCallableTarget::Function(template.function_path),
    };
    let signature = shared_call_signature(
        context,
        target,
        &template.signature,
        CallSignatureArguments::Inferred(template.generic_parameter_list_id, &type_arguments),
        type_environment,
    )
    .ok_or_else(|| {
        cannot_infer_generic_function_arguments(
            path_fork.component(template.function_path),
            missing_generic_parameter_names(template, &bindings, type_environment),
            call_span,
        )
    })?;
    let key = GenericFunctionInstanceKey {
        function_path: template.function_path,
        type_arguments,
    };
    let concrete = GenericBoundEvidenceContext {
        type_environment,
        trait_environment: Some(context.trait_environment()),
        lookup: Some(BoundLookup::in_scope(context, path_fork)),
        strings: string_table,
    };
    concrete.retain_argument_selections(&key.type_arguments, call_span)?;
    concrete.validate_substituted_applications(
        signature
            .parameters
            .iter()
            .map(|parameter| parameter.type_id)
            .chain(
                signature
                    .return_contract
                    .ordinary()
                    .into_iter()
                    .flat_map(|returns| returns.success().iter().copied().chain(returns.error())),
            ),
        call_span,
    )?;
    for (argument, parameter) in routed_arguments.iter().zip(&signature.parameters) {
        if let (Some(argument), Some(slot)) = (argument, &parameter.callback)
            && let ExpressionOperationView::Closure(closure) =
                expression_builder.view_owned(argument.value)?.operation()
        {
            instantiate_closure_slot(context, closure, slot);
        }
    }
    // Only source templates can forward deferred proof dependencies. An external binding's
    // fixed effect contract is already carried by its own call identity.
    if template.external_binding.is_none()
        && context.generic_template_validation
        && let Some(span) = call_span
        && let Some(active) = context.active_generic_type_context()
        && let Some(parameters) = type_environment.generic_parameters(active.parameter_list_id)
    {
        use crate::compiler_frontend::ast::receiver_methods::TemplateCall;
        let mut slots = Vec::new();
        let mut nested = Vec::new();
        for (index, &argument) in key.type_arguments.iter().enumerate() {
            let mut forward = |id| {
                if let Some(source) = parameters
                    .parameters
                    .iter()
                    .position(|entry| entry.id == id)
                {
                    slots.push((index, source));
                }
            };
            if let Some(id) = type_environment.bare_generic_parameter(argument) {
                forward(id);
            } else {
                type_environment.collect_generic_parameters(argument, &mut nested);
                nested.drain(..).for_each(forward);
            }
        }
        if !slots.is_empty() {
            context.receiver_methods.template_calls.borrow_mut().insert(
                span,
                TemplateCall::Forward {
                    callee: template.function_path,
                    slots: slots.into_boxed_slice(),
                },
            );
        }
    }

    Ok(Some(GenericFunctionInference {
        evidence_locations,
        key,
        signature,
    }))
}

pub(crate) fn validate_generic_function_bound_evidence(
    template: &GenericFunctionTemplate,
    inference: &GenericFunctionInference,
    context: &ScopeContext,
    type_environment: &TypeEnvironment,
    path_fork: &PathInternerFork,
    string_table: &StringTable,
    call_span: Option<SourceSpan>,
) -> Result<Box<[BoundEvidenceSelection]>, ExpressionParseError> {
    let Some(parameter_list) =
        type_environment.generic_parameters(template.generic_parameter_list_id)
    else {
        return Ok(Box::new([]));
    };

    let trait_environment = context.trait_environment();

    let mut selected_evidence = Vec::new();
    for (parameter, concrete_type_id) in parameter_list
        .parameters
        .iter()
        .zip(&inference.key.type_arguments)
    {
        let site = inference
            .evidence_locations
            .previous(parameter.id)
            .and_then(|evidence| evidence.span)
            .or(call_span);
        if type_environment.exposes_anonymous_type(*concrete_type_id) {
            return Err(names_declarations::anonymous_type_boundary(site).into());
        }
        validate_numeric_limit(parameter, *concrete_type_id, type_environment, site)?;
        for trait_id in parameter.limit.traits() {
            if let Some(selection) = select_bound(
                *concrete_type_id,
                *trait_id,
                type_environment,
                trait_environment,
                BoundLookup::in_scope(context, path_fork),
                string_table,
                BoundDemand::Function {
                    name: path_fork.component(template.function_path),
                    parameter: parameter.name,
                    span: site,
                },
            )? {
                selected_evidence.push(selection);
            }
        }
    }

    Ok(selected_evidence.into_boxed_slice())
}

impl<'a> GenericCallExpectedContext<'a> {
    fn matching_success_results(self, success_return_count: usize) -> Option<&'a [TypeId]> {
        match self {
            GenericCallExpectedContext::ImmediateResult(expected_result_type_ids)
                if expected_result_type_ids.len() == success_return_count =>
            {
                Some(expected_result_type_ids)
            }

            GenericCallExpectedContext::ImmediateResult(_)
            | GenericCallExpectedContext::WaitingArgument
            | GenericCallExpectedContext::WaitingField(_)
            | GenericCallExpectedContext::WaitingElement(_)
            | GenericCallExpectedContext::ArgumentResult(_)
            | GenericCallExpectedContext::PostfixResult(_)
            | GenericCallExpectedContext::None => None,
        }
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "binding collection keeps routed arguments, evidence and semantic stores separate"
)]
fn collect_call_argument_bindings(
    template: &GenericFunctionTemplate,
    routed_arguments: &[Option<&CallArgument<OwnedExpr>>],
    expectations: &[ParameterExpectation],
    receiver: Option<&GenericReceiverInferenceFacts>,
    bindings: &mut GenericTypeBindings,
    evidence_locations: &mut GenericBindingEvidenceLocations,
    expression_builder: &AstExpressionBuilder,
    type_environment: &TypeEnvironment,
    path_fork: &PathInternerFork,
) -> Result<(), ExpressionParseError> {
    let mut evidence_context = GenericBindingEvidenceContext {
        template,
        bindings,
        evidence_locations,
        type_environment,
        path_fork,
    };

    for (slot, argument) in routed_arguments.iter().enumerate() {
        let ExpectedParameterType::GenericParameter(template_type_id) =
            expectations[slot].expected_type
        else {
            continue;
        };
        let (argument_type_id, argument_span) = match (slot, receiver, *argument) {
            (0, Some(receiver), _) => (receiver.type_id, receiver.span),
            (_, _, Some(argument)) => {
                let argument_view = expression_builder.view_owned(argument.value)?;
                // A closure takes its types from the slot, so it says nothing about them.
                if matches!(
                    argument_view.operation(),
                    ExpressionOperationView::Closure(_)
                ) {
                    continue;
                }
                let argument_type_id =
                    argument_view.require_single(ValueReceiverContext::FunctionArgument)?;
                (argument_type_id, argument.span)
            }
            _ => continue,
        };

        collect_binding_evidence(
            &mut evidence_context,
            template_type_id,
            argument_type_id,
            argument_span,
        )?;
    }

    Ok(())
}

#[allow(
    clippy::too_many_arguments,
    reason = "expected-result binding collection keeps the template, expected types, mutable binding/evidence/string state, shared type/path state and call span as separate inputs"
)]
fn collect_expected_result_bindings(
    template: &GenericFunctionTemplate,
    template_return_type_ids: &[TypeId],
    expected_result_type_ids: &[TypeId],
    bindings: &mut GenericTypeBindings,
    evidence_locations: &mut GenericBindingEvidenceLocations,
    type_environment: &TypeEnvironment,
    path_fork: &PathInternerFork,
    span: Option<SourceSpan>,
) -> Result<(), ExpressionParseError> {
    let mut evidence_context = GenericBindingEvidenceContext {
        template,
        bindings,
        evidence_locations,
        type_environment,
        path_fork,
    };

    for (template_return_type, expected_type) in template_return_type_ids
        .iter()
        .copied()
        .zip(expected_result_type_ids.iter())
    {
        let actual = receiving_payload(
            template_return_type,
            *expected_type,
            type_environment,
            evidence_context.bindings,
        );
        collect_binding_evidence(&mut evidence_context, template_return_type, actual, span)?;
    }

    Ok(())
}

fn collect_binding_evidence(
    context: &mut GenericBindingEvidenceContext<'_>,
    template_type_id: TypeId,
    concrete_type_id: TypeId,
    span: Option<SourceSpan>,
) -> Result<(), ExpressionParseError> {
    let before = context.bindings.binding_count();
    match context
        .type_environment
        .try_collect_type_parameter_bindings_typeid(
            template_type_id,
            concrete_type_id,
            &mut *context.bindings,
        ) {
        Ok(true) => {
            context
                .evidence_locations
                .record_first_bindings(context.bindings.parameters_bound_since(before), span);
            Ok(())
        }
        Ok(false) => {
            // Structural non-match: no new binding evidence, and the staged walk
            // left the caller's binding map unchanged. This stays a non-binding
            // mismatch, not a repeated-parameter conflict.
            Ok(())
        }
        Err(conflict) => Err(binding_conflict_diagnostic(
            context.template,
            conflict,
            &*context.evidence_locations,
            context.type_environment,
            context.path_fork,
            span,
        )
        .into()),
    }
}
fn binding_conflict_diagnostic(
    template: &GenericFunctionTemplate,
    conflict: BindingConflict,
    evidence_locations: &GenericBindingEvidenceLocations,
    type_environment: &TypeEnvironment,
    path_fork: &PathInternerFork,
    span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let parameter_name = type_environment
        .generic_parameters(template.generic_parameter_list_id)
        .and_then(|list| {
            list.parameters
                .iter()
                .find(|parameter| parameter.id == conflict.parameter_id)
                .map(|parameter| parameter.name)
        })
        .expect("a conflicting parameter belongs to the linked signature");

    let previous = evidence_locations.previous(conflict.parameter_id);
    conflicting_generic_function_argument(
        path_fork.component(template.function_path),
        conflict,
        parameter_name,
        span,
        previous.as_ref().and_then(|evidence| evidence.span),
    )
}

pub(crate) enum CallSignatureArguments<'a> {
    Inferred(GenericParameterListId, &'a [TypeId]),
    AlignedReceiver(TypeId),
}

/// Substitutes only the immutable declared contract, not any of the call's evidence or demand.
pub(crate) fn shared_call_signature(
    context: &ScopeContext,
    target: ResolvedCallableTarget,
    declared: &FunctionSignature,
    arguments: CallSignatureArguments<'_>,
    type_environment: &mut TypeEnvironment,
) -> Option<Rc<FunctionSignature>> {
    let (parameter_list, type_arguments) = match arguments {
        CallSignatureArguments::Inferred(parameter_list, arguments) => (parameter_list, arguments),
        CallSignatureArguments::AlignedReceiver(receiver) => {
            let (
                Some(TypeDefinition::GenericInstance(declared)),
                Some(TypeDefinition::GenericInstance(receiver)),
            ) = (
                type_environment.get(declared.parameters[0].type_id),
                type_environment.get(receiver),
            )
            else {
                return None;
            };
            if declared.base != receiver.base {
                return None;
            }
            // A declared generic method has exactly its nominal owner's slots in the same order.
            let owner = type_environment.custom_type_definition(declared.base)?;
            (owner.generic_parameters?, receiver.arguments.as_ref())
        }
    };

    let instances = &context.generic_signatures().instances;
    if let Some(signature) = instances
        .borrow()
        .get(&target)
        .and_then(|specialisations| specialisations.get(type_arguments))
    {
        return Some(Rc::clone(signature));
    }
    let mapping = type_environment.build_parameter_mapping(parameter_list, type_arguments)?;
    let type_arguments = type_arguments.into();
    let signature = Rc::new(substitute_function_signature(
        declared,
        &mapping,
        type_environment,
    ));
    instances
        .borrow_mut()
        .entry(target)
        .or_default()
        .insert(type_arguments, Rc::clone(&signature));
    Some(signature)
}

pub(crate) fn substitute_function_signature(
    signature: &FunctionSignature,
    mapping: &FxHashMap<GenericParameterId, TypeId>,
    type_environment: &mut TypeEnvironment,
) -> FunctionSignature {
    let mut concrete = signature.clone();
    substitute_signature_types(&mut concrete, mapping, type_environment);
    concrete
}

/// Replace generic parameters throughout a signature, including inside its callbacks.
pub(crate) fn substitute_signature_types(
    signature: &mut FunctionSignature,
    mapping: &FxHashMap<GenericParameterId, TypeId>,
    type_environment: &mut TypeEnvironment,
) {
    // Count every substituted signature, including nested callback signatures and intake work.
    #[cfg(feature = "benchmark_counters")]
    increment_frontend_counter(
        FrontendCounter::CensusGenericCallAndMaterialisationSignatureSubstitutions,
    );
    for parameter in &mut signature.parameters {
        let type_id = type_environment.substitute_type_id(parameter.type_id, mapping);
        // A callback's type names every type in its contract, so if it didn't change, nothing
        // inside needs substituting.
        if type_id != parameter.type_id
            && let Some(contract) = &mut parameter.callback
        {
            substitute_signature_types(
                &mut Arc::make_mut(contract).signature,
                mapping,
                type_environment,
            );
        }
        parameter.type_id = type_id;
    }
    signature.return_contract = signature
        .return_contract
        .map_type_ids(|type_id| type_environment.substitute_type_id(type_id, mapping));
}

fn missing_generic_parameter_names(
    template: &GenericFunctionTemplate,
    bindings: &GenericTypeBindings,
    type_environment: &TypeEnvironment,
) -> Vec<StringId> {
    type_environment
        .generic_parameters(template.generic_parameter_list_id)
        .map(|list| {
            list.parameters
                .iter()
                .filter(|parameter| bindings.get(parameter.id).is_none())
                .map(|parameter| parameter.name)
                .collect()
        })
        .unwrap_or_default()
}

fn generic_function_instance_path(
    function_path: PathId,
    type_arguments: &[TypeId],
    path_fork: &mut PathInternerFork,
    string_table: &mut StringTable,
    call_span: Option<SourceSpan>,
) -> Result<PathId, DiagnosticDraft> {
    // WHAT: builds an internal-only path for a concrete generic function instance.
    // WHY: instances are emitted into the consuming module's AST/HIR and are not
    //      user-visible, dependency-bindable, or namespace-exposed.
    let mut component_text = String::from("__generic_instance_");
    for (index, type_id) in type_arguments.iter().enumerate() {
        if index > 0 {
            component_text.push('_');
        }
        let _ = write!(component_text, "{}", type_id.0);
    }
    let component = string_table.get_or_intern(component_text);
    path_fork
        .try_intern_child(function_path, component)
        .ok_or_else(|| {
            token_lexical::compiler_capacity_exceeded(CapacityResource::PathNodes, call_span)
        })
}
