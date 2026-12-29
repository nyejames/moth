//! Numeric-origin linking for retained generic signatures.
//!
//! Link argument origins through the callable's declared signature. A pending
//! argument contributes no type: only an independently determined slot can
//! supply its missing success type or nominal application. Numeric parameters
//! keep their origin open until the surrounding expression has been linked.

use crate::compiler_frontend::ast::expressions::call_argument::ParameterSlot;
use crate::compiler_frontend::ast::expressions::call_arguments::expected_type_for_resolved_parameter;
use crate::compiler_frontend::ast::expressions::call_validation::{
    ExpectedParameterType, ParameterExpectation,
};
use crate::compiler_frontend::ast::expressions::error::ExpressionParseError;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExpressionOperationView,
};
use crate::compiler_frontend::ast::generic_functions::GenericFunctionTemplate;
use crate::compiler_frontend::ast::generic_functions::calls::{
    GenericBindingEvidenceLocations, GenericCallExpectedContext, receiving_payload,
};
use crate::compiler_frontend::ast::generic_functions::diagnostics::cannot_infer_generic_function_arguments;
use crate::compiler_frontend::ast::module_ast::scope_context::ScopeContext;
use crate::compiler_frontend::ast::numeric_construction::{
    DeferredCallArgument, DeferredGenericCall, NumericClassId, NumericConstructionState,
    ReceiverWitness, item_is_literal_recipe_shape,
};
use crate::compiler_frontend::ast::numeric_known_shape::{
    KnownShape, KnownShapeBinding, KnownShapeBindingRange, KnownShapeId, declared_projection,
    exact_shape_type, register_shape_witness, register_symbolic_literal_shape_witness,
    union_signature_shape_classes,
};
use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::ValueReceiverContext;
use crate::compiler_frontend::datatypes::definitions::TypeDefinition;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::generic_bindings::GenericTypeBindings;
use crate::compiler_frontend::datatypes::ids::{GenericParameterId, TypeId};
use crate::compiler_frontend::instrumentation::ast_counters::{AstCounter, increment_ast_counter};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathInternerFork;
use crate::compiler_frontend::symbols::string_interning::StringId;
use crate::compiler_frontend::type_coercion::parse_context::ExpectedType;
use rustc_hash::{FxHashMap, FxHashSet};

/// Borrowed inputs for linking one retained generic call's numeric signature.
///
/// WHAT: the template, the call's retained and ready arguments, the caller's immediate-result
///       evidence, and the interners needed to build symbolic shapes and diagnostics. Retained raw
///       arguments record any symbolic literal destination this call establishes.
/// WHY: one input bundle keeps the link entry point from growing a long positional list.
pub(crate) struct GenericNumericSignatureInput<'a, 'b> {
    pub(crate) template: &'a GenericFunctionTemplate,
    pub(crate) arguments: &'a mut [DeferredCallArgument],
    pub(crate) expectations: &'a mut [ParameterExpectation],
    pub(crate) expected_context: GenericCallExpectedContext<'a>,
    pub(crate) context: &'a ScopeContext,
    pub(crate) type_interner: &'a mut AstTypeInterner<'b>,
    pub(crate) expression_builder: &'a AstExpressionBuilder,
    pub(crate) path_fork: &'a PathInternerFork,
    pub(crate) call_span: Option<SourceSpan>,
    /// Forward producers registered while this call's own argument text parsed. Only these pending
    /// producers take the immediate result's receiver, so an earlier binding's producers in the same
    /// numeric class never do.
    pub(crate) owned_producers: std::ops::Range<usize>,
    /// Known receiver shape of a method call. It binds the template's hidden receiver
    /// (`parameters[0]`) before authored arguments, which route with a slot offset of 1.
    /// `None` for free calls.
    pub(crate) known_receiver_shape: Option<KnownShapeId>,
}

/// The error return of one retained generic call.
///
/// WHAT: `Concrete` names an error type fixed by the signature alone. `Retained` names a shape
///       whose numeric leaves stay open until completion materialises the error type.
/// WHY: a numeric origin must never choose the error role at parse time, or freeze a class shared
///      with a success result or named origin. Only completion may materialise a retained error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GenericErrorReturn {
    Concrete(TypeId),
    Retained(KnownShapeId),
}

/// An existing error link (or no declaration), or a new node owned by this wait.
enum PendingErrorReturn {
    Linked(Option<GenericErrorReturn>),
    Waiting(KnownShapeId),
}

/// The symbolic signature of one retained generic call.
///
/// WHAT: one result shape per success return, plus the error return when the signature declares one.
/// WHY: result shapes keep numeric origins open until body completion resolves them.
pub(crate) struct GenericNumericSignature {
    pub(crate) result_shapes: Vec<KnownShapeId>,
    pub(crate) error_return: Option<GenericErrorReturn>,
    pub(super) waiting: Option<Box<super::waiting::WaitingArgument>>,
    pub(super) has_waiting_arguments: bool,
}

impl GenericNumericSignature {
    fn pending(
        missing: Vec<StringId>,
        blocking_argument: Option<usize>,
        owned_producers: std::ops::Range<usize>,
        has_waiting_arguments: bool,
        pending_error: PendingErrorReturn,
    ) -> Self {
        let (error_return, error_shape) = match pending_error {
            PendingErrorReturn::Linked(error_return) => (error_return, None),
            PendingErrorReturn::Waiting(shape) => {
                (Some(GenericErrorReturn::Retained(shape)), Some(shape))
            }
        };
        Self {
            result_shapes: Vec::new(),
            error_return,
            has_waiting_arguments,
            waiting: Some(Box::new(super::waiting::WaitingArgument {
                missing,
                blocking_argument,
                owned_producers,
                error_shape,
            })),
        }
    }
}

/// Link a retained generic call's numeric origins to its declared signature.
///
/// WHAT: binds the template's generic parameters from argument evidence (type evidence from ready
///       arguments, shape evidence from retained origins), reconciles shapes with concrete
///       receivers, applies immediate-result evidence (a shape-bound parameter takes the expected
///       type as a receiving witness, a free parameter takes it as its type), then builds the
///       symbolic result shapes and the error return.
///       A known method receiver binds the hidden `parameters[0]` before authored arguments.
/// WHY: numeric completion needs each result's shape before body completion, but must never
///      default a numeric class at parse time.
/// MUST NOT: be called while another `numeric_state` borrow is held; it takes `numeric_state_mut`.
pub(crate) fn link_generic_numeric_signature(
    input: GenericNumericSignatureInput<'_, '_>,
) -> Result<GenericNumericSignature, ExpressionParseError> {
    let signature = link_one(GenericNumericSignatureInput {
        arguments: &mut *input.arguments,
        expectations: &mut *input.expectations,
        type_interner: &mut *input.type_interner,
        ..input
    })?;
    if signature.has_waiting_arguments && signature.waiting.is_none() {
        super::waiting::resume_arguments(
            input.arguments,
            input.expectations,
            input.context,
            input.type_interner,
            input.expression_builder,
            input.path_fork,
        )?;
    }
    Ok(signature)
}

/// Link one node without walking its descendants. Each waiting node re-enters
/// here once, and only after its parent has supplied a success requirement.
pub(super) fn link_one(
    input: GenericNumericSignatureInput<'_, '_>,
) -> Result<GenericNumericSignature, ExpressionParseError> {
    increment_ast_counter(AstCounter::GenericSignatureLinks);
    let GenericNumericSignatureInput {
        template,
        arguments,
        expectations,
        expected_context,
        context,
        type_interner,
        expression_builder,
        path_fork,
        call_span,
        owned_producers,
        known_receiver_shape,
    } = input;

    let environment = type_interner.environment_mut_for_derived_types();
    let mut state = context.numeric_state_mut();
    let parameters = environment
        .generic_parameters(template.generic_parameter_list_id)
        .map(|list| {
            list.parameters
                .iter()
                .map(|parameter| (parameter.id, parameter.name))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let receiver_slot_offset = usize::from(known_receiver_shape.is_some());

    let mut linker = NumericSignatureLinker {
        environment,
        state: &mut state,
        parameters,
        type_bindings: GenericTypeBindings::new(),
        shape_bindings: FxHashMap::default(),
        symbolic_peer_witnesses: FxHashMap::default(),
        call_span,
    };

    let has_waiting_arguments = arguments.iter().any(|argument| matches!(argument,
        DeferredCallArgument::Retained {shape,expression} if shape.origin_shape.is_none() && super::waiting::waiting_call(&expression.items).is_some()));
    let mut evidence = GenericBindingEvidenceLocations::new();

    if let Some(receiver_shape) = known_receiver_shape {
        // The receiver is the template's first declared parameter, so it takes no offset.
        let declared = declared_parameter_type(template, ParameterSlot::new(0), 0)?;
        linker.bind_shape(declared, receiver_shape)?;
        if has_waiting_arguments {
            evidence
                .record_first_bindings(linker.type_bindings.parameters_bound_since(0), call_span);
        }
    }
    for argument in &*arguments {
        match argument {
            DeferredCallArgument::Ready(call) => {
                // An argument with no declared slot carries no generic evidence; ordinary
                // validation reports any routing problem.
                let Some(slot) = call.parameter_slot else {
                    continue;
                };
                let declared = declared_parameter_type(template, slot, receiver_slot_offset)?;
                let view = expression_builder.view(call.value)?;
                if matches!(view.operation(), ExpressionOperationView::Closure(_)) {
                    continue;
                }
                let type_id = view.require_single(ValueReceiverContext::FunctionArgument)?;
                if has_waiting_arguments {
                    evidence.collect(
                        template,
                        &mut linker.type_bindings,
                        linker.environment,
                        path_fork,
                        (declared, type_id),
                        call.span,
                    )?;
                } else {
                    linker.bind_type(declared, type_id);
                }
            }
            DeferredCallArgument::Retained { shape, .. }
            | DeferredCallArgument::Forward { shape, .. } => {
                let (Some(slot), Some(origin)) = (shape.parameter_slot, shape.origin_shape) else {
                    continue;
                };
                let declared = declared_parameter_type(template, slot, receiver_slot_offset)?;
                if has_waiting_arguments
                    && let Some(actual) =
                        crate::compiler_frontend::ast::numeric_known_shape::exact_shape_type(
                            linker.state,
                            linker.environment,
                            origin,
                        )?
                {
                    evidence.collect(
                        template,
                        &mut linker.type_bindings,
                        linker.environment,
                        path_fork,
                        (declared, actual),
                        shape.value_span,
                    )?;
                } else {
                    let before = linker.type_bindings.binding_count();
                    linker.bind_shape(declared, origin)?;
                    if has_waiting_arguments {
                        evidence.record_first_bindings(
                            linker.type_bindings.parameters_bound_since(before),
                            shape.value_span,
                        );
                    }
                }
            }
        }
    }
    // A Never template declares no success or error channel; its arguments infer from their own
    // values and evidence only, so no expected-result context or result envelope exists.
    let (returns, error_slot): (&[TypeId], Option<TypeId>) =
        match &template.signature.return_contract {
            crate::compiler_frontend::datatypes::FunctionReturnContract::Returns(shape) => {
                (shape.success(), shape.error())
            }
            crate::compiler_frontend::datatypes::FunctionReturnContract::Never => (&[], None),
        };
    if matches!(
        expected_context,
        GenericCallExpectedContext::WaitingArgument
    ) && let [success] = returns
        && linker.environment.contains_generic_parameter(*success)
    {
        let missing = linker.unbound_parameter_names();
        if !missing.is_empty() {
            // An enclosing declaration may supply the missing type. Do not add
            // receiver witnesses, synthesize a shape or publish a request yet.
            return Ok(GenericNumericSignature::pending(
                missing,
                linker.first_blocking_argument(template, arguments, receiver_slot_offset)?,
                owned_producers,
                has_waiting_arguments,
                linker.pending_error_return(error_slot)?,
            ));
        }
    }
    linker.reconcile_witnesses();
    let expected_bindings = match expected_context {
        GenericCallExpectedContext::ImmediateResult(expected) => {
            let before = linker.type_bindings.binding_count();
            let bindings = linker.apply_expected_results(returns, expected, &owned_producers)?;
            if has_waiting_arguments {
                evidence.record_first_bindings(
                    linker.type_bindings.parameters_bound_since(before),
                    call_span,
                );
            }
            bindings
        }
        GenericCallExpectedContext::WaitingArgument
        | GenericCallExpectedContext::WaitingField(_)
        | GenericCallExpectedContext::WaitingElement(_)
        | GenericCallExpectedContext::ArgumentResult(_)
        | GenericCallExpectedContext::None => GenericTypeBindings::new(),
    };
    if context.generic_template_validation {
        linker.apply_symbolic_shape_receivers(&expected_bindings);
        let actual_bindings = &linker.type_bindings;
        apply_symbolic_literal_receivers(
            linker.state,
            linker.environment,
            template,
            arguments,
            receiver_slot_offset,
            |parameter| {
                actual_bindings
                    .get(parameter)
                    .or_else(|| expected_bindings.get(parameter))
            },
            call_span,
        )?;
    }

    let missing = linker.unbound_parameter_names();
    if !missing.is_empty() {
        if has_waiting_arguments
            && let Some(index) =
                linker.first_blocking_argument(template, arguments, receiver_slot_offset)?
        {
            let call = super::waiting::waiting_argument_call(&arguments[index])
                .expect("the selected blocker is a waiting argument");
            return Err(super::waiting::missing_call(
                call,
                linker.environment,
                path_fork,
            ));
        }
        return Err(cannot_infer_generic_function_arguments(
            path_fork.component(template.function_path),
            missing,
            call_span,
        )
        .into());
    }

    if has_waiting_arguments
        && let GenericCallExpectedContext::ImmediateResult(expected) = expected_context
        && returns.len() == expected.len()
    {
        for (&declared, &receiver) in returns.iter().zip(expected) {
            if linker.environment.contains_generic_parameter(declared) {
                let actual = linker.result_evidence_payload(declared, receiver)?;
                evidence.collect(
                    template,
                    &mut linker.type_bindings,
                    linker.environment,
                    path_fork,
                    (declared, actual),
                    call_span,
                )?;
            }
        }
    }
    linker.complete_type_parameter_shapes()?;
    if has_waiting_arguments {
        for (index, argument) in arguments.iter_mut().enumerate() {
            let Some((slot, call, _)) = super::waiting::dependent(argument) else {
                continue;
            };
            let Some(slot) = slot else {
                return Err(super::waiting::missing_call(
                    call,
                    linker.environment,
                    path_fork,
                ));
            };
            let declared = declared_parameter_type(template, slot, receiver_slot_offset)?;
            let shape = linker.envelope(declared)?;
            let Some(receiver) =
                crate::compiler_frontend::ast::numeric_known_shape::exact_shape_type(
                    linker.state,
                    linker.environment,
                    shape,
                )?
            else {
                // A sibling origin can be bound but still open. Let an enclosing
                // success requirement supply its concrete witness before this
                // child wakes. Absence of evidence is still blamed on the child.
                if matches!(
                    expected_context,
                    GenericCallExpectedContext::WaitingArgument
                ) {
                    return Ok(GenericNumericSignature::pending(
                        Vec::new(),
                        Some(index),
                        owned_producers,
                        true,
                        linker.pending_error_return(error_slot)?,
                    ));
                }
                return Err(super::waiting::missing_call(
                    call,
                    linker.environment,
                    path_fork,
                ));
            };
            // Once a slot supplies the destination it is not an independent
            // inference input. Ordinary final validation still checks the actual
            // result, including a present value in an optional parameter.
            expectations[slot.index()].expected_type = ExpectedParameterType::Known(receiver);
        }
    }

    let result_shapes = returns
        .iter()
        .map(|declared| linker.envelope(*declared))
        .collect::<Result<Vec<_>, _>>()?;
    let error_return = if let Some(error) = error_slot
        && !linker.environment.contains_generic_parameter(error)
    {
        Some(GenericErrorReturn::Concrete(error))
    } else {
        linker.error_return(error_slot)?
    };

    Ok(GenericNumericSignature {
        result_shapes,
        error_return,
        waiting: None,
        has_waiting_arguments,
    })
}

/// Route symbolic receivers through the declared results of an already linked call.
///
/// Multi-bind targets and late fields can reach existing argument origins and raw recipes.
/// They do not solve unbound parameters or replace independently established argument evidence.
pub(crate) fn apply_linked_symbolic_literal_receivers(
    call: &mut DeferredGenericCall,
    expected_slots: &[Option<TypeId>],
    context: &ScopeContext,
    environment: &TypeEnvironment,
) -> Result<(), ExpressionParseError> {
    let Some(returns) = call.template.signature.return_contract.ordinary() else {
        return Ok(());
    };
    let results = returns.success();
    if call.waiting.is_some() || results.len() != expected_slots.len() {
        return Ok(());
    }

    // Linking applied argument evidence first. A late result receiver can only reach
    // still-open origins through the result envelopes already linked from the signature.
    let mut state = context.numeric_state_mut();
    for (&shape, &receiver) in call.result_shapes.iter().zip(expected_slots) {
        if let Some(receiver) = receiver {
            register_symbolic_literal_shape_witness(
                &mut state,
                environment,
                shape,
                receiver,
                call.call_span,
            );
        }
    }
    let bindings = project_result_receivers(
        environment,
        results
            .iter()
            .copied()
            .zip(expected_slots)
            .filter_map(|(declared, receiver)| receiver.map(|receiver| (declared, receiver))),
        &GenericTypeBindings::new(),
    );
    if !bindings
        .replacement_map()
        .values()
        .any(|&receiver| environment.numeric_parameter_family(receiver).is_some())
    {
        return Ok(());
    }
    apply_symbolic_literal_receivers(
        &mut state,
        environment,
        &call.template,
        &mut call.arguments,
        0,
        |parameter| bindings.get(parameter),
        call.call_span,
    )
}

fn project_result_receivers(
    environment: &TypeEnvironment,
    pairs: impl Iterator<Item = (TypeId, TypeId)>,
    argument_bindings: &GenericTypeBindings,
) -> GenericTypeBindings {
    let mut projected = GenericTypeBindings::new();
    for (declared, receiver) in pairs {
        if !environment.contains_generic_parameter(declared) {
            continue;
        }
        let receiver = receiving_payload(declared, receiver, environment, argument_bindings);
        // Ordinary validation reports shape mismatches and conflicting exact results.
        let _ = environment.try_collect_type_parameter_bindings_typeid(
            declared,
            receiver,
            &mut projected,
        );
    }
    projected
}

/// Mutable linking state for one call.
///
/// WHAT: the borrowed type environment and numeric state, the parameter list in declaration
///       order, the type and shape evidence gathered so far, and the call span for witnesses.
/// WHY: declaration-order parameters keep witness registration and diagnostics deterministic.
struct NumericSignatureLinker<'a> {
    environment: &'a mut TypeEnvironment,
    state: &'a mut NumericConstructionState,
    parameters: Vec<(GenericParameterId, StringId)>,
    type_bindings: GenericTypeBindings,
    shape_bindings: FxHashMap<GenericParameterId, KnownShapeId>,
    symbolic_peer_witnesses: FxHashMap<NumericClassId, ReceiverWitness>,
    call_span: Option<SourceSpan>,
}

impl NumericSignatureLinker<'_> {
    fn is_bound(&self, parameter: GenericParameterId) -> bool {
        self.shape_bindings.contains_key(&parameter) || self.type_bindings.get(parameter).is_some()
    }

    /// Preserve independent error evidence. Otherwise the declared error owns
    /// one opaque shape that only this call's successful wakeup can resolve.
    fn pending_error_return(
        &mut self,
        slot: Option<TypeId>,
    ) -> Result<PendingErrorReturn, ExpressionParseError> {
        let Some(declared) = slot else {
            return Ok(PendingErrorReturn::Linked(None));
        };
        if let Some(parameter) = self.environment.bare_generic_parameter(declared) {
            if self.shape_bindings.contains_key(&parameter) {
                return self.error_return(slot).map(PendingErrorReturn::Linked);
            }
            if let Some(type_id) = self.type_bindings.get(parameter) {
                return Ok(PendingErrorReturn::Linked(Some(
                    GenericErrorReturn::Concrete(type_id),
                )));
            }
        } else {
            let mut generic = false;
            let missing = self
                .environment
                .any_generic_parameter(declared, &mut |parameter| {
                    generic = true;
                    !self.is_bound(parameter)
                });
            if !generic {
                return Ok(PendingErrorReturn::Linked(Some(
                    GenericErrorReturn::Concrete(declared),
                )));
            }
            if !missing {
                self.complete_type_parameter_shapes()?;
                return self.error_return(slot).map(PendingErrorReturn::Linked);
            }
        }
        Ok(PendingErrorReturn::Waiting(
            self.state.intern_shape(KnownShape::WaitingError)?,
        ))
    }
    fn unbound_parameter_names(&self) -> Vec<StringId> {
        self.parameters
            .iter()
            .filter(|(parameter, _)| !self.is_bound(*parameter))
            .map(|(_, name)| *name)
            .collect()
    }

    /// Find the first authored producer whose receiving slot still needs an unbound parameter.
    /// A solved slot is not the cause of a different slot's missing evidence.
    fn first_blocking_argument(
        &self,
        template: &GenericFunctionTemplate,
        arguments: &[DeferredCallArgument],
        receiver_slot_offset: usize,
    ) -> Result<Option<usize>, ExpressionParseError> {
        for (index, argument) in arguments.iter().enumerate() {
            let DeferredCallArgument::Retained { shape, .. } = argument else {
                continue;
            };
            let Some(slot) = shape.parameter_slot else {
                continue;
            };
            if super::waiting::waiting_argument_call(argument).is_none() {
                continue;
            }
            let declared = declared_parameter_type(template, slot, receiver_slot_offset)?;
            if self
                .environment
                .any_generic_parameter(declared, &mut |parameter| {
                    increment_ast_counter(AstCounter::GenericWaitingBlockerParameterVisits);
                    !self.is_bound(parameter)
                })
            {
                return Ok(Some(index));
            }
        }
        Ok(None)
    }

    /// Bind type evidence from a completed argument.
    ///
    /// A structural mismatch or binding conflict is not reported here; completion's ordinary
    /// argument validation reports it against the bound signature.
    fn bind_type(&mut self, declared: TypeId, actual: TypeId) {
        if !self.environment.contains_generic_parameter(declared) {
            return;
        }
        // Aligned receiver methods can share canonical parameters with the caller.
        // An exact argument remains evidence even when substitution is the identity.
        let _ = self.environment.try_collect_type_parameter_bindings_typeid(
            declared,
            actual,
            &mut self.type_bindings,
        );
    }

    /// Whether this origin's value fills one declared optional layer inside `bind_shape`.
    ///
    /// WHAT: numeric, collection, map and declared-substitution origins are present shape binders
    ///       whose one declared optional layer is peeled here. An `Optional` origin consumes its
    ///       own layer through recursion. A concrete origin wraps through the shared type collector.
    /// WHY: each present value fills exactly one declared optional layer per structural position.
    ///      Peeling a concrete origin here would wrap the same value a second time in the collector.
    fn peels_declared_option(&self, shape: KnownShapeId) -> bool {
        match self.state.shape(shape) {
            KnownShape::Concrete { .. }
            | KnownShape::Optional { .. }
            | KnownShape::WaitingError => false,
            KnownShape::Numeric(_)
            | KnownShape::Collection { .. }
            | KnownShape::Map { .. }
            | KnownShape::DeclaredSubstitution { .. } => true,
        }
    }

    /// Bind shape evidence from a retained or forwarded argument's numeric origin.
    ///
    /// WHAT: a numeric, collection, map or declared-substitution origin fills one declared
    ///       optional layer, so that layer is peeled once before matching. A bare parameter
    ///       receives the shape itself, so its numeric class stays open. A concrete shape binds
    ///       through the shared type walk, which wraps it once. An optional origin matches its own
    ///       layer through recursion.
    /// WHY: `T?` accepts a present `T` by contextual wrapping, so the parameter must read the
    ///      origin's own class rather than an optional layer the origin does not carry.
    fn bind_shape(
        &mut self,
        declared: TypeId,
        shape: KnownShapeId,
    ) -> Result<(), ExpressionParseError> {
        if !self.environment.contains_generic_parameter(declared) {
            return Ok(());
        }
        let declared = self.peeled_declared(declared, shape);
        self.bind_shape_layer(declared, shape)
    }

    /// Peel the declared optional layer that a present origin shape fills.
    ///
    /// WHY: each present origin value fills one declared optional layer, so it is peeled once here
    ///      and shared by shape binding.
    fn peeled_declared(&self, declared: TypeId, shape: KnownShapeId) -> TypeId {
        match self.environment.option_inner_type(declared) {
            Some(inner) if self.peels_declared_option(shape) => inner,
            _ => declared,
        }
    }

    /// Bind shape evidence against one declared layer that has already been peeled.
    ///
    /// WHY: a peeled layer is never peeled again for the same origin layer. An optional origin's
    ///      inner shape binds through its own recursion, so each declared optional layer is filled
    ///      by exactly one origin layer.
    fn bind_shape_layer(
        &mut self,
        declared: TypeId,
        shape: KnownShapeId,
    ) -> Result<(), ExpressionParseError> {
        if let Some(parameter) = self.environment.bare_generic_parameter(declared) {
            self.bind_shape_parameter(parameter, shape);
            return Ok(());
        }
        match self.state.shape(shape) {
            KnownShape::Concrete { type_id, .. } => self.bind_type(declared, type_id),
            // Neither an open numeric leaf nor a waiting error supplies structure.
            KnownShape::Numeric(_) | KnownShape::WaitingError => {}
            KnownShape::Optional { inner } => {
                if let Some(inner_declared) = self.environment.option_inner_type(declared) {
                    self.bind_shape(inner_declared, inner)?;
                }
            }
            KnownShape::Collection {
                element,
                fixed_capacity,
            } => {
                if let Some(collection) = self
                    .environment
                    .collection_shape(declared)
                    .filter(|collection| collection.fixed_capacity == fixed_capacity)
                {
                    self.bind_shape(collection.element_type, element)?;
                }
            }
            KnownShape::Map { key, value } => {
                if let Some(map) = self.environment.map_shape(declared) {
                    self.bind_shape(map.key_type, key)?;
                    self.bind_shape(map.value_type, value)?;
                }
            }
            KnownShape::DeclaredSubstitution {
                declared_type_id,
                bindings,
            } => {
                self.bind_declared_substitution(declared, declared_type_id, bindings)?;
            }
        }
        Ok(())
    }

    /// Bind the parameters a declared envelope mentions from a declared-substitution origin.
    ///
    /// WHAT: an identical declaration pairs each mentioned parameter with its stored edge. A
    ///       different declaration projects its parameters onto the origin's declared type, then
    ///       builds each projected binding's shape from the origin's edges.
    /// WHY: the origin keeps its numeric classes open through its declaration, so binding must
    ///      follow that declaration and never read the origin's parameter identities as concrete.
    fn bind_declared_substitution(
        &mut self,
        declared: TypeId,
        origin_declared: TypeId,
        origin: KnownShapeBindingRange,
    ) -> Result<(), ExpressionParseError> {
        let mut mentioned = Vec::new();
        self.environment
            .collect_generic_parameters(declared, &mut mentioned);
        if declared == origin_declared {
            for parameter in mentioned {
                if let Some(shape) = self.state.declared_binding_shape(origin, parameter) {
                    self.bind_shape_parameter(parameter, shape);
                }
            }
            return Ok(());
        }
        let Some(projected) = declared_projection(&*self.environment, declared, origin_declared)
        else {
            return Ok(());
        };
        for parameter in mentioned {
            let Some(bound) = projected.get(parameter) else {
                continue;
            };
            let shape = envelope_shape(
                &mut *self.state,
                &mut *self.environment,
                bound,
                ParameterShapes::Range(origin),
                self.call_span,
            )?;
            self.bind_shape_parameter(parameter, shape);
        }
        Ok(())
    }

    /// Record an exact argument type or join an open origin with the first one.
    ///
    /// A refused join leaves the pair separate; completion coercion reports it against each side.
    fn bind_shape_parameter(&mut self, parameter: GenericParameterId, shape: KnownShapeId) {
        if let KnownShape::Concrete { type_id, .. } = self.state.shape(shape) {
            if type_id != self.environment.builtins().none {
                let _ = self.type_bindings.insert_consistent(parameter, type_id);
            }
            return;
        }
        match self.shape_bindings.get(&parameter).copied() {
            None => {
                self.shape_bindings.insert(parameter, shape);
            }
            Some(existing) => {
                union_signature_shape_classes(
                    self.state,
                    self.environment,
                    existing,
                    shape,
                    &mut self.symbolic_peer_witnesses,
                );
            }
        }
    }

    /// Register each shape-bound parameter's concrete receiver witness, in declaration order.
    fn reconcile_witnesses(&mut self) {
        for &(parameter, _) in &self.parameters {
            let (Some(shape), Some(type_id)) = (
                self.shape_bindings.get(&parameter).copied(),
                self.type_bindings.get(parameter),
            ) else {
                continue;
            };
            register_shape_witness(
                &mut *self.state,
                &*self.environment,
                shape,
                type_id,
                self.call_span,
            );
        }
    }

    /// Use the exact origin for contextual wrapping before checking repeated result evidence.
    ///
    /// A bare parameter's optional destination is not evidence for an optional instance if
    /// the argument or hidden receiver shape already supplies its exact payload. Shapes can
    /// acquire a concrete witness without adding a type binding to the map.
    fn result_evidence_payload(
        &mut self,
        declared: TypeId,
        receiver: TypeId,
    ) -> Result<TypeId, ExpressionParseError> {
        let actual = receiving_payload(declared, receiver, self.environment, &self.type_bindings);
        if actual == receiver
            && let Some(payload) = self.environment.option_inner_type(receiver)
            && let Some(parameter) = self.environment.bare_generic_parameter(declared)
            && self.type_bindings.get(parameter).is_none()
            && let Some(&shape) = self.shape_bindings.get(&parameter)
            && exact_shape_type(self.state, self.environment, shape)? == Some(payload)
        {
            return Ok(payload);
        }
        Ok(actual)
    }

    /// Apply the caller's immediate-result evidence to the call's parameters.
    ///
    /// WHAT: stages expected types against the success signature. An open numeric origin may take
    ///       a concrete witness or an immediate symbolic literal destination. A free parameter
    ///       takes the expected type. Independent argument evidence stays authoritative.
    /// WHY: a numeric origin must resolve to the caller's expected type rather than to a family
    ///      default, while an argument's own type evidence stays authoritative.
    fn apply_expected_results(
        &mut self,
        returns: &[TypeId],
        expected: &[TypeId],
        owned_producers: &std::ops::Range<usize>,
    ) -> Result<GenericTypeBindings, ExpressionParseError> {
        if returns.len() != expected.len() {
            return Ok(GenericTypeBindings::new());
        }
        let expected_bindings = project_result_receivers(
            self.environment,
            returns.iter().copied().zip(expected.iter().copied()),
            &self.type_bindings,
        );
        for &(parameter, _) in &self.parameters {
            let Some(expected_type) = expected_bindings.get(parameter) else {
                continue;
            };
            match (
                self.shape_bindings.get(&parameter).copied(),
                self.type_bindings.get(parameter),
            ) {
                // Argument type evidence is complete; ordinary validation checks the expectation.
                (_, Some(_)) => {}
                (Some(shape), None) => {
                    register_shape_witness(
                        &mut *self.state,
                        &*self.environment,
                        shape,
                        expected_type,
                        self.call_span,
                    );
                    // The immediate result solves this parameter, so its pending forward leaves take
                    // that solution as their literal receiver; later class witnesses never do.
                    set_forward_destinations(
                        &mut *self.state,
                        &*self.environment,
                        shape,
                        expected_type,
                        owned_producers,
                    );
                }
                (None, None) => {
                    self.type_bindings
                        .insert_consistent(parameter, expected_type)
                        .map_err(|_| {
                            infrastructure(
                                "expected generic result conflicted with an unbound parameter",
                            )
                        })?;
                }
            }
        }
        Ok(expected_bindings)
    }

    /// Only after the exact witnesses have been registered may a symbolic receiver
    /// supply a still-open literal's type. A parameter can stand for a whole envelope.
    fn apply_symbolic_shape_receivers(&mut self, expected_bindings: &GenericTypeBindings) {
        // A later sibling may join the candidate leaf to a bound or forward origin.
        // Check the final class before allowing either peer or result evidence to type it.
        for (class, witness) in std::mem::take(&mut self.symbolic_peer_witnesses) {
            self.state.register_symbolic_peer_receiver(class, witness);
        }
        for &(parameter, _) in &self.parameters {
            let Some(shape) = self.shape_bindings.get(&parameter).copied() else {
                continue;
            };
            if let Some(receiver) = self
                .type_bindings
                .get(parameter)
                .or_else(|| expected_bindings.get(parameter))
            {
                register_symbolic_literal_shape_witness(
                    self.state,
                    self.environment,
                    shape,
                    receiver,
                    self.call_span,
                );
            }
        }
    }

    /// Give each type-bound parameter a concrete shape, so envelopes read every parameter alike.
    fn complete_type_parameter_shapes(&mut self) -> Result<(), ExpressionParseError> {
        for &(parameter, _) in &self.parameters {
            if self.shape_bindings.contains_key(&parameter) {
                continue;
            }
            let Some(type_id) = self.type_bindings.get(parameter) else {
                continue;
            };
            let shape = self.state.intern_shape(KnownShape::Concrete {
                type_id,
                span: self.call_span,
            })?;
            self.shape_bindings.insert(parameter, shape);
        }
        Ok(())
    }

    /// Build the symbolic shape of one declared success return from the call's parameter shapes.
    fn envelope(&mut self, declared: TypeId) -> Result<KnownShapeId, ExpressionParseError> {
        envelope_shape(
            &mut *self.state,
            &mut *self.environment,
            declared,
            ParameterShapes::Map(&self.shape_bindings),
            self.call_span,
        )
    }

    /// Build the error return from the declared error type.
    ///
    /// WHAT: a concrete envelope is the error type itself. Any envelope with a numeric or forward
    ///       leaf stays a retained shape, to be verified against the completed call.
    /// WHY: a numeric origin must never choose the error role at parse time.
    fn error_return(
        &mut self,
        declared: Option<TypeId>,
    ) -> Result<Option<GenericErrorReturn>, ExpressionParseError> {
        let Some(declared) = declared else {
            return Ok(None);
        };
        let shape = self.envelope(declared)?;
        Ok(Some(match self.state.shape(shape) {
            KnownShape::Concrete { type_id, .. } => GenericErrorReturn::Concrete(type_id),
            _ => GenericErrorReturn::Retained(shape),
        }))
    }
}

/// Forward exact symbolic evidence to this call's own raw arguments.
///
/// A nested call is not itself a raw recipe. Repeated signature slots can still
/// share an existing unpinned numeric origin with the receiving literal.
fn apply_symbolic_literal_receivers(
    state: &mut NumericConstructionState,
    environment: &TypeEnvironment,
    template: &GenericFunctionTemplate,
    arguments: &mut [DeferredCallArgument],
    receiver_slot_offset: usize,
    receiver_for_parameter: impl Fn(GenericParameterId) -> Option<TypeId>,
    call_span: Option<SourceSpan>,
) -> Result<(), ExpressionParseError> {
    for argument in arguments {
        let DeferredCallArgument::Retained { shape, expression } = argument else {
            continue;
        };
        let (Some(slot), Some(origin)) = (shape.parameter_slot, shape.origin_shape) else {
            continue;
        };
        if !matches!(state.shape(origin), KnownShape::Numeric(_)) {
            continue;
        }
        let declared = declared_parameter_type(template, slot, receiver_slot_offset)?;
        // A numeric origin supplies the present value of one optional parameter layer.
        let declared = environment.option_inner_type(declared).unwrap_or(declared);
        let Some(receiver) = environment
            .bare_generic_parameter(declared)
            .and_then(&receiver_for_parameter)
        else {
            continue;
        };
        if environment.numeric_parameter_family(receiver).is_none() {
            continue;
        }
        // A signature equality can link two existing origins even when neither
        // argument is a raw literal. This never creates an origin for a call.
        register_symbolic_literal_shape_witness(state, environment, origin, receiver, call_span);
        if matches!(expression.expected, ExpectedType::Infer)
            && expression.items.iter().all(item_is_literal_recipe_shape)
        {
            // Keep the destination on this argument even when its class also contains a forward
            // or pinned origin. The class witness is then deliberately refused.
            expression.expected = ExpectedType::NumericLiteral(receiver);
        }
    }
    Ok(())
}

/// Give an argument's own pending forward producers concrete literal destinations.
///
/// Earlier producers keep their natural result even when they share an equality root
/// with this argument. Aggregate leaves are indexed by that root before one registry scan.
pub(crate) fn set_forward_destinations(
    state: &mut NumericConstructionState,
    environment: &TypeEnvironment,
    shape: KnownShapeId,
    expected: TypeId,
    owned_producers: &std::ops::Range<usize>,
) {
    if owned_producers.is_empty() {
        return;
    }
    match state.shape(shape) {
        KnownShape::Concrete { .. } | KnownShape::WaitingError => return,
        KnownShape::Numeric(class) => {
            let present = environment.option_inner_type(expected).unwrap_or(expected);
            if let Some(destination) = forward_literal_destination(expected, present, environment) {
                let root = state.find_root(class);
                state.set_pending_forward_destinations(owned_producers, |_, producer_root| {
                    (producer_root == root).then_some(destination)
                });
            }
            return;
        }
        _ => {}
    }

    if owned_producers.len() == 1 {
        state.set_pending_forward_destinations(owned_producers, |state, producer_root| {
            walk_forward_destinations(state, environment, shape, expected, |root, destination| {
                (root == producer_root).then_some(destination)
            })
        });
        return;
    }

    let mut destinations = FxHashMap::default();
    let _ = walk_forward_destinations(state, environment, shape, expected, |root, destination| {
        destinations.entry(root).or_insert(destination);
        None
    });
    if !destinations.is_empty() {
        state.set_pending_forward_destinations(owned_producers, |_, root| {
            destinations.get(&root).copied()
        });
    }
}

fn forward_literal_destination(
    expected: TypeId,
    present: TypeId,
    environment: &TypeEnvironment,
) -> Option<TypeId> {
    // Symbolic context belongs to direct raw recipes, never to named arithmetic.
    if environment.numeric_parameter_family(present).is_some() {
        return None;
    }
    match expected_type_for_resolved_parameter(expected, environment) {
        ExpectedType::NumericLiteral(destination) => Some(destination),
        _ => None,
    }
}

/// Visit leaves in reverse structural order so each root's first destination is the last
/// eligible one in the ordinary shape walk. A repeated shape with a different receiver
/// still needs its own visit.
fn walk_forward_destinations(
    state: &mut NumericConstructionState,
    environment: &TypeEnvironment,
    shape: KnownShapeId,
    expected: TypeId,
    mut visit: impl FnMut(NumericClassId, TypeId) -> Option<TypeId>,
) -> Option<TypeId> {
    let mut pending = vec![(shape, expected)];
    let mut visited = FxHashSet::default();
    while let Some((shape, expected)) = pending.pop() {
        if !visited.insert((shape, expected)) {
            continue;
        }
        increment_ast_counter(AstCounter::NumericForwardDestinationShapePairsVisited);
        // A present structured value fills one declared optional layer, as in witness routing.
        let present = environment.option_inner_type(expected).unwrap_or(expected);
        match state.shape(shape) {
            KnownShape::Numeric(class) => {
                if let Some(destination) =
                    forward_literal_destination(expected, present, environment)
                    && let Some(found) = visit(state.find_root(class), destination)
                {
                    return Some(found);
                }
            }
            KnownShape::Collection { element, .. } => {
                if let Some(collection) = environment.collection_shape(present) {
                    pending.push((element, collection.element_type));
                }
            }
            KnownShape::Map { key, value } => {
                if let Some(map) = environment.map_shape(present) {
                    pending.push((key, map.key_type));
                    pending.push((value, map.value_type));
                }
            }
            KnownShape::Optional { inner } => {
                pending.push((inner, present));
            }
            KnownShape::DeclaredSubstitution {
                declared_type_id,
                bindings,
            } => {
                let mut expected_bindings = GenericTypeBindings::new();
                if let Ok(true) = environment.try_collect_type_parameter_bindings_typeid(
                    declared_type_id,
                    present,
                    &mut expected_bindings,
                ) {
                    for index in bindings.indices() {
                        let edge = state.declared_binding(index);
                        if let Some(bound) = expected_bindings.get(edge.parameter) {
                            pending.push((edge.shape, bound));
                        }
                    }
                }
            }
            KnownShape::Concrete { .. } | KnownShape::WaitingError => {}
        }
    }
    None
}

/// The parameter shapes an envelope reads from.
///
/// WHAT: either the call's own parameter map, or the stored edges of a declared-substitution origin.
/// WHY: one envelope builder serves both the call's signature and origin projection, so the two
///      cannot disagree about which structural positions stay open.
#[derive(Clone, Copy)]
enum ParameterShapes<'a> {
    Map(&'a FxHashMap<GenericParameterId, KnownShapeId>),
    Range(KnownShapeBindingRange),
}

impl ParameterShapes<'_> {
    fn lookup(
        self,
        state: &NumericConstructionState,
        parameter: GenericParameterId,
    ) -> Option<KnownShapeId> {
        match self {
            ParameterShapes::Map(shapes) => shapes.get(&parameter).copied(),
            ParameterShapes::Range(range) => state.declared_binding_shape(range, parameter),
        }
    }

    fn missing_binding(self) -> ExpressionParseError {
        match self {
            ParameterShapes::Map(_) => {
                infrastructure("generic result parameter has no binding after the unbound check")
            }
            ParameterShapes::Range(_) => infrastructure(
                "declared substitution is missing a binding for a parameter its type mentions",
            ),
        }
    }
}

/// Build the envelope shape of one declared type from the shapes its parameters resolve to.
///
/// WHAT: a type whose parameters all resolve concretely collapses to its concrete substitution.
///       An option, collection, or map with a numeric-dependent parameter keeps its structure.
///       Every other numeric-dependent declared type becomes one declared-substitution node over
///       its parameter edges.
/// WHY: a numeric class stays open in every position that reaches it, and no structural form is
///      chosen by a default. Fully concrete envelopes keep their exact canonical type.
fn envelope_shape(
    state: &mut NumericConstructionState,
    environment: &mut TypeEnvironment,
    declared: TypeId,
    parameters: ParameterShapes<'_>,
    span: Option<SourceSpan>,
) -> Result<KnownShapeId, ExpressionParseError> {
    if let Some(parameter) = environment.bare_generic_parameter(declared) {
        return parameters
            .lookup(&*state, parameter)
            .ok_or_else(|| parameters.missing_binding());
    }

    // Structural forms decide concreteness from their already processed children, so a nested
    // envelope is walked once rather than rescanned for generic parameters at every level.
    // Concrete children already supply the canonical constructor arguments, so neither branch
    // repeats the substitution walk.
    if let Some(inner) = environment.option_inner_type(declared) {
        let inner = envelope_shape(state, environment, inner, parameters, span)?;
        return match state.shape(inner) {
            KnownShape::Concrete { type_id, .. } => {
                let type_id = environment.intern_option(type_id);
                state.intern_shape(KnownShape::Concrete { type_id, span })
            }
            _ => state.intern_shape(KnownShape::Optional { inner }),
        };
    }
    if let Some(collection) = environment.collection_shape(declared) {
        let element = envelope_shape(
            state,
            environment,
            collection.element_type,
            parameters,
            span,
        )?;
        return match state.shape(element) {
            KnownShape::Concrete { type_id, .. } => {
                let type_id = environment.intern_collection(type_id, collection.fixed_capacity);
                state.intern_shape(KnownShape::Concrete { type_id, span })
            }
            _ => state.intern_shape(KnownShape::Collection {
                element,
                fixed_capacity: collection.fixed_capacity,
            }),
        };
    }
    if let Some(map) = environment.map_shape(declared) {
        let key = envelope_shape(state, environment, map.key_type, parameters, span)?;
        let value = envelope_shape(state, environment, map.value_type, parameters, span)?;
        return match (state.shape(key), state.shape(value)) {
            (
                KnownShape::Concrete {
                    type_id: key_type, ..
                },
                KnownShape::Concrete {
                    type_id: value_type,
                    ..
                },
            ) => {
                let type_id = environment.intern_map(key_type, value_type);
                state.intern_shape(KnownShape::Concrete { type_id, span })
            }
            _ => state.intern_shape(KnownShape::Map { key, value }),
        };
    }

    if !environment.contains_generic_parameter(declared) {
        return state.intern_shape(KnownShape::Concrete {
            type_id: declared,
            span,
        });
    }

    let mut mentioned = Vec::new();
    environment.collect_generic_parameters(declared, &mut mentioned);
    let mut edges = Vec::with_capacity(mentioned.len());
    let mut mapping = FxHashMap::default();
    let mut all_concrete = true;
    for parameter in mentioned {
        let shape = parameters
            .lookup(&*state, parameter)
            .ok_or_else(|| parameters.missing_binding())?;
        match state.shape(shape) {
            KnownShape::Concrete { type_id, .. } => {
                mapping.insert(parameter, type_id);
            }
            _ => all_concrete = false,
        }
        edges.push(KnownShapeBinding { parameter, shape });
    }
    if all_concrete {
        let concrete = environment.substitute_type_id(declared, &mapping);
        return state.intern_shape(KnownShape::Concrete {
            type_id: concrete,
            span,
        });
    }

    state.intern_declared_substitution(declared, &edges)
}

/// Project one declared common field through a declared-substitution origin's bindings.
///
/// WHAT: finds the named common field on the declared Custom Type, or on the base of a generic
///       instance. A generic instance first substitutes its arguments for the base parameters.
///       The field's type then envelopes through `range`, keeping its generic, non-numeric, and
///       capacity facts and its authored span.
/// WHY: a retained `origin.field` must not collapse to an ordinary field read before its numeric
///      origin settles.
/// MUST NOT: report visibility or member errors. A missing field or non-Custom Type owner
///      returns `None` so the ordinary field finisher still owns those diagnostics.
/// MUST NOT: accept choice payload fields. Choice payloads project through `declared_capture_shape`.
pub(crate) fn declared_field_shape(
    state: &mut NumericConstructionState,
    environment: &mut TypeEnvironment,
    path_fork: &PathInternerFork,
    declared_owner: TypeId,
    field_name: StringId,
    range: KnownShapeBindingRange,
    span: Option<SourceSpan>,
) -> Result<Option<KnownShapeId>, ExpressionParseError> {
    // Every environment read ends before substitution and envelope interning take `&mut` access.
    let (declared_field_type, field_span, mapping) = {
        let (definition, instance) = match environment.get(declared_owner) {
            Some(TypeDefinition::Custom(definition)) => (definition, None),
            Some(TypeDefinition::GenericInstance(instance)) => {
                let Some(definition) = environment.custom_type_definition(instance.base) else {
                    return Ok(None);
                };
                (definition, Some(instance))
            }
            _ => return Ok(None),
        };
        let Some(field) = definition
            .fields
            .iter()
            .find(|field| path_fork.component(field.name) == Some(field_name))
        else {
            return Ok(None);
        };
        let mapping = match instance {
            None => None,
            Some(instance) => {
                let parameters = definition
                    .generic_parameters
                    .and_then(|list| environment.generic_parameters(list));
                let parameter_count = parameters.map_or(0, |list| list.parameters.len());
                if parameter_count != instance.arguments.len() {
                    return Err(infrastructure(
                        "generic instance arguments do not match their base struct's parameters",
                    ));
                }
                let mut mapping: FxHashMap<GenericParameterId, TypeId> = FxHashMap::default();
                if let Some(list) = parameters {
                    for (parameter, argument) in
                        list.parameters.iter().zip(instance.arguments.iter())
                    {
                        mapping.insert(parameter.id, *argument);
                    }
                }
                Some(mapping)
            }
        };
        (field.type_id, field.span.or(span), mapping)
    };

    let field_type = match &mapping {
        Some(mapping) => environment.substitute_type_id(declared_field_type, mapping),
        None => declared_field_type,
    };
    envelope_shape(
        state,
        environment,
        field_type,
        ParameterShapes::Range(range),
        field_span,
    )
    .map(Some)
}

/// A declared generic Custom Type behind one retained subject shape, with the bindings that map its
/// parameters.
///
/// WHY: a pending `match` must learn variant identity at parse time, before the subject's concrete
///      instance is selected, so the declared owner and its binding range travel together.
#[derive(Debug, Clone, Copy)]
pub(crate) struct DeclaredCustomSubject {
    pub(crate) declared_type_id: TypeId,
    pub(crate) bindings: KnownShapeBindingRange,
}

/// Retain the declaring owner for both field-only and variant-bearing generic patterns.
pub(crate) fn declared_custom_subject(
    state: &NumericConstructionState,
    environment: &TypeEnvironment,
    shape: KnownShapeId,
) -> Option<DeclaredCustomSubject> {
    let KnownShape::DeclaredSubstitution {
        declared_type_id,
        bindings,
    } = state.shape(shape)
    else {
        return None;
    };
    environment
        .custom_type_for(declared_type_id)
        .is_some()
        .then_some(DeclaredCustomSubject {
            declared_type_id,
            bindings,
        })
}

/// Select the inner shape of a retained optional subject, when the subject is optional.
///
/// WHAT: an optional shape answers its inner shape. Every other shape answers `None`.
/// WHY: a pending `match` on an optional subject reads the payload shape at parse time, so the
///      arm can capture it before the subject's concrete optional type is selected.
pub(crate) fn optional_subject_inner(
    state: &NumericConstructionState,
    shape: KnownShapeId,
) -> Option<KnownShapeId> {
    match state.shape(shape) {
        KnownShape::Optional { inner } => Some(inner),
        KnownShape::Concrete { .. }
        | KnownShape::WaitingError
        | KnownShape::Numeric(_)
        | KnownShape::Collection { .. }
        | KnownShape::Map { .. }
        | KnownShape::DeclaredSubstitution { .. } => None,
    }
}

/// The pattern parser selected this field on the declared owner. Reuse its exact type
/// so a later use of the capture can constrain the original constructor arguments.
pub(crate) fn declared_capture_shape(
    state: &mut NumericConstructionState,
    environment: &mut TypeEnvironment,
    subject: DeclaredCustomSubject,
    field_type: TypeId,
    field_span: Option<SourceSpan>,
) -> Result<KnownShapeId, ExpressionParseError> {
    envelope_shape(
        state,
        environment,
        field_type,
        ParameterShapes::Range(subject.bindings),
        field_span,
    )
}

/// Resolve a retained or ready argument's declared parameter type from the template signature.
///
/// WHAT: the parser-selected slot is authored-relative. `receiver_slot_offset` maps it past a
///       hidden leading receiver to the template's declaration-order parameter.
/// WHY: slots are the single routing truth; linking must not rematch argument names.
fn declared_parameter_type(
    template: &GenericFunctionTemplate,
    slot: ParameterSlot,
    receiver_slot_offset: usize,
) -> Result<TypeId, ExpressionParseError> {
    slot.index()
        .checked_add(receiver_slot_offset)
        .and_then(|index| template.signature.parameters.get(index))
        .map(|parameter| parameter.type_id)
        .ok_or_else(|| {
            infrastructure("generic call argument routed outside the template signature")
        })
}

fn infrastructure(message: &str) -> ExpressionParseError {
    ExpressionParseError::Infrastructure(
        InfrastructureFailure::internal(CompilerStage::GenericMaterialisation, message).into(),
    )
}
