//! AST-owned failure classification and projection.
//!
//! Expressions retain origin witnesses and compact summaries. This owner walks evaluated AST,
//! effective TIR payloads and owned runtime handoffs, scopes catch protection and projects each
//! escaping origin once. Assertion-message rejection policy remains in assertion_message_effects.
//!
//! Expression walks reuse heap scratch between roots, so a long operand chain does not consume
//! thread stack. `Early` child results bypass parent exit actions and retain their protection. `Tail`
//! results run those actions before returning. Statement, block and template walkers use
//! recursion bounded by block and template nesting.

mod failure_equation;

use crate::compiler_frontend::compiler_messages::CompilerStage;
use crate::compiler_frontend::compiler_messages::diagnostics::families::choices_control_flow;
pub(crate) use failure_equation::{
    AuthoredFailureEquation, EquationPredicate, FailurePredicateEvaluation, PredicateNode,
    predicate_reachability,
};
use failure_equation::{EquationProjection, InactiveAssertionMessage, InactiveDeferredCatch};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use crate::compiler_frontend::ast::AstConstraintBoundary;
use crate::compiler_frontend::ast::ast_nodes::{
    AstFunctionIdentity, AstNode, Declaration, NodeKind,
};
use crate::compiler_frontend::ast::const_values::ConstValueStore;
use crate::compiler_frontend::ast::expressions::expression_store::{
    AstExpressionBuilder, ExprId, ExpressionOperationView, ExpressionStore, ExpressionView,
    PlaceProjectionView, ResolvedCallableTarget,
};
use crate::compiler_frontend::ast::expressions::expression_types::{
    CastHandling, FallibleExpressionHandling, FallibleHandling, ResolvedCastEvidence,
};
use crate::compiler_frontend::ast::expressions::failure_facts::{
    ExpressionFailureFacts, FailureDisposition, FailureSummary, ImplicitFailureContributor,
    ImplicitFailureContributorSummary, ImplicitFailureSource, WitnessCandidates,
    retain_bounded_witness_hops,
};
use crate::compiler_frontend::ast::statements::control_flow_exits::{
    ControlFlowExitScratch, ControlFlowExitSummary, folded_bool_condition,
    range_ordinal_update_is_emitted, statement_exits,
};
use crate::compiler_frontend::ast::statements::control_flow_exits::{
    StaticIfArm, StaticIfSelections, StaticIfSite,
};
use crate::compiler_frontend::ast::statements::match_patterns::MatchArm;
use crate::compiler_frontend::ast::statements::never_call::NeverCallTarget;
use crate::compiler_frontend::ast::statements::value_production::types::ValueBlock;
use crate::compiler_frontend::ast::templates::runtime_handoff::{
    OwnedRuntimeSlotApplicationHandoff, OwnedRuntimeTemplateHandoff, OwnedRuntimeTemplateNode,
    walk_owned_runtime_slot_application_handoff, walk_owned_runtime_template_handoff,
};
use crate::compiler_frontend::ast::templates::template_control_flow::{
    TemplateBranchSelector, TemplateLoopHeader,
};
use crate::compiler_frontend::ast::templates::tir::{
    LoopFailureSite, TemplateIrStore, TemplatePayload, TemplateTirReference, TirView,
    walk_tir_view_failure_payloads,
};
use crate::compiler_frontend::builtins::error_codes::BuiltinErrorCode;
use crate::compiler_frontend::compiler_errors::InfrastructureFailure;
use crate::compiler_frontend::compiler_messages::diagnostics::draft::DiagnosticDraft;
use crate::compiler_frontend::compiler_messages::{
    BuiltinFailureOriginKind, BuiltinFailureWitness, InvalidFallibleHandlingReason,
};
use crate::compiler_frontend::datatypes::FunctionReturnContract;
use crate::compiler_frontend::datatypes::ids::TypeId;
use crate::compiler_frontend::datatypes::numeric_scalar::NumericScalar;
use crate::compiler_frontend::instrumentation::{
    AstCounter, add_ast_counter, increment_ast_counter,
};
use crate::compiler_frontend::source::SourceSpan;
use crate::compiler_frontend::symbols::path_interner::PathId;
use rustc_hash::{FxHashMap, FxHashSet};

/// A classifier binds roots in their issuing phase or frozen AST owner. TIR is only
/// readable in the phase case; frozen payloads have already become neutral handoffs.
#[derive(Clone, Copy)]
pub(crate) enum FailureClassificationExpressions<'a> {
    Building(&'a AstExpressionBuilder),
    Frozen(&'a ExpressionStore),
}

impl<'a> From<&'a AstExpressionBuilder> for FailureClassificationExpressions<'a> {
    fn from(owner: &'a AstExpressionBuilder) -> Self {
        Self::Building(owner)
    }
}

impl<'a> From<&'a ExpressionStore> for FailureClassificationExpressions<'a> {
    fn from(owner: &'a ExpressionStore) -> Self {
        Self::Frozen(owner)
    }
}

impl<'a> FailureClassificationExpressions<'a> {
    fn view(self, id: ExprId) -> Result<ExpressionView<'a>, InfrastructureFailure> {
        match self {
            Self::Building(owner) => owner.view(id),
            Self::Frozen(owner) => owner.view(id),
        }
    }

    fn validate_view(self, view: ExpressionView<'_>) -> Result<(), InfrastructureFailure> {
        let owner = match self {
            Self::Building(owner) => owner.store(),
            Self::Frozen(owner) => owner,
        };
        if owner.owner_token() != view.owner_token() {
            return Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Failure classification received an expression from another owner.",
            ));
        }
        Ok(())
    }

    fn store(self) -> &'a ExpressionStore {
        match self {
            Self::Building(owner) => owner.store(),
            Self::Frozen(owner) => owner,
        }
    }

    fn builder(self) -> Result<&'a AstExpressionBuilder, InfrastructureFailure> {
        match self {
            Self::Building(owner) => Ok(owner),
            Self::Frozen(_) => Err(InfrastructureFailure::internal(
                CompilerStage::AstConstruction,
                "Build-only Template reached frozen failure classification.",
            )),
        }
    }
}

/// A control-flow effect targeting the current enclosing function.
///
/// The operator's authored span remains separate from the call/value span. Catch conflicts and
/// assertion policy consume these effects without reconstructing their source location.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EnclosingExitEffect {
    ErrorPropagation(Option<SourceSpan>),
    OptionPropagation(Option<SourceSpan>),
    FunctionReturn(Option<SourceSpan>),
    ErrorReturn(Option<SourceSpan>),
    InferredFailure(Option<SourceSpan>),
}

impl EnclosingExitEffect {
    pub(crate) fn span(&self) -> Option<SourceSpan> {
        match self {
            Self::ErrorPropagation(span)
            | Self::OptionPropagation(span)
            | Self::FunctionReturn(span)
            | Self::ErrorReturn(span)
            | Self::InferredFailure(span) => *span,
        }
    }
}

/// Selects the enclosing exits relevant to the caller's semantic rule.
#[derive(Clone, Copy)]
pub(crate) enum ExitClassification {
    AssertionMessage,
    ExplicitPropagation,
}

pub(crate) fn classify_enclosing_exit_effect<'a>(
    expression: ExpressionView<'_>,
    template_ir_store: &TemplateIrStore,
    classification: ExitClassification,
    expression_builder: impl Into<FailureClassificationExpressions<'a>>,
) -> Result<Option<EnclosingExitEffect>, InfrastructureFailure> {
    let expression_builder = expression_builder.into();
    expression_builder.validate_view(expression)?;
    let purpose = match classification {
        ExitClassification::AssertionMessage => TraversalPurpose::AssertionMessage,
        ExitClassification::ExplicitPropagation => TraversalPurpose::ExplicitPropagation,
    };
    classify_expression(
        expression,
        template_ir_store,
        &mut TraversalState::new(purpose, expression_builder),
    )
}

pub(crate) fn pending_body_failure_facts<'a>(
    nodes: &[AstNode],
    template_ir_store: &TemplateIrStore,
    expression_builder: impl Into<FailureClassificationExpressions<'a>>,
) -> Result<ExpressionFailureFacts, InfrastructureFailure> {
    let expression_builder = expression_builder.into();
    let mut state = TraversalState::new(
        TraversalPurpose::PendingSummary(ExpressionFailureFacts::default()),
        expression_builder,
    );
    classify_nodes(nodes, template_ir_store, &mut state)?;

    // Traversal mutates the selected job's result, never replaces its purpose.
    let TraversalPurpose::PendingSummary(facts) = state.purpose else {
        crate::compiler_bug!(
            CompilerStage::AstConstruction,
            "pending-summary traversal retains its purpose"
        );
    };
    Ok(facts)
}

#[cfg(test)]
pub(crate) fn pending_expression_failure_facts<'a>(
    expression: ExpressionView<'_>,
    template_ir_store: &TemplateIrStore,
    expression_builder: impl Into<FailureClassificationExpressions<'a>>,
) -> Result<ExpressionFailureFacts, InfrastructureFailure> {
    pending_expression_failure_facts_with_options(
        expression,
        template_ir_store,
        expression_builder,
        false,
        RootProtection::Respect,
    )
}

/// Collects failures from the protected expression, before this catch is attached.
/// The root call may already carry its recovery representation; nested handlers stay protected.
pub(crate) fn pending_catch_failure_facts<'a>(
    expression: ExpressionView<'_>,
    template_ir_store: &TemplateIrStore,
    expression_builder: impl Into<FailureClassificationExpressions<'a>>,
) -> Result<ExpressionFailureFacts, InfrastructureFailure> {
    pending_expression_failure_facts_with_options(
        expression,
        template_ir_store,
        expression_builder,
        false,
        RootProtection::Ignore,
    )
}

/// Collects failures authored in a parsed expression, including template contributions.
///
/// Generated template loop guards belong to the emitted runtime handoff. Caching them before
/// normalization would report a failure even when that loop folds away.
pub(crate) fn pending_authored_expression_failure_facts<'a>(
    expression: ExpressionView<'_>,
    template_ir_store: &TemplateIrStore,
    expression_builder: impl Into<FailureClassificationExpressions<'a>>,
) -> Result<ExpressionFailureFacts, InfrastructureFailure> {
    pending_expression_failure_facts_with_options(
        expression,
        template_ir_store,
        expression_builder,
        true,
        RootProtection::Respect,
    )
}

fn pending_expression_failure_facts_with_options<'a>(
    expression: ExpressionView<'_>,
    template_ir_store: &TemplateIrStore,
    expression_builder: impl Into<FailureClassificationExpressions<'a>>,
    suppress_generated_loop_failures: bool,
    root_protection: RootProtection,
) -> Result<ExpressionFailureFacts, InfrastructureFailure> {
    let expression_builder = expression_builder.into();
    expression_builder.validate_view(expression)?;
    let mut state = TraversalState::new(
        TraversalPurpose::PendingSummary(ExpressionFailureFacts::default()),
        expression_builder,
    );
    state.suppress_generated_loop_failures = suppress_generated_loop_failures;
    classify_expression_with_root_protection(
        expression,
        template_ir_store,
        &mut state,
        root_protection,
    )?;

    // Traversal mutates the selected job's result, never replaces its purpose.
    let TraversalPurpose::PendingSummary(facts) = state.purpose else {
        crate::compiler_bug!(
            CompilerStage::AstConstruction,
            "pending-summary traversal retains its purpose"
        );
    };
    Ok(facts)
}

/// Flat owning projection: no expression summary contains descendant witness lists.
#[derive(Default)]
pub(crate) struct PendingFailureFacts {
    pub(crate) summary: ExpressionFailureFacts,
    pub(crate) implicit: Vec<ImplicitFailureContributor>,
    pub(crate) deferred_custom_catches: Vec<CollectedDeferredCustomCatchCheck>,
    pub(crate) formed_closures: Vec<ClosureFormation>,
}

pub(crate) struct ClosureFormation {
    pub(crate) path: PathId,
    /// A closure in a validation-only region does not contribute symbolic guarantees.
    pub(crate) selected: bool,
}

pub(crate) struct CollectedDeferredCustomCatchCheck<Candidate = ImplicitFailureContributor> {
    pub(crate) catch_span: Option<SourceSpan>,
    pub(crate) error_type_id: TypeId,
    pub(crate) typed_producer_span: Option<SourceSpan>,
    pub(crate) candidates: Vec<Candidate>,
    pub(crate) eligibility_only: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct SelectedSourceCall {
    pub(crate) span: SourceSpan,
    /// Skipped selected source counts for fast math, but cannot fail or suspend.
    pub(crate) executable: bool,
}

#[derive(Default)]
pub(crate) struct PendingFunctionFailureFacts {
    pub(crate) body: PendingFailureFacts,
    pub(crate) assertion_message_calls: Vec<ImplicitFailureContributor>,
    pub(crate) selected_source_calls: Vec<SelectedSourceCall>,
    live_statement_sites: Option<Vec<SourceSpan>>,
}

impl PendingFunctionFailureFacts {
    /// Authored sites reached in a body with statement constraints. Skipped calls can still
    /// supply fast-use evidence, but only a boundary with a live site can use it.
    pub(crate) fn live_statement_sites(&self) -> &[SourceSpan] {
        self.live_statement_sites.as_deref().unwrap_or_default()
    }
}

pub(crate) struct ConditionedFailureContributor {
    pub(crate) origin: ImplicitFailureContributor,
    pub(crate) condition: EquationPredicate,
}

#[derive(Default)]
pub(crate) struct SelectedFunctionFailureFacts {
    pub(crate) predicates: Vec<PredicateNode>,
    pub(crate) contributors: Vec<ConditionedFailureContributor>,
    pub(crate) assertion_message_calls: Vec<ConditionedFailureContributor>,
    pub(crate) deferred_custom_catches:
        Vec<CollectedDeferredCustomCatchCheck<ConditionedFailureContributor>>,
}

#[derive(Default)]
pub(crate) struct SkippedRequests {
    pub(crate) bodies: FxHashSet<PathId>,
    // A dead tail has no branch owner. Match the authored call or constructor token
    // rather than its instance, which an active occurrence can also request.
    pub(crate) sites: FxHashSet<SourceSpan>,
}

/// Transient executable ownership for delayed request slots, not a HIR failure fact.
#[derive(Default)]
pub(crate) struct SelectedRequestActivity {
    skipped_bodies: RefCell<SkippedRequests>,
    formations: FxHashMap<AstFunctionIdentity, Vec<PathId>>,
}

impl SelectedRequestActivity {
    /// A constant short-circuit can erase a whole operand before this walk. Keep
    /// constructor demands only if their authored expression survives selection.
    pub(crate) fn expect_constructor(&mut self, site: Option<SourceSpan>) {
        if let Some(site) = site {
            self.skipped_bodies.get_mut().sites.insert(site);
        }
    }

    pub(crate) fn into_active_bodies(
        self,
        closure_bodies: &FxHashSet<PathId>,
    ) -> (SkippedRequests, FxHashSet<PathId>) {
        let mut formed_closures = FxHashSet::default();
        let mut pending = Vec::new();
        for (identity, formations) in &self.formations {
            if !matches!(identity, AstFunctionIdentity::Authored(path) if closure_bodies.contains(path))
            {
                pending.extend(formations.iter().copied());
            }
        }
        // An unformed closure cannot activate a nested closure by mentioning its literal.
        while let Some(path) = pending.pop() {
            if formed_closures.insert(path)
                && let Some(formations) = self.formations.get(&AstFunctionIdentity::Authored(path))
            {
                pending.extend(formations.iter().copied());
            }
        }
        (self.skipped_bodies.into_inner(), formed_closures)
    }
}

impl SelectedFunctionFailureFacts {
    pub(crate) fn assertion_validation_paths(&self) -> impl Iterator<Item = PathId> {
        let reachable = predicate_reachability(
            &self.predicates,
            self.assertion_message_calls
                .iter()
                .map(|item| item.condition),
        );
        self.predicates
            .iter()
            .zip(reachable)
            .filter_map(|(predicate, reachable)| match predicate {
                PredicateNode::Call { target, .. } if reachable => Some(*target),
                _ => None,
            })
    }
}

/// Project executable producers and source obligations from the already-selected concrete AST.
pub(crate) fn selected_function_failure_facts<'a>(
    nodes: &[AstNode],
    template_ir_store: &TemplateIrStore,
    constants: &ConstValueStore,
    expression_builder: impl Into<FailureClassificationExpressions<'a>>,
    mut request_activity: Option<&mut SelectedRequestActivity>,
) -> Result<HashMap<AstFunctionIdentity, SelectedFunctionFailureFacts>, InfrastructureFailure> {
    let expression_builder = expression_builder.into();
    let selections = StaticIfSelections::default();
    let mut result = HashMap::new();
    for node in nodes {
        let (Some(identity), NodeKind::Function(_, _, body) | NodeKind::EntryStart(_, body)) =
            (node.function_identity(), &node.kind)
        else {
            continue;
        };
        let predicates = RefCell::default();
        let handler_routes = RefCell::default();
        let formed_closures = RefCell::default();
        let mut state = TraversalState::new(
            TraversalPurpose::SelectedProjection(SelectedFunctionFailureFacts::default()),
            expression_builder,
        )
        .with_constants(constants);
        state.equation = Some(EquationProjection::new(
            &predicates,
            &handler_routes,
            &selections,
        ));
        if let Some(activity) = request_activity.as_deref() {
            state.skipped_request_bodies = Some(&activity.skipped_bodies);
            state.formed_closure_paths = Some(&formed_closures);
        }
        classify_nodes(body, template_ir_store, &mut state)?;
        let TraversalPurpose::SelectedProjection(mut facts) =
            std::mem::replace(&mut state.purpose, TraversalPurpose::AuthoredEquation)
        else {
            crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "selected projection retains its purpose"
            );
        };
        drop(state);
        let formed = formed_closures.into_inner();
        if !formed.is_empty()
            && let Some(activity) = request_activity.as_deref_mut()
        {
            activity.formations.insert(identity, formed);
        }
        let conditions = facts
            .contributors
            .iter_mut()
            .chain(&mut facts.assertion_message_calls)
            .chain(
                facts
                    .deferred_custom_catches
                    .iter_mut()
                    .flat_map(|check| &mut check.candidates),
            )
            .map(|item| &mut item.condition);
        facts.predicates =
            failure_equation::retain_predicates(predicates.into_inner().detach(), conditions);
        result.insert(identity, facts);
    }
    Ok(result)
}

pub(crate) fn collect_expression_failure_facts<'a>(
    expression: ExpressionView<'_>,
    template_ir_store: &TemplateIrStore,
    expression_builder: impl Into<FailureClassificationExpressions<'a>>,
) -> Result<PendingFailureFacts, InfrastructureFailure> {
    let expression_builder = expression_builder.into();
    expression_builder.validate_view(expression)?;
    let mut state = TraversalState::new(
        TraversalPurpose::ExpressionProjection(PendingFailureFacts::default()),
        expression_builder,
    );
    classify_expression(expression, template_ir_store, &mut state)?;

    // Traversal mutates the selected job's result, never replaces its purpose.
    let TraversalPurpose::ExpressionProjection(facts) = state.purpose else {
        crate::compiler_bug!(
            CompilerStage::AstConstruction,
            "expression projection retains its purpose"
        );
    };
    Ok(facts)
}

pub(crate) fn pending_function_failure_facts<'a>(
    nodes: &[AstNode],
    template_ir_store: &TemplateIrStore,
    expression_builder: impl Into<FailureClassificationExpressions<'a>>,
) -> Result<PendingFunctionFailureFacts, InfrastructureFailure> {
    let state = TraversalState::new(
        TraversalPurpose::FunctionProjection(PendingFunctionFailureFacts::default()),
        expression_builder.into(),
    );
    project_function_failure_facts(nodes, template_ir_store, state)
}

fn project_function_failure_facts(
    nodes: &[AstNode],
    template_ir_store: &TemplateIrStore,
    mut state: TraversalState<'_>,
) -> Result<PendingFunctionFailureFacts, InfrastructureFailure> {
    classify_nodes(nodes, template_ir_store, &mut state)?;

    // Traversal mutates the selected job's result, never replaces its purpose.
    let TraversalPurpose::FunctionProjection(facts) = state.purpose else {
        crate::compiler_bug!(
            CompilerStage::AstConstruction,
            "function projection retains its purpose"
        );
    };
    Ok(facts)
}

/// Project one typed body's failure terms before consulting any provisional callee summaries.
pub(crate) fn project_failure_equation<'a>(
    nodes: &[AstNode],
    return_contract: &FunctionReturnContract,
    template_ir_store: &TemplateIrStore,
    constants: &ConstValueStore,
    expression_builder: impl Into<FailureClassificationExpressions<'a>>,
    selections: &StaticIfSelections,
) -> Result<AuthoredFailureEquation, InfrastructureFailure> {
    let expression_builder = expression_builder.into();
    let predicates = RefCell::default();
    let handler_routes = RefCell::default();
    let mut state = TraversalState::new(TraversalPurpose::AuthoredEquation, expression_builder)
        .with_constants(constants);
    state.equation = Some(EquationProjection::new(
        &predicates,
        &handler_routes,
        selections,
    ));
    classify_nodes(nodes, template_ir_store, &mut state)?;
    let Some(equation) = state.equation.take() else {
        crate::compiler_bug!(
            CompilerStage::AstConstruction,
            "authored failure projection lost its equation"
        );
    };
    let escape = equation.escape;
    let inactive_catches = equation.inactive_catches;
    let inactive_assertions = equation.inactive_assertions;
    drop(state);
    Ok(AuthoredFailureEquation {
        predicates: predicates.into_inner().detach(),
        escape,
        has_ordinary_no_error_return: return_contract
            .ordinary()
            .is_some_and(|returns| returns.error().is_none()),
        inactive_catches,
        inactive_assertions,
    })
}

/// Closed AST-local verdicts for retained typed bodies, never public concrete call summaries.
///
/// WHAT: classifies bodies once and closes their stable escaping-call edges with a worklist.
///       Only catch executability consumes provisional callee activity. Those queries retain
///       reverse dependencies and batch affected bodies after stable activation has drained.
///       The finalizer uses these provisional facts for dormant generic source checks.
///       Selected concrete bodies retain their exact reachability terms separately.
/// WHY: known bodies begin at the lattice bottom, so origin-free recursion stays infallible.
///      Unknown callees remain conservative. Unrelated bodies and summary-insensitive call
///      chains never reopen their AST, while dormant handler validation retains its scope.
pub(crate) struct AstBuiltinFailureSummaries {
    functions: HashMap<AstFunctionIdentity, PendingFunctionFailureFacts>,
    active: HashSet<PathId>,
    known_functions: HashSet<PathId>,
}

/// Extra selection facts available while validating a dormant generic body.
pub(crate) struct TemplateFailureSelection<'a> {
    pub(crate) boundaries: &'a [AstConstraintBoundary],
    pub(crate) typed_call_is_infallible: &'a dyn Fn(SourceSpan) -> bool,
}

impl AstBuiltinFailureSummaries {
    pub(crate) fn compute<'a>(
        node_groups: &[&[AstNode]],
        template_selection: Option<TemplateFailureSelection<'_>>,
        template_ir_store: &TemplateIrStore,
        constants: &ConstValueStore,
        expression_builder: impl Into<FailureClassificationExpressions<'a>>,
    ) -> Result<Self, InfrastructureFailure> {
        let expression_builder = expression_builder.into();
        let mut bodies = HashMap::new();
        for nodes in node_groups {
            for node in *nodes {
                let (identity, body) = match &node.kind {
                    NodeKind::Function(path, _, body) => {
                        (AstFunctionIdentity::Authored(*path), body)
                    }
                    NodeKind::EntryStart(_, body) => (AstFunctionIdentity::Entry, body),
                    _ => continue,
                };
                bodies.insert(identity, body.as_slice());
            }
        }
        // Only authored declarations can be call targets; the entry body has no call surface.
        let known_functions: HashSet<PathId> = bodies
            .keys()
            .filter_map(|identity| match identity {
                AstFunctionIdentity::Authored(path) => Some(*path),
                AstFunctionIdentity::Entry => None,
            })
            .collect();
        let statement_boundary_functions: FxHashSet<_> = template_selection
            .iter()
            .flat_map(|selection| selection.boundaries)
            .filter(|boundary| boundary.statement.is_some())
            .map(|boundary| boundary.function)
            .collect();
        let mut functions = HashMap::with_capacity(bodies.len());
        let mut active = HashSet::new();
        let mut activation_queue = Vec::new();
        let mut activation_dependants: HashMap<PathId, HashSet<AstFunctionIdentity>> =
            HashMap::new();
        let mut classification_dependants: HashMap<PathId, HashSet<AstFunctionIdentity>> =
            HashMap::new();
        let mut dirty: HashSet<AstFunctionIdentity> = bodies.keys().copied().collect();

        while !dirty.is_empty() {
            // A wave observes all stable activations from the previous wave, not one callee
            // at a time. Within each body the traversal retains authored witness order.
            let mut batch: Vec<_> = dirty.drain().collect();
            batch.sort_unstable();
            for identity in batch {
                let body = bodies[&identity];
                increment_ast_counter(AstCounter::FailureSummaryBodiesClassified);
                add_ast_counter(AstCounter::FailureSummaryBodyNodesClassified, body.len());
                let dependencies = RefCell::default();
                let source_calls = RefCell::default();
                let projection = PendingFunctionFailureFacts {
                    live_statement_sites: statement_boundary_functions
                        .contains(&identity)
                        .then(Vec::new),
                    ..PendingFunctionFailureFacts::default()
                };
                let mut state = TraversalState::new(
                    TraversalPurpose::FunctionProjection(projection),
                    expression_builder,
                )
                .with_constants(constants)
                .with_call_summaries(&active, &known_functions, &dependencies);
                state.selected_source_calls = Some(&source_calls);
                state.typed_call_is_infallible = template_selection
                    .as_ref()
                    .map(|selection| selection.typed_call_is_infallible);
                let mut facts = project_function_failure_facts(body, template_ir_store, state)?;
                facts.selected_source_calls = source_calls.into_inner();
                for dependency in dependencies.into_inner() {
                    classification_dependants
                        .entry(dependency)
                        .or_default()
                        .insert(identity);
                }
                for contributor in &facts.body.implicit {
                    if let ImplicitFailureSource::PrivateCall(callee) = contributor.source
                        && known_functions.contains(&callee)
                        && !active.contains(&callee)
                    {
                        activation_dependants
                            .entry(callee)
                            .or_default()
                            .insert(identity);
                    }
                }
                let self_path = match identity {
                    AstFunctionIdentity::Authored(path) => Some(path),
                    AstFunctionIdentity::Entry => None,
                };
                if let Some(path) = self_path
                    && !active.contains(&path)
                    && facts.body.implicit.iter().any(|contributor| {
                        Self::source_is_active(contributor, &active, &known_functions)
                    })
                {
                    active.insert(path);
                    activation_queue.push(path);
                }
                functions.insert(identity, facts);
            }

            // Escaping calls need only their retained contributors. Draining this closure
            // first batches all changed catch dependencies before reopening any body.
            while let Some(callee) = activation_queue.pop() {
                if let Some(dependants) = classification_dependants.remove(&callee) {
                    dirty.extend(dependants);
                }
                if let Some(dependants) = activation_dependants.remove(&callee) {
                    for dependant in dependants {
                        let AstFunctionIdentity::Authored(path) = dependant else {
                            continue;
                        };
                        if active.insert(path) {
                            activation_queue.push(path);
                        }
                    }
                }
            }
        }
        Ok(Self {
            functions,
            active,
            known_functions,
        })
    }

    pub(crate) fn function_facts(
        &self,
        identity: AstFunctionIdentity,
    ) -> Option<&PendingFunctionFailureFacts> {
        self.functions.get(&identity)
    }

    #[cfg(test)]
    pub(crate) fn into_function_facts(
        self,
    ) -> HashMap<AstFunctionIdentity, PendingFunctionFailureFacts> {
        self.functions
    }

    pub(crate) fn is_active(&self, contributor: &ImplicitFailureContributor) -> bool {
        Self::source_is_active(contributor, &self.active, &self.known_functions)
    }

    fn source_is_active(
        contributor: &ImplicitFailureContributor,
        active_private_calls: &HashSet<PathId>,
        known_function_paths: &HashSet<PathId>,
    ) -> bool {
        match contributor.source {
            ImplicitFailureSource::NumericOperation
            | ImplicitFailureSource::CompoundWriteBack { .. } => !contributor.codes.is_empty(),
            ImplicitFailureSource::AuthoredCastConversion => true,
            ImplicitFailureSource::PrivateCall(path) => {
                !known_function_paths.contains(&path) || active_private_calls.contains(&path)
            }
        }
    }

    pub(crate) fn first_active<'a>(
        &self,
        contributors: &'a [ImplicitFailureContributor],
    ) -> Option<&'a ImplicitFailureContributor> {
        // The first policy candidate is the selection: no later contributor displaces a call,
        // and an origin's own write-back is found by the cursor's single lookahead.
        WitnessCandidates::new(contributors)
            .next_candidate(
                |contributor| Ok::<_, std::convert::Infallible>(self.is_active(contributor)),
                ImplicitFailureContributor::witness_site,
            )
            .unwrap_or_else(|never| match never {})
    }

    pub(crate) fn witness(
        &self,
        contributor: &ImplicitFailureContributor,
    ) -> BuiltinFailureWitness {
        self.search_witness(contributor, &mut HashSet::new())
    }

    /// Depth-first witness search with an explicit stack of entered bodies.
    ///
    /// WHAT: follows each entered body's candidates in policy order. A numeric or write-back
    ///       candidate is the origin. A callee without retained facts is an unavailable leaf:
    ///       its hop stays the visible boundary and the search stops without an origin beyond
    ///       it. A body that runs out of candidates is popped with its hop.
    /// WHY: a recursive call can precede the real producer in source order, so a call into an
    ///      already-entered body is skipped rather than ending the search. An entered body is
    ///      either on the current path (a back-edge) or already exhausted. An exhausted body has
    ///      no origin or leaf reachable without passing through bodies still on the path, so
    ///      re-entering it can never change the witness. Each body is therefore expanded at
    ///      most once per search, recorded in the caller's empty `entered` set.
    fn search_witness(
        &self,
        root: &ImplicitFailureContributor,
        entered: &mut HashSet<PathId>,
    ) -> BuiltinFailureWitness {
        let mut witness = BuiltinFailureWitness {
            call_spans: Vec::new(),
            origin_span: None,
            origin: BuiltinFailureOriginKind::Operation,
            elided_call_hops: 0,
        };
        let mut stack: Vec<WitnessCandidates<'_, ImplicitFailureContributor>> = Vec::new();
        let mut hops: Vec<Option<SourceSpan>> = Vec::new();
        let mut next = Some(root);
        loop {
            if let Some(contributor) = next.take() {
                match contributor.source {
                    ImplicitFailureSource::NumericOperation
                    | ImplicitFailureSource::AuthoredCastConversion => {
                        witness.origin_span = contributor.span;
                        witness.origin = BuiltinFailureOriginKind::Operation;
                        break;
                    }
                    ImplicitFailureSource::CompoundWriteBack { target, .. } => {
                        witness.origin_span = contributor.span;
                        witness.origin = BuiltinFailureOriginKind::CompoundWriteBack { target };
                        break;
                    }
                    ImplicitFailureSource::PrivateCall(callee) => {
                        let Some(facts) =
                            self.functions.get(&AstFunctionIdentity::Authored(callee))
                        else {
                            hops.push(contributor.span);
                            break;
                        };
                        if entered.insert(callee) {
                            hops.push(contributor.span);
                            stack.push(WitnessCandidates::new(&facts.body.implicit));
                        }
                    }
                }
            }

            let Some(candidates) = stack.last_mut() else {
                break;
            };
            next = candidates
                .next_candidate(
                    |candidate| Ok::<_, std::convert::Infallible>(self.is_active(candidate)),
                    ImplicitFailureContributor::witness_site,
                )
                .unwrap_or_else(|never| match never {});
            if next.is_none() {
                stack.pop();
                hops.pop();
            }
        }

        retain_bounded_witness_hops(&mut witness, hops);
        witness
    }

    /// Witness search that also reports how many bodies it expanded.
    #[cfg(test)]
    pub(crate) fn witness_with_expanded_bodies(
        &self,
        contributor: &ImplicitFailureContributor,
    ) -> (BuiltinFailureWitness, usize) {
        let mut entered = HashSet::new();
        let witness = self.search_witness(contributor, &mut entered);
        (witness, entered.len())
    }
}

/// An explicit exit inside protected work still targets the function, never the catch.
pub(crate) fn explicit_propagation_catch_diagnostic<'a>(
    expression: ExpressionView<'_>,
    template_ir_store: &TemplateIrStore,
    expression_builder: impl Into<FailureClassificationExpressions<'a>>,
) -> Result<Option<DiagnosticDraft>, InfrastructureFailure> {
    let expression_builder = expression_builder.into();
    expression_builder.validate_view(expression)?;
    if expression
        .failure_facts()
        .is_none_or(|facts| facts.postfix_exit_span.is_none())
    {
        return Ok(None);
    }
    let effect = classify_enclosing_exit_effect(
        expression,
        template_ir_store,
        ExitClassification::ExplicitPropagation,
        expression_builder,
    )?;
    Ok(effect.map(|effect| {
        let reason = match effect {
            EnclosingExitEffect::OptionPropagation(_) => {
                InvalidFallibleHandlingReason::OptionPropagationCatchConflict
            }
            _ => InvalidFallibleHandlingReason::ExplicitPropagationCatchConflict,
        };
        choices_control_flow::invalid_fallible_handling(reason, effect.span())
    }))
}

enum TraversalPurpose {
    AssertionMessage,
    ExplicitPropagation,
    PendingSummary(ExpressionFailureFacts),
    ExpressionProjection(PendingFailureFacts),
    FunctionProjection(PendingFunctionFailureFacts),
    SelectedProjection(SelectedFunctionFailureFacts),
    AuthoredEquation,
    PrivateCallCandidates(Vec<ImplicitFailureContributor>),
    CatchFailureCandidates(Vec<ImplicitFailureContributor>),
}

struct TraversalState<'a> {
    expression_builder: FailureClassificationExpressions<'a>,
    purpose: TraversalPurpose,
    loop_depth: usize,
    visited_templates: HashSet<TemplateTirReference>,
    protected_failure_depth: usize,
    active_private_calls: Option<&'a HashSet<PathId>>,
    known_function_paths: Option<&'a HashSet<PathId>>,
    summary_dependencies: Option<&'a RefCell<HashSet<PathId>>>,
    /// Records symbolic guarantees from selected source, including skipped fast-math evidence.
    selected_source_calls: Option<&'a RefCell<Vec<SelectedSourceCall>>>,
    typed_call_is_infallible: Option<&'a dyn Fn(SourceSpan) -> bool>,
    skipped_request_bodies: Option<&'a RefCell<SkippedRequests>>,
    formed_closure_paths: Option<&'a RefCell<Vec<PathId>>>,
    equation: Option<EquationProjection<'a>>,
    typed_error_seen: bool,
    expression_steps: Vec<ExpressionStep<'a>>,
    /// Folded values used to decide emitted control flow when the caller supplies them.
    ///
    /// WHY: parse-time projection can run before the enclosing owner has a constant store. The
    /// emitted-work range rule then treats dynamic conditions conservatively; the finalized
    /// function projection supplies the real store so its facts match lowering exactly.
    constants: Option<&'a ConstValueStore>,
    /// Reused exit-analysis worklist for emitted statement reachability.
    ///
    /// WHY: the projection walks every statement sequence, so one worklist keeps its expression
    ///      buffer across statements instead of growing and dropping a fresh one per summary.
    ///      Nested sequences each run to completion before the next summary, so a single buffer is
    ///      safe. It skips statically infallible catch handlers because HIR lowers them only as
    ///      skipped evidence, so their control transfers cannot keep a tail reachable that
    ///      lowering omits.
    exit_scratch: ControlFlowExitScratch,
    /// Whether generated loop guards are deferred to the post-normalization escape check.
    suppress_generated_loop_failures: bool,
}

impl<'a> TraversalState<'a> {
    fn new(
        purpose: TraversalPurpose,
        expression_builder: FailureClassificationExpressions<'a>,
    ) -> Self {
        Self {
            purpose,
            expression_builder,
            loop_depth: 0,
            visited_templates: HashSet::new(),
            protected_failure_depth: 0,
            active_private_calls: None,
            known_function_paths: None,
            summary_dependencies: None,
            selected_source_calls: None,
            typed_call_is_infallible: None,
            skipped_request_bodies: None,
            formed_closure_paths: None,
            equation: None,
            typed_error_seen: false,
            expression_steps: Vec::new(),
            constants: None,
            exit_scratch: ControlFlowExitScratch::for_emitted_work(),
            suppress_generated_loop_failures: false,
        }
    }

    /// Supplies the folded values emitted-work predicates use to mirror lowering.
    fn with_constants(mut self, constants: &'a ConstValueStore) -> Self {
        self.constants = Some(constants);
        self
    }

    /// Reads the folded value of one condition, when the caller supplied folded values.
    fn folded_condition(&self, condition: ExprId) -> Option<bool> {
        folded_bool_condition(condition, self.expression_builder.store(), self.constants)
    }

    /// Summarises one statement's authored exits when reachability is decidable.
    ///
    /// WHY: only the finalized function projection supplies folded values. Without them, the
    ///      parse-time projections keep the conservative walk that classifies every statement.
    fn statement_summary(&mut self, statement: &AstNode) -> Option<ControlFlowExitSummary> {
        let constants = self.constants?;
        Some(statement_exits(
            statement,
            self.expression_builder.store(),
            Some(constants),
            &mut self.exit_scratch,
        ))
    }

    fn with_call_summaries(
        mut self,
        active_private_calls: &'a HashSet<PathId>,
        known_function_paths: &'a HashSet<PathId>,
        summary_dependencies: &'a RefCell<HashSet<PathId>>,
    ) -> Self {
        self.active_private_calls = Some(active_private_calls);
        self.known_function_paths = Some(known_function_paths);
        self.summary_dependencies = Some(summary_dependencies);
        self
    }

    /// Clones this traversal's immutable configuration under a different purpose.
    ///
    /// WHY: candidate collection reuses the enclosing expression builder, call summaries and
    ///      folded values while it walks one expression, but it must start with fresh traversal
    ///      state so nested results cannot leak into the enclosing projection.
    fn with_purpose(&self, purpose: TraversalPurpose) -> TraversalState<'a> {
        let mut state = TraversalState::new(purpose, self.expression_builder);
        state.active_private_calls = self.active_private_calls;
        state.known_function_paths = self.known_function_paths;
        state.summary_dependencies = self.summary_dependencies;
        state.typed_call_is_infallible = self.typed_call_is_infallible;
        state.equation = self
            .equation
            .as_ref()
            .map(EquationProjection::for_protected_expression);
        state.constants = self.constants;
        state.suppress_generated_loop_failures = self.suppress_generated_loop_failures;
        state
    }

    fn private_call_may_fail(&self, path: PathId) -> bool {
        match (self.active_private_calls, self.known_function_paths) {
            (Some(active), Some(known)) => {
                if known.contains(&path)
                    && !active.contains(&path)
                    && let Some(dependencies) = self.summary_dependencies
                {
                    dependencies.borrow_mut().insert(path);
                }
                !known.contains(&path) || active.contains(&path)
            }
            (Some(active), None) => active.contains(&path),
            _ => true,
        }
    }

    fn record_live_statement_site(&mut self, node: &AstNode) {
        let TraversalPurpose::FunctionProjection(facts) = &mut self.purpose else {
            return;
        };
        let (Some(sites), Some(span)) = (&mut facts.live_statement_sites, node.span) else {
            return;
        };
        let folded_condition = |condition| {
            folded_bool_condition(condition, self.expression_builder.store(), self.constants)
        };
        // The active sequence can still contain statements that lowering omits entirely.
        // In particular a folded-false loop selects fast evidence but has no live header.
        let emits_work = match &node.kind {
            NodeKind::WhileLoop(condition, _) => folded_condition(*condition) != Some(false),
            NodeKind::Assert { condition, .. } => folded_condition(*condition) != Some(true),
            NodeKind::VariableDeclaration(declaration) => {
                declaration.value.initializer().is_some()
                    && self
                        .constants
                        .is_none_or(|constants| constants.value_for_path(&declaration.id).is_none())
            }
            NodeKind::Function(..) | NodeKind::EntryStart(..) | NodeKind::StructDefinition(..) => {
                false
            }
            _ => true,
        };
        if emits_work {
            sites.push(span);
        }
    }

    fn record_source_call(&self, span: Option<SourceSpan>, executable: bool) {
        if !executable {
            self.skip_request_at(span);
        }
        if let (Some(calls), Some(span)) = (self.selected_source_calls, span) {
            calls
                .borrow_mut()
                .push(SelectedSourceCall { span, executable });
        }
    }

    fn record_closure_formation(&mut self, body: PathId, executable: bool) {
        if executable && let Some(paths) = self.formed_closure_paths {
            paths.borrow_mut().push(body);
        }
        let selected = executable && self.selected_source_calls.is_some();
        if let Some(facts) = self.projection_mut() {
            facts.formed_closures.push(ClosureFormation {
                path: body,
                selected,
            });
        }
    }

    fn skip_request_at(&self, span: Option<SourceSpan>) {
        if let (Some(activity), Some(site)) = (self.skipped_request_bodies, span) {
            activity.borrow_mut().sites.insert(site);
        }
    }

    fn mark_skipped_request_body(&self, scope: Option<PathId>) {
        if let Some(bodies) = self.skipped_request_bodies
            && let Some(scope) = scope
        {
            bodies.borrow_mut().bodies.insert(scope);
        }
    }

    fn record_typed_error(
        &mut self,
        facts: &ExpressionFailureFacts,
        operation: &ExpressionOperationView<'_>,
    ) {
        if !matches!(self.purpose, TraversalPurpose::CatchFailureCandidates(_))
            || facts.typed_error.is_none()
        {
            return;
        }
        // A declared guarantee excludes the call's failure edge, not its typed error slot.
        // Keep the authored producer fact for catch eligibility and handler type checking.
        if let Some(is_infallible) = self.typed_call_is_infallible {
            // Recovery may attach the same producer fact to a carrier around the source call.
            let producer;
            let operation = if let ExpressionOperationView::HandleFallible { value, .. } = operation
            {
                producer = value.operation();
                &producer
            } else {
                operation
            };
            if let ExpressionOperationView::Call(call)
            | ExpressionOperationView::MethodCall { call, .. } = operation
                && matches!(call.metadata().target, ResolvedCallableTarget::Function(_))
                && call.metadata().span.is_some_and(is_infallible)
            {
                return;
            }
        }
        self.typed_error_seen = true;
        if let Some(equation) = &mut self.equation {
            equation.record(EquationPredicate::Always);
        }
    }

    fn contributor_may_fail(&self, contributor: &ImplicitFailureContributor) -> bool {
        match contributor.source {
            ImplicitFailureSource::NumericOperation
            | ImplicitFailureSource::CompoundWriteBack { .. } => !contributor.codes.is_empty(),
            ImplicitFailureSource::AuthoredCastConversion => true,
            ImplicitFailureSource::PrivateCall(path) => self.private_call_may_fail(path),
        }
    }

    fn classifies_exits(&self) -> bool {
        matches!(
            self.purpose,
            TraversalPurpose::AssertionMessage | TraversalPurpose::ExplicitPropagation
        )
    }

    fn summary_mut(&mut self) -> Option<&mut ExpressionFailureFacts> {
        match &mut self.purpose {
            TraversalPurpose::PendingSummary(facts) => Some(facts),
            TraversalPurpose::ExpressionProjection(facts) => Some(&mut facts.summary),
            TraversalPurpose::FunctionProjection(facts) => Some(&mut facts.body.summary),
            _ => None,
        }
    }

    fn projection_mut(&mut self) -> Option<&mut PendingFailureFacts> {
        match &mut self.purpose {
            TraversalPurpose::ExpressionProjection(facts) => Some(facts),
            TraversalPurpose::FunctionProjection(facts) => Some(&mut facts.body),
            _ => None,
        }
    }

    fn record_origin(&mut self, contributor: &ImplicitFailureContributor) {
        if let Some(equation) = &mut self.equation {
            if let TraversalPurpose::SelectedProjection(facts) = &mut self.purpose {
                if equation.reached != EquationPredicate::Never {
                    facts.contributors.push(ConditionedFailureContributor {
                        origin: *contributor,
                        condition: equation.reached,
                    });
                }
            } else if let TraversalPurpose::PrivateCallCandidates(candidates) = &mut self.purpose {
                if let ImplicitFailureSource::PrivateCall(path) = contributor.source {
                    equation.record_candidate(path, contributor.span);
                    candidates.push(*contributor);
                }
            } else {
                equation.record_contributor(contributor);
            }
            return;
        }
        match &mut self.purpose {
            TraversalPurpose::ExpressionProjection(facts) => facts.implicit.push(*contributor),
            TraversalPurpose::FunctionProjection(facts) => facts.body.implicit.push(*contributor),
            TraversalPurpose::PrivateCallCandidates(candidates)
                if matches!(contributor.source, ImplicitFailureSource::PrivateCall(_)) =>
            {
                candidates.push(*contributor);
            }
            TraversalPurpose::CatchFailureCandidates(candidates) => {
                candidates.push(*contributor);
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy)]
enum RootProtection {
    Respect,
    Ignore,
}

fn collect_deferred_check(
    expression: ExpressionView<'_>,
    template_ir_store: &TemplateIrStore,
    state: &mut TraversalState<'_>,
) -> Result<(), InfrastructureFailure> {
    let authored_equation = matches!(state.purpose, TraversalPurpose::AuthoredEquation);
    let selected_projection = matches!(state.purpose, TraversalPurpose::SelectedProjection(_));
    if state.projection_mut().is_none() && !authored_equation && !selected_projection {
        return Ok(());
    }
    let default_facts = ExpressionFailureFacts::default();
    let facts = expression.failure_facts().unwrap_or(&default_facts);
    // Private-call candidates permit parsing, but only an active exact summary makes a
    // private-only catch eligible. Authored numeric checks remain eligible after folding.
    let eligibility_only = matches!(facts.disposition, FailureDisposition::HandledByCatch { .. })
        && !facts.checked_numeric_operation
        && !facts.authored_cast
        && facts.safety_call_count < 2
        && facts.summary.first_numeric.is_none()
        && facts.summary.first_typed.is_none()
        && facts.summary.first_private_call.is_some();
    if facts.deferred_custom_catch.is_none() && !eligibility_only {
        return Ok(());
    }
    let discarded_ancestry = state
        .equation
        .as_ref()
        .and_then(EquationProjection::discarded_ancestry);
    if authored_equation && discarded_ancestry.is_none() {
        return Ok(());
    }

    // Ignore only this protected root's handling. Nested catches still exclude their origins.
    let candidates = collect_private_call_candidates(
        expression,
        template_ir_store,
        state,
        RootProtection::Ignore,
        false,
    )?;
    let check = CollectedDeferredCustomCatchCheck {
        catch_span: facts
            .deferred_custom_catch
            .map_or(expression.span(), |check| check.catch_span),
        error_type_id: facts.deferred_custom_catch.map_or_else(
            || match facts.disposition {
                FailureDisposition::HandledByCatch { error_type_id } => error_type_id,
                FailureDisposition::Pending => {
                    crate::compiler_bug!(
                        CompilerStage::AstConstruction,
                        "eligibility check owns a catch"
                    )
                }
            },
            |check| check.error_type_id,
        ),
        typed_producer_span: facts
            .deferred_custom_catch
            .and_then(|check| check.typed_producer_span),
        eligibility_only,
        candidates: candidates.contributors,
    };
    if let TraversalPurpose::SelectedProjection(facts) = &mut state.purpose {
        facts
            .deferred_custom_catches
            .push(CollectedDeferredCustomCatchCheck {
                catch_span: check.catch_span,
                error_type_id: check.error_type_id,
                typed_producer_span: check.typed_producer_span,
                eligibility_only: check.eligibility_only,
                candidates: condition_candidates(check.candidates, candidates.predicates),
            });
        return Ok(());
    }
    if let Some(projection) = state.projection_mut() {
        projection.deferred_custom_catches.push(check);
        return Ok(());
    }
    if let (Some(ancestry), Some(equation)) = (discarded_ancestry, &mut state.equation) {
        equation.inactive_catches.push(InactiveDeferredCatch {
            ancestry,
            check,
            candidate_predicates: candidates.predicates,
        });
    }
    Ok(())
}

struct DeferredPrivateCallCandidates {
    contributors: Vec<ImplicitFailureContributor>,
    predicates: Vec<EquationPredicate>,
}

fn condition_candidates(
    contributors: Vec<ImplicitFailureContributor>,
    predicates: Vec<EquationPredicate>,
) -> Vec<ConditionedFailureContributor> {
    if contributors.len() != predicates.len() {
        crate::compiler_bug!(
            CompilerStage::AstConstruction,
            "each failure candidate must have one reachability term"
        );
    }
    contributors
        .into_iter()
        .zip(predicates)
        .filter_map(|(origin, condition)| {
            (condition != EquationPredicate::Never)
                .then_some(ConditionedFailureContributor { origin, condition })
        })
        .collect()
}

fn collect_private_call_candidates(
    expression: ExpressionView<'_>,
    template_ir_store: &TemplateIrStore,
    state: &TraversalState<'_>,
    protection: RootProtection,
    records_formed_closures: bool,
) -> Result<DeferredPrivateCallCandidates, InfrastructureFailure> {
    let mut candidates = state.with_purpose(TraversalPurpose::PrivateCallCandidates(Vec::new()));
    if records_formed_closures {
        candidates.formed_closure_paths = state.formed_closure_paths;
        candidates.skipped_request_bodies = state.skipped_request_bodies;
    }
    classify_expression_with_root_protection(
        expression,
        template_ir_store,
        &mut candidates,
        protection,
    )?;
    // The scoped candidate job neither projects a function nor collects another deferred check.
    let TraversalPurpose::PrivateCallCandidates(contributors) = candidates.purpose else {
        crate::compiler_bug!(
            CompilerStage::AstConstruction,
            "candidate traversal retains its purpose"
        );
    };
    Ok(DeferredPrivateCallCandidates {
        contributors,
        predicates: candidates
            .equation
            .map_or_else(Vec::new, |equation| equation.candidate_predicates),
    })
}

fn retain_assertion_message_calls(
    message: ExprId,
    template_ir_store: &TemplateIrStore,
    state: &mut TraversalState<'_>,
    selected: bool,
) -> Result<(), InfrastructureFailure> {
    if let TraversalPurpose::FunctionProjection(facts) = &mut state.purpose {
        let expression = state.expression_builder.view(message)?;
        let mut message_state = TraversalState::new(
            TraversalPurpose::ExpressionProjection(PendingFailureFacts::default()),
            state.expression_builder,
        );
        if selected {
            message_state.selected_source_calls = state.selected_source_calls;
        }
        classify_expression(expression, template_ir_store, &mut message_state)?;
        let TraversalPurpose::ExpressionProjection(message_facts) = message_state.purpose else {
            crate::compiler_bug!(
                CompilerStage::AstConstruction,
                "assertion message projection retains its purpose"
            );
        };
        facts
            .body
            .formed_closures
            .extend(message_facts.formed_closures);
        facts
            .assertion_message_calls
            .extend(message_facts.implicit.into_iter().filter(|contributor| {
                matches!(contributor.source, ImplicitFailureSource::PrivateCall(_))
            }));
    }
    if matches!(state.purpose, TraversalPurpose::SelectedProjection(_)) {
        let candidates = collect_private_call_candidates(
            state.expression_builder.view(message)?,
            template_ir_store,
            state,
            RootProtection::Respect,
            selected,
        )?;
        if let TraversalPurpose::SelectedProjection(facts) = &mut state.purpose {
            facts.assertion_message_calls.extend(condition_candidates(
                candidates.contributors,
                candidates.predicates,
            ));
        }
    }
    if matches!(state.purpose, TraversalPurpose::AuthoredEquation)
        && let Some(ancestry) = state
            .equation
            .as_ref()
            .and_then(EquationProjection::discarded_ancestry)
    {
        let candidates = collect_private_call_candidates(
            state.expression_builder.view(message)?,
            template_ir_store,
            state,
            RootProtection::Respect,
            false,
        )?;
        if !candidates.contributors.is_empty()
            && let Some(equation) = &mut state.equation
        {
            equation.inactive_assertions.push(InactiveAssertionMessage {
                ancestry,
                contributors: candidates.contributors,
                candidate_predicates: candidates.predicates,
            });
        }
    }
    Ok(())
}

fn classify_expression(
    expression: ExpressionView<'_>,
    template_ir_store: &TemplateIrStore,
    state: &mut TraversalState<'_>,
) -> Result<Option<EnclosingExitEffect>, InfrastructureFailure> {
    classify_expression_with_root_protection(
        expression,
        template_ir_store,
        state,
        RootProtection::Respect,
    )
}

/// How a child's result reaches its parent when the child yields an effect or an error.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ChildRelation {
    /// The parent returns straight past its remaining children and its exit actions.
    Early,
    /// The parent drops its remaining children, then runs its exit actions before returning.
    Tail,
}

/// Exit actions for one expression, run after all of its operands have reported.
struct ExpressionExit<'a> {
    expression: ExpressionView<'a>,
    /// True when the expression is pending its own disposition, so it raised no protection.
    pending_root: bool,
    owns_payload: bool,
    /// True for a recovered call, handle or cast, which opened an extra catch window.
    recovers: bool,
}

/// One pending item on the expression walk stack.
enum ExpressionStep<'a> {
    /// An operand still to enter.
    Visit {
        expression: ExpressionView<'a>,
        relation: ChildRelation,
        propagated_producer: bool,
    },
    /// The exit actions of an expression whose operands were pushed above it.
    Exit {
        exit: ExpressionExit<'a>,
        /// How this expression's own result reaches its parent.
        relation: ChildRelation,
    },
}

/// Classifies one expression tree and returns its first effect or error.
///
/// Operands are walked on one stack for the whole call in evaluation order.
/// A child that yields an effect or an error stops its siblings and unwinds the frames waiting
/// on it, as described on `unwind_expression_steps`.
fn classify_expression_with_root_protection<'a>(
    expression: ExpressionView<'_>,
    template_ir_store: &TemplateIrStore,
    state: &mut TraversalState<'a>,
    root_protection: RootProtection,
) -> Result<Option<EnclosingExitEffect>, InfrastructureFailure> {
    // Bind the scratch views to their retained owner rather than the caller's short borrow.
    let expression = state.expression_builder.view(expression.id())?;
    // Value blocks and templates can start nested walks while the outer frames are active.
    let mut steps = std::mem::take(&mut state.expression_steps);
    let result = (|| {
        let mut relation = ChildRelation::Tail;
        let mut produced = enter_expression(
            expression,
            root_protection,
            relation,
            false,
            template_ir_store,
            state,
            &mut steps,
        );
        loop {
            if !matches!(produced, Ok(None)) {
                return unwind_expression_steps(
                    &mut steps,
                    relation,
                    produced,
                    template_ir_store,
                    state,
                );
            }
            let Some(step) = steps.pop() else {
                return Ok(None);
            };
            match step {
                ExpressionStep::Visit {
                    expression: child,
                    relation: child_relation,
                    propagated_producer,
                } => {
                    relation = child_relation;
                    produced = enter_expression(
                        child,
                        RootProtection::Respect,
                        relation,
                        propagated_producer,
                        template_ir_store,
                        state,
                        &mut steps,
                    );
                }
                ExpressionStep::Exit {
                    exit,
                    relation: exit_relation,
                } => {
                    relation = exit_relation;
                    produced = finish_expression(exit, template_ir_store, state).map(|()| None);
                }
            }
        }
    })();
    steps.clear();
    state.expression_steps = steps;
    result
}

/// Runs the pre-step for one expression, then either finishes a leaf or pushes its operands.
///
/// A leaf runs its exit actions before returning. Operand arms that return before scheduling an
/// exit retain their entry protection. `Early` children bypass parent exits while `Tail` children
/// run them. A template's first visit owns its payload traversal and exit actions.
fn enter_expression<'a>(
    expression: ExpressionView<'a>,
    root_protection: RootProtection,
    relation: ChildRelation,
    propagated_producer: bool,
    template_ir_store: &TemplateIrStore,
    state: &mut TraversalState<'_>,
    steps: &mut Vec<ExpressionStep<'a>>,
) -> Result<Option<EnclosingExitEffect>, InfrastructureFailure> {
    let default_facts = ExpressionFailureFacts::default();
    let expression_facts = expression.failure_facts().unwrap_or(&default_facts);
    let ignores_root = matches!(root_protection, RootProtection::Ignore);
    let pending_root = ignores_root || expression_facts.disposition == FailureDisposition::Pending;
    let operation = expression.operation();
    let owns_payload = matches!(
        &operation,
        ExpressionOperationView::ValueBlock(_)
            | ExpressionOperationView::Template(_)
            | ExpressionOperationView::RuntimeTemplate(_)
            | ExpressionOperationView::RuntimeSlotApplication(_)
    );
    if state.protected_failure_depth == 0 && pending_root {
        // The propagating parent already merged this producer's remaining failures.
        // Its own channel must not be reintroduced while walking its operands.
        if !propagated_producer {
            state.record_typed_error(expression_facts, &operation);
        }
        if let TraversalPurpose::AssertionMessage = state.purpose {
            // Private candidates wait for exact callee convergence. Numeric failure takes
            // precedence over typed failure, matching the retained aggregate diagnostics.
            let facts = &expression_facts.summary;
            let span = facts
                .first_numeric
                .as_ref()
                .map(|witness| witness.span)
                .or_else(|| facts.first_typed.as_ref().map(|producer| producer.span));
            if let Some(span) = span {
                return Ok(Some(EnclosingExitEffect::InferredFailure(span)));
            }
        }
        if !owns_payload
            && !propagated_producer
            && let Some(facts) = state.summary_mut()
        {
            facts.merge_pending_from(expression_facts);
        }
    }

    let protects_failure = !pending_root;
    if protects_failure {
        state.protected_failure_depth += 1;
    }
    let exit = |recovers: bool| ExpressionExit {
        expression,
        pending_root,
        owns_payload,
        recovers,
    };
    match operation {
        operation @ (ExpressionOperationView::Call(call)
        | ExpressionOperationView::MethodCall { call, .. }) => {
            if let ResolvedCallableTarget::Function(_) = call.metadata().target {
                state.record_source_call(call.metadata().span, true);
            }
            let handling = call.handling();
            if state.classifies_exits()
                && handling.is_some_and(|handling| {
                    matches!(handling.handling, FallibleExpressionHandling::Propagate)
                })
            {
                return Ok(Some(EnclosingExitEffect::ErrorPropagation(
                    expression_propagation_span(expression),
                )));
            }
            let recovers = !ignores_root
                && handling.is_some_and(|handling| {
                    matches!(handling.handling, FallibleExpressionHandling::Recover)
                });
            let receiver = match operation {
                ExpressionOperationView::MethodCall { receiver, .. } => {
                    Some(visit_child(receiver, ChildRelation::Early))
                }
                _ => None,
            };
            open_expression_frame(
                template_ir_store,
                state,
                steps,
                exit(recovers),
                relation,
                receiver.into_iter().chain(
                    call.arguments()
                        .iter()
                        .map(|argument| visit_child(argument.value(), ChildRelation::Tail)),
                ),
            )?;
            Ok(None)
        }
        ExpressionOperationView::HandleFallible { value, handling } => {
            if state.classifies_exits()
                && matches!(handling.handling, FallibleExpressionHandling::Propagate)
            {
                return Ok(Some(EnclosingExitEffect::ErrorPropagation(
                    expression_propagation_span(expression),
                )));
            }
            let recovers =
                !ignores_root && matches!(handling.handling, FallibleExpressionHandling::Recover);
            open_expression_frame(
                template_ir_store,
                state,
                steps,
                exit(recovers),
                relation,
                [ExpressionStep::Visit {
                    expression: value,
                    relation: ChildRelation::Tail,
                    propagated_producer: matches!(
                        handling.handling,
                        FallibleExpressionHandling::Propagate
                    ),
                }],
            )?;
            Ok(None)
        }
        ExpressionOperationView::PropagateOption { value } => {
            if state.classifies_exits() {
                finish_expression(exit(false), template_ir_store, state)?;
                return Ok(Some(EnclosingExitEffect::OptionPropagation(
                    expression.span(),
                )));
            }
            open_expression_frame(
                template_ir_store,
                state,
                steps,
                exit(false),
                relation,
                [visit_child(value, ChildRelation::Tail)],
            )?;
            Ok(None)
        }
        ExpressionOperationView::Cast { source, facts } => {
            if matches!(
                facts.evidence,
                ResolvedCastEvidence::GenericBound | ResolvedCastEvidence::UserDefined { .. }
            ) {
                state.record_source_call(facts.span, true);
            }
            let recovers = !ignores_root && matches!(facts.handling, CastHandling::Recover);
            open_expression_frame(
                template_ir_store,
                state,
                steps,
                exit(recovers),
                relation,
                [visit_child(source, ChildRelation::Tail)],
            )?;
            Ok(None)
        }
        ExpressionOperationView::NumericBinary { left, right, .. }
        | ExpressionOperationView::LogicalBinary { left, right, .. }
        | ExpressionOperationView::Compare { left, right, .. } => {
            open_expression_frame(
                template_ir_store,
                state,
                steps,
                exit(false),
                relation,
                [
                    visit_child(left, ChildRelation::Early),
                    visit_child(right, ChildRelation::Tail),
                ],
            )?;
            Ok(None)
        }
        ExpressionOperationView::NumericUnary { operand, .. }
        | ExpressionOperationView::LogicalNot { operand } => {
            open_expression_frame(
                template_ir_store,
                state,
                steps,
                exit(false),
                relation,
                [visit_child(operand, ChildRelation::Tail)],
            )?;
            Ok(None)
        }
        ExpressionOperationView::CollectionBuiltin {
            receiver,
            arguments,
            ..
        }
        | ExpressionOperationView::MapBuiltin {
            receiver,
            arguments,
            ..
        } => {
            open_expression_frame(
                template_ir_store,
                state,
                steps,
                exit(false),
                relation,
                std::iter::once(visit_child(receiver, ChildRelation::Early)).chain(
                    arguments
                        .iter()
                        .map(|argument| visit_child(argument.value(), ChildRelation::Tail)),
                ),
            )?;
            Ok(None)
        }
        ExpressionOperationView::FieldAccess { base, .. } => {
            open_expression_frame(
                template_ir_store,
                state,
                steps,
                exit(false),
                relation,
                [visit_child(base, ChildRelation::Tail)],
            )?;
            Ok(None)
        }
        ExpressionOperationView::Copy(place) => {
            open_expression_frame(
                template_ir_store,
                state,
                steps,
                exit(false),
                relation,
                place
                    .projections()
                    .filter_map(|projection| match projection {
                        PlaceProjectionView::Index { index, .. } => {
                            Some(visit_child(index, ChildRelation::Tail))
                        }
                        _ => None,
                    }),
            )?;
            Ok(None)
        }
        ExpressionOperationView::Collection(items) => {
            open_expression_frame(
                template_ir_store,
                state,
                steps,
                exit(false),
                relation,
                items
                    .iter()
                    .map(|item| visit_child(item, ChildRelation::Early)),
            )?;
            Ok(None)
        }
        ExpressionOperationView::Map(entries) => {
            open_expression_frame(
                template_ir_store,
                state,
                steps,
                exit(false),
                relation,
                entries.iter().flat_map(|entry| {
                    [
                        visit_child(entry.key(), ChildRelation::Early),
                        visit_child(entry.value(), ChildRelation::Early),
                    ]
                }),
            )?;
            Ok(None)
        }
        ExpressionOperationView::Struct { fields }
        | ExpressionOperationView::Choice { fields, .. } => {
            if let (Some(activity), Some(site)) = (state.skipped_request_bodies, expression.span())
            {
                activity.borrow_mut().sites.remove(&site);
            }
            open_expression_frame(
                template_ir_store,
                state,
                steps,
                exit(false),
                relation,
                fields
                    .iter()
                    .map(|field| visit_child(field.value(), ChildRelation::Early)),
            )?;
            Ok(None)
        }
        ExpressionOperationView::Range { start, end, .. } => {
            open_expression_frame(
                template_ir_store,
                state,
                steps,
                exit(false),
                relation,
                [
                    visit_child(start, ChildRelation::Early),
                    visit_child(end, ChildRelation::Tail),
                ],
            )?;
            Ok(None)
        }
        ExpressionOperationView::Coerce { value, .. } => {
            open_expression_frame(
                template_ir_store,
                state,
                steps,
                exit(false),
                relation,
                [visit_child(value, ChildRelation::Tail)],
            )?;
            Ok(None)
        }
        ExpressionOperationView::ValueBlock(block) => {
            let effect = classify_value_block(block, template_ir_store, state);
            finish_expression(exit(false), template_ir_store, state)?;
            effect
        }
        ExpressionOperationView::Template(template) => {
            if !state.visited_templates.insert(template.tir_reference) {
                // Only the first template visit owns payload traversal and exit actions.
                // A repeated visit bypasses the exit and retains its entry protection.
                return Ok(None);
            }
            let mut effect = None;
            let expression_builder = state.expression_builder.builder()?;
            // A building template is still pre-handoff, so its generated loop failures are
            // classified here from the effective render edges the walk resolves. Assertion
            // message escape checks use the same walk, so they cannot miss a loop HIR lowers.
            let reference = template.tir_reference;
            let view = TirView::new(
                template_ir_store,
                reference.root,
                reference.phase,
                reference.context,
            )?;
            let mut visit = |payload: TemplatePayload<'_>| {
                if effect.is_none() {
                    effect = match payload {
                        TemplatePayload::Retained(_) => None,
                        TemplatePayload::Expression(nested_expression) => {
                            classify_expression(nested_expression, template_ir_store, state)?
                        }
                        // The early assertion-message check and its pending facts defer every
                        // generated loop guard: normalization decides whether the message folds
                        // away or becomes a runtime handoff, and only the latter owns emitted
                        // guards. Authored exits above stay checked early.
                        TemplatePayload::LoopFailure(_)
                            if state.suppress_generated_loop_failures
                                || matches!(state.purpose, TraversalPurpose::AssertionMessage) =>
                        {
                            None
                        }
                        TemplatePayload::LoopFailure(site) => {
                            classify_loop_failure_site(site, state)?
                        }
                    };
                }
                Ok(())
            };
            walk_tir_view_failure_payloads(&view, expression_builder, &mut visit)?;
            finish_expression(exit(false), template_ir_store, state)?;
            Ok(effect)
        }
        ExpressionOperationView::RuntimeTemplate(handoff) => {
            let effect = classify_runtime_template_handoff(handoff, template_ir_store, state);
            finish_expression(exit(false), template_ir_store, state)?;
            effect
        }
        ExpressionOperationView::RuntimeSlotApplication(handoff) => {
            let effect =
                classify_runtime_slot_application_handoff(handoff, template_ir_store, state);
            finish_expression(exit(false), template_ir_store, state)?;
            effect
        }
        ExpressionOperationView::Closure(body) => {
            // Forming a closure runs none of its body.
            state.record_closure_formation(body, true);
            finish_expression(exit(false), template_ir_store, state)?;
            Ok(None)
        }
        ExpressionOperationView::Constant(_)
        | ExpressionOperationView::Reference(_)
        | ExpressionOperationView::PendingDefault(_)
        | ExpressionOperationView::GenericNumericLiteral => {
            finish_expression(exit(false), template_ir_store, state)?;
            Ok(None)
        }
    }
}

/// Finishes an empty operand directly, or pushes its exit and children in source order.
///
/// Children are pushed in order and then reversed, so the first child pops first. A recovered
/// catch window protects every child from entry onwards. The exit owns its release, so `Tail`
/// results release it while `Early` results bypass the exit and retain it.
fn open_expression_frame<'a>(
    template_ir_store: &TemplateIrStore,
    state: &mut TraversalState<'_>,
    steps: &mut Vec<ExpressionStep<'a>>,
    exit: ExpressionExit<'a>,
    relation: ChildRelation,
    children: impl IntoIterator<Item = ExpressionStep<'a>>,
) -> Result<(), InfrastructureFailure> {
    state.protected_failure_depth += usize::from(exit.recovers);
    let mut children = children.into_iter().peekable();
    if children.peek().is_none() {
        return finish_expression(exit, template_ir_store, state);
    }
    steps.push(ExpressionStep::Exit { exit, relation });
    let first_child = steps.len();
    steps.extend(children);
    steps[first_child..].reverse();
    Ok(())
}

fn visit_child<'a>(expression: ExpressionView<'a>, relation: ChildRelation) -> ExpressionStep<'a> {
    ExpressionStep::Visit {
        expression,
        relation,
        propagated_producer: false,
    }
}

/// Lowers the protection raised on entry, then runs the post-step for one expression.
fn finish_expression(
    exit: ExpressionExit<'_>,
    template_ir_store: &TemplateIrStore,
    state: &mut TraversalState<'_>,
) -> Result<(), InfrastructureFailure> {
    if exit.recovers {
        state.protected_failure_depth -= 1;
    }
    if !exit.pending_root {
        state.protected_failure_depth -= 1;
    }

    let default_facts = ExpressionFailureFacts::default();
    let expression_facts = exit.expression.failure_facts().unwrap_or(&default_facts);
    // Children precede their call/operator origin. Numeric constructors put the resolved
    // operation's contributor on this row, so reading its side facts again would double-count
    // the origin. Ancestor summaries retain eligibility, never descendant origin lists.
    if state.protected_failure_depth == 0 && exit.pending_root && !exit.owns_payload {
        for contributor in &expression_facts.implicit {
            state.record_origin(contributor);
        }
    }
    collect_deferred_check(exit.expression, template_ir_store, state)
}

/// Applies the frames that wait on a child's effect or error.
///
/// Remaining siblings are dropped. A parent whose child is `Tail` runs its exit actions with the
/// escaping result and a failing exit replaces it. An `Early` child bypasses the parent's exit
/// actions, retaining its protection. Each exit records its own relation to the next parent.
fn unwind_expression_steps(
    steps: &mut Vec<ExpressionStep<'_>>,
    mut relation: ChildRelation,
    mut produced: Result<Option<EnclosingExitEffect>, InfrastructureFailure>,
    template_ir_store: &TemplateIrStore,
    state: &mut TraversalState<'_>,
) -> Result<Option<EnclosingExitEffect>, InfrastructureFailure> {
    while let Some(step) = steps.pop() {
        if let ExpressionStep::Exit {
            exit,
            relation: exit_relation,
        } = step
        {
            if relation == ChildRelation::Tail
                && let Err(error) = finish_expression(exit, template_ir_store, state)
            {
                produced = Err(error);
            }
            relation = exit_relation;
        }
    }
    produced
}

fn expression_propagation_span(expression: ExpressionView<'_>) -> Option<SourceSpan> {
    expression.propagation_span().or(expression.span())
}

fn classify_expressions(
    expressions: &[ExprId],
    template_ir_store: &TemplateIrStore,
    state: &mut TraversalState<'_>,
) -> Result<Option<EnclosingExitEffect>, InfrastructureFailure> {
    for expression in expressions {
        if let Some(effect) = classify_expression(
            state.expression_builder.view(*expression)?,
            template_ir_store,
            state,
        )? {
            return Ok(Some(effect));
        }
    }
    Ok(None)
}

fn classify_value_block(
    block: &ValueBlock,
    template_ir_store: &TemplateIrStore,
    state: &mut TraversalState<'_>,
) -> Result<Option<EnclosingExitEffect>, InfrastructureFailure> {
    match block {
        ValueBlock::If(value_if) => {
            if let Some(effect) = classify_expression(
                state.expression_builder.view(value_if.condition)?,
                template_ir_store,
                state,
            )? {
                return Ok(Some(effect));
            }
            let site = StaticIfSite::value(value_if);
            if let Some(effect) = classify_if_arm(
                &value_if.then_body,
                site.map(|site| StaticIfArm {
                    site,
                    then_branch: true,
                }),
                template_ir_store,
                state,
            )? {
                return Ok(Some(effect));
            }
            classify_if_arm(
                &value_if.else_body,
                site.map(|site| StaticIfArm {
                    site,
                    then_branch: false,
                }),
                template_ir_store,
                state,
            )
        }
        ValueBlock::LexicalScope(value_lexical_scope) => {
            classify_nodes(&value_lexical_scope.body, template_ir_store, state)
        }
        ValueBlock::Match(value_match) => {
            if let Some(effect) = classify_expression(
                state.expression_builder.view(value_match.scrutinee)?,
                template_ir_store,
                state,
            )? {
                return Ok(Some(effect));
            }
            for arm in &value_match.arms {
                if let Some(effect) = classify_match_arm(arm, template_ir_store, state)? {
                    return Ok(Some(effect));
                }
            }
            match value_match.default.as_deref() {
                Some(default) => classify_nodes(default, template_ir_store, state),
                None => Ok(None),
            }
        }
        ValueBlock::Catch(value_catch) => {
            let handler_first = matches!(
                state.purpose,
                TraversalPurpose::ExpressionProjection(_)
                    | TraversalPurpose::FunctionProjection(_)
                    | TraversalPurpose::SelectedProjection(_)
                    | TraversalPurpose::AuthoredEquation
            );
            if handler_first && let FallibleHandling::Handler { body, .. } = &value_catch.handler {
                // Catch completion publishes handler checks before protected checks.
                // Protected work contributes no escaping origins, so visiting it second preserves
                // that diagnostic order without changing the escaping contributor order.
                classify_catch_handler(
                    body,
                    state.expression_builder.view(value_catch.handled_value)?,
                    template_ir_store,
                    state,
                )?;

                state.protected_failure_depth += 1;
                let effect = classify_expression(
                    state.expression_builder.view(value_catch.handled_value)?,
                    template_ir_store,
                    state,
                );
                state.protected_failure_depth -= 1;
                return effect;
            }

            if state.classifies_exits()
                && matches!(value_catch.handler, FallibleHandling::Propagate)
            {
                return Ok(Some(EnclosingExitEffect::ErrorPropagation(
                    expression_propagation_span(
                        state.expression_builder.view(value_catch.handled_value)?,
                    ),
                )));
            }
            if matches!(value_catch.handler, FallibleHandling::Propagate) {
                if let Some(effect) = classify_expression(
                    state.expression_builder.view(value_catch.handled_value)?,
                    template_ir_store,
                    state,
                )? {
                    return Ok(Some(effect));
                }
            } else {
                state.protected_failure_depth += 1;
                let effect = classify_expression(
                    state.expression_builder.view(value_catch.handled_value)?,
                    template_ir_store,
                    state,
                );
                state.protected_failure_depth -= 1;
                if let Some(effect) = effect? {
                    return Ok(Some(effect));
                }
            }
            if let FallibleHandling::Handler { body, .. } = &value_catch.handler {
                return classify_catch_handler(
                    body,
                    state.expression_builder.view(value_catch.handled_value)?,
                    template_ir_store,
                    state,
                );
            }
            Ok(None)
        }
    }
}

fn classify_catch_handler(
    body: &[AstNode],
    protected: ExpressionView<'_>,
    template_ir_store: &TemplateIrStore,
    state: &mut TraversalState<'_>,
) -> Result<Option<EnclosingExitEffect>, InfrastructureFailure> {
    if state.classifies_exits() {
        return classify_nodes(body, template_ir_store, state);
    }

    let candidates = collect_protected_failure_candidates(protected, template_ir_store, state)?;
    let (typed_error_seen, contributors) = match candidates {
        ProtectedFailureCandidates::Concrete {
            typed_error_seen,
            contributors,
        } => (typed_error_seen, contributors),
        ProtectedFailureCandidates::Equation(route) => {
            let Some(equation) = &mut state.equation else {
                crate::compiler_bug!(
                    CompilerStage::AstConstruction,
                    "protected failure projection lost its equation"
                );
            };
            // A single protected predicate gates handler producers and exits such as a break.
            equation.set_handler_route(protected.id(), route);
            let reached = equation.reached;
            equation.enter(route);
            let effect = classify_nodes(body, template_ir_store, state);
            if let Some(equation) = &mut state.equation {
                equation.reached = reached;
            }
            return effect;
        }
    };
    let dead_handler = !typed_error_seen
        && !contributors
            .iter()
            .any(|contributor| state.contributor_may_fail(contributor));
    if !dead_handler {
        return classify_nodes(body, template_ir_store, state);
    }

    // The skipped handler contributes selected fast-math evidence, not executable failures.
    if state.selected_source_calls.is_some()
        && matches!(state.purpose, TraversalPurpose::FunctionProjection(_))
    {
        collect_inactive_validation_obligations(body, template_ir_store, state)?;
        return Ok(None);
    }

    // Other projections still need their existing authored failure checks.
    let source_calls = state.selected_source_calls.take();
    state.protected_failure_depth += 1;
    let effect = classify_nodes(body, template_ir_store, state);
    state.protected_failure_depth -= 1;
    state.selected_source_calls = source_calls;
    effect
}

enum ProtectedFailureCandidates {
    Concrete {
        typed_error_seen: bool,
        contributors: Vec<ImplicitFailureContributor>,
    },
    Equation(EquationPredicate),
}

fn collect_protected_failure_candidates(
    protected: ExpressionView<'_>,
    template_ir_store: &TemplateIrStore,
    state: &TraversalState<'_>,
) -> Result<ProtectedFailureCandidates, InfrastructureFailure> {
    let mut candidates = state.with_purpose(TraversalPurpose::CatchFailureCandidates(Vec::new()));
    classify_expression_with_root_protection(
        protected,
        template_ir_store,
        &mut candidates,
        RootProtection::Ignore,
    )?;
    let TraversalPurpose::CatchFailureCandidates(contributors) = candidates.purpose else {
        crate::compiler_bug!(
            CompilerStage::AstConstruction,
            "catch candidate traversal retains its purpose"
        );
    };
    if let Some(equation) = candidates.equation {
        return Ok(ProtectedFailureCandidates::Equation(equation.escape));
    }
    Ok(ProtectedFailureCandidates::Concrete {
        typed_error_seen: candidates.typed_error_seen,
        contributors,
    })
}

fn classify_match_arm(
    arm: &MatchArm,
    template_ir_store: &TemplateIrStore,
    state: &mut TraversalState<'_>,
) -> Result<Option<EnclosingExitEffect>, InfrastructureFailure> {
    if let Some(guard) = arm.guard {
        if let Some(effect) = classify_expression(
            state.expression_builder.view(guard)?,
            template_ir_store,
            state,
        )? {
            return Ok(Some(effect));
        }
        if state.folded_condition(guard) == Some(false) {
            classify_skipped_body(&arm.body, arm.request_body_scope, template_ir_store, state)?;
            return Ok(None);
        }
    }
    classify_nodes(&arm.body, template_ir_store, state)
}

fn classify_declarations(
    declarations: &[Declaration],
    template_ir_store: &TemplateIrStore,
    state: &mut TraversalState<'_>,
) -> Result<Option<EnclosingExitEffect>, InfrastructureFailure> {
    for declaration in declarations {
        if let Some(initializer) = declaration.value.initializer()
            && let Some(effect) = classify_expression(
                state.expression_builder.view(initializer)?,
                template_ir_store,
                state,
            )?
        {
            return Ok(Some(effect));
        }
    }
    Ok(None)
}

fn classify_skipped_body(
    body: &[AstNode],
    request_body_scope: Option<PathId>,
    template_ir_store: &TemplateIrStore,
    state: &mut TraversalState<'_>,
) -> Result<(), InfrastructureFailure> {
    state.mark_skipped_request_body(request_body_scope);
    collect_inactive_validation_obligations(body, template_ir_store, state)
}

/// Walks source lowering will omit without creating any executable failure facts or exits.
///
/// The omitted statements still own deferred checks and selected fast-math call sites. Mark
/// nested request bodies too: entering the inactive walk bypasses their live classification,
/// but none of their requests can execute. Keep one worklist so a long dead tail is walked
/// once rather than recursively projecting its remainder at every terminator.
fn collect_inactive_validation_obligations(
    nodes: &[AstNode],
    template_ir_store: &TemplateIrStore,
    state: &mut TraversalState<'_>,
) -> Result<(), InfrastructureFailure> {
    let retains_checks = matches!(
        &state.purpose,
        TraversalPurpose::FunctionProjection(_)
            | TraversalPurpose::SelectedProjection(_)
            | TraversalPurpose::AuthoredEquation
    );
    if !retains_checks {
        return Ok(());
    }
    enum WalkTask<'a> {
        Body(&'a [AstNode]),
        StaticBody(&'a [AstNode], StaticIfArm),
        LeaveStaticBody(EquationPredicate),
        Node(&'a AstNode),
        Expression(ExprId),
        ValidationOnlyExpression(ExprId),
        RestoreSelectedCalls,
        /// Registers one expression's deferred catch check after its children.
        ///
        /// WHY: the live walk collects a check from `finish_expression`, after the expression's
        ///      children have been classified, so the same post-order keeps check order stable.
        FinishExpression(ExprId),
    }

    /// Queues one statement's immediate expression roots in authored order.
    fn push_expression_roots<'a>(node: &'a AstNode, tasks: &mut Vec<WalkTask<'a>>) {
        let start = tasks.len();
        node.visit_immediate_expression_ids(&mut |id| tasks.push(WalkTask::Expression(id)));
        tasks[start..].reverse();
    }

    fn push_match_arm<'a>(
        arm: &'a MatchArm,
        tasks: &mut Vec<WalkTask<'a>>,
        state: &TraversalState<'_>,
    ) {
        state.mark_skipped_request_body(arm.request_body_scope);
        tasks.push(WalkTask::Body(&arm.body));
        if let Some(guard) = arm.guard {
            tasks.push(WalkTask::Expression(guard));
        }
    }

    fn push_if_body<'a>(
        tasks: &mut Vec<WalkTask<'a>>,
        body: &'a [AstNode],
        arm: Option<StaticIfArm>,
    ) {
        if let Some(arm) = arm {
            tasks.push(WalkTask::StaticBody(body, arm));
            return;
        }
        tasks.push(WalkTask::Body(body));
    }

    let mut tasks = vec![WalkTask::Body(nodes)];
    let mut visited_templates = HashSet::new();
    let selected_source_calls = state.selected_source_calls;
    while let Some(task) = tasks.pop() {
        match task {
            WalkTask::Body(body) => {
                for node in body.iter().rev() {
                    tasks.push(WalkTask::Node(node));
                }
            }
            WalkTask::StaticBody(body, arm) => {
                if let Some(equation) = &mut state.equation
                    && let Some(previous) = equation.enter_static_arm(arm)
                {
                    tasks.push(WalkTask::LeaveStaticBody(previous));
                }
                tasks.push(WalkTask::Body(body));
            }
            WalkTask::LeaveStaticBody(previous) => {
                if let Some(equation) = &mut state.equation {
                    equation.leave_static_arm(previous);
                }
            }
            WalkTask::Node(node) => match &node.kind {
                NodeKind::VariableDeclaration(declaration) => {
                    state.skip_request_at(declaration.binding_span.or(node.span));
                    push_expression_roots(node, &mut tasks);
                }
                NodeKind::Assert { condition, message } => {
                    retain_assertion_message_calls(*message, template_ir_store, state, false)?;
                    // Like the live walk, keep validating a true assertion's message, but
                    // never let its calls become fast-use evidence.
                    if state.folded_condition(*condition) == Some(true) {
                        tasks.push(WalkTask::ValidationOnlyExpression(*message));
                    } else {
                        tasks.push(WalkTask::Expression(*message));
                    }
                    tasks.push(WalkTask::Expression(*condition));
                }
                // A nested declaration is its own callable; this dead region does not make its
                // body unreachable, and its obligations are classified with that body.
                NodeKind::Function(_, _, _) | NodeKind::EntryStart(_, _) => {}
                NodeKind::If(_, then_body, else_body, metadata) => {
                    let site = state
                        .equation
                        .as_ref()
                        .map(|_| StaticIfSite::Statement(metadata.then_scope));
                    // Tasks pop in reverse push order, so queue else first: the then body runs
                    // where the statement sits, before the enclosing sequence resumes.
                    if let Some(else_body) = else_body.as_deref() {
                        push_if_body(
                            &mut tasks,
                            else_body,
                            site.map(|site| StaticIfArm {
                                site,
                                then_branch: false,
                            }),
                        );
                    }
                    push_if_body(
                        &mut tasks,
                        then_body,
                        site.map(|site| StaticIfArm {
                            site,
                            then_branch: true,
                        }),
                    );
                    push_expression_roots(node, &mut tasks);
                }
                NodeKind::Match {
                    scrutinee,
                    arms,
                    default,
                    ..
                } => {
                    if let Some(default) = default.as_deref() {
                        tasks.push(WalkTask::Body(default));
                    }
                    for arm in arms.iter().rev() {
                        push_match_arm(arm, &mut tasks, state);
                    }
                    tasks.push(WalkTask::Expression(*scrutinee));
                }
                NodeKind::WhileLoop(_, body) => {
                    state.mark_skipped_request_body(Some(node.scope));
                    tasks.push(WalkTask::Body(body));
                    push_expression_roots(node, &mut tasks);
                }
                NodeKind::NeverCall(call) => {
                    if let NeverCallTarget::Source(_) = call.target {
                        state.record_source_call(call.span, false);
                    }
                    push_expression_roots(node, &mut tasks);
                }
                NodeKind::RangeLoop { body, .. }
                | NodeKind::CollectionLoop { body, .. }
                | NodeKind::LexicalScope { body, .. } => {
                    tasks.push(WalkTask::Body(body));
                    push_expression_roots(node, &mut tasks);
                }
                _ => push_expression_roots(node, &mut tasks),
            },
            WalkTask::ValidationOnlyExpression(expression) => {
                if state.selected_source_calls.take().is_some() {
                    tasks.push(WalkTask::RestoreSelectedCalls);
                }
                tasks.push(WalkTask::Expression(expression));
            }
            WalkTask::RestoreSelectedCalls => state.selected_source_calls = selected_source_calls,
            // Reach assertions inside value-block statement bodies at the expression's authored
            // position. Header expressions are queued before the bodies they guard.
            WalkTask::Expression(expression) => {
                let view = state.expression_builder.view(expression)?;
                // Queue the check before the children below so it pops after they are walked.
                tasks.push(WalkTask::FinishExpression(expression));
                match view.operation() {
                    ExpressionOperationView::ValueBlock(block) => match block {
                        ValueBlock::If(value_if) => {
                            let site = state
                                .equation
                                .as_ref()
                                .and_then(|_| StaticIfSite::value(value_if));
                            push_if_body(
                                &mut tasks,
                                &value_if.else_body,
                                site.map(|site| StaticIfArm {
                                    site,
                                    then_branch: false,
                                }),
                            );
                            push_if_body(
                                &mut tasks,
                                &value_if.then_body,
                                site.map(|site| StaticIfArm {
                                    site,
                                    then_branch: true,
                                }),
                            );
                            tasks.push(WalkTask::Expression(value_if.condition));
                        }
                        ValueBlock::LexicalScope(scope) => {
                            tasks.push(WalkTask::Body(&scope.body));
                        }
                        ValueBlock::Match(value_match) => {
                            if let Some(default) = value_match.default.as_deref() {
                                tasks.push(WalkTask::Body(default));
                            }
                            for arm in value_match.arms.iter().rev() {
                                push_match_arm(arm, &mut tasks, state);
                            }
                            tasks.push(WalkTask::Expression(value_match.scrutinee));
                        }
                        ValueBlock::Catch(value_catch) => {
                            // Live classification registers handler-body checks before the
                            // protected value's, so queue the protected value first and let the
                            // handler body pop before it.
                            tasks.push(WalkTask::Expression(value_catch.handled_value));
                            if let FallibleHandling::Handler { body, .. } = &value_catch.handler {
                                tasks.push(WalkTask::Body(body));
                            }
                        }
                    },
                    ExpressionOperationView::Template(template) => {
                        let reference = template.tir_reference;
                        // A validation-only visit must not hide evidence if this view is also
                        // reachable through a selected expression in the same skipped region.
                        if visited_templates
                            .insert((reference, state.selected_source_calls.is_some()))
                        {
                            let template = TirView::new(
                                template_ir_store,
                                reference.root,
                                reference.phase,
                                reference.context,
                            )?;
                            let start = tasks.len();
                            walk_tir_view_failure_payloads(
                                &template,
                                state.expression_builder.builder()?,
                                &mut |payload| {
                                    if let TemplatePayload::Expression(expression) = payload {
                                        tasks.push(WalkTask::Expression(expression.id()));
                                    }
                                    Ok(())
                                },
                            )?;
                            tasks[start..].reverse();
                        }
                    }
                    operation => {
                        match operation {
                            ExpressionOperationView::Struct { .. }
                            | ExpressionOperationView::Choice { .. } => {
                                state.skip_request_at(view.span());
                            }
                            ExpressionOperationView::Closure(body) => {
                                state.record_closure_formation(body, false);
                            }
                            ExpressionOperationView::Call(call)
                            | ExpressionOperationView::MethodCall { call, .. } => {
                                let metadata = call.metadata();
                                if let ResolvedCallableTarget::Function(_) = metadata.target {
                                    state.record_source_call(metadata.span, false);
                                }
                            }
                            ExpressionOperationView::Cast { facts, .. }
                                if matches!(
                                    facts.evidence,
                                    ResolvedCastEvidence::GenericBound
                                        | ResolvedCastEvidence::UserDefined { .. }
                                ) =>
                            {
                                state.record_source_call(facts.span, false);
                            }
                            _ => {}
                        }
                        let start = tasks.len();
                        view.visit_child_ids(&mut |id| tasks.push(WalkTask::Expression(id)))?;
                        tasks[start..].reverse();
                    }
                }
            }
            WalkTask::FinishExpression(expression) => {
                let view = state.expression_builder.view(expression)?;
                collect_deferred_check(view, template_ir_store, state)?;
            }
        }
    }

    Ok(())
}

fn classify_nodes(
    nodes: &[AstNode],
    template_ir_store: &TemplateIrStore,
    state: &mut TraversalState<'_>,
) -> Result<Option<EnclosingExitEffect>, InfrastructureFailure> {
    let entry = state.equation.as_ref().map(|equation| equation.reached);
    let result = classify_node_sequence(nodes, template_ir_store, state);
    if let (Some(equation), Some(entry)) = (&mut state.equation, entry) {
        equation.reached = entry;
    }
    result
}

fn classify_if_arm(
    nodes: &[AstNode],
    arm: Option<StaticIfArm>,
    template_ir_store: &TemplateIrStore,
    state: &mut TraversalState<'_>,
) -> Result<Option<EnclosingExitEffect>, InfrastructureFailure> {
    let previous = match (&mut state.equation, arm) {
        (Some(equation), Some(arm)) => equation.enter_static_arm(arm),
        _ => None,
    };
    let result = classify_nodes(nodes, template_ir_store, state);
    if let (Some(equation), Some(previous)) = (&mut state.equation, previous) {
        equation.leave_static_arm(previous);
    }
    result
}

fn classify_node_sequence(
    nodes: &[AstNode],
    template_ir_store: &TemplateIrStore,
    state: &mut TraversalState<'_>,
) -> Result<Option<EnclosingExitEffect>, InfrastructureFailure> {
    // A protected value can contain another handler. Its statements can transfer control
    // directly; only authored postfix operators conflict with the enclosing catch.
    let classifies_statement_exits = matches!(state.purpose, TraversalPurpose::AssertionMessage);
    let mut summary = ControlFlowExitSummary::FALLS_THROUGH;
    for (index, node) in nodes.iter().enumerate() {
        // Authored-dead tails cannot contribute executable failure facts in any build profile.
        // Deferred assertion-message calls and catch checks are parse-time obligations, so
        // convergence must still see them from this region.
        if state
            .equation
            .as_ref()
            .is_some_and(|equation| equation.reached == EquationPredicate::Never)
        {
            collect_inactive_validation_obligations(&nodes[index..], template_ir_store, state)?;
            break;
        }
        if !summary.can_fall_through {
            collect_inactive_validation_obligations(&nodes[index..], template_ir_store, state)?;
            break;
        }
        state.record_live_statement_site(node);
        let effect = match &node.kind {
            NodeKind::Return(values) if !classifies_statement_exits => {
                classify_expressions(values, template_ir_store, state)?
            }
            NodeKind::ReturnError(value) if !classifies_statement_exits => classify_expression(
                state.expression_builder.view(*value)?,
                template_ir_store,
                state,
            )?,
            NodeKind::Break | NodeKind::Continue if !classifies_statement_exits => None,
            NodeKind::Return(_) => Some(EnclosingExitEffect::FunctionReturn(node.span)),
            NodeKind::ReturnError(_) => Some(EnclosingExitEffect::ErrorReturn(node.span)),
            // The call itself has no enclosing exit effect, but evaluating its receiver and
            // arguments can still contribute failures or exits.
            NodeKind::NeverCall(call) => {
                if let NeverCallTarget::Source(_) = call.target {
                    state.record_source_call(call.span, true);
                }
                let mut effect = match call.receiver {
                    Some((receiver, _)) => classify_expression(
                        state.expression_builder.view(receiver)?,
                        template_ir_store,
                        state,
                    )?,
                    None => None,
                };
                for argument in &call.arguments {
                    if effect.is_some() {
                        break;
                    }
                    effect = classify_expression(
                        state.expression_builder.view(argument.value)?,
                        template_ir_store,
                        state,
                    )?;
                }
                effect
            }
            // A loop-local control transfer cannot escape the assertion message's enclosing
            // function. Valid ASTs only contain these nodes under an owning loop.
            NodeKind::Break if state.loop_depth > 0 => None,
            NodeKind::Continue if state.loop_depth > 0 => None,
            // Assertion call arguments reject value-producing blocks, so a depth-zero loop
            // control node would indicate a broken AST boundary rather than source syntax
            // that can target an ordinary loop surrounding the assertion.
            NodeKind::Break => {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Assertion-message AST invariant: depth-zero `break` cannot appear because assertion call arguments reject value-producing blocks.",
                ));
            }
            NodeKind::Continue => {
                return Err(InfrastructureFailure::internal(
                    CompilerStage::AstConstruction,
                    "Assertion-message AST invariant: depth-zero `continue` cannot appear because assertion call arguments reject value-producing blocks.",
                ));
            }
            NodeKind::If(condition, then_body, else_body, metadata) => {
                let site = StaticIfSite::Statement(metadata.then_scope);
                classify_expression(
                    state.expression_builder.view(*condition)?,
                    template_ir_store,
                    state,
                )?
                .or(classify_if_arm(
                    then_body,
                    Some(StaticIfArm {
                        site,
                        then_branch: true,
                    }),
                    template_ir_store,
                    state,
                )?)
                .or(match else_body.as_deref() {
                    Some(body) => classify_if_arm(
                        body,
                        Some(StaticIfArm {
                            site,
                            then_branch: false,
                        }),
                        template_ir_store,
                        state,
                    )?,
                    None => None,
                })
            }
            NodeKind::Match {
                scrutinee,
                arms,
                default,
                ..
            } => {
                let mut effect = classify_expression(
                    state.expression_builder.view(*scrutinee)?,
                    template_ir_store,
                    state,
                )?;
                if effect.is_none() {
                    for arm in arms {
                        effect = classify_match_arm(arm, template_ir_store, state)?;
                        if effect.is_some() {
                            break;
                        }
                    }
                }
                if effect.is_none()
                    && let Some(default) = default.as_deref()
                {
                    effect = classify_nodes(default, template_ir_store, state)?;
                }
                effect
            }
            NodeKind::LexicalScope { body, .. } => classify_nodes(body, template_ir_store, state)?,
            NodeKind::RangeLoop {
                bindings,
                range,
                body,
            } => {
                // The header operands are evaluated before the zero-step guard. Registering the
                // synthesized step failures last keeps the first failure witness at the earliest
                // reachable contributor instead of the later guard.
                let mut effect = classify_expression(
                    state.expression_builder.view(range.start)?,
                    template_ir_store,
                    state,
                )?;
                if effect.is_none() {
                    effect = classify_expression(
                        state.expression_builder.view(range.end)?,
                        template_ir_store,
                        state,
                    )?;
                }
                if effect.is_none()
                    && let Some(step) = &range.step
                {
                    effect = classify_expression(
                        state.expression_builder.view(*step)?,
                        template_ir_store,
                        state,
                    )?;
                }
                if effect.is_none() {
                    let ordinal_update_is_emitted = state.equation.is_none()
                        && range_ordinal_update_is_emitted(
                            bindings,
                            body,
                            state.expression_builder.store(),
                            state.constants,
                        );
                    effect = classify_range_failure(
                        range.domain,
                        range.fast_math,
                        ordinal_update_is_emitted,
                        range.step.is_some(),
                        node.span,
                        state,
                    );
                }
                if effect.is_none() {
                    effect = classify_loop_body(body, template_ir_store, state)?;
                }
                if effect.is_none()
                    && !range.fast_math
                    && bindings.index.is_some()
                    && let Some(equation) = &mut state.equation
                {
                    let ordinal_update = equation.ordinal_update_reachability(
                        body,
                        state.expression_builder.store(),
                        state.constants,
                    )?;
                    let reached = equation.reached;
                    equation.enter(ordinal_update);
                    effect = classify_numeric_step_failure(
                        &[BuiltinErrorCode::IntOverflow],
                        node.span,
                        state,
                    );
                    if let Some(equation) = &mut state.equation {
                        equation.reached = reached;
                    }
                }
                effect
            }
            NodeKind::CollectionLoop {
                iterable,
                step,
                body,
                ..
            } => {
                let mut effect = classify_expression(
                    state.expression_builder.view(*iterable)?,
                    template_ir_store,
                    state,
                )?;
                if effect.is_none()
                    && let Some(step) = step
                {
                    let step_span = state.expression_builder.view(*step)?.span();
                    effect = classify_expression(
                        state.expression_builder.view(*step)?,
                        template_ir_store,
                        state,
                    )?;
                    // The step value is fully evaluated before the loop checks it for zero.
                    if effect.is_none() {
                        effect = classify_collection_step_failure(step_span, state);
                    }
                }
                if effect.is_none() {
                    effect = classify_loop_body(body, template_ir_store, state)?;
                }
                effect
            }
            NodeKind::WhileLoop(condition, body) => {
                let effect = classify_expression(
                    state.expression_builder.view(*condition)?,
                    template_ir_store,
                    state,
                )?;
                if effect.is_some() {
                    effect
                } else if state.folded_condition(*condition) == Some(false) {
                    // A folded-false statement loop never runs its body.
                    // HIR lowering omits the body and records its selected evidence instead, but
                    // deferred validation obligations still need their checks.
                    classify_skipped_body(body, Some(node.scope), template_ir_store, state)?;
                    None
                } else {
                    classify_loop_body(body, template_ir_store, state)?
                }
            }
            NodeKind::VariableDeclaration(declaration) => match declaration.value.initializer() {
                Some(initializer) => classify_expression(
                    state.expression_builder.view(initializer)?,
                    template_ir_store,
                    state,
                )?,
                None => None,
            },
            NodeKind::ExpressionStatement(value) | NodeKind::PushStartRuntimeFragment(value) => {
                classify_expression(
                    state.expression_builder.view(*value)?,
                    template_ir_store,
                    state,
                )?
            }
            NodeKind::Assignment { value, .. } | NodeKind::MultiBind { value, .. } => {
                classify_expression(
                    state.expression_builder.view(*value)?,
                    template_ir_store,
                    state,
                )?
            }
            NodeKind::Assert { condition, message } => {
                let effect = classify_expression(
                    state.expression_builder.view(*condition)?,
                    template_ir_store,
                    state,
                )?;
                match &state.purpose {
                    TraversalPurpose::AssertionMessage | TraversalPurpose::ExplicitPropagation => {
                        return Ok(effect.or(classify_expression(
                            state.expression_builder.view(*message)?,
                            template_ir_store,
                            state,
                        )?));
                    }
                    _ => {
                        let selected = state.folded_condition(*condition) != Some(true);
                        retain_assertion_message_calls(
                            *message,
                            template_ir_store,
                            state,
                            selected,
                        )?;
                    }
                }
                effect
            }
            NodeKind::Function(_, _, _) | NodeKind::EntryStart(_, _) => None,
            NodeKind::StructDefinition(_, fields) => {
                classify_declarations(fields, template_ir_store, state)?
            }
            NodeKind::ThenValue(values) => {
                classify_expressions(&values.expressions, template_ir_store, state)?
            }
        };
        if effect.is_some() {
            return Ok(effect);
        }
        if let Some(equation) = &mut state.equation {
            let fallthrough = equation.statement_fallthrough(
                node,
                state.expression_builder.store(),
                state.constants,
            )?;
            equation.enter(fallthrough);
            continue;
        }
        if let Some(statement) = state.statement_summary(node) {
            summary = summary.then_sequence(statement);
        }
    }
    Ok(None)
}

fn classify_loop_body(
    body: &[AstNode],
    template_ir_store: &TemplateIrStore,
    state: &mut TraversalState<'_>,
) -> Result<Option<EnclosingExitEffect>, InfrastructureFailure> {
    state.loop_depth += 1;
    let result = classify_nodes(body, template_ir_store, state);
    state.loop_depth -= 1;
    result
}

fn classify_runtime_template_handoff(
    handoff: &OwnedRuntimeTemplateHandoff,
    template_ir_store: &TemplateIrStore,
    state: &mut TraversalState<'_>,
) -> Result<Option<EnclosingExitEffect>, InfrastructureFailure> {
    let mut effect = None;
    let mut visit = |node: &OwnedRuntimeTemplateNode| {
        if effect.is_none() {
            effect = classify_owned_runtime_node(node, template_ir_store, state)?;
        }
        Ok(())
    };
    walk_owned_runtime_template_handoff(handoff, &mut visit)?;
    Ok(effect)
}

fn classify_runtime_slot_application_handoff(
    handoff: &OwnedRuntimeSlotApplicationHandoff,
    template_ir_store: &TemplateIrStore,
    state: &mut TraversalState<'_>,
) -> Result<Option<EnclosingExitEffect>, InfrastructureFailure> {
    let mut effect = None;
    let mut visit = |node: &OwnedRuntimeTemplateNode| {
        if effect.is_none() {
            effect = classify_owned_runtime_node(node, template_ir_store, state)?;
        }
        Ok(())
    };
    walk_owned_runtime_slot_application_handoff(handoff, &mut visit)?;
    Ok(effect)
}

fn classify_owned_runtime_node(
    node: &OwnedRuntimeTemplateNode,
    template_ir_store: &TemplateIrStore,
    state: &mut TraversalState<'_>,
) -> Result<Option<EnclosingExitEffect>, InfrastructureFailure> {
    match node {
        OwnedRuntimeTemplateNode::DynamicExpression { expression, .. }
        | OwnedRuntimeTemplateNode::OrderedExpression { expression, .. } => {
            Ok(classify_expression(
                state.expression_builder.view(*expression)?,
                template_ir_store,
                state,
            )?)
        }
        OwnedRuntimeTemplateNode::Conditional { selector, .. } => {
            classify_branch_selector(selector, template_ir_store, state)
        }
        OwnedRuntimeTemplateNode::Loop { header, .. } => {
            Ok(classify_loop_header(header, template_ir_store, state)?)
        }

        // Structural nodes are traversed recursively by the canonical owned-handoff walker.
        // Naming them here keeps this classifier exhaustive without duplicating that recursion.
        OwnedRuntimeTemplateNode::Sequence { .. }
        | OwnedRuntimeTemplateNode::Text { .. }
        | OwnedRuntimeTemplateNode::OrderedConstant { .. }
        | OwnedRuntimeTemplateNode::ChildTemplate { .. }
        | OwnedRuntimeTemplateNode::Ordered { .. }
        | OwnedRuntimeTemplateNode::FixedText { .. }
        | OwnedRuntimeTemplateNode::OrderedChild { .. }
        | OwnedRuntimeTemplateNode::Provenance(_)
        | OwnedRuntimeTemplateNode::LoopHead(_)
        | OwnedRuntimeTemplateNode::LoopHeadReceiver
        | OwnedRuntimeTemplateNode::LoopAggregate(_)
        | OwnedRuntimeTemplateNode::AggregateOutput
        | OwnedRuntimeTemplateNode::RuntimeSlotSite { .. }
        | OwnedRuntimeTemplateNode::RuntimeSlotContributionSource { .. }
        | OwnedRuntimeTemplateNode::Slot { .. } => Ok(None),
    }
}

fn classify_branch_selector(
    selector: &TemplateBranchSelector,
    template_ir_store: &TemplateIrStore,
    state: &mut TraversalState<'_>,
) -> Result<Option<EnclosingExitEffect>, InfrastructureFailure> {
    match selector {
        TemplateBranchSelector::Bool(condition) => classify_expression(
            state.expression_builder.view(*condition)?,
            template_ir_store,
            state,
        ),
        TemplateBranchSelector::Pattern { scrutinee, .. } => {
            if let Some(effect) = classify_expression(
                state.expression_builder.view(*scrutinee)?,
                template_ir_store,
                state,
            )? {
                return Ok(Some(effect));
            }
            Ok(None)
        }
    }
}

fn classify_loop_header(
    header: &TemplateLoopHeader,
    template_ir_store: &TemplateIrStore,
    state: &mut TraversalState<'_>,
) -> Result<Option<EnclosingExitEffect>, InfrastructureFailure> {
    match header {
        TemplateLoopHeader::Conditional { condition } => classify_expression(
            state.expression_builder.view(*condition)?,
            template_ir_store,
            state,
        ),
        TemplateLoopHeader::Range { bindings, range } => {
            // The header operands are evaluated before the zero-step guard, so their
            // contributors keep priority over the synthesized step failures.
            if let Some(effect) = classify_expression(
                state.expression_builder.view(range.start)?,
                template_ir_store,
                state,
            )? {
                return Ok(Some(effect));
            }
            if let Some(effect) = classify_expression(
                state.expression_builder.view(range.end)?,
                template_ir_store,
                state,
            )? {
                return Ok(Some(effect));
            }
            if let Some(step) = &range.step
                && let Some(effect) = classify_expression(
                    state.expression_builder.view(*step)?,
                    template_ir_store,
                    state,
                )?
            {
                return Ok(Some(effect));
            }
            // Template loop bodies are owned TIR render handoffs, not AST statement sequences,
            // so this pre-HIR classifier cannot run `range_ordinal_update_is_emitted`. Template
            // bodies cannot break or return, so a bound ordinal always reaches the step block;
            // that binding-only rule matches statement loops whose body always falls through.
            classify_loop_failure_site(
                LoopFailureSite::Range {
                    domain: range.domain,
                    fast_math: range.fast_math,
                    has_index_binding: bindings.index.is_some(),
                    start: range.start,
                    step: range.step,
                },
                state,
            )
        }
        TemplateLoopHeader::Collection { iterable, step, .. } => {
            if let Some(effect) = classify_expression(
                state.expression_builder.view(*iterable)?,
                template_ir_store,
                state,
            )? {
                return Ok(Some(effect));
            }
            if let Some(step) = step
                && let Some(effect) = classify_expression(
                    state.expression_builder.view(*step)?,
                    template_ir_store,
                    state,
                )?
            {
                return Ok(Some(effect));
            }
            // The step value is fully evaluated before the loop checks it for zero.
            classify_loop_failure_site(LoopFailureSite::Collection { step: *step }, state)
        }
        TemplateLoopHeader::SlotCollection { .. } => Ok(None),
    }
}

/// Classifies the generated failure a loop header owns after its operands are evaluated.
///
/// WHAT: reads the effective header expressions for the failure span, then applies the shared
///       range or collection step policy.
/// WHY: committed runtime handoffs and building templates must synthesize the same loop failures.
fn classify_loop_failure_site(
    site: LoopFailureSite,
    state: &mut TraversalState<'_>,
) -> Result<Option<EnclosingExitEffect>, InfrastructureFailure> {
    match site {
        LoopFailureSite::Range {
            domain,
            fast_math,
            has_index_binding,
            start,
            step,
        } => {
            // The walk errors on a header/site step-shape mismatch, so the effective step is
            // present exactly when the header authored one.
            let has_explicit_step = step.is_some();
            let span = match step {
                Some(step) => state.expression_builder.view(step)?.span(),
                None => None,
            }
            .or(state.expression_builder.view(start)?.span());
            Ok(classify_range_failure(
                domain,
                fast_math,
                has_index_binding,
                has_explicit_step,
                span,
                state,
            ))
        }
        LoopFailureSite::Collection { step: Some(step) } => {
            let span = state.expression_builder.view(step)?.span();
            Ok(classify_collection_step_failure(span, state))
        }
        LoopFailureSite::Collection { step: None } => Ok(None),
    }
}

fn classify_range_failure(
    domain: NumericScalar,
    fast_math: bool,
    emits_ordinal_update: bool,
    has_explicit_step: bool,
    span: Option<SourceSpan>,
    state: &mut TraversalState<'_>,
) -> Option<EnclosingExitEffect> {
    // Range loops fail on their generated guards: an `I32` ordinal overflow only when lowering
    // emits the ordinal update, zero step (306) only when the header authors a step, and no
    // progress (307) whenever a binary-float candidate can round back onto the current value. A
    // float candidate that passes the endpoint only ends iteration: it never raises
    // `FloatNonFinite`.
    //
    // Under `$fast_math` every generated guard fails fatally instead: these are not recoverable
    // `Error` contributors, so an exported no-slot function stays accepted and a private no-slot
    // function gains no lane. Contributors from the authored header operands and the body are
    // classified separately and keep their own mode.
    if fast_math {
        return None;
    }
    // The classifier mirrors emitted work rather than proving operand values: an implicit `+1`
    // step needs no zero guard and an ordinal the step block never reaches needs no update,
    // exactly as HIR lowerers emit them. A statically zero literal step never reaches this point
    // because the header policy rejects it before classification.
    use BuiltinErrorCode::{IntOverflow, InvalidLoopStep, RangeStepNoProgress};

    let codes: &'static [BuiltinErrorCode] = if domain.is_binary_float() {
        match (emits_ordinal_update, has_explicit_step) {
            (true, true) => &[IntOverflow, InvalidLoopStep, RangeStepNoProgress],
            (true, false) => &[IntOverflow, RangeStepNoProgress],
            (false, true) => &[InvalidLoopStep, RangeStepNoProgress],
            (false, false) => &[RangeStepNoProgress],
        }
    } else {
        match (emits_ordinal_update, has_explicit_step) {
            (true, true) => &[IntOverflow, InvalidLoopStep],
            (true, false) => &[IntOverflow],
            (false, true) => &[InvalidLoopStep],
            (false, false) => return None,
        }
    };
    classify_numeric_step_failure(codes, span, state)
}

/// A collection loop with an explicit step can raise the recoverable zero-step failure (306).
///
/// WHAT: registers the same implicit numeric contributor a range step registers, limited to the
///       zero-step code the collection CFG can raise.
/// WHY: a collection step is evaluated once, so a dynamic zero fails before the first source
///      check even when the collection is empty. The step is independent of item and index
///      arithmetic, so no overflow or no-progress code belongs to this loop. Every explicit step
///      keeps the contributor, including a literal `by 2`, because HIR emits the same zero guard
///      and the classifier mirrors emitted work instead of proving step values.
fn classify_collection_step_failure(
    span: Option<SourceSpan>,
    state: &mut TraversalState<'_>,
) -> Option<EnclosingExitEffect> {
    classify_numeric_step_failure(&[BuiltinErrorCode::InvalidLoopStep], span, state)
}

fn classify_numeric_step_failure(
    codes: &'static [BuiltinErrorCode],
    span: Option<SourceSpan>,
    state: &mut TraversalState<'_>,
) -> Option<EnclosingExitEffect> {
    if state.protected_failure_depth > 0 {
        return None;
    }
    match &mut state.purpose {
        TraversalPurpose::AssertionMessage => {
            return Some(EnclosingExitEffect::InferredFailure(span));
        }
        TraversalPurpose::ExplicitPropagation | TraversalPurpose::PrivateCallCandidates(_) => {
            return None;
        }
        _ => {}
    }

    let contributor = ImplicitFailureContributor {
        span,
        codes,
        source: ImplicitFailureSource::NumericOperation,
    };
    if let Some(facts) = state.summary_mut() {
        let witness = Some(ImplicitFailureContributorSummary { span });
        facts.summary.merge_from(&FailureSummary {
            first_implicit: witness,
            first_numeric: witness,
            ..FailureSummary::default()
        });
    }
    state.record_origin(&contributor);
    None
}
