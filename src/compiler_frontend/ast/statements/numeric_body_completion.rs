//! Body-root numeric completion driver.
//!
//! WHAT: resolves the body-owned numeric origins from every permitted receiving fact, materialises
//!       each retained literal recipe exactly once at its selected destination, upgrades the
//!       pending frame slots in place, resumes every retained continuation in authored order and
//!       releases the construction tables before the body is published.
//! WHY: a binding's single static type is selected from every use in its body, so numeric-dependent
//!      statements cannot complete where they were parsed. An independent body root (function,
//!      root runtime body or concrete generic body) owns that construction state. Independent
//!      declaration initializers use the same completion and release boundary.
//!
//! Nested bodies share the enclosing body's draft and domain, so their statements resume through
//! the same ordered continuation list. No statement is re-parsed, no argument routing is rebuilt
//! from tokens, and no pending ID or recipe can leave its completion boundary.

use crate::compiler_frontend::ast::templates::tir::prepare_rebuilt_slot_loop_aggregate_wrapper;
use crate::compiler_frontend::compiler_messages::CompilerStage;
use std::cell::RefCell;
use std::rc::Rc;

use crate::compiler_frontend::ast::ScopeContext;
use crate::compiler_frontend::ast::ast_nodes::{
    AstNode, Declaration, DeclarationValue, IfBranchMetadata, LoopBindings, MultiBindTarget,
    NodeKind, RangeLoopSpec,
};
use crate::compiler_frontend::ast::const_values::store::ConstValueStore;
use crate::compiler_frontend::ast::directive_wait::DirectiveFrame;
use crate::compiler_frontend::ast::expressions::assertion_message_effects::assertion_condition_is_statically_true;
use crate::compiler_frontend::ast::expressions::call_argument::CallArgument;
use crate::compiler_frontend::ast::expressions::error::{ExpressionParseError, NumericDeferral};
use crate::compiler_frontend::ast::expressions::eval_expression::evaluate_expression;
use crate::compiler_frontend::ast::expressions::expression_rpn::{
    ExpressionRpnItem, single_operand_mut,
};
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, OwnedExpr, PlaceId,
};
use crate::compiler_frontend::ast::expressions::expression_types::{
    FallibleExpressionHandling, FallibleHandling,
};
use crate::compiler_frontend::ast::expressions::function_calls::{
    complete_deferred_external_call, resolve_user_function_call_arguments,
    validate_const_call_arguments,
};
use crate::compiler_frontend::ast::expressions::mutation::{
    CompoundAssignmentReadyInput, compound_rhs_expectation,
    evaluate_compound_assignment_with_ready_rhs,
};
use crate::compiler_frontend::ast::expressions::parse_expression::validate_completed_typed_errors;
use crate::compiler_frontend::ast::expressions::parse_expression_input::ExpressionParseResources;
use crate::compiler_frontend::ast::expressions::parse_expression_places::{
    place_expression_from_expression, place_expression_is_mutable,
};
use crate::compiler_frontend::ast::generic_functions::numeric_origins::GenericErrorReturn;
use crate::compiler_frontend::ast::generic_functions::{
    GenericRequestRange, IfGenericRequestRanges,
};
use crate::compiler_frontend::ast::numeric_construction::NumericPolicy;
use crate::compiler_frontend::ast::numeric_construction::{
    AssignmentContinuation, BindingContinuation, BodyDraft, BodyEntry, ByteWidthPreflight,
    CallCompletion, CapturePreflight, CompletedExpression, CompoundAssignmentContinuation,
    DeferredArmPattern, DeferredAssignmentTarget, DeferredBody, DeferredCall, DeferredCallArgument,
    DeferredCallHandling, DeferredConstruct, DeferredExpression, DeferredExpressionCompletion,
    DeferredExpressionServices, DeferredExpressionSuffix, DeferredIf, DeferredLoop,
    DeferredLoopHeader, DeferredMatch, DeferredMultiBindTarget, DeferredMultiBindValue,
    DeferredNumericExpression, DeferredRangeHeader, DeferredRangeSpec, DeferredSourceCall,
    ExpressionStatementContinuation, ForwardProducerId, MultiBindContinuation, NumericBindingId,
    NumericConstructionState, NumericContinuation, NumericContinuationId, NumericRecipe,
    PendingBindingRow, PendingCaptureMemberRef, PendingMultiBindProducer,
    PendingMultiBindProducerKind, ReturnContinuation, StatementExpression, TypedErrorFact,
    accept_forward_binding_result, binding_annotation_type, binding_known_shape,
    directed_annotation_destination, merged_receiver_type, numeric_witness_type,
    prepare_byte_write_widths, resolve_raw_binding, union_alias_classes,
};
use crate::compiler_frontend::ast::numeric_known_shape::{
    KnownShape, KnownShapeId, exact_shape_type, materialise_known_shape, numeric_class_type,
    pin_numeric_leaves, register_ordered_shape_witness,
};
use crate::compiler_frontend::ast::statements::body_expr_stmt::validate_resumed_statement_expression;
use crate::compiler_frontend::ast::statements::condition_validation::{
    ensure_boolean_condition, ensure_loop_condition,
};
use crate::compiler_frontend::ast::statements::fallible_handling::HandledFallibleCall;
use crate::compiler_frontend::ast::statements::loop_headers::{
    CompletedRangeOperands, range_bound_hints, range_loop_spec_from_completed_operands,
    range_step_literal_destination, validate_collection_step, validate_completed_collection_source,
};
use crate::compiler_frontend::ast::statements::match_patterns::{
    MatchPattern, ensure_pattern_compatible_with_subject, finish_pending_choice_pattern,
    finish_pending_option_pattern,
};
use crate::compiler_frontend::ast::statements::never_call::{NeverCall, NeverCallTarget};
use crate::compiler_frontend::ast::templates::create_template_node::DeferredTemplateConstruction;
use crate::compiler_frontend::ast::templates::template::TemplateSegmentOrigin;
use crate::compiler_frontend::ast::templates::template_head_parser::{
    validate_head_spread, validate_text_head_element, with_spread_witness,
};
use crate::compiler_frontend::ast::templates::tir::RetainedRangeHeaderId;
use crate::compiler_frontend::ast::templates::tir::{
    CapacityProofMode, ConstructionOutput, ContributionPosition, MemberEvidence,
    NumericTemplateIntakePosition, NumericTemplateIntakeSiteId, PendingNumericTemplateIntake,
    RangeOperandSlot, RetainedNumericIntakeRole, TemplateIrNodeId, TemplateIrNodeKind,
    TemplateTirPhase, TirView, prove_fixed_template_capacity,
};

use crate::compiler_frontend::ast::type_interner::AstTypeInterner;
use crate::compiler_frontend::builtins::casts::resolution::{
    CastResolutionInput, resolve_cast_expression,
};
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::InvalidCallShapeReason;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::diagnostics::families::calls_data;
use crate::compiler_frontend::compiler_messages::diagnostics::families::{
    names_declarations, types_borrows_targets,
};
use crate::compiler_frontend::compiler_messages::diagnostics::labels::LabelDraftMessage;
use crate::compiler_frontend::compiler_messages::{
    InvalidAssignmentTargetReason, TypeMismatchContext, ValueReceiverContext,
};
use crate::compiler_frontend::datatypes::CallableEvaluation;
use crate::compiler_frontend::datatypes::environment::TypeEnvironment;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::{PathId, PathInternerFork};
use crate::compiler_frontend::symbols::string_interning::StringTable;
use crate::compiler_frontend::type_coercion::contextual::coerce_expression_to_declared_type;
use crate::compiler_frontend::type_coercion::contextual::coerce_expression_to_explicit_type_boundary;
use crate::compiler_frontend::type_coercion::parse_context::{
    CastDestination, ExpectedType, cast_destination_for_context, cast_target_context_for_type_id,
};
use crate::compiler_frontend::value_mode::ValueMode;

/// One resolved pending binding: its selected type, the metadata later uses need, and the
/// completed declaration payload until it moves into its single authored AST position.
///
/// WHY: later copies, places and substituted operands need the binding's identity and mode
/// even after its declaration moves. The completed initializer
/// remains an immutable store ID; the declaration itself is taken once at its authored position.
struct ResolvedBinding {
    type_id: TypeId,
    /// The completed declaration; taken exactly once by its owning AST position.
    declaration: Option<Declaration>,
    /// `declaration.id`, stable after the payload moves.
    declaration_id: PathId,
    /// The authored `=`/`~=` value mode of the binding.
    value_mode: ValueMode,
    /// The authored binding-name span, for target diagnostics.
    binding_span: Option<SourceSpan>,
}

impl ResolvedBinding {
    fn new(type_id: TypeId, declaration: Declaration) -> Self {
        Self {
            declaration_id: declaration.id,
            value_mode: declaration.value_mode,
            binding_span: declaration.binding_span,
            type_id,
            declaration: Some(declaration),
        }
    }
}

/// Lifecycle of one numeric binding's completion.
///
/// WHAT: pending until its recipe is taken, resolving while that recipe completes, then resolved
///       with its installed entry.
/// WHY: a forward producer that depends on the binding it updates can demand that binding while it
///      resolves. That demand must read the seeded storage facts, and the recipe must never be taken
///      twice.
// Boxing each resolved entry would add one heap allocation per numeric binding, and the slots
// live in one dense vector, so the size gap between variants is accepted here.
#[allow(clippy::large_enum_variant)]
enum BindingSlot {
    Pending,
    Resolving(ResolvingBinding),
    Resolved(ResolvedBinding),
}

/// The in-flight facts of a binding whose recipe is still completing.
struct ResolvingBinding {
    /// The known shape the recipe owned, captured before the recipe moved out.
    shape: Option<KnownShapeId>,
    /// The storage type a cyclic use seeded; completion must install exactly this type.
    seed: Option<TypeId>,
}

/// The facts one use of a numeric binding reads from its owner.
struct BindingUseFacts {
    type_id: TypeId,
    declaration_id: PathId,
    value_mode: ValueMode,
}

/// Resolution state of one retained continuation.
///
/// WHAT: explicit unresolved/resolving/completed/consumed states instead of an optional node
///       vector.
/// WHY: a nested draft (retained value block or catch handler) splices a continuation's nodes
///      into its authored position; the dense sweep that follows must not mistake that drained
///      slot for unresolved work, and each completed payload must move to exactly one AST
///      position.
enum ContinuationResolution {
    Unresolved,
    Resolving,
    Completed(Vec<AstNode>),
    Consumed,
}

/// Numeric completion session for one body root.
struct Completion<'a, 'env> {
    context: &'a ScopeContext,
    type_interner: &'a mut AstTypeInterner<'env>,
    expression_builder: &'a mut AstExpressionBuilder,
    const_values: &'a mut ConstValueStore,
    string_table: &'a mut StringTable,
    path_fork: &'a mut PathInternerFork,
    progress: NumericProgress,
}

/// Only owned work survives a declaration wait. The next turn borrows fresh
/// services from the declaration driver; dropping a failed turn releases its domain.
pub(crate) struct NumericProgress {
    state: Rc<RefCell<NumericConstructionState>>,
    capture_preflight: std::vec::IntoIter<CapturePreflight>,
    interrupted_capture_preflight: Option<CapturePreflight>,
    /// Present only when a byte-width prerequisite suspended the pre-default handoff.
    width_preflight: Option<(ByteWidthPreflight, std::vec::IntoIter<ByteWidthPreflight>)>,
    next_binding: usize,
    bindings: Vec<BindingSlot>,
    resumed: Vec<ContinuationResolution>,
    /// The completed range spec each retained loop counter produced during this pass.
    range_specs: Vec<Option<RangeLoopSpec>>,
    /// Set while one catch-protected fragment completes: nested producers stay open until the
    /// enclosing catch attaches, and the recovered expression is validated at its own boundary.
    protected_typed_errors: bool,
    /// The resolved produced-value expectations of the value-producing site whose nested body is
    /// currently completing (innermost last); see `resolved_value_slot_expectations`.
    resolved_value_slots: Vec<Option<Vec<TypeId>>>,
}

impl Drop for NumericProgress {
    fn drop(&mut self) {
        self.state.borrow_mut().release();
    }
}

pub(crate) enum NumericInput {
    Body(BodyDraft),
    Initializer(NumericDeferral),
}

use super::asserts::AssertionContinuation;
use crate::compiler_frontend::ast::expressions::{
    custom_type_constructor::DeferredCustomCall, expression_kind::Operator,
    expression_types::CastHandling,
};

pub(crate) enum ArgumentOwner {
    Source(DeferredSourceCall),
    Custom(DeferredCustomCall),
}

enum MultiSlotActive {
    Explicit(PendingMultiBindProducer, TypeId),
    Inferred(PendingMultiBindProducer),
}

pub(crate) struct MultiSlotProgress {
    preceding_explicit: Vec<(PendingMultiBindProducer, TypeId)>,
    preceding_next: usize,
    producers: Vec<PendingMultiBindProducer>,
    next: usize,
    active: MultiSlotActive,
    selected: Option<(TypeId, Option<SourceSpan>)>,
    accepted: bool,
}

pub(crate) struct MultiRouteProgress {
    targets: Vec<MultiBindTarget>,
    apply_receiver_routes: Vec<bool>,
    routes: std::vec::IntoIter<(usize, PendingMultiBindProducer)>,
    value: DeferredMultiBindValue,
    span: Option<SourceSpan>,
    scope: PathId,
    active: Option<PendingMultiBindProducer>,
}

pub(crate) struct BranchProgress {
    metadata: IfBranchMetadata,
    span: Option<SourceSpan>,
    scope: PathId,
}

pub(crate) enum ResolvedLoopHeader {
    While(ExprId),
    Range(Box<LoopBindings>, Box<RangeLoopSpec>),
    Collection(Box<LoopBindings>, ExprId, Option<ExprId>),
}

/// Operands already completed and the exact next range position across a declaration wait.
pub(crate) struct RangeProgress {
    width_binding: Option<NumericBindingId>,
    start: Option<OwnedExpr>,
    end: Option<OwnedExpr>,
    remaining_start: Option<StatementExpression>,
    remaining_end: Option<StatementExpression>,
    remaining_step: Option<StatementExpression>,
    end_kind: crate::compiler_frontend::ast::ast_nodes::RangeEndKind,
    span: Option<SourceSpan>,
    phase: RangePhase,
}

#[derive(Clone, Copy)]
enum RangePhase {
    Start,
    End,
    Step,
}

/// The collection header and loop body stay together until both operands complete.
pub(crate) struct CollectionProgress {
    bindings: Box<LoopBindings>,
    iterable: Option<OwnedExpr>,
    step: Option<StatementExpression>,
    step_marker_span: Option<SourceSpan>,
    pending_item: Option<NumericBindingId>,
    body: DeferredBody,
    span: Option<SourceSpan>,
    scope: PathId,
    waiting_for_step: bool,
}

pub(crate) enum NumericFrame {
    Condition(BranchProgress, DeferredBody, Option<DeferredBody>),
    Then(BranchProgress, ExprId, Option<DeferredBody>),
    Else(BranchProgress, ExprId, Vec<AstNode>),
    LoopBody(ResolvedLoopHeader, Option<SourceSpan>, PathId),
    WhileCondition(DeferredBody, Option<SourceSpan>, PathId),
    Range(RangeProgress),
    RangeBinding(NumericBindingId, Option<SourceSpan>, bool),
    RangeLoop(DeferredBody, Option<SourceSpan>, PathId),
    CollectionLoop(CollectionProgress),
    ShapeBinding(NumericBindingId, KnownShapeId),
    MultiSlot(NumericBindingId, MultiSlotProgress),
    MultiRoutes(MultiRouteProgress),
    Assignment(
        PlaceId,
        Option<(Operator, ValueMode)>,
        Option<SourceSpan>,
        PathId,
    ),
    Statement(bool, Option<SourceSpan>, PathId),
    Assertion(AssertionContinuation, usize),
    Multi(Vec<MultiBindTarget>, Option<SourceSpan>, PathId, bool),
    Match(PathId),
    Cast(CastDestination, CastHandling, Option<SourceSpan>),
    Call(ArgumentOwner),
    Root(NumericProgress, Option<NumericInput>),
    Draft(
        Vec<AstNode>,
        NumericContinuationId,
        std::vec::IntoIter<BodyEntry>,
    ),
    Return(
        Vec<ExprId>,
        std::vec::IntoIter<StatementExpression>,
        bool,
        Option<SourceSpan>,
        PathId,
    ),
    Continuation(NumericPolicy),
    Scope(PathId, SourceSpan),
    Initializer(DeferredExpressionSuffix),
    Binding(NumericBindingId, Option<SourceSpan>),
    Fragment {
        prefix: Vec<ExpressionRpnItem>,
        remaining: std::vec::IntoIter<ExpressionRpnItem>,
    },
    Template(Rc<DeferredTemplateConstruction>),
    Suffix(DeferredExpressionSuffix),
    Producer(ForwardProducerId, KnownShapeId),
    Argument(
        crate::compiler_frontend::ast::numeric_construction::DeferredCallArgumentShape,
        bool,
    ),
    Arguments(
        Vec<CallArgument<OwnedExpr>>,
        std::vec::IntoIter<DeferredCallArgument>,
    ),
    Expression(ExpectedType, TypeMismatchContext, ValueMode, NumericPolicy),
    Operand(DeferredExpressionSuffix, NumericPolicy),
    Batch {
        current: PendingNumericTemplateIntake,
        suffix: DeferredExpressionSuffix,
        remaining: std::vec::IntoIter<PendingNumericTemplateIntake>,
        ranges: Vec<(RetainedRangeHeaderId, [Option<ExprId>; 3], bool)>,
        collections: Vec<(TemplateIrNodeId, [Option<ExprId>; 2])>,
    },
}

fn take_numeric_frame(context: &ScopeContext) -> Result<NumericFrame, ExpressionParseError> {
    match context.directive_frame() {
        Some(DirectiveFrame::Numeric(frame)) => Ok(*frame),
        _ => Err(DirectiveFrame::wrong_owner().into()),
    }
}

/// Complete every numeric-dependent statement of one body root.
///
/// WHAT: the caller is the body root: a function body, the implicit root runtime body, one
///       concrete generic/materialised body, or a const-required template whose independent root
///       scope owns its numeric positions. Child blocks never call this.
/// WHY: completion is the single owner that may release the body's construction tables, so it must
///      run exactly once, after the whole body has been parsed.
pub(crate) fn complete_numeric_body(
    draft: BodyDraft,
    context: &ScopeContext,
    type_interner: &mut AstTypeInterner<'_>,
    expression_builder: &mut AstExpressionBuilder,
    const_values: &mut ConstValueStore,
    string_table: &mut StringTable,
    path_fork: &mut PathInternerFork,
) -> Result<Vec<AstNode>, ExpressionParseError> {
    with_numeric_completion(
        DeferredExpressionServices {
            context,
            type_interner,
            expression_builder,
            const_values,
            string_table,
            path_fork,
        },
        Some(NumericInput::Body(draft)),
        finish_body,
    )
}

fn finish_body(
    completion: &mut Completion<'_, '_>,
    input: Option<NumericInput>,
) -> Result<Vec<AstNode>, ExpressionParseError> {
    match input {
        Some(NumericInput::Body(draft)) => completion.resolve_draft(draft),
        None => completion.resume_draft(),
        _ => Err(DirectiveFrame::wrong_owner().into()),
    }
}

pub(crate) fn resume_numeric_body(
    services: DeferredExpressionServices<'_, '_>,
) -> Result<Vec<AstNode>, ExpressionParseError> {
    with_numeric_completion(services, None, finish_body)
}

/// The declaration has already consumed the initializer when resuming a wait.
pub(crate) fn complete_numeric_initializer(
    deferral: Option<NumericDeferral>,
    services: DeferredExpressionServices<'_, '_>,
) -> Result<OwnedExpr, ExpressionParseError> {
    with_numeric_completion(
        services,
        deferral.map(NumericInput::Initializer),
        |completion, input| {
            let (value, suffix) = match input {
                Some(NumericInput::Initializer(deferral)) => (
                    completion.complete_items_inner(
                        deferral.items,
                        deferral.expected,
                        &deferral.value_mode,
                    ),
                    deferral.suffix,
                ),
                None => {
                    let NumericFrame::Initializer(suffix) = take_numeric_frame(completion.context)?
                    else {
                        return Err(DirectiveFrame::wrong_owner().into());
                    };
                    (
                        completion
                            .resume_expression()
                            .and_then(CompletedExpression::into_value),
                        suffix,
                    )
                }
                _ => return Err(DirectiveFrame::wrong_owner().into()),
            };
            let value = DirectiveFrame::retain(value, || {
                DirectiveFrame::Numeric(Box::new(NumericFrame::Initializer(suffix)))
            })?;
            completion.apply_suffix(value, suffix)
        },
    )
}

/// Complete an operand's numeric positions before the construct around it.
///
/// WHAT: parses in a scope with its own numeric tables, then settles any fragment that waits
/// for them, such as a generic constructor inferred from a literal.
/// WHY: the enclosing template or record may still hold unfinished positions, which this can't
/// complete.
pub(in crate::compiler_frontend::ast) fn parse_independent_operand(
    resources: ExpressionParseResources<'_, '_, '_>,
    parse: impl FnOnce(ExpressionParseResources<'_, '_, '_>) -> Result<OwnedExpr, ExpressionParseError>,
) -> Result<OwnedExpr, ExpressionParseError> {
    let suspended = resources
        .scope_context
        .directive_frame_if(|frame| matches!(frame, DirectiveFrame::NumericInitializer(..)));
    let (scope, deferral) =
        if let Some(DirectiveFrame::NumericInitializer(saved, position)) = suspended {
            resources.token_stream.set_position(position)?;
            (saved.resume(resources.scope_context), None)
        } else {
            let scope = resources.scope_context.new_independent_operand_context();
            let parsed = parse(ExpressionParseResources {
                scope_context: &scope,
                token_stream: resources.token_stream,
                type_interner: resources.type_interner,
                expression_builder: resources.expression_builder,
                const_values: resources.const_values,
                string_table: resources.string_table,
                path_fork: resources.path_fork,
                ..resources
            });
            match parsed {
                Err(error @ ExpressionParseError::NumericDeferral(_)) => (
                    scope,
                    Some(error.take_numeric_deferral("an independent operand")?),
                ),
                parsed => return parsed,
            }
        };
    let completed = complete_numeric_initializer(
        deferral,
        DeferredExpressionServices {
            context: &scope,
            type_interner: resources.type_interner,
            expression_builder: resources.expression_builder,
            const_values: resources.const_values,
            string_table: resources.string_table,
            path_fork: resources.path_fork,
        },
    );
    DirectiveFrame::retain(completed, || {
        DirectiveFrame::NumericInitializer(
            Box::new(scope.suspend()),
            resources.token_stream.position(),
        )
    })
}

impl NumericProgress {
    pub(in crate::compiler_frontend::ast) fn new(context: &ScopeContext) -> Self {
        let state = context.numeric_construction_handle();
        let binding_count = state.borrow().bindings().len();
        let continuation_count = state.borrow().continuation_count();
        let capture_preflight = state.borrow_mut().take_capture_preflight().into_iter();
        Self {
            state,
            capture_preflight,
            interrupted_capture_preflight: None,
            width_preflight: None,
            next_binding: 0,
            bindings: (0..binding_count).map(|_| BindingSlot::Pending).collect(),
            range_specs: (0..binding_count).map(|_| None).collect(),
            resumed: (0..continuation_count)
                .map(|_| ContinuationResolution::Unresolved)
                .collect(),
            protected_typed_errors: false,
            resolved_value_slots: Vec::new(),
        }
    }
}

fn with_numeric_completion<T>(
    services: DeferredExpressionServices<'_, '_>,
    input: Option<NumericInput>,
    finish: impl FnOnce(
        &mut Completion<'_, '_>,
        Option<NumericInput>,
    ) -> Result<T, ExpressionParseError>,
) -> Result<T, ExpressionParseError> {
    let DeferredExpressionServices {
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
    } = services;
    let resuming = input.is_none();
    let (progress, mut input) = if resuming {
        let NumericFrame::Root(progress, input) = take_numeric_frame(context)? else {
            return Err(DirectiveFrame::wrong_owner().into());
        };
        (progress, input)
    } else {
        (NumericProgress::new(context), input)
    };
    let mut completion = Completion {
        context,
        type_interner,
        expression_builder,
        const_values,
        string_table,
        path_fork,
        progress,
    };
    let result = (|| {
        if input.is_some() {
            completion.prepare(resuming)?;
        }
        let result = finish(&mut completion, input.take())?;
        completion.prove_capacities()?;
        Ok(result)
    })();
    if let Err(ExpressionParseError::DirectiveOperand(mut wait)) = result {
        wait.frames
            .push(DirectiveFrame::Numeric(Box::new(NumericFrame::Root(
                completion.progress,
                input,
            ))));
        return Err(ExpressionParseError::DirectiveOperand(wait));
    }
    result
}

/// Validate the result and assign the role at the authored position, regardless of how it typed.
#[allow(
    clippy::too_many_arguments,
    reason = "the completed result and receiving position carry separate facts"
)]
pub(crate) fn install_template_contribution_role(
    context: &ScopeContext,
    environment: &TypeEnvironment,
    node: TemplateIrNodeId,
    type_id: TypeId,
    output: ConstructionOutput,
    position: ContributionPosition,
    span: Option<SourceSpan>,
    spread_witness: Option<SourceSpan>,
    text_body_interpolation: bool,
    expression_builder: &mut AstExpressionBuilder,
) -> Result<(), ExpressionParseError> {
    let witness = spread_witness.filter(|prior| Some(*prior) != span);
    let present_payload = if position != ContributionPosition::Spread
        && context
            .template_ir_store
            .borrow()
            .get_node(node)
            .is_some_and(|node| node.present_payload_binding.is_some())
    {
        output.present_payload(type_id, environment)
    } else {
        None
    };
    let type_id = present_payload.unwrap_or(type_id);
    let role = if position == ContributionPosition::Spread {
        validate_head_spread(type_id, output, environment, context, span, witness)?
    } else if output.is_ordered() {
        Some(
            output
                .contribution_role(
                    type_id,
                    MemberEvidence::Value,
                    position,
                    environment,
                    context,
                    span,
                )
                .map_err(|error| with_spread_witness(error, witness))?,
        )
    } else {
        if text_body_interpolation {
            crate::compiler_frontend::ast::templates::template_renderability::validate_text_body_value(
                type_id, span, environment,
            )?;
        } else {
            validate_text_head_element(type_id, span, environment, witness)?;
        }
        None
    };
    if let Some(role) = role {
        context
            .template_ir_store
            .borrow_mut()
            .set_ordered_role(node, role)?;
    }
    if let Some(payload) = present_payload {
        context
            .template_ir_store
            .borrow_mut()
            .contribute_present_payload(node, payload, expression_builder)?;
        prepare_rebuilt_slot_loop_aggregate_wrapper(
            &mut context.template_ir_store.borrow_mut(),
            &mut [node],
            output,
        )?;
    }
    Ok(())
}

/// Makes a completed operand present when its slot takes an optional value.
pub(crate) fn wrap_routed_operand(
    context: &ScopeContext,
    environment: &TypeEnvironment,
    expression_builder: &mut AstExpressionBuilder,
    node_id: TemplateIrNodeId,
    value: OwnedExpr,
) -> Result<OwnedExpr, ExpressionParseError> {
    let exact = match context
        .template_ir_store
        .borrow()
        .get_node(node_id)
        .map(|node| &node.kind)
    {
        Some(TemplateIrNodeKind::RetainedNumericIntake(
            RetainedNumericIntakeRole::Expression {
                routed_argument: Some(argument),
                ..
            },
        )) => argument.exact_type(),
        _ => None,
    };
    match exact {
        Some(exact) => Ok(coerce_expression_to_declared_type(
            value,
            exact,
            environment,
            expression_builder,
        )?),
        None => Ok(value),
    }
}

pub(crate) fn install_completed_template_expression(
    context: &ScopeContext,
    environment: &TypeEnvironment,
    expression_builder: &mut AstExpressionBuilder,
    expression: OwnedExpr,
    node_id: TemplateIrNodeId,
    site: NumericTemplateIntakeSiteId,
) -> Result<(), ExpressionParseError> {
    let expression = expression_builder.view_owned(expression)?;
    let value = expression.id();
    let (span, role, authored_spread) = {
        let store = context.template_ir_store.borrow();
        let node = store.get_node(node_id).ok_or_else(|| {
            invalid_template_intake("retained expression position was missing from its store")
        })?;
        let TemplateIrNodeKind::RetainedNumericIntake(role) = &node.kind else {
            return Err(invalid_template_intake(
                "retained expression position was already completed",
            ));
        };
        (node.span, role.clone(), node.authored_spread)
    };
    let RetainedNumericIntakeRole::Expression {
        output,
        origin,
        routed_argument,
        receiver_witness,
        text_body_interpolation,
        ..
    } = role
    else {
        return Err(invalid_template_intake(
            "retained expression intake had a non-expression role",
        ));
    };
    let type_id = expression.require_single(ValueReceiverContext::TemplateInterpolation)?;
    // Installing the value first lets an optional interpolation rewrite the finished node.
    context
        .template_ir_store
        .borrow_mut()
        .install_completed_numeric_intake(site, value, None)?;
    if let Some(argument) = routed_argument {
        let present_payload = context
            .template_ir_store
            .borrow()
            .get_node(node_id)
            .filter(|node| node.present_payload_binding.is_some())
            .and_then(|_| argument.present_payload(type_id, environment));
        let type_id = present_payload.unwrap_or(type_id);
        if let Some(role) = argument.contribution_role(type_id, environment, context, span)? {
            context
                .template_ir_store
                .borrow_mut()
                .set_ordered_role(node_id, role)?;
        }
        if let Some(payload) = present_payload {
            context
                .template_ir_store
                .borrow_mut()
                .contribute_present_payload(node_id, payload, expression_builder)?;
        }
    } else {
        let output = output.ok_or_else(|| {
            invalid_template_intake(
                "numeric completion received an unresolved template contribution",
            )
        })?;
        let position = if authored_spread {
            ContributionPosition::Spread
        } else if origin == TemplateSegmentOrigin::Head {
            ContributionPosition::Head
        } else {
            ContributionPosition::Body
        };
        install_template_contribution_role(
            context,
            environment,
            node_id,
            type_id,
            output,
            position,
            span,
            receiver_witness,
            text_body_interpolation,
            expression_builder,
        )?;
    }
    Ok(())
}

fn invalid_template_intake(message: &str) -> ExpressionParseError {
    InfrastructureFailure::internal(CompilerStage::AstConstruction, message).into()
}

impl Completion<'_, '_> {
    fn prepare(&mut self, resuming: bool) -> Result<(), ExpressionParseError> {
        if !resuming || self.progress.interrupted_capture_preflight.is_some() {
            if !resuming {
                self.link_alias_classes()?;
                self.progress
                    .state
                    .borrow_mut()
                    .apply_template_literal_constraints(self.type_interner.environment());
            }
            self.prepare_captures()?;
            let preflight = prepare_byte_write_widths(
                self.context,
                self.type_interner.environment(),
                self.expression_builder,
            )?;
            self.settle_byte_widths(preflight.into_iter(), None)?;
        } else if let Some((step, preflight)) = self.progress.width_preflight.take() {
            self.settle_byte_widths(preflight, Some(step))?;
        } else if self.progress.next_binding < self.progress.bindings.len() {
            self.resume_numeric_binding()?;
        } else {
            return self.resume_intake_batch();
        }
        self.resolve_bindings()?;
        self.complete_template_intakes()
    }

    fn settle_byte_widths(
        &mut self,
        mut preflight: std::vec::IntoIter<ByteWidthPreflight>,
        mut suspended: Option<ByteWidthPreflight>,
    ) -> Result<(), ExpressionParseError> {
        loop {
            let resumed = suspended.take();
            let Some(step) = resumed.or_else(|| preflight.next()) else {
                return Ok(());
            };
            let result = match step {
                ByteWidthPreflight::Binding(binding) => {
                    let result = if resumed.is_some() {
                        self.resume_numeric_binding()
                    } else {
                        self.resolve_binding(binding, true)
                    };
                    if result.is_ok() {
                        self.publish_width(binding, self.resolved_type(binding)?);
                    }
                    result
                }
                ByteWidthPreflight::Producer(producer) => {
                    // Width discovery can reach the producer before its authored statement does.
                    let policy = self
                        .progress
                        .state
                        .borrow()
                        .forward_producer_policy(producer);
                    let _policy = self.context.enter_numeric_policy(policy);
                    // This is a type dependency, not the authored error-handling boundary.
                    // The consumer validates the completed expression under its own catch.
                    let previous = self.progress.protected_typed_errors;
                    self.progress.protected_typed_errors = true;
                    let result = if resumed.is_some() {
                        self.resume_producer().map(|_| ())
                    } else {
                        self.pull_forward_producer(producer, None)
                    };
                    self.progress.protected_typed_errors = previous;
                    result
                }
            };
            if let Err(error) = result {
                if matches!(error, ExpressionParseError::DirectiveOperand(_)) {
                    self.progress.width_preflight = Some((step, preflight));
                }
                return Err(error);
            }
        }
    }

    fn publish_width(&mut self, binding: NumericBindingId, type_id: TypeId) {
        let mut state = self.progress.state.borrow_mut();
        let row = state.binding(binding);
        let (class, span) = (row.class, row.binding_span);
        if state.first_receiver_type(class).is_none() {
            let order = state.binding_authored_order(binding);
            state.add_ordered_receiver_witness(
                class,
                type_id,
                span,
                order,
                self.type_interner.environment(),
            );
        }
    }

    fn prepare_captures(&mut self) -> Result<(), ExpressionParseError> {
        while let Some(work) = self
            .progress
            .interrupted_capture_preflight
            .take()
            .or_else(|| self.progress.capture_preflight.next())
        {
            let result = match &work {
                CapturePreflight::Member(member) => {
                    crate::compiler_frontend::ast::field_access::prepare_capture_member(
                        &mut member.borrow_mut(),
                        None,
                        self.session_services(),
                    )
                }
                CapturePreflight::Catch {
                    shape,
                    members,
                    first,
                } => self.prepare_catch_capture(*shape, members, *first),
            };
            if matches!(result, Err(ExpressionParseError::DirectiveOperand(_))) {
                self.progress.interrupted_capture_preflight = Some(work);
            }
            result?;
        }
        Ok(())
    }

    /// Supply a common declared error only when all candidate contracts agree. Never pick between
    /// incompatible producers here: ordinary catch completion owns their authored ordering and
    /// diagnostics, and resolves private failures from the actual protected expression.
    fn prepare_catch_capture(
        &mut self,
        shape: KnownShapeId,
        members: &[PendingCaptureMemberRef],
        first: Option<TypedErrorFact>,
    ) -> Result<(), ExpressionParseError> {
        let declared = first.map(|fact| match fact {
            TypedErrorFact::Completed(producer) => {
                GenericErrorReturn::Concrete(producer.error_type_id)
            }
            TypedErrorFact::Pending { error_return, .. } => {
                GenericErrorReturn::Retained(error_return)
            }
        });
        let candidates = members
            .iter()
            .map(|member| member.borrow().prepared_error())
            .chain(std::iter::once(Some(declared)));
        let mut state = self.progress.state.borrow_mut();
        let mut common = None;
        for candidate in candidates {
            let Some(error) = candidate else {
                return Ok(()); // An opaque receiver has not selected its member contract yet.
            };
            let type_id = match error {
                Some(GenericErrorReturn::Concrete(type_id)) => type_id,
                Some(GenericErrorReturn::Retained(error)) => {
                    let Some(type_id) = exact_shape_type(
                        &mut state,
                        self.type_interner.environment_mut_for_derived_types(),
                        error,
                    )?
                    else {
                        return Ok(());
                    };
                    type_id
                }
                None => continue, // A selected infallible member does not produce a typed error.
            };
            if common.is_some_and(|expected| expected != type_id) {
                return Ok(());
            }
            common = Some(type_id);
        }
        if let Some(type_id) = common {
            state.resolve_waiting_error_shape(
                shape,
                KnownShape::Concrete {
                    type_id,
                    span: None,
                },
            );
        }
        Ok(())
    }

    fn prove_capacities(&mut self) -> Result<(), ExpressionParseError> {
        // Keep operand diagnostics from replay ahead of any whole-construction bound error.
        let pending = self.progress.state.borrow_mut().take_capacity_proofs();
        for reference in pending {
            let bound = {
                let store = self.context.template_ir_store.borrow();
                let view = TirView::with_minimum_phase(
                    &store,
                    reference.root,
                    reference.phase,
                    TemplateTirPhase::Composed,
                    reference.context,
                )?;
                prove_fixed_template_capacity(
                    &view,
                    self.type_interner.environment(),
                    self.expression_builder,
                    self.const_values,
                    self.string_table,
                    CapacityProofMode::Complete,
                )?
                .root_bound
            };
            if let Some(bound) = bound {
                self.context
                    .template_ir_store
                    .borrow_mut()
                    .set_capacity_bound(reference.root, bound)?;
            }
        }
        Ok(())
    }

    /// Splice the root body's draft in authored order, pulling each retained position on demand.
    fn resolve_draft(&mut self, draft: BodyDraft) -> Result<Vec<AstNode>, ExpressionParseError> {
        self.finish_draft(
            Vec::with_capacity(draft.entries.len()),
            None,
            draft.entries.into_iter(),
        )
    }

    fn resume_draft(&mut self) -> Result<Vec<AstNode>, ExpressionParseError> {
        let NumericFrame::Draft(nodes, id, remaining) = take_numeric_frame(self.context)? else {
            return Err(DirectiveFrame::wrong_owner().into());
        };
        self.finish_draft(nodes, Some(id), remaining)
    }

    fn finish_draft(
        &mut self,
        mut nodes: Vec<AstNode>,
        mut interrupted: Option<NumericContinuationId>,
        mut remaining: std::vec::IntoIter<BodyEntry>,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        while let Some(entry) = interrupted
            .map(BodyEntry::Pending)
            .or_else(|| remaining.next())
        {
            match entry {
                BodyEntry::Node(node) => nodes.push(node),
                BodyEntry::Pending(id) => {
                    // Nested constructs pull their own drafts, and each live dependency is resolved
                    // before its owning authored position is emitted.
                    let result = if interrupted.take().is_some() {
                        self.resume_interrupted_continuation(id)
                    } else {
                        self.resolve_continuation(id)
                    };
                    if let Err(ExpressionParseError::DirectiveOperand(mut wait)) = result {
                        wait.frames
                            .push(DirectiveFrame::Numeric(Box::new(NumericFrame::Draft(
                                nodes, id, remaining,
                            ))));
                        return Err(ExpressionParseError::DirectiveOperand(wait));
                    }
                    result?;
                    let state = self
                        .progress
                        .resumed
                        .get_mut(id.as_usize())
                        .ok_or_else(|| {
                            InfrastructureFailure::internal(
                                CompilerStage::AstConstruction,
                                "numeric construction completion addressed a continuation \
                                 outside its own dense table",
                            )
                        })?;
                    let ContinuationResolution::Completed(resumed) =
                        std::mem::replace(state, ContinuationResolution::Consumed)
                    else {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "numeric construction completion reached a continuation whose nodes \
                             were already spliced into another AST position",
                        )
                        .into());
                    };
                    nodes.extend(resumed);
                }
            }
        }
        Ok(nodes)
    }

    /// Complete every numeric-dependent dynamic expression a template retained.
    ///
    /// WHAT: takes each registered template intake from the module-shared TIR store, completes
    ///       its retained fragment in the authored receiving context and installs the completed
    ///       value back into the recorded authored position. Range-loop operands complete as one
    ///       header per recorded node and install through the range-header entry point.
    /// WHY: a formatting consumer does not constrain its operand, so a template payload keeps its
    ///      pending recipe until the body root has selected the binding's single static type.
    ///      Installation must happen after origins resolve and before construction state is
    ///      released, so no pending recipe survives into a published template. Grouping happens
    ///      before completion and installation so no store borrow is held across fragment work.
    ///
    /// Nested statement blocks share this body's domain, while each independent function body
    /// owns its own. The module-shared TIR store therefore drains only this root's issuing domain.
    fn complete_template_intakes(&mut self) -> Result<(), ExpressionParseError> {
        let domain = self.context.numeric_domain_id();
        let intakes = self
            .context
            .template_ir_store
            .borrow_mut()
            .take_pending_numeric_intakes(domain);
        self.complete_template_intake_batch(intakes)
    }

    fn complete_template_intake_batch(
        &mut self,
        intakes: Vec<PendingNumericTemplateIntake>,
    ) -> Result<(), ExpressionParseError> {
        self.finish_intake_batch(None, intakes.into_iter(), Vec::new(), Vec::new())
    }

    fn resume_intake_batch(&mut self) -> Result<(), ExpressionParseError> {
        let NumericFrame::Batch {
            current,
            suffix,
            remaining,
            ranges,
            collections,
        } = take_numeric_frame(self.context)?
        else {
            return Err(DirectiveFrame::wrong_owner().into());
        };
        self.finish_intake_batch(Some((current, suffix)), remaining, ranges, collections)
    }

    // Claim each source once. A wait owns the current site, partial header
    // groups and the remaining installation order, never a live store borrow.
    fn finish_intake_batch(
        &mut self,
        mut interrupted: Option<(PendingNumericTemplateIntake, DeferredExpressionSuffix)>,
        mut remaining: std::vec::IntoIter<PendingNumericTemplateIntake>,
        mut range_headers: Vec<(RetainedRangeHeaderId, [Option<ExprId>; 3], bool)>,
        mut collection_headers: Vec<(TemplateIrNodeId, [Option<ExprId>; 2])>,
    ) -> Result<(), ExpressionParseError> {
        loop {
            let (intake, resume_suffix) = if let Some((intake, suffix)) = interrupted.take() {
                (intake, Some(suffix))
            } else if let Some(intake) = remaining.next() {
                (intake, None)
            } else {
                break;
            };
            // A retained template intake completes after its statement parser restored the
            // enclosing set. Re-activate the set captured at registration for the whole intake,
            // including header installation and selector capture.
            let context = self.context;
            let _policy = context.enter_numeric_policy(intake.policy);
            let (result, suffix) = if let Some(suffix) = resume_suffix {
                (
                    self.resume_expression()
                        .and_then(CompletedExpression::into_value),
                    Some(suffix),
                )
            } else {
                let mut operand = context
                    .template_ir_store
                    .borrow_mut()
                    .claim_numeric_template_operand(intake.source)?;
                if let Some((header, group)) = intake.range_header {
                    if group == range_headers.len() {
                        range_headers.push((header, [None, None, None], intake.policy.fast_math));
                    }
                    // Start and end precede the step. Only the first demand needs
                    // their literal destination; all copies have the same bounds.
                    if let StatementExpression::Retained(fragment) = &mut operand
                        && matches!(
                            intake.position.range_operand_slot(),
                            Some(RangeOperandSlot::Step)
                        )
                    {
                        let built = context
                            .template_ir_store
                            .borrow()
                            .retained_range_header_built_operands(header);
                        let operands = &range_headers[group].1;
                        let start = operands[0].or_else(|| built.and_then(|built| built[0]));
                        let end = operands[1].or_else(|| built.and_then(|built| built[1]));
                        fragment.expected = match end {
                            Some(end) => range_step_literal_destination(
                                start,
                                end,
                                self.expression_builder,
                                self.type_interner.environment(),
                            )?,
                            None => ExpectedType::Infer,
                        };
                    }
                } else if let Some(group) = intake.collection_header {
                    let node = intake.position.node_id();
                    if group == collection_headers.len() {
                        collection_headers.push((node, [None, None]));
                        self.install_pending_collection_item(node)?;
                    }
                    if let StatementExpression::Retained(fragment) = &mut operand {
                        fragment.expected = ExpectedType::Infer;
                    }
                }

                match operand {
                    StatementExpression::Built(value) => {
                        (Ok(self.expression_builder.own(value)), None)
                    }
                    StatementExpression::Retained(fragment) => (
                        self.complete_items_inner(
                            fragment.items,
                            fragment.expected,
                            &fragment.value_mode,
                        ),
                        Some(fragment.suffix),
                    ),
                }
            };
            let value = if let Some(suffix) = suffix {
                if let Err(ExpressionParseError::DirectiveOperand(mut wait)) = result {
                    wait.frames
                        .push(DirectiveFrame::Numeric(Box::new(NumericFrame::Batch {
                            current: intake,
                            suffix,
                            remaining,
                            ranges: range_headers,
                            collections: collection_headers,
                        })));
                    return Err(ExpressionParseError::DirectiveOperand(wait));
                }
                let value = self.apply_suffix(result?, suffix)?;
                context
                    .template_ir_store
                    .borrow_mut()
                    .complete_numeric_template_operand(intake.source, value.id())?;
                value
            } else {
                result?
            };
            let expression = self.expression_builder.view_owned(value)?;
            if !self.progress.protected_typed_errors {
                validate_completed_typed_errors(expression)?;
            }
            if let Some((_, group)) = intake.range_header {
                let slot = intake.position.range_operand_slot().ok_or_else(|| {
                    invalid_template_intake(
                        "a range header grouped a position that is not one of its operands",
                    )
                })?;
                let operands = &mut range_headers[group].1;
                let operand = match slot {
                    RangeOperandSlot::Start => &mut operands[0],
                    RangeOperandSlot::End => &mut operands[1],
                    RangeOperandSlot::Step => &mut operands[2],
                };
                *operand = Some(value.id());
                continue;
            }
            if let Some(group) = intake.collection_header {
                let slot = match intake.position {
                    NumericTemplateIntakePosition::LoopCollectionIterable(_) => 0,
                    NumericTemplateIntakePosition::LoopCollectionStep(_) => 1,
                    _ => {
                        return Err(InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "a retained collection header grouped a position that is not one of its operands",
                        )
                        .into());
                    }
                };
                collection_headers[group].1[slot] = Some(value.id());
                continue;
            }
            if let NumericTemplateIntakePosition::Expression(node_id) = intake.position {
                let value = wrap_routed_operand(
                    self.context,
                    self.type_interner.environment(),
                    self.expression_builder,
                    node_id,
                    value,
                )?;
                install_completed_template_expression(
                    self.context,
                    self.type_interner.environment(),
                    self.expression_builder,
                    value,
                    node_id,
                    intake.site,
                )?;
                continue;
            }
            // A selector resolves its deferred pattern against the
            // completed subject's type here, outside the store borrow, because finishing a
            // selected field resolves through this body root.
            let pending_selector_pattern = self
                .context
                .template_ir_store
                .borrow_mut()
                .take_pending_selector_pattern(intake.position.node_id());
            let selector_pattern = match pending_selector_pattern {
                Some(pattern) => Some(finish_retained_selector_pattern(
                    *pattern,
                    self.expression_builder
                        .view_owned(value)?
                        .require_single(ValueReceiverContext::MatchScrutinee)?,
                    self,
                )?),
                None => None,
            };
            self.context
                .template_ir_store
                .borrow_mut()
                .install_completed_numeric_intake(intake.site, value.id(), selector_pattern)?;
        }

        for (header, operands, fast_math) in range_headers {
            self.context
                .template_ir_store
                .borrow_mut()
                .install_completed_numeric_range_header(
                    header,
                    operands,
                    fast_math,
                    self.type_interner,
                    self.expression_builder,
                    self.const_values,
                )
                .map_err(ExpressionParseError::from)?;
        }

        for (node, [iterable, step]) in collection_headers {
            let type_environment = self.type_interner.environment();
            self.context
                .template_ir_store
                .borrow_mut()
                .install_completed_collection_header(
                    node,
                    iterable,
                    step,
                    self.expression_builder,
                    type_environment,
                    self.const_values,
                )
                .map_err(ExpressionParseError::from)?;
        }
        Ok(())
    }

    /// Merge every copy/equality relationship into one origin class before any selection runs.
    fn link_alias_classes(&mut self) -> Result<(), ExpressionParseError> {
        let binding_count = self.progress.state.borrow().bindings().len();
        for index in 0..binding_count {
            let binding = NumericBindingId::from_dense_index(index)?;
            let mut state = self.progress.state.borrow_mut();
            let alias = match &state.binding(binding).recipe {
                Some(NumericRecipe::Alias { source, .. }) => Some(*source),
                _ => None,
            };
            if let Some(source) = alias {
                union_alias_classes(&mut state, binding, source);
            }
            let producer_count = match &state.binding(binding).recipe {
                Some(NumericRecipe::MultiBindSlot { producers, .. }) => producers.len(),
                _ => 0,
            };
            for producer_index in 0..producer_count {
                let source = match &state.binding(binding).recipe {
                    Some(NumericRecipe::MultiBindSlot { producers, .. }) => {
                        match producers[producer_index].kind {
                            PendingMultiBindProducerKind::Binding(source) => Some(source),
                            PendingMultiBindProducerKind::Raw(_)
                            | PendingMultiBindProducerKind::Forward => None,
                        }
                    }
                    _ => None,
                };
                if let Some(source) = source {
                    union_alias_classes(&mut state, binding, source);
                }
            }
        }
        Ok(())
    }

    fn resolve_bindings(&mut self) -> Result<(), ExpressionParseError> {
        let binding_count = self.progress.state.borrow().bindings().len();
        while self.progress.next_binding < binding_count {
            let binding = NumericBindingId::from_dense_index(self.progress.next_binding)?;
            let pending_catch = self
                .progress
                .state
                .borrow()
                .binding(binding)
                .policy
                .pending_catch;
            if !pending_catch {
                self.ensure_binding_resolved(binding)?;
            }
            self.progress.next_binding += 1;
        }
        Ok(())
    }

    /// Resolve one pending binding exactly once, on first demand.
    ///
    /// WHAT: a binding resolves from its retained recipe the first time anything needs its type:
    /// the body's own loop, an alias or element source, a forward operand, or a multi-bind slot.
    /// WHY: a dependency's type must be fixed before a dependent reads it, and an installed
    /// binding must never resolve twice.
    fn ensure_binding_resolved(
        &mut self,
        binding: NumericBindingId,
    ) -> Result<(), ExpressionParseError> {
        self.resolve_binding(binding, false)
    }

    fn resolve_binding(
        &mut self,
        binding: NumericBindingId,
        selecting_width: bool,
    ) -> Result<(), ExpressionParseError> {
        let pending = self
            .progress
            .bindings
            .get(binding.as_usize())
            .is_some_and(|slot| matches!(slot, BindingSlot::Pending));
        if pending {
            // Move the retained recipe out once: every path below consumes it, and nothing may
            // probe or re-resolve it afterwards. The slot enters `Resolving` first, so a cyclic
            // demand reads the seeded facts instead of taking the recipe again.
            let shape = binding_known_shape(&self.progress.state.borrow(), binding);
            self.progress.bindings[binding.as_usize()] =
                BindingSlot::Resolving(ResolvingBinding { shape, seed: None });
            let recipe = self
                .progress
                .state
                .borrow_mut()
                .take_binding_recipe(binding)?;
            let row = self.progress.state.borrow().binding(binding).clone();
            // Completion resolves a recipe long after its statement parser restored the enclosing
            // set. Re-activate the set captured with the recipe for every nested resolution this
            // binding performs; the guard restores the caller's set on every exit path.
            let context = self.context;
            let _policy = context.enter_numeric_policy(row.policy);
            let resolved = match recipe {
                NumericRecipe::Raw { items, family } => {
                    let recipe_span = items
                        .first()
                        .map(|item| item.source_span(self.expression_builder))
                        .transpose()?
                        .flatten();
                    // A numeric receiver types the raw leaves; without one the authored family
                    // default does. The literal destination is never the binding's final type:
                    // a comparison completes into `Bool` and integer division into `F64` even
                    // when the leaves materialised in `I32`, so the computed result is recorded
                    // and the receivers are validated against it.
                    // A fragment whose own operators fix the result (comparison, whole division) is
                    // not typed by a fixed literal destination: it resolves through the ordinary
                    // peer machinery, where the completed division result supplies the eligible
                    // local peer that types its adjacent raw literal, so `1 / 2 / 3` and
                    // `1 / 2 + 1` stay F64 instead of mixing a completed F64 result with an I32
                    // leaf. A receiver still never types those leaves; it validates the result.
                    let fixed_result = crate::compiler_frontend::ast::numeric_construction::raw_fragment_result_is_independently_fixed(
                        &items,
                        family,
                    );
                    let receiver_destination = {
                        let mut state = self.progress.state.borrow_mut();
                        resolve_raw_binding(
                            &mut state,
                            binding,
                            family,
                            recipe_span,
                            self.type_interner.environment(),
                            fixed_result,
                        )?
                    };
                    let destination = match receiver_destination {
                        Some(receiver_type_id) => ExpectedType::NumericLiteral(receiver_type_id),
                        None if fixed_result => ExpectedType::Infer,
                        None => ExpectedType::NumericLiteral(family.default_type_id()),
                    };
                    let value = DirectiveFrame::retain(
                        self.complete_items(items, destination, &row.value_mode),
                        || {
                            DirectiveFrame::Numeric(Box::new(NumericFrame::Binding(
                                binding,
                                recipe_span,
                            )))
                        },
                    )?;
                    // Binding initializers and template intakes are closed receiving sites: an enclosing
                    // catch never handles an independent initializer, so the completed value is validated
                    // before it is accepted or installed.
                    self.finish_numeric_binding(binding, &row, recipe_span, value)?
                }
                NumericRecipe::Directed { items, .. } => {
                    let recipe_span = items
                        .first()
                        .map(|item| item.source_span(self.expression_builder))
                        .transpose()?
                        .flatten();
                    // Only the initializer's own annotation is an immediate receiver. A later class
                    // witness never types these raw leaves; the acceptance check below validates
                    // the completed value against it.
                    let destination = directed_annotation_destination(
                        &self.progress.state.borrow(),
                        self.type_interner.environment(),
                        binding,
                    )
                    .map_or(ExpectedType::Infer, ExpectedType::NumericLiteral);
                    let value = DirectiveFrame::retain(
                        self.complete_items(items, destination, &row.value_mode),
                        || {
                            DirectiveFrame::Numeric(Box::new(NumericFrame::Binding(
                                binding,
                                recipe_span,
                            )))
                        },
                    )?;
                    self.finish_numeric_binding(binding, &row, recipe_span, value)?
                }
                NumericRecipe::RangeCounter { range } => {
                    // The counter's type is the iteration domain selected by its completed bounds.
                    // The shared range policy selected it while building the spec, so it resolves
                    // here in the binding pass, before any later row that reads it, and never by
                    // resuming the loop construct (its body may read the counter).
                    let recipe_span = range.span.or(row.binding_span);
                    // This binding computes the header's types, not the error boundary of its owning template.
                    let deferred_owner = self
                        .context
                        .template_ir_store
                        .borrow()
                        .deferred_template_owns_counter_errors(
                            self.context.numeric_domain_id(),
                            binding,
                        );
                    let previous = self.progress.protected_typed_errors;
                    self.progress.protected_typed_errors |= deferred_owner;
                    let spec = self.complete_range_spec(*range, selecting_width.then_some(binding));
                    self.progress.protected_typed_errors = previous;
                    let spec = DirectiveFrame::retain(spec, || {
                        DirectiveFrame::Numeric(Box::new(NumericFrame::RangeBinding(
                            binding,
                            recipe_span,
                            deferred_owner,
                        )))
                    })?;
                    self.finish_range_binding(binding, &row, recipe_span, deferred_owner, spec)?
                }
                NumericRecipe::MultiBindSlot {
                    producers,
                    preceding_explicit,
                    ..
                } => {
                    let type_id =
                        self.resolve_multi_bind_slot(binding, producers, preceding_explicit)?;
                    ResolvedBinding::new(type_id, absent_declaration(&row, type_id))
                }
                NumericRecipe::Alias { source, is_copy } => {
                    let source_facts = self.binding_use_facts(source)?;
                    let type_id = source_facts.type_id;
                    let value = {
                        let expressions = &mut *self.expression_builder;
                        alias_value(
                            &row,
                            source_facts.declaration_id,
                            &source_facts.value_mode,
                            type_id,
                            is_copy,
                            expressions,
                        )?
                    };
                    let value = self.coerce_to_binding_annotation(binding, value)?;
                    let declaration = declaration_for(&row, value, self.expression_builder)?;
                    ResolvedBinding::new(
                        self.expression_builder.view_owned(value)?.value_type_id()?,
                        declaration,
                    )
                }
                NumericRecipe::CollectionElement { element: shape }
                | NumericRecipe::CaughtError { shape }
                | NumericRecipe::PatternPayload { shape } => {
                    // The loop, protected call or matched subject supplies the value.
                    // The binding owns its type but has no initializer to execute.
                    let type_id = DirectiveFrame::retain(self.materialise_shape(shape), || {
                        DirectiveFrame::Numeric(Box::new(NumericFrame::ShapeBinding(
                            binding, shape,
                        )))
                    })?;
                    ResolvedBinding::new(type_id, absent_declaration(&row, type_id))
                }
            };
            self.install_binding(binding, resolved)?;
        }
        Ok(())
    }

    fn resume_numeric_binding(&mut self) -> Result<(), ExpressionParseError> {
        let frame = take_numeric_frame(self.context)?;
        let binding = match &frame {
            NumericFrame::Binding(id, _)
            | NumericFrame::RangeBinding(id, ..)
            | NumericFrame::MultiSlot(id, _)
            | NumericFrame::ShapeBinding(id, _) => *id,
            _ => return Err(DirectiveFrame::wrong_owner().into()),
        };
        let row = self.progress.state.borrow().binding(binding).clone();
        let _policy = self.context.enter_numeric_policy(row.policy);
        let resolved = match frame {
            NumericFrame::Binding(_, recipe_span) => {
                let value = DirectiveFrame::retain(self.resume_expression(), || {
                    DirectiveFrame::Numeric(Box::new(NumericFrame::Binding(binding, recipe_span)))
                })?
                .into_value()?;
                self.finish_numeric_binding(binding, &row, recipe_span, value)?
            }
            NumericFrame::RangeBinding(_, span, deferred_owner) => {
                self.resume_range_binding(binding, &row, span, deferred_owner)?
            }
            NumericFrame::MultiSlot(_, progress) => {
                let ty = self.resume_multi_slot(binding, progress)?;
                ResolvedBinding::new(ty, absent_declaration(&row, ty))
            }
            NumericFrame::ShapeBinding(_, shape) => {
                let result = self
                    .resume_settle_forward_producers(shape)
                    .and_then(|()| self.materialise_shape(shape));
                let ty = DirectiveFrame::retain(result, || {
                    DirectiveFrame::Numeric(Box::new(NumericFrame::ShapeBinding(binding, shape)))
                })?;
                ResolvedBinding::new(ty, absent_declaration(&row, ty))
            }
            _ => unreachable!(),
        };
        self.install_binding(binding, resolved)
    }

    fn resume_range_binding(
        &mut self,
        binding: NumericBindingId,
        row: &PendingBindingRow,
        span: Option<SourceSpan>,
        deferred_owner: bool,
    ) -> Result<ResolvedBinding, ExpressionParseError> {
        let previous = self.progress.protected_typed_errors;
        self.progress.protected_typed_errors |= deferred_owner;
        let result = self.resume_range_spec();
        self.progress.protected_typed_errors = previous;
        let spec = DirectiveFrame::retain(result, || {
            DirectiveFrame::Numeric(Box::new(NumericFrame::RangeBinding(
                binding,
                span,
                deferred_owner,
            )))
        })?;
        self.finish_range_binding(binding, row, span, deferred_owner, spec)
    }

    fn finish_range_binding(
        &mut self,
        binding: NumericBindingId,
        row: &PendingBindingRow,
        span: Option<SourceSpan>,
        deferred_owner: bool,
        spec: RangeLoopSpec,
    ) -> Result<ResolvedBinding, ExpressionParseError> {
        let computed = crate::compiler_frontend::ast::statements::loop_headers::range_binding_type(
            &spec,
            self.type_interner.environment(),
        );
        accept_forward_binding_result(
            &mut self.progress.state.borrow_mut(),
            binding,
            computed,
            span,
        )?;
        self.progress.range_specs[binding.as_usize()] = Some(spec);
        let resolved = ResolvedBinding::new(computed, absent_declaration(row, computed));
        if !deferred_owner {
            self.install_bound_template_range_headers(binding, &resolved)?;
        }
        Ok(resolved)
    }

    fn finish_numeric_binding(
        &mut self,
        binding: NumericBindingId,
        row: &PendingBindingRow,
        recipe_span: Option<SourceSpan>,
        value: OwnedExpr,
    ) -> Result<ResolvedBinding, ExpressionParseError> {
        validate_completed_typed_errors(self.expression_builder.view_owned(value)?)?;
        let computed = self
            .expression_builder
            .view_owned(value)?
            .require_single(ValueReceiverContext::Declaration)?;
        {
            let mut state = self.progress.state.borrow_mut();
            accept_forward_binding_result(&mut state, binding, computed, recipe_span)?;
        }
        let value = self.coerce_to_binding_annotation(binding, value)?;
        let declaration = declaration_for(row, value, self.expression_builder)?;
        Ok(ResolvedBinding::new(
            self.expression_builder.view_owned(value)?.value_type_id()?,
            declaration,
        ))
    }

    /// Apply a pending binding's declared annotation to its completed initializer.
    ///
    /// WHAT: coerces the completed value once through the ordinary explicit-type boundary to the
    ///       binding's annotated type, such as `T?` around a constructed `T`. A binding without a
    ///       recorded annotation, or whose value already has that type, keeps its value unchanged.
    /// WHY: reads of an annotated binding already present the annotated type, so the stored
    ///      declaration must hold it too. The constructor keeps its own type and the receiving
    ///      context performs the one wrap; aggregates are never rewritten recursively.
    fn coerce_to_binding_annotation(
        &mut self,
        binding: NumericBindingId,
        value: OwnedExpr,
    ) -> Result<OwnedExpr, ExpressionParseError> {
        let Some(annotated) = binding_annotation_type(&self.progress.state.borrow(), binding)
        else {
            return Ok(value);
        };
        let value = coerce_expression_to_explicit_type_boundary(
            value,
            annotated,
            self.type_interner.environment(),
            TypeMismatchContext::Declaration,
            self.expression_builder,
        )?;
        Ok(value)
    }

    /// Select an inferred multi-bind slot from its real retained producers.
    ///
    /// WHAT: a direct binding shares the numeric equality class, a raw origin uses its receiver or
    ///       authored family, and a forward expression completes naturally: no later receiver
    ///       supplies its literal destination, and its result is validated against the slot.
    /// WHY: later reads need the slot in the ordinary pending frame, while every producer's result
    ///      remains owned by its expression and moves into its authored branch exactly once.
    fn resolve_multi_bind_slot(
        &mut self,
        binding: NumericBindingId,
        producers: Vec<PendingMultiBindProducer>,
        preceding_explicit: Vec<(PendingMultiBindProducer, TypeId)>,
    ) -> Result<TypeId, ExpressionParseError> {
        let first_explicit =
            preceding_explicit
                .iter()
                .copied()
                .enumerate()
                .find(|(_, (producer, _))| {
                    !self
                        .progress
                        .state
                        .borrow()
                        .is_then_value_completed(producer.continuation, producer.value_index)
                });
        if let Some((index, (producer, slot_type))) = first_explicit {
            let progress = MultiSlotProgress {
                preceding_explicit,
                preceding_next: index + 1,
                producers,
                next: 0,
                active: MultiSlotActive::Explicit(producer, slot_type),
                selected: None,
                accepted: false,
            };
            return self.finish_multi_slot(binding, progress, false);
        }
        self.finish_inferred_multi_bind_slot(binding, producers)
    }

    fn finish_inferred_multi_bind_slot(
        &mut self,
        binding: NumericBindingId,
        producers: Vec<PendingMultiBindProducer>,
    ) -> Result<TypeId, ExpressionParseError> {
        let direct_source = producers.iter().find_map(|producer| match producer.kind {
            PendingMultiBindProducerKind::Binding(source) => Some((source, producer.span)),
            PendingMultiBindProducerKind::Raw(_) | PendingMultiBindProducerKind::Forward => None,
        });
        let selected = if let Some((source, span)) = direct_source {
            let type_id = self.binding_use_type(source)?;
            accept_forward_binding_result(
                &mut self.progress.state.borrow_mut(),
                binding,
                type_id,
                span,
            )?;
            Some((type_id, span))
        } else {
            None
        };
        if let Some((index, producer)) =
            producers.iter().copied().enumerate().find(|(_, producer)| {
                matches!(producer.kind, PendingMultiBindProducerKind::Forward)
            })
        {
            let progress = MultiSlotProgress {
                preceding_explicit: Vec::new(),
                preceding_next: 0,
                producers,
                next: index + 1,
                active: MultiSlotActive::Inferred(producer),
                selected,
                accepted: direct_source.is_some(),
            };
            return self.finish_multi_slot(binding, progress, false);
        }
        if let Some((type_id, _)) = selected {
            self.apply_multi_bind_raw_receivers(&producers, type_id)?;
            return Ok(type_id);
        }

        let Some(producer) = producers.first().copied() else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "an inferred multi-bind target had no retained producer route",
            )
            .into());
        };
        let PendingMultiBindProducerKind::Raw(family) = producer.kind else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "a direct multi-bind producer was not selected as its slot origin",
            )
            .into());
        };
        let receiver_destination = {
            let mut state = self.progress.state.borrow_mut();
            resolve_raw_binding(
                &mut state,
                binding,
                family,
                producer.span,
                self.type_interner.environment(),
                false,
            )?
        };
        let type_id = receiver_destination.unwrap_or_else(|| family.default_type_id());
        {
            let mut state = self.progress.state.borrow_mut();
            accept_forward_binding_result(&mut state, binding, type_id, producer.span)?;
        }
        if receiver_destination.is_some() {
            self.apply_multi_bind_raw_receivers(&producers, type_id)?;
        }
        Ok(type_id)
    }

    fn resume_multi_slot(
        &mut self,
        binding: NumericBindingId,
        progress: MultiSlotProgress,
    ) -> Result<TypeId, ExpressionParseError> {
        self.finish_multi_slot(binding, progress, true)
    }

    fn finish_multi_slot(
        &mut self,
        binding: NumericBindingId,
        mut progress: MultiSlotProgress,
        mut resuming: bool,
    ) -> Result<TypeId, ExpressionParseError> {
        loop {
            match progress.active {
                MultiSlotActive::Explicit(producer, slot_type) => {
                    let expected =
                        numeric_witness_type(slot_type, self.type_interner.environment())
                            .map_or(ExpectedType::Infer, ExpectedType::NumericLiteral);
                    let result = if resuming {
                        self.resume_multi_bind_forward_producer(producer)
                    } else {
                        self.complete_multi_bind_forward_producer(producer, expected)
                    };
                    match result {
                        Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                            wait.frames.push(DirectiveFrame::Numeric(Box::new(
                                NumericFrame::MultiSlot(binding, progress),
                            )));
                            return Err(ExpressionParseError::DirectiveOperand(wait));
                        }
                        result => {
                            result?;
                        }
                    }
                    let next_explicit = progress.preceding_explicit[progress.preceding_next..]
                        .iter()
                        .copied()
                        .enumerate()
                        .find(|(_, (producer, _))| {
                            !self.progress.state.borrow().is_then_value_completed(
                                producer.continuation,
                                producer.value_index,
                            )
                        });
                    if let Some((offset, (producer, slot_type))) = next_explicit {
                        progress.preceding_next += offset + 1;
                        progress.active = MultiSlotActive::Explicit(producer, slot_type);
                        resuming = false;
                        continue;
                    }
                    return self.finish_inferred_multi_bind_slot(binding, progress.producers);
                }
                MultiSlotActive::Inferred(producer) => {
                    let result = if resuming {
                        self.resume_multi_bind_forward_producer(producer)
                    } else {
                        self.complete_multi_bind_forward_producer(producer, ExpectedType::Infer)
                    };
                    let type_id = match result {
                        Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                            wait.frames.push(DirectiveFrame::Numeric(Box::new(
                                NumericFrame::MultiSlot(binding, progress),
                            )));
                            return Err(ExpressionParseError::DirectiveOperand(wait));
                        }
                        result => result?,
                    };
                    if progress.selected.is_none() {
                        progress.selected = Some((type_id, producer.span));
                    }
                    let next = progress.producers[progress.next..]
                        .iter()
                        .copied()
                        .enumerate()
                        .find(|(_, producer)| {
                            matches!(producer.kind, PendingMultiBindProducerKind::Forward)
                        });
                    if let Some((offset, producer)) = next {
                        progress.next += offset + 1;
                        progress.active = MultiSlotActive::Inferred(producer);
                        resuming = false;
                        continue;
                    }
                    let (type_id, span) = progress.selected.ok_or_else(|| {
                        InfrastructureFailure::internal(
                            CompilerStage::AstConstruction,
                            "a retained multi-bind forward producer disappeared during slot resolution",
                        )
                    })?;
                    if !progress.accepted {
                        accept_forward_binding_result(
                            &mut self.progress.state.borrow_mut(),
                            binding,
                            type_id,
                            span,
                        )?;
                    }
                    self.apply_multi_bind_raw_receivers(&progress.producers, type_id)?;
                    return Ok(type_id);
                }
            }
        }
    }

    fn apply_multi_bind_raw_receivers(
        &mut self,
        producers: &[PendingMultiBindProducer],
        type_id: TypeId,
    ) -> Result<(), ExpressionParseError> {
        for producer in producers {
            if matches!(producer.kind, PendingMultiBindProducerKind::Raw(_)) {
                self.progress
                    .state
                    .borrow_mut()
                    .set_then_value_expected_type(
                        producer.continuation,
                        producer.value_index,
                        type_id,
                    )?;
            }
        }
        Ok(())
    }

    /// Complete one forward producer without turning its expression result into a raw origin.
    ///
    /// The destination is an immediate receiver's numeric literal, or `Infer` for an inferred
    /// slot. The ordinary expression owner still computes and validates the result before it
    /// returns to the authored `then` slot.
    fn complete_multi_bind_forward_producer(
        &mut self,
        producer: PendingMultiBindProducer,
        expected: ExpectedType,
    ) -> Result<TypeId, ExpressionParseError> {
        // A nested `then` producer can complete directly during slot resolution, bypassing the
        // continuation guard in `resolve_continuation`. Restore the producing statement's captured
        // mode around its expression completion just as the ordinary continuation path does.
        let policy = self
            .progress
            .state
            .borrow()
            .continuation_policy(producer.continuation)?;
        let context = self.context;
        let _policy = context.enter_numeric_policy(policy);
        let expression = {
            let mut state = self.progress.state.borrow_mut();
            state.take_then_value(producer.continuation, producer.value_index)?
        };
        let expression = match expression {
            StatementExpression::Built(expression) => StatementExpression::Built(expression),
            StatementExpression::Retained(mut deferred) => {
                deferred.expected = expected;
                StatementExpression::Retained(deferred)
            }
        };
        let expression = self.resolve_protected_statement_expression(expression)?;
        self.finish_multi_bind_forward_producer(producer, expression)
    }

    fn resume_multi_bind_forward_producer(
        &mut self,
        producer: PendingMultiBindProducer,
    ) -> Result<TypeId, ExpressionParseError> {
        let policy = self
            .progress
            .state
            .borrow()
            .continuation_policy(producer.continuation)?;
        let context = self.context;
        let _policy = context.enter_numeric_policy(policy);
        let expression = self.resume_protected_statement_expression()?;
        self.finish_multi_bind_forward_producer(producer, expression)
    }

    fn finish_multi_bind_forward_producer(
        &mut self,
        producer: PendingMultiBindProducer,
        expression: OwnedExpr,
    ) -> Result<TypeId, ExpressionParseError> {
        let type_id = self
            .expression_builder
            .view_owned(expression)?
            .require_single(ValueReceiverContext::Then)?;
        self.progress.state.borrow_mut().complete_then_value(
            producer.continuation,
            producer.value_index,
            expression.id(),
        )?;
        Ok(type_id)
    }

    /// Upgrade the pending frame slot in place and record the resolved binding.
    fn install_binding(
        &mut self,
        binding: NumericBindingId,
        resolved: ResolvedBinding,
    ) -> Result<(), ExpressionParseError> {
        // A cyclic use already read this binding's seeded storage type, and the forward producers
        // that consumed it were checked against that type. Checking before the frame upgrade keeps
        // a violated invariant from leaving a half-installed slot.
        let seeded = match &self.progress.bindings[binding.as_usize()] {
            BindingSlot::Resolving(resolving) => resolving.seed,
            BindingSlot::Pending | BindingSlot::Resolved(_) => None,
        };
        if seeded.is_some_and(|seeded| seeded != resolved.type_id) {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "a cyclic numeric binding completed with a storage type other than its seeded type",
            )
            .into());
        }
        // Name-addressed upgrade: the frame slot is found by the authored binding name plus the
        // owning domain and the pending ID, so a same-named slot from another domain cannot be
        // replaced and the resolved declaration lands in the slot the parse created.
        let (frame, name) = {
            let state = self.progress.state.borrow();
            let row = state.binding(binding);
            (row.frame, row.name)
        };
        let domain = self.progress.state.borrow().domain_id();
        let declaration = Rc::new(
            resolved
                .declaration
                .as_ref()
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "a resolved binding reached its frame slot after its declaration payload moved",
                    )
                })?
                .to_owned(),
        );
        let mut arena = self.context.arena.borrow_mut();
        if !self.context.unparsed_closures.borrow().is_empty() {
            arena.publish_completed_numeric((domain, binding), Rc::clone(&declaration));
        }
        let upgraded =
            arena
                .frame_mut(frame)
                .upgrade_pending_numeric_var(name, domain, binding, declaration);
        if !upgraded {
            return Err(InfrastructureFailure::internal(CompilerStage::AstConstruction,
                "numeric construction completion found no pending frame slot for a resolved binding",
            )
            .into());
        }
        self.progress.bindings[binding.as_usize()] = BindingSlot::Resolved(resolved);
        Ok(())
    }

    fn resolved_type(&self, binding: NumericBindingId) -> Result<TypeId, ExpressionParseError> {
        Ok(self.resolved_entry(binding)?.type_id)
    }

    /// Take one resolved binding's completed declaration for its single owning AST position.
    ///
    /// WHAT: moves the payload out; a second take is a broken invariant.
    /// WHY: each completed declaration belongs to exactly one authored position (its variable
    ///      declaration node, or a range loop's iterator bindings), and every other consumer
    ///      reads the retained metadata instead of a second declaration tree.
    fn take_declaration(
        &mut self,
        binding: NumericBindingId,
    ) -> Result<Declaration, ExpressionParseError> {
        let declaration = match self.progress.bindings.get_mut(binding.as_usize()) {
            Some(BindingSlot::Resolved(resolved)) => resolved.declaration.take(),
            _ => None,
        };
        declaration.ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "a numeric binding's completed declaration moved to a second AST position",
            )
            .into()
        })
    }

    fn resolved_entry(
        &self,
        binding: NumericBindingId,
    ) -> Result<&ResolvedBinding, ExpressionParseError> {
        match self.progress.bindings.get(binding.as_usize()) {
            Some(BindingSlot::Resolved(resolved)) => Ok(resolved),
            _ => Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "numeric construction completion used a resolved binding before it resolved",
            )
            .into()),
        }
    }

    /// Resume one retained continuation, storing its nodes for its authored position.
    ///
    /// WHAT: takes the construction record exactly once and records one explicit
    ///       unresolved/resolving/completed/consumed state for it.
    /// WHY: authored body drafts pull continuations at their positions, while retained recipes
    ///      may pull dependencies first; the state prevents replay and double-splicing.
    fn resolve_continuation(
        &mut self,
        id: NumericContinuationId,
    ) -> Result<(), ExpressionParseError> {
        let index = id.as_usize();
        match self.progress.resumed.get(index) {
            Some(ContinuationResolution::Completed(_) | ContinuationResolution::Consumed) => {
                return Ok(());
            }
            Some(ContinuationResolution::Resolving) => {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "numeric construction completion resumed a continuation that was still being \
                     resumed; the retained statement graph is not acyclic",
                )
                .into());
            }
            Some(ContinuationResolution::Unresolved) => {}
            None => {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "numeric construction completion addressed a continuation outside its own \
                     dense table",
                )
                .into());
            }
        }
        self.progress.resumed[index] = ContinuationResolution::Resolving;
        let Some(retained) = self.progress.state.borrow_mut().take_continuation(id) else {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "numeric construction completion requested a continuation that was already taken",
            )
            .into());
        };
        let context = self.context;
        let _policy = context.enter_numeric_policy(retained.policy);
        let result = match retained.continuation {
            NumericContinuation::Binding(c) => self.resume_binding(c),
            NumericContinuation::Assignment(AssignmentContinuation {
                target,
                value,
                span,
                scope,
            }) => self.resume_assignment(target, None, value, span, scope),
            NumericContinuation::CompoundAssignment(CompoundAssignmentContinuation {
                target,
                operator,
                value,
                span,
                scope,
            }) => self.resume_assignment(target, Some(operator), value, span, scope),
            NumericContinuation::ExpressionStatement(c) => self.resume_expression_statement(c),
            NumericContinuation::Return(c) => self.resume_return(c),
            NumericContinuation::ThenValue(c) => {
                let resolved = self.progress.resolved_value_slots.last().cloned().flatten();
                super::value_production::complete_retained_then_value(c, resolved.as_deref(), self)
                    .map(|node| vec![node])
            }
            NumericContinuation::MultiBind(c) => self.resume_multi_bind(c),
            NumericContinuation::Assertion(c) => self.resume_assertion(*c),
            NumericContinuation::Construct(c) => self.resume_construct(*c),
        };
        let nodes = DirectiveFrame::retain(result, || {
            DirectiveFrame::Numeric(Box::new(NumericFrame::Continuation(retained.policy)))
        })?;
        self.progress.resumed[index] = ContinuationResolution::Completed(nodes);
        Ok(())
    }

    fn resume_binding(
        &mut self,
        continuation: BindingContinuation,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        // The completed declaration moves into its single authored position; later uses read the
        // retained metadata and the ready frame slot.
        let declaration = self.take_declaration(continuation.binding)?;
        Ok(vec![AstNode {
            kind: NodeKind::VariableDeclaration(declaration),
            span: continuation.span,
            scope: continuation.scope,
        }])
    }

    /// Resolve one retained assignment target into the facts both mutation lanes need.
    ///
    /// WHAT: the target place, the authored declaration value mode and the declaration span.
    /// WHY: a ready target already carries its facts and a pending target's facts come from its
    ///      resolved binding row, so both lanes resume through one path with one mutability rule.
    fn assignment_target_facts(
        &mut self,
        target: DeferredAssignmentTarget,
    ) -> Result<(PlaceId, ValueMode, Option<SourceSpan>), ExpressionParseError> {
        match target {
            DeferredAssignmentTarget::Ready {
                target,
                declaration_value_mode,
                declaration_span,
            } => Ok((target, declaration_value_mode, declaration_span)),
            DeferredAssignmentTarget::Retained {
                target,
                declaration_value_mode,
                declaration_span,
            } => {
                let expression =
                    self.resolve_statement_expression(StatementExpression::Retained(target))?;
                let Some(place) =
                    place_expression_from_expression(self.expression_builder, expression)?
                else {
                    self.expression_builder
                        .view_owned(expression)?
                        .require_single(ValueReceiverContext::ReceiverBase)?;
                    return Err(names_declarations::invalid_assignment_target(
                        InvalidAssignmentTargetReason::TemporaryNotAssignable,
                        None,
                        None,
                        None,
                        self.expression_builder.view_owned(expression)?.span(),
                    )
                    .into());
                };
                Ok((place, declaration_value_mode, declaration_span))
            }
            DeferredAssignmentTarget::Pending(pending) => {
                let place = self.pending_place(&pending)?;
                let (value_mode, declaration_span) = {
                    let resolved = self.resolved_entry(pending.binding)?;
                    (resolved.value_mode.to_owned(), resolved.binding_span)
                };
                Ok((place, value_mode, declaration_span))
            }
        }
    }

    fn resume_assignment(
        &mut self,
        target: DeferredAssignmentTarget,
        operator: Option<Operator>,
        value: StatementExpression,
        span: Option<SourceSpan>,
        scope: PathId,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        let (target, mode, declaration_span) = self.assignment_target_facts(target)?;
        if !place_expression_is_mutable(self.expression_builder.place(target)?) {
            return Err(immutable_binding_diagnostic(declaration_span, span).into());
        }
        let ty = self.expression_builder.place(target)?.metadata().type_id;
        let result = self.complete_mutation_value(value, ty, operator);
        self.finish_assignment(target, operator.map(|op| (op, mode)), span, scope, result)
    }

    fn finish_assignment(
        &mut self,
        target: PlaceId,
        compound: Option<(Operator, ValueMode)>,
        span: Option<SourceSpan>,
        scope: PathId,
        result: Result<OwnedExpr, ExpressionParseError>,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        if let Err(ExpressionParseError::DirectiveOperand(mut wait)) = result {
            wait.frames
                .push(DirectiveFrame::Numeric(Box::new(NumericFrame::Assignment(
                    target, compound, span, scope,
                ))));
            return Err(ExpressionParseError::DirectiveOperand(wait));
        }
        let rhs = result?;
        let target_type_id = self.expression_builder.place(target)?.metadata().type_id;
        let value = if let Some((operator, declaration_value_mode)) = compound {
            evaluate_compound_assignment_with_ready_rhs(CompoundAssignmentReadyInput {
                declaration_value_mode: &declaration_value_mode,
                target,
                target_type_id,
                operator,
                rhs,
                context: self.context,
                type_interner: self.type_interner,
                expression_builder: self.expression_builder,
                const_values: self.const_values,
                string_table: self.string_table,
                path_fork: self.path_fork,
            })?
        } else {
            coerce_expression_to_explicit_type_boundary(
                rhs,
                target_type_id,
                self.type_interner.environment(),
                TypeMismatchContext::Assignment,
                self.expression_builder,
            )?
        };
        Ok(vec![AstNode {
            kind: NodeKind::Assignment {
                target,
                value: value.id(),
            },
            span,
            scope,
        }])
    }

    fn resume_expression_statement(
        &mut self,
        continuation: ExpressionStatementContinuation,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        let result = self.complete_statement_expression_outcome(
            continuation.expression,
            TypeMismatchContext::General,
        );
        self.finish_statement(
            result,
            continuation.in_statement_match_arm,
            continuation.span,
            continuation.scope,
        )
    }

    fn finish_statement(
        &mut self,
        result: Result<CompletedExpression, ExpressionParseError>,
        in_arm: bool,
        span: Option<SourceSpan>,
        scope: PathId,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        match DirectiveFrame::retain(result, || {
            DirectiveFrame::Numeric(Box::new(NumericFrame::Statement(in_arm, span, scope)))
        })? {
            CompletedExpression::Value(expression) => {
                validate_resumed_statement_expression(
                    self.expression_builder.view_owned(expression)?,
                    in_arm,
                )?;
                Ok(vec![AstNode {
                    kind: NodeKind::ExpressionStatement(expression.id()),
                    span,
                    scope,
                }])
            }
            CompletedExpression::NeverCall(never_call) => Ok(vec![AstNode {
                kind: NodeKind::NeverCall(never_call),
                span,
                scope,
            }]),
        }
    }

    /// Resume one retained multi-bind statement after its actual producer slots resolve.
    ///
    /// WHAT: rebuilds the authored targets, supplies numeric receivers to eligible raw and
    ///       forward `then` producers, and completes the retained block under its original contract.
    /// WHY: raw literal leaves need their selected type before fallback, while forward expression
    ///      results and the value block's inference still complete through their ordinary owners.
    fn resume_multi_bind(
        &mut self,
        continuation: MultiBindContinuation,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        let MultiBindContinuation {
            targets: deferred_targets,
            producer_routes,
            value: deferred_value,
            span,
            scope,
        } = continuation;
        let mut targets = Vec::with_capacity(deferred_targets.len());
        let mut apply_receiver_routes = Vec::with_capacity(deferred_targets.len());
        for deferred_target in deferred_targets {
            match deferred_target {
                DeferredMultiBindTarget::Ready(target) => {
                    apply_receiver_routes.push(true);
                    targets.push(target);
                }
                DeferredMultiBindTarget::Pending {
                    binding,
                    kind,
                    span,
                    producer_resolves_type,
                } => {
                    apply_receiver_routes.push(!producer_resolves_type);
                    let (id, value_mode) = {
                        let state = self.progress.state.borrow();
                        let row = state.binding(binding);
                        (row.path, row.value_mode.to_owned())
                    };
                    let type_id = self.resolved_type(binding)?;
                    targets.push(MultiBindTarget {
                        id,
                        type_id,
                        value_mode,
                        kind,
                        span,
                    });
                }
            }
        }

        self.finish_multi_routes(MultiRouteProgress {
            targets,
            apply_receiver_routes,
            routes: producer_routes.into_iter(),
            value: deferred_value,
            span,
            scope,
            active: None,
        })
    }

    fn resume_multi_routes(
        &mut self,
        progress: MultiRouteProgress,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        self.finish_multi_routes(progress)
    }

    fn finish_multi_routes(
        &mut self,
        mut progress: MultiRouteProgress,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        if let Some(producer) = progress.active {
            match self.resume_multi_bind_forward_producer(producer) {
                Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                    wait.frames.push(DirectiveFrame::Numeric(Box::new(
                        NumericFrame::MultiRoutes(progress),
                    )));
                    return Err(ExpressionParseError::DirectiveOperand(wait));
                }
                result => {
                    result?;
                }
            }
            progress.active = None;
        }
        while let Some((slot_index, producer)) = progress.routes.next() {
            let Some(apply_receiver) = progress.apply_receiver_routes.get(slot_index).copied()
            else {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "a retained multi-bind producer addressed a slot outside its targets",
                )
                .into());
            };
            if !apply_receiver {
                continue;
            }
            let type_id = progress.targets[slot_index].type_id;
            let Some(receiver_type_id) =
                numeric_witness_type(type_id, self.type_interner.environment())
            else {
                continue;
            };
            match producer.kind {
                PendingMultiBindProducerKind::Raw(_) => {
                    self.progress
                        .state
                        .borrow_mut()
                        .set_then_value_expected_type(
                            producer.continuation,
                            producer.value_index,
                            receiver_type_id,
                        )?;
                }
                PendingMultiBindProducerKind::Forward => {
                    if self
                        .progress
                        .state
                        .borrow()
                        .is_then_value_completed(producer.continuation, producer.value_index)
                    {
                        continue;
                    }
                    match self.complete_multi_bind_forward_producer(
                        producer,
                        ExpectedType::NumericLiteral(receiver_type_id),
                    ) {
                        Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                            progress.active = Some(producer);
                            wait.frames.push(DirectiveFrame::Numeric(Box::new(
                                NumericFrame::MultiRoutes(progress),
                            )));
                            return Err(ExpressionParseError::DirectiveOperand(wait));
                        }
                        result => {
                            result?;
                        }
                    }
                }
                PendingMultiBindProducerKind::Binding(_) => {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "a retained multi-bind receiver route contained a direct binding producer",
                    )
                    .into());
                }
            }
        }
        let MultiRouteProgress {
            targets,
            value: deferred_value,
            span,
            scope,
            ..
        } = progress;
        let catch = matches!(deferred_value, DeferredMultiBindValue::Catch { .. });
        let result = match deferred_value {
            DeferredMultiBindValue::Ready(value) => Ok(self.expression_builder.own(value)),
            DeferredMultiBindValue::Call(call) => self.complete_deferred_expression(*call),
            DeferredMultiBindValue::Catch {
                handler,
                success_slot_count,
            } => {
                if targets.len() != success_slot_count {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "a retained catch-protected multi-bind call produced a different number of \
                         result slots than its parsed signature declared",
                    )
                    .into());
                }
                crate::compiler_frontend::ast::statements::fallible_handling::complete_deferred_catch_handler(
                    *handler,
                    self,
                )
            }
            DeferredMultiBindValue::RetainedExpression { deferred, .. } => {
                let DeferredNumericExpression {
                    mut items,
                    expected,
                    value_mode,
                    span: _,
                    suffix: _,
                } = *deferred;
                let Some(deferred_item) = single_operand_mut(&mut items) else {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "a retained multi-bind value block lost its single deferred value item",
                    )
                    .into());
                };
                let ExpressionRpnItem::PendingNumericExpression { expression, .. } = deferred_item
                else {
                    return Err(InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "a retained multi-bind value block lost its deferred expression",
                    )
                    .into());
                };
                let DeferredExpression::ValueBlock(block) = expression.as_mut() else {
                    return Err(InfrastructureFailure::internal(CompilerStage::AstConstruction,
                        "a retained multi-bind expression was not owned by the value-block constructor",
                    )
                    .into());
                };
                // A dead `then` group never reaches inference, yet it must still materialise at the
                // slot its target resolved to. Branch bodies resolve under these completed slots.
                block.resolved_slot_types =
                    Some(targets.iter().map(|target| target.type_id).collect());
                self.resolve_fragment(items, expected, &value_mode)
            }
        };
        self.finish_multi(result, targets, span, scope, catch)
    }

    fn finish_multi(
        &mut self,
        result: Result<OwnedExpr, ExpressionParseError>,
        targets: Vec<MultiBindTarget>,
        span: Option<SourceSpan>,
        scope: PathId,
        catch: bool,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        if let Err(ExpressionParseError::DirectiveOperand(mut wait)) = result {
            wait.frames
                .push(DirectiveFrame::Numeric(Box::new(NumericFrame::Multi(
                    targets, span, scope, catch,
                ))));
            return Err(ExpressionParseError::DirectiveOperand(wait));
        }
        let value = result?;
        self.validate_multi_bind_slot_types(&targets, &value)?;
        validate_completed_typed_errors(self.expression_builder.view_owned(value)?)?;
        Ok(vec![AstNode {
            kind: NodeKind::MultiBind {
                targets,
                value: value.id(),
            },
            span,
            scope,
        }])
    }

    /// Check that each completed multi-bind slot still matches its target's type.
    ///
    /// WHAT: a target bound to a generic call's declared result took that slot's shape before the
    ///       call completed. The completed success slots must agree with the target types.
    /// WHY: the shape links carry numeric classes only, so a completed slot with a different type
    ///      would otherwise reach codegen silently.
    fn validate_multi_bind_slot_types(
        &self,
        targets: &[MultiBindTarget],
        value: &OwnedExpr,
    ) -> Result<(), ExpressionParseError> {
        let slot_types = self.expression_builder.view_owned(*value)?.success_types();
        if slot_types.len() != targets.len() {
            return Err(InfrastructureFailure::internal(CompilerStage::AstConstruction,
                "a completed multi-bind value produced a different number of slots than its targets",
            )
            .into());
        }
        for (target, slot_type) in targets.iter().zip(slot_types) {
            if target.type_id != *slot_type {
                return Err(types_borrows_targets::type_mismatch(
                    target.type_id,
                    *slot_type,
                    TypeMismatchContext::General,
                    target.span,
                )
                .into());
            }
        }
        Ok(())
    }

    /// Resume one retained `assert` statement whose arguments resolved.
    ///
    /// WHAT: completes each argument and uses the shared finisher to classify the new request
    ///       suffix, then retains the original parse range if the condition completed as true.
    /// WHY: pending tickets publish into their original slots, outside this resume window. The
    ///      saved exact range catches those requests without reclassifying later siblings.
    fn resume_assertion(
        &mut self,
        mut continuation: AssertionContinuation,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        let request_provenance = self.context.generic_request_checkpoint();
        let result = self.begin_arguments(std::mem::take(&mut continuation.arguments));
        self.finish_assertion(continuation, request_provenance, result)
    }

    fn finish_assertion(
        &mut self,
        continuation: AssertionContinuation,
        request_provenance: usize,
        result: Result<Vec<CallArgument<OwnedExpr>>, ExpressionParseError>,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        if let Err(ExpressionParseError::DirectiveOperand(mut wait)) = result {
            wait.frames
                .push(DirectiveFrame::Numeric(Box::new(NumericFrame::Assertion(
                    continuation,
                    request_provenance,
                ))));
            return Err(ExpressionParseError::DirectiveOperand(wait));
        }
        let arguments = result?;
        let node = crate::compiler_frontend::ast::statements::asserts::finish_assert_statement(
            crate::compiler_frontend::ast::statements::asserts::AssertionFinishInput {
                arguments,
                expectations: &continuation.expectations,
                span: continuation.span,
                scope: continuation.scope,
                request_provenance,
            },
            self.context,
            self.type_interner,
            self.expression_builder,
            self.const_values,
            self.string_table,
            self.path_fork,
        )?;
        if let NodeKind::Assert { condition, .. } = &node.kind
            && assertion_condition_is_statically_true(
                self.expression_builder.view(*condition)?,
                self.const_values,
            )
        {
            self.context
                .retain_assertion_validation_requests_in_range(continuation.generic_request_range);
        }
        Ok(vec![node])
    }

    fn resume_return(
        &mut self,
        continuation: ReturnContinuation,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        self.finish_return(
            Vec::with_capacity(continuation.slots.len()),
            continuation.slots.into_iter(),
            continuation.is_error_return,
            continuation.span,
            continuation.scope,
            false,
        )
    }

    fn finish_handler_nodes(
        &mut self,
        id: NumericContinuationId,
        expectations: &[TypeId],
        resuming: bool,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        // The enclosing site's slots stay visible to value-production completion for exactly this
        // continuation: a fallback that parsed against a provisional contract materialises at the
        // receiving slot, never at a parse-time default.
        self.progress
            .resolved_value_slots
            .push(Some(expectations.to_vec()));
        let result = if resuming {
            self.resume_interrupted_continuation(id)
        } else {
            self.resolve_continuation(id)
        }
        .and_then(|()| {
            match std::mem::replace(
                &mut self.progress.resumed[id.as_usize()],
                ContinuationResolution::Consumed,
            ) {
                ContinuationResolution::Completed(nodes) => Ok(nodes),
                _ => Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "a retained handler continuation did not publish its statement nodes",
                )
                .into()),
            }
        });
        self.progress.resolved_value_slots.pop();
        result
    }

    fn resume_interrupted_continuation(
        &mut self,
        id: NumericContinuationId,
    ) -> Result<(), ExpressionParseError> {
        let NumericFrame::Continuation(policy) = take_numeric_frame(self.context)? else {
            return Err(DirectiveFrame::wrong_owner().into());
        };
        let _policy = self.context.enter_numeric_policy(policy);
        let result = match self.context.directive_frame() {
            Some(DirectiveFrame::Numeric(frame)) => match *frame {
                NumericFrame::Return(values, slots, is_error_return, span, scope) => {
                    self.finish_return(values, slots, is_error_return, span, scope, true)
                }
                NumericFrame::Assignment(target, compound, span, scope) => {
                    let result = self.resume_fragment().and_then(|value| {
                        validate_completed_typed_errors(
                            self.expression_builder.view_owned(value)?,
                        )?;
                        Ok(value)
                    });
                    self.finish_assignment(target, compound, span, scope, result)
                }
                NumericFrame::Statement(in_arm, span, scope) => {
                    let result = self.resume_operand_outcome();
                    self.finish_statement(result, in_arm, span, scope)
                }
                NumericFrame::Assertion(c, checkpoint) => {
                    let result = self.resume_arguments();
                    self.finish_assertion(c, checkpoint, result)
                }
                NumericFrame::Multi(targets, span, scope, catch) => {
                    let result = if catch {
                        let Some(DirectiveFrame::NumericCatch(frame)) =
                            self.context.directive_frame()
                        else {
                            return Err(DirectiveFrame::wrong_owner().into());
                        };
                        super::fallible_handling::resume_deferred_catch_handler(*frame, self)
                    } else {
                        self.resume_fragment()
                    };
                    self.finish_multi(result, targets, span, scope, catch)
                }
                NumericFrame::Condition(branch, then_body, else_body) => {
                    let result = self.resume_template_operand();
                    self.finish_condition(branch, then_body, else_body, result)
                }
                NumericFrame::Then(branch, condition, else_body) => {
                    let result = self.resume_draft();
                    self.finish_then_body(branch, condition, else_body, result)
                }
                NumericFrame::Else(branch, condition, then_block) => {
                    let result = self.resume_draft().map(Some);
                    self.finish_else_body(branch, condition, then_block, result)
                }
                NumericFrame::LoopBody(header, span, scope) => {
                    let result = self.resume_draft();
                    self.finish_loop_body(header, span, scope, result)
                }
                NumericFrame::RangeLoop(body, span, scope) => {
                    self.resume_range_loop(body, span, scope)
                }
                NumericFrame::CollectionLoop(progress) => self.resume_collection_loop(progress),
                NumericFrame::MultiRoutes(progress) => self.resume_multi_routes(progress),
                NumericFrame::WhileCondition(body, span, scope) => {
                    let result = self.resume_template_operand();
                    self.finish_while(body, span, scope, result)
                }
                NumericFrame::Match(scope) => {
                    let Some(DirectiveFrame::NumericMatch(frame)) = self.context.directive_frame()
                    else {
                        return Err(DirectiveFrame::wrong_owner().into());
                    };
                    let result = super::branching::continue_deferred_match(
                        *frame,
                        super::branching::DeferredMatchBodyReceiver::Inherit,
                        self,
                    );
                    self.finish_match_node(scope, result)
                }
                NumericFrame::Scope(scope, span) => {
                    let body = self.resume_draft();
                    self.finish_scope(body, scope, span)
                }
                _ => return Err(DirectiveFrame::wrong_owner().into()),
            },
            Some(DirectiveFrame::NumericThen(progress)) => {
                super::value_production::parse_values::finish_then(*progress, true, self)
                    .map(|node| vec![node])
            }
            _ => return Err(DirectiveFrame::wrong_owner().into()),
        };
        let nodes = DirectiveFrame::retain(result, || {
            DirectiveFrame::Numeric(Box::new(NumericFrame::Continuation(policy)))
        })?;
        self.progress.resumed[id.as_usize()] = ContinuationResolution::Completed(nodes);
        Ok(())
    }

    fn finish_return(
        &mut self,
        mut values: Vec<ExprId>,
        mut slots: std::vec::IntoIter<StatementExpression>,
        is_error_return: bool,
        span: Option<SourceSpan>,
        scope: PathId,
        mut resuming: bool,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        loop {
            let result = if resuming {
                resuming = false;
                self.resume_template_operand()
            } else if let Some(slot) = slots.next() {
                self.complete_statement_expression_outcome(slot, TypeMismatchContext::ReturnValue)
                    .and_then(CompletedExpression::into_value)
            } else {
                break;
            };
            match result {
                Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                    wait.frames
                        .push(DirectiveFrame::Numeric(Box::new(NumericFrame::Return(
                            values,
                            slots,
                            is_error_return,
                            span,
                            scope,
                        ))));
                    return Err(ExpressionParseError::DirectiveOperand(wait));
                }
                value => values.push(value?.id()),
            }
        }
        if is_error_return {
            let mut values = values.into_iter();
            let error_value = values.next().ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "numeric construction completion resumed an error return without a value",
                )
            })?;
            // The resumed error channel re-applies the same return-boundary coercion the
            // parse-time path applied before retention.
            let Some(expected_error_type_id) = self
                .context
                .enclosing_callable
                .as_deref()
                .and_then(|contract| contract.error_type)
            else {
                return Err(InfrastructureFailure::internal(CompilerStage::AstConstruction,
                    "numeric construction completion resumed an error return outside an error function",
                )
                .into());
            };
            let error_value = coerce_expression_to_explicit_type_boundary(
                self.expression_builder.own(error_value),
                expected_error_type_id,
                self.type_interner.environment(),
                TypeMismatchContext::ReturnValue,
                self.expression_builder,
            )?;
            return Ok(vec![AstNode {
                kind: NodeKind::ReturnError(error_value.id()),
                span,
                scope,
            }]);
        }
        let expected_types = &self
            .context
            .enclosing_callable
            .as_deref()
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "numeric construction completion resumed a return without a callable contract",
                )
            })?
            .success_types;
        // One producer may forward all success slots, whether it is a call or a value block.
        let forwarded = values.len() == 1 && expected_types.len() > 1;
        if !forwarded && values.len() != expected_types.len() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "numeric construction completion resumed a return with the wrong number of slots",
            )
            .into());
        }
        if forwarded {
            crate::compiler_frontend::ast::statements::body_return::validate_forwarded_return(
                self.expression_builder.view(values[0])?,
                expected_types,
                self.type_interner.environment(),
            )?;
            return Ok(vec![AstNode {
                kind: NodeKind::Return(values),
                span,
                scope,
            }]);
        }
        for (value, expected_type_id) in values.iter_mut().zip(expected_types.iter()) {
            *value = coerce_expression_to_explicit_type_boundary(
                self.expression_builder.own(*value),
                *expected_type_id,
                self.type_interner.environment(),
                TypeMismatchContext::ReturnValue,
                self.expression_builder,
            )?
            .id();
        }
        Ok(vec![AstNode {
            kind: NodeKind::Return(values),
            span,
            scope,
        }])
    }

    fn resume_construct(
        &mut self,
        construct: DeferredConstruct,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        match construct {
            DeferredConstruct::Scope { body, span } => {
                let scope = body.scope;
                let result = self.resolve_deferred_body(body);
                self.finish_scope(result, scope, span)
            }
            DeferredConstruct::If(deferred) => self.finish_if(*deferred),
            DeferredConstruct::Match(deferred) => self.finish_match(*deferred),
            DeferredConstruct::Loop(deferred) => self.finish_loop(*deferred),
        }
    }

    fn finish_scope(
        &self,
        result: Result<Vec<AstNode>, ExpressionParseError>,
        scope: PathId,
        span: SourceSpan,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        let body = DirectiveFrame::retain(result, || {
            DirectiveFrame::Numeric(Box::new(NumericFrame::Scope(scope, span)))
        })?;
        Ok(vec![AstNode {
            scope,
            kind: NodeKind::LexicalScope {
                body,
                condition_provenance: Default::default(),
            },
            span: Some(span),
        }])
    }

    fn finish_if(&mut self, deferred: DeferredIf) -> Result<Vec<AstNode>, ExpressionParseError> {
        let request_ranges = IfGenericRequestRanges {
            then_branch: GenericRequestRange::new(
                deferred.generic_request_start,
                deferred.then_request_end,
            ),
            else_branch: GenericRequestRange::new(
                deferred.then_request_end,
                deferred.else_request_end,
            ),
        };
        let branch = BranchProgress {
            metadata: IfBranchMetadata::new(
                request_ranges,
                deferred.then_scope,
                deferred.else_scope,
            ),
            span: deferred.span,
            scope: deferred.scope,
        };
        let result = self.complete_statement_expression(deferred.condition);
        self.finish_condition(branch, deferred.then_body, deferred.else_body, result)
    }

    fn finish_condition(
        &mut self,
        branch: BranchProgress,
        then_body: DeferredBody,
        else_body: Option<DeferredBody>,
        result: Result<OwnedExpr, ExpressionParseError>,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        if let Err(ExpressionParseError::DirectiveOperand(mut wait)) = result {
            wait.frames
                .push(DirectiveFrame::Numeric(Box::new(NumericFrame::Condition(
                    branch, then_body, else_body,
                ))));
            return Err(ExpressionParseError::DirectiveOperand(wait));
        }
        let condition = result?;
        ensure_boolean_condition(
            self.expression_builder.view_owned(condition)?,
            branch.span,
            self.type_interner.environment(),
        )?;
        let result = self.resolve_deferred_body(then_body);
        self.finish_then_body(branch, condition.id(), else_body, result)
    }

    fn finish_then_body(
        &mut self,
        branch: BranchProgress,
        condition: ExprId,
        else_body: Option<DeferredBody>,
        result: Result<Vec<AstNode>, ExpressionParseError>,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        if let Err(ExpressionParseError::DirectiveOperand(mut wait)) = result {
            wait.frames
                .push(DirectiveFrame::Numeric(Box::new(NumericFrame::Then(
                    branch, condition, else_body,
                ))));
            return Err(ExpressionParseError::DirectiveOperand(wait));
        }
        let then_block = result?;
        let result = else_body
            .map(|body| self.resolve_deferred_body(body))
            .transpose();
        self.finish_else_body(branch, condition, then_block, result)
    }

    fn finish_else_body(
        &self,
        branch: BranchProgress,
        condition: ExprId,
        then_block: Vec<AstNode>,
        result: Result<Option<Vec<AstNode>>, ExpressionParseError>,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        if let Err(ExpressionParseError::DirectiveOperand(mut wait)) = result {
            wait.frames
                .push(DirectiveFrame::Numeric(Box::new(NumericFrame::Else(
                    branch, condition, then_block,
                ))));
            return Err(ExpressionParseError::DirectiveOperand(wait));
        }
        Ok(vec![AstNode {
            kind: NodeKind::If(condition, then_block, result?, branch.metadata),
            span: branch.span,
            scope: branch.scope,
        }])
    }

    fn finish_match(
        &mut self,
        deferred: DeferredMatch,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        // The retained-match owner rebuilds scrutinee, arms (ready-pattern compatibility and
        // retained-pattern materialisation at the selected subject type), guards and bodies in
        // authored order; this driver only places the finished node.
        let scope = deferred.scope;
        let resumed = crate::compiler_frontend::ast::statements::branching::resume_deferred_match(
            deferred,
            crate::compiler_frontend::ast::statements::branching::DeferredMatchBodyReceiver::Inherit,
            self,
        );
        self.finish_match_node(scope, resumed)
    }
    fn finish_match_node(
        &self,
        scope: PathId,
        result: Result<super::branching::ResumedMatchBlock, ExpressionParseError>,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        let resumed = DirectiveFrame::retain(result, || {
            DirectiveFrame::Numeric(Box::new(NumericFrame::Match(scope)))
        })?;
        Ok(vec![AstNode {
            kind: NodeKind::Match {
                scrutinee: resumed.scrutinee,
                arms: resumed.arms,
                default: resumed.default,
                exhaustiveness: resumed.exhaustiveness,
            },
            span: resumed.span,
            scope,
        }])
    }

    fn finish_loop(
        &mut self,
        deferred: DeferredLoop,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        let kind = match deferred.header {
            DeferredLoopHeader::Conditional { condition } => {
                let result = self.complete_statement_expression(condition);
                return self.finish_while(deferred.body, deferred.span, deferred.scope, result);
            }
            DeferredLoopHeader::Range(header) => {
                // The header completes before the body: a bound header's spec was already produced
                // by its counter row in the binding pass, and an unbound header's operands are
                // authored positions that precede the body's statements.
                let (range, bindings) = match *header {
                    DeferredRangeHeader::Ready { bindings, range } => (range, bindings),
                    DeferredRangeHeader::Bound(retained) => {
                        let range = self.take_range_spec(retained.counter)?;
                        // The counter's completed declaration moves into the loop's iterator
                        // binding; the ready frame slot keeps the binding visible in the body and
                        // later uses read the retained metadata.
                        let item = self.take_declaration(retained.counter)?;
                        (
                            Box::new(range),
                            Box::new(LoopBindings {
                                item: Some(item),
                                index: retained.index,
                            }),
                        )
                    }
                    DeferredRangeHeader::Unbound(spec) => {
                        let result = self.complete_range_spec(*spec, None);
                        return self.finish_unbound_range_loop(
                            deferred.body,
                            deferred.span,
                            deferred.scope,
                            result,
                        );
                    }
                };
                ResolvedLoopHeader::Range(bindings, range)
            }
            DeferredLoopHeader::Collection {
                bindings,
                iterable,
                step,
                step_marker_span,
                pending_item,
            } => {
                let progress = CollectionProgress {
                    bindings,
                    iterable: None,
                    step,
                    step_marker_span,
                    pending_item,
                    body: deferred.body,
                    span: deferred.span,
                    scope: deferred.scope,
                    waiting_for_step: false,
                };
                let result = self.complete_statement_expression(iterable);
                return self.finish_collection_loop(progress, result);
            }
        };
        let result = self.resolve_deferred_body(deferred.body);
        self.finish_loop_body(kind, deferred.span, deferred.scope, result)
    }

    fn resume_range_loop(
        &mut self,
        body: DeferredBody,
        span: Option<SourceSpan>,
        scope: PathId,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        let result = self.resume_range_spec();
        self.finish_unbound_range_loop(body, span, scope, result)
    }

    fn finish_unbound_range_loop(
        &mut self,
        body: DeferredBody,
        span: Option<SourceSpan>,
        scope: PathId,
        result: Result<RangeLoopSpec, ExpressionParseError>,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        let range = match result {
            Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                wait.frames
                    .push(DirectiveFrame::Numeric(Box::new(NumericFrame::RangeLoop(
                        body, span, scope,
                    ))));
                return Err(ExpressionParseError::DirectiveOperand(wait));
            }
            other => other?,
        };
        let header = ResolvedLoopHeader::Range(
            Box::new(LoopBindings {
                item: None,
                index: None,
            }),
            Box::new(range),
        );
        let result = self.resolve_deferred_body(body);
        self.finish_loop_body(header, span, scope, result)
    }

    fn resume_collection_loop(
        &mut self,
        progress: CollectionProgress,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        let result = self.resume_template_operand();
        self.finish_collection_loop(progress, result)
    }

    fn finish_collection_loop(
        &mut self,
        mut progress: CollectionProgress,
        result: Result<OwnedExpr, ExpressionParseError>,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        let value = match result {
            Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                wait.frames.push(DirectiveFrame::Numeric(Box::new(
                    NumericFrame::CollectionLoop(progress),
                )));
                return Err(ExpressionParseError::DirectiveOperand(wait));
            }
            other => other?,
        };
        let step = if progress.waiting_for_step {
            validate_collection_step(
                self.expression_builder.view_owned(value)?,
                self.type_interner.environment(),
                self.const_values,
            )?;
            Some(value.id())
        } else {
            validate_completed_collection_source(
                self.expression_builder.view_owned(value)?,
                self.type_interner.environment(),
                progress.step_marker_span,
            )?;
            progress.iterable = Some(value);
            if let Some(step) = progress.step.take() {
                progress.waiting_for_step = true;
                let result = self.complete_statement_expression(step);
                return self.finish_collection_loop(progress, result);
            }
            None
        };
        if let Some(item) = progress.pending_item {
            if progress.bindings.item.is_some() {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "collection loop header carried both a resolved and a pending item binding",
                )
                .into());
            }
            progress.bindings.item = Some(self.take_declaration(item)?);
        }
        let iterable = progress.iterable.ok_or_else(DirectiveFrame::wrong_owner)?;
        let header = ResolvedLoopHeader::Collection(progress.bindings, iterable.id(), step);
        let result = self.resolve_deferred_body(progress.body);
        self.finish_loop_body(header, progress.span, progress.scope, result)
    }

    fn finish_while(
        &mut self,
        body: DeferredBody,
        span: Option<SourceSpan>,
        scope: PathId,
        result: Result<OwnedExpr, ExpressionParseError>,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        if let Err(ExpressionParseError::DirectiveOperand(mut wait)) = result {
            wait.frames.push(DirectiveFrame::Numeric(Box::new(
                NumericFrame::WhileCondition(body, span, scope),
            )));
            return Err(ExpressionParseError::DirectiveOperand(wait));
        }
        let condition = result?;
        ensure_loop_condition(
            self.expression_builder.view_owned(condition)?,
            self.type_interner.environment(),
        )?;
        let result = self.resolve_deferred_body(body);
        self.finish_loop_body(
            ResolvedLoopHeader::While(condition.id()),
            span,
            scope,
            result,
        )
    }

    fn finish_loop_body(
        &self,
        header: ResolvedLoopHeader,
        span: Option<SourceSpan>,
        scope: PathId,
        result: Result<Vec<AstNode>, ExpressionParseError>,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        if let Err(ExpressionParseError::DirectiveOperand(mut wait)) = result {
            wait.frames
                .push(DirectiveFrame::Numeric(Box::new(NumericFrame::LoopBody(
                    header, span, scope,
                ))));
            return Err(ExpressionParseError::DirectiveOperand(wait));
        }
        let body = result?;
        let kind = match header {
            ResolvedLoopHeader::While(condition) => NodeKind::WhileLoop(condition, body),
            ResolvedLoopHeader::Range(bindings, range) => NodeKind::RangeLoop {
                bindings,
                range,
                body,
            },
            ResolvedLoopHeader::Collection(bindings, iterable, step) => NodeKind::CollectionLoop {
                bindings,
                iterable,
                step,
                body,
            },
        };
        Ok(vec![AstNode { kind, span, scope }])
    }

    /// Complete one retained range spec and select/check its domain through the shared policy.
    ///
    /// WHAT: completes the bounds first, gives a retained step the literal context those bounds
    ///       alone select, then hands the completed operands to the loop-header owner's shared
    ///       range constructor.
    /// WHY: the bounds' numeric origins are selected here (root decision), and the step stays
    ///      independent of the counter domain. A float counter still gives an untyped float step
    ///      its exact precision, while an integer counter leaves the step to default to `I32`.
    ///      The shared policy — not this driver — derives the final counter domain, synthesises
    ///      the omitted-start zero and validates the step. A preflighted counter can supply
    ///      a width to its own generic peers before a linked step would otherwise default.
    fn complete_range_spec(
        &mut self,
        deferred: DeferredRangeSpec,
        width_binding: Option<NumericBindingId>,
    ) -> Result<RangeLoopSpec, ExpressionParseError> {
        self.drive_range_spec(
            RangeProgress {
                width_binding,
                start: None,
                end: None,
                remaining_start: deferred.start,
                remaining_end: Some(deferred.end),
                remaining_step: deferred.step,
                end_kind: deferred.end_kind,
                span: deferred.span,
                phase: RangePhase::Start,
            },
            false,
        )
    }

    fn resume_range_spec(&mut self) -> Result<RangeLoopSpec, ExpressionParseError> {
        let NumericFrame::Range(progress) = take_numeric_frame(self.context)? else {
            return Err(DirectiveFrame::wrong_owner().into());
        };
        self.drive_range_spec(progress, true)
    }

    fn drive_range_spec(
        &mut self,
        mut progress: RangeProgress,
        mut resuming: bool,
    ) -> Result<RangeLoopSpec, ExpressionParseError> {
        loop {
            let result = match progress.phase {
                RangePhase::Start => {
                    if resuming {
                        self.resume_template_operand().map(Some)
                    } else if let Some(start) = progress.remaining_start.take() {
                        self.complete_statement_expression(start).map(Some)
                    } else {
                        Ok(None)
                    }
                }
                RangePhase::End => {
                    if resuming {
                        self.resume_template_operand().map(Some)
                    } else {
                        let end = progress
                            .remaining_end
                            .take()
                            .ok_or_else(DirectiveFrame::wrong_owner)?;
                        self.complete_statement_expression(end).map(Some)
                    }
                }
                RangePhase::Step => {
                    if resuming {
                        self.resume_fragment().and_then(|step| {
                            if !self.progress.protected_typed_errors {
                                validate_completed_typed_errors(
                                    self.expression_builder.view_owned(step)?,
                                )?;
                            }
                            Ok(Some(step))
                        })
                    } else if let Some(step) = progress.remaining_step.take() {
                        let end = progress.end.ok_or_else(DirectiveFrame::wrong_owner)?;
                        let (counter, destination) = range_bound_hints(
                            progress.start.as_ref().map(|start| start.id()),
                            end.id(),
                            self.expression_builder,
                            self.type_interner.environment(),
                        )?;
                        if let (Some(binding), Some(type_id)) = (progress.width_binding, counter) {
                            self.publish_width(binding, type_id);
                        }
                        self.complete_range_step(step, destination).map(Some)
                    } else {
                        Ok(None)
                    }
                }
            };
            let value = match result {
                Err(ExpressionParseError::DirectiveOperand(mut wait)) => {
                    wait.frames
                        .push(DirectiveFrame::Numeric(Box::new(NumericFrame::Range(
                            progress,
                        ))));
                    return Err(ExpressionParseError::DirectiveOperand(wait));
                }
                other => other?,
            };
            resuming = false;
            match progress.phase {
                RangePhase::Start => {
                    progress.start = value;
                    progress.phase = RangePhase::End;
                }
                RangePhase::End => {
                    progress.end = value;
                    progress.phase = RangePhase::Step;
                }
                RangePhase::Step => {
                    let end = progress.end.ok_or_else(DirectiveFrame::wrong_owner)?;
                    return range_loop_spec_from_completed_operands(
                        CompletedRangeOperands {
                            start: progress.start,
                            end,
                            end_kind: progress.end_kind,
                            step: value,
                            omitted_start_span: progress.span,
                            fast_math: self.context.fast_math_active(),
                        },
                        self.type_interner,
                        self.expression_builder,
                        self.const_values,
                    );
                }
            }
        }
    }

    /// Take the range spec one retained loop counter produced during the binding pass.
    fn take_range_spec(
        &mut self,
        counter: NumericBindingId,
    ) -> Result<RangeLoopSpec, ExpressionParseError> {
        self.progress
            .range_specs
            .get_mut(counter.as_usize())
            .and_then(Option::take)
            .ok_or_else(|| {
                InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "a retained range loop resumed before its counter produced the range spec",
                )
                .into()
            })
    }

    /// Lend the completed range spec of one retained counter.
    ///
    /// WHAT: a borrowed view of the take-once memo, for a copied template header that shares the
    ///       counter and therefore cannot take the spec away from its owning loop.
    /// WHY: `take_range_spec` moves the spec into the one authored loop position; a shared
    ///      counter's additional positions clone from here instead.
    fn resolved_range_spec(
        &self,
        counter: NumericBindingId,
    ) -> Result<&RangeLoopSpec, ExpressionParseError> {
        self.progress.range_specs
            .get(counter.as_usize())
            .and_then(Option::as_ref)
            .ok_or_else(|| {
                InfrastructureFailure::internal(CompilerStage::AstConstruction,
                    "a retained range loop asked for its counter's spec before the counter resolved",
                )
                .into()
            })
    }

    /// Install every retained template range header waiting on one resolved counter.
    ///
    /// WHAT: drains the store's waiting positions for the counter, handing each the finished spec
    ///       and a copy of the counter's completed declaration.
    /// WHY: a bound template header owns no operand records — its operands belong to the
    ///      counter's recipe, which already ran the shared range policy exactly once — so the
    ///      position installs that result instead of re-reading operands. A runtime slot-plan copy
    ///      shares the same counter, so every waiting node completes; each loop binds its own
    ///      declaration copy while the take-once memo stays for the single owning loop.
    fn install_bound_template_range_headers(
        &self,
        counter: NumericBindingId,
        resolved: &ResolvedBinding,
    ) -> Result<(), ExpressionParseError> {
        let domain = self.context.numeric_domain_id();
        loop {
            let node = self
                .context
                .template_ir_store
                .borrow()
                .pending_range_header_node_for_counter(domain, counter);
            let Some(node) = node else {
                return Ok(());
            };
            let spec = self.resolved_range_spec(counter)?.clone();
            let declaration = resolved
                .declaration
                .as_ref()
                .ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "a retained template range header resolved after its counter's declaration \
                         payload moved",
                    )
                })?
                .to_owned();
            self.context
                .template_ir_store
                .borrow_mut()
                .install_completed_numeric_range_header_with_counter(node, spec, declaration)
                .map_err(ExpressionParseError::from)?;
        }
    }

    /// Install one retained template collection header's completed item declaration.
    ///
    /// WHAT: when the node is a collection loop header with a pending item, clones that item's
    ///       completed declaration into the header's bindings, once for this node.
    /// WHY: the item resolves in the binding pass, before template intakes complete. A copied
    ///      header shares the same pending item, so each waiting node clones the metadata; only the
    ///      statement-level owner takes the payload.
    fn install_pending_collection_item(
        &mut self,
        node: TemplateIrNodeId,
    ) -> Result<(), ExpressionParseError> {
        let pending = self
            .context
            .template_ir_store
            .borrow()
            .pending_collection_item(node);
        let Some(item) = pending else {
            return Ok(());
        };
        self.ensure_binding_resolved(item)?;
        let declaration = self
            .resolved_entry(item)?
            .declaration
            .as_ref()
            .ok_or_else(|| {
                InfrastructureFailure::internal(CompilerStage::AstConstruction,
                    "a retained template collection header's pending item resolved after its declaration payload moved",
                )
            })?
            .to_owned();
        self.context
            .template_ir_store
            .borrow_mut()
            .install_collection_item(node, declaration)
            .map_err(ExpressionParseError::from)
    }

    /// Complete a statement-position expression, preserving a Never call as its own outcome.
    ///
    /// WHAT: statement position is the only owner that may accept a terminating call, so it
    ///       checks for one after the retained arguments complete and before evaluation.
    fn complete_statement_expression_outcome(
        &mut self,
        expression: StatementExpression,
        mismatch_context: TypeMismatchContext,
    ) -> Result<CompletedExpression, ExpressionParseError> {
        match expression {
            StatementExpression::Built(built) => {
                validate_completed_typed_errors(self.expression_builder.view(built)?)?;
                Ok(CompletedExpression::Value(
                    self.expression_builder.own(built),
                ))
            }
            StatementExpression::Retained(deferred) => {
                let DeferredNumericExpression {
                    items,
                    expected,
                    value_mode,
                    suffix,
                    ..
                } = deferred;
                let result = self.complete_items_inner_outcome(
                    items,
                    expected,
                    &value_mode,
                    mismatch_context,
                );
                self.finish_operand(result, suffix)
            }
        }
    }

    fn resume_operand_outcome(&mut self) -> Result<CompletedExpression, ExpressionParseError> {
        let NumericFrame::Operand(suffix, policy) = take_numeric_frame(self.context)? else {
            return Err(DirectiveFrame::wrong_owner().into());
        };
        let _policy = self.context.enter_numeric_policy(policy);
        let value = self.resume_expression();
        self.finish_operand(value, suffix)
    }

    fn finish_operand(
        &mut self,
        result: Result<CompletedExpression, ExpressionParseError>,
        suffix: DeferredExpressionSuffix,
    ) -> Result<CompletedExpression, ExpressionParseError> {
        match DirectiveFrame::retain(result, || {
            DirectiveFrame::Numeric(Box::new(NumericFrame::Operand(
                suffix,
                self.context.numeric_policy.get(),
            )))
        })? {
            CompletedExpression::NeverCall(mut never_call) => {
                if !matches!(suffix, DeferredExpressionSuffix::None) {
                    return Err(calls_data::invalid_call_shape(
                        InvalidCallShapeReason::NeverCallHandled,
                        Some(never_call.name),
                        never_call.span,
                    )
                    .into());
                }
                never_call.complete_operand_calls(
                    self.context,
                    self.type_interner.environment(),
                    self.expression_builder,
                    self.const_values,
                    self.string_table,
                    self.path_fork,
                )?;
                // Completion rebuilt the call outside the parse-time boundary, so its
                // now-ready receiver and arguments must close their typed-error
                // boundary here unless an enclosing catch owns that recovery.
                if !self.progress.protected_typed_errors {
                    never_call.validate_typed_errors(self.expression_builder)?;
                }
                Ok(CompletedExpression::NeverCall(never_call))
            }
            CompletedExpression::Value(value) => {
                let value =
                            crate::compiler_frontend::ast::statements::fallible_handling::apply_completed_handling_suffix(
                                value,
                                suffix,
                                self.context,
                                self.type_interner,
                                self.expression_builder,
                            )?;
                if !self.progress.protected_typed_errors {
                    validate_completed_typed_errors(self.expression_builder.view_owned(value)?)?;
                }
                Ok(CompletedExpression::Value(value))
            }
        }
    }

    fn complete_statement_expression(
        &mut self,
        expression: StatementExpression,
    ) -> Result<OwnedExpr, ExpressionParseError> {
        self.complete_statement_expression_outcome(expression, TypeMismatchContext::General)?
            .into_value()
    }

    /// Complete one retained range step with the literal context its bounds select.
    ///
    /// WHAT: a retained fragment takes the caller's destination, while an already-built step keeps
    ///       its authored type for the shared policy to accept or reject.
    /// WHY: a lone untyped float step must materialise at the counter precision, but the step never
    ///      joins the bounds' domain and an untyped integer step must keep its own `I32` default.
    fn complete_range_step(
        &mut self,
        step: StatementExpression,
        destination: ExpectedType,
    ) -> Result<OwnedExpr, ExpressionParseError> {
        match step {
            StatementExpression::Built(built) => {
                if !self.progress.protected_typed_errors {
                    validate_completed_typed_errors(self.expression_builder.view(built)?)?;
                }
                Ok(self.expression_builder.own(built))
            }
            StatementExpression::Retained(mut deferred) => {
                if destination != ExpectedType::Infer {
                    deferred.expected = destination;
                }
                self.complete_deferred_expression(deferred)
            }
        }
    }

    /// Complete one retained statement expression whose enclosing catch owns its recovery.
    ///
    /// WHAT: the same construction as `complete_statement_expression`, minus the closed-boundary
    ///       typed-error validation, applied to the whole protected subtree.
    /// WHY: the catch the caller attaches next consumes exactly the pending producers inside the
    ///      protected fragment — including nested call arguments — so validating any of them here
    ///      would report the authored catch as unhandled before it exists. The disposition lives
    ///      on the session, so it reaches every producer call path (source, receiver and external
    ///      finishers alike) rather than only one lane; it is restored when the subtree completes,
    ///      and the recovered expression is validated at its own enclosing boundary.
    fn resolve_protected_statement_expression(
        &mut self,
        expression: StatementExpression,
    ) -> Result<OwnedExpr, ExpressionParseError> {
        let previous = self.progress.protected_typed_errors;
        self.progress.protected_typed_errors = true;
        let result = self.complete_protected_statement_expression(expression);
        self.progress.protected_typed_errors = previous;
        result
    }

    fn complete_protected_statement_expression(
        &mut self,
        expression: StatementExpression,
    ) -> Result<OwnedExpr, ExpressionParseError> {
        match expression {
            StatementExpression::Built(built) => {
                self.expression_builder.view(built)?;
                Ok(self.expression_builder.own(built))
            }
            StatementExpression::Retained(deferred) => self.complete_items_with_suffix(
                deferred.items,
                deferred.expected,
                &deferred.value_mode,
                deferred.suffix,
            ),
        }
    }

    /// Complete one mutation right-hand side against the now-selected target type.
    ///
    /// WHAT: a built value is reused as authored; a retained fragment follows the same literal
    ///       context as a ready mutation, including the exception for Dec power.
    /// WHY: the target's static type may only be known once the body root completes it.
    fn complete_mutation_value(
        &mut self,
        value: StatementExpression,
        destination: TypeId,
        operator: Option<Operator>,
    ) -> Result<OwnedExpr, ExpressionParseError> {
        match value {
            StatementExpression::Built(built) => {
                validate_completed_typed_errors(self.expression_builder.view(built)?)?;
                Ok(self.expression_builder.own(built))
            }
            StatementExpression::Retained(deferred) => {
                let expected = match operator {
                    Some(operator) => compound_rhs_expectation(
                        operator,
                        destination,
                        self.type_interner.environment(),
                    ),
                    None => ExpectedType::NumericLiteral(destination),
                };
                let value = self.complete_items_with_suffix(
                    deferred.items,
                    expected,
                    &deferred.value_mode,
                    deferred.suffix,
                )?;
                validate_completed_typed_errors(self.expression_builder.view_owned(value)?)?;
                Ok(value)
            }
        }
    }

    fn complete_deferred_expression(
        &mut self,
        deferred: DeferredNumericExpression,
    ) -> Result<OwnedExpr, ExpressionParseError> {
        let expression = self.complete_items_with_suffix(
            deferred.items,
            deferred.expected,
            &deferred.value_mode,
            deferred.suffix,
        )?;
        // The deferral site skipped the parse-time receiving-boundary validation, so the completed
        // value is validated here, in its authored position: an unhandled typed producer reports
        // its diagnostic, while a value rebuilt by a deferred catch is already recovered. Inside a
        // catch-protected subtree the producers stay open for the catch the enclosing handler
        // attaches, and the recovered expression is validated at its own boundary instead.
        if !self.progress.protected_typed_errors {
            validate_completed_typed_errors(self.expression_builder.view_owned(expression)?)?;
        }
        Ok(expression)
    }

    /// Complete one pending forward producer into its connected class, exactly once.
    ///
    /// WHAT: claims the producer's retained fragment, completes it against the destination the
    /// caller supplies or the fragment's own expectation, then records the natural result beside
    /// the class.
    /// WHY: a forward result must fix its class's witness before a default or literal
    /// materialises, and its fragment must complete once, in authored order. Only an authored
    /// expectation or an immediate result supplies a literal destination; a later receiver
    /// validates the natural result instead.
    fn pull_forward_producer(
        &mut self,
        producer: ForwardProducerId,
        expected: Option<ExpectedType>,
    ) -> Result<(), ExpressionParseError> {
        let claimed = self
            .progress
            .state
            .borrow_mut()
            .claim_pending_forward_producer(producer)?;
        let Some((shape, fragment)) = claimed else {
            return Ok(());
        };
        // A literal destination comes only from an authored expectation or an immediate result,
        // never from a later receiver: an unexpected producer completes naturally and its consumer
        // validates it.
        let destination = expected.unwrap_or(fragment.expected);
        let expression = self.complete_items_with_suffix(
            fragment.items,
            destination,
            &fragment.value_mode,
            fragment.suffix,
        );
        self.finish_forward_producer(producer, shape, expression)
    }

    fn resume_producer(&mut self) -> Result<ForwardProducerId, ExpressionParseError> {
        let NumericFrame::Producer(producer, shape) = take_numeric_frame(self.context)? else {
            return Err(DirectiveFrame::wrong_owner().into());
        };
        let expression = self.resume_fragment();
        self.finish_forward_producer(producer, shape, expression)?;
        Ok(producer)
    }

    fn finish_forward_producer(
        &mut self,
        producer: ForwardProducerId,
        shape: KnownShapeId,
        expression: Result<OwnedExpr, ExpressionParseError>,
    ) -> Result<(), ExpressionParseError> {
        let expression = DirectiveFrame::retain(expression, || {
            DirectiveFrame::Numeric(Box::new(NumericFrame::Producer(producer, shape)))
        })?;
        // This witness describes a single argument/collection element. Non-single producers stay
        // intact until that receiving owner can diagnose arity with its authored context.
        if let [produced_type] = self
            .expression_builder
            .view_owned(expression)?
            .success_types()
        {
            let span = self.expression_builder.view_owned(expression)?.span();
            let mut state = self.progress.state.borrow_mut();
            // The result labels the retained fragment, so it reuses that fragment's parse-time
            // provenance rather than acquiring the order of this completion demand.
            let authored_order = state.forward_producer_authored_order(producer);
            register_ordered_shape_witness(
                &mut state,
                self.type_interner.environment(),
                shape,
                *produced_type,
                span,
                authored_order,
            );
        }
        self.progress
            .state
            .borrow_mut()
            .complete_forward_producer(producer, expression.id())?;
        Ok(())
    }

    /// Substitute origins, complete retained casts and calls, then evaluate the fragment once.
    fn complete_items(
        &mut self,
        items: Vec<ExpressionRpnItem>,
        expected: ExpectedType,
        value_mode: &ValueMode,
    ) -> Result<OwnedExpr, ExpressionParseError> {
        self.complete_items_with_suffix(items, expected, value_mode, DeferredExpressionSuffix::None)
    }

    /// Complete one retained fragment and re-apply its authored trailing handling.
    ///
    /// WHAT: evaluates the fragment once, then applies the exact suffix the deferral site consumed
    ///       (nothing, or an authored postfix `!`).
    /// WHY: the deferral site had to consume the suffix tokens before the value existed, so
    ///      completion replays the recorded decision through the fallible-handling owner instead
    ///      of re-reading tokens; a value without an error slot still reports the authored mistake.
    fn complete_items_with_suffix(
        &mut self,
        items: Vec<ExpressionRpnItem>,
        expected: ExpectedType,
        value_mode: &ValueMode,
        suffix: DeferredExpressionSuffix,
    ) -> Result<OwnedExpr, ExpressionParseError> {
        let value = self.complete_items_inner(items, expected, value_mode);
        self.finish_suffixed_fragment(value, suffix)
    }

    fn finish_suffixed_fragment(
        &mut self,
        value: Result<OwnedExpr, ExpressionParseError>,
        suffix: DeferredExpressionSuffix,
    ) -> Result<OwnedExpr, ExpressionParseError> {
        if matches!(suffix, DeferredExpressionSuffix::None) {
            return value;
        }
        let value = DirectiveFrame::retain(value, || {
            DirectiveFrame::Numeric(Box::new(NumericFrame::Suffix(suffix)))
        })?;
        self.apply_suffix(value, suffix)
    }

    fn apply_suffix(
        &mut self,
        value: OwnedExpr,
        suffix: DeferredExpressionSuffix,
    ) -> Result<OwnedExpr, ExpressionParseError> {
        crate::compiler_frontend::ast::statements::fallible_handling::apply_completed_handling_suffix(
            value,
            suffix,
            self.context,
            self.type_interner,
            self.expression_builder,
        )
    }

    fn complete_items_inner(
        &mut self,
        items: Vec<ExpressionRpnItem>,
        expected: ExpectedType,
        value_mode: &ValueMode,
    ) -> Result<OwnedExpr, ExpressionParseError> {
        self.complete_items_inner_outcome(
            items,
            expected,
            value_mode,
            TypeMismatchContext::General,
        )?
        .into_value()
    }

    /// Complete one fragment while preserving a lone Never call as a named outcome.
    ///
    /// WHAT: resolves origins and arguments first, then either accepts exactly one terminating
    ///       call or evaluates the ordinary value exactly as before.
    /// WHY: statement position needs the call itself, while every other caller must reject it
    ///       through the same placement diagnostic instead of evaluating an operand with no value.
    fn complete_items_inner_outcome(
        &mut self,
        items: Vec<ExpressionRpnItem>,
        expected: ExpectedType,
        value_mode: &ValueMode,
        mismatch_context: TypeMismatchContext,
    ) -> Result<CompletedExpression, ExpressionParseError> {
        let items = self.substitute_bindings(items)?;
        self.finish_expression(
            items.into_iter(),
            Vec::new(),
            false,
            expected,
            mismatch_context,
            *value_mode,
        )
    }

    fn resume_expression(&mut self) -> Result<CompletedExpression, ExpressionParseError> {
        let NumericFrame::Expression(expected, mismatch, mode, policy) =
            take_numeric_frame(self.context)?
        else {
            return Err(DirectiveFrame::wrong_owner().into());
        };
        let NumericFrame::Fragment { prefix, remaining } = take_numeric_frame(self.context)? else {
            return Err(DirectiveFrame::wrong_owner().into());
        };
        let _policy = self.context.enter_numeric_policy(policy);
        self.finish_expression(remaining, prefix, true, expected, mismatch, mode)
    }

    fn finish_expression(
        &mut self,
        remaining: std::vec::IntoIter<ExpressionRpnItem>,
        prefix: Vec<ExpressionRpnItem>,
        resuming: bool,
        expected: ExpectedType,
        mismatch_context: TypeMismatchContext,
        mode: ValueMode,
    ) -> Result<CompletedExpression, ExpressionParseError> {
        let value_mode = &mode;
        let context = self.context;
        let policy = context.numeric_policy.get();
        // Stage operand calls until every earlier operand has completed.
        let mut items = {
            let _policy = context.enter_numeric_policy(NumericPolicy {
                staging_operands: context.completes_calls_eagerly(),
                ..policy
            });
            DirectiveFrame::retain(
                self.complete_fragment_items(
                    remaining,
                    prefix,
                    resuming,
                    value_mode,
                    expected.known_type_id(),
                ),
                || {
                    DirectiveFrame::Numeric(Box::new(NumericFrame::Expression(
                        expected,
                        mismatch_context,
                        mode,
                        policy,
                    )))
                },
            )?
        };
        if matches!(items.as_slice(), [ExpressionRpnItem::NeverCall(_)]) {
            let Some(ExpressionRpnItem::NeverCall(never_call)) = items.pop() else {
                unreachable!("the fragment is exactly one Never call");
            };
            return Ok(CompletedExpression::NeverCall(never_call));
        }
        let mut expected = expected;
        let expression = evaluate_expression(
            self.context,
            items,
            self.type_interner,
            self.expression_builder,
            self.const_values,
            &mut expected,
            mismatch_context,
            value_mode,
            self.string_table,
            self.path_fork,
        )?;
        Ok(CompletedExpression::Value(expression))
    }

    /// Replace pending binding references with their resolved canonical operands.
    ///
    /// WHAT: rebuilds the ordered fragment by value in one flat pass over its items.
    /// WHY: the retained items belong to completion exactly once; substituting in place would
    ///      require a placeholder item, and cloning the fragment wholesale would copy RPN per probe.
    fn substitute_bindings(
        &mut self,
        items: Vec<ExpressionRpnItem>,
    ) -> Result<Vec<ExpressionRpnItem>, ExpressionParseError> {
        let mut substituted = Vec::with_capacity(items.len());
        for item in items {
            match item {
                ExpressionRpnItem::PendingNumericBinding {
                    binding,
                    span,
                    value_mode,
                    is_copy,
                } => {
                    let operand = self.binding_operand(binding, span, &value_mode, is_copy)?;
                    substituted.push(ExpressionRpnItem::Operand(operand.id()));
                }
                other => substituted.push(other),
            }
        }
        Ok(substituted)
    }

    /// Build the canonical operand for one resolved binding use.
    ///
    /// WHY: completion already owns the canonical type. Diagnostics and HIR consume its `TypeId`,
    ///      so an operand need not expand an owning display tree for every composite binding use.
    fn binding_operand(
        &mut self,
        binding: NumericBindingId,
        span: Option<SourceSpan>,
        authored_mode: &ValueMode,
        is_copy: bool,
    ) -> Result<OwnedExpr, ExpressionParseError> {
        let BindingUseFacts {
            type_id,
            declaration_id,
            value_mode: source_mode,
        } = self.binding_use_facts(binding)?;
        if is_copy {
            let projections = self
                .expression_builder
                .append_place_projections(Vec::new(), span)?;
            let place = self.expression_builder.append_place(
                crate::compiler_frontend::ast::expressions::expression_store::PlaceRecord {
                    root: declaration_id,
                    root_type_id: type_id,
                    projections,
                    type_id,
                    value_mode: source_mode,
                    span,
                },
                span,
            )?;
            return Ok(self.expression_builder.copy_with_type_id(
                place,
                type_id,
                span,
                *authored_mode,
            )?);
        }
        Ok(self.expression_builder.reference_with_type_id(
            declaration_id,
            type_id,
            span,
            source_mode,
        )?)
    }

    /// The facts one use of a numeric binding reads from its owner.
    ///
    /// WHAT: an installed binding answers from its resolved entry; a binding whose recipe is still
    ///       completing answers from its seeded cyclic facts.
    /// WHY: a forward producer can read the binding it updates while that binding resolves. Only
    ///      value references take the in-flight path; every other reader still requires the
    ///      installed entry.
    fn binding_use_facts(
        &mut self,
        binding: NumericBindingId,
    ) -> Result<BindingUseFacts, ExpressionParseError> {
        self.ensure_binding_resolved(binding)?;
        if matches!(
            self.progress.bindings.get(binding.as_usize()),
            Some(BindingSlot::Resolving(_))
        ) {
            return self.resolving_binding_facts(binding);
        }
        let resolved = self.resolved_entry(binding)?;
        Ok(BindingUseFacts {
            type_id: resolved.type_id,
            declaration_id: resolved.declaration_id,
            value_mode: resolved.value_mode.to_owned(),
        })
    }

    /// Read a cyclic use of a binding whose recipe is still completing.
    ///
    /// WHAT: seeds the binding's storage type once, then reads its row identity and authored mode.
    /// WHY: the seed is the type the binding installs with, so the forward producer that depends
    ///      on it is checked against final storage.
    fn resolving_binding_facts(
        &mut self,
        binding: NumericBindingId,
    ) -> Result<BindingUseFacts, ExpressionParseError> {
        let type_id = self.resolving_binding_type(binding)?;
        let state = self.progress.state.borrow();
        let row = state.binding(binding);
        Ok(BindingUseFacts {
            type_id,
            declaration_id: row.path,
            value_mode: row.value_mode.to_owned(),
        })
    }

    /// The storage type of a cyclic use of a binding whose recipe is still completing.
    ///
    /// WHAT: returns the seeded storage type, seeding it once when no nested demand has already
    ///       done so. Forward producers that feed the binding's class settle before the seed pins
    ///       its leaves.
    /// WHY: the seed is the initializer a cycle reads, so a forward producer must complete its
    ///      natural result first, or the leaves would pin to the default. A nested demand during
    ///      that settle reuses the seed it stores, so the leaves pin exactly once.
    fn resolving_binding_type(
        &mut self,
        binding: NumericBindingId,
    ) -> Result<TypeId, ExpressionParseError> {
        let index = binding.as_usize();
        let (shape, cached) = match self.progress.bindings.get(index) {
            Some(BindingSlot::Resolving(resolving)) => (resolving.shape, resolving.seed),
            _ => {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "a cyclic numeric use found no resolving binding",
                )
                .into());
            }
        };
        if let Some(type_id) = cached {
            return Ok(type_id);
        }
        let settle_shape = match shape {
            Some(shape) => Some(shape),
            None => {
                let class = self.progress.state.borrow().binding(binding).class;
                let forward = self.progress.state.borrow().class_is_forward(class);
                if forward {
                    let authored_order =
                        self.progress.state.borrow().binding_authored_order(binding);
                    Some(
                        self.progress
                            .state
                            .borrow_mut()
                            .intern_ordered_shape(KnownShape::Numeric(class), authored_order)?,
                    )
                } else {
                    None
                }
            }
        };
        if let Some(settle_shape) = settle_shape {
            self.settle_forward_producers(settle_shape)?;
        }
        // A nested demand that ran during the settle may already have seeded this binding.
        let seeded = match self.progress.bindings.get(index) {
            Some(BindingSlot::Resolving(resolving)) => resolving.seed,
            _ => None,
        };
        if let Some(type_id) = seeded {
            return Ok(type_id);
        }
        let type_id = self.seed_resolving_binding_type(binding, shape)?;
        if let Some(BindingSlot::Resolving(resolving)) = self.progress.bindings.get_mut(index) {
            resolving.seed = Some(type_id);
        }
        Ok(type_id)
    }

    /// The storage type one direct source binding contributes to a multi-bind slot.
    ///
    /// WHAT: an installed source answers from its resolved type; a source whose recipe is still
    ///       completing answers from its seeded storage type.
    /// WHY: a multi-bind producer may read a binding that is still resolving. That read must not
    ///      demand an installed entry the cycle has not produced yet.
    fn binding_use_type(
        &mut self,
        binding: NumericBindingId,
    ) -> Result<TypeId, ExpressionParseError> {
        self.ensure_binding_resolved(binding)?;
        if matches!(
            self.progress.bindings.get(binding.as_usize()),
            Some(BindingSlot::Resolving(_))
        ) {
            return self.resolving_binding_type(binding);
        }
        self.resolved_type(binding)
    }

    /// Seed the storage type of a binding whose recipe is still completing.
    ///
    /// WHAT: pins each numeric leaf of the binding's shape to its current canonical type, then
    ///       materialises the shape; a binding without a shape pins its own numeric class and
    ///       seeds its recorded annotation, the same storage type completion installs.
    /// WHY: the seed is the initializer and default fact a cycle can read before the recipe
    ///      finishes. Exact receivers make a later conflicting witness fail instead of retyping
    ///      storage silently.
    fn seed_resolving_binding_type(
        &mut self,
        binding: NumericBindingId,
        shape: Option<KnownShapeId>,
    ) -> Result<TypeId, ExpressionParseError> {
        let (class, span, authored_order) = {
            let state = self.progress.state.borrow();
            let row = state.binding(binding);
            (
                row.class,
                row.binding_span,
                state.binding_authored_order(binding),
            )
        };
        let mut state = self.progress.state.borrow_mut();
        // WHAT: storage seeds reuse the declaration's parse-time key.
        // WHY: completion happens after later receivers, but this witness labels the earlier
        // declaration; allocating a new key here would reverse their authored order.
        match shape {
            Some(shape) => {
                pin_numeric_leaves(
                    &mut state,
                    self.type_interner.environment(),
                    shape,
                    span,
                    authored_order,
                )?;
                // An annotation is the storage type completion installs, so a cyclic read seeds
                // that same type instead of the recipe's materialised shape.
                match binding_annotation_type(&state, binding) {
                    Some(annotated) => Ok(annotated),
                    None => materialise_known_shape(
                        &mut state,
                        self.type_interner.environment_mut_for_derived_types(),
                        shape,
                    ),
                }
            }
            None => {
                let type_id = numeric_class_type(&mut state, class)?;
                state.add_ordered_receiver_witness(
                    class,
                    type_id,
                    span,
                    authored_order,
                    self.type_interner.environment(),
                );
                // An annotation is the storage type completion installs, so a cyclic read seeds
                // that same type, exactly as the shaped arm does.
                Ok(binding_annotation_type(&state, binding).unwrap_or(type_id))
            }
        }
    }

    /// Complete retained casts and calls inside one ordered fragment.
    ///
    /// WHAT: `literal_destination` is the collection or map type the fragment's expected type names, when
    ///       it names one. It reaches only this fragment's literal operands, and only through their
    ///       optional entry check, which admits optional wraps at each raw nesting level; calls and casts complete
    ///       from their own expectations.
    fn complete_fragment_items(
        &mut self,
        mut remaining: std::vec::IntoIter<ExpressionRpnItem>,
        mut completed: Vec<ExpressionRpnItem>,
        mut resuming: bool,
        value_mode: &ValueMode,
        literal_destination: Option<TypeId>,
    ) -> Result<Vec<ExpressionRpnItem>, ExpressionParseError> {
        completed.reserve(remaining.len());
        loop {
            let result = if resuming {
                resuming = false;
                self.resume_fragment_item(*value_mode).map(|outcome| {
                    completed.push(match outcome {
                        CompletedExpression::Value(value) => ExpressionRpnItem::Operand(value.id()),
                        CompletedExpression::NeverCall(call) => ExpressionRpnItem::NeverCall(call),
                    })
                })
            } else if let Some(item) = remaining.next() {
                self.complete_fragment_item(item, value_mode, literal_destination, &mut completed)
            } else {
                break;
            };
            if let Err(ExpressionParseError::DirectiveOperand(mut wait)) = result {
                wait.frames
                    .push(DirectiveFrame::Numeric(Box::new(NumericFrame::Fragment {
                        prefix: completed,
                        remaining,
                    })));
                return Err(ExpressionParseError::DirectiveOperand(wait));
            }
            result?;
        }
        Ok(completed)
    }

    fn resume_fragment_item(
        &mut self,
        mode: ValueMode,
    ) -> Result<CompletedExpression, ExpressionParseError> {
        use crate::compiler_frontend::ast::{
            field_access,
            statements::{collections, fallible_handling},
        };
        match self.context.directive_frame() {
            Some(DirectiveFrame::Numeric(frame)) => match *frame {
                NumericFrame::Template(template) => self
                    .complete_template_value(template, mode)
                    .map(CompletedExpression::Value),
                NumericFrame::Call(owner) => {
                    let result = self.resume_arguments();
                    self.finish_arguments(owner, result)
                }
                NumericFrame::Cast(destination, handling, span) => {
                    let source = self.resume_fragment();
                    self.finish_cast(destination, handling, span, source)
                        .map(CompletedExpression::Value)
                }
                _ => Err(DirectiveFrame::wrong_owner().into()),
            },
            Some(DirectiveFrame::NumericValueBlock(frame)) => {
                super::value_production::resume_deferred_value_block(*frame, self)
                    .map(CompletedExpression::Value)
            }
            Some(DirectiveFrame::NumericCollection(frame)) => {
                collections::resume_deferred_collection(*frame, self)
                    .map(CompletedExpression::Value)
            }
            Some(DirectiveFrame::NumericPostfix(frame)) => {
                field_access::resume_retained_operand_continuation(*frame, self)
            }
            Some(DirectiveFrame::NumericReceiver(frame)) => {
                field_access::resume_deferred_receiver_call(*frame, self)
            }
            Some(DirectiveFrame::NumericCatch(frame)) => {
                fallible_handling::resume_deferred_catch_handler(*frame, self)
                    .map(CompletedExpression::Value)
            }
            _ => Err(DirectiveFrame::wrong_owner().into()),
        }
    }

    fn complete_template_value(
        &mut self,
        template: Rc<DeferredTemplateConstruction>,
        mode: ValueMode,
    ) -> Result<OwnedExpr, ExpressionParseError> {
        let result = crate::compiler_frontend::ast::templates::create_template_node::complete_deferred_template(&template, mode, self);
        DirectiveFrame::retain(result, || {
            DirectiveFrame::Numeric(Box::new(NumericFrame::Template(template)))
        })
    }

    // Keep cast, call and value-block scratch out of the completion loop frame.
    #[inline(never)]
    fn complete_fragment_item(
        &mut self,
        item: ExpressionRpnItem,
        value_mode: &ValueMode,
        literal_destination: Option<TypeId>,
        completed: &mut Vec<ExpressionRpnItem>,
    ) -> Result<(), ExpressionParseError> {
        match item {
            ExpressionRpnItem::PendingNumericCast {
                destination,
                handling,
                source,
                span,
            } => {
                let destination = match destination {
                    CastDestination::PendingOrderedEntry(shape) => {
                        let type_id = self.materialise_shape(shape)?;
                        let context = cast_target_context_for_type_id(
                            type_id,
                            self.type_interner.environment(),
                            self.string_table,
                            self.path_fork,
                        );
                        cast_destination_for_context(context, span)?
                    }
                    CastDestination::PendingArgument => {
                        return Err(DirectiveFrame::wrong_owner().into());
                    }
                    concrete => concrete,
                };
                let source = self.complete_items(source, ExpectedType::Infer, value_mode);
                let cast = self.finish_cast(destination, handling, span, source)?;
                completed.push(ExpressionRpnItem::Operand(cast.id()));
            }
            ExpressionRpnItem::PendingNumericCall { call, .. } => {
                match self.finish_deferred_call(*call)? {
                    CompletedExpression::Value(expression) => {
                        completed.push(ExpressionRpnItem::Operand(expression.id()));
                    }
                    // A completed terminating call keeps its payload in the fragment: statement
                    // position lifts it, and every value owner rejects it at the choke point.
                    CompletedExpression::NeverCall(never_call) => {
                        completed.push(ExpressionRpnItem::NeverCall(never_call));
                    }
                }
            }
            ExpressionRpnItem::PendingNumericExpression { expression, span } => {
                // Resume the expression through its ordinary construction owner.
                let value = match *expression {
                    DeferredExpression::ValueBlock(block) => {
                        crate::compiler_frontend::ast::statements::value_production::complete_deferred_value_block(block, self)?
                    }
                    DeferredExpression::CatchHandler(handler) => {
                        crate::compiler_frontend::ast::statements::fallible_handling::complete_deferred_catch_handler(*handler, self)?
                    }
                    DeferredExpression::OperandContinuation(payload) => {
                        match crate::compiler_frontend::ast::field_access::complete_retained_operand_continuation(*payload, self)? {
                            CompletedExpression::Value(value) => value,
                            CompletedExpression::NeverCall(call) => {
                                completed.push(ExpressionRpnItem::NeverCall(call));
                                return Ok(());
                            }
                        }
                    }
                    DeferredExpression::Collection(literal) => {
                        crate::compiler_frontend::ast::statements::collections::complete_deferred_collection(*literal, literal_destination, self)?
                    }
                    DeferredExpression::Template(template) => self.complete_template_value(template, *value_mode)?,
                    DeferredExpression::Map(literal) => {
                        crate::compiler_frontend::ast::statements::collections::complete_deferred_map(*literal, literal_destination, self)?
                    }
                    DeferredExpression::WaitingFieldLiteral(literal) => {
                        crate::compiler_frontend::ast::statements::collections::complete_waiting_field_literal(
                            literal, literal_destination, span, *value_mode, self,
                        )?
                    }
                };
                completed.push(ExpressionRpnItem::Operand(value.id()));
            }
            other => completed.push(other),
        }
        Ok(())
    }

    fn finish_deferred_call(
        &mut self,
        call: DeferredCall,
    ) -> Result<CompletedExpression, ExpressionParseError> {
        // The retained record's own contract-derived fact decides value versus termination; no
        // outer marker may disagree with it.
        let completion = call.completion();
        match call {
            DeferredCall::Source(mut deferred) => {
                let result = self.begin_arguments(std::mem::take(&mut deferred.arguments));
                self.finish_arguments(ArgumentOwner::Source(*deferred), result)
            }
            // The concrete-receiver producer owns the method constructor and its slot routing;
            // it resumes through this session's shared call-argument completion service.
            DeferredCall::Receiver(deferred) => {
                crate::compiler_frontend::ast::field_access::complete_deferred_receiver_call(
                    *deferred, self, completion,
                )
            }
            // The external-call producer owns the host constructor and its ABI slot routing; it
            // resumes through this session's shared call-argument completion service. Its retained
            // record carries the contract-derived completion kind so completion is not re-decided.
            DeferredCall::External(deferred) => complete_deferred_external_call(*deferred, self),
            // The generic-call producer owns the instantiation lane and its reserved request
            // ticket; it resumes through this session's shared call-argument completion service,
            // and the completed signature's return contract decides value versus Never.
            DeferredCall::Generic(deferred) => {
                crate::compiler_frontend::ast::generic_functions::complete_deferred_generic_call(
                    *deferred, self,
                )
            }
            DeferredCall::Custom(mut deferred) => {
                let result = self.begin_arguments(std::mem::take(&mut deferred.arguments));
                self.finish_arguments(ArgumentOwner::Custom(*deferred), result)
            }
        }
    }

    fn finish_cast(
        &mut self,
        destination: CastDestination,
        handling: CastHandling,
        span: Option<SourceSpan>,
        result: Result<OwnedExpr, ExpressionParseError>,
    ) -> Result<OwnedExpr, ExpressionParseError> {
        if let Err(ExpressionParseError::DirectiveOperand(mut wait)) = result {
            wait.frames
                .push(DirectiveFrame::Numeric(Box::new(NumericFrame::Cast(
                    destination,
                    handling,
                    span,
                ))));
            return Err(ExpressionParseError::DirectiveOperand(wait));
        }
        let source_value = result?;
        let CastDestination::Concrete {
            target_type_id,
            target,
            requires_optional_wrap_after_cast,
        } = destination
        else {
            crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "a concrete receiving type supplied a deferred entry"
            )
        };
        let cast = resolve_cast_expression(CastResolutionInput {
            source: source_value,
            target_type_id,
            target,
            requires_optional_wrap_after_cast,
            handling,
            scope_context: self.context,
            type_interner: &mut *self.type_interner,
            expression_builder: &mut *self.expression_builder,
            string_table: &mut *self.string_table,
            path_fork: &mut *self.path_fork,
            span,
        })?;
        Ok(cast)
    }

    fn begin_arguments(
        &mut self,
        arguments: Vec<DeferredCallArgument>,
    ) -> Result<Vec<CallArgument<OwnedExpr>>, ExpressionParseError> {
        self.collect_arguments(
            Vec::with_capacity(arguments.len()),
            arguments.into_iter(),
            false,
        )
    }

    fn resume_arguments(&mut self) -> Result<Vec<CallArgument<OwnedExpr>>, ExpressionParseError> {
        let NumericFrame::Arguments(prefix, remaining) = take_numeric_frame(self.context)? else {
            return Err(DirectiveFrame::wrong_owner().into());
        };
        self.collect_arguments(prefix, remaining, true)
    }

    fn collect_arguments(
        &mut self,
        mut completed_arguments: Vec<CallArgument<OwnedExpr>>,
        mut remaining: std::vec::IntoIter<DeferredCallArgument>,
        mut resuming: bool,
    ) -> Result<Vec<CallArgument<OwnedExpr>>, ExpressionParseError> {
        loop {
            let result = if resuming {
                resuming = false;
                self.resume_call_argument()
            } else if let Some(argument) = remaining.next() {
                self.complete_call_argument(argument)
            } else {
                break;
            };
            if let Err(ExpressionParseError::DirectiveOperand(mut wait)) = result {
                wait.frames
                    .push(DirectiveFrame::Numeric(Box::new(NumericFrame::Arguments(
                        completed_arguments,
                        remaining,
                    ))));
                return Err(ExpressionParseError::DirectiveOperand(wait));
            }
            completed_arguments.push(result?);
        }
        Ok(completed_arguments)
    }

    fn finish_arguments(
        &mut self,
        owner: ArgumentOwner,
        result: Result<Vec<CallArgument<OwnedExpr>>, ExpressionParseError>,
    ) -> Result<CompletedExpression, ExpressionParseError> {
        if let Err(ExpressionParseError::DirectiveOperand(mut wait)) = result {
            wait.frames
                .push(DirectiveFrame::Numeric(Box::new(NumericFrame::Call(owner))));
            return Err(ExpressionParseError::DirectiveOperand(wait));
        }
        let completed_arguments = result?;
        let deferred = match owner { ArgumentOwner::Source(call) => call, ArgumentOwner::Custom(call) => return crate::compiler_frontend::ast::expressions::custom_type_constructor::complete_deferred_custom_call(call,completed_arguments,self).map(CompletedExpression::Value) };
        let DeferredSourceCall {
            function_path,
            evaluation,
            success_result_type_ids,
            error_return_type_id,
            completion,
            expectations,
            arguments: _,
            call_span,
            authored_handling,
        } = deferred;
        // A terminating call declares no success slot and no error channel, so it has no authored
        // handling to replay and completion owns only the completed argument list.
        let callee_name = (completion == CallCompletion::Never).then(|| {
            self.path_fork.component(function_path).unwrap_or_else(|| {
                crate::compiler_bug!(
                    CompilerStage::AstConstruction,
                    "a resolved Never call has no terminal path component"
                )
            })
        });
        let args = resolve_user_function_call_arguments(
            &function_path,
            completed_arguments,
            &expectations,
            call_span,
            self.context,
            self.string_table,
            self.type_interner,
            self.expression_builder,
            self.const_values,
            self.path_fork,
        )?;
        if evaluation == CallableEvaluation::Const {
            validate_const_call_arguments(
                args.iter().map(|argument| argument.value),
                &function_path,
                call_span,
                self.context,
                self.expression_builder,
                self.const_values,
                self.path_fork,
            )?;
        }
        if let Some(name) = callee_name {
            return Ok(CompletedExpression::NeverCall(Box::new(NeverCall {
                target: NeverCallTarget::Source(function_path),
                receiver: None,
                arguments: args
                    .into_iter()
                    .map(|argument| argument.map_value(OwnedExpr::id))
                    .collect(),
                name,
                span: call_span,
            })));
        }
        let call = HandledFallibleCall {
            name: function_path,
            result_type_ids: success_result_type_ids,
            args,
            call_span,
        };
        let expression = match authored_handling {
            DeferredCallHandling::Unhandled => {
                self.finish_handled_call(call, error_return_type_id, evaluation)
            }
            DeferredCallHandling::Propagate { span } => {
                // Replay the authored `!` through the same constructor the completed call path
                // uses; the retention site already validated the callee's error slot and the
                // authored value requirement, so no second decision exists here.
                let propagation_span = span.or(call_span);
                let error_type = error_return_type_id.ok_or_else(|| {
                    InfrastructureFailure::internal(
                        CompilerStage::AstConstruction,
                        "retained propagated call lost its declared error slot",
                    )
                })?;
                call.into_expression(
                    FallibleHandling::Propagate,
                    propagation_span,
                    error_type,
                    self.expression_builder,
                )
            }
        }?;
        Ok(CompletedExpression::Value(expression))
    }

    fn complete_call_argument(
        &mut self,
        argument: DeferredCallArgument,
    ) -> Result<CallArgument<OwnedExpr>, ExpressionParseError> {
        let (shape, forward, result) = match argument {
            DeferredCallArgument::Ready(ready) => {
                return Ok(ready.map_value(|id| self.expression_builder.own(id)));
            }
            DeferredCallArgument::Retained { shape, expression } => {
                let value = self.complete_items_with_suffix(
                    expression.items,
                    expression.expected,
                    &expression.value_mode,
                    expression.suffix,
                );
                (shape, false, value)
            }
            DeferredCallArgument::Forward {
                shape, producer, ..
            } => (shape, true, self.take_forward_producer(producer, None)),
        };
        self.finish_argument(shape, forward, result)
    }

    fn finish_argument(
        &mut self,
        argument_shape: crate::compiler_frontend::ast::numeric_construction::DeferredCallArgumentShape,
        forward: bool,
        result: Result<OwnedExpr, ExpressionParseError>,
    ) -> Result<CallArgument<OwnedExpr>, ExpressionParseError> {
        if let Err(ExpressionParseError::DirectiveOperand(mut wait)) = result {
            wait.frames
                .push(DirectiveFrame::Numeric(Box::new(NumericFrame::Argument(
                    argument_shape,
                    forward,
                ))));
            return Err(ExpressionParseError::DirectiveOperand(wait));
        }
        let value = result?;
        if !self.progress.protected_typed_errors {
            validate_completed_typed_errors(self.expression_builder.view_owned(value)?)?;
        }
        let value_span = argument_shape
            .value_span
            .or(self.expression_builder.view_owned(value)?.span());
        let argument = match argument_shape.target_param {
            Some(name) => CallArgument::named(
                value,
                name,
                argument_shape.access_mode,
                value_span,
                argument_shape.target_span,
            ),
            None => CallArgument::positional(value, argument_shape.access_mode, value_span),
        };
        let argument = argument.with_marker_span(argument_shape.marker_span);
        let argument = match argument_shape.parameter_slot {
            Some(slot) => argument.with_parameter_slot(slot),
            None => argument,
        };
        Ok(argument.with_following_separator_span(argument_shape.following_separator_span))
    }

    fn finish_handled_call(
        &mut self,
        call: HandledFallibleCall,
        error_return_type_id: Option<TypeId>,
        evaluation: CallableEvaluation,
    ) -> Result<OwnedExpr, ExpressionParseError> {
        let Some(error_return_type_id) = error_return_type_id else {
            let call_path = call.name;
            let expression = call.into_plain_expression(self.expression_builder, evaluation)?;
            return if self.context.source_call_has_private_failure_lane(call_path) {
                Ok(self
                    .expression_builder
                    .with_private_call_failure_candidate(expression, call_path)?)
            } else {
                Ok(expression)
            };
        };
        // A retained call resumes in the authored position without a suffix: `!` propagation is
        // decided from the token stream at parse time and a resumed fragment cannot apply it, so
        // the call keeps the handled Recover shape that whole-expression catch completion owns.
        let expression = self
            .expression_builder
            .handled_fallible_function_call_with_typed_arguments(
                call.name,
                call.args,
                call.result_type_ids,
                error_return_type_id,
                FallibleExpressionHandling::Recover,
                call.call_span,
            )?;
        Ok(self.expression_builder.with_typed_error_producer(
            expression,
            error_return_type_id,
            None,
        )?)
    }

    fn pending_place(
        &mut self,
        target: &crate::compiler_frontend::ast::numeric_construction::PendingPlaceTarget,
    ) -> Result<PlaceId, ExpressionParseError> {
        let type_id = self.resolved_type(target.binding)?;
        let (declaration_id, value_mode) = {
            let resolved = self.resolved_entry(target.binding)?;
            (resolved.declaration_id, resolved.value_mode.to_owned())
        };
        let projections = self
            .expression_builder
            .append_place_projections(Vec::new(), target.span)?;
        Ok(self.expression_builder.append_place(
            crate::compiler_frontend::ast::expressions::expression_store::PlaceRecord {
                root: declaration_id,
                root_type_id: type_id,
                projections,
                type_id,
                value_mode,
                span: target.span,
            },
            target.span,
        )?)
    }
}

impl<'a, 'env> DeferredExpressionCompletion<'env> for Completion<'a, 'env> {
    fn shape_receiver(
        &mut self,
        shape: KnownShapeId,
    ) -> Result<Option<TypeId>, ExpressionParseError> {
        let mut state = self.progress.state.borrow_mut();
        let KnownShape::Numeric(class) = state.shape(shape) else {
            return Ok(None);
        };
        merged_receiver_type(&mut state, class)
    }

    fn session_services(&mut self) -> DeferredExpressionServices<'_, 'env> {
        DeferredExpressionServices {
            context: self.context,
            type_interner: &mut *self.type_interner,
            expression_builder: &mut *self.expression_builder,
            const_values: &mut *self.const_values,
            string_table: &mut *self.string_table,
            path_fork: &mut *self.path_fork,
        }
    }

    fn resume_deferred_body(&mut self) -> Result<Vec<AstNode>, ExpressionParseError> {
        self.resume_draft()
    }
    fn resolve_deferred_body(
        &mut self,
        body: DeferredBody,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        // A nested body shares this root's construction state, so its retained positions are the
        // root's own continuations in authored order; the retained frame/scope are not re-entered.
        self.resolve_draft(body.draft)
    }

    fn resolve_deferred_body_with_expectations(
        &mut self,
        body: DeferredBody,
        expectations: Option<&[TypeId]>,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        // `Some` installs the nested body's own receiving contract and `None` installs "no
        // override", so an inferred block masks an enclosing catch's slots rather than inheriting
        // them. The previous state is restored on both Ok and Err.
        self.progress
            .resolved_value_slots
            .push(expectations.map(<[TypeId]>::to_vec));
        let result = self.resolve_deferred_body(body);
        self.progress.resolved_value_slots.pop();
        result
    }

    fn resolve_continuation_nodes(
        &mut self,
        id: NumericContinuationId,
        expectations: &[TypeId],
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        self.finish_handler_nodes(id, expectations, false)
    }

    fn resume_continuation_nodes(
        &mut self,
        id: NumericContinuationId,
        expectations: &[TypeId],
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        self.finish_handler_nodes(id, expectations, true)
    }

    fn resume_deferred_body_with_expectations(
        &mut self,
        expectations: Option<&[TypeId]>,
    ) -> Result<Vec<AstNode>, ExpressionParseError> {
        self.progress
            .resolved_value_slots
            .push(expectations.map(<[TypeId]>::to_vec));
        let result = self.resume_draft();
        self.progress.resolved_value_slots.pop();
        result
    }

    fn resolve_template_intake_positions(
        &mut self,
        nodes: &[TemplateIrNodeId],
    ) -> Result<(), ExpressionParseError> {
        if let Some(DirectiveFrame::Numeric(batch)) = self.context.directive_frame_if(|frame| matches!(frame, DirectiveFrame::Numeric(frame) if matches!(**frame, NumericFrame::Batch { .. }))) {
            let NumericFrame::Batch { current, suffix, remaining, ranges, collections } = *batch else { unreachable!() };
            return self.finish_intake_batch(Some((current, suffix)), remaining, ranges, collections);
        }
        for &node in nodes {
            let counter = self
                .context
                .template_ir_store
                .borrow()
                .pending_range_counter(node);
            if let Some(counter) = counter {
                self.ensure_binding_resolved(counter)?;
                self.install_bound_template_range_headers(counter, self.resolved_entry(counter)?)?;
            }
        }
        let intakes = self
            .context
            .template_ir_store
            .borrow_mut()
            .take_pending_template_node_intakes(nodes);
        self.complete_template_intake_batch(intakes)
    }

    fn resolve_template_operand(
        &mut self,
        expression: DeferredNumericExpression,
        policy: crate::compiler_frontend::ast::numeric_construction::NumericPolicy,
    ) -> Result<OwnedExpr, ExpressionParseError> {
        let context = self.context;
        let _policy = context.enter_numeric_policy(policy);
        self.complete_statement_expression(StatementExpression::Retained(expression))
    }

    fn resume_template_operand(&mut self) -> Result<OwnedExpr, ExpressionParseError> {
        self.resume_operand_outcome()?.into_value()
    }

    fn resolve_statement_expression(
        &mut self,
        expression: StatementExpression,
    ) -> Result<OwnedExpr, ExpressionParseError> {
        self.complete_statement_expression(expression)
    }

    fn resolve_protected_statement_expression(
        &mut self,
        expression: StatementExpression,
    ) -> Result<OwnedExpr, ExpressionParseError> {
        // Fully qualified: the inherent method owns the construction and the protected-fragment
        // rule, and this impl must not resolve back to the ordinary entry point.
        Completion::resolve_protected_statement_expression(self, expression)
    }

    fn resume_fragment(&mut self) -> Result<OwnedExpr, ExpressionParseError> {
        let suffix = if let Some(DirectiveFrame::Numeric(frame)) = self.context.directive_frame_if(
            |f| matches!(f, DirectiveFrame::Numeric(n) if matches!(**n, NumericFrame::Suffix(_))),
        ) {
            let NumericFrame::Suffix(suffix) = *frame else {
                unreachable!()
            };
            suffix
        } else {
            DeferredExpressionSuffix::None
        };
        let expression = self
            .resume_expression()
            .and_then(CompletedExpression::into_value);
        self.finish_suffixed_fragment(expression, suffix)
    }

    fn resume_forward_producer(&mut self) -> Result<OwnedExpr, ExpressionParseError> {
        let producer = self.resume_producer()?;
        self.take_forward_producer(producer, None)
    }

    fn resume_settle_forward_producers(
        &mut self,
        shape: KnownShapeId,
    ) -> Result<(), ExpressionParseError> {
        self.resume_producer()?;
        self.settle_forward_producers(shape)
    }

    fn resume_protected_statement_expression(&mut self) -> Result<OwnedExpr, ExpressionParseError> {
        let previous = self.progress.protected_typed_errors;
        self.progress.protected_typed_errors = true;
        let result = self.resume_fragment();
        self.progress.protected_typed_errors = previous;
        result
    }

    fn resume_call_argument(&mut self) -> Result<CallArgument<OwnedExpr>, ExpressionParseError> {
        let NumericFrame::Argument(shape, forward) = take_numeric_frame(self.context)? else {
            return Err(DirectiveFrame::wrong_owner().into());
        };
        let result = if forward {
            self.resume_forward_producer()
        } else {
            self.resume_fragment()
        };
        self.finish_argument(shape, forward, result)
    }

    fn resolve_fragment(
        &mut self,
        items: Vec<ExpressionRpnItem>,
        expected: ExpectedType,
        value_mode: &ValueMode,
    ) -> Result<OwnedExpr, ExpressionParseError> {
        self.complete_items(items, expected, value_mode)
    }

    fn complete_call_argument(
        &mut self,
        argument: DeferredCallArgument,
    ) -> Result<CallArgument<OwnedExpr>, ExpressionParseError> {
        // Fully qualified: the inherent method owns the placement, and this impl must not recurse
        // back into the trait method.
        Completion::complete_call_argument(self, argument)
    }

    fn typed_errors_are_protected(&self) -> bool {
        self.progress.protected_typed_errors
    }

    fn materialise_shape(&mut self, shape: KnownShapeId) -> Result<TypeId, ExpressionParseError> {
        self.settle_forward_producers(shape)?;
        materialise_known_shape(
            &mut self.progress.state.borrow_mut(),
            self.type_interner.environment_mut_for_derived_types(),
            shape,
        )
    }

    fn settle_forward_producers(
        &mut self,
        shape: KnownShapeId,
    ) -> Result<(), ExpressionParseError> {
        loop {
            let next = self
                .progress
                .state
                .borrow_mut()
                .next_pending_forward_producer(shape)?;
            let Some(producer) = next else {
                return Ok(());
            };
            self.pull_forward_producer(producer, None)?;
        }
    }

    fn take_forward_producer(
        &mut self,
        producer: ForwardProducerId,
        expected: Option<ExpectedType>,
    ) -> Result<OwnedExpr, ExpressionParseError> {
        let completed = self
            .progress
            .state
            .borrow_mut()
            .take_completed_forward_producer(producer)?;
        if let Some(expression) = completed {
            return Ok(self.expression_builder.own(expression));
        }
        self.pull_forward_producer(producer, expected)?;
        let taken = self
            .progress
            .state
            .borrow_mut()
            .take_completed_forward_producer(producer)?;
        let expression = taken.ok_or_else(|| {
            InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "a forward producer was read while still resolving or after it was taken",
            )
        })?;
        Ok(self.expression_builder.own(expression))
    }
}

/// A pending declaration whose value is owned by a different authored position.
///
/// WHAT: an absent initializer with the resolved binding type and authored binding metadata.
/// WHY: range counters and inferred multi-bind targets are visible before their owning
///      continuation is emitted, but their values are either implicit or installed at another
///      authored position; neither needs a fabricated initializer.
fn absent_declaration(row: &PendingBindingRow, type_id: TypeId) -> Declaration {
    Declaration {
        id: row.path,
        type_id,
        type_syntax: None,
        value_mode: row.value_mode,
        value: DeclarationValue::Absent,
        binding_span: row.binding_span,
        config_contract: None,
    }
}

fn declaration_for(
    row: &PendingBindingRow,
    value: OwnedExpr,
    expressions: &mut AstExpressionBuilder,
) -> Result<Declaration, ExpressionParseError> {
    // Reuse unchanged occurrence metadata; changed access belongs to an isolated replacement.
    let expression = expressions.view_owned(value)?;
    let type_id = expression.value_type_id()?;
    let value = if expression.value_mode() == row.value_mode {
        value
    } else {
        let mut input = expression.to_completed_input(expressions)?;
        input.value_mode = row.value_mode;
        expressions.commit_replacement(input)?
    };
    Ok(Declaration {
        id: row.path,
        type_id,
        type_syntax: None,
        value_mode: row.value_mode,
        value: DeclarationValue::Initializer(value.id()),
        binding_span: row.binding_span,
        config_contract: None,
    })
}

/// Build the completed initializer of a copy or plain reference to another binding.
///
/// WHAT: the reference/copy keeps its source's own mode, while the
///       declaring expression's value mode is the target's authored marker (applied by
///       `declaration_for`).
/// WHY: ref/copy semantics read the source's declaration facts, but the target binding's
///      mutability is authored on the target statement, never inherited from the source.
fn alias_value(
    row: &PendingBindingRow,
    source_path: PathId,
    source_mode: &ValueMode,
    type_id: TypeId,
    is_copy: bool,
    expressions: &mut AstExpressionBuilder,
) -> Result<OwnedExpr, ExpressionParseError> {
    if is_copy {
        let projections = expressions.append_place_projections(Vec::new(), row.binding_span)?;
        let place = expressions.append_place(
            crate::compiler_frontend::ast::expressions::expression_store::PlaceRecord {
                root: source_path,
                root_type_id: type_id,
                projections,
                type_id,
                value_mode: *source_mode,
                span: row.binding_span,
            },
            row.binding_span,
        )?;
        Ok(expressions.copy_with_type_id(place, type_id, row.span, row.value_mode)?)
    } else {
        Ok(expressions.reference_with_type_id(source_path, type_id, row.span, *source_mode)?)
    }
}

fn immutable_binding_diagnostic(
    declaration_span: Option<SourceSpan>,
    assignment_span: Option<SourceSpan>,
) -> DiagnosticDraft {
    let diagnostic = names_declarations::invalid_assignment_target(
        InvalidAssignmentTargetReason::ImmutableBinding,
        None,
        None,
        None,
        assignment_span,
    );
    match declaration_span {
        Some(span) => diagnostic.with_label(
            Some(span),
            Some(LabelDraftMessage::ImmutableBindingDeclaration),
        ),
        None => diagnostic,
    }
}

/// Finish an option or Custom Type pattern against its completed subject.
///
/// WHAT: pending selectors resolve fields or option payloads from the completed type, and a
///       ready pattern checks its compatibility with that type.
/// WHY: a template selector's subject type is known only once its value completes at the body
///      root, so its capture pattern cannot finish while the template head parses.
fn finish_retained_selector_pattern<'env>(
    pattern: DeferredArmPattern,
    subject_type_id: TypeId,
    completion: &mut impl DeferredExpressionCompletion<'env>,
) -> Result<MatchPattern, ExpressionParseError> {
    match pattern {
        DeferredArmPattern::Ready(ready_pattern) => {
            let services = completion.session_services();
            ensure_pattern_compatible_with_subject(
                &ready_pattern,
                subject_type_id,
                services.type_interner.environment(),
            )?;
            Ok(ready_pattern)
        }
        DeferredArmPattern::PendingOption(pending) => {
            finish_pending_option_pattern(pending, subject_type_id, completion)
        }
        DeferredArmPattern::PendingChoice(pending) => {
            let services = completion.session_services();
            finish_pending_choice_pattern(
                pending,
                subject_type_id,
                services.type_interner.environment(),
            )
        }
        DeferredArmPattern::Retained(_) => Err(InfrastructureFailure::internal(
            CompilerStage::AstConstruction,
            "A template selector carried a statement-only retained pattern.",
        )
        .into()),
    }
}
