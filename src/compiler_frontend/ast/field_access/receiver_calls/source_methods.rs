//! Declared/source receiver method dispatch.
//!
//! WHAT: looks up user-declared receiver methods (including generic instantiation)
//!       and parses the resulting call AST node, retaining the call together with its concrete
//!       receiver and authored handling when an argument needs retained completion.
//! WHY: source methods have distinct lookup rules from generic-bound and static
//!      trait-surface dispatch; keeping them in one file makes the generic-instantiation
//!      path explicit and local, and a retained call resumes through the same constructor the
//!      completed path uses instead of a second argument parse or a fabricated receiver.

use std::num::NonZeroU32;
use std::rc::Rc;

use super::ParsedReceiverMethodCall;
use super::ReceiverAccessMode;
use super::shared::{
    TraitSurfaceMethodOrigin, TraitSurfaceReceiverMethod, receiver_result_type_ids_for_call,
};
use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::ast_nodes::{AstNode, NodeKind};
use crate::compiler_frontend::ast::const_values::ConstValueStore;
use crate::compiler_frontend::ast::cursor::AstCursor;
use crate::compiler_frontend::ast::directive_wait::{DirectiveFrame, DirectiveWait};
use crate::compiler_frontend::ast::expressions::call_argument::{
    CallAccessMode, CallArgument, ParameterSlot,
};
use crate::compiler_frontend::ast::expressions::call_arguments::{
    CallArgumentSyntax, ParsedCallArguments, parse_call_arguments_typed_with_numeric_retention,
};
use crate::compiler_frontend::ast::expressions::call_validation::{
    CallArgumentResolutionContext, CallDiagnosticContext, CallDiagnosticName, ParameterExpectation,
    expectations_from_source_parameters, expectations_from_user_parameters, resolve_call_arguments,
};
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_rpn::ExpressionRpnItem;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, OwnedExpr, ResolvedCallableTarget,
};
use crate::compiler_frontend::ast::expressions::expression_types::{
    FallibleExpressionHandling, FallibleHandling,
};
use crate::compiler_frontend::ast::expressions::function_calls::{
    CallFinishContext, finish_function_call_expression, reject_never_call_continuation,
    validate_const_call_arguments,
};
use crate::compiler_frontend::ast::field_access::parse_chain::expression_from_postfix_node;
use crate::compiler_frontend::ast::field_access::receiver_access::{
    ReceiverAccessDiagnostic, ReceiverAccessRequirement, validate_receiver_access,
};
use crate::compiler_frontend::ast::generic_functions::numeric_origins::{
    GenericErrorReturn, GenericNumericSignature,
};
use crate::compiler_frontend::ast::generic_functions::{
    CallSignatureArguments, GenericFunctionInstantiationRequest, GenericFunctionTemplate,
    GenericReceiverMethodInstantiationInput, GenericReceiverMethodReceiver, GenericRequestTicket,
    choose_retained_argument_destination, instantiate_generic_receiver_method,
    shared_call_signature, verify_completed_error_return, verify_retained_propagation_error,
};
use crate::compiler_frontend::ast::module_ast::scope_context::{
    ConstSignaturePreparation, PendingReceiverMethod, RequiredFact,
};
use crate::compiler_frontend::ast::numeric_construction::{
    CallCompletion, CompletedExpression, DeferredCall, DeferredCallArgument, DeferredCallHandling,
    DeferredExpressionCompletion, DeferredExpressionServices,
};
use crate::compiler_frontend::ast::numeric_known_shape::KnownShapeId;
use crate::compiler_frontend::ast::receiver_methods::{
    ReceiverMethodAttachment, ReceiverMethodEntry, validate_source_receiver_method_attachment,
};
use crate::compiler_frontend::ast::statements::fallible_handling::{
    FallibleSuccessContract, HandledFallibleCall, ParsedFallibleSuffix,
    parse_fragment_handling_suffix,
};
use crate::compiler_frontend::ast::statements::functions::FunctionSignature;
use crate::compiler_frontend::ast::statements::never_call::{NeverCall, NeverCallTarget};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow;
use crate::compiler_frontend::compiler_messages::diagnostics::families::generics_traits_api::duplicate_receiver_method;
use crate::compiler_frontend::compiler_messages::{
    CompileTimeEvaluationErrorReason, InvalidReceiverCallReason, ValueReceiverContext,
};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::{CallableReturnShape, ReceiverKey};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::{StringId, StringTable};
use crate::compiler_frontend::tokenizer::tokens::TokenTag;
use std::sync::Arc;

/// One receiver selection outcome: a ready contract or the exact pending contract fact.
pub(in crate::compiler_frontend::ast::field_access) enum SelectedReceiverMethod<'a> {
    Ready(&'a ReceiverMethodEntry),
    Pending {
        contract: RequiredFact,
        site: Option<SourceSpan>,
    },
}

pub(in crate::compiler_frontend::ast::field_access) fn lookup_receiver_method<'a>(
    context: &'a ScopeContext,
    receiver_type_id: TypeId,
    member_name: StringId,
    member_span: Option<SourceSpan>,
    type_environment: &TypeEnvironment,
    path_fork: &PathInternerFork,
) -> Result<Option<SelectedReceiverMethod<'a>>, ExpressionParseError> {
    let Some(receiver_key) = type_environment.receiver_key_for_type_id(receiver_type_id) else {
        return Ok(None);
    };
    // Retained bodies already proved the exact receiver calls. Their signature and executor
    // tables are shared with the requester, but its pending declarations and author are not.
    if !context.is_retained_const_body()
        && context.lookups.is_none()
        && let Some(early) = context.early_const_function_signatures.as_ref()
    {
        return select_early_receiver_method(
            context,
            &early.borrow(),
            (receiver_key, receiver_type_id),
            member_name,
            member_span,
            type_environment,
            path_fork,
        );
    }

    if let Some(method) = context.lookup_receiver_method(&receiver_key, member_name) {
        if method.imported_origin.is_some()
            && context.generic_template_validation
            && let Some(active) = context.active_generic_type_context()
            && context
                .lookup_generic_function_template(&method.function_path)
                .is_some()
        {
            // An unnamed receiver can arrive through a private trait field. The generated
            // environment must project the method's original nominal surface to replay this call.
            context
                .receiver_methods
                .template_methods
                .borrow_mut()
                .entry(active.parameter_list_id)
                .or_default()
                .insert(method.function_path);
        }
        return Ok(Some(SelectedReceiverMethod::Ready(method)));
    }
    Ok(None)
}

enum EarlyReceiverMethod<'a> {
    Ready(&'a ReceiverMethodEntry),
    Pending(PendingReceiverMethod),
}

impl EarlyReceiverMethod<'_> {
    fn site(&self) -> (Option<SourceSpan>, PathId) {
        match self {
            Self::Ready(method) => (method.declaration_span, method.function_path),
            Self::Pending(method) => (method.declaration_span, method.path),
        }
    }

    fn source_file(&self) -> PathId {
        match self {
            Self::Ready(method) => method.source_file,
            Self::Pending(method) => method.source_file,
        }
    }
}

/// Join ready and pending contracts before choosing a call or wait. An illegitimate attachment
/// cannot mask a legal declaration; it still gets its own diagnostic if it is the only candidate.
fn select_early_receiver_method<'a>(
    context: &'a ScopeContext,
    preparation: &ConstSignaturePreparation,
    (receiver, receiver_type_id): (ReceiverKey, TypeId),
    member_name: StringId,
    member_span: Option<SourceSpan>,
    type_environment: &TypeEnvironment,
    path_fork: &PathInternerFork,
) -> Result<Option<SelectedReceiverMethod<'a>>, ExpressionParseError> {
    let ready = context
        .receiver_methods
        .by_receiver_and_name
        .get(&(receiver.clone(), member_name))
        .into_iter()
        .flatten()
        .filter(|method| method.value_carried);
    if let Some(imported) = ready
        .clone()
        .find(|method| method.imported_origin.is_some())
    {
        // Provider projection already validated this attachment. A source candidate cannot
        // acquire that receiver just because both resolve to the same nominal in this scope.
        return Ok(Some(SelectedReceiverMethod::Ready(imported)));
    }

    let Some(nominal_source_by_path) = preparation.nominal_source_by_path.as_deref() else {
        return Ok(None);
    };
    let pending = context.pending_receiver_methods(&receiver, member_name);
    let pending = pending.iter().flat_map(|methods| methods.iter()).copied();
    let authored_access = &preparation.authored_receiver_access;
    let mut selected: Option<EarlyReceiverMethod<'_>> = None;
    let mut duplicate: Option<EarlyReceiverMethod<'_>> = None;
    let mut invalid = None;
    for method in ready
        .map(EarlyReceiverMethod::Ready)
        .chain(pending.map(EarlyReceiverMethod::Pending))
    {
        let source_file = method.source_file();
        let site = method.site();
        if let Err(diagnostic) =
            validate_source_receiver_method_attachment(ReceiverMethodAttachment {
                receiver: &receiver,
                receiver_type_id: Some(receiver_type_id),
                method_name: member_name,
                method_source_file: source_file,
                declaration_span: site.0,
                authored_access,
                nominal_source_by_path,
                type_environment,
                resolved_struct_fields_by_path: context.resolved_struct_fields_by_path.as_deref(),
                choice_variant_shells_by_path: context.choice_variant_shells_by_path.as_deref(),
                path_fork,
            })
        {
            if invalid
                .as_ref()
                .is_none_or(|(previous, _)| site < *previous)
            {
                invalid = Some((site, diagnostic));
            }
            continue;
        }

        // A foreign attachment is not an owner's hidden method. Validate before
        // filtering, but never wait on diagnostic-only identities without a schedule.
        if (preparation.declaration_schedule.is_none()
            && matches!(method, EarlyReceiverMethod::Pending(_)))
            || !authored_access.allows_source_method(
                context.source_file_scope,
                source_file,
                &receiver,
                member_name,
            )
        {
            continue;
        }

        // Earlier source sites win the label ordering, not how far each contract resolved.
        if selected
            .as_ref()
            .is_none_or(|previous| site < previous.site())
        {
            duplicate = selected.replace(method);
        } else if duplicate.as_ref().is_none_or(|other| site < other.site()) {
            duplicate = Some(method);
        }
    }

    let Some(selected) = selected else {
        return match invalid {
            Some((_, diagnostic)) => Err(diagnostic.into()),
            None => Ok(None),
        };
    };
    if let Some(duplicate) = duplicate {
        return Err(duplicate_receiver_method(selected.site().0, duplicate.site().0).into());
    }
    let pending = match selected {
        EarlyReceiverMethod::Ready(method) => {
            return Ok(Some(SelectedReceiverMethod::Ready(method)));
        }
        EarlyReceiverMethod::Pending(method) => method,
    };
    validate_const_receiver_call(context, pending.evaluation, member_name, member_span)?;
    // A generic runtime contract needs final nominal limits. Ordinary signatures can
    // wait on capacities and must still diagnose bad arguments before const refusal.
    if pending.generic
        && pending.evaluation == CallableEvaluation::Runtime
        && (context.in_required_declaration() || context.kind.is_constant_context())
    {
        return Err(choices_control_flow::compile_time_evaluation_error(
            CompileTimeEvaluationErrorReason::ConstantInitializerNotFoldable,
            None,
            member_span,
        )
        .into());
    }
    Ok(Some(SelectedReceiverMethod::Pending {
        contract: RequiredFact::Contract(pending.path),
        site: member_span,
    }))
}

fn validate_const_receiver_call(
    scope_context: &ScopeContext,
    evaluation: CallableEvaluation,
    member_name: StringId,
    member_span: Option<SourceSpan>,
) -> Result<(), ExpressionParseError> {
    if scope_context.is_const_body() && evaluation == CallableEvaluation::Runtime {
        return Err(choices_control_flow::const_body_runtime_operation(
            Some(member_name),
            member_span,
            scope_context.const_declaration_span(),
        )
        .into());
    }
    Ok(())
}

/// Converts one pending receiver selection into the exact schedulable wait.
pub(in crate::compiler_frontend::ast::field_access) fn pending_selected_receiver(
    contract: RequiredFact,
    site: Option<SourceSpan>,
) -> ExpressionParseError {
    DirectiveWait::for_fact(contract, site)
}

pub(in crate::compiler_frontend::ast::field_access) enum SourceReceiverMethodTarget<'a> {
    Declared(&'a ReceiverMethodEntry),
    TraitSurface(TraitSurfaceReceiverMethod),
}

impl SourceReceiverMethodTarget<'_> {
    pub(in crate::compiler_frontend::ast::field_access) fn receiver_mutable(&self) -> bool {
        match self {
            SourceReceiverMethodTarget::Declared(entry) => entry.receiver_mutable,
            SourceReceiverMethodTarget::TraitSurface(method) => method.receiver_mutable,
        }
    }

    pub(in crate::compiler_frontend::ast::field_access) fn evaluation(&self) -> CallableEvaluation {
        match self {
            Self::Declared(entry) => entry.evaluation,
            Self::TraitSurface(_) => CallableEvaluation::Runtime,
        }
    }

    pub(in crate::compiler_frontend::ast::field_access) fn signature(&self) -> &FunctionSignature {
        match self {
            SourceReceiverMethodTarget::Declared(entry) => &entry.signature,
            SourceReceiverMethodTarget::TraitSurface(method) => &method.signature,
        }
    }

    pub(in crate::compiler_frontend::ast::field_access) fn method_path(&self) -> PathId {
        match self {
            SourceReceiverMethodTarget::Declared(entry) => entry.function_path,
            SourceReceiverMethodTarget::TraitSurface(method) => method.method_path,
        }
    }

    pub(in crate::compiler_frontend::ast::field_access) fn uses_trait_contract(&self) -> bool {
        matches!(self, Self::TraitSurface(_))
    }

    pub(in crate::compiler_frontend::ast::field_access) fn argument_expectations(
        &self,
        receiver_type_id: TypeId,
        context: &ScopeContext,
        type_interner: &mut AstTypeInterner<'_>,
        path_fork: &PathInternerFork,
    ) -> Vec<ParameterExpectation> {
        match self {
            // An implementation's callback names and defaults cannot change its requirement.
            Self::TraitSurface(method) => {
                expectations_from_user_parameters(&method.signature.parameters[1..], path_fork)
            }
            Self::Declared(entry) => {
                let declared = &entry.signature;
                // The receiver fixes the slot types before argument parsing. Final inference
                // still reconciles the authored arguments and checks every call's evidence.
                let substituted = if declared.parameters.len() > 1
                    && declared.parameters[0].type_id != receiver_type_id
                {
                    shared_declared_receiver_signature(
                        entry,
                        receiver_type_id,
                        context,
                        type_interner,
                    )
                } else {
                    None
                };
                let signature = substituted.as_deref().unwrap_or(declared);
                expectations_from_source_parameters(
                    &signature.parameters[1..],
                    path_fork,
                    entry.function_path,
                    context,
                )
            }
        }
    }

    /// A known receiver fixes the signature before any retained argument completes. Keep it for
    /// suffix parsing and subsequent postfix steps, but do not instantiate the method yet.
    #[allow(
        clippy::too_many_arguments,
        reason = "retention keeps one resolved receiver and its authored call-site facts"
    )]
    pub(in crate::compiler_frontend::ast::field_access) fn retain_known_receiver_call(
        self,
        (receiver, receiver_type_id): (DeferredCallReceiver, TypeId),
        method_name: StringId,
        authored_marker_span: Option<SourceSpan>,
        arguments: Vec<DeferredCallArgument>,
        expectations: Vec<ParameterExpectation>,
        call_span: Option<SourceSpan>,
        context: &ScopeContext,
        type_interner: &mut AstTypeInterner<'_>,
    ) -> DeferredReceiverCall {
        let method_path = self.method_path();
        let evaluation = self.evaluation();
        let receiver_mutable = self.receiver_mutable();
        let private_failure_candidate = self
            .signature()
            .return_contract
            .ordinary()
            .is_some_and(|returns| returns.error().is_none())
            && self.has_private_failure_lane(context);
        let generic = context
            .lookup_generic_function_template(&method_path)
            .is_some();
        let unchanged_expectations =
            (!generic || self.uses_trait_contract()).then_some(expectations);
        let callee = match (self, generic) {
            (Self::Declared(entry), true) => {
                let signature = shared_declared_receiver_signature(
                    entry,
                    receiver_type_id,
                    context,
                    type_interner,
                )
                .unwrap_or_else(|| {
                    crate::compiler_bug!(
                        CompilerStage::AstConstruction,
                        "selected generic method has no aligned receiver signature"
                    )
                });
                DeferredReceiverCallee::ExactGeneric {
                    contract: ExactGenericReceiverContract::DeclaredMethod(signature),
                    ticket: None,
                }
            }
            (Self::TraitSurface(method), true) => DeferredReceiverCallee::ExactGeneric {
                contract: ExactGenericReceiverContract::TraitRequirement(method.signature),
                ticket: None,
            },
            (Self::Declared(entry), false) => {
                DeferredReceiverCallee::Concrete(entry.signature.clone())
            }
            (Self::TraitSurface(method), false) => {
                DeferredReceiverCallee::Concrete(method.signature)
            }
        };

        DeferredReceiverCall {
            method_path,
            evaluation,
            method_name,
            callee,
            receiver,
            receiver_mutable,
            authored_marker_span,
            arguments,
            unchanged_expectations,
            call_span,
            private_failure_candidate: private_failure_candidate.then_some(method_path),
            authored_handling: DeferredCallHandling::Unhandled,
        }
    }

    pub(in crate::compiler_frontend::ast::field_access) fn has_private_failure_lane(
        &self,
        context: &ScopeContext,
    ) -> bool {
        !matches!(
            self,
            Self::TraitSurface(method)
                if matches!(method.origin, TraitSurfaceMethodOrigin::DeclaredRequirement)
        ) && context.source_call_has_private_failure_lane(self.method_path())
    }
}

fn shared_declared_receiver_signature(
    method: &ReceiverMethodEntry,
    receiver_type_id: TypeId,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
) -> Option<Rc<FunctionSignature>> {
    shared_call_signature(
        context,
        ResolvedCallableTarget::Function(method.function_path),
        &method.signature,
        CallSignatureArguments::AlignedReceiver(receiver_type_id),
        type_interner.environment_mut_for_derived_types(),
    )
}

fn method_receiver_access(receiver_mutable: bool) -> CallAccessMode {
    if receiver_mutable {
        CallAccessMode::Mutable
    } else {
        CallAccessMode::Shared
    }
}

/// Builds the hidden call's receiver argument for one receiver method call.
///
/// WHAT: materialises the receiver expression once in declaration-order slot zero, carrying the
///       receiver's declared mutability as its access mode.
/// WHY: generic instantiation and the final call share this single receiver expression; rebuilding
///      an identical receiver AST for either step would only add an avoidable source copy.
fn receiver_hidden_call_argument(
    receiver_node: &AstNode,
    receiver_mutable: bool,
    member_span: Option<SourceSpan>,
    expression_builder: &AstExpressionBuilder,
) -> Result<CallArgument<OwnedExpr>, ExpressionParseError> {
    Ok(CallArgument::positional(
        expression_builder.own(expression_from_postfix_node(receiver_node)?),
        method_receiver_access(receiver_mutable),
        member_span,
    )
    .with_parameter_slot(ParameterSlot::new(0)))
}

fn fallible_method_arguments(
    mut receiver: CallArgument<OwnedExpr>,
    arguments: Vec<CallArgument<OwnedExpr>>,
) -> Result<Vec<CallArgument<OwnedExpr>>, InfrastructureFailure> {
    // The receiver occupies the first authored position even when the error producer
    // represents it as an ordinary call argument. Defaults have no authored position.
    receiver.authored_ordinal = Some(NonZeroU32::MIN);
    let mut operands = Vec::with_capacity(arguments.len() + 1);
    operands.push(receiver.with_parameter_slot(ParameterSlot::new(0)));
    for mut argument in arguments {
        let Some(parameter_slot) = argument.parameter_slot else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Receiver call argument is missing its retained parameter slot",
            ));
        };
        if let Some(ordinal) = argument.authored_ordinal {
            argument.authored_ordinal = Some(ordinal.checked_add(1).ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Authored call argument ordinal exceeds u32 with receiver",
                )
            })?);
        }
        operands.push(argument.with_parameter_slot(ParameterSlot::new(parameter_slot.index() + 1)));
    }
    Ok(operands)
}

pub(super) struct SourceReceiverMethodCallInput<'a, 'interner, 'tokens> {
    pub(super) token_stream: &'a mut AstCursor<'tokens>,
    pub(super) receiver_node: &'a AstNode,
    pub(super) receiver_type_id: TypeId,
    pub(super) member_name: StringId,
    pub(super) member_span: Option<SourceSpan>,
    pub(super) receiver_access_mode: ReceiverAccessMode,
    pub(super) authored_marker_span: Option<SourceSpan>,
    /// Whether an authored boundary `catch` may attach at the chain entry that reached this call.
    pub(super) allow_boundary_catch: bool,
    pub(super) scope_context: &'a ScopeContext,
    pub(super) source_method: SourceReceiverMethodTarget<'a>,
    pub(super) type_interner: &'a mut AstTypeInterner<'interner>,
    pub(super) expression_builder: &'a mut AstExpressionBuilder,
    pub(super) const_values: &'a mut ConstValueStore,
    pub(super) string_table: &'a mut StringTable,
    pub(super) path_fork: &'a mut PathInternerFork,
}

/// Parses one already-resolved receiver method call.
///
/// WHAT: returns the built call node, or the pending operand item when an argument was retained
///       together with the call's identity, receiver value and handling.
/// WHY: the enclosing operand position owns where a retained call resumes from, while a call whose
///      arguments are already concrete stays the ordinary completed node.
pub(super) fn parse_source_receiver_method_target_call_typed(
    input: SourceReceiverMethodCallInput<'_, '_, '_>,
) -> Result<ParsedReceiverMethodCall, ExpressionParseError> {
    let SourceReceiverMethodCallInput {
        token_stream,
        receiver_node,
        receiver_type_id,
        member_name,
        member_span,
        receiver_access_mode,
        authored_marker_span,
        allow_boundary_catch,
        scope_context,
        source_method,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    } = input;

    let evaluation = source_method.evaluation();
    validate_const_receiver_call(scope_context, evaluation, member_name, member_span)?;

    if token_stream.peek_next_tag() != Some(TokenTag::OPEN_PARENTHESIS) {
        return Err(calls_data::invalid_receiver_call(
            InvalidReceiverCallReason::MustUseParentheses,
            None,
            Some(member_name),
            None,
            None,
            member_span,
        )
        .into());
    }

    let member_span = member_span.or_else(|| Some(token_stream.current_span()));
    token_stream.advance();

    validate_receiver_access(
        receiver_node,
        &*expression_builder,
        path_fork,
        receiver_access_mode,
        member_span,
        authored_marker_span,
        ReceiverAccessRequirement {
            requires_mutable: source_method.receiver_mutable(),
            diagnostic: ReceiverAccessDiagnostic::ReceiverMethod {
                method_name: member_name,
            },
        },
    )?;

    let initial_expectations = source_method.argument_expectations(
        receiver_type_id,
        scope_context,
        type_interner,
        path_fork,
    );
    let argument_ownership = parse_call_arguments_typed_with_numeric_retention(
        token_stream,
        scope_context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        &initial_expectations,
        CallArgumentSyntax::Supported {
            callee_name: Some(member_name),
        },
        path_fork,
    )?;
    let raw_args = match argument_ownership {
        ParsedCallArguments::Ready(arguments) => arguments,
        ParsedCallArguments::Retained(arguments) => {
            return retain_receiver_call(RetainedReceiverCallInput {
                token_stream,
                scope_context,
                type_interner,
                expression_builder,
                const_values,
                string_table,
                path_fork,
                receiver_node,
                receiver_type_id,
                member_name,
                member_span,
                authored_marker_span,
                source_method,
                expectations: initial_expectations,
                arguments,
                allow_boundary_catch,
            });
        }
    };

    let receiver_argument = receiver_hidden_call_argument(
        receiver_node,
        source_method.receiver_mutable(),
        member_span,
        expression_builder,
    )?;
    let declared_path = source_method.method_path();
    let generic_template = scope_context.lookup_generic_function_template(&declared_path);
    let instance_signature;
    let (method_path, call_signature, generic_request, receiver_argument) =
        if let Some(template) = generic_template {
            // Trait selection already fixed the implementation's type arguments through the
            // receiver. The requirement, not inference, checks and coerces the authored values.
            let instantiation =
                instantiate_generic_receiver_method(GenericReceiverMethodInstantiationInput {
                    template,
                    receiver: GenericReceiverMethodReceiver::Argument(receiver_argument),
                    authored_arguments: if source_method.uses_trait_contract() {
                        &[]
                    } else {
                        &raw_args
                    },
                    call_span: member_span,
                    scope_context,
                    type_interner,
                    expression_builder,
                    string_table,
                    path_fork,
                })?;
            let receiver_argument = instantiation.receiver_argument.ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "generic receiver instantiation omitted its actual receiver argument",
                )
            })?;
            instance_signature = instantiation.signature;
            (
                instantiation.instance_path,
                instance_signature.as_ref(),
                Some(instantiation.request),
                receiver_argument,
            )
        } else {
            (
                declared_path,
                source_method.signature(),
                None,
                receiver_argument,
            )
        };

    let expectations = if generic_template.is_none() || source_method.uses_trait_contract() {
        initial_expectations
    } else {
        expectations_from_source_parameters(
            &call_signature.parameters[1..],
            path_fork,
            method_path,
            scope_context,
        )
    };
    let type_check_context = type_interner.type_check_context();
    let args = resolve_call_arguments(
        CallDiagnosticContext::receiver_method(CallDiagnosticName::Interned(member_name)),
        raw_args,
        &expectations,
        member_span,
        CallArgumentResolutionContext {
            string_table,
            expression_builder,
            const_values,
            type_environment: type_check_context.type_environment,
            compatibility_cache: type_check_context.compatibility_cache,
            path_fork,
        },
    )?;
    let receiver_expression = receiver_argument.value;
    let receiver_access = receiver_argument.access_mode;
    if evaluation == CallableEvaluation::Const {
        validate_const_call_arguments(
            std::iter::once(receiver_expression).chain(args.iter().map(|argument| argument.value)),
            &method_path,
            member_span,
            scope_context,
            expression_builder,
            const_values,
            path_fork,
        )?;
    }

    // A Never method has no value. The statement owner lifts this outcome into `NeverCall`;
    // every value owner rejects it at the shared evaluation choke point.
    let Some(call_returns) = call_signature.return_contract.ordinary() else {
        reject_never_call_continuation(token_stream, member_name, member_span)?;
        if !scope_context.generic_template_validation
            && let Some(request) = generic_request.clone()
        {
            scope_context.record_generic_function_instantiation_request(request);
        }
        return Ok(ParsedReceiverMethodCall::Terminating(Box::new(NeverCall {
            target: NeverCallTarget::Source(method_path),
            receiver: Some((receiver_expression.id(), receiver_access)),
            arguments: args
                .into_iter()
                .map(|argument| argument.map_value(OwnedExpr::id))
                .collect(),
            name: member_name,
            span: member_span,
        })));
    };

    let method_call_expression = if let Some(error_return_type_id) = call_returns.error() {
        // Typed methods use the established handled-call shape, with their receiver in slot zero.
        // A raw MethodCall inside a carrier would bypass HIR's explicit error-channel call lowering.
        let receiver_span = expression_builder.view_owned(receiver_expression)?.span();
        let receiver_argument =
            CallArgument::positional(receiver_expression, receiver_access, receiver_span)
                .with_marker_span(authored_marker_span);
        let result_type_ids = call_returns.success().to_vec();
        let value_required = !result_type_ids.is_empty();
        finish_function_call_expression(
            HandledFallibleCall {
                name: method_path,
                args: fallible_method_arguments(receiver_argument, args)?,
                result_type_ids,
                call_span: member_span,
            },
            Some(error_return_type_id),
            CallFinishContext {
                token_stream,
                context: scope_context,
                evaluation: CallableEvaluation::Runtime,
                value_required,
                allow_boundary_catch: false,
                warnings: None,
                type_interner,
                expression_builder,
                const_values,
                string_table,
                path_fork,
            },
        )?
    } else {
        let result_type_ids = receiver_result_type_ids_for_call(
            call_returns.success().to_vec(),
            token_stream,
            type_interner,
        )?;
        let method_call_expression = expression_builder.method_call_with_typed_arguments(
            (receiver_expression, receiver_access),
            method_path,
            evaluation,
            args,
            result_type_ids,
            member_span,
        )?;
        let has_private_lane = source_method.has_private_failure_lane(scope_context);
        let failure_path = if scope_context.generic_template_validation {
            source_method.method_path()
        } else {
            method_path
        };
        if has_private_lane {
            expression_builder
                .with_private_call_failure_candidate(method_call_expression, failure_path)?
        } else {
            method_call_expression
        }
    };

    if !scope_context.generic_template_validation
        && let Some(request) = generic_request
    {
        scope_context.record_generic_function_instantiation_request(request);
    }
    Ok(ParsedReceiverMethodCall::Value(AstNode {
        kind: NodeKind::ExpressionStatement(method_call_expression.id()),
        scope: scope_context.scope.to_owned(),
        span: member_span,
    }))
}

/// Everything the retention site must photograph before the token stream moves past the call.
///
/// WHAT: the authored receiver, resolved method target, intake expectations, retained arguments
///       and boundary catch permission, all read at the place that still owns them.
/// WHY: the retained record and the shared suffix decision share one site, so grouping them keeps
///      the receiver value, argument routing and handling decision in a single resumable record
///      instead of threading each resource separately.
struct RetainedReceiverCallInput<'a, 'interner, 'tokens> {
    token_stream: &'a mut AstCursor<'tokens>,
    scope_context: &'a ScopeContext,
    type_interner: &'a mut AstTypeInterner<'interner>,
    expression_builder: &'a mut AstExpressionBuilder,
    const_values: &'a mut ConstValueStore,
    string_table: &'a mut StringTable,
    path_fork: &'a mut PathInternerFork,
    receiver_node: &'a AstNode,
    receiver_type_id: TypeId,
    member_name: StringId,
    member_span: Option<SourceSpan>,
    authored_marker_span: Option<SourceSpan>,
    source_method: SourceReceiverMethodTarget<'a>,
    expectations: Vec<ParameterExpectation>,
    arguments: Vec<DeferredCallArgument>,
    allow_boundary_catch: bool,
}

/// The authored receiver value of one retained receiver method call.
///
/// WHAT: distinguishes a receiver materialised at the authored call site from one produced by the
///       preceding retained postfix step of the same chain.
/// WHY: a chained call's receiver value does not exist where the call is retained, so the step
///      completion supplies it; the record never fabricates a receiver expression.
#[derive(Debug, Clone)]
pub(crate) enum DeferredCallReceiver {
    /// The receiver value was materialised once at the authored call site.
    Ready(ExprId),
    /// The receiver is the completed value of the preceding retained postfix step.
    Chained,
}

/// The generic-method facts of one declared-owner receiver call.
///
/// WHAT: names the template, the linked result and error shapes, and the ledger ticket reserved
///       for the instance request.
/// WHY: the concrete instance depends on the completed receiver type, so the authored site keeps
///      the template and linked numeric facts while completion resolves the instance.
#[derive(Debug, Clone)]
pub(crate) struct DeferredGenericReceiverMethod {
    pub(crate) template: Arc<GenericFunctionTemplate>,
    pub(crate) result_shapes: Vec<KnownShapeId>,
    pub(crate) error_return: Option<GenericErrorReturn>,
    pub(crate) ticket: Option<GenericRequestTicket>,
}

/// The callee of one retained receiver method call.
///
/// A known receiver or selected trait requirement gives the exact signature even when the
/// implementation needs instantiation. A method on an unresolved receiver shape keeps the
/// template and linked numeric facts instead.
#[derive(Debug, Clone)]
enum DeferredReceiverCallee {
    /// A method whose signature and executable target resolved at the authored site.
    Concrete(FunctionSignature),
    /// A generic implementation selected by origin with an exact receiving signature.
    ExactGeneric {
        contract: ExactGenericReceiverContract,
        ticket: Option<GenericRequestTicket>,
    },
    /// A declared-owner generic method whose instance completes once its receiver type is known.
    Generic(DeferredGenericReceiverMethod),
}

#[derive(Clone, Debug)]
enum ExactGenericReceiverContract {
    DeclaredMethod(Rc<FunctionSignature>),
    TraitRequirement(FunctionSignature),
}

impl ExactGenericReceiverContract {
    fn signature(&self) -> &FunctionSignature {
        match self {
            Self::DeclaredMethod(signature) => signature,
            Self::TraitRequirement(signature) => signature,
        }
    }
}

/// Pairs an instance request with the ledger ticket reserved at its authored site.
///
/// A retained call may complete after its enclosing static-if ranges have closed. Publishing
/// into the reserved slot keeps an inactive branch from appending an active request at completion.
struct ReservedGenericRequest {
    ticket: GenericRequestTicket,
    request: GenericFunctionInstantiationRequest,
}

/// The resolved identity and authored call-site facts of one retained receiver method call.
///
/// WHAT: carries the already-resolved method identity and signature, the receiver value source,
///       the intake expectation view when its signature is unchanged, ordered arguments and call
///       handling plus the resolved failure-lane fact.
/// WHY: keeping the resolved call facts lets completion resume the exact authored receiver call
///      through the ordinary constructor, without new member lookup, parsing or instance search.
#[derive(Debug, Clone)]
pub(crate) struct DeferredReceiverCall {
    pub(crate) method_path: PathId,
    pub(crate) evaluation: CallableEvaluation,
    /// Visible member name of the call, kept for the resolved argument diagnostics.
    pub(crate) method_name: StringId,
    callee: DeferredReceiverCallee,
    pub(crate) receiver: DeferredCallReceiver,
    pub(crate) receiver_mutable: bool,
    pub(crate) authored_marker_span: Option<SourceSpan>,
    pub(crate) arguments: Vec<DeferredCallArgument>,
    /// Intake expectations stay authoritative for trait calls and non-generic methods.
    /// A direct generic method builds final expectations only after substitution.
    unchanged_expectations: Option<Vec<ParameterExpectation>>,
    pub(crate) call_span: Option<SourceSpan>,
    /// The private-failure-lane candidate of a non-fallible method, resolved at the call site
    /// exactly as the completed plain-call path resolves it.
    pub(crate) private_failure_candidate: Option<PathId>,
    pub(crate) authored_handling: DeferredCallHandling,
}

impl DeferredReceiverCall {
    /// Builds a declared-owner generic method record whose instance completes later.
    ///
    /// WHAT: keeps the template, the linked numeric shapes and the reserved ledger ticket. The
    ///       declared signature is the template's and is read until the instance completes.
    /// WHY: the concrete instance depends on the completed receiver type, so the authored site
    ///      cannot name it yet.
    #[allow(
        clippy::too_many_arguments,
        reason = "one declared-owner call's resolved facts are passed as separate arguments"
    )]
    pub(crate) fn chained_generic_method(
        template: Arc<GenericFunctionTemplate>,
        linked: GenericNumericSignature,
        ticket: Option<GenericRequestTicket>,
        method_name: StringId,
        receiver_mutable: bool,
        authored_marker_span: Option<SourceSpan>,
        arguments: Vec<DeferredCallArgument>,
        call_span: Option<SourceSpan>,
        private_failure_candidate: Option<PathId>,
    ) -> Self {
        Self {
            method_path: template.function_path,
            evaluation: CallableEvaluation::Runtime,
            method_name,
            callee: DeferredReceiverCallee::Generic(DeferredGenericReceiverMethod {
                template,
                result_shapes: linked.result_shapes,
                error_return: linked.error_return,
                ticket,
            }),
            receiver: DeferredCallReceiver::Chained,
            receiver_mutable,
            authored_marker_span,
            arguments,
            unchanged_expectations: None,
            call_span,
            private_failure_candidate,
            authored_handling: DeferredCallHandling::Unhandled,
        }
    }

    /// The single result shape of a generic-method record with exactly one success slot.
    pub(crate) fn single_success_result_shape(&self) -> Option<KnownShapeId> {
        match self.generic_result_shapes()? {
            [shape] => Some(*shape),
            _ => None,
        }
    }

    /// The exact call signature, if known before the receiver and arguments complete.
    pub(crate) fn concrete_signature(&self) -> Option<&FunctionSignature> {
        match &self.callee {
            DeferredReceiverCallee::Concrete(signature) => Some(signature),
            DeferredReceiverCallee::ExactGeneric { contract, .. } => Some(contract.signature()),
            DeferredReceiverCallee::Generic(_) => None,
        }
    }

    /// Whether this retained call's declared contract completes as a value or terminates.
    ///
    /// WHAT: reads the declared signature's contract, which a generic method's template states
    ///       exactly before its instance completes.
    /// WHY: the Never decision belongs to the callee's contract, not to an outer marker, so
    ///      completion and value-position rejection read one fact.
    pub(crate) fn completion(&self) -> CallCompletion {
        if self.declared_signature().return_contract.is_never() {
            CallCompletion::Never
        } else {
            CallCompletion::Value
        }
    }

    /// The declared callee signature, read without completing the call.
    ///
    /// WHAT: a concrete record's resolved signature, or a generic record's template signature,
    ///       whose generic parameters stay unbound until completion.
    /// WHY: slot counts and the optional-operand decision need only the declared shape, and the
    ///      template states it exactly before the instance completes.
    pub(crate) fn declared_signature(&self) -> &FunctionSignature {
        match &self.callee {
            DeferredReceiverCallee::Concrete(signature) => signature,
            DeferredReceiverCallee::ExactGeneric { contract, .. } => contract.signature(),
            DeferredReceiverCallee::Generic(generic) => &generic.template.signature,
        }
    }

    /// The exact single success type of a concrete record. A generic record has no exact type
    /// until its instance completes, and a Never contract has no success slot at all, so both
    /// report none here.
    pub(crate) fn single_success_return_type_id(&self) -> Option<TypeId> {
        self.concrete_signature()?
            .return_contract
            .ordinary()?
            .single_success_slot()
    }

    /// The ordered result shapes of a generic-method record; `None` for a concrete record.
    pub(crate) fn generic_result_shapes(&self) -> Option<&[KnownShapeId]> {
        match &self.callee {
            DeferredReceiverCallee::Generic(generic) => Some(generic.result_shapes.as_slice()),
            DeferredReceiverCallee::Concrete(_) | DeferredReceiverCallee::ExactGeneric { .. } => {
                None
            }
        }
    }

    /// The fallible error role: a generic record's linked role, otherwise the concrete signature's.
    pub(crate) fn error_return(&self) -> Option<GenericErrorReturn> {
        match &self.callee {
            DeferredReceiverCallee::Generic(generic) => generic.error_return,
            _ => self
                .declared_signature()
                .return_contract
                .error_slot()
                .map(GenericErrorReturn::Concrete),
        }
    }

    /// Reserve only after the authored call and its suffix have passed intake validation.
    pub(in crate::compiler_frontend::ast::field_access) fn reserve_exact_request(
        &mut self,
        context: &ScopeContext,
    ) {
        if !context.generic_template_validation
            && let DeferredReceiverCallee::ExactGeneric { ticket, .. } = &mut self.callee
        {
            *ticket = Some(context.reserve_pending_generic_request());
        }
    }

    /// Reuse the slot reserved before an opaque receiver exposed its selected method.
    pub(in crate::compiler_frontend::ast::field_access) fn install_exact_request(
        &mut self,
        ticket: Option<GenericRequestTicket>,
        context: &ScopeContext,
    ) -> Result<(), InfrastructureFailure> {
        if let DeferredReceiverCallee::ExactGeneric { ticket: slot, .. } = &mut self.callee {
            *slot = ticket;
        } else if let Some(ticket) = ticket {
            context.abandon_pending_generic_request(ticket)?;
        }
        Ok(())
    }

    /// The ledger ticket reserved at this record's authored site, if any.
    fn reserved_ledger_ticket(&self) -> Option<GenericRequestTicket> {
        match &self.callee {
            DeferredReceiverCallee::Concrete(_) => None,
            DeferredReceiverCallee::ExactGeneric { ticket, .. } => *ticket,
            DeferredReceiverCallee::Generic(generic) => generic.ticket,
        }
    }
}

/// Retains one receiver method call until its arguments can complete.
///
/// WHAT: consumes the authored operand postfix `!` (when present) through the shared
///       fallible-handling fragment entry and snapshots the resolved identity, signature, receiver
///       value and ordered argument list into the construction-only call record.
/// WHY: the call site is the only place the authored operand handling and the concrete signature
///      exist. A retained call cannot read tokens, so recording the `!` decision here keeps
///      propagation exactly as authored. A `catch` is never this site's to consume: it protects the
///      whole selected expression (for example `10 + obj.f(pending) catch:`), so the token stays for
///      the enclosing fragment owner, which retains the complete fragment together with its
///      handler.
fn retain_receiver_call(
    input: RetainedReceiverCallInput<'_, '_, '_>,
) -> Result<ParsedReceiverMethodCall, ExpressionParseError> {
    let RetainedReceiverCallInput {
        token_stream,
        scope_context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
        receiver_node,
        receiver_type_id,
        member_name,
        member_span,
        authored_marker_span,
        source_method,
        expectations,
        arguments,
        allow_boundary_catch,
    } = input;

    let receiver_expression = receiver_hidden_call_argument(
        receiver_node,
        source_method.receiver_mutable(),
        member_span,
        expression_builder,
    )?
    .value
    .id();
    let private_failure_lane = source_method.has_private_failure_lane(scope_context);
    let mut call = source_method.retain_known_receiver_call(
        (
            DeferredCallReceiver::Ready(receiver_expression),
            receiver_type_id,
        ),
        member_name,
        authored_marker_span,
        arguments,
        expectations,
        member_span,
        scope_context,
        type_interner,
    );

    let Some(returns) = call.declared_signature().return_contract.ordinary() else {
        reject_never_call_continuation(token_stream, member_name, member_span)?;
        call.reserve_exact_request(scope_context);
        return Ok(retained_receiver_call_operand(call, member_span));
    };

    let success_result_type_ids = returns.success();
    let value_required = !success_result_type_ids.is_empty();

    // The shared fragment entry owns the whole authored operand-suffix decision for a retained
    // call: the `!` legality checks and the non-fallible diagnostics come from the same site facts
    // the completed call path passes. The entry is only consulted when the operand's own `!` is
    // authored: a `catch` belongs to the enclosing expression owner, so a retained call never
    // consumes it and no second parser or protected-call payload exists here.
    call.authored_handling =
        match super::super::retained_postfix::authored_propagation_suffix(token_stream) {
            None => DeferredCallHandling::Unhandled,
            Some(propagation_span) => {
                let authored_suffix = parse_fragment_handling_suffix(
                    token_stream,
                    scope_context,
                    type_interner,
                    expression_builder,
                    const_values,
                    FallibleSuccessContract::Known(success_result_type_ids),
                    returns.error().map(GenericErrorReturn::Concrete),
                    private_failure_lane,
                    value_required,
                    member_span,
                    allow_boundary_catch,
                    None,
                    string_table,
                    path_fork,
                )?;
                let Some(ParsedFallibleSuffix::Ready(FallibleHandling::Propagate)) =
                    authored_suffix
                else {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "an authored operand `!` was not parsed as typed propagation",
                    )
                    .into());
                };

                DeferredCallHandling::Propagate {
                    span: propagation_span,
                }
            }
        };

    call.reserve_exact_request(scope_context);
    Ok(retained_receiver_call_operand(call, member_span))
}

/// Places one retained receiver call in its authored operand position.
fn retained_receiver_call_operand(
    call: DeferredReceiverCall,
    span: Option<SourceSpan>,
) -> ParsedReceiverMethodCall {
    ParsedReceiverMethodCall::RetainedOperand(ExpressionRpnItem::PendingNumericCall {
        call: Box::new(DeferredCall::Receiver(Box::new(call))),
        span,
    })
}

/// Resumes one retained receiver method call once the body root resolved its arguments.
///
/// WHAT: takes the call's site-materialised receiver and rebuilds the exact call through the
///       shared value-supplied completion.
/// WHY: the body root only supplies the concrete argument values and the authored operand `!`
///      decision already recorded; the call's identity, evidence, access modes and argument
///      routing were resolved at the authored site and are never searched or parsed again.
pub(crate) fn complete_deferred_receiver_call<
    'env,
    S: DeferredExpressionCompletion<'env> + ?Sized,
>(
    mut deferred: DeferredReceiverCall,
    session: &mut S,
    completion: CallCompletion,
) -> Result<CompletedExpression, ExpressionParseError> {
    let arguments = std::mem::take(&mut deferred.arguments).into_iter();
    let completed_arguments = Vec::with_capacity(arguments.len());
    let frame = NumericReceiverFrame {
        deferred,
        completion,
        arguments,
        completed_arguments,
    };
    complete_receiver_arguments(frame, session, false)
}

/// A receiver call awaiting one argument. The reserved generic request remains owned by the call.
pub(crate) struct NumericReceiverFrame {
    deferred: DeferredReceiverCall,
    completion: CallCompletion,
    arguments: std::vec::IntoIter<DeferredCallArgument>,
    completed_arguments: Vec<CallArgument<OwnedExpr>>,
}

pub(crate) fn resume_deferred_receiver_call<
    'env,
    S: DeferredExpressionCompletion<'env> + ?Sized,
>(
    frame: NumericReceiverFrame,
    session: &mut S,
) -> Result<CompletedExpression, ExpressionParseError> {
    complete_receiver_arguments(frame, session, true)
}

fn complete_receiver_arguments<'env, S: DeferredExpressionCompletion<'env> + ?Sized>(
    mut frame: NumericReceiverFrame,
    session: &mut S,
    resume: bool,
) -> Result<CompletedExpression, ExpressionParseError> {
    let ticket = frame.deferred.reserved_ledger_ticket();
    let result = (|| {
        if resume {
            match session.resume_call_argument() {
                Ok(argument) => frame.completed_arguments.push(argument),
                Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                    wait.frames
                        .push(DirectiveFrame::NumericReceiver(Box::new(frame)));
                    return Err(ExpressionParseError::DirectiveOperand(wait));
                }
                Err(error) => return Err(error),
            }
        }
        while let Some(argument) = frame.arguments.next() {
            let argument = if matches!(frame.deferred.callee, DeferredReceiverCallee::Generic(_)) {
                choose_retained_argument_destination(argument, session)?
            } else {
                argument
            };
            match session.complete_call_argument(argument) {
                Ok(argument) => frame.completed_arguments.push(argument),
                Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                    wait.frames
                        .push(DirectiveFrame::NumericReceiver(Box::new(frame)));
                    return Err(ExpressionParseError::DirectiveOperand(wait));
                }
                Err(error) => return Err(error),
            }
        }
        complete_reserved_receiver_call(
            frame.deferred,
            frame.completed_arguments,
            session,
            frame.completion,
        )
    })();
    match result {
        Err(error @ ExpressionParseError::DirectiveOperand(_)) => Err(error),
        Err(error) => {
            if let Some(ticket) = ticket {
                session
                    .session_services()
                    .context
                    .abandon_pending_generic_request(ticket)?;
            }
            Err(error)
        }
        result => result,
    }
}

/// Builds the receiver call after its receiver and arguments have materialised.
///
/// A retained generic instance completes here using either the exact selected requirement or the
/// linked numeric signature. The request publishes only after construction succeeds.
fn complete_reserved_receiver_call<'env, S: DeferredExpressionCompletion<'env> + ?Sized>(
    deferred: DeferredReceiverCall,
    completed_arguments: Vec<CallArgument<OwnedExpr>>,
    session: &mut S,
    completion: CallCompletion,
) -> Result<CompletedExpression, ExpressionParseError> {
    let DeferredReceiverCall {
        method_path,
        evaluation,
        method_name,
        callee,
        receiver,
        receiver_mutable,
        authored_marker_span,
        arguments: _,
        unchanged_expectations,
        call_span,
        private_failure_candidate,
        authored_handling,
    } = deferred;
    // Every retained receiver call completes with one materialised receiver value: a site call
    // carries it from its authored site, and a chained step injects the preceding step's completed
    // value before resuming this same constructor.
    let DeferredCallReceiver::Ready(receiver_expression) = receiver else {
        return Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "a chained retained receiver call completed without its preceding step value",
        )
        .into());
    };

    let DeferredExpressionServices {
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    } = session.session_services();
    let receiver_expression = expression_builder.own(receiver_expression);

    let instance_signature;
    let (method_path, signature, publication) = match callee {
        DeferredReceiverCallee::Generic(generic) => {
            let DeferredGenericReceiverMethod {
                template,
                result_shapes: _,
                error_return,
                ticket,
            } = generic;
            let receiver_type_id = expression_builder
                .view_owned(receiver_expression)?
                .require_single(ValueReceiverContext::ReceiverBase)?;
            let instantiation =
                instantiate_generic_receiver_method(GenericReceiverMethodInstantiationInput {
                    template: &template,
                    receiver: GenericReceiverMethodReceiver::KnownType(receiver_type_id),
                    authored_arguments: &completed_arguments,
                    call_span,
                    scope_context: context,
                    type_interner: &mut *type_interner,
                    expression_builder: &*expression_builder,
                    string_table: &mut *string_table,
                    path_fork: &mut *path_fork,
                })?;
            // A Never instance has no error channel, and `error_slot` reports exactly that without
            // projecting the contract onto an ordinary shape.
            let completed_error = instantiation.signature.return_contract.error_slot();
            verify_completed_error_return(error_return, completed_error, context, type_interner)?;
            if matches!(error_return, Some(GenericErrorReturn::Retained(_))) {
                verify_retained_propagation_error(
                    &authored_handling,
                    completed_error,
                    context,
                    type_interner.environment(),
                )?;
            }
            instance_signature = instantiation.signature;
            (
                instantiation.instance_path,
                instance_signature.as_ref(),
                ticket.map(|ticket| ReservedGenericRequest {
                    ticket,
                    request: instantiation.request,
                }),
            )
        }
        DeferredReceiverCallee::ExactGeneric {
            ref contract,
            ticket,
        } => {
            let receiver_type_id = expression_builder
                .view_owned(receiver_expression)?
                .require_single(ValueReceiverContext::ReceiverBase)?;
            // A trait requirement stays authoritative, even when the implementation has
            // different parameter names or defaults.
            let signature = contract.signature();
            let trait_requirement =
                matches!(contract, ExactGenericReceiverContract::TraitRequirement(_));
            if trait_requirement && receiver_type_id != signature.parameters[0].type_id {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "a retained trait call completed with a different receiver type",
                )
                .into());
            }
            // Recover the already selected implementation by its exact path, not the member name.
            let template = context
                .lookup_generic_function_template(&method_path)
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::GenericMaterialisation,
                        "a retained method call lost its selected generic implementation",
                    )
                })?;
            let instantiation =
                instantiate_generic_receiver_method(GenericReceiverMethodInstantiationInput {
                    template,
                    receiver: GenericReceiverMethodReceiver::KnownType(receiver_type_id),
                    authored_arguments: if trait_requirement {
                        &[]
                    } else {
                        &completed_arguments
                    },
                    call_span,
                    scope_context: context,
                    type_interner: &mut *type_interner,
                    expression_builder: &*expression_builder,
                    string_table: &mut *string_table,
                    path_fork: &mut *path_fork,
                })?;
            if trait_requirement
                && instantiation.signature.return_contract != signature.return_contract
            {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::GenericMaterialisation,
                    "a retained trait call's instance changed the selected result contract",
                )
                .into());
            }
            let signature = if trait_requirement {
                signature
            } else {
                instance_signature = instantiation.signature;
                instance_signature.as_ref()
            };
            (
                instantiation.instance_path,
                signature,
                ticket.map(|ticket| ReservedGenericRequest {
                    ticket,
                    request: instantiation.request,
                }),
            )
        }
        DeferredReceiverCallee::Concrete(ref signature) => (method_path, signature, None),
    };
    // Generic template validation keeps the declared origin instead of a symbolic instance path.
    let private_failure_candidate = private_failure_candidate.map(|declared_path| {
        if context.generic_template_validation {
            declared_path
        } else {
            method_path
        }
    });

    let type_check_context = type_interner.type_check_context();
    let args = resolve_call_arguments(
        CallDiagnosticContext::receiver_method(CallDiagnosticName::Interned(method_name)),
        completed_arguments,
        &unchanged_expectations.unwrap_or_else(|| {
            expectations_from_source_parameters(
                &signature.parameters[1..],
                path_fork,
                method_path,
                context,
            )
        }),
        call_span,
        CallArgumentResolutionContext {
            string_table,
            expression_builder,
            const_values,
            type_environment: type_check_context.type_environment,
            compatibility_cache: type_check_context.compatibility_cache,
            path_fork,
        },
    )?;
    let receiver_access = method_receiver_access(receiver_mutable);
    if evaluation == CallableEvaluation::Const {
        validate_const_call_arguments(
            std::iter::once(receiver_expression).chain(args.iter().map(|argument| argument.value)),
            &method_path,
            call_span,
            context,
            expression_builder,
            const_values,
            path_fork,
        )?;
    }

    let completed = if completion == CallCompletion::Never {
        // A terminating method has no success or error slot, so the receiver stays separate and
        // the declared-parameter arguments keep their authored order. This mirrors the plain
        // non-fallible method call shape, without building an expression that has no value.
        CompletedExpression::NeverCall(Box::new(NeverCall {
            target: NeverCallTarget::Source(method_path),
            receiver: Some((receiver_expression.id(), receiver_access)),
            arguments: args
                .into_iter()
                .map(|argument| argument.map_value(OwnedExpr::id))
                .collect(),
            name: method_name,
            span: call_span,
        }))
    } else {
        // The terminating branch above owns every Never contract; a value completion here is
        // therefore ordinary by construction.
        let returns = signature.return_contract.ordinary().unwrap_or_else(|| {
            crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "a retained Never receiver call completed through the value constructor"
            )
        });
        CompletedExpression::Value(receiver_call_expression(
            (receiver_expression, receiver_access),
            method_path,
            evaluation,
            returns,
            args,
            authored_marker_span,
            call_span,
            private_failure_candidate,
            authored_handling,
            expression_builder,
        )?)
    };
    // The reserved slot publishes only after every fallible completion step has succeeded.
    if let Some(ReservedGenericRequest { ticket, request }) = publication {
        context.publish_pending_generic_request(ticket, request)?;
    }
    Ok(completed)
}

/// Builds one completed receiver method call from its resolved callee and completed arguments.
///
/// WHAT: a plain call keeps the receiver as the method's receiver. A `!` call places the receiver
///       in implicit slot zero, shifts each authored argument one slot and replays the authored
///       handling exactly as the completed typed-method path does.
/// WHY: concrete and generic receiver calls share this tail, so both produce the same expression.
#[allow(
    clippy::too_many_arguments,
    reason = "each resolved call fact is a separate argument so the constructor stays flat"
)]
fn receiver_call_expression(
    (receiver_expression, receiver_access): (OwnedExpr, CallAccessMode),
    method_path: PathId,
    evaluation: CallableEvaluation,
    returns: &CallableReturnShape,
    args: Vec<CallArgument<OwnedExpr>>,
    authored_marker_span: Option<SourceSpan>,
    call_span: Option<SourceSpan>,
    private_failure_candidate: Option<PathId>,
    authored_handling: DeferredCallHandling,
    expression_builder: &mut AstExpressionBuilder,
) -> Result<OwnedExpr, ExpressionParseError> {
    let result_type_ids = returns.success().to_vec();
    let Some(error_return_type_id) = returns.error() else {
        // Every receiver call here was resolved at its site without a `!`, so the success types are
        // the declared ones and the plain method call is the completed shape.
        let expression = expression_builder.method_call_with_typed_arguments(
            (receiver_expression, receiver_access),
            method_path,
            evaluation,
            args,
            result_type_ids,
            call_span,
        )?;
        return Ok(match private_failure_candidate {
            Some(candidate) => {
                expression_builder.with_private_call_failure_candidate(expression, candidate)?
            }
            None => expression,
        });
    };

    // The handled carrier keeps the receiver in implicit slot zero and shifts every authored
    // argument by one declaration-order slot, exactly as the completed typed-method path does.
    let receiver_span = expression_builder.view_owned(receiver_expression)?.span();
    let receiver_argument =
        CallArgument::positional(receiver_expression, receiver_access, receiver_span)
            .with_marker_span(authored_marker_span);

    let call = HandledFallibleCall {
        name: method_path,
        args: fallible_method_arguments(receiver_argument, args)?,
        result_type_ids,
        call_span,
    };
    match authored_handling {
        // A resumed call keeps the ordinary unhandled-typed-producer shape: whole-expression catch
        // completion owns the delivery decision, exactly as the completed call path leaves it.
        DeferredCallHandling::Unhandled => {
            let expression = expression_builder
                .handled_fallible_function_call_with_typed_arguments(
                    call.name,
                    call.args,
                    call.result_type_ids,
                    error_return_type_id,
                    FallibleExpressionHandling::Recover,
                    call.call_span,
                )?;
            Ok(expression_builder.with_typed_error_producer(
                expression,
                error_return_type_id,
                None,
            )?)
        }
        // Replay the authored `!` through the same constructor the completed call path uses; the
        // retention site already validated the callee's error slot against the authored boundary.
        DeferredCallHandling::Propagate { span } => call.into_expression(
            FallibleHandling::Propagate,
            span.or(call_span),
            error_return_type_id,
            expression_builder,
        ),
    }
}
